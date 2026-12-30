//! 每 60 秒或按下重新整理時讀一次 Tailscale 清單。主控台看不到時停下來。
use crate::state::{publish, AppState, TailnetStatus};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::time;
use trc_net::tailnet::{scan, ScanError};

pub async fn run(app: AppHandle) {
    let state = app.state::<AppState>();
    loop {
        if !state.is_visible() {
            state.rescan.notified().await;
            continue;
        }
        once(&app).await;
        let _ = time::timeout(Duration::from_secs(60), state.rescan.notified()).await;
    }
}

pub async fn once(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (status, peers) = match scan().await {
        Ok(peers) => (TailnetStatus::Ok, Some(peers)),
        Err(ScanError::Missing) => (TailnetStatus::Missing, None),
        Err(ScanError::NotRunning(s)) => (TailnetStatus::NotRunning(s), None),
        Err(ScanError::Failed(s)) => (TailnetStatus::Failed(s), None),
    };
    {
        let mut tailnet = state.tailnet.lock().unwrap();
        tailnet.status = status;
        // 暫時失敗時留著上一次的清單
        if let Some(peers) = peers {
            tailnet.peers = peers;
        }
    }
    publish(app);
    state.scanned.notify_waiters();
    state.reprobe.notify_one();
}
