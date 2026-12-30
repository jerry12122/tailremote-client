//! 按鍵攔截的狀態機。
//!
//! 三條不變量，按鍵不會卡在任何一邊就靠它們：
//! 1. 放開一定跟按下走同一條路。按下時交給本機的，放開也交給本機；按下時送去遠端的，放開也送去遠端。
//! 2. 只要有一個修飾鍵走遠端，同時按的其他鍵也走遠端，順序才不會亂。
//! 3. 失焦、釋放、安全桌面（Ctrl+Alt+Del、UAC）發生時，走遠端的鍵全部補送「放開」。

use crate::keys::{always_local, modifier_bit, Code, ALT, CTRL, META, SHIFT};

/// 連按兩下的最大間隔（第一下放開 → 第二下按下），也是單下按住的上限。
pub const DOUBLE_TAP_MS: u64 = 400;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    Windows,
    Mac,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Route {
    /// 交給本機（WebView 會自己收到）
    Local,
    /// 攔下並轉送遠端
    Remote,
    /// 已經補送過放開，等使用者真的放手
    Swallow,
}

#[derive(Clone, Copy, Debug)]
pub struct Input {
    pub code: Option<Code>,
    pub down: bool,
    pub at_ms: u64,
    /// 作業系統認為這個鍵「在這個事件之前」就已經按著
    pub os_down: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemoteKey {
    pub code: Code,
    pub down: bool,
    pub repeat: bool,
    pub mods: u8,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// true：不讓本機作業系統看到
    pub block: bool,
    /// 依序送給遠端
    pub send: Vec<RemoteKey>,
    /// 這一下切換了鎖定狀態（Some(true) = 剛鎖定）
    pub locked: Option<bool>,
    /// 釋放之後按了 Ctrl+Tab：Some(true) = 下一個分頁，Some(false) = 上一個
    pub step: Option<bool>,
}

pub struct Capture {
    profile: Profile,
    held: Vec<(Code, Route)>,
    enabled: bool,
    escaped: bool,
    fullscreen: bool,
    /// 視窗裡有別的分頁可以切換
    tabs: bool,
    tap: Option<Tap>,
}

#[derive(Clone, Copy)]
struct Tap {
    code: Code,
    pressed: u64,
    released: Option<u64>,
}

impl Capture {
    pub fn new(profile: Profile) -> Self {
        Self { profile, held: Vec::with_capacity(8), enabled: false, escaped: false, fullscreen: false, tabs: false, tap: None }
    }

    /// 遠端視窗取得焦點。上一次的臨時釋放到此為止，重新鎖定。
    pub fn focus(&mut self, enabled: bool) {
        self.held.clear();
        self.tap = None;
        self.enabled = enabled;
        self.escaped = false;
    }

    /// 直接從一個遠端畫面換到另一個，鉤子沒有中斷。手還按著的鍵先替舊的放開，之後的連發和放開都吞掉，
    /// 不會跑到新的那邊。`keep_released`：用 Ctrl+Tab 切換時留著「已釋放」，才能連續切換。
    pub fn switch(&mut self, enabled: bool, keep_released: bool) -> Vec<RemoteKey> {
        let ups = self.release_remote();
        self.tap = None;
        self.enabled = enabled;
        self.escaped &= keep_released;
        ups
    }

    /// 失焦或畫面被安全桌面蓋住。回傳要補送的放開事件。
    pub fn reset(&mut self) -> Vec<RemoteKey> {
        let ups = self.release_remote();
        self.held.clear();
        self.tap = None;
        ups
    }

    pub fn set_enabled(&mut self, enabled: bool) -> Vec<RemoteKey> {
        self.enabled = enabled;
        self.escaped = false;
        if enabled { Vec::new() } else { self.release_remote() }
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        self.fullscreen = on;
    }

    pub fn set_tabs(&mut self, on: bool) {
        self.tabs = on;
    }

    pub fn locked(&self) -> bool {
        self.enabled && !self.escaped
    }

    pub fn handle(&mut self, input: Input) -> Verdict {
        let Some(code) = input.code else { return Verdict::default() };
        let known = self.held.iter().position(|(c, _)| *c == code);

        if !input.down {
            let route = known.map(|i| self.held.swap_remove(i).1);
            self.note_tap_up(code, input.at_ms);
            return match route {
                Some(Route::Remote) => Verdict {
                    block: true,
                    send: vec![RemoteKey { code, down: false, repeat: false, mods: self.mods() }],
                    ..Default::default()
                },
                Some(Route::Swallow) => Verdict { block: true, ..Default::default() },
                Some(Route::Local) | None => Verdict::default(),
            };
        }

        if let Some(i) = known {
            // 自動連發：照第一下的路走
            return match self.held[i].1 {
                Route::Remote => Verdict {
                    block: true,
                    send: vec![RemoteKey { code, down: true, repeat: true, mods: self.mods() }],
                    ..Default::default()
                },
                Route::Swallow => Verdict { block: true, ..Default::default() },
                Route::Local => Verdict::default(),
            };
        }

        if input.os_down {
            // 本機早就知道它按著（例如用 Win+1 切過來，Win 還沒放）。攔下放開會讓本機卡鍵。
            self.held.push((code, Route::Local));
            return Verdict::default();
        }

        if self.enabled && self.is_double_tap(code, input.at_ms) {
            self.escaped = !self.escaped;
            let send = self.release_remote();
            // 逃生鍵走本機：網頁會看到成對的按下和放開
            let route = if self.profile == Profile::Mac && code == "MetaRight" { Route::Swallow } else { Route::Local };
            self.held.push((code, route));
            return Verdict { block: route == Route::Swallow, send, locked: Some(!self.escaped), step: None };
        }

        // 鎖定時 Ctrl+Tab 要給遠端；釋放之後才用來切換本機的分頁
        if self.tabs && self.escaped && code == "Tab" && self.mods() & (CTRL | ALT | META) == CTRL {
            self.held.push((code, Route::Swallow));
            return Verdict { block: true, step: Some(self.mods() & SHIFT == 0), ..Default::default() };
        }

        if self.locked() && self.wants(code) {
            self.held.push((code, Route::Remote));
            return Verdict {
                block: true,
                send: vec![RemoteKey { code, down: true, repeat: false, mods: self.mods() }],
                ..Default::default()
            };
        }
        self.held.push((code, Route::Local));
        Verdict::default()
    }

    fn wants(&self, code: Code) -> bool {
        if always_local(code) {
            return false;
        }
        let bit = modifier_bit(code);
        let mods = self.mods();
        if self.fullscreen && code == "Escape" {
            return true; // 不然瀏覽器會拿 Esc 去退出全螢幕
        }
        match self.profile {
            Profile::Windows => {
                bit & (ALT | META) != 0
                    || self.remote_modifier_held()
                    || (code == "Escape" && mods & CTRL != 0)
                    || code == "PrintScreen"
            }
            Profile::Mac => {
                if code == "KeyV" && mods == META {
                    return false; // 要讓 WebView 產生真正的 paste 事件，才帶得過去本機剪貼簿
                }
                bit & META != 0
                    || self.remote_modifier_held()
                    || (mods & CTRL != 0
                        && mods & META == 0
                        && (code.starts_with("Arrow") || code == "Space" || is_function_key(code)))
            }
        }
    }

    fn remote_modifier_held(&self) -> bool {
        self.held.iter().any(|(c, r)| *r == Route::Remote && modifier_bit(c) != 0)
    }

    fn mods(&self) -> u8 {
        self.held
            .iter()
            .filter(|(_, r)| *r != Route::Swallow)
            .fold(0, |m, (c, _)| m | modifier_bit(c))
    }

    /// 一般鍵先放、修飾鍵後放，遠端才不會多跑出一個單獨的字。
    fn release_remote(&mut self) -> Vec<RemoteKey> {
        let mut codes: Vec<Code> = Vec::new();
        for (code, route) in self.held.iter_mut() {
            if *route == Route::Remote {
                *route = Route::Swallow;
                codes.push(code);
            }
        }
        codes.sort_by_key(|c| modifier_bit(c) != 0);
        codes.into_iter().map(|code| RemoteKey { code, down: false, repeat: false, mods: 0 }).collect()
    }

    fn is_escape_key(&self, code: Code) -> bool {
        // MacBook 沒有右 Ctrl，所以 macOS 多認一個右 Command
        code == "ControlRight" || (self.profile == Profile::Mac && code == "MetaRight")
    }

    fn is_double_tap(&mut self, code: Code, now: u64) -> bool {
        if !self.is_escape_key(code) {
            self.tap = None;
            return false;
        }
        if let Some(Tap { code: prev, pressed, released: Some(up) }) = self.tap {
            if prev == code
                && up.saturating_sub(pressed) <= DOUBLE_TAP_MS
                && now.saturating_sub(up) <= DOUBLE_TAP_MS
            {
                self.tap = None;
                return true;
            }
        }
        self.tap = Some(Tap { code, pressed: now, released: None });
        false
    }

    fn note_tap_up(&mut self, code: Code, now: u64) {
        if let Some(tap) = &mut self.tap {
            if tap.code == code && tap.released.is_none() {
                tap.released = Some(now);
            }
        }
    }
}

fn is_function_key(code: Code) -> bool {
    code.len() <= 3 && code.starts_with('F') && code[1..].bytes().all(|b| b.is_ascii_digit())
}

/// 給標題列和日誌用；不含任何按鍵內容。
pub fn describe_mods(mods: u8) -> String {
    [(CTRL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift"), (META, "Meta")]
        .iter()
        .filter(|(b, _)| mods & b != 0)
        .map(|(_, n)| *n)
        .collect::<Vec<_>>()
        .join("+")
}


#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        c: Capture,
        t: u64,
        /// 本機作業系統眼中按著的鍵
        os: Vec<Code>,
        /// 遠端眼中按著的鍵
        remote: Vec<Code>,
    }

    impl Rig {
        fn new(profile: Profile) -> Self {
            let mut c = Capture::new(profile);
            c.focus(true);
            Self { c, t: 1000, os: vec![], remote: vec![] }
        }
        fn apply(&mut self, keys: &[RemoteKey]) {
            for k in keys {
                self.remote.retain(|c| *c != k.code);
                if k.down {
                    self.remote.push(k.code);
                }
            }
        }
        fn key(&mut self, code: Code, down: bool) -> Verdict {
            self.t += 30;
            let v = self.c.handle(Input { code: Some(code), down, at_ms: self.t, os_down: self.os.contains(&code) });
            if !v.block {
                self.os.retain(|c| *c != code);
                if down {
                    self.os.push(code);
                }
            }
            let send: Vec<_> = v.send.clone();
            self.apply(&send);
            v
        }
        fn tap(&mut self, code: Code) -> Verdict {
            let v = self.key(code, true);
            self.key(code, false);
            v
        }
        fn clean(&self) {
            assert!(self.os.is_empty(), "本機卡鍵 {:?}", self.os);
            assert!(self.remote.is_empty(), "遠端卡鍵 {:?}", self.remote);
        }
    }

    #[test]
    fn win_key_goes_remote_only() {
        let mut r = Rig::new(Profile::Windows);
        let v = r.key("MetaLeft", true);
        assert!(v.block);
        assert_eq!(v.send, [RemoteKey { code: "MetaLeft", down: true, repeat: false, mods: META }]);
        let v = r.key("MetaLeft", false);
        assert!(v.block);
        assert_eq!(v.send, [RemoteKey { code: "MetaLeft", down: false, repeat: false, mods: 0 }]);
        r.clean();
    }

    #[test]
    fn alt_tab_is_ordered_and_blocked() {
        let mut r = Rig::new(Profile::Windows);
        let mut out = vec![];
        for (c, d) in [("AltLeft", true), ("Tab", true), ("Tab", false), ("Tab", true), ("Tab", false), ("AltLeft", false)] {
            let v = r.key(c, d);
            assert!(v.block, "{c}");
            out.extend(v.send);
        }
        assert_eq!(out.iter().map(|k| (k.code, k.down, k.mods)).collect::<Vec<_>>(), [
            ("AltLeft", true, ALT),
            ("Tab", true, ALT),
            ("Tab", false, ALT),
            ("Tab", true, ALT),
            ("Tab", false, ALT),
            ("AltLeft", false, 0),
        ]);
        r.clean();
    }

    #[test]
    fn spec_hotkeys_on_windows() {
        for chord in [
            vec!["AltLeft", "Escape"],
            vec!["AltLeft", "F4"],
            vec!["MetaLeft", "KeyD"],
            vec!["MetaRight", "ArrowLeft"],
            vec!["AltLeft", "Space"],
            vec!["MetaLeft", "ShiftLeft", "KeyS"],
        ] {
            let mut r = Rig::new(Profile::Windows);
            for c in &chord {
                assert!(r.key(c, true).block, "{chord:?} {c}");
            }
            assert_eq!(r.remote, chord);
            for c in chord.iter().rev() {
                r.key(c, false);
            }
            r.clean();
        }
    }

    #[test]
    fn ctrl_esc_and_task_manager() {
        let mut r = Rig::new(Profile::Windows);
        assert!(!r.key("ControlLeft", true).block);
        assert!(!r.key("ShiftLeft", true).block);
        let v = r.key("Escape", true);
        assert!(v.block);
        assert_eq!(v.send[0].mods, CTRL | SHIFT);
        for c in ["Escape", "ShiftLeft", "ControlLeft"] {
            r.key(c, false);
        }
        r.clean();
    }

    #[test]
    fn ordinary_typing_and_ctrl_v_stay_native() {
        let mut r = Rig::new(Profile::Windows);
        for c in ["KeyA", "Enter", "F5", "Tab", "Escape", "CapsLock"] {
            let v = r.tap(c);
            assert!(!v.block && v.send.is_empty(), "{c}");
        }
        r.key("ControlLeft", true);
        assert!(!r.key("KeyV", true).block);
        r.key("KeyV", false);
        r.key("ControlLeft", false);
        r.clean();
    }

    #[test]
    fn release_order_does_not_strand_keys() {
        // Ctrl 先按（本機）、Alt 後按（遠端），再用各種順序放開
        let mut r = Rig::new(Profile::Windows);
        r.key("ControlLeft", true);
        r.key("AltLeft", true);
        r.key("KeyX", true);
        assert!(!r.key("ControlLeft", false).block, "本機按下的 Ctrl 必須由本機放開");
        r.key("AltLeft", false);
        assert!(r.key("KeyX", false).block);
        r.clean();
    }

    #[test]
    fn ctrl_pressed_inside_alt_chord_keeps_following_keys_remote() {
        let mut r = Rig::new(Profile::Windows);
        r.key("AltLeft", true);
        r.key("ControlLeft", true);
        r.key("AltLeft", false);
        let v = r.key("KeyC", true);
        assert!(v.block);
        assert_eq!(v.send[0].mods, CTRL);
        r.key("KeyC", false);
        r.key("ControlLeft", false);
        r.clean();
    }

    #[test]
    fn autorepeat_follows_first_press() {
        let mut r = Rig::new(Profile::Windows);
        r.key("AltLeft", true);
        let v = r.key("AltLeft", true);
        assert!(v.block && v.send[0].repeat);
        r.key("AltLeft", false);
        r.clean();
    }

    #[test]
    fn double_right_ctrl_releases_then_relocks() {
        let mut r = Rig::new(Profile::Windows);
        assert_eq!(r.tap("ControlRight").locked, None);
        assert_eq!(r.tap("ControlRight").locked, Some(false));
        assert!(!r.c.locked());
        assert!(!r.tap("MetaLeft").block, "釋放後 Win 鍵要回到本機");
        assert_eq!(r.tap("ControlRight").locked, None);
        assert_eq!(r.tap("ControlRight").locked, Some(true));
        assert!(r.tap("MetaLeft").block);
        r.clean();
    }

    #[test]
    fn slow_or_interrupted_taps_do_not_release() {
        let mut r = Rig::new(Profile::Windows);
        r.tap("ControlRight");
        r.t += 1000;
        assert_eq!(r.tap("ControlRight").locked, None);
        r.t += 1000;
        r.tap("ControlRight");
        r.tap("KeyA");
        assert_eq!(r.tap("ControlRight").locked, None);
        // 右 Ctrl 按住不放當修飾鍵用，不算點一下
        r.t += 1000;
        r.key("ControlRight", true);
        r.t += 900;
        r.key("ControlRight", false);
        assert_eq!(r.tap("ControlRight").locked, None);
        r.clean();
    }

    #[test]
    fn escape_works_while_alt_is_held() {
        let mut r = Rig::new(Profile::Windows);
        r.key("AltLeft", true);
        r.tap("ControlRight");
        let v = r.key("ControlRight", true);
        assert_eq!(v.locked, Some(false));
        assert!(r.remote.is_empty(), "釋放當下遠端就不該再有按著的鍵: {:?}", r.remote);
        r.key("ControlRight", false);
        assert!(r.key("AltLeft", false).block, "本機沒看過 Alt 按下，放開也不該漏出去");
        r.clean();
    }

    #[test]
    fn blur_releases_remote_and_next_press_is_fresh() {
        let mut r = Rig::new(Profile::Windows);
        r.key("ControlLeft", true);
        r.key("AltLeft", true);
        r.key("KeyD", true);
        let ups = r.c.reset(); // 例如 Ctrl+Alt+Del 切到安全桌面
        assert_eq!(ups.iter().map(|k| k.code).collect::<Vec<_>>(), ["KeyD", "AltLeft"]);
        r.apply(&ups);
        r.os.clear();
        r.c.focus(true);
        assert!(r.tap("AltLeft").block);
        r.clean();
    }

    #[test]
    fn key_already_down_in_os_is_never_captured() {
        // 用 Win+1 切進遠端視窗，Win 還按著並自動連發
        let mut r = Rig::new(Profile::Windows);
        r.os.push("MetaLeft");
        assert!(!r.key("MetaLeft", true).block);
        assert!(!r.key("MetaLeft", false).block);
        assert!(r.tap("MetaLeft").block);
        r.clean();
    }

    #[test]
    fn disabled_window_passes_everything() {
        let mut r = Rig::new(Profile::Windows);
        r.c.focus(false);
        for c in ["MetaLeft", "AltLeft", "ControlRight", "ControlRight"] {
            let v = r.tap(c);
            assert!(!v.block && v.locked.is_none());
        }
        r.clean();
    }

    #[test]
    fn turning_off_mid_chord_releases() {
        let mut r = Rig::new(Profile::Windows);
        r.key("MetaLeft", true);
        let ups = r.c.set_enabled(false);
        r.apply(&ups);
        assert!(r.remote.is_empty());
        r.key("MetaLeft", false);
        r.clean();
    }

    #[test]
    fn fullscreen_esc() {
        let mut r = Rig::new(Profile::Windows);
        r.c.set_fullscreen(true);
        assert!(r.tap("Escape").block);
        r.c.set_fullscreen(false);
        assert!(!r.tap("Escape").block);
    }

    #[test]
    fn mac_hotkeys() {
        for chord in [["MetaLeft", "Tab"], ["MetaLeft", "KeyQ"], ["MetaLeft", "KeyW"], ["MetaLeft", "Space"]] {
            let mut r = Rig::new(Profile::Mac);
            assert!(r.key(chord[0], true).block && r.key(chord[1], true).block);
            r.key(chord[1], false);
            r.key(chord[0], false);
            r.clean();
        }
        let mut r = Rig::new(Profile::Mac);
        r.key("ControlLeft", true);
        assert!(r.tap("ArrowUp").block);
        assert!(!r.tap("KeyA").block);
        r.key("ControlLeft", false);
        // Option 要留給本機打特殊字元
        assert!(!r.tap("AltLeft").block);
        r.clean();
    }

    #[test]
    fn mac_cmd_v_stays_native_for_paste() {
        let mut r = Rig::new(Profile::Mac);
        r.key("MetaLeft", true);
        assert!(!r.tap("KeyV").block);
        assert!(r.tap("KeyC").block);
        r.key("MetaLeft", false);
        r.clean();
    }

    #[test]
    fn mac_right_command_double_tap_releases() {
        let mut r = Rig::new(Profile::Mac);
        r.tap("MetaRight");
        assert_eq!(r.tap("MetaRight").locked, Some(false));
        r.clean();
    }

    /// 隨機亂按：每次全部放開後，兩邊都不能留下按著的鍵。
    #[test]
    fn random_mashing_never_strands_a_key() {
        let keys = ["AltLeft", "AltRight", "MetaLeft", "ControlLeft", "ControlRight", "ShiftLeft", "Tab", "Escape", "KeyA", "KeyV", "PrintScreen", "CapsLock"];
        for profile in [Profile::Windows, Profile::Mac] {
            let mut seed = 0x9E37_79B9_7F4A_7C15u64;
            let mut next = |n: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % n as u64) as usize
            };
            for _ in 0..3000 {
                let mut r = Rig::new(profile);
                let mut fingers: Vec<Code> = vec![];
                for _ in 0..40 {
                    let k = keys[next(keys.len())];
                    match next(12) {
                        0 => {
                            let ups = r.c.set_enabled(next(2) == 0);
                            r.apply(&ups);
                        }
                        1 => {
                            // 失焦又回來
                            let ups = r.c.reset();
                            r.apply(&ups);
                            r.c.focus(true);
                        }
                        2 => r.c.set_fullscreen(next(2) == 0),
                        _ if fingers.contains(&k) && next(3) > 0 => {
                            fingers.retain(|c| *c != k);
                            r.key(k, false);
                        }
                        _ => {
                            if !fingers.contains(&k) {
                                fingers.push(k);
                            }
                            r.key(k, true);
                        }
                    }
                }
                for k in fingers {
                    r.key(k, false);
                }
                r.clean();
            }
        }
    }

    #[test]
    fn handling_is_far_below_the_10ms_budget() {
        let mut r = Capture::new(Profile::Windows);
        r.focus(true);
        let start = std::time::Instant::now();
        for i in 0..100_000u64 {
            r.handle(Input { code: Some("AltLeft"), down: i % 2 == 0, at_ms: i, os_down: false });
        }
        assert!(start.elapsed().as_millis() < 1000); // 平均每次 < 0.01 ms
    }
}
