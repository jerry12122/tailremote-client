//! 「遠端工具」視窗：雙欄檔案和終端機。每台主機一個視窗，視窗標籤決定它能碰哪一台。
use crate::{
    hub::{is_local, HUB},
    state::AppState,
    workspace,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, Webview, WebviewUrl, WebviewWindowBuilder};
use trc_net::{remote::Remote, secrets, upload::Error, Dialer};
use url::Url;

type Result<T> = std::result::Result<T, String>;

/// 資料夾最多走幾層，避免被對方的清單帶著繞圈
const MAX_DEPTH: usize = 64;

#[derive(Default)]
pub struct Tools {
    /// 視窗標籤 → 主機
    windows: Mutex<HashMap<String, String>>,
    /// 主機 → 登入好的連線
    remotes: Mutex<HashMap<String, Arc<Remote>>>,
    next: std::sync::atomic::AtomicU32,
}

fn host_of(view: &Webview) -> Result<String> {
    let tools = view.state::<Tools>();
    let id = tools.windows.lock().unwrap().get(view.label()).cloned();
    id.ok_or_else(|| "這個畫面不能執行這個動作".into())
}

#[tauri::command]
pub async fn show_tools(view: Webview, app: AppHandle, id: String) -> Result<()> {
    if view.label() != HUB {
        return Err("只有主視窗能執行這個動作".into());
    }
    let state = app.state::<AppState>();
    let host = state.find(&id).ok_or("找不到這台主機")?;
    let tools = app.state::<Tools>();
    let open = tools.windows.lock().unwrap().iter().find(|(_, h)| **h == id).map(|(l, _)| l.clone());
    if let Some(window) = open.as_ref().and_then(|l| app.get_webview_window(l)) {
        let _ = window.unminimize();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let label = format!("tools-{}", tools.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    tools.windows.lock().unwrap().insert(label.clone(), id);
    let window = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("tools.html".into()))
        .title(format!("{} — 遠端工具", host.name))
        .inner_size(960.0, 620.0)
        .min_inner_size(640.0, 420.0)
        .data_directory(state.dir.join("webview-data"))
        // 兩欄之間的拖放由網頁自己處理
        .disable_drag_drop_handler()
        .on_navigation(is_local)
        .build()
        .map_err(|e| e.to_string())?;
    workspace::themed(&window.as_ref().window());
    Ok(())
}

async fn connect(app: &AppHandle, id: &str) -> Result<Arc<Remote>> {
    let tools = app.state::<Tools>();
    if let Some(remote) = tools.remotes.lock().unwrap().get(id) {
        return Ok(remote.clone());
    }
    let host = app.state::<AppState>().find(id).ok_or("找不到這台主機")?;
    let key = id.to_owned();
    // 鑰匙圈可能會跳系統確認視窗
    let password = if host.prefs.has_credential {
        tauri::async_runtime::spawn_blocking(move || secrets::get(&key)).await.ok().flatten()
    } else {
        None
    };
    let password = password.ok_or("這台主機還沒有存密碼。在主視窗的主機設定裡存好，再回來重試")?;
    let url = Url::parse(&host.url).map_err(|e| e.to_string())?;
    let dialer = Arc::new(Dialer::new().map_err(|e| e.to_string())?);
    let remote = Arc::new(Remote::new(dialer, url, host.prefs.allow_invalid_cert));
    remote.login(&password).await.map_err(|e| e.explain(&host.name))?;
    tools.remotes.lock().unwrap().insert(id.to_owned(), remote.clone());
    Ok(remote)
}

/// 主機重開會讓登入失效：丟掉舊的，重新登入再做一次。
async fn with_remote<T, F, Fut>(app: &AppHandle, id: &str, run: F) -> Result<T>
where
    F: Fn(Arc<Remote>) -> Fut,
    Fut: Future<Output = std::result::Result<T, Error>>,
{
    let mut result = run(connect(app, id).await?).await;
    if matches!(result, Err(Error::CodeNeeded)) {
        app.state::<Tools>().remotes.lock().unwrap().remove(id);
        result = run(connect(app, id).await?).await;
    }
    result.map_err(|e| {
        let name = app.state::<AppState>().find(id).map_or_else(|| id.to_owned(), |h| h.name);
        e.explain(&name)
    })
}

#[tauri::command]
pub async fn tool_list(view: Webview, app: AppHandle, path: String) -> Result<Value> {
    let id = host_of(&view)?;
    with_remote(&app, &id, |r| {
        let path = path.clone();
        async move { r.list(&path).await }
    })
    .await
}

#[tauri::command]
pub async fn tool_mkdir(view: Webview, app: AppHandle, path: String) -> Result<()> {
    let id = host_of(&view)?;
    with_remote(&app, &id, |r| {
        let path = path.clone();
        async move { r.mkdir(&path).await }
    })
    .await
}

/// 區網直連記下的憑證指紋。走 Tailscale 的主機沒有。
#[tauri::command]
pub async fn tool_fingerprint(view: Webview, app: AppHandle) -> Result<Option<String>> {
    let id = host_of(&view)?;
    let host = app.state::<AppState>().find(&id).ok_or("找不到這台主機")?;
    let url = Url::parse(&host.url).map_err(|e| e.to_string())?;
    Ok(trc_net::pins::pinned(&trc_net::authority(&url)))
}

/// 本機資料夾，格式和主機的清單一樣。
#[tauri::command]
pub async fn local_list(view: Webview, path: String) -> Result<Value> {
    host_of(&view)?;
    let dir = if path.is_empty() {
        std::env::home_dir().ok_or("找不到你的使用者資料夾")?
    } else {
        PathBuf::from(&path)
    };
    tauri::async_runtime::spawn_blocking(move || {
        let read = fs::read_dir(&dir).map_err(|e| format!("打不開這個資料夾：{e}"))?;
        let entries: Vec<Value> = read
            .filter_map(|e| e.ok())
            .take(20_000)
            .map(|entry| {
                let meta = fs::metadata(entry.path()).ok();
                let dir = meta.as_ref().is_some_and(|m| m.is_dir());
                let name = entry.file_name().to_string_lossy().into_owned();
                let modified = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                json!({
                    "hidden": name.starts_with('.'),
                    "name": name,
                    "dir": dir,
                    "size": if dir { 0 } else { meta.map_or(0, |m| m.len()) },
                    "modified": modified.map_or(0, |d| d.as_secs()),
                })
            })
            .collect();
        let drives: Vec<String> = if cfg!(windows) {
            ('A'..='Z').map(|c| format!("{c}:\\")).filter(|d| Path::new(d).exists()).collect()
        } else {
            vec!["/".into()]
        };
        Ok(json!({ "path": dir.to_string_lossy(), "drives": drives, "entries": entries }))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 對方給的名字只能當單一一層檔名用。
fn plain_name(name: &str) -> bool {
    !(name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']) || name.chars().any(char::is_control))
}

fn join_remote(dir: &str, name: &str) -> String {
    format!("{}\\{name}", dir.trim_end_matches('\\'))
}

#[derive(Clone, Serialize)]
struct Progress {
    name: String,
    done: u64,
    total: u64,
}

/// 傳送中最多每 100 毫秒回報一次。
fn reporter(app: &AppHandle, label: &str, name: &str, total: u64) -> impl FnMut(u64) {
    let (app, label, name) = (app.clone(), label.to_owned(), name.to_owned());
    let mut last = Instant::now();
    move |done| {
        if done >= total || last.elapsed() >= Duration::from_millis(100) {
            last = Instant::now();
            let _ = app.emit_to(label.as_str(), "copy", Progress { name: name.clone(), done, total });
        }
    }
}

struct Copy<'a> {
    app: &'a AppHandle,
    label: &'a str,
    id: &'a str,
    overwrite: bool,
}

type Step<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

impl Copy<'_> {
    fn upload<'a>(&'a self, from: PathBuf, to_dir: String, depth: usize) -> Step<'a> {
        Box::pin(async move {
            let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("不是檔案")?;
            let meta = fs::symlink_metadata(&from).map_err(|e| format!("讀不了 {name}：{e}"))?;
            // 連結可能指回上層
            if meta.is_symlink() || depth > MAX_DEPTH {
                return Ok(());
            }
            let target = join_remote(&to_dir, &name);
            if meta.is_dir() {
                with_remote(self.app, self.id, |r| {
                    let target = target.clone();
                    async move { r.mkdir(&target).await }
                })
                .await?;
                for entry in fs::read_dir(&from).map_err(|e| format!("讀不了 {name}：{e}"))? {
                    let path = entry.map_err(|e| e.to_string())?.path();
                    self.upload(path, target.clone(), depth + 1).await?;
                }
                return Ok(());
            }
            with_remote(self.app, self.id, |r| {
                let (from, target) = (from.clone(), target.clone());
                let report = reporter(self.app, self.label, &name, meta.len());
                let overwrite = self.overwrite;
                async move { r.upload(&from, &target, overwrite, report).await }
            })
            .await
        })
    }

    fn download<'a>(&'a self, from: String, dir: bool, size: u64, to_dir: PathBuf, depth: usize) -> Step<'a> {
        Box::pin(async move {
            let name = from.rsplit(['\\', '/']).next().unwrap_or_default().to_owned();
            if !plain_name(&name) || depth > MAX_DEPTH {
                return Err("主機給的檔名不能用".into());
            }
            let target = to_dir.join(&name);
            if dir {
                fs::create_dir_all(&target).map_err(|e| format!("建不了 {name}：{e}"))?;
                let listing = with_remote(self.app, self.id, |r| {
                    let from = from.clone();
                    async move { r.list(&from).await }
                })
                .await?;
                for entry in listing["entries"].as_array().into_iter().flatten() {
                    let child = entry["name"].as_str().filter(|n| plain_name(n)).ok_or("主機給的檔名不能用")?;
                    let (dir, size) = (entry["dir"].as_bool().unwrap_or(false), entry["size"].as_u64().unwrap_or(0));
                    self.download(join_remote(&from, child), dir, size, target.clone(), depth + 1).await?;
                }
                return Ok(());
            }
            if !self.overwrite && target.exists() {
                return Err(format!("{name} 已經存在"));
            }
            with_remote(self.app, self.id, |r| {
                let (from, target) = (from.clone(), target.clone());
                let report = reporter(self.app, self.label, &name, size);
                async move { r.download(&from, &target, report).await }
            })
            .await
            .map(drop)
        })
    }
}

#[tauri::command]
pub async fn tool_upload(view: Webview, app: AppHandle, from: String, to: String, overwrite: bool) -> Result<()> {
    let id = host_of(&view)?;
    let copy = Copy { app: &app, label: view.label(), id: &id, overwrite };
    copy.upload(PathBuf::from(from), to, 0).await
}

#[tauri::command]
pub async fn tool_download(
    view: Webview,
    app: AppHandle,
    from: String,
    dir: bool,
    size: u64,
    to: String,
    overwrite: bool,
) -> Result<()> {
    let id = host_of(&view)?;
    let copy = Copy { app: &app, label: view.label(), id: &id, overwrite };
    copy.download(from, dir, size, PathBuf::from(to), 0).await
}

#[tauri::command]
pub async fn term_open(view: Webview, app: AppHandle, cols: u16, rows: u16) -> Result<String> {
    let id = host_of(&view)?;
    with_remote(&app, &id, |r| async move { r.open_terminal(cols, rows).await }).await
}

#[derive(Serialize)]
pub struct Chunk {
    data: Vec<u8>,
    next: u64,
    closed: bool,
}

#[tauri::command]
pub async fn term_read(view: Webview, app: AppHandle, term: String, after: u64) -> Result<Chunk> {
    let id = host_of(&view)?;
    with_remote(&app, &id, |r| {
        let term = term.clone();
        async move { r.read_terminal(&term, after).await }
    })
    .await
    .map(|o| Chunk { data: o.data, next: o.next, closed: o.closed })
}

#[tauri::command]
pub async fn term_write(view: Webview, app: AppHandle, term: String, data: String) -> Result<()> {
    let id = host_of(&view)?;
    with_remote(&app, &id, |r| {
        let (term, data) = (term.clone(), data.clone());
        async move { r.write_terminal(&term, data.as_bytes()).await }
    })
    .await
}

#[tauri::command]
pub async fn term_resize(view: Webview, app: AppHandle, term: String, cols: u16, rows: u16) -> Result<()> {
    let id = host_of(&view)?;
    with_remote(&app, &id, |r| {
        let term = term.clone();
        async move { r.resize_terminal(&term, cols, rows).await }
    })
    .await
}

#[tauri::command]
pub async fn term_close(view: Webview, app: AppHandle, term: String) -> Result<()> {
    let id = host_of(&view)?;
    with_remote(&app, &id, |r| {
        let term = term.clone();
        async move { r.close_terminal(&term).await }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_the_host() {
        assert!(plain_name("報告.txt"));
        for bad in ["", ".", "..", "a/b", "a\\b", "C:x", "a\nb"] {
            assert!(!plain_name(bad), "{bad:?}");
        }
        assert_eq!(join_remote("C:\\", "a"), "C:\\a");
        assert_eq!(join_remote("C:\\x\\", "a"), "C:\\x\\a");
    }
}
