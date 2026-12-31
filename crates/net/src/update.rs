//! 查有沒有新版。只問不下載；下載安裝在 src-tauri/src/updates.rs。
use crate::{http, Dialer};
use std::time::Duration;
use url::Url;

/// 下載頁。寫死在這裡，回應裡給的任何網址都不採用。
pub const RELEASES: &str = "https://github.com/jerry12122/tailremote-client/releases/latest";
const API: &str = "https://api.github.com/repos/jerry12122/tailremote-client/releases/latest";

/// 回傳比 `current` 新的版本號；沒有就是 None。要求裡只有固定的標頭，不帶使用者或主機資訊。
pub async fn check(current: &str) -> Result<Option<String>, String> {
    let url = Url::parse(API).map_err(|e| e.to_string())?;
    let ask = async {
        let dialer = Dialer::new().map_err(|e| e.to_string())?;
        let conn = dialer.connect(&url, false).await.map_err(|_| "連不上 GitHub，請確認網路".to_string())?;
        let headers = [("Accept", "application/vnd.github+json")];
        http::send("GET", conn, &url, url.path(), &headers, tokio::io::empty(), 0, |_| {}, Duration::from_secs(15))
            .await
            .map_err(|_| "GitHub 沒有回應".to_string())
    };
    let reply = tokio::time::timeout(Duration::from_secs(20), ask).await.map_err(|_| "GitHub 沒有回應")??;
    newer(reply.status, &reply.body, current)
}

fn newer(status: u16, body: &[u8], current: &str) -> Result<Option<String>, String> {
    // 還沒發過任何版本
    if status == 404 {
        return Ok(None);
    }
    if status != 200 {
        return Err(format!("GitHub 回應 {status}，請稍後再試"));
    }
    let release: serde_json::Value = serde_json::from_slice(body).map_err(|_| "看不懂 GitHub 的回應")?;
    let latest = release["tag_name"].as_str().and_then(version).ok_or("看不懂最新版的版本號")?;
    let current = version(current).ok_or("看不懂目前的版本號")?;
    Ok((latest > current).then(|| latest.map(|n| n.to_string()).join(".")))
}

/// `1.2.3` 或 `v1.2.3`，逐段當數字比。
fn version(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.').map(|p| p.parse().ok());
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latest(tag: &str, current: &str) -> Result<Option<String>, String> {
        newer(200, format!(r#"{{"tag_name":"{tag}","html_url":"https://evil.example/"}}"#).as_bytes(), current)
    }

    #[test]
    fn compares_versions_by_number() {
        assert_eq!(latest("v0.10.0", "0.9.0"), Ok(Some("0.10.0".into())));
        assert_eq!(latest("0.9.1", "0.9.0"), Ok(Some("0.9.1".into())));
        assert_eq!(latest("v1.0.0", "0.99.99"), Ok(Some("1.0.0".into())));
        assert_eq!(latest("v0.9.0", "0.9.0"), Ok(None));
        assert_eq!(latest("v0.9.0", "0.10.0"), Ok(None));
        for odd in ["", "v", "1.2", "1.2.3.4", "1.2.x", "v1.2.3-rc1", "nightly"] {
            assert!(latest(odd, "0.9.0").is_err(), "{odd}");
        }
    }

    #[test]
    fn no_release_and_failures() {
        assert_eq!(newer(404, b"{}", "0.9.0"), Ok(None));
        assert!(newer(403, b"{}", "0.9.0").is_err());
        assert!(newer(200, b"<html>", "0.9.0").is_err());
        assert!(newer(200, b"{}", "0.9.0").is_err());
    }
}
