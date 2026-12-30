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

const LOGIN: &str = "<h3>TailRemote</h3><form><input type=password name=p placeholder=密碼 autofocus> <button>登入</button></form><p id=m></p>\
<script>document.forms[0].onsubmit=async e=>{e.preventDefault();const r=await fetch('/api/auth',{method:'POST',headers:{'Content-Type':'application/json'},\
body:JSON.stringify({token:e.target.p.value})});if(r.ok)location.reload();else m.textContent=r.status==429?'錯太多次，稍後再試':'密碼不對'}</script>";

fn upstream() -> String {
    std::env::var("TAILREMOTE_UPSTREAM").unwrap_or_else(|_| "127.0.0.1:7442".into())
}

/// 上游主機的權杖由啟動腳本產生；每次都重讀，主機重啟換權杖也不用重開 agent。
fn token() -> std::io::Result<String> {
    let path = std::env::var("TAILREMOTE_TOKEN_FILE").unwrap_or_else(|_| "/run/tailremote/token".into());
    Ok(std::fs::read_to_string(path)?.trim().to_string())
}

/// 不讓遠端觸發上游的自我更新和它自己的直連設定。
fn blocked(path: &str) -> bool {
    path.starts_with("/api/update") || path == "/api/direct"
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

    let down = || fail(StatusCode::BAD_GATEWAY, "The screen service is not running.");
    let upstream = upstream();
    let Ok(cookie) = token().and_then(|t| HeaderValue::from_str(&format!("tr_auth={t}")).map_err(std::io::Error::other)) else {
        return down();
    };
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

    let Ok(stream) = tokio::net::TcpStream::connect(&upstream).await else { return down() };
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
        assert!(!super::blocked("/api/offer") && !super::blocked("/api/files/upload"));
    }
}
