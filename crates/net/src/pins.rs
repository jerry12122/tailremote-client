//! 自簽憑證的指紋。使用者看過、確認了才記下來，之後不一樣就拒絕（TOFU）。
//! 指令列和桌面程式共用同一個檔案。
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, fs, io, path::PathBuf, sync::Mutex};

static LOCK: Mutex<()> = Mutex::new(());

fn file() -> Option<PathBuf> {
    Some(env::home_dir()?.join(".tailremote-client").join("pins.json"))
}

fn load() -> io::Result<BTreeMap<String, String>> {
    let path = file().ok_or(io::ErrorKind::NotFound)?;
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

fn save(pins: &BTreeMap<String, String>) -> io::Result<()> {
    let path = file().ok_or(io::ErrorKind::NotFound)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec_pretty(pins)?)?;
    fs::rename(temp, path)
}

pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der).iter().map(|b| format!("{b:02x}")).collect()
}

/// 和記下的指紋一樣才放行。沒記過或紀錄讀不了都拒絕，這裡不寫任何東西。
pub fn check(authority: &str, der: &[u8]) -> bool {
    pinned(authority).is_some_and(|p| p == fingerprint(der))
}

/// 使用者看過指紋、確認之後才呼叫。記過別的指紋時不覆蓋。
pub fn trust(authority: &str, fingerprint: &str) -> bool {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(mut pins) = load() else { return false };
    match pins.get(authority) {
        Some(pinned) => pinned == fingerprint,
        None => {
            pins.insert(authority.to_owned(), fingerprint.to_owned());
            save(&pins).is_ok()
        }
    }
}

/// 記下的指紋，給畫面顯示、讓人和主機上的核對。
pub fn pinned(authority: &str) -> Option<String> {
    load().ok()?.remove(authority)
}

/// 給 WebView2：它給的是 PEM。
pub fn check_pem(authority: &str, pem: &str) -> bool {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    STANDARD.decode(body).is_ok_and(|der| check(authority, &der))
}

/// 主機重新產生憑證後，使用者取消再勾選「接受自簽憑證」就會重新記。
pub fn forget(authority: &str) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(mut pins) = load() {
        if pins.remove(authority).is_some() {
            let _ = save(&pins);
        }
    }
}
