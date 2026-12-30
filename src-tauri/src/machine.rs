//! 「這台電腦」：併在一起的主機引擎（安裝目錄裡的 TailRemote.exe）的開關和設定。
//! 引擎只聽 127.0.0.1，靠只有登入使用者讀得到的 local.key 認人，所以改設定不必提權。
use crate::{
    hub::{is_local, HUB},
    state::AppState,
    workspace,
};
use serde_json::{json, Value};
use std::{path::PathBuf, process::Command, time::Duration};
use tauri::{AppHandle, Manager, Webview, WebviewUrl, WebviewWindowBuilder};
use trc_net::{http, Dialer};
use url::Url;

type Result<T> = std::result::Result<T, String>;

pub const LABEL: &str = "machine";
const API: &str = "http://127.0.0.1:17581";

/// 只有 Windows 的安裝版才有引擎。
fn engine() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name("TailRemote.exe");
    (cfg!(windows) && path.is_file()).then_some(path)
}

pub fn installed() -> bool {
    engine().is_some()
}

fn hidden(mut command: Command) -> Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    command
}

/// 「允許被控」就是服務有沒有註冊。
fn enabled() -> bool {
    let mut sc = hidden(Command::new("sc.exe"));
    sc.args(["query", "TailRemote"]).output().is_ok_and(|o| o.status.success())
}

/// 服務之外，使用者工作階段裡還要有一個引擎行程（擷取畫面要用）。重複啟動會自己結束。
pub fn start_engine() {
    if let Some(engine) = engine() {
        if enabled() {
            let _ = Command::new(engine).arg("--background").spawn();
        }
    }
}

async fn api(method: &str, path: &str, body: &[u8]) -> Result<Value> {
    let key_file = PathBuf::from(std::env::var_os("ProgramData").ok_or("找不到 ProgramData")?).join("TailRemote").join("local.key");
    let key = std::fs::read_to_string(key_file).map_err(|_| "讀不到本機金鑰。被控服務可能還沒啟動")?;
    let url = Url::parse(API).map_err(|e| e.to_string())?;
    let dialer = Dialer::new().map_err(|e| e.to_string())?;
    let conn = dialer.connect(&url, false).await.map_err(|_| "連不上本機的被控服務")?;
    let headers = [("X-TailRemote-Local", key.trim()), ("Content-Type", "application/json")];
    let reply = http::send(method, conn, &url, path, &headers, body, body.len() as u64, |_| {}, Duration::from_secs(20))
        .await
        .map_err(|e| format!("本機服務沒有回應：{e}"))?;
    let value: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
    if (200..300).contains(&reply.status) {
        Ok(value)
    } else {
        Err(value["error"].as_str().map_or_else(|| format!("本機服務回應 {}", reply.status), str::to_owned))
    }
}

fn own(view: &Webview) -> Result<()> {
    if view.label() == LABEL {
        Ok(())
    } else {
        Err("這個畫面不能執行這個動作".into())
    }
}

#[tauri::command]
pub async fn show_machine(view: Webview, app: AppHandle) -> Result<()> {
    if view.label() != HUB {
        return Err("只有主視窗能執行這個動作".into());
    }
    show(&app)
}

pub fn show(app: &AppHandle) -> Result<()> {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.unminimize();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("machine.html".into()))
        .title("這台電腦")
        .inner_size(560.0, 680.0)
        .min_inner_size(440.0, 420.0)
        .data_directory(app.state::<AppState>().dir.join("webview-data"))
        .on_navigation(is_local)
        .build()
        .map_err(|e| e.to_string())?;
    workspace::themed(&window.as_ref().window());
    Ok(())
}

#[tauri::command]
pub async fn machine_status(view: Webview) -> Result<Value> {
    own(&view)?;
    let (installed, enabled) = (installed(), installed() && enabled());
    let mut status = json!({ "installed": installed, "enabled": enabled });
    if enabled {
        match api("GET", "/api/status", b"").await {
            Ok(host) => status["host"] = host,
            Err(e) => status["error"] = e.into(),
        }
    }
    Ok(status)
}

/// 開或關「允許被控」。要動到 Windows 服務，所以會跳出系統的權限確認。
#[tauri::command]
pub async fn machine_enable(view: Webview, on: bool) -> Result<()> {
    own(&view)?;
    let engine = engine().ok_or("這個版本沒有附被控元件")?;
    let script = format!(
        "$p = Start-Process -FilePath '{}' -ArgumentList '{}' -Verb RunAs -PassThru; $p.WaitForExit(); exit $p.ExitCode",
        engine.to_string_lossy().replace('\'', "''"),
        if on { "--enable" } else { "--disable" }
    );
    let status = tauri::async_runtime::spawn_blocking(move || {
        let mut shell = hidden(Command::new("powershell.exe"));
        shell.args(["-NoProfile", "-NonInteractive", "-Command", &script]).status()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("沒有完成。可能是取消了權限確認".into());
    }
    if on {
        start_engine();
    }
    Ok(())
}

#[tauri::command]
pub async fn machine_apply(view: Webview, settings: Value) -> Result<Value> {
    own(&view)?;
    api("POST", "/api/direct", settings.to_string().as_bytes()).await
}

#[tauri::command]
pub async fn machine_disconnect(view: Webview) -> Result<()> {
    own(&view)?;
    api("POST", "/api/disconnect", b"{}").await.map(drop)
}
