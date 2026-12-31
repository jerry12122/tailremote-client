//! 傳輸佇列：每台主機一次送一批，不同主機同時進行。只在記憶體裡，關掉程式就沒了。
use crate::{
    upload::{transfer_id, Destination, Error, Uploader},
    Dialer,
};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};
use tokio::{runtime::Handle, sync::Notify};
use url::Url;

/// 和主機的限制一致（TransferPath.h），超過的話送到一半才會被回絕，不如先說。
const MAX_DEPTH: usize = 32;
const MAX_RELATIVE: usize = 1024;
const MAX_ENTRIES: usize = 100_000;

pub struct Target {
    pub name: String,
    pub url: Url,
    pub accept_invalid: bool,
    pub has_code: bool,
}

type Lookup<T> = Box<dyn Fn(&str) -> Option<T> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Waiting,
    Preparing,
    Active,
    Done,
    Failed,
    Canceled,
}

impl State {
    fn running(self) -> bool {
        matches!(self, Self::Waiting | Self::Preparing | Self::Active)
    }
}

/// 要送的一個檔案或資料夾。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    path: PathBuf,
    /// 在遠端資料夾裡的位置；單獨的檔案沒有
    relative: Option<String>,
    folder: bool,
    size: u64,
}

struct Job {
    id: u64,
    receive: bool,
    /// 送出時是主機代號，接收時是網頁的網址加畫面代號
    key: String,
    host: String,
    title: String,
    to: Option<Destination>,
    /// 主機實際放到哪裡
    landed: Option<Destination>,
    roots: Vec<PathBuf>,
    transfer: String,
    state: State,
    items: Arc<Vec<Item>>,
    /// 前面幾項已經送到了；重試時從這裡接著送
    done: usize,
    /// 送到的檔案放在遠端的哪裡，放剪貼簿要用
    stored: Vec<String>,
    sent: u64,
    total: u64,
    message: String,
    current: String,
    /// 這一次開始的時間和當時的進度，用來估剩下多久
    since: (Instant, u64),
    stop: Arc<Notify>,
    /// 收到的檔案存在哪裡
    saved: Option<PathBuf>,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct View {
    pub id: u64,
    pub receive: bool,
    pub host: String,
    pub title: String,
    pub to: &'static str,
    pub state: State,
    pub sent: u64,
    pub total: u64,
    /// 送到的檔案數 / 全部檔案數（資料夾不算）
    pub files: (usize, usize),
    pub left: Option<u64>,
    pub current: String,
    pub message: String,
}

impl Job {
    /// 要送家目錄時，主機回話之前還不知道它認不認得，先不寫位置。
    fn place(&self) -> &'static str {
        match self.landed.or(self.to) {
            Some(Destination::Home) if self.landed.is_none() => "",
            to => to.map_or("", Destination::name),
        }
    }

    fn view(&self) -> View {
        let files = |items: &[Item]| items.iter().filter(|i| !i.folder).count();
        let (at, from) = self.since;
        let (secs, moved) = (at.elapsed().as_secs_f64(), self.sent.saturating_sub(from));
        // 前兩秒的速度不準，先不猜
        let left = (self.state == State::Active && self.total > 0 && secs > 2.0 && moved > 0)
            .then(|| (self.total.saturating_sub(self.sent) as f64 * secs / moved as f64).ceil() as u64);
        View {
            id: self.id,
            receive: self.receive,
            host: self.host.clone(),
            title: self.title.clone(),
            to: self.place(),
            state: self.state,
            sent: self.sent,
            total: self.total,
            files: (files(&self.items[..self.done]), files(&self.items)),
            left,
            current: self.current.clone(),
            message: match (self.to, self.landed) {
                (Some(Destination::Home), Some(Destination::Downloads)) if self.state == State::Done => {
                    "這台主機不支援家目錄，已改存到下載項目".into()
                }
                _ => self.message.clone(),
            },
        }
    }
}

pub struct Transfers {
    runtime: Handle,
    dialer: Dialer,
    target: Lookup<Target>,
    code: Lookup<String>,
    jobs: Mutex<Vec<Job>>,
    busy: Mutex<HashSet<String>>,
    /// 有任何變化就通知；看的人自己決定多久看一次
    pub changed: Notify,
}

impl Transfers {
    pub fn new(
        runtime: Handle,
        target: impl Fn(&str) -> Option<Target> + Send + Sync + 'static,
        code: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Result<Arc<Self>, native_tls::Error> {
        Ok(Arc::new(Self {
            runtime,
            dialer: Dialer::new()?,
            target: Box::new(target),
            code: Box::new(code),
            jobs: Mutex::default(),
            busy: Mutex::default(),
            changed: Notify::new(),
        }))
    }

    fn jobs(&self) -> MutexGuard<'_, Vec<Job>> {
        self.jobs.lock().unwrap()
    }

    fn edit<T>(&self, id: u64, f: impl FnOnce(&mut Job) -> T) -> Option<T> {
        let out = self.jobs().iter_mut().find(|j| j.id == id).map(f);
        self.changed.notify_one();
        out
    }

    fn push(&self, make: impl FnOnce(u64) -> Job) -> u64 {
        let mut jobs = self.jobs();
        let id = jobs.last().map_or(1, |j| j.id + 1);
        jobs.push(make(id));
        self.changed.notify_one();
        id
    }

    pub fn snapshot(&self) -> Vec<View> {
        self.jobs().iter().map(Job::view).collect()
    }

    /// 還在傳或排隊的有幾批
    pub fn running(&self) -> usize {
        self.jobs().iter().filter(|j| j.state.running()).count()
    }

    /// 一次拖進來的算一批，馬上開始。
    pub fn add(self: &Arc<Self>, host: &str, to: Destination, roots: Vec<PathBuf>) -> Result<u64, String> {
        let target = (self.target)(host).ok_or("找不到這台主機")?;
        let mut seen = HashSet::new();
        let roots: Vec<PathBuf> = roots.into_iter().filter(|r| r.file_name().is_some() && seen.insert(r.clone())).collect();
        let first = roots.first().and_then(|r| r.file_name()).ok_or("沒有可以送的檔案")?.to_string_lossy().into_owned();
        let title = if roots.len() == 1 { first } else { format!("{first} 等 {} 個項目", roots.len()) };
        let id = self.push(|id| Job {
            id,
            receive: false,
            key: host.into(),
            host: target.name,
            title,
            to: Some(to),
            landed: None,
            roots,
            transfer: transfer_id(),
            state: State::Waiting,
            items: Arc::default(),
            done: 0,
            stored: Vec::new(),
            sent: 0,
            total: 0,
            message: String::new(),
            current: String::new(),
            since: (Instant::now(), 0),
            stop: Arc::default(),
            saved: None,
        });
        self.kick(host);
        Ok(id)
    }

    /// 遠端畫面開始下載一個檔案。進度由 WebView 掌握，這裡只知道開始和結束。
    pub fn receiving(&self, key: String, host: String, path: PathBuf) -> u64 {
        self.push(|id| Job {
            id,
            receive: true,
            key,
            host,
            title: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            to: None,
            landed: None,
            roots: Vec::new(),
            transfer: String::new(),
            state: State::Active,
            items: Arc::default(),
            done: 0,
            stored: Vec::new(),
            sent: 0,
            total: 0,
            message: String::new(),
            current: String::new(),
            since: (Instant::now(), 0),
            stop: Arc::default(),
            saved: Some(path),
        })
    }

    /// `total` 是 0 表示遠端沒有說檔案多大。
    pub fn receive_progress(&self, key: &str, got: u64, total: u64) {
        if let Some(job) = self.jobs().iter_mut().find(|j| j.receive && j.state == State::Active && j.key == key) {
            (job.sent, job.total) = (got, total.max(if total > 0 { got } else { 0 }));
        }
        self.changed.notify_one();
    }

    pub fn received(&self, key: &str, path: Option<PathBuf>, ok: bool) {
        let mut jobs = self.jobs();
        let same = |j: &&mut Job| j.receive && j.state == State::Active && j.key == key;
        let Some(job) = jobs.iter_mut().find(same) else { return };
        job.state = if ok { State::Done } else { State::Failed };
        if let Some(path) = path {
            job.title = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            job.saved = Some(path);
        }
        if !ok {
            job.message = "沒有下載成功，請在遠端畫面裡再下載一次".into();
        }
        job.sent = job.saved.as_ref().and_then(|p| fs::metadata(p).ok()).map_or(0, |m| m.len());
        job.total = job.sent;
        self.changed.notify_one();
    }

    /// 關掉遠端畫面後，它的下載不會再有結果。
    pub fn abandon(&self, label: &str) {
        for job in self.jobs().iter_mut().filter(|j| j.receive && j.state == State::Active && j.key.starts_with(label)) {
            job.state = State::Failed;
            job.message = "遠端畫面關掉了，下載沒有完成".into();
        }
        self.changed.notify_one();
    }

    /// 收到的檔案在哪裡。只給已經完成的。
    pub fn saved(&self, id: u64) -> Option<PathBuf> {
        self.jobs().iter().find(|j| j.id == id && j.state == State::Done)?.saved.clone()
    }

    /// 斷開連線，主機會刪掉只收到一半的檔案。已經送到的會留著。
    pub fn cancel(&self, id: u64) {
        self.edit(id, |j| {
            if j.state.running() && !j.receive {
                j.state = State::Canceled;
                j.message = left_behind(j);
                j.stop.notify_one();
            }
        });
    }

    /// 從沒送成的那個檔案接著送。
    pub fn retry(self: &Arc<Self>, id: u64) {
        let host = self.edit(id, |j| {
            let again = !j.receive && matches!(j.state, State::Failed | State::Canceled);
            again.then(|| {
                j.state = State::Waiting;
                j.message.clear();
                j.stop = Arc::default();
                j.key.clone()
            })
        });
        if let Some(Some(host)) = host {
            self.kick(&host);
        }
    }

    /// 從清單拿掉已經結束的。不會動到任何檔案。
    pub fn clear(&self) {
        self.jobs().retain(|j| j.state.running());
        self.changed.notify_one();
    }

    fn kick(self: &Arc<Self>, host: &str) {
        if self.busy.lock().unwrap().insert(host.into()) {
            self.runtime.spawn(self.clone().work(host.into()));
        }
    }

    async fn work(self: Arc<Self>, host: String) {
        let mut login = None;
        loop {
            let next = {
                // 兩個鎖一起拿：這邊剛說沒事做、那邊剛好加進來時，才不會兩邊都不管
                let mut busy = self.busy.lock().unwrap();
                let jobs = self.jobs();
                let next = jobs.iter().find(|j| !j.receive && j.key == host && j.state == State::Waiting).map(|j| (j.id, j.stop.clone()));
                if next.is_none() {
                    busy.remove(&host);
                }
                next
            };
            let Some((id, stop)) = next else { return };
            // 每一批都重新看一次設定，使用者可能剛改了存取碼或憑證
            let Some(target) = (self.target)(&host) else {
                self.fail(id, &host, "這台主機已經移除".into(), true);
                continue;
            };
            let settings = (target.url.to_string(), target.accept_invalid, target.has_code);
            if login.as_ref().is_some_and(|(s, _)| *s != settings) {
                login = None;
            }
            let cookie = login.take().and_then(|(_, c)| c);
            let sending = self.send(id, &host, &target, cookie);
            tokio::select! {
                biased;
                _ = stop.notified() => {}
                result = sending => match result {
                    Ok(cookie) => login = Some((settings, cookie)),
                    Err(e) => self.fail(id, &host, e.explain(&target.name), e.blocks_host()),
                }
            }
        }
    }

    fn fail(&self, id: u64, host: &str, why: String, all: bool) {
        for job in self.jobs().iter_mut().filter(|j| !j.receive && j.key == host && j.state.running()) {
            if job.id == id || all {
                job.state = State::Failed;
                job.message = if job.current.is_empty() || all { why.clone() } else { format!("{}：{why}", job.current) };
                job.current.clear();
            }
        }
        self.changed.notify_one();
    }

    async fn send(&self, id: u64, host: &str, target: &Target, cookie: Option<String>) -> Result<Option<String>, Error> {
        let Some((roots, transfer, to, items, done)) = self.edit(id, |j| {
            advance(j, State::Waiting, State::Preparing);
            (j.roots.clone(), j.transfer.clone(), j.to.unwrap_or(Destination::Downloads), j.items.clone(), j.done)
        }) else {
            return Ok(cookie);
        };
        let items = if done > 0 {
            items
        } else {
            let list = tokio::task::spawn_blocking(move || list(&roots)).await.map_err(|e| Error::Io(e.to_string()))??;
            Arc::new(list)
        };
        self.edit(id, |j| {
            j.total = items.iter().map(|i| i.size).sum();
            j.items = items.clone();
            j.sent = items[..done].iter().map(|i| i.size).sum();
        });

        let mut up = Uploader::new(&self.dialer, &target.url, target.accept_invalid, to);
        up.transfer.clone_from(&transfer);
        up.cookie = cookie;
        if target.has_code && up.cookie.is_none() {
            // 鑰匙圈可能會跳出系統的確認視窗，要等使用者回答
            let code = tokio::task::block_in_place(|| (self.code)(host)).ok_or(Error::CodeNeeded)?;
            up.login(&code).await?;
        }
        self.edit(id, |j| {
            advance(j, State::Preparing, State::Active);
            j.since = (Instant::now(), j.sent);
        });
        let mut base: u64 = items[..done].iter().map(|i| i.size).sum();
        for (i, item) in items.iter().enumerate().skip(done) {
            self.edit(id, |j| j.current = shown(item));
            let stored = match (&item.relative, item.folder) {
                (Some(relative), true) => {
                    up.folder(relative).await?;
                    // 剪貼簿只放最外層；裡面的檔案跟著資料夾走
                    (!relative.contains('/')).then(|| format!("{transfer}/{relative}"))
                }
                (relative, _) => {
                    let progress = |sent: u64| {
                        self.edit(id, |j| j.sent = base + sent.min(item.size));
                    };
                    let path = up.file_in(&item.path, relative.as_deref(), progress).await?;
                    relative.is_none().then_some(path)
                }
            };
            base += item.size;
            self.edit(id, |j| {
                j.landed = up.landed();
                j.done = i + 1;
                j.sent = base;
                j.stored.extend(stored);
            });
        }
        self.edit(id, |j| j.current.clear());
        if to == Destination::Clipboard {
            let stored = self.edit(id, |j| j.stored.clone()).unwrap_or_default();
            up.put_on_clipboard(&stored).await?;
        }
        self.edit(id, |j| advance(j, State::Active, State::Done));
        Ok(up.cookie)
    }
}

/// 只從預期的狀態往下走。使用者剛好在這時候取消的話，不能又變回傳送中。
fn advance(job: &mut Job, from: State, to: State) {
    if job.state == from {
        job.state = to;
    }
}

fn left_behind(job: &Job) -> String {
    match job.items[..job.done].iter().filter(|i| !i.folder).count() {
        0 => String::new(),
        n => format!("前 {n} 個檔案已經送到"),
    }
}

fn shown(item: &Item) -> String {
    item.relative.clone().unwrap_or_else(|| item.path.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

/// 展開資料夾。捷徑（symlink）一律不跟，免得送出資料夾以外的東西或繞圈子。
fn list(roots: &[PathBuf]) -> Result<Vec<Item>, Error> {
    let mut items = Vec::new();
    for root in roots {
        // 使用者自己挑的，即使是捷徑也照他的意思送
        let info = fs::metadata(root).map_err(|e| named(root, e))?;
        if info.is_dir() {
            let name = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
            walk(root, name, 1, &mut items)?;
        } else if info.is_file() {
            items.push(Item { path: root.clone(), relative: None, folder: false, size: info.len() });
        } else {
            return Err(Error::Io(format!("{} 不是檔案或資料夾", root.display())));
        }
    }
    Ok(items)
}

fn walk(dir: &Path, relative: String, depth: usize, items: &mut Vec<Item>) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(Error::Io(format!("{relative} 太多層了，主機最多收 {MAX_DEPTH} 層")));
    }
    items.push(Item { path: dir.into(), relative: Some(relative.clone()), folder: true, size: 0 });
    let mut entries: Vec<_> = fs::read_dir(dir).and_then(Iterator::collect).map_err(|e| named(dir, e))?;
    entries.sort_by_key(|e: &fs::DirEntry| e.file_name());
    for entry in entries {
        let kind = entry.file_type().map_err(|e| named(&entry.path(), e))?;
        let inner = format!("{relative}/{}", entry.file_name().to_string_lossy());
        if inner.len() > MAX_RELATIVE {
            return Err(Error::Io(format!("{} 的路徑太長，主機收不了", entry.path().display())));
        }
        if items.len() >= MAX_ENTRIES {
            return Err(Error::Io(format!("超過 {MAX_ENTRIES} 個檔案，請先壓縮成一個")));
        }
        if kind.is_dir() {
            walk(&entry.path(), inner, depth + 1, items)?;
        } else if kind.is_file() {
            let size = entry.metadata().map_err(|e| named(&entry.path(), e))?.len();
            items.push(Item { path: entry.path(), relative: Some(inner), folder: false, size });
        }
    }
    Ok(())
}

fn named(path: &Path, e: io::Error) -> Error {
    let Error::Io(why) = Error::from(e) else { unreachable!() };
    Error::Io(format!("{}：{why}", path.file_name().unwrap_or_default().to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upload::tests::host;
    use std::{sync::atomic::{AtomicU32, Ordering}, time::Duration};
    use tokio::{io::AsyncReadExt, net::TcpListener, time::timeout};

    fn folder(name: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("trc-transfer-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))).join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn queue(url: &Url, code: Option<&'static str>) -> Arc<Transfers> {
        let url = url.clone();
        Transfers::new(
            Handle::current(),
            move |id| (id != "沒有").then(|| Target { name: id.into(), url: url.clone(), accept_invalid: false, has_code: code.is_some() }),
            move |_| code.map(str::to_owned),
        )
        .unwrap()
    }

    async fn settle(t: &Arc<Transfers>) -> Vec<View> {
        timeout(Duration::from_secs(20), async {
            while t.running() > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("一直沒有結束");
        t.snapshot()
    }

    /// 假主機的回應沒有 destination，和不認得家目錄的官方版一樣。
    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_without_home_is_reported_as_downloads() {
        let (url, seen) = host("").await;
        let file = std::env::temp_dir().join(format!("trc-home-{}.txt", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let t = queue(&url, None);
        t.add("h", Destination::Home, vec![file.clone()]).unwrap();
        let view = settle(&t).await.remove(0);
        std::fs::remove_file(file).unwrap();
        assert_eq!(line(&seen.lock().unwrap()[0].0, "X-Destination"), Some("home"));
        assert_eq!((view.state, view.to), (State::Done, "downloads"));
        assert!(view.message.contains("下載項目"), "{}", view.message);
    }

    fn line<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sends_a_folder_with_its_layout_and_logs_in_once() {
        let (url, seen) = host("ok").await;
        let dir = folder("照片 & 影片");
        fs::create_dir_all(dir.join("子/空的")).unwrap();
        fs::write(dir.join("a.txt"), b"aaa").unwrap();
        fs::write(dir.join("子/b.txt"), b"bb").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", dir.join("連結")).unwrap();
        let t = queue(&url, Some("ok"));
        t.add("h", Destination::Clipboard, vec![dir.clone(), dir.join("a.txt")]).unwrap();
        t.add("h", Destination::Downloads, vec![dir.join("a.txt")]).unwrap();
        let done = settle(&t).await;
        assert_eq!(done[0].state, State::Done, "{done:?}");
        assert_eq!((done[0].files, done[0].sent, done[0].total), ((3, 3), 8, 8));
        assert_eq!(done[0].title, "照片 & 影片 等 2 個項目");
        assert_eq!(done[1].state, State::Done);

        let seen = seen.lock().unwrap();
        assert_eq!(seen.iter().filter(|(h, _)| h.starts_with("POST /api/auth ")).count(), 1);
        let top = "%E7%85%A7%E7%89%87%20%26%20%E5%BD%B1%E7%89%87";
        let paths: Vec<_> = seen.iter().filter_map(|(h, _)| line(h, "X-Relative-Path")).collect();
        assert_eq!(paths, [
            top.to_string(),
            format!("{top}%2Fa.txt"),
            format!("{top}%2F%E5%AD%90"),
            format!("{top}%2F%E5%AD%90%2Fb.txt"),
            format!("{top}%2F%E5%AD%90%2F%E7%A9%BA%E7%9A%84"),
        ]);
        let ids: HashSet<_> = seen.iter().filter_map(|(h, _)| line(h, "X-Transfer-Id")).collect();
        assert_eq!(ids.len(), 2, "同一批同一個代號");
        // 剪貼簿只放資料夾本身和單獨的檔案
        let clip = seen.iter().find(|(h, _)| h.starts_with("POST /api/clipboard ")).unwrap();
        let clip: serde_json::Value = serde_json::from_slice(&clip.1).unwrap();
        assert_eq!(clip["files"].as_array().unwrap().len(), 2);
        assert!(clip["files"][0].as_str().unwrap().ends_with("/照片 & 影片"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_wrong_code_is_tried_only_once_for_everything_waiting() {
        let (url, seen) = host("right").await;
        let file = folder("x").join("a");
        fs::write(&file, b"a").unwrap();
        let t = queue(&url, Some("wrong"));
        for _ in 0..5 {
            t.add("h", Destination::Downloads, vec![file.clone()]).unwrap();
        }
        let all = settle(&t).await;
        assert!(all.iter().all(|v| v.state == State::Failed && v.message.contains("不接受存好的密碼")), "{all:?}");
        assert_eq!(seen.lock().unwrap().len(), 1, "主機一分鐘只容許錯五次");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn retry_continues_after_the_last_good_file() {
        let (url, seen) = host("").await;
        let dir = folder("批次");
        fs::write(dir.join("1"), b"one").unwrap();
        fs::write(dir.join("2"), b"two").unwrap();
        let t = queue(&url, None);
        let id = t.add("h", Destination::Downloads, vec![dir.join("1"), dir.join("2")]).unwrap();
        settle(&t).await;
        // 假裝第二個檔案當時沒送成
        t.edit(id, |j| (j.state, j.done) = (State::Failed, 1));
        seen.lock().unwrap().clear();
        t.retry(id);
        let v = settle(&t).await;
        assert_eq!((v[0].state, v[0].files), (State::Done, (2, 2)));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].1, b"two");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_missing_file_fails_alone_and_says_which() {
        let (url, _) = host("").await;
        let dir = folder("y");
        fs::write(dir.join("有"), b"1").unwrap();
        let t = queue(&url, None);
        t.add("h", Destination::Downloads, vec![dir.join("沒有.txt")]).unwrap();
        t.add("h", Destination::Downloads, vec![dir.join("有")]).unwrap();
        let v = settle(&t).await;
        assert_eq!(v[0].message, "沒有.txt：找不到這個檔案，可能已經移走");
        assert_eq!(v[1].state, State::Done);
        assert!(t.add("沒有", Destination::Downloads, vec![dir.join("有")]).is_err());
        assert!(t.add("h", Destination::Downloads, vec!["/".into()]).is_err());
        t.clear();
        assert!(t.snapshot().is_empty());
    }

    /// 收到標頭之後就不再讀的主機：取消要馬上斷線，其他主機不受影響。
    #[tokio::test(flavor = "multi_thread")]
    async fn cancel_drops_the_connection_and_hosts_do_not_wait_for_each_other() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let (fast, _) = host("").await;
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0; 1024];
            s.read_exact(&mut buf).await.unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            let mut total = 0u64;
            loop {
                match s.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => total += n as u64,
                }
            }
            let _ = tx.send(total);
        });
        let big = folder("z").join("big");
        fs::File::create(&big).unwrap().set_len(3 << 30).unwrap();
        let small = big.with_file_name("small");
        fs::write(&small, b"s").unwrap();
        let t = Transfers::new(
            Handle::current(),
            move |id| Some(Target { name: id.into(), url: if id == "slow" { slow.clone() } else { fast.clone() }, accept_invalid: false, has_code: false }),
            |_| None,
        )
        .unwrap();
        let a = t.add("slow", Destination::Downloads, vec![big]).unwrap();
        let queued = t.add("slow", Destination::Downloads, vec![small.clone()]).unwrap();
        let b = t.add("fast", Destination::Downloads, vec![small]).unwrap();
        let state = |id| t.snapshot().into_iter().find(|v| v.id == id).unwrap().state;
        timeout(Duration::from_secs(5), async {
            while state(b) != State::Done || state(a) != State::Active {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(state(queued), State::Waiting);
        t.cancel(queued);
        t.cancel(a);
        let got = timeout(Duration::from_secs(5), rx).await.expect("沒有斷線").unwrap();
        assert!(got < 3 << 30);
        assert_eq!((state(a), state(queued), t.running()), (State::Canceled, State::Canceled, 0));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn received_files() {
        let (url, _) = host("").await;
        let t = queue(&url, None);
        let file = folder("w").join("r.pdf");
        fs::write(&file, b"12345").unwrap();
        let a = t.receiving("session-1|u1".into(), "桌機".into(), file.clone());
        let b = t.receiving("session-1|u2".into(), "桌機".into(), file.with_file_name("b"));
        assert_eq!(t.saved(a), None);
        t.receive_progress("session-1|u1", 2, 0);
        assert_eq!((t.snapshot()[0].sent, t.snapshot()[0].total), (2, 0));
        t.received("session-1|u1", Some(file.clone()), true);
        t.abandon("session-1|");
        let v = t.snapshot();
        assert_eq!((v[0].state, v[0].total), (State::Done, 5));
        assert_eq!(v[1].state, State::Failed);
        assert_eq!((t.saved(a), t.saved(b)), (Some(file), None));
    }
}
