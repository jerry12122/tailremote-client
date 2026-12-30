//! 檢查主機在不在線：送一個 HTTP HEAD，有回應就算在線。
//!
//! 只需要這一件事，所以不用整套 HTTP 函式庫。
use crate::{authority, Conn, Dialer, Failure};
use serde::Serialize;
use std::{collections::HashMap, io, sync::Mutex, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};
use url::Url;

/// 回應標頭最多讀這麼多，超過就不是正常的服務
const MAX_HEAD: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Health {
    #[default]
    Checking,
    Online,
    Offline,
    /// 服務有回應，但憑證驗證不過
    BadCert,
}

/// 要不要驗憑證是鍵的一部分：關掉「接受自簽憑證」之後，不能沿用沒驗過的連線
type Key = (String, bool);

pub struct Prober {
    dialer: Dialer,
    idle: Mutex<HashMap<Key, Conn>>,
}

impl Prober {
    pub fn new() -> Result<Self, native_tls::Error> {
        Ok(Self { dialer: Dialer::new()?, idle: Mutex::default() })
    }

    /// 只要有 HTTP 回應就算在線，狀態碼不重要。`limit` 是每次嘗試的上限。
    pub async fn check(&self, url: &Url, accept_invalid: bool, limit: Duration) -> Health {
        match timeout(limit, self.attempt(url, accept_invalid)).await {
            Ok(Ok(())) => Health::Online,
            // TCP 通了、TLS 沒過：不驗憑證再試一次，分辨「憑證有問題」和「根本不是 HTTPS」。
            // 指紋還沒確認或變了也算憑證問題；探測絕不替使用者記指紋。
            Ok(Err(Failure::Tls)) => match timeout(limit, self.answers(url)).await {
                Ok(true) => Health::BadCert,
                _ => Health::Offline,
            },
            _ => Health::Offline,
        }
    }

    /// 丟掉不再需要的連線。
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        self.idle.lock().unwrap().retain(|(url, _), _| keep(url));
    }

    async fn attempt(&self, url: &Url, accept_invalid: bool) -> Result<(), Failure> {
        let key = (url.as_str().to_owned(), accept_invalid);
        let idle = self.idle.lock().unwrap().remove(&key);
        let mut kept = None;
        if let Some(mut conn) = idle {
            // 對方可能已經收掉閒置連線，那就重新連一次
            if let Ok(reusable) = head(&mut conn, url).await {
                kept = Some(reusable.then_some(conn));
            }
        }
        let kept = match kept {
            Some(kept) => kept,
            None => self.fresh(url, accept_invalid).await?,
        };
        if let Some(conn) = kept {
            self.idle.lock().unwrap().insert(key, conn);
        }
        Ok(())
    }

    async fn answers(&self, url: &Url) -> bool {
        let Ok((mut conn, _)) = self.dialer.peek(url).await else { return false };
        head(&mut conn, url).await.is_ok()
    }

    async fn fresh(&self, url: &Url, accept_invalid: bool) -> Result<Option<Conn>, Failure> {
        let mut conn = self.dialer.connect(url, accept_invalid).await?;
        let reusable = head(&mut conn, url).await.map_err(|_| Failure::Unreachable)?;
        Ok(reusable.then_some(conn))
    }
}

/// 送出 HEAD 並讀完回應標頭。回傳這條連線能不能留著下次用。
async fn head(conn: &mut Conn, url: &Url) -> io::Result<bool> {
    let host = authority(url);
    let path = &url[url::Position::BeforePath..url::Position::AfterPath];
    let request = format!("HEAD {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: TailRemoteClient\r\nAccept: */*\r\n\r\n");
    conn.write_all(request.as_bytes()).await?;
    conn.flush().await?;

    let mut buf = Vec::with_capacity(1024);
    loop {
        if conn.read_buf(&mut buf).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let seen = buf.len().min(5);
        if buf[..seen] != b"HTTP/"[..seen] || buf.len() > MAX_HEAD {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let text = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let status = text.split(' ').nth(1).unwrap_or_default();
            return Ok(text.starts_with("http/1.1")
                && !status.starts_with('1')
                && !text.lines().any(|l| l.starts_with("connection:") && l.contains("close"))
                && buf.len() == end + 4);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc,
    };
    use tokio::net::TcpListener;

    const LIMIT: Duration = Duration::from_millis(400);

    /// 每條連線回答 `per_conn` 次後關掉；回傳網址和累計連線數。
    async fn server(reply: &'static str, per_conn: usize) -> (Url, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/app", listener.local_addr().unwrap())).unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                seen.fetch_add(1, SeqCst);
                tokio::spawn(async move {
                    for _ in 0..per_conn {
                        let mut buf = vec![0; 2048];
                        let n = s.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HEAD /app HTTP/1.1\r\nHost: 127.0.0.1:"));
                        s.write_all(reply.as_bytes()).await.unwrap();
                    }
                });
            }
        });
        (url, count)
    }

    #[tokio::test]
    async fn any_status_is_online_and_connection_is_reused() {
        let (url, count) = server("HTTP/1.1 401 Unauthorized\r\nContent-Length: 9\r\n\r\n", 99).await;
        let p = Prober::new().unwrap();
        for _ in 0..5 {
            assert_eq!(p.check(&url, false, LIMIT).await, Health::Online);
        }
        assert_eq!(count.load(SeqCst), 1);
        p.retain(|_| false);
        assert_eq!(p.check(&url, false, LIMIT).await, Health::Online);
        assert_eq!(count.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn reconnects_when_the_server_dropped_the_idle_connection() {
        let (url, count) = server("HTTP/1.1 200 OK\r\n\r\n", 1).await;
        let p = Prober::new().unwrap();
        for _ in 0..3 {
            assert_eq!(p.check(&url, false, LIMIT).await, Health::Online);
        }
        assert_eq!(count.load(SeqCst), 3);
    }

    #[tokio::test]
    async fn connection_close_is_respected() {
        let (url, count) = server("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n", 9).await;
        let p = Prober::new().unwrap();
        for _ in 0..2 {
            assert_eq!(p.check(&url, false, LIMIT).await, Health::Online);
        }
        assert_eq!(count.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn garbage_silence_and_refusal_are_offline() {
        let p = Prober::new().unwrap();
        let (ssh, _) = server("SSH-2.0-OpenSSH_9.6\r\n", 9).await;
        assert_eq!(p.check(&ssh, false, LIMIT).await, Health::Offline);
        let (silent, _) = server("", 9).await;
        let start = std::time::Instant::now();
        assert_eq!(p.check(&silent, false, LIMIT).await, Health::Offline);
        assert!(start.elapsed() < LIMIT * 2);
        let refused = Url::parse("http://127.0.0.1:1/").unwrap();
        assert_eq!(p.check(&refused, false, LIMIT).await, Health::Offline);
        // 不是 TLS 的服務用 https 連，也只是離線，不是憑證問題
        let mut plain = server("HTTP/1.1 400 Bad\r\n\r\n", 9).await.0;
        plain.set_scheme("https").unwrap();
        assert_eq!(p.check(&plain, false, LIMIT).await, Health::Offline);
    }
}
