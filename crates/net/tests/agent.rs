//! 客戶端對 `tailremoted` 的端到端測試。沒設 `TRC_AGENT_URL` 就略過。
//! 會寫入 pins.json，請把 HOME（Windows 是 USERPROFILE）指到暫存資料夾。
use std::{env, fs, sync::Arc};
use trc_net::{remote::Remote, Dialer};
use url::Url;

#[tokio::test]
async fn talks_to_the_agent() {
    let Ok(url) = env::var("TRC_AGENT_URL") else { return };
    let password = env::var("TRC_AGENT_PASSWORD").expect("TRC_AGENT_PASSWORD");
    let (dialer, url) = (Arc::new(Dialer::new().unwrap()), Url::parse(&url).unwrap());
    // 自簽憑證要先確認過指紋
    let (_, print) = dialer.peek(&url).await.unwrap();
    assert!(trc_net::pins::trust(trc_net::authority(&url), &print));
    let remote = Remote::new(dialer, url, true);

    assert!(remote.list("").await.is_err(), "沒登入不能看檔案");
    assert!(remote.login("wrong password").await.is_err());
    remote.login(&password).await.unwrap();

    let home = remote.list("").await.unwrap();
    assert_eq!(home["drives"][0], "/");
    let dir = format!("/tmp/trc-e2e-{}", std::process::id());
    remote.mkdir(&dir).await.unwrap();

    let local = env::temp_dir().join(format!("trc-agent-{}", std::process::id()));
    let data: Vec<u8> = (0..3_000_000u32).map(|i| i as u8).collect();
    fs::write(&local, &data).unwrap();
    let target = format!("{dir}/報告 &.bin");
    remote.upload(&local, &target, false, |_| {}).await.unwrap();
    assert!(remote.upload(&local, &target, false, |_| {}).await.is_err(), "同名要拒絕");
    remote.upload(&local, &target, true, |_| {}).await.unwrap();
    fs::remove_file(&local).unwrap();
    assert_eq!(remote.download(&target, &local, |_| {}).await.unwrap(), data.len() as u64);
    assert_eq!(fs::read(&local).unwrap(), data);
    fs::remove_file(&local).unwrap();
    let listed = remote.list(&dir).await.unwrap();
    assert_eq!(listed["entries"].as_array().unwrap().len(), 1, "不留暫存檔");
    assert!(remote.download("/dev/zero", &local, |_| {}).await.is_err());

    let out = remote.exec("printf hi; printf no >&2; exit 3", 10).await.unwrap();
    assert_eq!((out["exitCode"].as_i64(), out["stdout"].as_str(), out["stderr"].as_str()), (Some(3), Some("hi"), Some("no")));
    let out = remote.exec("sleep 30 & echo started", 10).await.unwrap();
    assert_eq!(out["timedOut"], false, "背景行程不能拖住回應");
    let out = remote.exec("sleep 30", 1).await.unwrap();
    assert_eq!(out["timedOut"], true);
    remote.exec(&format!("rm -rf {dir}"), 10).await.unwrap();

    let id = remote.open_terminal(80, 24).await.unwrap();
    remote.resize_terminal(&id, 100, 30).await.unwrap();
    remote.write_terminal(&id, b"stty size; exit\r").await.unwrap();
    let (mut seen, mut after) = (Vec::new(), 0);
    loop {
        let chunk = remote.read_terminal(&id, after).await.unwrap();
        after = chunk.next;
        seen.extend(chunk.data);
        if chunk.closed {
            break;
        }
    }
    assert!(String::from_utf8_lossy(&seen).contains("30 100"), "{}", String::from_utf8_lossy(&seen));
    remote.close_terminal(&id).await.unwrap();
    assert!(remote.read_terminal(&id, 0).await.is_err());

    for _ in 0..5 {
        let _ = remote.login("wrong password").await;
    }
    assert!(remote.login(&password).await.is_err(), "錯太多次要暫停");
}
