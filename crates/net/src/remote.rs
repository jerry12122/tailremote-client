//! 修改版主機多出來的功能：遠端檔案、指令和終端機。桌面程式和 `trc` 共用。
use crate::{
    http::{self, encode_component, Reply, STALL},
    upload::Error,
    Dialer,
};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{io::AsyncRead, time::timeout};
use url::Url;

pub struct Remote {
    dialer: Arc<Dialer>,
    url: Url,
    accept_invalid: bool,
    cookie: Mutex<Option<String>>,
}

pub struct Output {
    pub data: Vec<u8>,
    pub next: u64,
    pub closed: bool,
}

/// 主機說明的原因。內容不可信，顯示前要先濾掉控制字元。
fn refused(reply: &Reply) -> Error {
    let why = serde_json::from_slice::<Value>(&reply.body).ok().and_then(|v| v["error"].as_str().map(str::to_owned));
    match reply.status {
        401 => Error::CodeNeeded,
        429 => Error::Wait(reply.headers("retry-after").next().and_then(|v| v.parse().ok()).unwrap_or(60)),
        // 原版主機沒有這些功能
        404 if why.is_none() => Error::Refused(404, "這台主機的版本沒有這個功能".into()),
        status => Error::Refused(status, why.unwrap_or_default().chars().take(300).collect()),
    }
}

impl Remote {
    pub fn new(dialer: Arc<Dialer>, url: Url, accept_invalid: bool) -> Self {
        Self { dialer, url, accept_invalid, cookie: Mutex::new(None) }
    }

    pub fn signed_in(&self) -> bool {
        self.cookie.lock().unwrap().is_some()
    }

    /// 密碼錯了不重試：主機一分鐘只容許錯五次。
    pub async fn login(&self, password: &str) -> Result<(), Error> {
        // 明文連線上不送密碼
        if self.url.scheme() != "https" {
            return Err(Error::Refused(0, "這個功能只走 HTTPS，請把主機網址改成 https://".into()));
        }
        let body = json!({ "token": password }).to_string();
        let reply = self.request("POST", "/api/auth", "application/json", body.as_bytes(), body.len() as u64, STALL, |_| {}).await?;
        match reply.status {
            200 => {
                let cookie = reply
                    .headers("set-cookie")
                    .filter_map(|c| c.split(';').next())
                    .map(str::trim)
                    .find(|c| c.starts_with("tr_"))
                    .map(str::to_owned)
                    .ok_or(Error::CodeWrong)?;
                *self.cookie.lock().unwrap() = Some(cookie);
                Ok(())
            }
            401 => Err(Error::CodeWrong),
            _ => Err(refused(&reply)),
        }
    }

    pub async fn list(&self, path: &str) -> Result<Value, Error> {
        self.get_json(&format!("/api/fs/list?path={}", encode_component(path))).await
    }

    pub async fn mkdir(&self, path: &str) -> Result<(), Error> {
        self.post_json("/api/fs/mkdir", json!({ "path": path }), STALL).await.map(drop)
    }

    /// 存到 `local`。先寫暫存檔，收完才改名，中途失敗不會留下半個檔案。
    pub async fn download(&self, path: &str, local: &Path, received: impl FnMut(u64)) -> Result<u64, Error> {
        let mut name = local.file_name().ok_or_else(|| Error::Io("不是檔名".into()))?.to_owned();
        name.push(".partial");
        let temp = local.with_file_name(name);
        let mut file = tokio::fs::File::create(&temp).await?;
        let cookie = self.cookie.lock().unwrap().clone();
        let headers: Vec<(&str, &str)> = cookie.iter().map(|c| ("Cookie", c.as_str())).collect();
        let target = format!("/api/fs/read?path={}", encode_component(path));
        let result = async {
            let conn = self.connect().await?;
            Ok::<_, Error>(http::download(conn, &self.url, &target, &headers, &mut file, received).await?)
        }
        .await;
        drop(file);
        match result {
            Ok(Ok(size)) => {
                tokio::fs::rename(&temp, local).await?;
                Ok(size)
            }
            other => {
                let _ = tokio::fs::remove_file(&temp).await;
                Err(match other {
                    Ok(Err(reply)) => refused(&reply),
                    Err(e) => e,
                    Ok(Ok(_)) => unreachable!(),
                })
            }
        }
    }

    pub async fn upload(&self, local: &Path, path: &str, overwrite: bool, sent: impl FnMut(u64)) -> Result<(), Error> {
        let file = tokio::fs::File::open(local).await?;
        let size = file.metadata().await?.len();
        let target = format!("/api/fs/write?path={}&overwrite={}", encode_component(path), u8::from(overwrite));
        let reply = self.request("POST", &target, "application/octet-stream", file, size, STALL * 4, sent).await?;
        if reply.status != 200 {
            return Err(refused(&reply));
        }
        Ok(())
    }

    pub async fn exec(&self, command: &str, timeout_seconds: u32) -> Result<Value, Error> {
        let body = json!({ "command": command, "timeoutSeconds": timeout_seconds });
        let wait = STALL + Duration::from_secs(timeout_seconds.into());
        self.post_json("/api/exec", body, wait).await
    }

    pub async fn open_terminal(&self, cols: u16, rows: u16) -> Result<String, Error> {
        let reply = self.post_json("/api/term", json!({ "cols": cols, "rows": rows }), STALL).await?;
        let id = reply["id"].as_str().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()));
        id.map(str::to_owned).ok_or_else(|| Error::Io("主機的回應看不懂".into()))
    }

    /// 等到有新輸出或大約 20 秒。
    pub async fn read_terminal(&self, id: &str, after: u64) -> Result<Output, Error> {
        let path = format!("/api/term/{}/output?after={after}", encode_component(id));
        let reply = self.request("GET", &path, "text/plain", &b""[..], 0, STALL, |_| {}).await?;
        if reply.status != 200 {
            return Err(refused(&reply));
        }
        let next = reply.headers("x-next-offset").next().and_then(|v| v.parse().ok()).unwrap_or(after);
        let closed = reply.headers("x-closed").next().is_some();
        Ok(Output { data: reply.body, next, closed })
    }

    pub async fn write_terminal(&self, id: &str, data: &[u8]) -> Result<(), Error> {
        let path = format!("/api/term/{}/input", encode_component(id));
        let reply = self.request("POST", &path, "application/octet-stream", data, data.len() as u64, STALL, |_| {}).await?;
        if reply.status != 200 {
            return Err(refused(&reply));
        }
        Ok(())
    }

    pub async fn resize_terminal(&self, id: &str, cols: u16, rows: u16) -> Result<(), Error> {
        let path = format!("/api/term/{}/resize", encode_component(id));
        self.post_json(&path, json!({ "cols": cols, "rows": rows }), STALL).await.map(drop)
    }

    pub async fn close_terminal(&self, id: &str) -> Result<(), Error> {
        let path = format!("/api/term/{}", encode_component(id));
        self.request("DELETE", &path, "text/plain", &b""[..], 0, STALL, |_| {}).await.map(drop)
    }

    async fn get_json(&self, path: &str) -> Result<Value, Error> {
        let reply = self.request("GET", path, "text/plain", &b""[..], 0, STALL, |_| {}).await?;
        json_of(&reply)
    }

    async fn post_json(&self, path: &str, body: Value, wait: Duration) -> Result<Value, Error> {
        let body = body.to_string();
        let reply = self.request("POST", path, "application/json", body.as_bytes(), body.len() as u64, wait, |_| {}).await?;
        json_of(&reply)
    }

    async fn connect(&self) -> Result<crate::Conn, Error> {
        Ok(timeout(STALL, self.dialer.connect(&self.url, self.accept_invalid)).await.map_err(|_| Error::Unreachable)??)
    }

    #[allow(clippy::too_many_arguments)]
    async fn request(
        &self,
        method: &str,
        path: &str,
        kind: &str,
        body: impl AsyncRead + Unpin,
        length: u64,
        wait: Duration,
        sent: impl FnMut(u64),
    ) -> Result<Reply, Error> {
        let cookie = self.cookie.lock().unwrap().clone();
        let mut headers = vec![("Content-Type", kind)];
        headers.extend(cookie.as_deref().map(|c| ("Cookie", c)));
        let conn = self.connect().await?;
        Ok(http::send(method, conn, &self.url, path, &headers, body, length, sent, wait).await?)
    }
}

fn json_of(reply: &Reply) -> Result<Value, Error> {
    if reply.status != 200 {
        return Err(refused(reply));
    }
    if reply.body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&reply.body).map_err(|_| Error::Io("主機的回應看不懂".into()))
}
