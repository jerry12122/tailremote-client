//! 給 tests/tabs.mjs 用：用真的分配規則跑幾段「按著鍵切分頁」，每行印出一段要送進哪個分頁的程式碼。
use std::sync::mpsc;
use trc_core::{
    capture::{Input, Profile},
    inject,
    keys::Code,
    router::{Lock, Out, Router},
};

struct Run {
    r: Router,
    rx: mpsc::Receiver<Out>,
    t: u64,
    down: Vec<Code>,
}

impl Run {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let mut r = Router::new(Profile::Windows, tx);
        r.attach("A", "main", true);
        r.attach("B", "main", true);
        r.foreground(Some("main"));
        r.hooked(true);
        let mut run = Self { r, rx, t: 0, down: vec![] };
        run.focus("A");
        run
    }
    fn key(&mut self, code: Code, down: bool) {
        self.t += 20;
        let os_down = self.down.contains(&code);
        if self.r.key(Input { code: Some(code), down, at_ms: self.t, os_down }) {
            // 攔下來的鍵，作業系統不會知道
        } else if down && !os_down {
            self.down.push(code);
        } else if !down {
            self.down.retain(|c| *c != code);
        }
        self.flush();
    }
    fn focus(&mut self, label: &str) {
        self.r.focus("main", label);
        self.flush();
    }
    fn flush(&mut self) {
        while let Ok(out) = self.rx.try_recv() {
            match out {
                Out::Keys(label, keys) => println!("{label}\t{}", inject::keys_script(&keys)),
                Out::Lock { label, lock, toggled: true } => println!("{label}\t{}", inject::locked_script(lock == Lock::On)),
                Out::Lock { .. } => {}
                Out::Step(forward) => println!("step\t{forward}"),
            }
        }
    }
}

fn main() {
    println!("#\t按著 Alt+Tab 切分頁");
    let mut r = Run::new();
    r.key("AltLeft", true);
    r.key("Tab", true);
    r.focus("B");
    r.key("Tab", true); // 手還沒放，作業系統會一直重複送
    r.key("AltLeft", true);
    r.key("Tab", false);
    r.key("AltLeft", false);
    r.key("MetaLeft", true);
    r.key("MetaLeft", false);

    println!("#\t焦點回到主機列表");
    let mut r = Run::new();
    r.key("MetaLeft", true);
    r.focus("hub");
    r.key("MetaLeft", false);
    r.key("AltLeft", true);
    r.key("Tab", true);
    r.key("Tab", false);
    r.key("AltLeft", false);

    println!("#\t釋放後用 Ctrl+Tab 換分頁");
    let mut r = Run::new();
    for _ in 0..2 {
        r.key("ControlRight", true);
        r.key("ControlRight", false);
    }
    r.key("ControlLeft", true);
    r.key("Tab", true);
    r.focus("B");
    r.key("Tab", false);
    r.key("ControlLeft", false);

    println!("#\t亂按亂切");
    const KEYS: [Code; 6] = ["MetaLeft", "AltLeft", "ShiftLeft", "Tab", "Escape", "ArrowUp"];
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 20) as usize % n
    };
    let mut r = Run::new();
    let mut finger = [false; KEYS.len()];
    for _ in 0..1500 {
        if next(5) == 0 {
            r.focus(["A", "B", "hub"][next(3)]);
        } else {
            let i = next(KEYS.len());
            finger[i] = !finger[i];
            r.key(KEYS[i], finger[i]);
        }
    }
    for (i, down) in finger.iter().enumerate() {
        if *down {
            r.key(KEYS[i], false);
        }
    }
}
