//! 沒有存密碼、或存的被拒絕時，由程式自己的小視窗詢問。遠端網頁不能呼叫任何東西：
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
use trc_net::{may_send, secrets};
use url::Url;

const SIZE: (f64, f64) = (360.0, 310.0);
const TICK: Duration = Duration::from_millis(300);

/// `None` 是取消
type Answer = Option<(String, bool)>;

/// 密碼視窗代號 → 正在等回答的那一邊。有登記就代表這個畫面已經有人在顧。
#[derive(Default)]
pub struct Prompts {
    open: Mutex<HashMap<String, UnboundedSender<Answer>>>,
    /// 主機 → 這次執行中被拒絕過的存檔密碼。不再自動送，免得把自己鎖在主機外面。
    rejected: Mutex<HashMap<String, String>>,
}

#[tauri::command]
pub fn password_answer(view: Webview, app: AppHandle, password: Option<String>, remember: bool) -> Result<(), String> {
    if !view.label().starts_with("password-") {
        return Err("只有密碼視窗能執行這個動作".into());
    }
    if password.as_ref().is_some_and(|p| p.is_empty() || p.len() > 256) {
        return Err("請輸入密碼".into());
    }
    if let Some(waiting) = app.state::<Prompts>().open.lock().unwrap().get(view.label()) {
        let _ = waiting.send(password.map(|p| (p, remember)));
    }
    Ok(())
}

/// 能不能自動送存好的密碼：明文連線只送存取碼，被拒絕過的不再送。
fn autofill(home: &Url, saved: &str, rejected: Option<&str>) -> bool {
    may_send(home, saved) && rejected != Some(saved)
}

/// 該不該跳出視窗。剛自動填過的話，空白表單只是還沒送出，要等主機說不對。
fn needs_prompt(state: &str, filled: bool) -> bool {
    state == "wrong" || (state == "form" && !filled)
}

/// 頁面載入後登入：有存好的就自動填，沒有、不能送或被拒絕才問。不需要密碼的主機什麼都不會出現。
pub async fn sign_in(view: Webview, host_id: String, home: Url, saved: Option<String>) {
    let app = view.app_handle().clone();
    let rejected = app.state::<Prompts>().rejected.lock().unwrap().get(&host_id).cloned();
    let filled = saved.as_deref().filter(|s| autofill(&home, s, rejected.as_deref()));
    if let Some(code) = filled {
        let _ = view.eval(inject::credential_script(code));
    }

    let label = view.label().replacen("session-", "password-", 1);
    let (send, mut answers) = unbounded_channel();
    {
        let prompts = app.state::<Prompts>();
        let mut waiting = prompts.open.lock().unwrap();
        if waiting.contains_key(&label) {
            return;
        }
        waiting.insert(label.clone(), send.clone());
    }
    let session = Session { view: &view, host_id: &host_id, home: &home };
    watch(session, &label, filled, saved.is_some(), send, &mut answers).await;
    app.state::<Prompts>().open.lock().unwrap().remove(&label);
    if let Some(window) = app.get_window(&label) {
        let _ = window.destroy();
    }
}

struct Session<'a> {
    view: &'a Webview,
    host_id: &'a str,
    home: &'a Url,
}

async fn watch(
    Session { view, host_id, home }: Session<'_>,
    label: &str,
    filled: Option<&str>,
    has_saved: bool,
    send: UnboundedSender<Answer>,
    answers: &mut UnboundedReceiver<Answer>,
) {
    let app = view.app_handle();
    let deadline = Instant::now() + Duration::from_secs(20);
    let state = loop {
        match auth_state(view).await {
            Some(state) if needs_prompt(&state, filled.is_some()) => break state,
            Some(_) if Instant::now() < deadline => tokio::time::sleep(TICK).await,
            _ => return,
        }
    };
    if let (Some(code), "wrong") = (filled, state.as_str()) {
        app.state::<Prompts>().rejected.lock().unwrap().insert(host_id.to_owned(), code.to_owned());
    }
    let Some(host) = app.state::<AppState>().find(host_id) else { return };
    // 有存卻走到這裡：被拒絕了，或是明文連線不能送
    let insecure = !may_send(home, "");
    let rejected = has_saved && (state == "wrong" || (filled.is_none() && !insecure));
    let Ok(prompt) = open(app, label, &view.window(), &host.name, (insecure, rejected), send) else { return };

    let mut sent: Option<(String, bool, Instant)> = None;
    loop {
        tokio::select! {
            answer = answers.recv() => {
                let Some(Some((password, remember))) = answer else { return };
                if may_send(home, &password) {
                    let _ = view.eval(inject::submit_script(&password));
                    sent = Some((password, remember, Instant::now()));
                } else {
                    fail(&prompt, "這條連線沒有加密，密碼不會送出。只能輸入 6 碼存取碼。");
                }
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
                fail(&prompt, failed);
            }
        }
    }
    if sent.is_some() {
        app.state::<Prompts>().rejected.lock().unwrap().remove(host_id);
    }
    // 主機接受了才存（蓋掉舊的），打錯的不會留在鑰匙圈
    if let Some((password, true, _)) = sent {
        let id = host_id.to_owned();
        let saved = tauri::async_runtime::spawn_blocking(move || secrets::set(&id, &password)).await;
        let result = saved.map_err(|e| e.to_string()).and_then(|r| r).and_then(|()| commands::mark_credential(app, host_id, true));
        if let Err(e) = result {
            fatal::show(&format!("已經連上，但沒有記住密碼。\n\n{e}"));
        }
    }
}

fn fail(prompt: &Webview, why: &str) {
    let _ = prompt.eval(format!("window.passwordFailed&&passwordFailed('{why}')"));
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
fn open(
    app: &AppHandle,
    label: &str,
    parent: &Window,
    name: &str,
    (insecure, rejected): (bool, bool),
    send: UnboundedSender<Answer>,
) -> tauri::Result<Webview> {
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
    let flags = format!("{}{}", if insecure { "&insecure=1" } else { "" }, if rejected { "&rejected=1" } else { "" });
    let page = WebviewBuilder::new(label, WebviewUrl::App(format!("password.html#name={hash}{flags}").into()))
        .auto_resize()
        .data_directory(app.state::<AppState>().dir.join("webview-data"))
        .on_navigation(is_local);
    let page = window.add_child(page, LogicalPosition::new(0, 0), window.inner_size()?)?;
    window.show()?;
    window.set_focus()?;
    page.set_focus()?;
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_password_is_tried_once_then_asked() {
        let https = Url::parse("https://pc:7444/").unwrap();
        let lan = Url::parse("http://pc:7444/").unwrap();
        assert!(autofill(&https, "old password", None));
        // 被拒絕過就不再送；換了新的又可以
        assert!(!autofill(&https, "old password", Some("old password")));
        assert!(autofill(&https, "new password", Some("old password")));
        assert!(autofill(&lan, "A1B2C3", None));
        assert!(!autofill(&lan, "old password", None));

        assert!(needs_prompt("wrong", true) && needs_prompt("wrong", false) && needs_prompt("form", false));
        for state in ["form", "pending", "none"] {
            assert!(!needs_prompt(state, true), "{state}");
        }
    }
}
