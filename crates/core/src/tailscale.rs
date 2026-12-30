//! 解析 `tailscale status --json`。
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// TailRemote 在 Tailscale 模式固定用的 HTTPS 埠
pub const DEFAULT_PORT: u16 = 7443;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub name: String,
    pub dns: String,
    pub ip: String,
    pub os: String,
    pub online: bool,
}

impl Peer {
    pub fn url(&self) -> String {
        format!("https://{}:{DEFAULT_PORT}/", self.dns)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Tailscale 有裝但沒登入或沒啟動，附上它自己回報的狀態
    NotRunning(String),
    BadOutput,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    #[serde(default)]
    backend_state: String,
    #[serde(default)]
    peer: Option<HashMap<String, RawPeer>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[derive(Default)]
struct RawPeer {
    host_name: String,
    #[serde(rename = "DNSName")]
    dns_name: String,
    #[serde(rename = "OS")]
    os: String,
    #[serde(rename = "TailscaleIPs")]
    ips: Option<Vec<String>>,
    online: bool,
    sharee_node: bool,
}

pub fn parse(json: &str) -> Result<Vec<Peer>, Error> {
    let status: Status = serde_json::from_str(json).map_err(|_| Error::BadOutput)?;
    if !status.backend_state.is_empty() && status.backend_state != "Running" {
        return Err(Error::NotRunning(status.backend_state));
    }
    let mut peers: Vec<Peer> = status
        .peer
        .unwrap_or_default()
        .into_values()
        .filter_map(|p| {
            let dns = p.dns_name.trim_end_matches('.').to_ascii_lowercase();
            // Mullvad 出口節點和 Funnel 入口不是可以遠端的電腦
            if p.sharee_node || dns.ends_with(".mullvad.ts.net") || !is_dns_name(&dns) {
                return None;
            }
            let label = dns.split('.').next().unwrap_or_default();
            // iOS 等裝置的 HostName 常常是 localhost，改用 DNS 名稱
            let name = match p.host_name.trim() {
                "" | "localhost" => label,
                n => n,
            };
            Some(Peer {
                name: name.to_string(),
                ip: p.ips.unwrap_or_default().into_iter().find(|i| i.contains('.')).unwrap_or_default(),
                os: p.os,
                online: p.online,
                dns,
            })
        })
        .collect();
    peers.sort_by(|a, b| (!a.online, a.name.to_lowercase(), &a.dns).cmp(&(!b.online, b.name.to_lowercase(), &b.dns)));
    Ok(peers)
}

/// DNSName 會直接組進網址，只收正常的主機名稱字元。
fn is_dns_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|l| {
            !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "Version":"1.92.1","BackendState":"Running","MagicDNSSuffix":"tail1234.ts.net",
      "Self":{"HostName":"LAPTOP","DNSName":"laptop.tail1234.ts.net.","Online":true},
      "Peer":{
        "nodekey:a":{"HostName":"Office-PC","DNSName":"office-pc.tail1234.ts.net.","OS":"windows","TailscaleIPs":["fd7a::1","100.64.0.2"],"Online":true},
        "nodekey:b":{"HostName":"mac mini","DNSName":"mac-mini.tail1234.ts.net.","OS":"macOS","TailscaleIPs":["100.64.0.3"],"Online":false},
        "nodekey:c":{"HostName":"localhost","DNSName":"iphone.tail1234.ts.net.","OS":"iOS","TailscaleIPs":null,"Online":true},
        "nodekey:d":{"HostName":"us-nyc","DNSName":"us-nyc-wg-301.mullvad.ts.net.","OS":"","Online":true,"ExitNodeOption":true},
        "nodekey:e":{"HostName":"x","DNSName":"","Online":true},
        "nodekey:f":{"HostName":"evil","DNSName":"evil.com/@a","Online":true}
      }}"#;

    #[test]
    fn parses_and_sorts() {
        let peers = parse(SAMPLE).unwrap();
        assert_eq!(peers.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["iphone", "Office-PC", "mac mini"]);
        assert_eq!(peers[1].ip, "100.64.0.2");
        assert_eq!(peers[1].url(), "https://office-pc.tail1234.ts.net:7443/");
    }

    #[test]
    fn not_logged_in_and_garbage() {
        assert_eq!(parse(r#"{"BackendState":"NeedsLogin","Peer":null}"#), Err(Error::NotRunning("NeedsLogin".into())));
        assert_eq!(parse("Tailscale is stopped."), Err(Error::BadOutput));
        assert_eq!(parse(r#"{"BackendState":"Running","Peer":null}"#), Ok(vec![]));
    }
}
