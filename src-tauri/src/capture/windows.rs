//! Windows：WH_KEYBOARD_LL 低階鍵盤鉤子。
//!
//! 鉤子跑在自己的執行緒和訊息迴圈上，所以介面再忙也不會拖慢打字。
//! 只有遠端畫面有焦點時才掛上；焦點離開、切到安全桌面（Ctrl+Alt+Del、UAC）就卸下並補送放開。
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::mpsc::{self, Receiver, Sender},
};
use tauri::Window;
use trc_core::{
    capture::{Input, Profile},
    keys::from_windows_scan,
    router::{Out, Router},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        StationsAndDesktops::{CloseDesktop, OpenInputDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS},
        Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST},
    },
    UI::{
        Accessibility::{SetWinEventHook, HWINEVENTHOOK},
        Input::KeyboardAndMouse::{GetAsyncKeyState, MapVirtualKeyW, MAPVK_VK_TO_VSC_EX, VK_PACKET},
        WindowsAndMessaging::*,
    },
};

const WM_SYNC: u32 = WM_APP + 1;

enum Cmd {
    Window(isize, String),
    Closed(String),
    Do(Box<dyn FnOnce(&mut Router) + Send>),
    Sync,
}

pub struct Engine {
    thread: u32,
    tx: Sender<Cmd>,
}

impl Engine {
    pub fn start(out: Sender<Out>) -> Self {
        let (tx, rx) = mpsc::channel();
        let (ready, thread) = mpsc::channel();
        std::thread::Builder::new()
            .name("trc-hook".into())
            .spawn(move || unsafe { hook_thread(rx, out, ready) })
            .expect("無法建立鍵盤執行緒");
        Self { tx, thread: thread.recv().unwrap_or(0) }
    }

    fn send(&self, cmd: Cmd) {
        if self.tx.send(cmd).is_ok() {
            unsafe {
                let _ = PostThreadMessageW(self.thread, WM_SYNC, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn with(&self, f: impl FnOnce(&mut Router) + Send + 'static) {
        self.send(Cmd::Do(Box::new(f)));
    }
    /// 我們自己的視窗，前景是它們時才需要看焦點在哪個畫面
    pub fn window(&self, win: &Window) {
        if let Ok(hwnd) = win.hwnd() {
            self.send(Cmd::Window(hwnd.0 as isize, win.label().into()));
        }
    }
    pub fn closed(&self, window: &str) {
        self.send(Cmd::Closed(window.into()));
    }
    /// 前景以 GetForegroundWindow 為準，這裡只是提醒它馬上看一次。
    pub fn front(&self, _window: &str, _on: bool) {
        self.send(Cmd::Sync);
    }
}

/// Windows 不需要額外權限。
pub fn ready() -> bool {
    true
}

struct State {
    router: Router,
    windows: HashMap<isize, String>,
    /// 掛著鉤子時，前景的是哪個視窗
    front: isize,
    hook: Option<HHOOK>,
    /// 保險用的計時器：(編號, 間隔毫秒)
    timer: (usize, u32),
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state(f: impl FnOnce(&mut State)) {
    STATE.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            if let Some(s) = s.as_mut() {
                f(s);
            }
        }
    });
}

unsafe fn hook_thread(rx: Receiver<Cmd>, out: Sender<Out>, ready: Sender<u32>) {
    let mut msg = MSG::default();
    // 先建立訊息佇列，之後別的執行緒才能丟訊息進來
    let _ = PeekMessageW(&mut msg, None, WM_APP, WM_APP, PM_NOREMOVE);
    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            router: Router::new(Profile::Windows, out),
            windows: HashMap::new(),
            front: 0,
            hook: None,
            timer: (0, 0),
        })
    });
    let _ = ready.send(GetCurrentThreadId());
    for event in [EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_DESKTOPSWITCH] {
        SetWinEventHook(event, event, None, Some(on_win_event), 0, 0, WINEVENT_OUTOFCONTEXT);
    }

    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        with_state(|s| {
            while let Ok(cmd) = rx.try_recv() {
                s.command(cmd);
            }
            s.sync();
            s.set_timer();
        });
        DispatchMessageW(&msg);
    }
}

unsafe extern "system" fn on_win_event(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    with_state(|s| {
        s.sync();
        s.set_timer();
    });
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let mut block = false;
    if code == HC_ACTION as i32 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        with_state(|s| block = s.key(kb));
    }
    if block { LRESULT(1) } else { CallNextHookEx(None, code, wparam, lparam) }
}

/// 安全桌面開著時，一般程式打不開目前的輸入桌面。
fn on_normal_desktop() -> bool {
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) {
            Ok(desk) => {
                let _ = CloseDesktop(desk);
                true
            }
            Err(_) => false,
        }
    }
}

fn decode(kb: &KBDLLHOOKSTRUCT) -> Option<&'static str> {
    if kb.vkCode == VK_PACKET.0 as u32 {
        return None; // 其他程式直接送文字，不是按鍵
    }
    if kb.scanCode != 0 {
        return from_windows_scan(kb.scanCode, kb.flags.contains(LLKHF_EXTENDED));
    }
    // 有些工具（螢幕小鍵盤、巨集）只填虛擬鍵碼
    let sc = unsafe { MapVirtualKeyW(kb.vkCode, MAPVK_VK_TO_VSC_EX) };
    from_windows_scan(sc & 0xFF, sc >> 8 == 0xE0)
}

impl State {
    fn command(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Window(hwnd, label) => drop(self.windows.insert(hwnd, label)),
            Cmd::Closed(label) => self.windows.retain(|_, l| *l != label),
            Cmd::Do(f) => f(&mut self.router),
            Cmd::Sync => {}
        }
    }

    /// 前景事件漏掉，或切到安全桌面時，靠計時器發現。攔截中每 200 ms 看一次；
    /// 沒在攔截就放慢；一個遠端畫面都沒有時不計時，這條執行緒完全睡著。
    fn set_timer(&mut self) {
        let every = match (self.router.is_empty(), self.hook.is_some()) {
            (true, _) => 0,
            (_, true) => 200,
            (_, false) => 1000,
        };
        let (id, now) = self.timer;
        if every == now {
            return;
        }
        unsafe {
            if id != 0 {
                let _ = KillTimer(None, id);
            }
            self.timer = (if every > 0 { SetTimer(None, 0, every, None) } else { 0 }, every);
        }
    }

    /// 讓攔截狀態跟上「現在誰在前景」。
    fn sync(&mut self) {
        if self.router.is_empty() && self.hook.is_none() {
            return;
        }
        self.front = unsafe { GetForegroundWindow() }.0 as isize;
        let window = self.windows.get(&self.front).filter(|_| on_normal_desktop());
        self.router.foreground(window.map(String::as_str));
        match (self.router.wants_hook(), self.hook) {
            (true, None) => {
                self.hook = unsafe {
                    let module = GetModuleHandleW(None).ok().map(Into::into);
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0).ok()
                };
            }
            (false, Some(hook)) => {
                unsafe {
                    let _ = UnhookWindowsHookEx(hook);
                }
                self.hook = None;
            }
            _ => {}
        }
        self.router.hooked(self.hook.is_some());
    }

    /// 鉤子本體。這裡只查表和丟進佇列，不做任何會等待的事。回傳 true 表示攔下。
    fn key(&mut self, kb: &KBDLLHOOKSTRUCT) -> bool {
        if self.front != unsafe { GetForegroundWindow() }.0 as isize {
            unsafe {
                let _ = PostThreadMessageW(GetCurrentThreadId(), WM_SYNC, WPARAM(0), LPARAM(0));
            }
            return false;
        }
        self.router.key(Input {
            code: decode(kb),
            down: !kb.flags.contains(LLKHF_UP),
            at_ms: kb.time as u64,
            os_down: unsafe { GetAsyncKeyState(kb.vkCode as i32) } < 0,
        })
    }
}
