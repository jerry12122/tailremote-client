//! 存取碼只放在作業系統的鑰匙圈（Windows 認證管理員、macOS 鑰匙圈）。
use keyring::{Entry, Error};

const SERVICE: &str = "TailRemote Client";

fn entry(host_id: &str) -> Result<Entry, Error> {
    Entry::new(SERVICE, host_id)
}

pub fn set(host_id: &str, code: &str) -> Result<(), String> {
    entry(host_id).and_then(|e| e.set_password(code)).map_err(|e| format!("系統鑰匙圈無法寫入：{e}"))
}

pub fn get(host_id: &str) -> Option<String> {
    entry(host_id).and_then(|e| e.get_password()).ok()
}

pub fn delete(host_id: &str) -> Result<(), String> {
    match entry(host_id).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("系統鑰匙圈無法刪除：{e}")),
    }
}
