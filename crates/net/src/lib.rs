//! 主控台和指令列共用的部分：連線、檢查主機、讀 Tailscale 清單、存取碼。
pub mod http;
pub mod pins;
pub mod probe;
pub mod remote;
pub mod secrets;
pub mod tailnet;
pub mod transfer;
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
        let port = url.port_or_known_default().ok_or(Failure::Unreachable)?;
        let (tcp, name) = match url.host().ok_or(Failure::Unreachable)? {
            Host::Domain(d) => (TcpStream::connect((d, port)).await, d.to_owned()),
            Host::Ipv4(ip) => (TcpStream::connect((ip, port)).await, ip.to_string()),
            Host::Ipv6(ip) => (TcpStream::connect((ip, port)).await, ip.to_string()),
        };
        let tcp = tcp.map_err(|_| Failure::Unreachable)?;
        let _ = tcp.set_nodelay(true);
        if url.scheme() != "https" {
            return Ok(Box::new(tcp));
        }
        let tls = if accept_invalid { &self.lax } else { &self.strict };
        let stream = tls.connect(&name, tcp).await.map_err(|_| Failure::Tls)?;
        // 不驗憑證鏈時，改認第一次記下的指紋
        if accept_invalid {
            let cert = stream.get_ref().peer_certificate().ok().flatten().and_then(|c| c.to_der().ok());
            if !cert.is_some_and(|der| pins::check(authority(url), &der)) {
                return Err(Failure::Tls);
            }
        }
        Ok(Box::new(stream))
    }
}

/// 網址裡的「主機:埠」，和瀏覽器放進 Host 標頭的一樣（預設埠不寫）。
pub fn authority(url: &Url) -> &str {
    &url[url::Position::BeforeHost..url::Position::AfterPort]
}
