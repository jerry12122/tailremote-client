//! 有畫面的主機：影像和鍵鼠由只聽本機的 TailRemote Linux 主機處理（見 host/linux），
//! 這裡在密碼認證之後原樣轉送，WebRTC 媒體則由瀏覽器直連。
use crate::{cross_site, fail, signed_in, Shared, PLAIN};
use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    response::{Html, IntoResponse},
};
use hyper_util::rt::TokioIo;
use std::net::SocketAddrV4;

const LOGIN: &str = "<h3>TailRemote</h3><form><input type=password name=p placeholder=密碼 autofocus> <button>登入</button></form><p id=m></p>\
<script>document.forms[0].onsubmit=async e=>{e.preventDefault();const r=await fetch('/api/auth',{method:'POST',headers:{'Content-Type':'application/json'},\
body:JSON.stringify({token:e.target.p.value})});if(r.ok)location.reload();else m.textContent=r.status==429?'錯太多次，稍後再試':'密碼不對'}</script>";

fn upstream() -> String {
    std::env::var("TAILREMOTE_UPSTREAM").unwrap_or_else(|_| "127.0.0.1:7442".into())
}

/// 啟動腳本每開一次主機就換一份：第一行是權杖，第二行是主機該用的 uid。
fn credentials() -> Option<(String, u32)> {
    let path = std::env::var("TAILREMOTE_TOKEN_FILE").unwrap_or_else(|_| "/run/tailremote/token".into());
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    Some((lines.next()?.to_string(), lines.next()?.parse().ok()?))
}

/// 主機沒在跑時任何本機使用者都佔得到這個埠，送權杖前先確認監聽者。
/// `table` 是 /proc/net/tcp：第 2 欄本機位址、第 4 欄狀態（0A = 監聽）、第 8 欄 uid。
fn owned_by(table: &str, address: SocketAddrV4, uid: u32) -> bool {
    let port = address.port();
    let exact = format!("{:08X}:{port:04X}", u32::from_ne_bytes(address.ip().octets()));
    let any = format!("00000000:{port:04X}");
    let mut owners = table
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|f| f.len() > 7 && f[3] == "0A" && (f[1] == exact || f[1] == any))
        .map(|f| f[7].parse() == Ok(uid))
        .peekable();
    owners.peek().is_some() && owners.all(|ok| ok)
}

fn listener_is(address: SocketAddrV4, uid: u32) -> bool {
    std::fs::read_to_string("/proc/net/tcp").is_ok_and(|table| owned_by(&table, address, uid))
}

/// 不讓遠端觸發上游的自我更新和它自己的直連設定。
/// 上游會把路徑做百分比解碼再比對，所以含 `%` 的一律擋；檢視器的路徑用不到。
fn blocked(path: &str) -> bool {
    path.contains('%') || path.starts_with("/api/update") || path == "/api/direct"
}

pub async fn proxy(State(app): State<Shared>, mut request: Request) -> crate::Reply {
    let path = request.uri().path();
    if !app.screen {
        return match path {
            "/" => Html(format!("{PLAIN}<h3>這台主機沒有畫面</h3><p>請在 TailRemote Client 的主機選單開「遠端檔案與終端機」。</p>")).into_response(),
            _ => fail(StatusCode::NOT_FOUND, "Not found."),
        };
    }
    if cross_site(request.headers()) {
        return fail(StatusCode::FORBIDDEN, "Cross-site request.");
    }
    if !signed_in(&app, request.headers()) {
        return match path {
            "/" => Html(format!("{PLAIN}{LOGIN}")).into_response(),
            _ => fail(StatusCode::UNAUTHORIZED, "Authentication required."),
        };
    }
    if blocked(path) {
        return fail(StatusCode::FORBIDDEN, "Not available on this computer.");
    }
    if !app.files && path.starts_with("/api/files/") {
        return fail(StatusCode::FORBIDDEN, "File access is turned off on this computer.");
    }

    let down = || fail(StatusCode::BAD_GATEWAY, "The screen service is not running.");
    let upstream = upstream();
    let (Some((token, uid)), Ok(address)) = (credentials(), upstream.parse::<SocketAddrV4>()) else { return down() };
    let Ok(cookie) = HeaderValue::from_str(&format!("tr_auth={token}")) else { return down() };
    let target = request.uri().path_and_query().map_or("/", |p| p.as_str()).to_string();
    let (Ok(uri), Ok(host)) = (target.parse(), HeaderValue::from_str(&upstream)) else { return down() };
    *request.uri_mut() = uri;
    let headers = request.headers_mut();
    // Origin 上面檢查過了；上游是明文 HTTP，留著只會對不上
    headers.remove(header::ORIGIN);
    headers.remove(header::AUTHORIZATION);
    let forged: Vec<_> = headers.keys().filter(|k| k.as_str().starts_with("tailscale-") || k.as_str().starts_with("x-forwarded-")).cloned().collect();
    for name in forged {
        headers.remove(name);
    }
    headers.insert(header::HOST, host);
    headers.insert(header::COOKIE, cookie);

    // 連線前後各查一次：佔位的人沒辦法在兩次之間換成真的主機
    if !listener_is(address, uid) {
        return down();
    }
    let Ok(stream) = tokio::net::TcpStream::connect(address).await else { return down() };
    if !listener_is(address, uid) {
        return down();
    }
    let Ok((mut sender, connection)) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await else { return down() };
    tokio::spawn(connection);
    let Ok(response) = sender.send_request(request).await else { return down() };
    let mut response = response.map(Body::new);
    // 瀏覽器只該拿到 agent 的 session
    response.headers_mut().remove(header::SET_COOKIE);
    response
}

#[cfg(test)]
mod tests {
    #[test]
    fn update_endpoints_stay_local() {
        assert!(super::blocked("/api/update/install") && super::blocked("/api/direct"));
        assert!(super::blocked("/api/%75pdate/install") && super::blocked("/api/%64irect") && super::blocked("/%61pi/direct"));
        assert!(!super::blocked("/api/offer") && !super::blocked("/api/files/upload"));
    }

    #[test]
    fn token_only_goes_to_the_expected_uid() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else { unreachable!() };
        // SAFETY: getuid 沒有前提條件
        let me = unsafe { libc::getuid() };
        assert!(super::listener_is(address, me));
        assert!(!super::listener_is(address, me + 1));
        drop(listener);
        assert!(!super::listener_is(address, me), "沒人在聽也不能送");
    }
}
