//! 主視窗的分頁和獨立視窗：誰在哪個視窗、現在顯示哪一個、放在什麼位置。
//!
//! 每個遠端畫面都是一個 WebView。放在分頁時蓋在主視窗右半邊，拉出去時整個搬到自己的視窗，
//! 網頁不重新載入，連線不會斷。
use crate::{
    hub::{self, HUB, MAIN, TITLE},
    native::raise,
    session,
    state::{publish, AppState},
    transfers,
};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};
use tauri::{
    window::{Color, WindowBuilder},
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Rect, Webview, Window, WindowEvent,
};
use trc_core::{
    geometry::{self, Area, Geometry},
    hosts::{same_origin, Host, Prefs},
    router::Lock,
    tabs::Tabs,
};
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Connecting,
    Ready,
    Failed,
}

#[derive(Clone)]
struct Session {
    id: String,
    url: Url,
    name: String,
    window: String,
    status: Status,
    lock: Lock,
}

#[derive(Default)]
pub struct Workspace {
    tabs: Mutex<Tabs>,
    sessions: Mutex<HashMap<String, Session>>,
    /// 左邊列表和上方分頁列佔掉的寬高（邏輯像素），由畫面回報
    inset: Mutex<(f64, f64)>,
    /// 主視窗開著對話框時，遠端畫面先讓開，不然會蓋住它
    covered: AtomicBool,
}

#[derive(Serialize, Clone)]
struct TabView {
    label: String,
    id: String,
    name: String,
    status: Status,
}

/// 給畫面的分頁清單。
#[derive(Serialize, Clone)]
pub struct Layout {
    tabs: Vec<TabView>,
    active: Option<String>,
    /// 開在獨立視窗裡的主機
    windows: Vec<String>,
}

impl Workspace {
    fn session(&self, label: &str) -> Option<Session> {
        self.sessions.lock().unwrap().get(label).cloned()
    }

    fn edit(&self, label: &str, f: impl FnOnce(&mut Session)) {
        if let Some(s) = self.sessions.lock().unwrap().get_mut(label) {
            f(s);
        }
    }

    /// 回傳這個遠端畫面所在的視窗；還沒開就是 None。
    pub fn window_of(&self, label: &str) -> Option<String> {
        self.session(label).map(|s| s.window)
    }

    /// 同一個網址已經開著就回傳它。清單裡可能有兩筆同一個網址；
    /// 同一個網頁開兩份，TailRemote 會把先開的停掉。
    pub fn showing(&self, url: &Url) -> Option<String> {
        self.sessions.lock().unwrap().iter().find(|(_, s)| same_origin(&s.url, url)).map(|(l, _)| l.clone())
    }

    pub fn has_tabs(&self) -> bool {
        self.tabs.lock().unwrap().active().is_some()
    }

    pub fn sidebar_hidden(&self) -> bool {
        self.inset.lock().unwrap().0 <= 0.0
    }

    pub fn active(&self) -> Option<String> {
        self.tabs.lock().unwrap().active().map(str::to_owned)
    }

    pub fn neighbor(&self, forward: bool) -> Option<String> {
        self.tabs.lock().unwrap().neighbor(forward).map(str::to_owned)
    }

    pub fn layout(&self) -> Layout {
        let sessions = self.sessions.lock().unwrap();
        let tabs = self.tabs.lock().unwrap();
        let view = |label: &String| {
            sessions.get(label).map(|s| TabView { label: label.clone(), id: s.id.clone(), name: s.name.clone(), status: s.status })
        };
        Layout {
            tabs: tabs.order().iter().filter_map(view).collect(),
            active: tabs.active().map(str::to_owned),
            windows: sessions.iter().filter(|(l, _)| !tabs.contains(l)).map(|(_, s)| s.id.clone()).collect(),
        }
    }
}

fn emit(app: &AppHandle) {
    let _ = app.emit_to(HUB, "tabs", app.state::<AppState>().workspace.layout());
}

/// 登記一個新的遠端畫面。要在建立 WebView 之前做，載入事件才找得到它。
pub fn add(app: &AppHandle, label: &str, host: &Host, home: &Url, window: &str) {
    let ws = &app.state::<AppState>().workspace;
    let session =
        Session { id: host.id.clone(), url: home.clone(), name: host.name.clone(), window: window.into(), status: Status::Connecting, lock: Lock::Off };
    ws.sessions.lock().unwrap().insert(label.into(), session);
    if window == MAIN {
        ws.tabs.lock().unwrap().open(label);
    }
}

pub fn set_status(app: &AppHandle, label: &str, status: Status) {
    app.state::<AppState>().workspace.edit(label, |s| s.status = status);
    emit(app);
}

/// 主機改名後，分頁和視窗標題跟著改。
pub fn rename(app: &AppHandle, label: &str, name: String) {
    let ws = &app.state::<AppState>().workspace;
    ws.edit(label, |s| s.name = name);
    if let Some(window) = ws.window_of(label).and_then(|w| app.get_window(&w)) {
        emit(app);
        retitle(app, &window);
    }
}

/// 遠端畫面在視窗裡的位置。分頁讓出左邊和上面，獨立視窗佔滿。
pub fn bounds(app: &AppHandle, window: &Window) -> tauri::Result<Rect> {
    let size = window.inner_size()?;
    let mut at = (0, 0);
    // Windows 上網頁要求全螢幕時，整個視窗都是它的；macOS 的網頁全螢幕自己會開新視窗
    if window.label() == MAIN && !(cfg!(windows) && window.is_fullscreen()?) {
        let scale = window.scale_factor()?;
        let (left, top) = *app.state::<AppState>().workspace.inset.lock().unwrap();
        at = ((left * scale).round() as u32, (top * scale).round() as u32);
    }
    Ok(Rect {
        position: PhysicalPosition::new(at.0 as i32, at.1 as i32).into(),
        size: PhysicalSize::new(size.width.saturating_sub(at.0).max(1), size.height.saturating_sub(at.1).max(1)).into(),
    })
}

/// 視窗大小變了，重新擺放看得到的遠端畫面。
fn arrange(app: &AppHandle, window: &Window) {
    let ws = &app.state::<AppState>().workspace;
    let label = if window.label() == MAIN {
        ws.active()
    } else {
        ws.sessions.lock().unwrap().iter().find(|(_, s)| s.window == window.label()).map(|(l, _)| l.clone())
    };
    if let (Some(view), Ok(rect)) = (label.and_then(|l| app.get_webview(&l)), bounds(app, window)) {
        let _ = view.set_bounds(rect);
    }
}

pub fn set_inset(app: &AppHandle, left: f64, top: f64) {
    let ws = &app.state::<AppState>().workspace;
    let sane = |v: f64| if v.is_finite() { v.clamp(0.0, 4000.0) } else { 0.0 };
    *ws.inset.lock().unwrap() = (sane(left), sane(top));
    if let Some(window) = app.get_window(MAIN) {
        arrange(app, &window);
        hub::update_visible(app, &window);
    }
}

/// 讓畫面跟上分頁清單。新的先蓋上去、拿到焦點，舊的才藏起來，中間不會閃一下空白。
fn apply(app: &AppHandle, focus: bool) {
    let state = app.state::<AppState>();
    let ws = &state.workspace;
    emit(app);
    let Some(window) = app.get_window(MAIN) else { return };
    let (order, active) = {
        let tabs = ws.tabs.lock().unwrap();
        (tabs.order().to_vec(), tabs.active().map(str::to_owned))
    };
    let shown = active.filter(|_| !ws.covered.load(Ordering::Relaxed));
    match shown.as_ref().and_then(|l| app.get_webview(l)) {
        Some(view) => {
            if let Ok(rect) = bounds(app, &window) {
                let _ = view.set_bounds(rect);
            }
            raise(&view);
            let _ = view.show();
            if focus {
                focus_view(app, &view);
            }
        }
        None if focus => {
            if let Some(hub) = app.get_webview(HUB) {
                let _ = hub.set_focus();
            }
        }
        None => {}
    }
    for label in order.iter().filter(|l| Some(*l) != shown.as_ref()) {
        if let Some(view) = app.get_webview(label) {
            let _ = view.hide();
        }
    }
    hub::update_visible(app, &window);
    retitle(app, &window);
}

pub fn focus_view(app: &AppHandle, view: &Webview) {
    let _ = view.set_focus();
    // Windows 由 WebView2 回報焦點；macOS 沒有這個事件，自己說
    if cfg!(target_os = "macos") {
        app.state::<AppState>().capture.focus(view.window().label(), view.label());
    }
}

/// 切到一個分頁或獨立視窗。
pub fn reveal(app: &AppHandle, label: &str) {
    let ws = &app.state::<AppState>().workspace;
    let Some(window) = ws.window_of(label).and_then(|w| app.get_window(&w)) else { return };
    if window.label() == MAIN {
        leave_fullscreen(app, &window, label);
        ws.tabs.lock().unwrap().select(label);
        apply(app, true);
    } else if let Some(view) = app.get_webview(label) {
        let _ = window.unminimize();
        let _ = window.set_focus();
        focus_view(app, &view);
        return;
    }
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// 全螢幕是某一個網頁要求的。要換成別的分頁時先退出來，不然新的分頁沒有辦法離開全螢幕。
fn leave_fullscreen(app: &AppHandle, window: &Window, next: &str) {
    let current = app.state::<AppState>().workspace.active();
    if cfg!(windows) && window.is_fullscreen().unwrap_or(false) && current.as_deref() != Some(next) {
        if let Some(view) = current.and_then(|l| app.get_webview(&l)) {
            let _ = view.eval("document.fullscreenElement&&document.exitFullscreen()");
        }
        let _ = window.set_fullscreen(false);
    }
}

/// 對話框開著時把遠端畫面藏起來。
pub fn cover(app: &AppHandle, on: bool) {
    let ws = &app.state::<AppState>().workspace;
    if ws.covered.swap(on, Ordering::Relaxed) != on {
        // 關掉對話框後焦點留在原本的按鈕上，不要跳進遠端
        apply(app, false);
    }
}

/// 關掉一個遠端畫面，不管在分頁還是獨立視窗。
pub fn close(app: &AppHandle, label: &str) {
    let Some(window) = app.state::<AppState>().workspace.window_of(label).and_then(|w| app.get_window(&w)) else { return };
    if window.label() != MAIN {
        let _ = window.close();
        return;
    }
    leave_fullscreen(app, &window, "");
    // 先讓鄰居拿到焦點再關，按鍵才會先放開
    forget(app, label);
    apply(app, true);
    if let Some(view) = app.get_webview(label) {
        let _ = view.close();
    }
}

pub fn forget(app: &AppHandle, label: &str) {
    let state = app.state::<AppState>();
    state.capture.detach(label);
    state.workspace.sessions.lock().unwrap().remove(label);
    state.workspace.tabs.lock().unwrap().remove(label);
    state.transfers.abandon(&format!("{label}|"));
}

/// 為一台主機開獨立視窗（還沒顯示）。
pub fn host_window(app: &AppHandle, label: &str, host_id: &str, name: &str) -> tauri::Result<Window> {
    let window = WindowBuilder::new(app, label.replacen("session-", "window-", 1))
        .title(title(name, Lock::Off))
        .inner_size(geometry::DEFAULT_SIZE.0 as f64, geometry::DEFAULT_SIZE.1 as f64)
        .min_inner_size(320.0, 240.0)
        .center()
        .visible(false)
        .background_color(session::BACKDROP)
        .build()?;
    restore(app, &window, host_id);
    Ok(window)
}

/// 分頁移到自己的視窗，或從視窗放回分頁。WebView 整個搬過去，不重新載入。
pub fn relocate(app: &AppHandle, label: &str, own: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let ws = &state.workspace;
    let (Some(session), Some(view)) = (ws.session(label), app.get_webview(label)) else {
        return Err("這台主機已經關掉了".into());
    };
    if own == (session.window != MAIN) {
        reveal(app, label);
        return Ok(());
    }
    let old = app.get_window(&session.window);
    let window = if own {
        if let Some(main) = &old {
            leave_fullscreen(app, main, "");
        }
        host_window(app, label, &session.id, &session.name).map_err(|e| e.to_string())?
    } else {
        hub::show(app).map_err(|e| e.to_string())?;
        app.get_window(MAIN).ok_or("無法開啟主視窗")?
    };
    view.reparent(&window).map_err(|e| e.to_string())?;
    ws.edit(label, |s| (s.window, s.lock) = (window.label().into(), Lock::Off));
    state.capture.relocate(label, window.label());
    if own {
        ws.tabs.lock().unwrap().remove(label);
        if let Ok(rect) = bounds(app, &window) {
            let _ = view.set_bounds(rect);
        }
        raise(&view);
        let _ = view.show();
        apply(app, false);
        let _ = window.show();
        let _ = window.set_focus();
        focus_view(app, &view);
    } else {
        ws.tabs.lock().unwrap().open(label);
        apply(app, true);
        if let Some(old) = old {
            save(&state, &old, &session.id);
            let _ = old.destroy();
        }
    }
    remember_choice(app, &session.id, own);
    Ok(())
}

/// 下次開這台主機時，照上次的方式開。
pub fn remember_choice(app: &AppHandle, id: &str, own_window: bool) {
    let changed = app.state::<AppState>().edit_hosts(|h| {
        let prefs = Prefs { own_window, ..h.prefs(id) };
        h.set_prefs(id, prefs);
        Ok(())
    });
    if changed.is_ok() {
        publish(app);
    }
}

pub fn set_lock(app: &AppHandle, label: &str, lock: Lock) {
    let ws = &app.state::<AppState>().workspace;
    ws.edit(label, |s| s.lock = lock);
    if let Some(window) = ws.window_of(label).and_then(|w| app.get_window(&w)) {
        if window.label() != MAIN || ws.active().as_deref() == Some(label) {
            retitle(app, &window);
        }
    }
}

fn retitle(app: &AppHandle, window: &Window) {
    let ws = &app.state::<AppState>().workspace;
    let session = if window.label() == MAIN {
        ws.active().and_then(|l| ws.session(&l))
    } else {
        ws.sessions.lock().unwrap().values().find(|s| s.window == window.label()).cloned()
    };
    let _ = window.set_title(&session.map_or(TITLE.into(), |s| title(&s.name, s.lock)));
}

fn title(name: &str, lock: Lock) -> String {
    let hint = match (lock, cfg!(target_os = "macos")) {
        (Lock::Off, _) => return format!("{name} - TailRemote"),
        (Lock::On, false) => "已鎖定系統熱鍵 - 連按兩下右 Ctrl 釋放",
        (Lock::On, true) => "已鎖定系統熱鍵 - 連按兩下右 Command 釋放",
        (Lock::Released, false) => "系統熱鍵已釋放 - 連按兩下右 Ctrl 重新鎖定",
        (Lock::Released, true) => "系統熱鍵已釋放 - 連按兩下右 Command 重新鎖定",
    };
    format!("{name} - TailRemote [{hint}]")
}

/// 放回上次的位置，並開始記住它。`id` 是 windows.json 裡的名字。
pub fn restore(app: &AppHandle, window: &Window, id: &str) {
    let state = app.state::<AppState>();
    // 先把鎖放掉再動視窗：place 會等主執行緒，主執行緒這時可能正要存別台的位置
    let saved = state.geometry.lock().unwrap().get(id).copied();
    let normal = saved.map(|g| place(window, g)).or_else(|| current(window));
    state.normal.lock().unwrap().insert(window.label().into(), normal);
    state.capture.window(window);
    let (app, win, id) = (app.clone(), window.clone(), id.to_owned());
    window.on_window_event(move |event| on_event(&app, &win, &id, event));
}

fn on_event(app: &AppHandle, window: &Window, id: &str, event: &WindowEvent) {
    let state = app.state::<AppState>();
    let label = window.label();
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            let full = window.is_fullscreen().unwrap_or(false);
            let minimized = window.is_minimized().unwrap_or(false);
            state.capture.set_fullscreen(label, full);
            if !full && !minimized && !window.is_maximized().unwrap_or(true) {
                state.normal.lock().unwrap().insert(label.into(), current(window));
            }
            if matches!(event, WindowEvent::Resized(_)) {
                if !minimized {
                    arrange(app, window);
                }
                hub::update_visible(app, window);
            }
        }
        WindowEvent::ScaleFactorChanged { .. } => arrange(app, window),
        WindowEvent::Focused(focused) => {
            state.capture.front(label, *focused);
            if !focused {
                save(&state, window, id);
            }
            hub::update_visible(app, window);
        }
        WindowEvent::CloseRequested { api, .. } => {
            save(&state, window, id);
            if app.windows().keys().filter(|l| !l.starts_with("password-")).count() == 1 && state.transfers.running() > 0 {
                api.prevent_close();
                tauri::async_runtime::spawn(transfers::confirm_close(app.clone(), window.clone()));
            }
        }
        WindowEvent::Destroyed => {
            state.capture.closed(label);
            state.normal.lock().unwrap().remove(label);
            let gone: Vec<String> = {
                let sessions = state.workspace.sessions.lock().unwrap();
                sessions.iter().filter(|(_, s)| s.window == label).map(|(l, _)| l.clone()).collect()
            };
            gone.iter().for_each(|l| forget(app, l));
            if label == MAIN {
                state.workspace.covered.store(false, Ordering::Relaxed);
                state.hub_visible.store(false, Ordering::Relaxed);
            } else if !gone.is_empty() {
                emit(app);
            }
        }
        _ => {}
    }
}

fn save(state: &AppState, window: &Window, id: &str) {
    let normal = state.normal.lock().unwrap().get(window.label()).copied().flatten();
    if let Some(g) = normal {
        state.save_geometry(id, Geometry { is_maximized: window.is_maximized().unwrap_or(false), ..g });
    }
}

/// 移到存過的位置，回傳「一般大小」時的位置。
fn place(win: &Window, saved: Geometry) -> Geometry {
    let mut monitors = win.available_monitors().unwrap_or_default();
    // 主螢幕排第一，原本的螢幕不見時放這裡
    let primary = win.primary_monitor().ok().flatten().map(|m| *m.position());
    monitors.sort_by_key(|m| Some(*m.position()) != primary);
    let areas: Vec<Area> = monitors
        .iter()
        .map(|m| Area { x: m.position().x, y: m.position().y, width: m.size().width, height: m.size().height })
        .collect();
    let g = geometry::restore(saved, &areas);
    // 跨到縮放比例不同的螢幕時，系統會順手改大小，所以移過去之後再設一次
    for _ in 0..2 {
        let _ = win.set_position(PhysicalPosition::new(g.x, g.y));
        let _ = win.set_size(PhysicalSize::new(g.width, g.height));
    }
    if g.is_maximized {
        let _ = win.maximize();
    }
    g
}

fn current(win: &Window) -> Option<Geometry> {
    let (p, s) = (win.outer_position().ok()?, win.inner_size().ok()?);
    (s.width > 0 && s.height > 0).then_some(Geometry { x: p.x, y: p.y, width: s.width, height: s.height, is_maximized: false })
}

/// 程式自己的視窗：先鋪上底色再顯示，深色模式不會閃一下白的。
pub fn themed(window: &Window) {
    let dark = window.theme().unwrap_or(tauri::Theme::Light) == tauri::Theme::Dark;
    let _ = window.set_background_color(Some(if dark { Color(30, 30, 30, 255) } else { Color(255, 255, 255, 255) }));
}
