//! 拿編好的 trc 實際執行：假的家目錄、假的主機、惡意的名稱。
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{mpsc, Mutex, MutexGuard, PoisonError},
    thread,
};

const EVIL: &[&str] = &[
    "a\" & calc.exe & \"",
    "a'; touch pwned; '",
    "$(touch pwned)",
    "`touch pwned`",
    "x | touch pwned",
    "%COMSPEC% /c calc",
    "a\nb\r\x1b[2J\x1b]0;hi\x07",
    "--to",
    "--open=session-0000000000000000",
    "../../etc",
];

/// 一次只跑一個測試：Linux 上別的測試正在啟動程式時，剛複製好的執行檔會暫時不能執行。
static ONE: Mutex<()> = Mutex::new(());

struct Home(PathBuf, #[allow(dead_code)] MutexGuard<'static, ()>);

impl Home {
    fn new(name: &str, hosts: &[(&str, &str)]) -> Self {
        let turn = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = std::env::temp_dir().join(format!("trc-cli-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".tailremote-client")).unwrap();
        let manual: Vec<_> = hosts.iter().map(|(n, u)| serde_json::json!({ "name": n, "url": u })).collect();
        fs::write(dir.join(".tailremote-client/hosts.json"), serde_json::json!({ "manual": manual }).to_string()).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_trc"), dir.join(exe("trc"))).unwrap();
        Self(dir, turn)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(self.0.join(exe("trc")))
            .args(args)
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("PATH", &self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// 收一個上傳，把標頭和內容交回來。
fn host() -> (String, mpsc::Receiver<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut s, mut raw, mut buf) = (stream.unwrap(), Vec::new(), [0; 4096]);
            let (end, length) = loop {
                let n = s.read(&mut buf).unwrap();
                raw.extend_from_slice(&buf[..n]);
                if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8(raw[..i].to_vec()).unwrap();
                    break (i, head.lines().find_map(|l| l.strip_prefix("Content-Length: ")?.parse().ok()).unwrap_or(0));
                }
                if n == 0 {
                    break (0, 0);
                }
            };
            while raw.len() < end + 4 + length {
                let n = s.read(&mut buf).unwrap();
                raw.extend_from_slice(&buf[..n]);
            }
            let body = "{\"path\":\"downloads/ok\\u001b[2J (1).txt\"}";
            let _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            let _ = tx.send((String::from_utf8_lossy(&raw[..end]).into_owned(), raw[end + 4..].to_vec()));
        }
    });
    (url, rx)
}

#[test]
fn hostile_names_are_only_text() {
    let urls: Vec<String> = (0..EVIL.len()).map(|i| format!("http://127.0.0.1:1{i:02}")).collect();
    let hosts: Vec<_> = EVIL.iter().zip(&urls).map(|(n, u)| (*n, u.as_str())).collect();
    let home = Home::new("evil", &hosts);

    let out = home.run(&["list"]);
    assert!(out.status.success());
    let table = text(&out.stdout);
    // 跑測試的電腦可能真的有 Tailscale，所以只數自己放的
    assert_eq!(table.lines().filter(|l| l.contains("http://127.0.0.1:1")).count(), EVIL.len(), "{table}");
    assert!(!table.contains('\x1b') && !table.contains('\r'));

    let json: serde_json::Value = serde_json::from_slice(&home.run(&["list", "--json"]).stdout).unwrap();
    assert_eq!(json[6]["name"], EVIL[6]);
    assert_eq!(json[0]["status"], "offline");

    for name in EVIL {
        let out = home.run(&["open", "--", name]);
        // 同一個資料夾裡沒有桌面程式，要說清楚
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stderr).contains("同一個資料夾"), "{}", text(&out.stderr));
    }
    assert!(!home.0.join("pwned").exists());
}

/// 在桌面程式裡改過名的主機，指令列要用新名字列出來，也用新名字找得到。
#[test]
fn finds_renamed_hosts() {
    let home = Home::new("renamed", &[("舊名字", "http://127.0.0.1:101"), ("other", "http://127.0.0.1:102")]);
    let file = home.0.join(".tailremote-client/hosts.json");
    let mut hosts: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    hosts["prefs"] = serde_json::json!({ "url:http://127.0.0.1:101": { "alias": "$(touch pwned)客廳\u{1b}[2J" } });
    fs::write(&file, hosts.to_string()).unwrap();
    let table = text(&home.run(&["list"]).stdout);
    assert!(table.contains("$(touch pwned)客廳[2J") && !table.contains("舊名字") && !table.contains('\x1b'), "{table}");
    for (name, found) in [("$(touch pwned)客廳[2J", true), ("舊名字", true), ("客廳", false)] {
        let out = home.run(&["open", name]);
        // 找得到的會往下走到「同一個資料夾裡沒有桌面程式」
        assert_eq!(text(&out.stderr).contains("同一個資料夾"), found, "{}", text(&out.stderr));
    }
    assert!(!home.0.join("pwned").exists());
}

/// 假的桌面程式把收到的參數寫下來，確認只有代號會傳過去。
#[cfg(unix)]
#[test]
fn open_passes_only_the_label() {
    use std::os::unix::fs::PermissionsExt;
    let urls: Vec<String> = (0..EVIL.len()).map(|i| format!("http://127.0.0.1:1{i:02}")).collect();
    let hosts: Vec<_> = EVIL.iter().zip(&urls).map(|(n, u)| (*n, u.as_str())).collect();
    let home = Home::new("open", &hosts);
    let script = |name: &str, body: &str| {
        fs::write(home.0.join(name), body).unwrap();
        fs::set_permissions(home.0.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    };
    script("TailRemoteClient", "#!/bin/sh\nprintf '%s\\n' \"$#\" \"$@\" > args.tmp\n/bin/mv args.tmp args\n");
    let received = || {
        for _ in 0..200 {
            if let Ok(got) = fs::read_to_string(home.0.join("args")) {
                fs::remove_file(home.0.join("args")).unwrap();
                return got;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("桌面程式沒有被執行");
    };
    for (name, url) in EVIL.iter().zip(&urls) {
        let out = home.run(&["open", "--", name]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let label = trc_core::hosts::window_label(&format!("url:{url}"));
        assert_eq!(received(), format!("1\n--open={label}\n"));
    }
    assert!(!home.0.join("pwned").exists());

    // Tailscale 回報的名稱也一樣
    let status = r#"{"BackendState":"Running","Self":{"DNSName":"me.t.ts.net."},"Peer":{"k":{"HostName":"$(touch pwned)\u001b[2J","DNSName":"evil.t.ts.net.","OS":"windows","Online":true,"TailscaleIPs":["100.1.1.1"]}}}"#;
    script("tailscale", &format!("#!/bin/sh\n/bin/cat <<'E'\n{status}\nE\n"));
    let out = home.run(&["open", "100.1.1.1"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!text(&out.stdout).contains('\x1b'));
    assert_eq!(received(), format!("1\n--open={}\n", trc_core::hosts::window_label("ts:evil.t.ts.net")));
    assert!(!home.0.join("pwned").exists());
}

#[test]
fn sends_files_with_awkward_names() {
    let (url, seen) = host();
    let home = Home::new("send", &[("trc 測試機", &url)]);
    let name = "報告 & $(touch pwned) %PATH%.txt";
    fs::write(home.0.join(name), b"hello").unwrap();
    let out = home.run(&["send", "trc 測試機", name]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let (head, body) = seen.recv().unwrap();
    assert!(head.starts_with("POST /api/files/upload HTTP/1.1\r\n"), "{head}");
    assert!(head.contains("X-Filename: %E5%A0%B1%E5%91%8A%20%26%20%24(touch%20pwned)%20%25PATH%25.txt"));
    assert!(head.contains(&format!("Origin: {url}\r\n")));
    assert_eq!(body, b"hello");
    // 主機回來的名稱也不能控制終端機
    let shown = text(&out.stdout);
    assert!(shown.contains("在主機上叫 ok") && !shown.contains('\x1b'), "{shown}");
    assert!(!home.0.join("pwned").exists());
}

#[test]
fn problems_are_reported_before_anything_is_sent() {
    let (url, seen) = host();
    let home = Home::new("bad", &[("trc-a", &url), ("trc-two", "http://127.0.0.1:101"), ("TRC-TWO", "http://127.0.0.1:102")]);
    fs::write(home.0.join("ok.txt"), b"x").unwrap();
    let fails = |args: &[&str], code: i32, says: &str| {
        let out = home.run(args);
        let err = text(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{err}");
        assert!(err.contains(says), "{err}");
    };
    fails(&["send", "trc-a", "ok.txt", "missing.txt"], 1, "找不到檔案");
    fails(&["send", "trc-a", "ok.txt", "."], 1, "不是檔案");
    fails(&["send", "trc-nobody", "ok.txt"], 1, "找不到 trc-nobody");
    fails(&["send", "trc-two", "ok.txt"], 1, "有 2 台");
    fails(&["send", "trc-a", "ok.txt", "--password", "x"], 2, "--password");
    fails(&["send", "http://127.0.0.1:101", "ok.txt"], 1, "連不上");
    assert!(seen.try_recv().is_err());
    // 壞掉的設定檔只回報，不能動它
    let file: &Path = &home.0.join(".tailremote-client/hosts.json");
    fs::write(file, "{ broken").unwrap();
    fails(&["list"], 1, "無法讀取");
    assert_eq!(fs::read_to_string(file).unwrap(), "{ broken");
}
