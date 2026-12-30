//! 被控引擎：C++ 寫的核心（host/）直接連結進這個執行檔。
//! 同一個程式依啟動參數當 Windows 服務、服務啟動的主機行程，或一般的桌面程式。

extern "C" {
    fn tv_engine_service() -> i32;
    fn tv_engine_host() -> i32;
    fn tv_engine_capture();
    fn tv_engine_enable() -> i32;
    fn tv_engine_disable() -> i32;
}

/// 是引擎用的參數就在這裡做完，回傳結束代碼；不是就回傳 None，照常開介面。
pub fn run_mode() -> Option<i32> {
    // 提權啟動可能在參數後面多補空格
    let mode = std::env::args().nth(1)?;
    // SAFETY: 這幾個進入點沒有參數，也不回傳指標
    unsafe {
        match mode.trim() {
            "--service" => Some(tv_engine_service()),
            "--host" => Some(tv_engine_host()),
            "--enable" => Some(tv_engine_enable()),
            "--disable" => Some(tv_engine_disable()),
            _ => None,
        }
    }
}

/// 服務模式下，擷取畫面要靠登入使用者的行程幫忙。
pub fn start_capture_bridge() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: 只呼叫一次，這個函式到程式結束才返回
    ONCE.call_once(|| drop(std::thread::spawn(|| unsafe { tv_engine_capture() })));
}
