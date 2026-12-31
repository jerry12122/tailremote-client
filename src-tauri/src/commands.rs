//! 程式自己的兩個畫面（主視窗和傳輸視窗）能呼叫的指令。
//! 遠端畫面在 Tauri 權限層就會被擋掉，這裡再檢查一次是誰呼叫的。
use crate::{
    hub::{self, HUB},
    session,
    state::{publish, AppState, Snapshot},
    transfers::{self, Summary, TRANSFERS},
    workspace::{self, Layout},
};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State, Webview};
use trc_core::hosts::{window_label, Prefs};
use trc_net::{secrets, transfer::View, upload::Destination};

type Result<T> = std::result::Result<T, String>;

fn hub_only(view: &Webview) -> Result<()> {
    if view.label() == HUB { Ok(()) } else { Err("只有主視窗能執行這個動作".into()) }
}

fn ours_only(view: &Webview) -> Result<()> {
    if [HUB, TRANSFERS].contains(&view.label()) { Ok(()) } else { Err("遠端畫面不能執行這個動作".into()) }
}

#[tauri::command]
pub fn snapshot(view: Webview, state: State<AppState>) -> Result<Snapshot> {
    ours_only(&view)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn refresh(view: Webview, state: State<AppState>) -> Result<()> {
    hub_only(&view)?;
    state.wake();
    Ok(())
}

#[tauri::command]
pub fn add_host(view: Webview, app: AppHandle, state: State<AppState>, name: String, address: String) -> Result<()> {
    hub_only(&view)?;
    state.edit_hosts(|h| h.add(&name, &address).map_err(|e| e.message().to_string()))?;
    publish(&app);
    state.reprobe.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn rename_host(view: Webview, app: AppHandle, id: String, name: String) -> Result<()> {
    hub_only(&view)?;
    let state = app.state::<AppState>();
    let host = state.find(&id).ok_or("找不到這台主機")?;
    state.edit_hosts(|h| {
        h.rename(&host, &name);
        Ok(())
    })?;
    publish(&app);
    if let Some(host) = state.find(&id) {
        workspace::rename(&app, &window_label(&id), host.name);
    }
    Ok(())
}

#[tauri::command]
pub async fn remove_host(view: Webview, app: AppHandle, id: String) -> Result<()> {
    hub_only(&view)?;
    let state = app.state::<AppState>();
    if state.find(&id).is_some_and(|h| h.prefs.has_credential) {
        secrets::delete(&id)?;
    }
    state.edit_hosts(|h| {
        h.remove(&id);
        Ok(())
    })?;
    publish(&app);
    Ok(())
}

#[tauri::command]
pub fn set_prefs(
    view: Webview,
    app: AppHandle,
    state: State<AppState>,
    id: String,
    capture: bool,
    allow_invalid_cert: bool,
) -> Result<()> {
    hub_only(&view)?;
    state.edit_hosts(|h| {
        let prefs = Prefs { capture, allow_invalid_cert, ..h.prefs(&id) };
        h.set_prefs(&id, prefs);
        Ok(())
    })?;
    state.capture.set_enabled(&window_label(&id), capture);
    // 取消「接受自簽憑證」就忘掉記下的指紋，之後重新勾選會再記一次
    if !allow_invalid_cert {
        if let Some(url) = state.find(&id).and_then(|h| url::Url::parse(&h.url).ok()) {
            trc_net::pins::forget(trc_net::authority(&url));
        }
    }
    publish(&app);
    state.reprobe.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn set_credential(view: Webview, app: AppHandle, id: String, code: String) -> Result<()> {
    hub_only(&view)?;
    // 密碼原樣保存，前後的空白也算
    if code.is_empty() || code.len() > 256 {
        return Err("請輸入密碼".into());
    }
    let state = app.state::<AppState>();
    if state.find(&id).is_none() {
        return Err("找不到這台主機".into());
    }
    secrets::set(&id, &code)?;
    mark_credential(&app, &id, true)
}

#[tauri::command]
pub async fn clear_credential(view: Webview, app: AppHandle, id: String) -> Result<()> {
    hub_only(&view)?;
    secrets::delete(&id)?;
    mark_credential(&app, &id, false)
}

pub(crate) fn mark_credential(app: &AppHandle, id: &str, has: bool) -> Result<()> {
    app.state::<AppState>().edit_hosts(|h| {
        let prefs = Prefs { has_credential: has, ..h.prefs(id) };
        h.set_prefs(id, prefs);
        Ok(())
    })?;
    publish(app);
    Ok(())
}

// 開視窗的指令必須是 async，Windows 上同步指令裡建立 WebView 會卡死
#[tauri::command]
pub async fn open_host(view: Webview, app: AppHandle, id: String) -> Result<()> {
    hub_only(&view)?;
    session::open(&app, &id).await
}

// 選單會等使用者選完，不能在 WebView 的回呼裡直接開，所以也是 async
#[tauri::command]
pub async fn host_menu(view: Webview, app: AppHandle, id: String, tab: bool, x: f64, y: f64) -> Result<()> {
    hub_only(&view)?;
    let host = app.state::<AppState>().find(&id).ok_or("找不到這台主機")?;
    let open = app.state::<AppState>().workspace.window_of(&window_label(&id)).map(|w| w != hub::MAIN);
    let menu = hub::host_menu(&app, &host, open, tab).map_err(|e| e.to_string())?;
    hub::popup(&view.window(), &menu, x, y).map_err(|e| e.to_string())
}

/// 換到分頁或獨立視窗；還沒開的話就照這個方式開，下次也一樣。
#[tauri::command]
pub async fn place_host(view: Webview, app: AppHandle, id: String, own_window: bool) -> Result<()> {
    hub_only(&view)?;
    let label = window_label(&id);
    if app.state::<AppState>().workspace.window_of(&label).is_some() {
        return workspace::relocate(&app, &label, own_window);
    }
    workspace::remember_choice(&app, &id, own_window);
    session::open(&app, &id).await
}

#[tauri::command]
pub fn tabs(view: Webview, state: State<AppState>) -> Result<Layout> {
    hub_only(&view)?;
    Ok(state.workspace.layout())
}

/// 畫面告訴我們左邊和上面佔了多少，剩下的給遠端畫面。
#[tauri::command]
pub fn set_inset(view: Webview, app: AppHandle, left: f64, top: f64) -> Result<()> {
    hub_only(&view)?;
    // Windows 的畫面只知道實體像素，macOS 只知道邏輯像素
    let scale = if cfg!(windows) { view.window().scale_factor().unwrap_or(1.0) } else { 1.0 };
    workspace::set_inset(&app, left / scale, top / scale);
    Ok(())
}

#[tauri::command]
pub async fn select_tab(view: Webview, app: AppHandle, id: String) -> Result<()> {
    hub_only(&view)?;
    workspace::reveal(&app, &window_label(&id));
    Ok(())
}

#[tauri::command]
pub async fn close_host(view: Webview, app: AppHandle, id: String) -> Result<()> {
    hub_only(&view)?;
    workspace::close(&app, &window_label(&id));
    Ok(())
}

/// 開對話框時讓遠端畫面先讓開。
#[tauri::command]
pub async fn cover(view: Webview, app: AppHandle, on: bool) -> Result<()> {
    hub_only(&view)?;
    workspace::cover(&app, on);
    Ok(())
}

/// macOS 的 WebView 不會回報焦點，由畫面自己說「現在是在用列表，不是遠端」。
#[tauri::command]
pub fn shell_focus(view: Webview, state: State<AppState>) -> Result<()> {
    hub_only(&view)?;
    state.capture.focus(hub::MAIN, HUB);
    Ok(())
}

#[tauri::command]
pub async fn show_transfers(view: Webview, app: AppHandle, id: Option<String>) -> Result<()> {
    hub_only(&view)?;
    transfers::show(&app, id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn transfer_summary(view: Webview, state: State<AppState>) -> Result<Summary> {
    hub_only(&view)?;
    Ok(transfers::summary(&state.transfers.snapshot()))
}

#[tauri::command]
pub fn transfers(view: Webview, state: State<AppState>) -> Result<Vec<View>> {
    ours_only(&view)?;
    Ok(state.transfers.snapshot())
}

fn destination(to: &str) -> Result<Destination> {
    Destination::parse(to).ok_or_else(|| "不認得這個位置".into())
}

/// 拖進來的檔案。
#[tauri::command]
pub async fn send_files(view: Webview, app: AppHandle, id: String, to: String, paths: Vec<PathBuf>) -> Result<()> {
    ours_only(&view)?;
    app.state::<AppState>().transfers.add(&id, destination(&to)?, paths).map(drop)
}

#[tauri::command]
pub async fn pick_files(view: Webview, app: AppHandle, id: String, to: String, folder: bool) -> Result<()> {
    ours_only(&view)?;
    transfers::pick(&app, &view.window(), &id, destination(&to)?, folder).await
}

#[tauri::command]
pub async fn cancel_transfer(view: Webview, app: AppHandle, id: u64) -> Result<()> {
    ours_only(&view)?;
    app.state::<AppState>().transfers.cancel(id);
    Ok(())
}

#[tauri::command]
pub async fn retry_transfer(view: Webview, app: AppHandle, id: u64) -> Result<()> {
    ours_only(&view)?;
    app.state::<AppState>().transfers.retry(id);
    Ok(())
}

#[tauri::command]
pub async fn clear_transfers(view: Webview, app: AppHandle) -> Result<()> {
    ours_only(&view)?;
    app.state::<AppState>().transfers.clear();
    Ok(())
}

/// 只能顯示傳輸清單裡的檔案，不接受任意路徑。
#[tauri::command]
pub async fn reveal_transfer(view: Webview, app: AppHandle, id: u64) -> Result<()> {
    ours_only(&view)?;
    transfers::reveal(&app, id).await
}

#[tauri::command]
pub fn open_accessibility_settings(view: Webview) -> Result<()> {
    hub_only(&view)?;
    #[cfg(target_os = "macos")]
    std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(serde::Serialize)]
pub struct Newer {
    version: String,
    /// 能不能直接下載安裝；不能就只給下載頁
    installable: bool,
}

/// 回傳比目前新的版本，沒有就是 null。
#[tauri::command]
pub async fn check_update(view: Webview) -> Result<Option<Newer>> {
    hub_only(&view)?;
    #[cfg(windows)]
    let installable = crate::updates::installable(view.app_handle());
    #[cfg(not(windows))]
    let installable = false;
    Ok(trc_net::update::check(env!("CARGO_PKG_VERSION")).await?.map(|version| Newer { version, installable }))
}

/// 下載、驗簽、執行安裝檔。畫面要先讓使用者確認。
#[tauri::command]
pub async fn install_update(view: Webview) -> Result<()> {
    hub_only(&view)?;
    #[cfg(windows)]
    return crate::updates::install(view.app_handle()).await;
    #[cfg(not(windows))]
    Err("這個系統請到下載頁取得新版".into())
}

/// 用系統瀏覽器開下載頁。網址固定，畫面不能指定。
#[tauri::command]
pub fn open_releases(view: Webview) -> Result<()> {
    hub_only(&view)?;
    let opener = if cfg!(windows) { "explorer.exe" } else if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };
    std::process::Command::new(opener).arg(trc_net::update::RELEASES).spawn().map_err(|e| e.to_string())?;
    Ok(())
}
