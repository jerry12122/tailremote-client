//! 印到終端機的文字。主機名稱、Tailscale 清單和主機的回應都不是自己人寫的。
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 換掉控制字元和會改變文字方向的字元，不讓名稱清畫面、改視窗標題或偽裝成別行。
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' => '\u{fffd}',
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect()
}

/// 補空白到指定寬度，中文字算兩格；太長就截短。
pub fn pad(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    if text.width() > width {
        for c in text.chars() {
            let w = c.width().unwrap_or(0);
            if used + w >= width {
                break;
            }
            out.push(c);
            used += w;
        }
        out.push('…');
        used += 1;
    } else {
        out.push_str(text);
        used = text.width();
    }
    out.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
    out
}

pub fn width(text: &str) -> usize {
    text.width()
}

pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.0} KB", bytes as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{mb:.1} MB"),
        _ => format!("{:.2} GB", mb / 1e3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_cannot_drive_the_terminal() {
        assert_eq!(clean("a\x1b[2Jb\x1b]0;x\x07\r\n\u{9b}31m"), "a\u{fffd}[2Jb\u{fffd}]0;x\u{fffd}\u{fffd}\u{fffd}\u{fffd}31m");
        assert_eq!(clean("exe\u{202e}fdp"), "exe\u{fffd}fdp");
        assert_eq!(clean("家裡 PC"), "家裡 PC");
    }

    #[test]
    fn columns_line_up() {
        assert_eq!(pad("家裡", 6), "家裡  ");
        assert_eq!(pad("家裡的電腦", 6), "家裡… ");
        assert_eq!(pad("abc", 3), "abc");
        assert_eq!(width(&pad("一二三四五", 7)), 7);
    }
}
