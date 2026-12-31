//! 主控台和指令列共用的部分：連線、檢查主機、存取碼。
pub mod http;
pub mod pins;
pub mod probe;
pub mod remote;
pub mod secrets;
pub mod transfer;
pub mod update;
pub mod upload;

pub use probe::{Health, Prober};

use native_tls::TlsConnector;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};
use url::{Host, Url};

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
pub type Conn = Box<dyn Stream>;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Unreachable,
    Tls,
}

/// 建立連線。憑證驗證交給作業系統（Windows Schannel、macOS Security）。
pub struct Dialer {
    strict: tokio_native_tls::TlsConnector,
    lax: tokio_native_tls::TlsConnector,
}

impl Dialer {
    pub fn new() -> Result<Self, native_tls::Error> {
        Ok(Self {
            strict: TlsConnector::new()?.into(),
            lax: TlsConnector::builder()
                .danger_accept_invalid_certs(true)
                .danger_accept_invalid_hostnames(true)
                .build()?
                .into(),
        })
    }

    pub async fn connect(&self, url: &Url, accept_invalid: bool) -> Result<Conn, Failure> {
        let (conn, print) = self.open(url, accept_invalid).await?;
        // 不驗憑證鏈時，改認使用者確認過的指紋
        match print {
            Some(print) if pins::pinned(authority(url)).as_ref() != Some(&print) => Err(Failure::Tls),
            _ => Ok(conn),
        }
    }

    /// 不驗憑證也不比對指紋，只拿給人看、或判斷有沒有服務。不可以在這條連線上送任何秘密。
    pub async fn peek(&self, url: &Url) -> Result<(Conn, String), Failure> {
        let (conn, print) = self.open(url, true).await?;
        Ok((conn, print.ok_or(Failure::Tls)?))
    }

    /// 第二個值：不驗憑證的 TLS 連線才有的指紋
    async fn open(&self, url: &Url, accept_invalid: bool) -> Result<(Conn, Option<String>), Failure> {
        let port = url.port_or_known_default().ok_or(Failure::Unreachable)?;
        let (tcp, name) = match url.host().ok_or(Failure::Unreachable)? {
            Host::Domain(d) => (TcpStream::connect((d, port)).await, d.to_owned()),
            Host::Ipv4(ip) => (TcpStream::connect((ip, port)).await, ip.to_string()),
            Host::Ipv6(ip) => (TcpStream::connect((ip, port)).await, ip.to_string()),
        };
        let tcp = tcp.map_err(|_| Failure::Unreachable)?;
        let _ = tcp.set_nodelay(true);
        if url.scheme() != "https" {
            return Ok((Box::new(tcp), None));
        }
        let tls = if accept_invalid { &self.lax } else { &self.strict };
        let stream = tls.connect(&name, tcp).await.map_err(|_| Failure::Tls)?;
        let mut print = None;
        if accept_invalid {
            let cert = stream.get_ref().peer_certificate().ok().flatten().and_then(|c| c.to_der().ok());
            print = Some(pins::fingerprint(&cert.ok_or(Failure::Tls)?));
        }
        Ok((Box::new(stream), print))
    }
}

/// 明文 http 上只准送官方版的 6 碼存取碼（我方密碼至少 8 碼）；本機回送不受限。
pub fn may_send(url: &Url, secret: &str) -> bool {
    let loopback = match url.host() {
        Some(Host::Domain(d)) => d == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    // 官方版容許打成 abc-def 或前後有空白
    let code: Vec<char> = secret.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    url.scheme() == "https" || loopback || (code.len() == 6 && code.iter().all(char::is_ascii_alphanumeric))
}

/// 網址裡的「主機:埠」，和瀏覽器放進 Host 標頭的一樣（預設埠不寫）。
pub fn authority(url: &Url) -> &str {
    &url[url::Position::BeforeHost..url::Position::AfterPort]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_stay_off_plain_http() {
        let url = |s: &str| Url::parse(s).unwrap();
        let lan = url("http://192.168.1.20:7444/");
        for code in ["A1B2C3", "abc-12z", " 0O1I9K\n"] {
            assert!(may_send(&lan, code), "{code:?}");
        }
        for password in ["correct horse", "12345678", "abc12", "abc1234", "密碼密碼密碼", "a!b@c#", ""] {
            assert!(!may_send(&lan, password), "{password:?}");
        }
        for open in ["https://192.168.1.20/", "http://127.0.0.1:1/", "http://localhost/", "http://[::1]:7444/"] {
            assert!(may_send(&url(open), "correct horse"), "{open}");
        }
        for closed in ["http://pc.lan/", "http://127.0.0.1.example.com/", "http://[fd7a::1]/"] {
            assert!(!may_send(&url(closed), "correct horse"), "{closed}");
        }
    }
}
