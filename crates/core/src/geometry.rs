//! 視窗位置記憶。全部用實體像素，跨不同縮放比例的螢幕才不會走位。
use serde::{Deserialize, Serialize};

pub const DEFAULT_SIZE: (u32, u32) = (1280, 800);
const MIN_SIZE: (u32, u32) = (320, 240);

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Geometry {
    /// 沒有最大化時的位置與大小；最大化中關閉也保留原本的值
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_maximized: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// 依目前接著的螢幕決定還原到哪。標題列看不到（螢幕拔掉了）就放回第一個螢幕中央。
pub fn restore(saved: Geometry, monitors: &[Area]) -> Geometry {
    let Some(best) = monitors.iter().max_by_key(|m| title_overlap(&saved, m)) else { return saved };
    let visible = title_overlap(&saved, best) > 0;
    let target = if visible { best } else { &monitors[0] };
    let width = saved.width.clamp(MIN_SIZE.0, target.width.max(MIN_SIZE.0));
    let height = saved.height.clamp(MIN_SIZE.1, target.height.max(MIN_SIZE.1));
    if visible {
        return Geometry { width, height, ..saved };
    }
    Geometry {
        x: target.x + (target.width as i32 - width as i32) / 2,
        y: target.y + (target.height as i32 - height as i32) / 2,
        width,
        height,
        is_maximized: saved.is_maximized,
    }
}

/// 標題列落在螢幕裡、抓得到的面積。寬不到 80 或高不到 16 像素就當作抓不到。
fn title_overlap(g: &Geometry, m: &Area) -> i64 {
    let w = (g.x as i64 + g.width as i64).min(m.x as i64 + m.width as i64) - (g.x as i64).max(m.x as i64);
    let h = (g.y as i64 + 32).min(m.y as i64 + m.height as i64) - (g.y as i64).max(m.y as i64);
    if w >= 80 && h >= 16 { w * h } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Area = Area { x: 0, y: 0, width: 1920, height: 1080 };
    const LEFT: Area = Area { x: -2560, y: -200, width: 2560, height: 1440 };

    fn g(x: i32, y: i32) -> Geometry {
        Geometry { x, y, width: 1200, height: 700, is_maximized: false }
    }

    #[test]
    fn keeps_position_on_second_monitor() {
        assert_eq!(restore(g(-2000, 100), &[A, LEFT]), g(-2000, 100));
    }

    #[test]
    fn recenters_when_monitor_is_gone() {
        assert_eq!(restore(g(-2000, 100), &[A]), g(360, 190));
        assert_eq!(restore(g(-32000, -32000), &[A]), g(360, 190));
        // 標題列在螢幕上緣外面，抓不到
        assert_eq!(restore(g(100, -300), &[A]).y, 190);
    }

    #[test]
    fn shrinks_to_smaller_monitor_and_keeps_maximized() {
        let big = Geometry { x: 5000, y: 0, width: 3000, height: 2000, is_maximized: true };
        let r = restore(big, &[A]);
        assert_eq!((r.x, r.y, r.width, r.height, r.is_maximized), (0, 0, 1920, 1080, true));
    }

    #[test]
    fn no_monitor_info_leaves_it_alone() {
        assert_eq!(restore(g(5, 5), &[]), g(5, 5));
    }
}
