//! 系統快捷鍵攔截：作業系統端的掛鉤，加上一條把按鍵送進網頁的派送執行緒。
use std::sync::mpsc;
use tauri::AppHandle;
use trc_core::router::Out;

#[cfg(windows)]
#[path = "windows.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;

pub use os::{ready, Engine};

/// 兩個系統共用的介面。誰該收按鍵由 `Router` 決定，這裡只把發生的事告訴它。
impl Engine {
    pub fn attach(&self, label: &str, window: &str, enabled: bool) {
        let (label, window) = (label.to_owned(), window.to_owned());
        self.with(move |r| r.attach(&label, &window, enabled));
    }
    pub fn detach(&self, label: &str) {
        let label = label.to_owned();
        self.with(move |r| r.detach(&label));
    }
    /// 分頁換了視窗
    pub fn relocate(&self, label: &str, window: &str) {
        let (label, window) = (label.to_owned(), window.to_owned());
        self.with(move |r| r.relocate(&label, &window));
    }
    pub fn set_enabled(&self, label: &str, on: bool) {
        let label = label.to_owned();
        self.with(move |r| r.set_enabled(&label, on));
    }
    pub fn set_fullscreen(&self, window: &str, on: bool) {
        let window = window.to_owned();
        self.with(move |r| r.set_fullscreen(&window, on));
    }
    /// 視窗裡的某個畫面拿到鍵盤焦點
    pub fn focus(&self, window: &str, label: &str) {
        let (label, window) = (label.to_owned(), window.to_owned());
        self.with(move |r| r.focus(&window, &label));
    }
}

pub fn start(app: &AppHandle) -> Engine {
    let (tx, rx) = mpsc::channel::<Out>();
    let app = app.clone();
    std::thread::Builder::new()
        .name("trc-dispatch".into())
        .spawn(move || {
            let mut next = rx.recv().ok();
            while let Some(mut out) = next.take() {
                // 已經排隊的按鍵併成一次送出，順序不變
                while let Ok(more) = rx.try_recv() {
                    match (&mut out, more) {
                        (Out::Keys(a, keys), Out::Keys(b, extra)) if *a == b => keys.extend(extra),
                        (_, more) => {
                            next = Some(more);
                            break;
                        }
                    }
                }
                crate::session::deliver(&app, out);
                if next.is_none() {
                    next = rx.recv().ok();
                }
            }
        })
        .expect("無法建立派送執行緒");
    Engine::start(tx)
}
