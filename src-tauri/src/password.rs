//! 沒有存密碼時，由程式自己的小視窗詢問。遠端網頁不能呼叫任何東西：
//! 是程式去讀它的登入表單狀態，再把使用者打的密碼填進去。
use crate::{commands, fatal, hub::is_local, state::AppState, workspace};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{
    webview::WebviewBuilder, window::WindowBuilder, AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalPosition,
    Webview, WebviewUrl, Window, WindowEvent,
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use trc_core::inject;
use trc_net::secrets;

const SIZE: (f64, f64) = (360.0, 270.0);
const TICK: Duration = Duration::from_millis(300);

/// `None` 是取消
type Answer = Option<(String, bool)>;

/// 密碼視窗代號 → 正在等回答的那一邊。有登記就代表這個畫面已經有人在顧。
#[derive(Default)]
pub struct Prompts(Mutex<HashMap<String, UnboundedSender<Answer>>>);

#[tauri::command]
pub fn password_answer(view: Webview, app: AppHandle, password: Option<String>, remember: bool) -> Result<(), String> {
    if !view.label().starts_with("password-") {
        return Err("只有密碼視窗能執行這個動作".into());
    }
    if password.as_ref().is_some_and(|p| p.is_empty() || p.len() > 256) {
        return Err("請輸入密碼".into());
    }
    if let Some(waiting) = app.state::<Prompts>().0.lock().unwrap().get(view.label()) {
        let _ = waiting.send(password.map(|p| (p, remember)));
    }
    Ok(())
}

/// 網頁要求登入時才問；不需要密碼的主機什麼都不會出現。
pub async fn ask(view: Webview, host_id: String) {
    let app = view.app_handle().clone();
    let label = view.label().replacen("session-", "password-", 1);
    let (send, mut answers) = unbounded_channel();
    {
        let prompts = app.state::<Prompts>();
        let mut waiting = prompts.0.lock().unwrap();
        if waiting.contains_key(&label) {
            return;
        }
        waiting.insert(label.clone(), send.clone());
    }
    watch(&view, &host_id, &label, send, &mut answers).await;
    app.state::<Prompts>().0.lock().unwrap().remove(&label);
    if let Some(window) = app.get_window(&label) {
        let _ = window.destroy();
    }
}

async fn watch(view: &Webview, host_id: &str, label: &str, send: UnboundedSender<Answer>, answers: &mut UnboundedReceiver<Answer>) {
    let app = view.app_handle();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match auth_state(view).await.as_deref() {
            Some("form" | "wrong") => break,
            Some(_) if Instant::now() < deadline => tokio::time::sleep(TICK).await,
            _ => return,
        }
    }
    let Some(host) = app.state::<AppState>().find(host_id) else { return };
    let Ok(prompt) = open(app, label, &view.window(), &host.name, send) else { return };

    let mut sent: Option<(String, bool, Instant)> = None;
    loop {
        tokio::select! {
            answer = answers.recv() => {
                let Some(Some((password, remember))) = answer else { return };
                let _ = view.eval(inject::submit_script(&password));
                sent = Some((password, remember, Instant::now()));
            }
            _ = tokio::time::sleep(TICK) => {
                let Some(state) = auth_state(view).await else { return };
                let failed = match (state.as_str(), &sent) {
                    // 登入表單收起來了：登入成功，或使用者自己在網頁上登入了
                    ("none", _) => break,
                    ("wrong", Some(_)) => "主機沒有接受這個密碼。錯太多次會暫時鎖住。",
                    (_, Some((_, _, at))) if at.elapsed() > Duration::from_secs(15) => "主機沒有回應，請再試一次。",
                    _ => continue,
                };
                sent = None;
                let _ = prompt.eval(format!("window.passwordFailed&&passwordFailed('{failed}')"));
            }
        }
    }
    // 主機接受了才存，打錯的不會留在鑰匙圈
    if let Some((password, true, _)) = sent {
        let id = host_id.to_owned();
        let saved = tauri::async_runtime::spawn_blocking(move || secrets::set(&id, &password)).await;
        let result = saved.map_err(|e| e.to_string()).and_then(|r| r).and_then(|()| commands::mark_credential(app, host_id, true));
        if let Err(e) = result {
            fatal::show(&format!("已經連上，但沒有記住密碼。\n\n{e}"));
        }
    }
}

/// 畫面關掉了就是 `None`。頁面忙到沒回話當作還在處理。
async fn auth_state(view: &Webview) -> Option<String> {
    view.app_handle().get_webview(view.label())?;
    let (send, mut got) = unbounded_channel();
    view.eval_with_callback("window.__trc?__trc.authState():'none'", move |json| drop(send.send(json))).ok()?;
    let json = tokio::time::timeout(Duration::from_secs(2), got.recv()).await.ok().flatten();
    Some(json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_else(|| "pending".into()))
}

/// 掛在連線畫面所在視窗上的小視窗，蓋在它中間。
fn open(app: &AppHandle, label: &str, parent: &Window, name: &str, send: UnboundedSender<Answer>) -> tauri::Result<Webview> {
    let window = WindowBuilder::new(app, label)
        .title("輸入密碼")
        .inner_size(SIZE.0, SIZE.1)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .center()
        .visible(false)
        .parent(parent)?
        .build()?;
    workspace::themed(&window);
    let (at, size, scale) = (parent.inner_position()?, parent.inner_size()?, parent.scale_factor()?);
    let own = LogicalSize::new(SIZE.0, SIZE.1).to_physical::<u32>(scale);
    let _ = window.set_position(PhysicalPosition::new(
        at.x + (size.width as i32 - own.width as i32) / 2,
        at.y + (size.height as i32 - own.height as i32) / 2,
    ));
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            let _ = send.send(None);
        }
    });
    let hash: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
    let page = WebviewBuilder::new(label, WebviewUrl::App(format!("password.html#name={hash}").into()))
        .auto_resize()
        .data_directory(app.state::<AppState>().dir.join("webview-data"))
        .on_navigation(is_local);
    let page = window.add_child(page, LogicalPosition::new(0, 0), window.inner_size()?)?;
    window.show()?;
    window.set_focus()?;
    page.set_focus()?;
    Ok(page)
}
