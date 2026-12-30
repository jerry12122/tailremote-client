//! 實體按鍵 → DOM `KeyboardEvent.code`。TailRemote 網頁端只看 `code`，所以全程用它當按鍵的名字。

pub type Code = &'static str;

pub const SHIFT: u8 = 1;
pub const CTRL: u8 = 2;
pub const ALT: u8 = 4;
pub const META: u8 = 8;

pub fn modifier_bit(code: Code) -> u8 {
    match code {
        "ShiftLeft" | "ShiftRight" => SHIFT,
        "ControlLeft" | "ControlRight" => CTRL,
        "AltLeft" | "AltRight" => ALT,
        "MetaLeft" | "MetaRight" => META,
        _ => 0,
    }
}

/// 音量、播放、鎖定鍵：不管什麼情況都留給本機。
pub fn always_local(code: Code) -> bool {
    matches!(code, "CapsLock" | "NumLock" | "ScrollLock")
}

/// Windows 低階鉤子的 scanCode ＋ extended 旗標 → code。
/// 認不得的（音量鍵、AltGr 產生的假 Ctrl 0x21D 等）回傳 None，由呼叫端放行。
pub fn from_windows_scan(scan: u32, extended: bool) -> Option<Code> {
    if scan > 0xFF {
        return None;
    }
    let code = match (scan, extended) {
        (0x36, _) => "ShiftRight",
        (0x1C, true) => "NumpadEnter",
        (0x1D, true) => "ControlRight",
        (0x35, true) => "NumpadDivide",
        (0x37, true) => "PrintScreen",
        (0x38, true) => "AltRight",
        (0x45, true) => "NumLock",
        (0x46, true) => "Pause",
        (0x47, true) => "Home",
        (0x48, true) => "ArrowUp",
        (0x49, true) => "PageUp",
        (0x4B, true) => "ArrowLeft",
        (0x4D, true) => "ArrowRight",
        (0x4F, true) => "End",
        (0x50, true) => "ArrowDown",
        (0x51, true) => "PageDown",
        (0x52, true) => "Insert",
        (0x53, true) => "Delete",
        (0x5B, true) => "MetaLeft",
        (0x5C, true) => "MetaRight",
        (0x5D, true) => "ContextMenu",
        (_, true) => return None,
        (0x01, _) => "Escape",
        (0x02, _) => "Digit1",
        (0x03, _) => "Digit2",
        (0x04, _) => "Digit3",
        (0x05, _) => "Digit4",
        (0x06, _) => "Digit5",
        (0x07, _) => "Digit6",
        (0x08, _) => "Digit7",
        (0x09, _) => "Digit8",
        (0x0A, _) => "Digit9",
        (0x0B, _) => "Digit0",
        (0x0C, _) => "Minus",
        (0x0D, _) => "Equal",
        (0x0E, _) => "Backspace",
        (0x0F, _) => "Tab",
        (0x10, _) => "KeyQ",
        (0x11, _) => "KeyW",
        (0x12, _) => "KeyE",
        (0x13, _) => "KeyR",
        (0x14, _) => "KeyT",
        (0x15, _) => "KeyY",
        (0x16, _) => "KeyU",
        (0x17, _) => "KeyI",
        (0x18, _) => "KeyO",
        (0x19, _) => "KeyP",
        (0x1A, _) => "BracketLeft",
        (0x1B, _) => "BracketRight",
        (0x1C, _) => "Enter",
        (0x1D, _) => "ControlLeft",
        (0x1E, _) => "KeyA",
        (0x1F, _) => "KeyS",
        (0x20, _) => "KeyD",
        (0x21, _) => "KeyF",
        (0x22, _) => "KeyG",
        (0x23, _) => "KeyH",
        (0x24, _) => "KeyJ",
        (0x25, _) => "KeyK",
        (0x26, _) => "KeyL",
        (0x27, _) => "Semicolon",
        (0x28, _) => "Quote",
        (0x29, _) => "Backquote",
        (0x2A, _) => "ShiftLeft",
        (0x2B, _) => "Backslash",
        (0x2C, _) => "KeyZ",
        (0x2D, _) => "KeyX",
        (0x2E, _) => "KeyC",
        (0x2F, _) => "KeyV",
        (0x30, _) => "KeyB",
        (0x31, _) => "KeyN",
        (0x32, _) => "KeyM",
        (0x33, _) => "Comma",
        (0x34, _) => "Period",
        (0x35, _) => "Slash",
        (0x37, _) => "NumpadMultiply",
        (0x38, _) => "AltLeft",
        (0x39, _) => "Space",
        (0x3A, _) => "CapsLock",
        (0x3B, _) => "F1",
        (0x3C, _) => "F2",
        (0x3D, _) => "F3",
        (0x3E, _) => "F4",
        (0x3F, _) => "F5",
        (0x40, _) => "F6",
        (0x41, _) => "F7",
        (0x42, _) => "F8",
        (0x43, _) => "F9",
        (0x44, _) => "F10",
        (0x45, _) => "Pause",
        (0x46, _) => "ScrollLock",
        (0x47, _) => "Numpad7",
        (0x48, _) => "Numpad8",
        (0x49, _) => "Numpad9",
        (0x4A, _) => "NumpadSubtract",
        (0x4B, _) => "Numpad4",
        (0x4C, _) => "Numpad5",
        (0x4D, _) => "Numpad6",
        (0x4E, _) => "NumpadAdd",
        (0x4F, _) => "Numpad1",
        (0x50, _) => "Numpad2",
        (0x51, _) => "Numpad3",
        (0x52, _) => "Numpad0",
        (0x53, _) => "NumpadDecimal",
        // Alt+PrintScreen 送出的是 SysRq
        (0x54, _) => "PrintScreen",
        (0x56, _) => "IntlBackslash",
        (0x57, _) => "F11",
        (0x58, _) => "F12",
        (0x64, _) => "F13",
        (0x65, _) => "F14",
        (0x66, _) => "F15",
        (0x67, _) => "F16",
        (0x68, _) => "F17",
        (0x69, _) => "F18",
        (0x6A, _) => "F19",
        (0x6B, _) => "F20",
        (0x70, _) => "KanaMode",
        (0x73, _) => "IntlRo",
        (0x79, _) => "Convert",
        (0x7B, _) => "NonConvert",
        (0x7D, _) => "IntlYen",
        _ => return None,
    };
    Some(code)
}

/// macOS 虛擬鍵碼（kVK_*）→ code。
pub fn from_mac_keycode(key: u16) -> Option<Code> {
    Some(match key {
        0x00 => "KeyA",
        0x01 => "KeyS",
        0x02 => "KeyD",
        0x03 => "KeyF",
        0x04 => "KeyH",
        0x05 => "KeyG",
        0x06 => "KeyZ",
        0x07 => "KeyX",
        0x08 => "KeyC",
        0x09 => "KeyV",
        0x0A => "IntlBackslash",
        0x0B => "KeyB",
        0x0C => "KeyQ",
        0x0D => "KeyW",
        0x0E => "KeyE",
        0x0F => "KeyR",
        0x10 => "KeyY",
        0x11 => "KeyT",
        0x12 => "Digit1",
        0x13 => "Digit2",
        0x14 => "Digit3",
        0x15 => "Digit4",
        0x16 => "Digit6",
        0x17 => "Digit5",
        0x18 => "Equal",
        0x19 => "Digit9",
        0x1A => "Digit7",
        0x1B => "Minus",
        0x1C => "Digit8",
        0x1D => "Digit0",
        0x1E => "BracketRight",
        0x1F => "KeyO",
        0x20 => "KeyU",
        0x21 => "BracketLeft",
        0x22 => "KeyI",
        0x23 => "KeyP",
        0x24 => "Enter",
        0x25 => "KeyL",
        0x26 => "KeyJ",
        0x27 => "Quote",
        0x28 => "KeyK",
        0x29 => "Semicolon",
        0x2A => "Backslash",
        0x2B => "Comma",
        0x2C => "Slash",
        0x2D => "KeyN",
        0x2E => "KeyM",
        0x2F => "Period",
        0x30 => "Tab",
        0x31 => "Space",
        0x32 => "Backquote",
        0x33 => "Backspace",
        0x35 => "Escape",
        0x36 => "MetaRight",
        0x37 => "MetaLeft",
        0x38 => "ShiftLeft",
        0x39 => "CapsLock",
        0x3A => "AltLeft",
        0x3B => "ControlLeft",
        0x3C => "ShiftRight",
        0x3D => "AltRight",
        0x3E => "ControlRight",
        0x40 => "F17",
        0x41 => "NumpadDecimal",
        0x43 => "NumpadMultiply",
        0x45 => "NumpadAdd",
        0x47 => "NumLock",
        0x4B => "NumpadDivide",
        0x4C => "NumpadEnter",
        0x4E => "NumpadSubtract",
        0x4F => "F18",
        0x50 => "F19",
        0x51 => "NumpadEqual",
        0x52 => "Numpad0",
        0x53 => "Numpad1",
        0x54 => "Numpad2",
        0x55 => "Numpad3",
        0x56 => "Numpad4",
        0x57 => "Numpad5",
        0x58 => "Numpad6",
        0x59 => "Numpad7",
        0x5A => "F20",
        0x5B => "Numpad8",
        0x5C => "Numpad9",
        0x5D => "IntlYen",
        0x5E => "IntlRo",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x63 => "F3",
        0x64 => "F8",
        0x65 => "F9",
        0x66 => "Lang2",
        0x67 => "F11",
        0x68 => "Lang1",
        0x69 => "F13",
        0x6A => "F16",
        0x6B => "F14",
        0x6D => "F10",
        0x6E => "ContextMenu",
        0x6F => "F12",
        0x71 => "F15",
        0x72 => "Insert",
        0x73 => "Home",
        0x74 => "PageUp",
        0x75 => "Delete",
        0x76 => "F4",
        0x77 => "End",
        0x78 => "F2",
        0x79 => "PageDown",
        0x7A => "F1",
        0x7B => "ArrowLeft",
        0x7C => "ArrowRight",
        0x7D => "ArrowDown",
        0x7E => "ArrowUp",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn windows_table_has_no_accidental_duplicates() {
        let mut seen: HashMap<Code, Vec<(u32, bool)>> = HashMap::new();
        for scan in 0..=0xFF {
            for ext in [false, true] {
                if let Some(c) = from_windows_scan(scan, ext) {
                    seen.entry(c).or_default().push((scan, ext));
                }
            }
        }
        for (code, from) in seen {
            // 這三個鍵本來就有兩種來源
            let allowed = matches!(code, "ShiftRight" | "PrintScreen" | "Pause");
            assert!(from.len() == 1 || (allowed && from.len() == 2), "{code}: {from:?}");
        }
    }

    #[test]
    fn mac_table_is_one_to_one() {
        let mut seen = HashMap::new();
        for k in 0..=0xFFu16 {
            if let Some(c) = from_mac_keycode(k) {
                assert!(seen.insert(c, k).is_none(), "{c} 重複");
            }
        }
        assert!(seen.len() > 105);
    }

    #[test]
    fn altgr_fake_ctrl_and_media_keys_are_unknown() {
        assert_eq!(from_windows_scan(0x21D, false), None);
        assert_eq!(from_windows_scan(0x30, true), None); // 音量＋
        assert_eq!(from_windows_scan(0x20, true), None); // 靜音
    }
}
