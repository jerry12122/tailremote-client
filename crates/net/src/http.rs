//! 送一個要求並讀回應。每次都開新連線。
use crate::{authority, Conn};
use std::{io, pin::pin, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};
use url::Url;

/// 最大的是資料夾清單和指令輸出
const MAX_REPLY: u64 = 16 * 1024 * 1024;
/// 這麼久沒有任何進展就放棄
pub const STALL: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn headers<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers.iter().filter(move |(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

/// `sent` 會收到目前累計送出的位元組數。主機中途回絕時馬上停止上傳，並回傳它的回應。
pub async fn post(
    conn: Conn,
    url: &Url,
    path: &str,
    headers: &[(&str, &str)],
    body: impl AsyncRead + Unpin,
    length: u64,
    sent: impl FnMut(u64),
) -> io::Result<Reply> {
    // 中間可能隔著 Tailscale 的代理，檔案要全部寫進遠端磁碟才會回應
    send("POST", conn, url, path, headers, body, length, sent, STALL * 4).await
}

fn head(method: &str, url: &Url, path: &str, headers: &[(&str, &str)], length: u64) -> io::Result<String> {
    let host = authority(url);
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: {}\r\nUser-Agent: TailRemoteClient\r\nConnection: close\r\nContent-Length: {length}\r\n",
        url.origin().ascii_serialization()
    );
    for (name, value) in headers {
        // 換行會讓對方多讀到一個假的標頭
        if value.bytes().any(|b| !(b' '..=b'~').contains(&b)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    Ok(head)
}

/// `wait`：送完之後最多等回應多久。
#[allow(clippy::too_many_arguments)]
pub async fn send(
    method: &str,
    conn: Conn,
    url: &Url,
    path: &str,
    headers: &[(&str, &str)],
    mut body: impl AsyncRead + Unpin,
    length: u64,
    mut sent: impl FnMut(u64),
    wait: Duration,
) -> io::Result<Reply> {
    let head = head(method, url, path, headers, length)?;
    let (mut rx, mut tx) = tokio::io::split(conn);
    let write = async {
        tx.write_all(head.as_bytes()).await?;
        let (mut buf, mut done) = (vec![0; 256 * 1024], 0);
        while done < length {
            let want = buf.len().min((length - done).try_into().unwrap_or(usize::MAX));
            let n = body.read(&mut buf[..want]).await?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "檔案在傳送途中變短了"));
            }
            timeout(STALL, tx.write_all(&buf[..n])).await??;
            done += n as u64;
            sent(done);
        }
        timeout(STALL, tx.flush()).await??;
        Ok(())
    };
    let mut read = pin!(read_reply(&mut rx));
    tokio::select! {
        // 還沒送完就有回應，代表主機不收
        reply = &mut read => return reply,
        done = write => match done {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::InvalidData => return Err(e),
            // 主機先回應再斷線時，寫入會先失敗；看一下有沒有留下原因
            Err(e) => return timeout(Duration::from_secs(2), read).await.ok().and_then(Result::ok).ok_or(e),
        },
    }
    timeout(wait, read).await?
}

/// GET 一個大檔：200 的內容寫進 `into`，回傳收到的大小；其他狀態回傳整個回應。
pub async fn download(
    mut conn: Conn,
    url: &Url,
    path: &str,
    headers: &[(&str, &str)],
    into: &mut (impl AsyncWrite + Unpin),
    mut received: impl FnMut(u64),
) -> io::Result<Result<u64, Reply>> {
    let head = head("GET", url, path, headers, 0)?;
    conn.write_all(head.as_bytes()).await?;
    conn.flush().await?;
    let mut raw = Vec::new();
    let end = loop {
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
        if raw.len() > 64 * 1024 || timeout(STALL, conn.read_buf(&mut raw)).await?? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    };
    if !raw.starts_with(b"HTTP/1.1 200") {
        loop {
            let ended = timeout(STALL, conn.read_buf(&mut raw)).await?.unwrap_or(0) == 0;
            if let Some(reply) = parse(&raw, ended).ok_or(io::ErrorKind::InvalidData)? {
                return Ok(Err(reply));
            }
            if ended || raw.len() as u64 > MAX_REPLY {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
    let length: u64 = String::from_utf8_lossy(&raw[..end])
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut done = (raw.len() - end) as u64;
    into.write_all(&raw[end..]).await?;
    let mut buf = vec![0; 256 * 1024];
    while done < length {
        let n = timeout(STALL, conn.read(&mut buf)).await??;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        into.write_all(&buf[..n]).await?;
        done += n as u64;
        received(done);
    }
    into.flush().await?;
    if done != length {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Ok(done))
}

async fn read_reply(rx: &mut (impl AsyncRead + Unpin)) -> io::Result<Reply> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let mut raw = Vec::new();
    let mut limited = rx.take(MAX_REPLY);
    loop {
        let ended = match limited.read_buf(&mut raw).await {
            Ok(n) => n == 0,
            // 有些伺服器收尾時不照規矩關 TLS；已經讀完整就算數
            Err(e) if raw.is_empty() => return Err(e),
            Err(_) => true,
        };
        if let Some(reply) = parse(&raw, ended).ok_or_else(bad)? {
            return Ok(reply);
        }
        if ended {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}

/// None = 不是 HTTP；Some(None) = 還沒收完。
fn parse(raw: &[u8], ended: bool) -> Option<Option<Reply>> {
    let seen = raw.len().min(5);
    if raw[..seen] != b"HTTP/"[..seen] {
        return None;
    }
    let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else { return Some(None) };
    let text = String::from_utf8_lossy(&raw[..end]);
    let mut lines = text.split("\r\n");
    let status: u16 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let rest = &raw[end + 4..];
    if (100..200).contains(&status) {
        return parse(rest, ended); // 100 Continue 之類，後面才是真正的回應
    }
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let find = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    let body = if find("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        match unchunk(rest)? {
            Some(body) => body,
            None => return Some(None),
        }
    } else if let Some(n) = find("content-length") {
        let n: usize = n.parse().ok()?;
        match rest.get(..n) {
            Some(body) => body.to_vec(),
            None => return Some(None),
        }
    } else if ended {
        rest.to_vec()
    } else {
        return Some(None);
    };
    Some(Some(Reply { status, headers, body }))
}

fn unchunk(mut raw: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut body = Vec::new();
    loop {
        let Some(line) = raw.windows(2).position(|w| w == b"\r\n") else { return Some(None) };
        let size = std::str::from_utf8(&raw[..line]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(size, 16).ok().filter(|n| *n as u64 <= MAX_REPLY)?;
        raw = &raw[line + 2..];
        if size == 0 {
            return Some(Some(body));
        }
        let Some(chunk) = raw.get(..size) else { return Some(None) };
        body.extend_from_slice(chunk);
        let Some(after) = raw.get(size + 2..) else { return Some(None) };
        raw = after;
    }
}

/// 和瀏覽器的 encodeURIComponent 一樣，主機用它還原檔名。
pub fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(raw: &str, ended: bool) -> Option<Option<(u16, String)>> {
        parse(raw.as_bytes(), ended).map(|r| r.map(|r| (r.status, String::from_utf8(r.body).unwrap())))
    }

    #[test]
    fn replies() {
        assert_eq!(ok("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}", false), Some(Some((200, "{}".into()))));
        assert_eq!(ok("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n{}", false), Some(None));
        assert_eq!(
            ok("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 X\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1;x=1\r\nc\r\n0\r\n\r\n", false),
            Some(Some((201, "abc".into())))
        );
        assert_eq!(ok("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n", false), Some(None));
        assert_eq!(ok("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n", false), None);
        assert_eq!(ok("HTTP/1.1 403 No\r\n\r\nbye", false), Some(None));
        assert_eq!(ok("HTTP/1.1 403 No\r\n\r\nbye", true), Some(Some((403, "bye".into()))));
        assert_eq!(ok("SSH-2.0", false), None);
        assert_eq!(ok("HTTP/1.1 abc\r\n\r\n", false), None);
    }

    #[test]
    fn encodes_like_the_browser() {
        assert_eq!(encode_component("報告 1.pdf"), "%E5%A0%B1%E5%91%8A%201.pdf");
        assert_eq!(encode_component("a\r\nX-Evil: 1"), "a%0D%0AX-Evil%3A%201");
    }

    #[tokio::test]
    async fn header_injection_is_refused() {
        let (a, _b) = tokio::io::duplex(64);
        let url = Url::parse("http://pc:80/").unwrap();
        let r = post(Box::new(a), &url, "/x", &[("X-A", "1\r\nX-B: 2")], tokio::io::empty(), 0, |_| {}).await;
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
}
