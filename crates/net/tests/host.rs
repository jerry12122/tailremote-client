//! 對真正的修改版主機測試。主機端要先編好：設定 TRC_HARNESS 指向 direct_harness.exe 才會跑。
use std::{
    env, fs,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};
use trc_net::{remote::Remote, upload::Error, Dialer, Health, Prober};
use url::Url;

const PASSWORD: &str = "correct horse battery";

#[tokio::test(flavor = "multi_thread")]
async fn against_the_real_host() {
    let Ok(harness) = env::var("TRC_HARNESS") else { return };
    let dir = env::temp_dir().join(format!("trc-host-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // 指紋紀錄寫到暫存資料夾
    env::set_var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }, &dir);

    let mut host = Command::new(harness).arg(PASSWORD).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(host.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let (port, fingerprint) = line.trim().split_once(' ').unwrap();
    let url = Url::parse(&format!("https://127.0.0.1:{port}")).unwrap();
    let dialer = Arc::new(Dialer::new().unwrap());

    // 勾了接受自簽，指紋沒確認過一樣拒絕，也不會自己記
    assert_eq!(Remote::new(dialer.clone(), url.clone(), true).login(PASSWORD).await, Err(Error::Certificate));
    // 健檢看得出是憑證問題，但不替使用者記指紋
    let prober = Prober::new().unwrap();
    for accept in [false, true] {
        assert_eq!(prober.check(&url, accept, Duration::from_secs(8)).await, Health::BadCert);
    }
    assert!(!dir.join(".tailremote-client/pins.json").exists());
    assert_eq!(dialer.peek(&url).await.unwrap().1, fingerprint);
    assert!(trc_net::pins::trust(trc_net::authority(&url), fingerprint));

    // 自簽憑證：沒勾接受就拒絕
    assert_eq!(Remote::new(dialer.clone(), url.clone(), false).login(PASSWORD).await, Err(Error::Certificate));
    let remote = Remote::new(dialer.clone(), url.clone(), true);
    assert_eq!(remote.list("").await.unwrap_err(), Error::CodeNeeded);
    assert_eq!(remote.login("wrong password").await, Err(Error::CodeWrong));
    remote.login(PASSWORD).await.unwrap();
    let pins = fs::read_to_string(dir.join(".tailremote-client/pins.json")).unwrap();
    assert!(pins.contains(fingerprint), "記下的指紋和主機的不同：{pins}");

    let data: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
    let (source, far, back) = (dir.join("來源.bin"), dir.join("遠端.bin"), dir.join("取回.bin"));
    fs::write(&source, &data).unwrap();
    let far_text = far.to_str().unwrap();
    remote.upload(&source, far_text, false, |_| {}).await.unwrap();
    assert!(matches!(remote.upload(&source, far_text, false, |_| {}).await, Err(Error::Refused(409, _))));
    assert_eq!(remote.download(far_text, &back, |_| {}).await.unwrap(), data.len() as u64);
    assert_eq!(fs::read(&back).unwrap(), data);
    let listing = remote.list(dir.to_str().unwrap()).await.unwrap();
    assert!(listing["entries"].as_array().unwrap().iter().any(|e| e["name"] == "遠端.bin"));
    let missing = dir.join("沒有這個");
    assert!(remote.download(missing.to_str().unwrap(), &dir.join("x"), |_| {}).await.is_err());
    assert!(!dir.join("x").exists() && !dir.join("x.partial").exists());

    let reply = remote.exec("'中文'; exit 3", 30).await.unwrap();
    assert_eq!((reply["exitCode"].as_u64(), reply["stdout"].as_str().map(str::trim)), (Some(3), Some("中文")));

    let term = remote.open_terminal(80, 24).await.unwrap();
    remote.resize_terminal(&term, 100, 30).await.unwrap();
    remote.write_terminal(&term, b"echo (\"mark-\" + (6*7))\r").await.unwrap();
    let (mut seen, mut after) = (String::new(), 0);
    while !seen.contains("mark-42") {
        let out = remote.read_terminal(&term, after).await.unwrap();
        assert!(!out.closed, "{seen}");
        after = out.next;
        seen.push_str(&String::from_utf8_lossy(&out.data));
    }
    remote.close_terminal(&term).await.unwrap();
    assert!(remote.read_terminal(&term, 0).await.is_err());

    // 憑證換了就拒絕，即使勾了接受自簽
    fs::write(dir.join(".tailremote-client/pins.json"), pins.replace(fingerprint, &"0".repeat(64))).unwrap();
    assert_eq!(Remote::new(dialer, url, true).login(PASSWORD).await, Err(Error::Certificate));

    drop(host.stdin.take());
    host.wait().unwrap();
    let _ = fs::remove_dir_all(dir);
}
