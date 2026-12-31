//! 傳輸視窗：挑檔案、看進度。真正的傳送在 trc-net 的佇列裡，關掉這個視窗也會繼續。
use crate::{
    hub::{is_local, HUB},
    native,
    state::AppState,
    workspace,
};
use serde::Serialize;
use std::{path::PathBuf, time::Duration};
use tauri::{webview::WebviewBuilder, window::WindowBuilder, AppHandle, Emitter, LogicalPosition, Manager, WebviewUrl, Window};
use trc_net::{
    secrets,
    transfer::{State, Target, Transfers, View},
    upload::Destination,
};
use url::Url;

pub const TRANSFERS: &str = "transfers";

pub fn queue(app: AppHandle) -> Result<std::sync::Arc<Transfers>, String> {
    let target = move |id: &str| {
        let host = app.state::<AppState>().find(id)?;
        Some(Target {
            name: host.name,
            url: Url::parse(&host.url).ok()?,
            accept_invalid: host.prefs.allow_invalid_cert,
            has_code: host.prefs.has_credential,
        })
    };
    Transfers::new(tauri::async_runtime::handle().inner().clone(), target, secrets::get).map_err(|e| e.to_string())
}

/// 主視窗的按鈕只需要知道總數。
#[derive(Serialize, Clone, Default)]
pub struct Summary {
    running: usize,
    failed: usize,
    sent: u64,
    total: u64,
}

pub fn summary(jobs: &[View]) -> Summary {
    let mut s = Summary::default();
    for job in jobs {
        match job.state {
            State::Waiting | State::Preparing | State::Active => {
                s.running += 1;
                s.sent += job.sent;
                s.total += job.total;
            }
            State::Failed => s.failed += 1,
            _ => {}
        }
    }
    s
}

/// 有變化才送，最多每秒五次。
pub async fn publish(app: AppHandle) {
    let state = app.state::<AppState>();
    loop {
        state.transfers.changed.notified().await;
        let jobs = state.transfers.snapshot();
        let _ = app.emit_to(HUB, "summary", summary(&jobs));
        if app.get_webview(TRANSFERS).is_some() {
            let _ = app.emit_to(TRANSFERS, "transfers", jobs);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// `host`：先選好要送去哪一台。
pub fn show(app: &AppHandle, host: Option<String>) -> tauri::Result<()> {
    if let Some(window) = app.get_window(TRANSFERS) {
        if let Some(host) = host {
            let _ = app.emit_to(TRANSFERS, "target", host);
        }
        window.unminimize()?;
        window.show()?;
        return window.set_focus();
    }
    let state = app.state::<AppState>();
    let window = WindowBuilder::new(app, TRANSFERS)
        .title("傳輸檔案")
        .inner_size(560.0, 520.0)
        .min_inner_size(360.0, 360.0)
        .visible(false)
        .build()?;
    workspace::themed(&window);
    let hash: String = host.map(|h| url::form_urlencoded::byte_serialize(h.as_bytes()).collect()).unwrap_or_default();
    let view = WebviewBuilder::new(TRANSFERS, WebviewUrl::App(format!("transfers.html#{hash}").into()))
        .auto_resize()
        .zoom_hotkeys_enabled(true)
        .data_directory(state.dir.join("webview-data"))
        .on_navigation(is_local);
    let view = window.add_child(view, LogicalPosition::new(0, 0), window.inner_size()?)?;
    workspace::restore(app, &window, TRANSFERS);
    window.show()?;
    window.set_focus()?;
    view.set_focus()
}

/// 用系統的對話框挑檔案，選好就開始送。取消就什麼都不做。
pub async fn pick(app: &AppHandle, window: &Window, id: &str, to: Destination, folder: bool) -> Result<(), String> {
    let mut dialog = rfd::AsyncFileDialog::new().set_parent(window);
    if let Some(home) = std::env::home_dir() {
        dialog = dialog.set_directory(home);
    }
    let picked = if folder {
        dialog.set_title("選擇要傳送的資料夾").pick_folders().await
    } else {
        dialog.set_title("選擇要傳送的檔案").pick_files().await
    };
    let paths: Vec<PathBuf> = picked.unwrap_or_default().iter().map(|f| f.path().to_owned()).collect();
    if paths.is_empty() {
        return Ok(());
    }
    app.state::<AppState>().transfers.add(id, to, paths).map(drop)
}

pub async fn reveal(app: &AppHandle, id: u64) -> Result<(), String> {
    let path = app.state::<AppState>().transfers.saved(id).ok_or("找不到這個檔案，可能已經移走")?;
    tauri::async_runtime::spawn_blocking(move || native::reveal_file(&path)).await.map_err(|e| e.to_string())?
}

/// 要結束程式，但檔案還沒送完。回傳 true 表示可以結束。
async fn may_quit(window: Option<&Window>) -> bool {
    const STOP: &str = "停止並結束";
    let mut dialog = rfd::AsyncMessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("檔案還沒傳完")
        .set_description("現在結束會停止傳輸，還沒傳完的檔案要重新傳送。")
        .set_buttons(rfd::MessageButtons::OkCancelCustom(STOP.into(), "繼續傳輸".into()));
    if let Some(window) = window {
        dialog = dialog.set_parent(window);
    }
    match dialog.show().await {
        rfd::MessageDialogResult::Ok => true,
        rfd::MessageDialogResult::Custom(answer) => answer == STOP,
        _ => false,
    }
}

/// 最後一個視窗要關了。
pub async fn confirm_close(app: AppHandle, window: Window) {
    if may_quit(Some(&window)).await {
        app.exit(0);
    }
}

#[cfg(target_os = "macos")]
pub async fn quit(app: &AppHandle) {
    if app.state::<AppState>().transfers.running() == 0 || may_quit(None).await {
        app.exit(0);
    }
}
