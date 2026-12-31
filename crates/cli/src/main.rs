//! `trc`：不用打開桌面程式也能列出主機、開遠端視窗、送檔案。
mod args;
mod launch;
mod remote;
mod text;

use args::Command;
use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};
use text::{clean, pad, size, width};
use trc_core::{
    hosts::{lookup, window_label, Host, HostsFile},
    store,
};
use trc_net::{
    secrets,
    upload::{Destination, Error, Uploader},
    Dialer, Health, Prober,
};
use url::Url;

const HELP: &str = "\
TailRemote 指令列

  trc list                      列出主機和狀態
  trc open <主機>               開啟遠端視窗
  trc trust <主機> [指紋]       顯示自簽憑證指紋；附上指紋就是確認信任
  trc send <主機> <檔案>...     把檔案送到主機的家目錄
  trc exec <主機> -- <指令>     在遠端執行指令（Windows 是 PowerShell，Linux 是 sh）
  trc ls <主機> [資料夾]        列出遠端資料夾
  trc get <主機> <遠端檔> [本機] 取回檔案
  trc put <主機> <本機檔> <遠端路徑>

選項
  list --json                   輸出 JSON，給腳本用
  send --to <位置>              home（預設）、downloads、desktop 或 clipboard
  exec --timeout <秒>           1 到 600，預設 60
  exec、ls --json               輸出 JSON
  get、put --force              覆蓋已經存在的檔案

<主機> 可以是名稱、電腦名稱、IP 或網址，要完整。
新增主機、密碼和憑證設定都在 TailRemote 桌面程式裡。
exec、ls、get、put 要主機開放權限，而且存過密碼。
";

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let command = match args::parse(env::args_os().skip(1)) {
        Ok(command) => command,
        Err(e) => {
            eprintln!("{}\n用 trc help 看用法。", clean(&e));
            return ExitCode::from(2);
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("無法啟動");
    match runtime.block_on(run(command)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(command: Command) -> Result<()> {
    match command {
        Command::Help => print(HELP),
        Command::Version => print(concat!("trc ", env!("CARGO_PKG_VERSION"), "\n")),
        Command::List { json } => list(json).await,
        Command::Open { host } => {
            let host = find(&host).await?;
            launch::open(&window_label(&host.id))?;
            print(&format!("正在開啟 {}\n", clean(&host.name)))
        }
        Command::Trust { host, fingerprint } => trust(&host, fingerprint).await,
        Command::Send { host, files, to } => send(&host, files, to).await,
        // 讓腳本拿得到遠端指令的結束碼
        Command::Exec { host, command, timeout, json } => match remote::exec(&host, &command, timeout, json).await? {
            0 => Ok(()),
            code => std::process::exit(code.into()),
        },
        Command::Ls { host, path, json } => remote::ls(&host, &path, json).await,
        Command::Get { host, from, to, force } => remote::get(&host, &from, to, force).await,
        Command::Put { host, from, to, force } => remote::put(&host, &from, &to, force).await,
    }
}

/// `trc list | head` 提早關掉管線不是錯誤。
fn print(text: &str) -> Result<()> {
    match io::stdout().lock().write_all(text.as_bytes()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(()),
    }
}

fn hosts() -> Result<Vec<Host>> {
    let file = env::home_dir().ok_or("找不到你的使用者資料夾")?.join(".tailremote-client").join("hosts.json");
    let saved: HostsFile = store::read(&file).map_err(|e| format!("無法讀取 {}：{e}", file.display()))?;
    Ok(saved.list())
}

async fn find(query: &str) -> Result<Host> {
    let all = hosts()?;
    lookup(&all, query).cloned().map_err(|found| {
        if found.is_empty() {
            return format!("找不到 {}，用 trc list 看有哪些主機。", clean(query));
        }
        let list: String = found.iter().map(|h| format!("\n  {}  {}", clean(&h.name), clean(&h.url))).collect();
        format!("有 {} 台符合 {}，請改用網址：{list}", found.len(), clean(query))
    })
}

async fn list(json: bool) -> Result<()> {
    let all = hosts()?;
    let prober = Arc::new(Prober::new().map_err(|e| e.to_string())?);
    let checks: Vec<_> = all
        .iter()
        .map(|host| {
            let (prober, url, accept) = (prober.clone(), Url::parse(&host.url), host.prefs.allow_invalid_cert);
            tokio::spawn(async move {
                match url {
                    Ok(url) => prober.check(&url, accept, Duration::from_secs(2)).await,
                    Err(_) => Health::Offline,
                }
            })
        })
        .collect();
    let mut rows = Vec::new();
    for (host, check) in all.iter().zip(checks) {
        rows.push((host, check.await.unwrap_or(Health::Offline)));
    }
    if json {
        let rows: Vec<_> = rows
            .iter()
            .map(|(h, health)| {
                serde_json::json!({ "name": h.name, "url": h.url, "status": health })
            })
            .collect();
        return print(&format!("{}\n", serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?));
    }
    if rows.is_empty() {
        return print("還沒有主機。\n");
    }
    let names: Vec<String> = rows.iter().map(|(h, _)| clean(&h.name)).collect();
    let column = names.iter().map(|n| width(n)).max().unwrap_or(0).clamp(4, 32);
    let mut out = format!("{}  狀態      位址\n", pad("主機", column));
    for ((host, health), name) in rows.iter().zip(&names) {
        let status = match health {
            Health::Online => "在線",
            Health::BadCert => "憑證問題",
            _ => "離線",
        };
        out.push_str(&format!("{}  {}  {}\n", pad(name, column), pad(status, 8), clean(host.url.trim_end_matches('/'))));
    }
    print(&out)
}

/// 不互動詢問：腳本要自己附上從主機那邊拿到的指紋。
async fn trust(query: &str, given: Option<String>) -> Result<()> {
    let host = find(query).await?;
    let name = clean(&host.name);
    let url = Url::parse(&host.url).map_err(|e| e.to_string())?;
    let dialer = Dialer::new().map_err(|e| e.to_string())?;
    let (_, print_now) = tokio::time::timeout(Duration::from_secs(8), dialer.peek(&url))
        .await
        .ok()
        .and_then(|r| r.ok())
        .ok_or(format!("拿不到 {name} 的憑證：主機要在線，而且網址是 https"))?;
    // 貼上的指紋常帶冒號、空格或大寫
    let given = given.map(|g| g.chars().filter(char::is_ascii_hexdigit).collect::<String>().to_ascii_lowercase());
    let authority = trc_net::authority(&url);
    match given {
        None => print(&format!(
            "{name} 的憑證指紋：\n{print_now}\n\n和主機上顯示的核對（Linux 受控端：tailremoted fingerprint），相符再執行：\n  trc trust {} {print_now}\n",
            clean(&host.url)
        )),
        Some(given) if given != print_now => Err(format!("指紋不符，沒有記下。{name} 目前的指紋是 {print_now}")),
        Some(_) if !trc_net::pins::trust(authority, &print_now) => {
            Err(format!("{name} 記過別的指紋。確定主機重裝過的話，在桌面程式的主機設定關掉再打開「接受自簽憑證」"))
        }
        Some(_) if !host.prefs.allow_invalid_cert => {
            print(&format!("已記下。還要在桌面程式的主機設定打開 {name} 的「接受自簽憑證」\n"))
        }
        Some(_) => print(&format!("已信任 {name} 的憑證\n")),
    }
}

async fn send(query: &str, files: Vec<PathBuf>, to: Destination) -> Result<()> {
    // 先確認每個檔案都送得出去，不要送到一半才失敗
    let mut total = 0;
    for file in &files {
        let shown = clean(&file.to_string_lossy());
        let info = fs::metadata(file).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => format!("找不到檔案：{shown}"),
            _ => format!("無法讀取 {shown}：{e}"),
        })?;
        if !info.is_file() || file.file_name().is_none() {
            return Err(format!("{shown} 不是檔案，資料夾請先壓縮"));
        }
        fs::File::open(file).map_err(|e| format!("無法讀取 {shown}：{e}"))?;
        total += info.len();
    }
    let host = find(query).await?;
    let name = clean(&host.name);
    let url = Url::parse(&host.url).map_err(|e| e.to_string())?;
    let explain = |e: Error| clean(&e.explain(&name));

    let dialer = Dialer::new().map_err(|e| e.to_string())?;
    let mut up = Uploader::new(&dialer, &url, host.prefs.allow_invalid_cert, to);
    if host.prefs.has_credential {
        let code = secrets::get(&host.id).ok_or(format!("系統鑰匙圈裡讀不到 {name} 的密碼，請在 TailRemote 桌面程式的主機設定裡重新存一次"))?;
        up.login(&code).await.map_err(explain)?;
    }
    let mut progress = Progress::new(total);
    let mut stored = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let shown = clean(&file.file_name().unwrap_or_default().to_string_lossy());
        let result = up.file(file, |sent| progress.show(&shown, sent)).await;
        progress.clear();
        match result {
            Ok(path) => {
                progress.before += fs::metadata(file).map_or(0, |m| m.len());
                // 主機遇到同名檔案會改名，所以說出實際的名字
                let saved = clean(path.rsplit(['/', '\\']).next().unwrap_or_default());
                print(&if saved == shown { format!("已送出 {shown}\n") } else { format!("已送出 {shown}，在主機上叫 {saved}\n") })?;
                stored.push(path);
            }
            Err(e) => {
                let left = files.len() - i;
                let rest = if files.len() > 1 { format!("\n有 {left} 個檔案沒有送到。") } else { String::new() };
                return Err(format!("{shown} 沒有送到：{}{rest}", explain(e)));
            }
        }
    }
    match to {
        Destination::Clipboard => {
            up.put_on_clipboard(&stored).await.map_err(|e| format!("檔案到了，但放不進遠端的剪貼簿：{}", explain(e)))?;
            print(&format!("已放進 {name} 的剪貼簿，在那邊貼上就好\n"))
        }
        Destination::Home if up.landed() == Some(Destination::Home) => print(&format!("檔案在 {name} 的家目錄\n")),
        Destination::Home => print(&format!("{name} 不支援家目錄，檔案存到它的下載項目\n")),
        _ => Ok(()),
    }
}

/// 在終端機裡才顯示進度，寫進檔案或管線時不出現。
struct Progress {
    total: u64,
    /// 前面的檔案加起來的大小
    before: u64,
    last: Option<Instant>,
    started: Instant,
    on: bool,
}

impl Progress {
    fn new(total: u64) -> Self {
        Self { total, before: 0, last: None, started: Instant::now(), on: io::stderr().is_terminal() }
    }

    fn show(&mut self, name: &str, sent: u64) {
        let now = Instant::now();
        // 很快就送完的小檔案不用閃一下進度
        if !self.on || now - self.started < Duration::from_millis(300) || self.last.is_some_and(|t| now - t < Duration::from_millis(200)) {
            return;
        }
        self.last = Some(now);
        let done = self.before + sent;
        let percent = done.saturating_mul(100).checked_div(self.total).unwrap_or(100).min(100);
        eprint!("\r{}  {percent:>3}%  {}", pad(name, 32), pad(&format!("{} / {}", size(done), size(self.total)), 24));
    }

    fn clear(&mut self) {
        if self.on && self.last.take().is_some() {
            eprint!("\r{}\r", " ".repeat(64));
        }
    }
}
