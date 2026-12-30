//! 產生送進遠端頁面的 JavaScript。頁面端的接收程式在 `src-tauri/src/bridge.js`。
use crate::capture::RemoteKey;
use std::fmt::Write;

/// `code` 都來自固定的對照表，不含需要跳脫的字元。
pub fn keys_script(keys: &[RemoteKey]) -> String {
    let mut s = String::with_capacity(32 + keys.len() * 24);
    s.push_str("window.__trc&&__trc.keys([");
    for k in keys {
        let _ = write!(s, "[\"{}\",{},{},{}],", k.code, k.down as u8, k.repeat as u8, k.mods);
    }
    s.push_str("])");
    s
}

pub fn locked_script(locked: bool) -> String {
    format!("window.__trc&&__trc.locked({locked})")
}

/// 網頁載入後自動填入存取碼。碼經過 JSON 編碼，再跳脫 `<` 和行分隔符。
pub fn credential_script(code: &str) -> String {
    format!("window.__trc&&__trc.fill({})", literal(code))
}

/// 使用者剛在密碼框打的，立刻送出。
pub fn submit_script(code: &str) -> String {
    format!("window.__trc&&__trc.submit({})", literal(code))
}

fn literal(code: &str) -> String {
    let json = serde_json::to_string(code).unwrap_or_default();
    json.replace('<', "\\u003c").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts() {
        let k = RemoteKey { code: "AltLeft", down: true, repeat: false, mods: 4 };
        assert_eq!(keys_script(&[k]), r#"window.__trc&&__trc.keys([["AltLeft",1,0,4],])"#);
        assert_eq!(credential_script("a\"<\u{2028}"), r#"window.__trc&&__trc.fill("a\"\u003c\u2028")"#);
        assert_eq!(submit_script("</"), r#"window.__trc&&__trc.submit("\u003c/")"#);
    }
}
