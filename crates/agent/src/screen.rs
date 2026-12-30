//! RK3588 的畫面：影像由 MediaMTX + rk_vsync_enc 出（見 rk/），這裡做認證後的
//! WHEP 轉送、uinput 鍵鼠，和依封包遺失調整位元率。
use crate::{fail, Shared};
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderMap, Method, StatusCode, Uri},
    response::IntoResponse,
};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt, unix::net::UnixDatagram},
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const VIEWER: &str = include_str!("../rk/viewer.html");
pub const LOGIN: &str = "<h3>TailRemote</h3><form><input type=password name=p placeholder=密碼 autofocus> <button>登入</button></form><p id=m></p>\
<script>document.forms[0].onsubmit=async e=>{e.preventDefault();const r=await fetch('/api/auth',{method:'POST',headers:{'Content-Type':'application/json'},\
body:JSON.stringify({token:e.target.p.value})});if(r.ok)location.reload();else m.textContent=r.status==429?'錯太多次，稍後再試':'密碼不對'}</script>";

const UI_SET_EVBIT: u64 = 0x4004_5564;
const UI_SET_KEYBIT: u64 = 0x4004_5565;
const UI_SET_RELBIT: u64 = 0x4004_5566;
const UI_SET_ABSBIT: u64 = 0x4004_5567;
const UI_SET_PROPBIT: u64 = 0x4004_556e;
const UI_DEV_CREATE: u64 = 0x5501;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const BTN_TOUCH: u16 = 0x14a;
const REL_WHEEL: u16 = 8;
const ABS_MAX: i32 = 32767;

/// 瀏覽器的 `KeyboardEvent.code` 對 Linux 鍵碼
const KEYS: &[(&str, u16)] = &[
    ("Escape", 1), ("Digit1", 2), ("Digit2", 3), ("Digit3", 4), ("Digit4", 5), ("Digit5", 6), ("Digit6", 7),
    ("Digit7", 8), ("Digit8", 9), ("Digit9", 10), ("Digit0", 11), ("Minus", 12), ("Equal", 13), ("Backspace", 14),
    ("Tab", 15), ("KeyQ", 16), ("KeyW", 17), ("KeyE", 18), ("KeyR", 19), ("KeyT", 20), ("KeyY", 21), ("KeyU", 22),
    ("KeyI", 23), ("KeyO", 24), ("KeyP", 25), ("BracketLeft", 26), ("BracketRight", 27), ("Enter", 28),
    ("ControlLeft", 29), ("KeyA", 30), ("KeyS", 31), ("KeyD", 32), ("KeyF", 33), ("KeyG", 34), ("KeyH", 35),
    ("KeyJ", 36), ("KeyK", 37), ("KeyL", 38), ("Semicolon", 39), ("Quote", 40), ("Backquote", 41),
    ("ShiftLeft", 42), ("Backslash", 43), ("KeyZ", 44), ("KeyX", 45), ("KeyC", 46), ("KeyV", 47), ("KeyB", 48),
    ("KeyN", 49), ("KeyM", 50), ("Comma", 51), ("Period", 52), ("Slash", 53), ("ShiftRight", 54),
    ("NumpadMultiply", 55), ("AltLeft", 56), ("Space", 57), ("CapsLock", 58), ("F1", 59), ("F2", 60), ("F3", 61),
    ("F4", 62), ("F5", 63), ("F6", 64), ("F7", 65), ("F8", 66), ("F9", 67), ("F10", 68), ("NumLock", 69),
    ("ScrollLock", 70), ("Numpad7", 71), ("Numpad8", 72), ("Numpad9", 73), ("NumpadSubtract", 74), ("Numpad4", 75),
    ("Numpad5", 76), ("Numpad6", 77), ("NumpadAdd", 78), ("Numpad1", 79), ("Numpad2", 80), ("Numpad3", 81),
    ("Numpad0", 82), ("NumpadDecimal", 83), ("F11", 87), ("F12", 88), ("NumpadEnter", 96), ("ControlRight", 97),
    ("NumpadDivide", 98), ("PrintScreen", 99), ("AltRight", 100), ("Home", 102), ("ArrowUp", 103), ("PageUp", 104),
    ("ArrowLeft", 105), ("ArrowRight", 106), ("End", 107), ("ArrowDown", 108), ("PageDown", 109), ("Insert", 110),
    ("Delete", 111), ("MetaLeft", 125), ("MetaRight", 126), ("ContextMenu", 127),
];

fn keycode(name: &str) -> Option<u16> {
    KEYS.iter().find(|(k, _)| *k == name).map(|(_, code)| *code)
}

/// 一個虛擬輸入裝置。關掉檔案時核心會自動移除。
struct Device(File);

impl Device {
    fn create(name: &str, product: u16, bits: &[(u64, u16)], absolute: bool) -> io::Result<Self> {
        let file = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open("/dev/uinput")?;
        let ioctl = |request: u64, value: u16| {
            let done = unsafe { libc::ioctl(file.as_raw_fd(), request as _, libc::c_int::from(value)) };
            if done < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        };
        for (request, value) in bits {
            ioctl(*request, *value)?;
        }
        // struct uinput_user_dev：名稱、id、ff_effects_max，接著四組 64 個 i32
        let mut setup = vec![0u8; 80 + 8 + 4 + 64 * 4 * 4];
        setup[..name.len()].copy_from_slice(name.as_bytes());
        for (i, v) in [3u16, 0x1234, product, 1].iter().enumerate() {
            setup[80 + i * 2..82 + i * 2].copy_from_slice(&v.to_ne_bytes());
        }
        if absolute {
            for axis in 0..2 {
                setup[92 + axis * 4..96 + axis * 4].copy_from_slice(&ABS_MAX.to_ne_bytes());
            }
        }
        (&file).write_all(&setup)?;
        ioctl(UI_DEV_CREATE, 0)?;
        Ok(Self(file))
    }

    fn emit(&self, events: &[(u16, u16, i32)]) {
        for &(kind, code, value) in events.iter().chain(&[(EV_SYN, 0, 0)]) {
            let event = libc::input_event { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, type_: kind, code, value };
            let bytes = unsafe {
                std::slice::from_raw_parts((&raw const event).cast::<u8>(), size_of::<libc::input_event>())
            };
            let _ = (&self.0).write_all(bytes);
        }
    }
}

/// 0..1 的畫面座標轉成絕對軸
fn axis(v: &Value) -> i32 {
    (v.as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * f64::from(ABS_MAX)).round() as i32
}

pub struct Screen {
    touch: Device,
    mouse: Device,
    keyboard: Device,
    control: UnixDatagram,
    /// 這一秒觀看端回報的最大遺失率
    loss: Mutex<Option<f64>>,
    idr: Mutex<Option<Instant>>,
}

impl Screen {
    pub fn open() -> io::Result<Self> {
        let touch = Device::create(
            "rk-remote-touch",
            0x5678,
            &[(UI_SET_EVBIT, EV_KEY), (UI_SET_EVBIT, EV_ABS), (UI_SET_KEYBIT, BTN_TOUCH), (UI_SET_ABSBIT, 0), (UI_SET_ABSBIT, 1), (UI_SET_PROPBIT, 1)],
            true,
        )?;
        let mouse = Device::create(
            "rk-remote-mouse",
            0x567a,
            &[(UI_SET_EVBIT, EV_KEY), (UI_SET_EVBIT, EV_REL), (UI_SET_KEYBIT, BTN_LEFT), (UI_SET_KEYBIT, BTN_RIGHT),
              (UI_SET_KEYBIT, BTN_MIDDLE), (UI_SET_RELBIT, 0), (UI_SET_RELBIT, 1), (UI_SET_RELBIT, REL_WHEEL)],
            false,
        )?;
        let mut bits = vec![(UI_SET_EVBIT, EV_KEY)];
        bits.extend(KEYS.iter().map(|(_, code)| (UI_SET_KEYBIT, *code)));
        let keyboard = Device::create("rk-remote-keyboard", 0x5679, &bits, false)?;
        let control = UnixDatagram::unbound()?;
        control.set_nonblocking(true)?;
        Ok(Self { touch, mouse, keyboard, control, loss: Mutex::default(), idr: Mutex::default() })
    }

    /// 0 是要求關鍵影格，15..100 是位元率百分比。影像沒在跑時送不到，沒關係。
    fn encoder(&self, command: u8) {
        let path = std::env::var("RK_REMOTE_CONTROL").unwrap_or_else(|_| "/run/rk-remote.sock".into());
        let _ = self.control.send_to(&[command], path);
    }

    fn key(&self, code: u16, down: bool) {
        self.keyboard.emit(&[(EV_KEY, code, down.into())]);
    }

    /// 左鍵當觸控（絕對座標），右鍵和中鍵走滑鼠裝置。
    fn button(&self, button: i64, down: bool, msg: &Value) {
        if button == 0 {
            let (x, y) = (axis(&msg["x"]), axis(&msg["y"]));
            self.touch.emit(&[(EV_ABS, 0, x), (EV_ABS, 1, y), (EV_KEY, BTN_TOUCH, down.into())]);
        } else {
            let code = if button == 1 { BTN_MIDDLE } else { BTN_RIGHT };
            self.mouse.emit(&[(EV_KEY, code, down.into())]);
        }
    }
}

/// 遺失多就降到三分之二，連續幾秒都乾淨才慢慢加回去。
fn adjust(rate: u8, good: u8, loss: f64) -> (u8, u8) {
    if loss >= 0.04 {
        ((u16::from(rate) * 2 / 3).max(15) as u8, 0)
    } else if loss > 0.005 {
        (rate, 0)
    } else if good >= 4 {
        ((rate + 10).min(100), 0)
    } else {
        (rate, good + 1)
    }
}

pub async fn adapt(app: Shared) {
    let Some(screen) = &app.screen else { return };
    let (mut rate, mut good, mut silent) = (100u8, 0u8, 0u8);
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        match screen.loss.lock().unwrap().take() {
            Some(loss) => {
                (rate, good) = adjust(rate, good, loss);
                silent = 0;
            }
            None => {
                silent = silent.saturating_add(1);
                if silent >= 5 {
                    (rate, good) = (100, 0);
                }
            }
        }
        screen.encoder(rate);
    }
}

pub async fn input(State(app): State<Shared>, upgrade: WebSocketUpgrade) -> crate::Reply {
    if app.screen.is_none() {
        return fail(StatusCode::NOT_FOUND, "No screen on this computer.");
    }
    upgrade.max_message_size(4096).on_upgrade(move |socket| control(app, socket))
}

async fn control(app: Shared, mut socket: WebSocket) {
    let Some(screen) = &app.screen else { return };
    // 斷線時要放開還按著的鍵
    let (mut keys, mut buttons) = (HashSet::new(), HashSet::new());
    let mut last_report = None::<Instant>;
    let mut last = Value::Null;
    while let Some(Ok(message)) = socket.recv().await {
        let Message::Text(text) = message else { continue };
        let Ok(msg) = serde_json::from_str::<Value>(&text) else { continue };
        let code = || msg["c"].as_str().and_then(keycode);
        match msg["t"].as_str().unwrap_or_default() {
            "idr" => {
                let mut at = screen.idr.lock().unwrap();
                if at.is_none_or(|at| at.elapsed() >= Duration::from_millis(500)) {
                    screen.encoder(0);
                    *at = Some(Instant::now());
                }
            }
            "quality" => {
                let (Some(received), Some(lost)) = (msg["received"].as_u64(), msg["lost"].as_u64()) else { continue };
                if received > 1_000_000 || lost > 1_000_000 || last_report.is_some_and(|at| at.elapsed() < Duration::from_millis(500)) {
                    continue;
                }
                last_report = Some(Instant::now());
                let total = received + lost;
                // 閒置的桌面封包很少，掉一個不算
                let loss = if total >= 20 { lost as f64 / total as f64 } else if lost >= 3 || total == 0 { 0.04 } else { 0.01 };
                let mut worst = screen.loss.lock().unwrap();
                *worst = Some(worst.map_or(loss, |w| w.max(loss)));
            }
            "m" if buttons.contains(&0) => {
                screen.touch.emit(&[(EV_ABS, 0, axis(&msg["x"])), (EV_ABS, 1, axis(&msg["y"]))]);
                last = msg;
            }
            kind @ ("d" | "u") => {
                let (button, down) = (msg["b"].as_i64().unwrap_or(0), kind == "d");
                screen.button(button, down, &msg);
                if down {
                    buttons.insert(button);
                } else {
                    buttons.remove(&button);
                }
                last = msg;
            }
            "w" => {
                let delta = msg["dy"].as_i64().unwrap_or(0).clamp(-10, 10) as i32;
                if delta != 0 {
                    screen.mouse.emit(&[(EV_REL, REL_WHEEL, delta)]);
                }
            }
            "k" => {
                if let Some(code) = code() {
                    let down = msg["d"].as_bool().unwrap_or(false);
                    screen.key(code, down);
                    if down {
                        keys.insert(code);
                    } else {
                        keys.remove(&code);
                    }
                }
            }
            "tapkey" => {
                if let Some(code) = code() {
                    screen.key(code, true);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    screen.key(code, false);
                }
            }
            _ => {}
        }
    }
    keys.into_iter().for_each(|code| screen.key(code, false));
    buttons.into_iter().for_each(|button| screen.button(button, false, &last));
}

/// 把 WHEP 信令轉給只聽本機的 MediaMTX。用 HTTP/1.0，回應就不會分塊。
pub async fn whep(State(app): State<Shared>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Result<crate::Reply, crate::Reply> {
    if app.screen.is_none() {
        return Err(fail(StatusCode::NOT_FOUND, "No screen on this computer."));
    }
    let upstream = std::env::var("RK_REMOTE_WHEP").unwrap_or_else(|_| "127.0.0.1:8889".into());
    let suffix = uri.path().strip_prefix("/whep").unwrap_or_default();
    let mut head = format!("{method} /screen/whep{suffix} HTTP/1.0\r\nHost: {upstream}\r\nContent-Length: {}\r\n", body.len());
    for name in [header::CONTENT_TYPE, header::IF_MATCH, header::ACCEPT] {
        if let Some(value) = headers.get(&name).and_then(|v| v.to_str().ok()) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str("\r\n");
    let exchange = async {
        let mut stream = tokio::net::TcpStream::connect(&upstream).await?;
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&body).await?;
        let mut raw = Vec::new();
        stream.take(1024 * 1024).read_to_end(&mut raw).await?;
        io::Result::Ok(raw)
    };
    let raw = tokio::time::timeout(Duration::from_secs(15), exchange).await;
    let bad = || fail(StatusCode::BAD_GATEWAY, "The video service is not running.");
    let raw = raw.map_err(|_| bad())?.map_err(|_| bad())?;
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(bad)?;
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let status = head.split(' ').nth(1).and_then(|s| s.parse::<u16>().ok()).and_then(|s| StatusCode::from_u16(s).ok()).ok_or_else(bad)?;
    let mut reply = (status, raw[end + 4..].to_vec()).into_response();
    reply.headers_mut().remove(header::CONTENT_TYPE);
    for (name, value) in head.lines().skip(1).filter_map(|l| l.split_once(':')) {
        let name = match name.to_ascii_lowercase().as_str() {
            "content-type" => header::CONTENT_TYPE,
            "location" => header::LOCATION,
            "etag" => header::ETAG,
            "link" => header::LINK,
            _ => continue,
        };
        if let Ok(value) = value.trim().replace("/screen/whep", "/whep").parse() {
            reply.headers_mut().append(name, value);
        }
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrate_backs_off_and_recovers() {
        let (mut rate, mut good) = (15, 0);
        for _ in 0..5 {
            (rate, good) = adjust(rate, good, 0.0);
        }
        assert_eq!((rate, adjust(15, 0, 0.1)), (25, (15, 0)));
        assert_eq!(adjust(100, good, 0.5), (66, 0));
        assert_eq!((keycode("KeyA"), keycode("nope")), (Some(30), None));
    }
}
