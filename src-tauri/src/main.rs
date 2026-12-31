#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod commands;
#[cfg(all(windows, feature = "engine"))]
mod engine;
mod fatal;
mod hub;
mod machine;
#[cfg(all(windows, target_env = "gnu"))]
mod loader;
mod native;
mod password;
mod probe;
mod session;
mod state;
mod tools;
mod transfers;
#[cfg(windows)]
mod updates;
mod workspace;

use state::AppState;
use tauri::{AppHandle, DeviceEventFilter, Manager};
use trc_core::hosts::is_window_label;

fn main() {
    #[cfg(all(windows, feature = "engine"))]
    if let Some(code) = engine::run_mode() {
        std::process::exit(code);
    }
    fatal::install();
    let Some(home) = std::env::home_dir() else { fatal::exit("找不到你的使用者資料夾。") };
    let dir = home.join(".tailremote-client");
    #[cfg(all(windows, target_env = "gnu"))]
    loader::set_dir(dir.join("runtime"));
    #[cfg(windows)]
    if tauri::webview_version().is_err() {
        fatal::exit("這台電腦沒有 Microsoft Edge WebView2 Runtime。\n\n請到 Microsoft 網站下載並安裝 WebView2 Runtime，再重新開啟 TailRemote。");
    }

    // 這個程式只有幾件輕量的網路工作，不需要每個 CPU 核心都開一條執行緒
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("無法建立執行緒");
    tauri::async_runtime::set(runtime.handle().clone());

    let builder = tauri::Builder::default();
    // 外掛只給 Rust 端用；capabilities/ 沒放行它的任何指令
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let result = builder
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                match requested(args) {
                    Some(label) => open_requested(app, label).await,
                    None => drop(hub::show(&app)),
                }
            });
        }))
        // tao 預設會註冊鍵盤 raw input，同一個程式的 WH_KEYBOARD_LL 就收不到按鍵。一定要關掉。
        .device_event_filter(DeviceEventFilter::Always)
        .on_menu_event(|app, event| hub::menu_event(app, event.id().as_ref()))
        .invoke_handler(tauri::generate_handler![
            tools::tool_list,
            tools::tool_mkdir,
            tools::local_list,
            tools::tool_upload,
            tools::tool_download,
            tools::term_open,
            tools::term_read,
            tools::term_write,
            tools::term_resize,
            tools::term_close,
            tools::tool_fingerprint,
            machine::machine_status,
            machine::machine_enable,
            machine::machine_apply,
            machine::machine_disconnect,
            commands::snapshot,
            commands::refresh,
            commands::add_host,
            commands::remove_host,
            commands::rename_host,
            commands::set_prefs,
            commands::set_credential,
            commands::clear_credential,
            commands::open_host,
            commands::host_menu,
            commands::place_host,
            commands::tabs,
            commands::set_inset,
            commands::select_tab,
            commands::close_host,
            commands::cover,
            commands::shell_focus,
            commands::show_transfers,
            commands::transfer_summary,
            commands::transfers,
            commands::send_files,
            commands::pick_files,
            commands::cancel_transfer,
            commands::retry_transfer,
            commands::clear_transfers,
            commands::reveal_transfer,
            commands::open_accessibility_settings,
            password::password_answer,
            commands::check_update,
            commands::open_releases,
            commands::install_update,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            #[cfg(target_os = "macos")]
            handle.set_menu(hub::app_menu(&handle)?)?;
            let files = transfers::queue(handle.clone()).map_err(std::io::Error::other)?;
            let label = requested(std::env::args_os().filter_map(|a| a.into_string().ok()));
            // 開機時由安裝程式設的啟動項帶 --hidden：只出現系統匣圖示
            let quiet = std::env::args_os().any(|a| a == "--hidden") && machine::installed();
            if machine::installed() {
                tray(&handle)?;
                machine::start_engine();
            }
            app.manage(tools::Tools::default());
            app.manage(password::Prompts::default());
            app.manage(AppState::load(dir, capture::start(&handle), files, label.is_none() && !quiet)?);
            tauri::async_runtime::spawn(probe::run(handle.clone()));
            tauri::async_runtime::spawn(transfers::publish(handle.clone()));
            match label {
                Some(label) => drop(tauri::async_runtime::spawn(open_requested(handle, label))),
                None if quiet => {}
                None => hub::show(&handle)?,
            }
            Ok(())
        })
        .build(tauri::generate_context!());
    match result {
        Ok(app) => app.run(|_app, _event| {
            // 併了主機元件的版本常駐在系統匣：關掉視窗不結束程式
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = &_event {
                if machine::installed() {
                    api.prevent_exit();
                }
            }
            // 只開著獨立視窗時，按 Dock 圖示要能叫出主視窗
            #[cfg(target_os = "macos")]
            if matches!(_event, tauri::RunEvent::Reopen { .. }) && _app.get_window(hub::MAIN).is_none() {
                let app = _app.clone();
                tauri::async_runtime::spawn(async move { hub::show(&app) });
            }
        }),
        Err(e) => fatal::exit(&format!("TailRemote 無法啟動：{e}")),
    }
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    use tauri::{
        menu::{Menu, MenuItem},
        tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    };
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(app, &[&item("tray-open", "開啟 TailRemote")?, &item("tray-machine", "這台電腦…")?, &item("tray-quit", "結束")?])?;
    let mut tray = TrayIconBuilder::new()
        .tooltip("TailRemote")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } = event {
                let app = tray.app_handle().clone();
                tauri::async_runtime::spawn(async move { drop(hub::show(&app)) });
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// 指令列用 `--open=視窗代號` 請我們開一台主機。別的程式也能帶參數進來，所以格式不對就當作沒有。
fn requested(args: impl IntoIterator<Item = String>) -> Option<String> {
    args.into_iter().filter_map(|a| a.strip_prefix("--open=").map(str::to_owned)).find(|l| is_window_label(l))
}

/// 照上次的方式開（分頁或獨立視窗）；開不成就顯示主視窗和原因。
async fn open_requested(app: AppHandle, label: String) {
    let state = app.state::<AppState>();
    let opened = match state.find_label(&label) {
        Some(host) => session::open(&app, &host.id).await,
        None => Err("清單裡找不到這台主機。".into()),
    };
    if let Err(e) = opened {
        let _ = hub::show(&app);
        fatal::show(&format!("無法開啟遠端畫面。\n\n{e}"));
    }
}
