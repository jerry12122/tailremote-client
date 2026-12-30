//! `exec`、`ls`、`get`、`put`：給腳本和 agent 用。密碼只從系統鑰匙圈讀，不接受命令列參數。
use crate::{find, print, text::clean, Result};
use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use trc_core::hosts::Host;
use trc_net::{remote::Remote, secrets, upload::Error, Dialer};
use url::Url;

async fn connect(query: &str) -> Result<(Remote, Host)> {
    let host = find(query).await?;
    let name = clean(&host.name);
    let password = host
        .prefs
        .has_credential
        .then(|| secrets::get(&host.id))
        .flatten()
        .ok_or(format!("{name} 還沒有存密碼。在 TailRemote 桌面程式的主機設定裡存好（或連線時勾「記住密碼」）"))?;
    let url = Url::parse(&host.url).map_err(|e| e.to_string())?;
    let dialer = Arc::new(Dialer::new().map_err(|e| e.to_string())?);
    let remote = Remote::new(dialer, url, host.prefs.allow_invalid_cert);
    remote.login(&password).await.map_err(|e| explain(&host, e))?;
    Ok((remote, host))
}

fn explain(host: &Host, e: Error) -> String {
    clean(&e.explain(&host.name))
}

/// 遠端內容顯示在終端機時濾掉控制字元；接到檔案或管線時原樣輸出。
fn emit(mut to: impl Write, terminal: bool, text: &str) -> Result<()> {
    let shown: String = if terminal {
        text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t')).collect()
    } else {
        text.to_owned()
    };
    match to.write_all(shown.as_bytes()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// 回傳遠端指令的結束碼。
pub async fn exec(query: &str, command: &str, timeout: u32, json: bool) -> Result<u8> {
    let (remote, host) = connect(query).await?;
    let reply = remote.exec(command, timeout).await.map_err(|e| explain(&host, e))?;
    let code = u8::try_from(reply["exitCode"].as_u64().unwrap_or(1)).unwrap_or(1);
    let timed_out = reply["timedOut"].as_bool().unwrap_or(false);
    if json {
        print(&format!("{reply}\n"))?;
    } else {
        emit(io::stdout().lock(), io::stdout().is_terminal(), reply["stdout"].as_str().unwrap_or_default())?;
        emit(io::stderr().lock(), io::stderr().is_terminal(), reply["stderr"].as_str().unwrap_or_default())?;
        if reply["truncated"].as_bool().unwrap_or(false) {
            eprintln!("（輸出太長，後面被截掉了）");
        }
        if timed_out {
            eprintln!("超過 {timeout} 秒，已在遠端中止");
        }
    }
    Ok(if timed_out { 124 } else { code })
}

pub async fn ls(query: &str, path: &str, json: bool) -> Result<()> {
    let (remote, host) = connect(query).await?;
    let reply = remote.list(path).await.map_err(|e| explain(&host, e))?;
    if json {
        return print(&format!("{reply}\n"));
    }
    let mut out = format!("{}\n", clean(reply["path"].as_str().unwrap_or_default()));
    for entry in reply["entries"].as_array().into_iter().flatten() {
        let dir = entry["dir"].as_bool().unwrap_or(false);
        let size = if dir { "<資料夾>".into() } else { entry["size"].as_u64().unwrap_or(0).to_string() };
        out.push_str(&format!("{size:>14}  {}\n", clean(entry["name"].as_str().unwrap_or_default())));
    }
    print(&out)
}

/// 遠端路徑的最後一段，只收得了當本機檔名的。
fn local_name(remote: &str) -> Option<&str> {
    let name = remote.rsplit(['\\', '/']).next()?;
    let bad = name.is_empty() || name == "." || name == ".." || name.contains(':') || name.chars().any(char::is_control);
    (!bad).then_some(name)
}

pub async fn get(query: &str, from: &str, to: Option<PathBuf>, force: bool) -> Result<()> {
    let name = local_name(from).ok_or("遠端路徑要指到一個檔案")?;
    let to = match to {
        Some(dir) if dir.is_dir() => dir.join(name),
        Some(file) => file,
        None => PathBuf::from(name),
    };
    if !force && to.exists() {
        return Err(format!("{} 已經存在，要覆蓋請加 --force", clean(&to.to_string_lossy())));
    }
    let (remote, host) = connect(query).await?;
    let size = remote.download(from, &to, |_| {}).await.map_err(|e| explain(&host, e))?;
    print(&format!("已存到 {}（{size} 位元組）\n", clean(&to.to_string_lossy())))
}

pub async fn put(query: &str, from: &Path, to: &str, force: bool) -> Result<()> {
    if !from.is_file() {
        return Err(format!("找不到檔案：{}", clean(&from.to_string_lossy())));
    }
    let (remote, host) = connect(query).await?;
    remote.upload(from, to, force, |_| {}).await.map_err(|e| explain(&host, e))?;
    print(&format!("已放到 {}\n", clean(to)))
}
