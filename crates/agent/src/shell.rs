//! 一次性指令和互動終端機。
use crate::{auth, fail, fs, Reply};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    io::{Read, Write},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncReadExt};

const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_SCRIPT: usize = 8000;
const TERMINAL_BUFFER: usize = 1024 * 1024;
const MAX_TERMINALS: usize = 8;
/// 沒人讀這麼久就收掉
const IDLE: Duration = Duration::from_secs(60);

fn login_shell() -> String {
    std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/sh".into())
}

#[derive(Deserialize)]
pub struct Command {
    command: String,
    #[serde(rename = "timeoutSeconds")]
    timeout: Option<u64>,
}

/// 超過上限的部分照樣讀掉，子行程才不會卡在寫入
async fn drain(pipe: Option<impl AsyncRead + Unpin>, out: &Mutex<(Vec<u8>, bool)>) {
    let Some(mut pipe) = pipe else { return };
    let mut buf = [0; 8192];
    while let Ok(n @ 1..) = pipe.read(&mut buf).await {
        let mut out = out.lock().unwrap();
        let room = MAX_OUTPUT - out.0.len();
        out.0.extend_from_slice(&buf[..n.min(room)]);
        out.1 |= n > room;
    }
}

/// 連背景子行程一起收掉；要求中途取消時也會執行
struct Group(i32);
impl Drop for Group {
    fn drop(&mut self) {
        unsafe { libc::killpg(self.0, libc::SIGKILL) };
    }
}

pub async fn exec(Json(body): Json<Command>) -> Result<Reply, Reply> {
    if body.command.is_empty() || body.command.len() > MAX_SCRIPT {
        return Err(fail(StatusCode::BAD_REQUEST, "Command is empty or too long."));
    }
    eprintln!("exec {:?}", body.command);
    let mut child = tokio::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(&body.command)
        .current_dir(fs::home())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(crate::failure)?;
    let group = Group(child.id().unwrap_or_default() as i32);
    let (out, err) = (Mutex::default(), Mutex::default());
    let limit = Duration::from_secs(body.timeout.unwrap_or(60).clamp(1, 600));
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let pipes = async { tokio::join!(drain(stdout, &out), drain(stderr, &err)) };
    tokio::pin!(pipes);
    let mut drained = false;
    let status = tokio::time::timeout(limit, async {
        loop {
            tokio::select! {
                status = child.wait() => break status,
                _ = &mut pipes, if !drained => drained = true,
            }
        }
    })
    .await;
    // 主程式結束後，留在背景的行程會佔著管線，先收掉
    drop(group);
    if !drained {
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut pipes).await;
    }
    let timed_out = status.is_err();
    let code = status.ok().and_then(Result::ok).and_then(|s| s.code()).unwrap_or(1);
    let (out, err) = (out.lock().unwrap(), err.lock().unwrap());
    Ok(Json(json!({
        "exitCode": code,
        "timedOut": timed_out,
        "truncated": out.1 || err.1,
        "stdout": String::from_utf8_lossy(&out.0),
        "stderr": String::from_utf8_lossy(&err.0),
    }))
    .into_response())
}

#[derive(Default)]
struct Output {
    data: Vec<u8>,
    /// data[0] 在整個輸出串流的位置
    start: u64,
    closed: bool,
}

pub struct Terminal {
    master: Mutex<Box<dyn MasterPty + Send>>,
    input: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    output: Arc<Mutex<Output>>,
    polled: Mutex<Instant>,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let child = self.child.get_mut().unwrap();
        // shell 是自己那個 session 的領頭，整組一起收
        if let Some(pid) = child.process_id() {
            unsafe { libc::killpg(pid as i32, libc::SIGHUP) };
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[derive(Default)]
pub struct Terminals(Mutex<HashMap<String, Arc<Terminal>>>);

impl Terminals {
    fn get(&self, id: &str) -> Result<Arc<Terminal>, Reply> {
        self.0.lock().unwrap().get(id).cloned().ok_or_else(|| fail(StatusCode::NOT_FOUND, "Terminal closed."))
    }

    pub fn sweep(&self) {
        self.0.lock().unwrap().retain(|_, t| t.polled.lock().unwrap().elapsed() < IDLE);
    }
}

#[derive(Deserialize)]
pub struct Size {
    cols: Option<u16>,
    rows: Option<u16>,
}

impl Size {
    fn pty(&self) -> PtySize {
        let (cols, rows) = (self.cols.unwrap_or(80).clamp(2, 500), self.rows.unwrap_or(24).clamp(1, 300));
        PtySize { cols, rows, pixel_width: 0, pixel_height: 0 }
    }
}

fn start(size: PtySize) -> Option<Terminal> {
    let pair = native_pty_system().openpty(size).ok()?;
    let mut command = CommandBuilder::new(login_shell());
    command.arg("-l");
    command.cwd(fs::home());
    command.env("TERM", "xterm-256color");
    let child = pair.slave.spawn_command(command).ok()?;
    let mut reader = pair.master.try_clone_reader().ok()?;
    let input = pair.master.take_writer().ok()?;
    let output = Arc::new(Mutex::new(Output::default()));
    let shared = output.clone();
    std::thread::spawn(move || {
        let mut buf = [0; 8192];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            let mut out = shared.lock().unwrap();
            out.data.extend_from_slice(&buf[..n]);
            let drop = out.data.len().saturating_sub(TERMINAL_BUFFER);
            out.data.drain(..drop);
            out.start += drop as u64;
        }
        shared.lock().unwrap().closed = true;
    });
    Some(Terminal {
        master: Mutex::new(pair.master),
        input: Mutex::new(input),
        child: Mutex::new(child),
        output,
        polled: Mutex::new(Instant::now()),
    })
}

pub async fn open(State(app): State<crate::Shared>, Json(size): Json<Size>) -> Result<Reply, Reply> {
    if app.terminals.0.lock().unwrap().len() >= MAX_TERMINALS {
        return Err(fail(StatusCode::TOO_MANY_REQUESTS, "Too many open terminals."));
    }
    let terminal = start(size.pty()).ok_or_else(|| fail(StatusCode::CONFLICT, "Could not start a shell."))?;
    let id = auth::random(16);
    eprintln!("terminal {}", &id[..8]);
    app.terminals.0.lock().unwrap().insert(id.clone(), Arc::new(terminal));
    Ok(Json(json!({ "id": id })).into_response())
}

#[derive(Deserialize)]
pub struct After {
    #[serde(default)]
    after: u64,
}

/// 長輪詢：最多等 20 秒。
pub async fn output(State(app): State<crate::Shared>, Path(id): Path<String>, Query(q): Query<After>) -> Result<Reply, Reply> {
    let t = app.terminals.get(&id)?;
    let mut turn = 0;
    loop {
        *t.polled.lock().unwrap() = Instant::now();
        if let Some(reply) = pending(&t, q.after, turn >= 400) {
            return Ok(reply);
        }
        turn += 1;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `after` 之後有東西、已結束、或等夠了才回應。
fn pending(t: &Terminal, after: u64, give_up: bool) -> Option<Reply> {
    let out = t.output.lock().unwrap();
    let end = out.start + out.data.len() as u64;
    if !out.closed && after >= end && !give_up {
        return None;
    }
    let from = after.clamp(out.start, end);
    let mut reply = out.data[(from - out.start) as usize..].to_vec().into_response();
    reply.headers_mut().insert("x-next-offset", end.into());
    if out.closed {
        reply.headers_mut().insert("x-closed", 1.into());
    }
    Some(reply)
}

pub async fn input(State(app): State<crate::Shared>, Path(id): Path<String>, data: Bytes) -> Result<Reply, Reply> {
    let t = app.terminals.get(&id)?;
    // 對方沒在讀時寫入會卡住
    let written = tokio::task::spawn_blocking(move || t.input.lock().unwrap().write_all(&data)).await;
    match written {
        Ok(Ok(())) => Ok(StatusCode::OK.into_response()),
        _ => Err(fail(StatusCode::NOT_FOUND, "Terminal closed.")),
    }
}

pub async fn resize(State(app): State<crate::Shared>, Path(id): Path<String>, Json(size): Json<Size>) -> Result<Reply, Reply> {
    let t = app.terminals.get(&id)?;
    let _ = t.master.lock().unwrap().resize(size.pty());
    Ok(StatusCode::OK.into_response())
}

pub async fn close(State(app): State<crate::Shared>, Path(id): Path<String>) -> StatusCode {
    app.terminals.0.lock().unwrap().remove(&id);
    StatusCode::OK
}
