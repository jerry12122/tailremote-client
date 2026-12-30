//! 主控台看得到時，每 10 秒檢查一次主機，把有變化的送給畫面。
use crate::{hub::HUB, state::AppState};
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{sync::Semaphore, task::JoinSet, time};
use trc_net::Health;
use url::Url;

pub const TIMEOUT: Duration = Duration::from_secs(2);

pub async fn run(app: AppHandle) {
    let state = app.state::<AppState>();
    let limit = Arc::new(Semaphore::new(64));
    loop {
        if !state.is_visible() {
            state.prober.retain(|_| false);
            state.reprobe.notified().await;
            continue;
        }
        let hosts = state.list();
        state.health.lock().unwrap().retain(|id, _| hosts.iter().any(|h| h.id == *id));
        state.prober.retain(|url| hosts.iter().any(|h| h.url == url));
        let mut jobs = JoinSet::new();
        for host in hosts {
            let Ok(url) = Url::parse(&host.url) else { continue };
            let (prober, limit) = (state.prober.clone(), limit.clone());
            jobs.spawn(async move {
                let _permit = limit.acquire().await;
                (host.id, prober.check(&url, host.prefs.allow_invalid_cert, TIMEOUT).await)
            });
        }
        while let Some(first) = jobs.join_next().await {
            // 同一時間回來的結果併成一次送，畫面不用重畫好幾次
            time::sleep(Duration::from_millis(40)).await;
            let mut done = vec![first];
            while let Some(more) = jobs.try_join_next() {
                done.push(more);
            }
            let changed: Vec<(String, Health)> = {
                let mut health = state.health.lock().unwrap();
                done.into_iter().flatten().filter(|(id, h)| health.insert(id.clone(), *h) != Some(*h)).collect()
            };
            if !changed.is_empty() {
                let _ = app.emit_to(HUB, "health", changed);
            }
        }
        let _ = time::timeout(Duration::from_secs(10), state.reprobe.notified()).await;
    }
}
