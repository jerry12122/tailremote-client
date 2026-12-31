fn main() {
    // 列出指令後，Tauri 會預設全部拒絕，只有 capabilities/ 裡放行的兩個自家畫面能呼叫。
    let commands = tauri_build::AppManifest::new().commands(&[
        "snapshot",
        "refresh",
        "add_host",
        "remove_host",
        "rename_host",
        "set_prefs",
        "set_credential",
        "clear_credential",
        "open_host",
        "host_menu",
        "place_host",
        "tabs",
        "set_inset",
        "select_tab",
        "close_host",
        "cover",
        "shell_focus",
        "show_transfers",
        "transfer_summary",
        "transfers",
        "send_files",
        "pick_files",
        "cancel_transfer",
        "retry_transfer",
        "clear_transfers",
        "reveal_transfer",
        "open_accessibility_settings",
        "tool_list",
        "tool_mkdir",
        "local_list",
        "tool_upload",
        "tool_download",
        "term_open",
        "term_read",
        "term_write",
        "term_resize",
        "term_close",
        "tool_fingerprint",
        "machine_status",
        "machine_enable",
        "machine_apply",
        "machine_disconnect",
        "password_answer",
        "check_update",
        "open_releases",
        "install_update",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands)).expect("tauri build");
    embed_loader();
    link_engine();
}

/// GNU 版要把 WebView2Loader.dll 包進 exe（見 src/loader.rs）。DLL 來自 webview2-com-sys 套件。
fn embed_loader() {
    use std::{env, fs, path::PathBuf};
    let var = |name| env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" || var("CARGO_CFG_TARGET_ENV") != "gnu" {
        return;
    }
    let arch = match var("CARGO_CFG_TARGET_ARCH").as_str() {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => "x86",
    };
    let out = PathBuf::from(var("OUT_DIR"));
    let found = out.ancestors().filter(|dir| dir.file_name().is_some_and(|n| n == "build")).find_map(|build| find(build, arch, 0));
    let dll = found.expect("找不到 webview2-com-sys 附的 WebView2Loader.dll");
    fs::copy(&dll, out.join("WebView2Loader.dll")).expect("無法複製 WebView2Loader.dll");
    println!("cargo:rerun-if-changed=build.rs");

    fn find(dir: &std::path::Path, arch: &str, depth: u8) -> Option<PathBuf> {
        let dll = dir.join("out").join(arch).join("WebView2Loader.dll");
        if dll.is_file() {
            return Some(dll);
        }
        if depth == 2 {
            return None;
        }
        fs::read_dir(dir).ok()?.flatten().filter(|e| e.path().is_dir()).find_map(|e| find(&e.path(), arch, depth + 1))
    }
}

/// 連結 CMake 編好的 C++ 核心。函式庫位置可以用 TRC_ENGINE_BUILD 改。
fn link_engine() {
    use std::{env, path::PathBuf};
    println!("cargo:rerun-if-env-changed=TRC_ENGINE_BUILD");
    if env::var_os("CARGO_FEATURE_ENGINE").is_none() || env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let build = env::var_os("TRC_ENGINE_BUILD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join("TailRemoteBuild").join("build-x64-embed"));
    let mbedtls = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir")).join("../host/tailrtc/.deps/mbedtls-min/lib");
    for dir in [build.join("Release"), build.join("tailrtc/Release"), mbedtls] {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    println!("cargo:rerun-if-changed={}", build.join("Release/host.lib").display());
    for lib in ["host", "rtc", "media", "tailrtc", "mbedtls", "mbedx509", "mbedcrypto"] {
        println!("cargo:rustc-link-lib=static:-bundle={lib}");
    }
    for lib in [
        "advapi32", "uuid", "uiautomationcore", "d3d11", "d3dcompiler", "dxgi", "shcore", "windowsapp", "mfplat", "mfuuid", "ole32",
        "oleaut32", "winmm", "ws2_32", "iphlpapi", "avrt", "winhttp", "wtsapi32", "wintrust", "version", "setupapi", "cfgmgr32",
        "newdev", "windowscodecs", "powrprof", "userenv", "bcrypt", "crypt32", "secur32", "dnsapi", "user32", "gdi32", "shell32",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
