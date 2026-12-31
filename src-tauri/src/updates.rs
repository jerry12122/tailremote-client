//! 一鍵更新。下載、驗簽、執行安裝檔都交給 tauri-plugin-updater；
//! 這裡只決定能不能裝，並多擋一件事：把舊版安裝檔當成新版發出來。
use base64::Engine;
use std::time::Duration;
use tauri::{AppHandle, Runtime};
use tauri_plugin_updater::{Update, Updater, UpdaterExt};

/// 只有安裝版、而且 tauri.conf.json 填了公鑰才能直接安裝；否則維持「打開下載頁」。
pub fn installable<R: Runtime>(app: &AppHandle<R>) -> bool {
    let plugins = &app.config().plugins.0;
    crate::machine::installed()
        && plugins.get("updater").and_then(|u| u["pubkey"].as_str()).is_some_and(|k| !k.is_empty())
}

/// 成功時安裝檔接手、這個程式直接結束；會回來就是沒裝。
pub async fn install<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    if !installable(app) {
        return Err("這個版本不能直接更新，請到下載頁取得新版".into());
    }
    // 外掛預設在啟動安裝檔「之前」就藏視窗、移除系統匣；使用者取消 UAC 時程式會留在壞掉的狀態。
    let updater = app
        .updater_builder()
        .timeout(Duration::from_secs(20))
        .on_before_exit(|| {})
        .build()
        .map_err(|e| format!("無法檢查更新：{e}"))?;
    let (update, bytes) = fetch(updater).await?;
    // 等使用者回答 UAC 時會卡住，不占住非同步執行緒
    tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("安裝沒有開始（可能是取消了權限確認）：{e}"))
}

/// 下載並驗簽。回傳 Ok 的內容才可以安裝。
async fn fetch(updater: Updater) -> Result<(Update, Vec<u8>), String> {
    let mut update = updater.check().await.map_err(|e| format!("無法取得更新資訊：{e}"))?.ok_or("沒有更新的版本")?;
    update.timeout = Some(Duration::from_secs(600));
    let bytes = update.download(|_, _| {}, || {}).await.map_err(|e| format!("下載或驗證失敗，沒有安裝：{e}"))?;
    // download() 已驗過簽章，簽章裡的檔名註解因此可信
    if !signed_for(&update.signature, &update.version) {
        return Err("簽章裡的檔名和版本號對不上，沒有安裝".into());
    }
    Ok((update, bytes))
}

/// 簽章的受信註解記著被簽的檔名（`file:…`），我們的安裝檔名帶版本號。
fn signed_for(signature: &str, version: &str) -> bool {
    let Ok(text) = base64::engine::general_purpose::STANDARD.decode(signature) else { return false };
    String::from_utf8_lossy(&text)
        .lines()
        .filter_map(|l| l.strip_prefix("trusted comment: "))
        .flat_map(|c| c.split('\t'))
        .any(|f| f == format!("file:TailRemoteClient-{version}-windows-x64-setup.exe"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    // 用拋棄式金鑰簽 `fake installer` 這串位元組；私鑰簽完就刪了。
    const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEFGQTZFMzhBRkZBRTE4M0MKUldROEdLNy9pdU9tcngxK2ZaazJ3NHBNYTErbXBiZDdCb04waEtJblNnVGlBUUdzWFpENUxBQnMK";
    const SIGNED_999: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVROEdLNy9pdU9tcjU3aUUxOGVxSEx1RytlM09UTHo0RzRVck9LTnN3N3RzbXZMQm5OSXhKd0dwNWUzK0VrVU16NnVnS0gyaTRpNjBUTGZlUXJRVDl4b0h2d2k3V3UxVkE4PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4Njg3NzY1CWZpbGU6VGFpbFJlbW90ZUNsaWVudC05LjkuOS13aW5kb3dzLXg2NC1zZXR1cC5leGUKQ2dHS21kejZoNE80Ynk5aHNLZkI5Z2Y5VEh6dWZGSzZINlJXQUhVdXNnMS9zRmp6Ny9JeHk3emd2SnB1c3NXMDhEa2s3TWFzYzdiVWJMK25oN21pREE9PQo=";
    const SIGNED_010: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVROEdLNy9pdU9tcndYa1JiaGVTOU5jWUQ3TTVZZFl5OEl2cHNZbGZGWHJKUEJIQWVpZ3pVZWRiY1JqZlRjSUF0S3U3TGNQQjR5NlVyMUtVK01CaC9BN05pMDNqVXh4VHdBPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4Njg3NzY1CWZpbGU6VGFpbFJlbW90ZUNsaWVudC0wLjEuMC13aW5kb3dzLXg2NC1zZXR1cC5leGUKbUkwMmxYUnQwUXlmanc1c0hoaXZ6aXY2OHFvblZnQ2tJNnZTN09qVjZpbENHWUFWQ0ZZS0l0L2lGNUJqYmJ2cWhRcVV3Tm95dU5Mb2FEMEdITEZsQ1E9PQo=";

    /// 本機假的發布來源：回應 latest.json 和安裝檔，再走和正式版一樣的下載流程。
    fn download(signature: &str, installer: &'static [u8]) -> Result<Vec<u8>, String> {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let manifest = serde_json::json!({
            "version": "9.9.9",
            "platforms": { "windows-x86_64": { "signature": signature, "url": format!("{base}/setup.exe") } }
        })
        .to_string();
        std::thread::spawn(move || {
            for mut stream in server.incoming().flatten() {
                let mut request = [0; 2048];
                let n = stream.read(&mut request).unwrap_or(0);
                let body = if request[..n].starts_with(b"GET /setup.exe") { installer } else { manifest.as_bytes() };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
            }
        });
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().plugins.0.insert("updater".into(), serde_json::json!({ "pubkey": PUBKEY }));
        let app = tauri::test::mock_builder().plugin(tauri_plugin_updater::Builder::new().build()).build(context).unwrap();
        // http 端點只有 debug 建置接受，正式版一定要 https
        let updater = app.updater_builder().no_proxy().endpoints(vec![base.parse().unwrap()]).unwrap().build().unwrap();
        tauri::async_runtime::block_on(fetch(updater)).map(|(_, bytes)| bytes)
    }

    #[test]
    fn good_signature_is_downloaded() {
        assert_eq!(download(SIGNED_999, b"fake installer").as_deref(), Ok(&b"fake installer"[..]));
    }

    #[test]
    fn tampered_installer_is_refused() {
        let e = download(SIGNED_999, b"fake installer!").unwrap_err();
        assert!(e.starts_with("下載或驗證失敗"), "{e}");
    }

    #[test]
    fn old_installer_announced_as_new_is_refused() {
        let e = download(SIGNED_010, b"fake installer").unwrap_err();
        assert!(e.contains("對不上"), "{e}");
    }

    /// 只有主視窗拿得到安裝指令；外掛本身的權限誰都不給。
    #[test]
    fn only_the_hub_may_update() {
        let others = [include_str!("../capabilities/password.json"), include_str!("../capabilities/transfers.json")];
        let hub = include_str!("../capabilities/hub.json");
        assert!(hub.contains("allow-install-update") && !hub.contains("updater:"));
        assert!(others.iter().all(|c| !c.contains("install-update") && !c.contains("updater:")));
    }
}
