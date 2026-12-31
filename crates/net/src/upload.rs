//! 用 TailRemote 網頁同一組介面把檔案送到主機。
use crate::{
    http::{encode_component, post, Reply, STALL},
    Dialer, Failure,
};
use serde_json::{json, Value};
use std::{
    fs, io,
    path::Path,
    process,
    sync::{
        atomic::{AtomicU32, Ordering},
        OnceLock,
    },
    time::SystemTime,
};
use tokio::{io::AsyncRead, time::timeout};
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Home,
    Downloads,
    Desktop,
    Clipboard,
}

impl Destination {
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Home, Self::Downloads, Self::Desktop, Self::Clipboard].into_iter().find(|d| d.name() == text)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Downloads => "downloads",
            Self::Desktop => "desktop",
            Self::Clipboard => "clipboard",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unreachable,
    Certificate,
    /// 主機要密碼，但系統鑰匙圈裡沒有
    CodeNeeded,
    CodeWrong,
    /// 明文連線上不送密碼
    Insecure,
    /// 失敗太多次，主機要求等待的秒數
    Wait(u32),
    /// 主機說明的原因，內容不可信，顯示前要先濾掉控制字元
    Refused(u16, String),
    Io(String),
}

impl Error {
    /// 換一個檔案也一樣會失敗，而且再試可能害主機鎖住登入：同一台後面的都先停下來。
    pub fn blocks_host(&self) -> bool {
        !matches!(self, Self::Refused(..) | Self::Io(_))
    }

    /// 給使用者看的原因。主機說的話不可信，在終端機顯示前要先濾掉控制字元。
    pub fn explain(&self, host: &str) -> String {
        match self {
            Self::Unreachable => format!("連不上 {host}"),
            Self::Certificate => format!("{host} 的憑證無法驗證。自己的主機：在主機設定打開「接受自簽憑證」，開一次遠端畫面核對指紋（或執行 trc trust）"),
            Self::CodeNeeded => format!("{host} 需要密碼。在主機設定裡存好（或連線時勾「記住密碼」），再試一次"),
            Self::CodeWrong => format!("{host} 不接受存好的密碼，請在主機設定裡更新"),
            Self::Wait(s) => format!("{host} 收到太多次錯誤的密碼，請等 {s} 秒再試"),
            Self::Insecure => format!("{host} 用的是沒有加密的 http，密碼不會送出。請用 https:// 重新新增這台主機"),
            Self::Refused(status, why) => format!("{host} 不收這個要求（{status}）{why}"),
            Self::Io(why) => why.clone(),
        }
    }
}

impl From<Failure> for Error {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Unreachable => Self::Unreachable,
            Failure::Tls => Self::Certificate,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(match e.kind() {
            io::ErrorKind::TimedOut => "主機太久沒有回應".into(),
            io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe => "連線中斷".into(),
            io::ErrorKind::NotFound => "找不到這個檔案，可能已經移走".into(),
            io::ErrorKind::PermissionDenied => "沒有權限讀取這個檔案".into(),
            _ => e.to_string(),
        })
    }
}

/// 主機用它把同一批檔案放在一起；同一批重送要用同一個，資料夾才不會分成兩份。
pub fn transfer_id() -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let now = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
    format!("trc-{now:x}-{:x}-{:x}", process::id(), COUNT.fetch_add(1, Ordering::Relaxed))
}

pub struct Uploader<'a> {
    dialer: &'a Dialer,
    url: &'a Url,
    accept_invalid: bool,
    to: Destination,
    pub(crate) transfer: String,
    /// 登入後拿到的；同一台的下一批可以接著用
    pub(crate) cookie: Option<String>,
    landed: OnceLock<Destination>,
}

impl<'a> Uploader<'a> {
    pub fn new(dialer: &'a Dialer, url: &'a Url, accept_invalid: bool, to: Destination) -> Self {
        Self { dialer, url, accept_invalid, to, transfer: transfer_id(), cookie: None, landed: OnceLock::new() }
    }

    /// 主機實際放到哪裡，還沒有任何東西送到時是 None。
    /// 不認得家目錄的主機（官方版）會改放到下載項目，並在回應裡照實說。
    pub fn landed(&self) -> Option<Destination> {
        self.landed.get().copied()
    }

    fn arrived(&self, answer: &Value) {
        let fell_back = self.to == Destination::Home && answer["destination"].as_str() != Some("home");
        let _ = self.landed.set(if fell_back { Destination::Downloads } else { self.to });
    }

    /// 用密碼登入。碼錯了不會重試：主機一分鐘只容許錯五次，再試會害瀏覽器也登不進去。
    pub async fn login(&mut self, code: &str) -> Result<(), Error> {
        if !crate::may_send(self.url, code) {
            return Err(Error::Insecure);
        }
        let body = json!({ "token": code }).to_string();
        let reply = self.send("/api/auth", &[("Content-Type", "application/json")], body.as_bytes(), body.len() as u64, |_| {}).await?;
        match reply.status {
            200 => {
                self.cookie = reply
                    .headers("set-cookie")
                    .filter_map(|c| c.split(';').next())
                    .map(str::trim)
                    .find(|c| c.starts_with("tr_"))
                    .map(str::to_owned);
                Ok(())
            }
            401 => Err(Error::CodeWrong),
            // 原版主機的 Tailscale 模式沒有這個網址
            404 | 405 => Ok(()),
            _ => Err(refused(&reply)),
        }
    }

    /// 送一個檔案，回傳主機存成的路徑。
    pub async fn file(&self, path: &Path, sent: impl FnMut(u64)) -> Result<String, Error> {
        self.file_in(path, None, sent).await
    }

    /// `relative`：放進遠端資料夾裡的位置，例如「照片/2026/a.jpg」。
    pub async fn file_in(&self, path: &Path, relative: Option<&str>, sent: impl FnMut(u64)) -> Result<String, Error> {
        let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        let file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        if !file.metadata()?.is_file() {
            return Err(Error::Io("這不是一般檔案".into()));
        }
        let (name, relative) = (encode_component(&name), relative.map(encode_component));
        let mut headers = vec![
            ("Content-Type", "application/octet-stream"),
            ("X-Filename", name.as_str()),
            ("X-Transfer-Id", self.transfer.as_str()),
            ("X-Destination", self.to.name()),
        ];
        headers.extend(relative.as_deref().map(|r| ("X-Relative-Path", r)));
        let reply = self.send("/api/files/upload", &headers, tokio::fs::File::from_std(file), size, sent).await?;
        let answer = success(&reply)?;
        // 主機少收到的話不能當成功
        if answer["size"].as_u64().is_some_and(|got| got != size) {
            return Err(Error::Io("主機收到的大小不對".into()));
        }
        match answer["path"].as_str().or(answer["name"].as_str()) {
            Some(path) => {
                self.arrived(&answer);
                Ok(path.to_owned())
            }
            None => Err(Error::Io("這台主機的回應看不懂，可能不是 TailRemote".into())),
        }
    }

    /// 在遠端建立資料夾，空的也要有。
    pub async fn folder(&self, relative: &str) -> Result<(), Error> {
        let name = encode_component(relative.rsplit('/').next().unwrap_or_default());
        let relative = encode_component(relative);
        let headers = [
            ("X-Filename", name.as_str()),
            ("X-Relative-Path", relative.as_str()),
            ("X-Entry-Type", "directory"),
            ("X-Transfer-Id", self.transfer.as_str()),
            ("X-Destination", self.to.name()),
        ];
        let answer = success(&self.send("/api/files/upload", &headers, &b""[..], 0, |_| {}).await?)?;
        self.arrived(&answer);
        Ok(())
    }

    /// 檔案都到了之後，放進遠端的剪貼簿。
    pub async fn put_on_clipboard(&self, paths: &[String]) -> Result<(), Error> {
        let body = json!({ "files": paths }).to_string();
        let headers = [("Content-Type", "application/json")];
        success(&self.send("/api/clipboard", &headers, body.as_bytes(), body.len() as u64, |_| {}).await?).map(drop)
    }

    async fn send(
        &self,
        path: &str,
        headers: &[(&str, &str)],
        body: impl AsyncRead + Unpin,
        length: u64,
        sent: impl FnMut(u64),
    ) -> Result<Reply, Error> {
        let mut headers = headers.to_vec();
        if let Some(cookie) = &self.cookie {
            headers.push(("Cookie", cookie));
        }
        let conn = timeout(STALL, self.dialer.connect(self.url, self.accept_invalid)).await.map_err(|_| Error::Unreachable)??;
        Ok(post(conn, self.url, path, &headers, body, length, sent).await?)
    }
}

fn success(reply: &Reply) -> Result<Value, Error> {
    match reply.status {
        200..=299 => Ok(serde_json::from_slice(&reply.body).unwrap_or(Value::Null)),
        401 => Err(Error::CodeNeeded),
        _ => Err(refused(reply)),
    }
}

fn refused(reply: &Reply) -> Error {
    if reply.status == 429 {
        return Error::Wait(reply.headers("retry-after").next().and_then(|s| s.parse().ok()).unwrap_or(60));
    }
    let body: Value = serde_json::from_slice(&reply.body).unwrap_or_default();
    Error::Refused(reply.status, body["error"].as_str().unwrap_or_default().chars().take(200).collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    pub(crate) type Seen = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    /// 照 TailRemote 直連模式的規則回應：檢查 Origin，登入後才收檔案。
    pub(crate) async fn host(code: &'static str) -> (Url, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let (seen, origin) = (Seen::default(), url.origin().ascii_serialization());
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut raw = Vec::new();
                let end = loop {
                    if s.read_buf(&mut raw).await.unwrap() == 0 {
                        return;
                    }
                    if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i;
                    }
                };
                let head = String::from_utf8(raw[..end].to_vec()).unwrap();
                let has = |line: &str| head.lines().any(|l| l == line);
                let reply = |status: &str, extra: &str, body: &str| {
                    format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}\r\n{body}", body.len())
                };
                let length: usize =
                    head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).unwrap().parse().unwrap();
                let allowed = has(&format!("Origin: {origin}")) && (code.is_empty() || has("Cookie: tr_direct=good"));
                if !allowed && !head.starts_with("POST /api/auth ") {
                    // 檔案還沒收就先回絕，和真的主機一樣
                    s.write_all(reply("401 X", "", r#"{"error":"Authentication required."}"#).as_bytes()).await.unwrap();
                    continue;
                }
                while raw.len() < end + 4 + length {
                    if s.read_buf(&mut raw).await.unwrap() == 0 {
                        break;
                    }
                }
                let body = raw[end + 4..].to_vec();
                let answer = if head.starts_with("POST /api/auth ") {
                    if body == json!({ "token": code }).to_string().as_bytes() {
                        reply("200 OK", "Set-Cookie: tr_direct=good; HttpOnly; Path=/\r\n", "{}")
                    } else {
                        reply("401 X", "", r#"{"error":"Incorrect passcode."}"#)
                    }
                } else if head.starts_with("POST /api/clipboard ") {
                    reply("200 OK", "", "{}")
                } else {
                    reply("200 OK", "", &json!({"path": format!("t/{}", log.lock().unwrap().len()), "size": body.len()}).to_string())
                };
                log.lock().unwrap().push((head, body));
                s.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        (url, seen)
    }

    fn sample(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("trc-upload-{}-{}", process::id(), bytes.len()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), bytes).unwrap();
        dir.join(name)
    }

    #[tokio::test]
    async fn home_reports_where_the_host_really_put_it() {
        let (url, dialer) = (Url::parse("http://127.0.0.1:1/").unwrap(), Dialer::new().unwrap());
        for (answer, landed) in [
            (json!({"destination": "home"}), Destination::Home),
            // 官方版主機把不認得的位置改成下載項目
            (json!({"destination": "downloads"}), Destination::Downloads),
            (json!({}), Destination::Downloads),
        ] {
            let up = Uploader::new(&dialer, &url, false, Destination::Home);
            assert_eq!(up.landed(), None);
            up.arrived(&answer);
            assert_eq!(up.landed(), Some(landed));
        }
    }

    #[tokio::test]
    async fn logs_in_uploads_and_fills_the_clipboard() {
        let (url, seen) = host("s3cret\"\r\n").await;
        let dialer = Dialer::new().unwrap();
        let mut up = Uploader::new(&dialer, &url, false, Destination::Clipboard);
        assert_eq!(up.login("s3cret\"\r\n").await, Ok(()));
        let big: Vec<u8> = (0..3_000_001u32).map(|i| i as u8).collect();
        let mut last = 0;
        let path = up.file(&sample("報告 & $(calc) 100%.bin", &big), |n| last = n).await.unwrap();
        let empty = up.file(&sample("empty", b""), |_| {}).await.unwrap();
        up.put_on_clipboard(&[path, empty]).await.unwrap();
        assert_eq!(last, big.len() as u64);

        let seen = seen.lock().unwrap();
        assert_eq!(seen[1].1, big);
        assert!(seen[1].0.contains("X-Filename: %E5%A0%B1%E5%91%8A%20%26%20%24(calc)%20100%25.bin\r\n"));
        assert!(seen[1].0.contains("X-Destination: clipboard\r\n"));
        assert!(seen[2].1.is_empty());
        assert_eq!(seen[3].1, br#"{"files":["t/1","t/2"]}"#);
        // 密碼只出現在登入那一次的內容裡，不會進標頭或網址
        assert!(seen.iter().all(|(head, _)| !head.contains("s3cret")));
    }

    #[tokio::test]
    async fn wrong_or_missing_code() {
        let (url, seen) = host("right").await;
        let dialer = Dialer::new().unwrap();
        let mut up = Uploader::new(&dialer, &url, false, Destination::Downloads);
        assert_eq!(up.login("wrong").await, Err(Error::CodeWrong));
        assert_eq!(seen.lock().unwrap().len(), 1, "錯了不能自己重試");
        // 大檔案送到一半就被回絕，也要說得出原因
        let big = vec![7; 20_000_000];
        assert_eq!(up.file(&sample("big", &big), |_| {}).await, Err(Error::CodeNeeded));
    }

    #[tokio::test]
    async fn dead_host() {
        let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
        let dialer = Dialer::new().unwrap();
        let up = Uploader::new(&dialer, &url, false, Destination::Downloads);
        assert_eq!(up.file(&sample("a", b"a"), |_| {}).await, Err(Error::Unreachable));
    }
}
