//! 執行 `tailscale status --json`。直接執行程式，不經過命令列直譯器。
use std::{io::ErrorKind, path::Path, process::Stdio, time::Duration};
use tokio::{process::Command, time};
use trc_core::tailscale::{self, Error, Peer};

#[cfg(windows)]
const CLI: &[&str] = &[r"C:\Program Files\Tailscale\tailscale.exe", "tailscale.exe"];
#[cfg(not(windows))]
const CLI: &[&str] = &[
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
    "/usr/local/bin/tailscale",
    "/opt/homebrew/bin/tailscale",
    "tailscale",
];

#[derive(Debug)]
pub enum ScanError {
    /// 沒有安裝 Tailscale
    Missing,
    /// 沒登入或沒啟動，附上 Tailscale 自己回報的狀態
    NotRunning(String),
    Failed(String),
}

pub async fn scan() -> Result<Vec<Peer>, ScanError> {
    let cli = CLI.iter().find(|p| !Path::new(p).is_absolute() || Path::new(p).exists()).unwrap_or(&"tailscale");
    let mut cmd = Command::new(cli);
    cmd.args(["status", "--json"])
        .env("TAILSCALE_BE_CLI", "1") // macOS App 版的執行檔要這個才會當成指令列工具
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = match time::timeout(Duration::from_secs(5), cmd.output()).await {
        Err(_) => return Err(ScanError::Failed("Tailscale 5 秒內沒有回應".into())),
        Ok(Err(e)) if e.kind() == ErrorKind::NotFound => return Err(ScanError::Missing),
        Ok(Err(e)) => return Err(ScanError::Failed(e.to_string())),
        Ok(Ok(out)) => out,
    };
    tailscale::parse(&String::from_utf8_lossy(&out.stdout)).map_err(|e| match e {
        Error::NotRunning(s) => ScanError::NotRunning(s),
        Error::BadOutput => {
            let err = String::from_utf8_lossy(&out.stderr);
            ScanError::Failed(err.lines().next().unwrap_or("看不懂 Tailscale 的回應").chars().take(200).collect())
        }
    })
}
