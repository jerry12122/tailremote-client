//! 視窗還沒出現就失敗時，要讓使用者看得到原因，不能悄悄結束。

pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        if std::thread::current().name() == Some("main") {
            show(&format!("TailRemote 遇到問題，必須關閉。\n\n{info}"));
        }
    }));
}

pub fn exit(message: &str) -> ! {
    show(message);
    std::process::exit(1)
}

#[cfg(windows)]
pub fn show(message: &str) {
    use windows::{
        core::{w, HSTRING},
        Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND},
    };
    unsafe { MessageBoxW(None, &HSTRING::from(message), w!("TailRemote"), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}

#[cfg(not(windows))]
pub fn show(message: &str) {
    eprintln!("{message}");
    #[cfg(target_os = "macos")]
    {
        // 訊息當成參數傳，不組進腳本
        let script = "on run a\ndisplay alert \"TailRemote\" message (item 1 of a) as critical\nend run";
        let _ = std::process::Command::new("/usr/bin/osascript").args(["-e", script, message]).status();
    }
}
