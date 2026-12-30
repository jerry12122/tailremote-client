//! 遠端畫面：每台主機一個 WebView，載入的是主機自己的網頁。放在分頁或獨立視窗都是同一個。
use crate::{
    hub::{self, is_local, MAIN},
    native, password,
    state::AppState,
    workspace::{self, Status},
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, WebviewBuilder},
    window::Color,
    AppHandle, Manager, Webview, WebviewUrl,
};
use trc_core::{
    hosts::{same_origin, window_label, Host},
    inject,
    router::{Lock, Out},
};
use trc_net::{secrets, Health};
use url::Url;

/// TailRemote 網頁的底色，載入時不會先閃一片白
pub const BACKDROP: Color = Color(9, 9, 11, 255);
const BRIDGE: &str = include_str!("bridge.js");

pub async fn open(app: &AppHandle, id: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let _opening = state.opening.lock().await;
    let label = window_label(id);
    if state.workspace.window_of(&label).is_some() {
        workspace::reveal(app, &label);
        return Ok(());
    }
    let host = state.find(id).ok_or("找不到這台主機")?;
    let home = Url::parse(&host.url).map_err(|e| e.to_string())?;
    if let Some(same) = state.workspace.showing(&home) {
        workspace::reveal(app, &same);
        return Ok(());
    }
    let health = state.health.lock().unwrap().get(id).copied();
    build(app, &label, host, home, health == Some(Health::Online)).map_err(|e| e.to_string())
}

/// 剛確認過在線就直接載入；不然先顯示「正在連線」，連不上時也有地方說明原因。
struct Entry {
    app: AppHandle,
    host_id: String,
    home: Url,
    /// 已經放行到遠端網頁。之後不准再回到程式自己的頁面
    connected: AtomicBool,
}

fn build(app: &AppHandle, label: &str, host: Host, home: Url, online: bool) -> tauri::Result<()> {
    let state = app.state::<AppState>();
    // 要接受自簽憑證時，得先掛上憑證處理再載入，所以一定從自己的頁面開始
    let direct = online && !host.prefs.allow_invalid_cert;
    let start = if direct {
        WebviewUrl::External(home.clone())
    } else {
        let name: String = url::form_urlencoded::byte_serialize(host.name.as_bytes()).collect();
        WebviewUrl::App(format!("session.html#name={name}").into())
    };
    let entry =
        Arc::new(Entry { app: app.clone(), host_id: host.id.clone(), home, connected: AtomicBool::new(direct) });
    let (gate, home) = (entry.clone(), entry.home.clone());
    let builder = WebviewBuilder::new(label, start)
        .background_color(BACKDROP)
        // 等攔截端開始看焦點之後再拿焦點
        .focused(false)
        .data_directory(state.dir.join("webview-data"))
        .initialization_script(BRIDGE.replace("__DEVICE_ID__", &state.device))
        // F5、Ctrl+P 這類按鍵要送去遠端，不能被 WebView 自己吃掉
        .browser_accelerator_keys(false)
        // 讓網頁自己處理拖放上傳
        .disable_drag_drop_handler()
        .on_navigation(move |url| {
            // 空白頁沒有內容也沒有來源，網頁的隱藏框架會用到
            if url.as_str() == "about:blank" {
                true
            } else if is_local(url) { !gate.connected.load(Ordering::Relaxed) } else { same_origin(url, &gate.home) }
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_permission_request(|_, kind| match kind {
            PermissionKind::ClipboardRead | PermissionKind::Microphone | PermissionKind::Camera => PermissionResponse::Allow,
            _ => PermissionResponse::Default,
        })
        .on_page_load(move |win, page| {
            if page.event() != PageLoadEvent::Finished {
            } else if is_local(page.url()) {
                workspace::set_status(&entry.app, win.label(), Status::Connecting);
                // 「再試一次」就是重新載入這一頁
                tauri::async_runtime::spawn(connect(win, entry.clone()));
            } else if same_origin(page.url(), &entry.home) {
                workspace::set_status(&entry.app, win.label(), Status::Ready);
                fill_credential(win, entry.host_id.clone());
            }
        });
    // WebView2 自己會存到「下載」並顯示進度；WKWebView 沒有人接手就會直接取消
    #[cfg(target_os = "macos")]
    let builder = {
        let name = host.name.clone();
        builder.on_download(move |view, event| save_download(view, event, &name))
    };

    let window = if host.prefs.own_window {
        workspace::host_window(app, label, &host.id, &host.name)?
    } else {
        hub::show(app)?;
        app.get_window(MAIN).ok_or(tauri::Error::WindowNotFound)?
    };
    workspace::add(app, label, &host, &home, window.label());
    state.capture.attach(label, window.label(), host.prefs.capture);
    let area = workspace::bounds(app, &window)?;
    let view = match window.add_child(builder, area.position, area.size) {
        Ok(view) => view,
        Err(e) => {
            workspace::forget(app, label);
            if host.prefs.own_window {
                let _ = window.destroy();
            }
            return Err(e);
        }
    };
    native::watch_focus(&view);
    #[cfg(windows)]
    native::watch_downloads(&view, host.name);
    window.show()?;
    workspace::reveal(app, label);
    Ok(())
}

/// 存到「下載項目」。檔名是遠端給的，只留最後一段，不讓它跳到別的資料夾。
#[cfg(target_os = "macos")]
fn save_download(webview: Webview, event: tauri::webview::DownloadEvent<'_>, host: &str) -> bool {
    use tauri::webview::DownloadEvent;
    let state = webview.state::<AppState>();
    let key = |url: &Url| format!("{}|{url}", webview.label());
    match event {
        DownloadEvent::Requested { url, destination } => {
            let Ok(dir) = webview.path().download_dir() else { return false };
            let Some(name) = destination.file_name().map(|n| n.to_owned()) else { return false };
            *destination = dir.join(name);
            state.transfers.receiving(key(&url), host.into(), destination.clone());
        }
        DownloadEvent::Finished { url, path, success } => {
            state.transfers.received(&key(&url), path, success);
            let _ = webview.eval(format!("__trc.saved({success})"));
        }
        _ => {}
    }
    true
}

/// 確認連得上再換成遠端網頁；連不上就在原地說明原因。
async fn connect(win: Webview, entry: Arc<Entry>) {
    let state = entry.app.state::<AppState>();
    if entry.connected.load(Ordering::Relaxed) {
        return;
    }
    let accept = state.hosts.lock().unwrap().prefs(&entry.host_id).allow_invalid_cert && cfg!(windows);
    let reason = match state.prober.check(&entry.home, accept, Duration::from_secs(8)).await {
        Health::Online => {
            #[cfg(windows)]
            if accept && native::accept_certificate_for(&win, entry.home.clone()).is_err() {
                return;
            }
            entry.connected.store(true, Ordering::Relaxed);
            let _ = win.navigate(entry.home.clone());
            return;
        }
        Health::BadCert => "cert",
        _ => "offline",
    };
    workspace::set_status(&entry.app, win.label(), Status::Failed);
    let _ = win.eval(format!("window.connectFailed&&connectFailed('{reason}',{})", cfg!(windows)));
}

fn fill_credential(win: Webview, host_id: String) {
    let has = win.state::<AppState>().hosts.lock().unwrap().prefs(&host_id).has_credential;
    tauri::async_runtime::spawn(async move {
        // 鑰匙圈可能會跳系統確認視窗，不能卡住主執行緒
        let id = host_id.clone();
        let code = match has {
            true => tauri::async_runtime::spawn_blocking(move || secrets::get(&id)).await.ok().flatten(),
            false => None,
        };
        match code {
            Some(code) => drop(win.eval(inject::credential_script(&code))),
            None => password::ask(win, host_id).await,
        }
    });
}

/// 在專用的派送執行緒上執行；攔截端只負責把東西丟進佇列。
pub fn deliver(app: &AppHandle, out: Out) {
    match out {
        Out::Keys(label, keys) => {
            if let Some(view) = app.get_webview(&label) {
                let _ = view.eval(inject::keys_script(&keys));
            }
        }
        Out::Lock { label, lock, toggled } => {
            workspace::set_lock(app, &label, lock);
            if let (true, Some(view)) = (toggled, app.get_webview(&label)) {
                let _ = view.eval(inject::locked_script(lock == Lock::On));
            }
        }
        Out::Step(forward) => {
            if let Some(label) = app.state::<AppState>().workspace.neighbor(forward) {
                workspace::reveal(app, &label);
            }
        }
    }
}
