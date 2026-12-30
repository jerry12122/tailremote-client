use crate::{capture::Engine, hub::HUB, workspace::Workspace};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Notify;
use trc_core::{
    geometry::Geometry,
    hosts::{window_label, Host, HostsFile},
    store,
    tailscale::Peer,
};
use trc_net::{transfer::Transfers, Health, Prober};

pub struct AppState {
    pub dir: PathBuf,
    /// 這台電腦給 TailRemote 主機看的代號，讓主機知道幾個連線是同一台裝置開的
    pub device: String,
    pub hosts: Mutex<HostsFile>,
    pub geometry: Mutex<BTreeMap<String, Geometry>>,
    pub tailnet: Mutex<Tailnet>,
    pub health: Mutex<HashMap<String, Health>>,
    pub prober: Arc<Prober>,
    pub capture: Engine,
    pub workspace: Workspace,
    pub transfers: Arc<Transfers>,
    /// 每個視窗「一般大小」時的位置，關掉時才存檔
    pub normal: Mutex<HashMap<String, Option<Geometry>>>,
    /// 看不到主機列表時是 false，背景工作會跟著停
    pub hub_visible: AtomicBool,
    /// 避免快速連點開出兩個同樣的視窗
    pub opening: tokio::sync::Mutex<()>,
    pub rescan: Notify,
    pub reprobe: Notify,
    /// 每次讀完 Tailscale 清單通知一次
    pub scanned: Notify,
    /// 上次送給主控台的內容，一樣就不重送
    published: Mutex<String>,
}

#[derive(Default)]
pub struct Tailnet {
    pub peers: Vec<Peer>,
    pub status: TailnetStatus,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "detail")]
pub enum TailnetStatus {
    #[default]
    Loading,
    Ok,
    Missing,
    NotRunning(String),
    Failed(String),
}

#[derive(Serialize, Clone)]
pub struct HostView {
    #[serde(flatten)]
    host: Host,
    health: Health,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    hosts: Vec<HostView>,
    tailnet: TailnetStatus,
    platform: &'static str,
    /// macOS 還沒給「輔助使用」權限時是 false
    capture_ready: bool,
}

impl AppState {
    pub fn load(dir: PathBuf, capture: Engine, transfers: Arc<Transfers>, hub_visible: bool) -> tauri::Result<Self> {
        Ok(Self {
            hosts: Mutex::new(store::load(&dir.join("hosts.json"))),
            geometry: Mutex::new(store::load(&dir.join("windows.json"))),
            device: store::device_id(&dir.join("device.json")),
            dir,
            tailnet: Mutex::default(),
            health: Mutex::default(),
            prober: Arc::new(Prober::new().map_err(std::io::Error::other)?),
            capture,
            workspace: Workspace::default(),
            transfers,
            normal: Mutex::default(),
            hub_visible: AtomicBool::new(hub_visible),
            opening: Default::default(),
            rescan: Notify::new(),
            reprobe: Notify::new(),
            scanned: Notify::new(),
            published: Mutex::default(),
        })
    }

    pub fn is_visible(&self) -> bool {
        self.hub_visible.load(Ordering::Relaxed)
    }

    pub fn wake(&self) {
        self.rescan.notify_one();
        self.reprobe.notify_one();
    }

    pub fn list(&self) -> Vec<Host> {
        let tailnet = self.tailnet.lock().unwrap();
        self.hosts.lock().unwrap().merge(&tailnet.peers)
    }

    pub fn find(&self, id: &str) -> Option<Host> {
        self.list().into_iter().find(|h| h.id == id)
    }

    pub fn find_label(&self, label: &str) -> Option<Host> {
        self.list().into_iter().find(|h| window_label(&h.id) == label)
    }

    /// 改清單並存檔；存不了就回報，不假裝成功。
    pub fn edit_hosts<T>(&self, f: impl FnOnce(&mut HostsFile) -> Result<T, String>) -> Result<T, String> {
        let mut hosts = self.hosts.lock().unwrap();
        let mut next = hosts.clone();
        let out = f(&mut next)?;
        store::save(&self.dir.join("hosts.json"), &next).map_err(|e| format!("無法寫入 hosts.json：{e}"))?;
        *hosts = next;
        Ok(out)
    }

    pub fn save_geometry(&self, id: &str, g: Geometry) {
        let mut all = self.geometry.lock().unwrap();
        if all.get(id) != Some(&g) {
            all.insert(id.to_string(), g);
            let _ = store::save(&self.dir.join("windows.json"), &*all);
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let hosts = self.list();
        let health = self.health.lock().unwrap();
        Snapshot {
            hosts: hosts
                .into_iter()
                .map(|host| HostView { health: health.get(&host.id).copied().unwrap_or_default(), host })
                .collect(),
            tailnet: self.tailnet.lock().unwrap().status.clone(),
            platform: std::env::consts::OS,
            capture_ready: crate::capture::ready(),
        }
    }
}

/// 清單或設定有變時，把整份狀態推給主控台（主控台關著就什麼都不做）。
pub fn publish(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Ok(json) = serde_json::to_string(&state.snapshot()) else { return };
    let mut last = state.published.lock().unwrap();
    if *last != json {
        let _ = app.emit_str_to(HUB, "state", json.clone());
        *last = json;
    }
}
