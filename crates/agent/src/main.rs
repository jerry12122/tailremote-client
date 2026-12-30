//! 無畫面的受控端。講的是修改版 Windows 主機那套 HTTPS API，客戶端不用分。
mod auth;
mod fs;
mod screen;
mod shell;

use auth::{Config, Sessions};
use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, patch, post},
    Json, Router,
};
use axum_server::tls_rustls::RustlsConfig;
use hyper_util::rt::TokioTimer;
use serde::Deserialize;
use serde_json::json;
use std::{
    io::{IsTerminal, Write},
    net::{IpAddr, SocketAddr},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex},
    time::Duration,
};

const USAGE: &str = "用法：
  tailremoted serve [--listen <IP 或介面名稱>]... [--port 7444] [--no-files] [--no-terminal] [--screen rk]
  tailremoted set-password        從終端機或標準輸入讀一行
  tailremoted token [--revoke]    給 agent 用的另一組密碼
  tailremoted fingerprint         憑證指紋
設定放在 /etc/tailremoted，可用環境變數 TAILREMOTED_DIR 改。";

pub type Reply = Response;
pub type Shared = Arc<App>;

pub struct App {
    dir: PathBuf,
    sessions: Mutex<Sessions>,
    pub terminals: shell::Terminals,
    pub screen: Option<screen::Screen>,
    files: bool,
    terminal: bool,
}

pub fn fail(status: StatusCode, why: &str) -> Reply {
    (status, Json(json!({ "error": why }))).into_response()
}

pub fn failure(e: std::io::Error) -> Reply {
    use std::io::ErrorKind::*;
    match e.kind() {
        NotFound | NotADirectory => fail(StatusCode::NOT_FOUND, "Not found."),
        PermissionDenied | ReadOnlyFilesystem => fail(StatusCode::FORBIDDEN, "Access denied."),
        _ => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// 瀏覽器帶來的跨站要求：Origin 和 Host 對不上。
fn cross_site(headers: &HeaderMap) -> bool {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    text(header::ORIGIN).is_some_and(|origin| {
        text(header::HOST).is_none_or(|host| origin.strip_prefix("https://") != Some(host))
    })
}

fn signed_in(app: &App, headers: &HeaderMap) -> bool {
    let Ok(config) = Config::load(&app.dir) else { return false };
    let sessions = app.sessions.lock().unwrap();
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().strip_prefix("tr_session="))
        .any(|token| sessions.valid(token, &config))
}

async fn guard(State(app): State<Shared>, request: Request, next: Next) -> Reply {
    if cross_site(request.headers()) {
        return fail(StatusCode::FORBIDDEN, "Cross-site request.");
    }
    if !signed_in(&app, request.headers()) {
        return fail(StatusCode::UNAUTHORIZED, "Authentication required.");
    }
    let path = request.uri().path();
    if path.starts_with("/api/fs/") && !app.files {
        return fail(StatusCode::FORBIDDEN, "File access is turned off on this computer.");
    }
    if (path == "/api/exec" || path.starts_with("/api/term")) && !app.terminal {
        return fail(StatusCode::FORBIDDEN, "Terminal access is turned off on this computer.");
    }
    next.run(request).await
}

#[derive(Deserialize)]
struct Login {
    token: String,
}

async fn login(
    State(app): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(login): Json<Login>,
) -> Reply {
    if cross_site(&headers) {
        return fail(StatusCode::FORBIDDEN, "Cross-site request.");
    }
    // 權杖是 256 位元亂數，猜不到，別人亂試密碼時 agent 照樣進得來
    if let Some(config) = Config::load(&app.dir).ok().filter(|c| c.is_agent_token(&login.token)) {
        return signed(&app, &config);
    }
    let from = peer.ip();
    {
        let mut sessions = app.sessions.lock().unwrap();
        if let Some(wait) = sessions.locked(from) {
            let mut reply = fail(StatusCode::TOO_MANY_REQUESTS, "Too many attempts.");
            reply.headers_mut().insert(header::RETRY_AFTER, wait.into());
            return reply;
        }
        sessions.attempt(from);
    }
    let dir = app.dir.clone();
    let checked = tokio::task::spawn_blocking(move || {
        let config = Config::load(&dir).ok()?;
        config.matches(&login.token).then_some(config)
    })
    .await;
    let Ok(Some(config)) = checked else {
        eprintln!("login failed");
        return fail(StatusCode::UNAUTHORIZED, "Wrong password.");
    };
    app.sessions.lock().unwrap().succeeded(from);
    signed(&app, &config)
}

fn signed(app: &App, config: &Config) -> Reply {
    let token = app.sessions.lock().unwrap().issue(config);
    let cookie = format!("tr_session={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=2592000");
    ([(header::SET_COOKIE, cookie)], Json(json!({}))).into_response()
}

const PLAIN: &str = "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>TailRemote</title>\
    <body style='font:15px system-ui;padding:2em;background:#1e1e1e;color:#ddd'>";

/// 有畫面的主機：登入前給密碼頁，登入後給觀看頁。
async fn home_page(State(app): State<Shared>, headers: HeaderMap) -> Html<String> {
    Html(match &app.screen {
        None => format!("{PLAIN}<h3>這台主機沒有畫面</h3><p>請在 TailRemote Client 的主機選單開「遠端檔案與終端機」。</p>"),
        Some(_) if signed_in(&app, &headers) => screen::VIEWER.to_string(),
        Some(_) => format!("{PLAIN}{}", screen::LOGIN),
    })
}

fn router(app: Shared) -> Router {
    Router::new()
        .route("/api/fs/list", get(fs::list))
        .route("/api/fs/read", get(fs::read))
        .route("/api/fs/write", post(fs::write).layer(DefaultBodyLimit::disable()))
        .route("/api/fs/mkdir", post(fs::mkdir))
        .route("/api/exec", post(shell::exec))
        .route("/ws", get(screen::input))
        .route("/whep", post(screen::whep))
        .route("/whep/{*rest}", patch(screen::whep).delete(screen::whep))
        .route("/api/term", post(shell::open))
        .route("/api/term/{id}", delete(shell::close))
        .route("/api/term/{id}/output", get(shell::output))
        .route("/api/term/{id}/input", post(shell::input))
        .route("/api/term/{id}/resize", post(shell::resize))
        .route_layer(middleware::from_fn_with_state(app.clone(), guard))
        .route("/api/auth", post(login))
        .route("/", get(home_page))
        .with_state(app)
}

/// 憑證第一次啟動時產生，之後沿用，客戶端記的指紋才對得上。
fn identity(dir: &Path) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
    if !cert.exists() || !key.exists() {
        let made = rcgen::generate_simple_self_signed(vec!["tailremoted".into()]).map_err(std::io::Error::other)?;
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&key)?;
        file.write_all(made.signing_key.serialize_pem().as_bytes())?;
        std::fs::write(&cert, made.cert.pem())?;
    }
    Ok((std::fs::read(cert)?, std::fs::read(key)?))
}

fn fingerprint(pem: &[u8]) -> Option<String> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    let der = CertificateDer::from_pem_slice(pem).ok()?;
    Some(auth::hex(ring::digest::digest(&ring::digest::SHA256, &der).as_ref()))
}

/// 自己組設定是為了只宣告 HTTP/1.1。
#[allow(deprecated)] // 同 main()：固定用 ring
fn tls_config(cert: &[u8], key: &[u8]) -> Result<RustlsConfig, Box<dyn std::error::Error>> {
    use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
    let mut config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from_pem_slice(cert)?], PrivateKeyDer::from_pem_slice(key)?)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(RustlsConfig::from_config(Arc::new(config)))
}

/// `--listen` 可以給 IP 或介面名稱（取它所有位址）。
fn addresses(wanted: &[String], port: u16) -> Result<Vec<SocketAddr>, String> {
    if wanted.is_empty() {
        return Ok(vec![SocketAddr::from(([0, 0, 0, 0], port))]);
    }
    let all = if_addrs::get_if_addrs().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for name in wanted {
        if let Ok(ip) = name.parse::<IpAddr>() {
            out.push(SocketAddr::new(ip, port));
            continue;
        }
        let before = out.len();
        // link-local 的 IPv6 要帶 scope 才能聽，跳過
        out.extend(
            all.iter()
                .filter(|i| i.name == *name)
                .map(|i| i.ip())
                .filter(|ip| !matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80))
                .map(|ip| SocketAddr::new(ip, port)),
        );
        if out.len() == before {
            return Err(format!("介面 {name} 沒有可用的位址"));
        }
    }
    Ok(out)
}

async fn serve(dir: PathBuf, args: &[String]) -> Result<(), String> {
    let (mut listen, mut port, mut files, mut terminal) = (Vec::new(), 7444, true, true);
    let mut screen = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => listen.push(args.next().ok_or(USAGE)?.clone()),
            "--port" => port = args.next().and_then(|p| p.parse().ok()).ok_or(USAGE)?,
            "--no-files" => files = false,
            "--no-terminal" => terminal = false,
            "--screen" if args.next().is_some_and(|kind| kind == "rk") => screen = true,
            _ => return Err(USAGE.into()),
        }
    }
    if Config::load(&dir).map_err(|e| e.to_string())?.hash.is_empty() {
        return Err("還沒設密碼，先執行 tailremoted set-password".into());
    }
    let (cert, key) = identity(&dir).map_err(|e| format!("無法建立憑證：{e}"))?;
    let print = fingerprint(&cert).unwrap_or_default();
    let tls = tls_config(&cert, &key).map_err(|e| format!("憑證讀不了：{e}"))?;
    let screen = screen.then(screen::Screen::open).transpose().map_err(|e| format!("無法開啟 /dev/uinput：{e}"))?;
    let app = Arc::new(App { dir, sessions: Mutex::default(), terminals: Default::default(), screen, files, terminal });
    if app.screen.is_some() {
        tokio::spawn(screen::adapt(app.clone()));
    }
    let sweeper = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            sweeper.terminals.sweep();
        }
    });
    let mut servers = tokio::task::JoinSet::new();
    for address in addresses(&listen, port)? {
        let socket = std::net::TcpListener::bind(address).map_err(|e| format!("無法監聽 {address}：{e}"))?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        eprintln!("https://{address}");
        let service = router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let mut server = axum_server::from_tcp_rustls(socket, tls.clone());
        server.http_builder().http1().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(15));
        servers.spawn(server.serve(service));
    }
    eprintln!("憑證指紋 {print}");
    match servers.join_next().await {
        Some(Ok(Err(e))) => Err(e.to_string()),
        _ => Err("伺服器停止了".into()),
    }
}

fn read_password() -> Result<String, String> {
    let mut line = String::new();
    if !std::io::stdin().is_terminal() {
        std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_string());
    }
    line = rpassword::prompt_password("新密碼（8 到 128 個字元）：").map_err(|e| e.to_string())?;
    if rpassword::prompt_password("再輸入一次：").map_err(|e| e.to_string())? != line {
        return Err("兩次輸入的密碼不一樣".into());
    }
    Ok(line)
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(std::env::var_os("TAILREMOTED_DIR").unwrap_or_else(|| "/etc/tailremoted".into()));
    let io = |e: std::io::Error| format!("{}：{e}", dir.display());
    match args.first().map(String::as_str) {
        Some("serve") => serve(dir.clone(), &args[1..]).await,
        Some("set-password") => {
            let mut config = Config::load(&dir).map_err(io)?;
            config.set_password(&read_password()?)?;
            config.save(&dir).map_err(io)?;
            println!("密碼已儲存");
            Ok(())
        }
        Some("token") => {
            let mut config = Config::load(&dir).map_err(io)?;
            if args.get(1).map(String::as_str) == Some("--revoke") {
                config.agent.clear();
                config.save(&dir).map_err(io)?;
                println!("權杖已撤銷");
            } else {
                let token = config.create_agent_token()?;
                config.save(&dir).map_err(io)?;
                println!("{token}");
            }
            Ok(())
        }
        Some("fingerprint") => {
            let (cert, _) = identity(&dir).map_err(io)?;
            println!("{}", fingerprint(&cert).unwrap_or_default());
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    // ring 沒有後量子交換，但 aws-lc 交叉編譯要多一套工具鏈
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
