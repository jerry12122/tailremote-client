//! 請桌面程式開遠端視窗。只傳視窗代號（英數雜湊），主機名稱和網址都不會出現在參數裡。
use std::{
    env,
    path::PathBuf,
    process::{Command, Stdio},
};

const NAMES: &[&str] = if cfg!(windows) {
    &["TailRemoteClient.exe", "tailremote-client.exe"]
} else {
    &["TailRemoteClient", "tailremote-client"]
};

/// 先找同一個資料夾，不靠 PATH，免得開到別的程式。
fn find() -> Option<PathBuf> {
    let me = env::current_exe().ok()?;
    let me = me.canonicalize().unwrap_or(me);
    let mut dirs = vec![me.parent()?.to_path_buf()];
    if cfg!(target_os = "macos") {
        let app = "Applications/TailRemote Client.app/Contents/MacOS";
        dirs.push(PathBuf::from("/").join(app));
        dirs.extend(env::home_dir().map(|h| h.join(app)));
    }
    dirs.iter().flat_map(|d| NAMES.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

pub fn open(label: &str) -> Result<(), String> {
    let app = find().ok_or(format!("找不到 {}，要和 trc 放在同一個資料夾", NAMES[0]))?;
    let mut cmd = Command::new(app);
    cmd.arg(format!("--open={label}")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0208); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP，Ctrl+C 不會連視窗一起關
        keep_handles();
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().map(drop).map_err(|e| format!("無法啟動桌面程式：{e}"))
}

/// 不把自己的輸出管線交給桌面程式，否則 `trc open pc | more` 要等視窗關掉才會結束。
#[cfg(windows)]
fn keep_handles() {
    use windows::Win32::{
        Foundation::{SetHandleInformation, HANDLE_FLAGS, HANDLE_FLAG_INHERIT},
        System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    };
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe {
            if let Ok(handle) = GetStdHandle(id) {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
        }
    }
}
