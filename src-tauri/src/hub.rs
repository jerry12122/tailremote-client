//! 主視窗：左邊的主機列表、上面的分頁列，和選單。看不見時停下背景工作。
use crate::{native, state::AppState, workspace};
use std::sync::atomic::Ordering;
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    webview::WebviewBuilder,
    window::WindowBuilder,
    AppHandle, Emitter, LogicalPosition, Manager, PhysicalPosition, WebviewUrl, Window,
};
use trc_core::hosts::Host;
use url::Url;

/// 主視窗，和裡面我們自己的畫面。遠端畫面蓋在它的右半邊。
pub const MAIN: &str = "main";
pub const HUB: &str = "hub";
// macOS 的選單列已經有程式名稱，標題寫內容就好；Windows 工作列只看得到標題
pub const TITLE: &str = if cfg!(target_os = "macos") { "主機" } else { "TailRemote" };

/// 程式自己的頁面
pub fn is_local(url: &Url) -> bool {
    url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost")
}

pub fn show(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_window(MAIN) {
        window.unminimize()?;
        window.show()?;
        return window.set_focus();
    }
    let state = app.state::<AppState>();
    let window = WindowBuilder::new(app, MAIN)
        .title(TITLE)
        .inner_size(1100.0, 720.0)
        .min_inner_size(480.0, 360.0)
        .center()
        .visible(false)
        .build()?;
    workspace::themed(&window);
    let hub = WebviewBuilder::new(HUB, WebviewUrl::default())
        .auto_resize()
        .zoom_hotkeys_enabled(true)
        // 和遠端畫面共用同一份資料夾，系統只需要開一組瀏覽器程序
        .data_directory(state.dir.join("webview-data"))
        .on_navigation(is_local);
    let hub = window.add_child(hub, LogicalPosition::new(0, 0), window.inner_size()?)?;
    native::watch_focus(&hub);
    workspace::restore(app, &window, MAIN);
    window.show()?;
    window.set_focus()?;
    hub.set_focus()?;
    update_visible(app, &window);
    Ok(())
}

/// 看不到主機列表時（最小化，或收起列表只看遠端），不查 Tailscale、不檢查主機；看得到時馬上更新。
pub fn update_visible(app: &AppHandle, window: &Window) {
    if window.label() != MAIN {
        return;
    }
    let state = app.state::<AppState>();
    let minimized = window.is_minimized().unwrap_or(false);
    let visible = !minimized && !(state.workspace.sidebar_hidden() && state.workspace.has_tabs());
    if state.hub_visible.swap(visible, Ordering::Relaxed) != visible {
        if let Some(hub) = app.get_webview(HUB) {
            native::memory_target(&hub, !visible);
        }
        state.wake();
    }
}

/// 主機和分頁的右鍵選單。每一項在畫面上都有別的做法。`open`：在哪裡開著（Some(true) 是獨立視窗）。
pub fn host_menu(app: &AppHandle, host: &Host, open: Option<bool>, tab: bool) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |action: &str, text: &str| MenuItem::with_id(app, format!("{action}|{}", host.id), text, true, None::<&str>);
    let line = || PredefinedMenuItem::separator(app);
    let menu = Menu::new(app)?;
    match open {
        None => menu.append_items(&[&item("tab", "在分頁開啟")?, &item("window", "在新視窗開啟")?])?,
        Some(false) => menu.append_items(&[&item("window", "移到新視窗")?])?,
        Some(true) => menu.append_items(&[&item("tab", "放回分頁")?])?,
    }
    menu.append_items(&[&line()?, &item("send", "傳送檔案…")?, &item("tools", "遠端檔案與終端機…")?, &item("rename", "重新命名…")?])?;
    if !tab {
        menu.append(&item("edit", "設定…")?)?;
    }
    if open.is_some() {
        menu.append_items(&[&line()?, &item("close", if open == Some(true) { "關閉視窗" } else { "關閉分頁" })?])?;
    }
    if tab {
        menu.append(&item("others", "關閉其他分頁")?)?;
    } else if host.manual {
        menu.append_items(&[&line()?, &item("remove", "移除…")?])?;
    }
    Ok(menu)
}

pub fn popup(window: &Window, menu: &Menu<tauri::Wry>, x: f64, y: f64) -> tauri::Result<()> {
    window.popup_menu_at(menu, PhysicalPosition::new(x, y))
}

/// 選單只負責通知畫面，要做什麼、要不要先確認都由畫面決定。
pub fn menu_event(app: &AppHandle, id: &str) {
    let focused = app.get_window(MAIN).is_some_and(|w| w.is_focused().unwrap_or(false));
    match id {
        // 開視窗要離開選單事件的執行緒，不然會卡住
        "tray-open" | "tray-machine" => {
            let (app, machine) = (app.clone(), id == "tray-machine");
            tauri::async_runtime::spawn(async move {
                // 新開的視窗沒有分頁時本來就停在本機頁，已經開著的才需要通知
                if show(&app).is_ok() && machine {
                    let _ = app.emit_to(HUB, "menu", "machine");
                }
            });
        }
        "tray-quit" => app.exit(0),
        #[cfg(target_os = "macos")]
        "quit" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { crate::transfers::quit(&app).await });
            return;
        }
        "transfers" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { crate::transfers::show(&app, None) });
            return;
        }
        // Cmd+W：主視窗有分頁就關分頁，不然關目前的視窗
        "close" => {
            let tab = app.state::<AppState>().workspace.active().filter(|_| focused);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                match tab {
                    Some(label) => workspace::close(&app, &label),
                    None => {
                        let front = app.windows().into_values().find(|w| w.is_focused().unwrap_or(false));
                        let _ = front.map(|w| w.close());
                    }
                }
            });
            return;
        }
        // 別的視窗在前面時，Cmd+F 和 Cmd+R 不該動到後面的主視窗
        "find" | "refresh" | "sidebar" if !focused => return,
        "new" if !focused => {
            let _ = show(app);
        }
        _ => {}
    }
    let _ = app.emit_to(HUB, "menu", id);
}

/// 工具列上有的，選單列也要有。文字和順序照 macOS 的慣例。
#[cfg(target_os = "macos")]
pub fn app_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    use tauri::menu::{PredefinedMenuItem as Item, Submenu};
    let item = |id: &str, text: &str, key: &str| MenuItem::with_id(app, id, text, true, Some(key));
    let line = || Item::separator(app);
    let menu = |text: &str, items: &[&dyn tauri::menu::IsMenuItem<tauri::Wry>]| Submenu::with_items(app, text, true, items);
    let name = &app.package_info().name;
    Menu::with_items(
        app,
        &[
            &menu(
                name,
                &[
                    &Item::about(app, Some(&format!("關於 {name}")), None)?,
                    &line()?,
                    &Item::services(app, Some("服務"))?,
                    &line()?,
                    &Item::hide(app, Some(&format!("隱藏 {name}")))?,
                    &Item::hide_others(app, Some("隱藏其他"))?,
                    &Item::show_all(app, Some("顯示全部"))?,
                    &line()?,
                    // 系統的「結束」不會先問檔案傳完了沒
                    &item("quit", &format!("結束 {name}"), "CmdOrCtrl+Q")?,
                ],
            )?,
            &menu(
                "檔案",
                &[
                    &item("new", "新增主機…", "CmdOrCtrl+N")?,
                    &item("transfers", "傳輸檔案", "CmdOrCtrl+Shift+T")?,
                    &line()?,
                    &item("close", "關閉", "CmdOrCtrl+W")?,
                ],
            )?,
            &menu(
                "編輯",
                &[
                    &Item::undo(app, Some("還原"))?,
                    &Item::redo(app, Some("重做"))?,
                    &line()?,
                    &Item::cut(app, Some("剪下"))?,
                    &Item::copy(app, Some("拷貝"))?,
                    &Item::paste(app, Some("貼上"))?,
                    &Item::select_all(app, Some("全選"))?,
                    &line()?,
                    &item("find", "搜尋主機", "CmdOrCtrl+F")?,
                ],
            )?,
            &menu(
                "顯示方式",
                &[
                    &item("sidebar", "顯示或隱藏側邊欄", "CmdOrCtrl+Ctrl+S")?,
                    &item("refresh", "重新整理", "CmdOrCtrl+R")?,
                    &line()?,
                    &Item::fullscreen(app, Some("進入或離開全螢幕"))?,
                ],
            )?,
            &menu("視窗", &[&Item::minimize(app, Some("縮到最小"))?, &Item::maximize(app, Some("縮放"))?])?,
        ],
    )
}
