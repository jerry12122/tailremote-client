//! macOS：CGEventTap。需要「輔助使用」權限，而且只有遠端畫面有焦點時才建立。
use core_foundation::runloop::{kCFRunLoopDefaultMode, CFRunLoop};
use core_graphics::event::{
    CGEvent, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType, CallbackResult, EventField,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
        Arc, Condvar, Mutex,
    },
    time::Duration,
};
use tauri::Window;
use trc_core::{
    capture::{Input, Profile},
    keys::from_mac_keycode,
    router::{Out, Router},
};

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

/// 使用者有沒有給「輔助使用」權限。
pub fn ready() -> bool {
    unsafe { AXIsProcessTrusted() }
}

struct Shared {
    router: Mutex<Router>,
    wake: Condvar,
}

pub struct Engine(Arc<Shared>);

impl Engine {
    pub fn start(out: Sender<Out>) -> Self {
        let shared = Arc::new(Shared { router: Mutex::new(Router::new(Profile::Mac, out)), wake: Condvar::new() });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("trc-tap".into())
            .spawn(move || tap_thread(&worker))
            .expect("無法建立鍵盤執行緒");
        Self(shared)
    }

    pub fn with(&self, f: impl FnOnce(&mut Router) + Send + 'static) {
        f(&mut self.0.router.lock().unwrap());
        self.0.wake.notify_one();
    }
    pub fn window(&self, _: &Window) {}
    pub fn closed(&self, window: &str) {
        self.front(window, false);
    }
    pub fn front(&self, window: &str, on: bool) {
        let window = window.to_owned();
        self.with(move |r| {
            // 換視窗時，新視窗的「取得」可能比舊視窗的「失去」先到
            if on {
                r.foreground(Some(&window));
            } else if r.is_foreground(&window) {
                r.foreground(None);
            }
        });
    }
}

fn input(kind: CGEventType, event: &CGEvent) -> Input {
    let key = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
    let down = match kind {
        CGEventType::KeyDown => true,
        CGEventType::KeyUp => false,
        _ => modifier_down(key, event.get_flags().bits()),
    };
    Input { code: from_mac_keycode(key), down, at_ms: event_ms(event), os_down: false }
}

/// flagsChanged 不分按下和放開，要看左右鍵各自的旗標（IOLLEvent.h 的 NX_DEVICE*KEYMASK）。
fn modifier_down(key: u16, flags: u64) -> bool {
    let mask = match key {
        0x3B => 0x0001, // 左 Ctrl
        0x38 => 0x0002, // 左 Shift
        0x3C => 0x0004, // 右 Shift
        0x37 => 0x0008, // 左 Command
        0x36 => 0x0010, // 右 Command
        0x3A => 0x0020, // 左 Option
        0x3D => 0x0040, // 右 Option
        0x3E => 0x2000, // 右 Ctrl
        _ => return false,
    };
    flags & mask != 0
}

fn event_ms(_: &CGEvent) -> u64 {
    use std::{sync::OnceLock, time::Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn tap_thread(shared: &Arc<Shared>) {
    loop {
        // 沒有遠端畫面在前面就睡著；沒有權限就每秒看一次
        let guard = shared.router.lock().unwrap();
        drop(shared.wake.wait_while(guard, |r| r.active().is_none()).unwrap());
        if !ready() {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let lost = Arc::new(AtomicBool::new(false));
        let (owner, flag) = (shared.clone(), lost.clone());
        let result = CGEventTap::with_enabled(
            CGEventTapLocation::Session,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            vec![CGEventType::KeyDown, CGEventType::KeyUp, CGEventType::FlagsChanged],
            move |_, kind, event| match kind {
                // 系統停用了這個 tap：放掉所有按鍵，重建一個
                CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
                    flag.store(true, Ordering::Relaxed);
                    CallbackResult::Keep
                }
                _ if owner.router.lock().unwrap().key(input(kind, event)) => CallbackResult::Drop,
                _ => CallbackResult::Keep,
            },
            || {
                shared.router.lock().unwrap().hooked(true);
                while !lost.load(Ordering::Relaxed) && shared.router.lock().unwrap().active().is_some() {
                    CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, Duration::from_millis(200), false);
                }
                shared.router.lock().unwrap().hooked(false);
            },
        );
        if result.is_err() {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
