//! JSON 檔的讀寫：先寫暫存檔再換名，當機也不會留下半個檔案。
use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io,
    path::Path,
};

/// 只讀不改：檔案不存在給預設值，內容壞掉就回報。
pub fn read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

/// 檔案不存在給預設值；內容壞掉就改名成 `.bak` 留著，再給預設值。
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(text) = fs::read_to_string(path) else { return T::default() };
    match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            let _ = fs::rename(path, path.with_extension("json.bak"));
            T::default()
        }
    }
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&tmp, path)
}

#[derive(Default, serde::Deserialize, Serialize)]
struct Device {
    id: String,
}

/// 這台電腦的代號，第一次用到時隨機產生並存起來。它不是密碼，只用來分辨是不是同一台裝置。
pub fn device_id(path: &Path) -> String {
    let saved: Device = load(path);
    // 會直接放進網頁的程式碼，所以只收自己產生的樣子
    if saved.id.len() == 32 && saved.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return saved.id;
    }
    // RandomState 的種子來自作業系統的亂數
    let random = || RandomState::new().hash_one(std::time::SystemTime::now());
    let id = format!("{:016x}{:016x}", random(), random());
    let _ = save(path, &Device { id: id.clone() });
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn device_id_is_stable_and_safe_to_embed() {
        let dir = std::env::temp_dir().join(format!("trc-device-{}", std::process::id()));
        let file = dir.join("device.json");
        let id = device_id(&file);
        assert_eq!(id.len(), 32);
        assert_eq!(device_id(&file), id);
        assert_ne!(device_id(&dir.join("other.json")), id);
        // 被改成會跳出字串的內容時，換一個新的
        fs::write(&file, r#"{"id":"');alert(1)//aaaaaaaaaaaaaaaaaaa"}"#).unwrap();
        let next = device_id(&file);
        assert!(next.bytes().all(|b| b.is_ascii_hexdigit()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn round_trip_and_corrupt_backup() {
        let dir = std::env::temp_dir().join(format!("trc-store-{}", std::process::id()));
        let file = dir.join("hosts.json");
        let v: BTreeMap<String, u32> = [("a".to_string(), 1)].into();
        save(&file, &v).unwrap();
        save(&file, &v).unwrap(); // 覆寫既有檔案
        assert_eq!(load::<BTreeMap<String, u32>>(&file), v);
        fs::write(&file, "{ not json").unwrap();
        assert!(read::<BTreeMap<String, u32>>(&file).is_err() && file.exists());
        assert!(load::<BTreeMap<String, u32>>(&file).is_empty());
        assert!(dir.join("hosts.json.bak").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
