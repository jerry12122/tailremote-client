//! 遠端檔案。用服務本身的使用者權限讀寫。
use crate::{auth, failure, fail, Reply};
use axum::{
    body::Body,
    extract::{Query, Request},
    http::{header, StatusCode},
    response::IntoResponse,
    Json,
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use std::{os::unix::ffi::OsStrExt, path::PathBuf, time::UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

const MAX_ENTRIES: usize = 20_000;

#[derive(Deserialize)]
pub struct Target {
    #[serde(default)]
    path: String,
    #[serde(default)]
    overwrite: String,
}

fn absolute(path: &str) -> Result<PathBuf, Reply> {
    if !path.starts_with('/') || path.contains('\0') {
        return Err(fail(StatusCode::BAD_REQUEST, "Enter a full path such as /home."));
    }
    Ok(PathBuf::from(path))
}

pub fn home() -> String {
    std::env::var("HOME").ok().filter(|h| h.starts_with('/')).unwrap_or_else(|| "/".into())
}

pub async fn list(Query(q): Query<Target>) -> Result<Reply, Reply> {
    let requested = if q.path.is_empty() { home() } else { q.path };
    let dir = absolute(&requested)?;
    let mut read = tokio::fs::read_dir(&dir).await.map_err(failure)?;
    let mut entries = Vec::new();
    while let Some(entry) = read.next_entry().await.map_err(failure)? {
        if entries.len() >= MAX_ENTRIES {
            break;
        }
        // 跟著連結走，指向資料夾的連結才打得開
        let meta = match tokio::fs::metadata(entry.path()).await {
            Ok(meta) => meta,
            Err(_) => match entry.metadata().await {
                Ok(meta) => meta,
                Err(_) => continue,
            },
        };
        let name = entry.file_name();
        let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        entries.push(json!({
            "name": name.to_string_lossy(),
            "dir": meta.is_dir(),
            "hidden": name.as_bytes().starts_with(b"."),
            "size": if meta.is_dir() { 0 } else { meta.len() },
            "modified": modified,
        }));
    }
    let truncated = entries.len() >= MAX_ENTRIES;
    let path = format!("{}/", requested.trim_end_matches('/'));
    Ok(Json(json!({ "path": path, "drives": ["/"], "entries": entries, "truncated": truncated })).into_response())
}

pub async fn read(Query(q): Query<Target>) -> Result<Reply, Reply> {
    let path = absolute(&q.path)?;
    // FIFO 和裝置檔打開會卡住或讀不完
    if !tokio::fs::metadata(&path).await.map_err(failure)?.is_file() {
        return Err(fail(StatusCode::NOT_FOUND, "Could not open the file."));
    }
    let file = tokio::fs::File::open(&path).await.map_err(failure)?;
    let size = file.metadata().await.map_err(failure)?.len();
    eprintln!("read {}", q.path);
    let headers = [(header::CONTENT_TYPE, "application/octet-stream".to_string()), (header::CONTENT_LENGTH, size.to_string())];
    // 傳輸中檔案變長時只送宣告的長度
    Ok((headers, Body::from_stream(ReaderStream::new(file.take(size)))).into_response())
}

/// 先寫進同資料夾的暫存檔，收完才換名字。
pub async fn write(Query(q): Query<Target>, request: Request) -> Result<Reply, Reply> {
    let path = absolute(&q.path)?;
    if q.path.ends_with('/') {
        return Err(fail(StatusCode::BAD_REQUEST, "Invalid path."));
    }
    let overwrite = q.overwrite == "1";
    let existing = tokio::fs::metadata(&path).await.ok();
    if !overwrite && existing.is_some() {
        return Err(fail(StatusCode::CONFLICT, "A file with that name already exists."));
    }
    let expected: Option<u64> = request.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse().ok());
    let temp = PathBuf::from(format!("{}.partial-{}", q.path, auth::random(4)));
    let mut file = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&temp).await.map_err(failure)?;
    let received = async {
        let mut total = 0u64;
        let mut body = request.into_body().into_data_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(std::io::Error::other)?;
            file.write_all(&chunk).await?;
            total += chunk.len() as u64;
        }
        file.flush().await?;
        if Some(total) != expected {
            return Err(std::io::Error::other("short body"));
        }
        // 覆蓋時保留原本的權限，腳本才不會失去執行權
        if let Some(meta) = existing {
            file.set_permissions(meta.permissions()).await?;
        }
        tokio::fs::rename(&temp, &path).await?;
        Ok(total)
    }
    .await;
    match received {
        Ok(total) => {
            eprintln!("write {}", q.path);
            Ok(Json(json!({ "size": total })).into_response())
        }
        Err(_) => {
            let _ = tokio::fs::remove_file(&temp).await;
            Err(fail(StatusCode::INTERNAL_SERVER_ERROR, "The transfer did not complete."))
        }
    }
}

pub async fn mkdir(Json(body): Json<Target>) -> Result<Reply, Reply> {
    let path = absolute(&body.path)?;
    match tokio::fs::create_dir(&path).await {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(failure(e)),
        _ => {
            eprintln!("mkdir {}", body.path);
            Ok(StatusCode::OK.into_response())
        }
    }
}
