//! 按鍵該送給誰：前景視窗裡，正有焦點的那個遠端畫面。其他分頁和視窗一律收不到。
//!
//! 換人時的順序固定：舊的先收到所有「放開」，再解除鎖定，然後才輪到新的。
use crate::capture::{Capture, Input, Profile, RemoteKey};
use std::{
    collections::{HashMap, HashSet},
    sync::{mpsc::Sender, Arc},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lock {
    /// 沒有焦點，或這台主機關掉了攔截
    Off,
    On,
    /// 使用者用右 Ctrl 臨時釋放
    Released,
}

#[derive(Debug, PartialEq)]
pub enum Out {
    Keys(Arc<str>, Vec<RemoteKey>),
    Lock { label: Arc<str>, lock: Lock, toggled: bool },
    /// 切到下一個（true）或上一個分頁
    Step(bool),
}

struct Session {
    window: String,
    enabled: bool,
}

pub struct Router {
    capture: Capture,
    sessions: HashMap<Arc<str>, Session>,
    /// 每個視窗裡，最後拿到焦點的畫面
    focused: HashMap<String, String>,
    fullscreen: HashSet<String>,
    foreground: Option<String>,
    active: Option<Arc<str>>,
    /// 作業系統的鉤子有沒有掛上
    hooked: bool,
    /// 剛按了 Ctrl+Tab，下一次換人要留著「已釋放」
    stepping: bool,
    out: Sender<Out>,
}

impl Router {
    pub fn new(profile: Profile, out: Sender<Out>) -> Self {
        Self {
            capture: Capture::new(profile),
            sessions: HashMap::new(),
            focused: HashMap::new(),
            fullscreen: HashSet::new(),
            foreground: None,
            active: None,
            hooked: false,
            stepping: false,
            out,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn attach(&mut self, label: &str, window: &str, enabled: bool) {
        self.sessions.insert(label.into(), Session { window: window.into(), enabled });
        self.refresh();
    }

    pub fn detach(&mut self, label: &str) {
        self.sessions.remove(label);
        self.focused.retain(|_, l| l != label);
        self.refresh();
    }

    /// 分頁被拉成獨立視窗，或放回主視窗。
    pub fn relocate(&mut self, label: &str, window: &str) {
        let Some(s) = self.sessions.get_mut(label) else { return };
        if s.window != window {
            s.window = window.into();
            self.focused.retain(|_, l| l != label);
            self.refresh();
        }
    }

    pub fn set_enabled(&mut self, label: &str, on: bool) {
        let Some(s) = self.sessions.get_mut(label) else { return };
        s.enabled = on;
        if self.active() == Some(label) {
            let ups = self.capture.set_enabled(on);
            self.emit(ups);
            self.report(false);
        }
    }

    pub fn set_fullscreen(&mut self, window: &str, on: bool) {
        if on { self.fullscreen.insert(window.into()) } else { self.fullscreen.remove(window) };
        self.environment();
    }

    /// 視窗裡的某個畫面拿到焦點。不是遠端畫面也要說，例如左邊的主機列表。
    pub fn focus(&mut self, window: &str, label: &str) {
        if self.focused.get(window).is_none_or(|l| l != label) {
            self.focused.insert(window.into(), label.into());
        }
        self.refresh();
    }

    /// 現在在前景的是我們的哪個視窗；別的程式在前景就是 None。
    pub fn foreground(&mut self, window: Option<&str>) {
        if self.foreground.as_deref() != window {
            self.foreground = window.map(str::to_owned);
        }
        self.refresh();
    }

    pub fn is_foreground(&self, window: &str) -> bool {
        self.foreground.as_deref() == Some(window)
    }

    /// 需不需要掛鉤子
    pub fn wants_hook(&self) -> bool {
        self.target().is_some()
    }

    pub fn hooked(&mut self, on: bool) {
        if self.hooked == on {
            return;
        }
        self.hooked = on;
        if !on {
            let ups = self.capture.reset();
            self.emit(ups);
        }
        self.report(false);
    }

    /// 鉤子的本體。只查表和丟進佇列。回傳 true 表示不讓本機看到。
    pub fn key(&mut self, input: Input) -> bool {
        if self.active.is_none() {
            return false;
        }
        let verdict = self.capture.handle(input);
        self.emit(verdict.send);
        if verdict.locked.is_some() {
            self.report(true);
        }
        if let Some(forward) = verdict.step {
            self.stepping = true;
            let _ = self.out.send(Out::Step(forward));
        }
        verdict.block
    }

    fn target(&self) -> Option<&Arc<str>> {
        let window = self.foreground.as_ref()?;
        let (label, s) = self.sessions.get_key_value(self.focused.get(window)?.as_str())?;
        (s.window == *window).then_some(label)
    }

    fn refresh(&mut self) {
        let target = self.target().cloned();
        if target == self.active {
            return self.environment();
        }
        let carry = std::mem::take(&mut self.stepping);
        let next = target.as_ref().and_then(|l| self.sessions.get(l)).map(|s| s.enabled);
        let ups = match next {
            Some(enabled) if self.active.is_some() => self.capture.switch(enabled, carry),
            Some(enabled) => {
                self.capture.focus(enabled);
                Vec::new()
            }
            None => self.capture.reset(),
        };
        self.emit(ups);
        self.lock(Lock::Off, false);
        self.active = target;
        self.environment();
        self.report(false);
    }

    fn environment(&mut self) {
        let Some(s) = self.active.as_ref().and_then(|l| self.sessions.get(l)) else { return };
        let full = self.fullscreen.contains(&s.window);
        // 全螢幕時看不到分頁列，Ctrl+Tab 就不拿來切換
        let tabs = !full && self.sessions.values().filter(|o| o.window == s.window).count() > 1;
        self.capture.set_fullscreen(full);
        self.capture.set_tabs(tabs);
    }

    fn emit(&self, keys: Vec<RemoteKey>) {
        if let (false, Some(label)) = (keys.is_empty(), &self.active) {
            let _ = self.out.send(Out::Keys(label.clone(), keys));
        }
    }

    fn lock(&self, lock: Lock, toggled: bool) {
        if let Some(label) = self.active.clone() {
            let _ = self.out.send(Out::Lock { label, lock, toggled });
        }
    }

    fn report(&self, toggled: bool) {
        let Some(s) = self.active.as_ref().and_then(|l| self.sessions.get(l)) else { return };
        let lock = match (s.enabled && self.hooked, self.capture.locked()) {
            (false, _) => Lock::Off,
            (true, true) => Lock::On,
            (true, false) => Lock::Released,
        };
        self.lock(lock, toggled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Code;
    use std::sync::mpsc::{channel, Receiver};

    /// 主視窗 main 有 A、B 兩個分頁和左邊的列表 hub；W 是獨立視窗裡的 C。
    struct Rig {
        r: Router,
        rx: Receiver<Out>,
        t: u64,
        os: Vec<Code>,
        remote: HashMap<String, Vec<Code>>,
        lock: HashMap<String, Lock>,
        /// 照順序記下每個分頁收到的東西
        log: Vec<String>,
        steps: Vec<bool>,
    }

    impl Rig {
        fn new() -> Self {
            let (tx, rx) = channel();
            let mut r = Router::new(Profile::Windows, tx);
            r.attach("A", "main", true);
            r.attach("B", "main", true);
            r.attach("C", "W", true);
            r.focus("W", "C");
            r.focus("main", "A");
            r.foreground(Some("main"));
            r.hooked(true);
            let mut rig = Self { r, rx, t: 1000, os: vec![], remote: HashMap::new(), lock: HashMap::new(), log: vec![], steps: vec![] };
            rig.drain();
            rig.log.clear();
            rig
        }
        fn drain(&mut self) {
            while let Ok(out) = self.rx.try_recv() {
                match out {
                    Out::Keys(l, keys) => {
                        for k in keys {
                            let held = self.remote.entry(l.to_string()).or_default();
                            held.retain(|c| *c != k.code);
                            if k.down {
                                held.push(k.code);
                            }
                            self.log.push(format!("{l} {}{}", if k.down { "+" } else { "-" }, k.code));
                        }
                    }
                    Out::Lock { label, lock, .. } => {
                        self.log.push(format!("{label} {lock:?}"));
                        self.lock.insert(label.to_string(), lock);
                    }
                    Out::Step(f) => self.steps.push(f),
                }
            }
        }
        fn key(&mut self, code: Code, down: bool) -> bool {
            self.t += 30;
            let block = self.r.key(Input { code: Some(code), down, at_ms: self.t, os_down: self.os.contains(&code) });
            if !block {
                self.os.retain(|c| *c != code);
                if down {
                    self.os.push(code);
                }
            }
            self.drain();
            block
        }
        fn tap(&mut self, code: Code) {
            self.key(code, true);
            self.key(code, false);
        }
        fn focus(&mut self, w: &str, l: &str) {
            self.r.focus(w, l);
            self.drain();
        }
        fn front(&mut self, w: Option<&str>) {
            self.r.foreground(w);
            self.drain();
        }
        fn held(&self, l: &str) -> usize {
            self.remote.get(l).map_or(0, Vec::len)
        }
        fn clean(&self) {
            assert!(self.os.is_empty(), "本機卡鍵 {:?}", self.os);
            assert!(self.remote.values().all(Vec::is_empty), "遠端卡鍵 {:?}", self.remote);
        }
    }

    #[test]
    fn only_the_focused_tab_gets_keys() {
        let mut r = Rig::new();
        r.tap("MetaLeft");
        r.focus("main", "B");
        r.log.clear();
        r.tap("MetaLeft");
        assert_eq!(r.log, ["B +MetaLeft", "B -MetaLeft"]);
        r.clean();
    }

    #[test]
    fn switching_releases_the_old_tab_before_the_new_one_locks() {
        let mut r = Rig::new();
        r.key("MetaLeft", true);
        r.key("KeyR", true);
        r.key("ShiftLeft", true);
        assert_eq!(r.held("A"), 3);
        r.log.clear();
        r.focus("main", "B");
        // 一般鍵先放，再放修飾鍵；舊的全部放完、解鎖，新的才鎖定
        assert_eq!(r.log[0], "A -KeyR");
        assert_eq!(r.log[3..], ["A Off", "B On"]);
        // 手還按著：放開和連發都不能跑到新分頁，也不能漏給本機
        r.log.clear();
        assert!(r.key("KeyR", true) && r.key("MetaLeft", true));
        r.key("KeyR", false);
        r.key("ShiftLeft", false);
        r.key("MetaLeft", false);
        assert_eq!(r.log, Vec::<String>::new());
        r.clean();
    }

    #[test]
    fn list_transfer_window_and_other_apps_get_nothing_captured() {
        let mut r = Rig::new();
        r.key("AltLeft", true);
        r.focus("main", "hub");
        assert_eq!(r.r.active(), None);
        assert_eq!(r.lock["A"], Lock::Off);
        r.log.clear();
        r.key("AltLeft", false);
        r.tap("MetaLeft");
        r.focus("main", "A");
        r.front(Some("transfers"));
        r.tap("MetaLeft");
        r.front(None);
        r.tap("MetaLeft");
        assert!(r.log.iter().all(|l| !l.contains("Meta")), "{:?}", r.log);
        assert!(!r.r.wants_hook());
        r.clean();
    }

    #[test]
    fn window_and_tab_keep_their_own_focus() {
        let mut r = Rig::new();
        r.front(Some("W"));
        assert_eq!(r.r.active(), Some("C"));
        // 背景視窗裡的焦點變化不會搶走按鍵
        r.focus("main", "B");
        assert_eq!(r.r.active(), Some("C"));
        r.front(Some("main"));
        assert_eq!(r.r.active(), Some("B"));
    }

    #[test]
    fn detach_and_reattach_keep_the_session_and_release_keys() {
        let mut r = Rig::new();
        r.key("MetaLeft", true);
        r.r.relocate("A", "A-window");
        r.drain();
        assert_eq!(r.held("A"), 0);
        assert_eq!(r.r.active(), None);
        r.focus("A-window", "A");
        r.front(Some("A-window"));
        r.key("MetaLeft", false);
        r.log.clear();
        r.tap("MetaLeft");
        assert_eq!(r.log, ["A +MetaLeft", "A -MetaLeft"]);
        r.r.relocate("A", "main");
        r.focus("main", "A");
        r.front(Some("main"));
        assert_eq!(r.r.active(), Some("A"));
        r.clean();
    }

    #[test]
    fn closing_the_active_tab() {
        let mut r = Rig::new();
        r.key("MetaLeft", true);
        r.r.detach("A");
        r.drain();
        assert_eq!(r.r.active(), None);
        r.focus("main", "B");
        r.key("MetaLeft", false);
        r.remote.clear(); // A 的網頁已經關掉
        r.log.clear();
        r.tap("MetaLeft");
        assert_eq!(r.log.len(), 2);
        r.clean();
    }

    #[test]
    fn ctrl_tab_is_remote_until_released() {
        let mut r = Rig::new();
        r.key("ControlLeft", true);
        assert!(!r.key("Tab", true), "鎖定時交給網頁送去遠端");
        r.key("Tab", false);
        r.key("ControlLeft", false);
        assert!(r.steps.is_empty());

        r.tap("ControlRight");
        r.tap("ControlRight");
        assert_eq!(r.lock["A"], Lock::Released);
        r.key("ControlLeft", true);
        assert!(r.key("Tab", true));
        assert!(r.key("Tab", true), "自動連發不會一直換");
        assert_eq!(r.steps, [true]);
        r.focus("main", "B");
        assert_eq!((r.lock["A"], r.lock["B"]), (Lock::Off, Lock::Released));
        assert!(r.key("Tab", false));
        // Ctrl 沒放，再按一次 Shift+Tab 可以接著切
        r.key("ShiftLeft", true);
        assert!(r.key("Tab", true));
        assert_eq!(r.steps, [true, false]);
        r.key("Tab", false);
        r.focus("main", "A");
        r.key("ShiftLeft", false);
        r.key("ControlLeft", false);
        // 用滑鼠點別的地方再回來，重新鎖定
        r.focus("main", "hub");
        r.focus("main", "A");
        assert_eq!(r.lock["A"], Lock::On);
        r.clean();
    }

    #[test]
    fn single_tab_or_fullscreen_leaves_ctrl_tab_alone() {
        let mut r = Rig::new();
        r.r.set_fullscreen("main", true);
        r.tap("ControlRight");
        r.tap("ControlRight");
        r.key("ControlLeft", true);
        assert!(!r.key("Tab", true));
        r.key("Tab", false);
        r.key("ControlLeft", false);
        r.r.set_fullscreen("main", false);
        r.r.detach("B");
        r.key("ControlLeft", true);
        assert!(!r.key("Tab", true));
        r.key("Tab", false);
        r.key("ControlLeft", false);
        assert!(r.steps.is_empty());
        r.clean();
    }

    #[test]
    fn losing_the_hook_releases_and_unlocks() {
        let mut r = Rig::new();
        r.key("MetaLeft", true);
        r.r.hooked(false);
        r.drain();
        assert_eq!((r.held("A"), r.lock["A"]), (0, Lock::Off));
    }

    /// 亂切分頁、亂換視窗、亂按鍵，最後全部放手，兩邊都不能留下按著的鍵。
    #[test]
    fn random_switching_never_leaves_a_key_down() {
        const KEYS: [Code; 9] =
            ["MetaLeft", "AltLeft", "ControlLeft", "ControlRight", "ShiftLeft", "Tab", "KeyD", "Escape", "ArrowUp"];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % n
        };
        for round in 0..2000 {
            let mut r = Rig::new();
            let mut finger = [false; KEYS.len()];
            for _ in 0..60 {
                match next(12) {
                    0 => r.focus("main", ["A", "B", "hub"][next(3)]),
                    1 => r.front([Some("main"), Some("W"), Some("transfers"), None][next(4)]),
                    2 => {
                        r.r.set_enabled(["A", "B", "C"][next(3)], next(3) > 0);
                        r.drain();
                    }
                    3 => {
                        r.r.relocate("B", ["main", "W2"][next(2)]);
                        r.drain();
                    }
                    _ => {
                        let i = next(KEYS.len());
                        finger[i] = !finger[i];
                        r.key(KEYS[i], finger[i]);
                    }
                }
                // 沒有焦點的分頁，任何時候都不能有按著的鍵
                for l in ["A", "B", "C"] {
                    assert!(r.r.active() == Some(l) || r.held(l) == 0, "第 {round} 輪：{l} 卡鍵");
                }
            }
            for (i, down) in finger.iter().enumerate() {
                if *down {
                    r.key(KEYS[i], false);
                }
            }
            r.clean();
        }
    }
}
