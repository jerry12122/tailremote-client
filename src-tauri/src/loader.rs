//! 讓程式只有一個 exe。
//!
//! MSVC 版會把 WebView2 載入器靜態連結進來；GNU 版只能用微軟的 WebView2Loader.dll。
//! 這裡把那個 DLL 包在 exe 裡，第一次用到時寫進程式自己的資料夾再載入，不從 exe 旁邊找，
//! 所以別人放在「下載」資料夾裡的同名 DLL 不會被載入。
use std::{ffi::c_void, fs, io, path::PathBuf, sync::OnceLock};
use windows::{
    core::{s, HRESULT, HSTRING, PCSTR},
    Win32::{
        Foundation::{HMODULE, E_FAIL},
        System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    },
};

const DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/WebView2Loader.dll"));

static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

fn library() -> Option<HMODULE> {
    static LIB: OnceLock<Option<usize>> = OnceLock::new();
    let handle = (*LIB.get_or_init(|| {
        let path = unpack().ok()?;
        let lib = unsafe { LoadLibraryExW(&HSTRING::from(path.as_path()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
        Some(lib.0 as usize)
    }))?;
    Some(HMODULE(handle as *mut c_void))
}

/// 內容和包進來的一樣才沿用，不然重寫一份。
fn unpack() -> io::Result<PathBuf> {
    let dir = DIR.get().ok_or(io::ErrorKind::NotFound)?;
    let path = dir.join("WebView2Loader.dll");
    if fs::read(&path).is_ok_and(|found| found == DLL) {
        return Ok(path);
    }
    fs::create_dir_all(dir)?;
    let temp = dir.join(format!("WebView2Loader.{}.tmp", std::process::id()));
    fs::write(&temp, DLL)?;
    fs::rename(&temp, &path)?;
    Ok(path)
}

fn find(name: PCSTR) -> Option<unsafe extern "system" fn() -> isize> {
    unsafe { GetProcAddress(library()?, name) }
}

// 下面兩個函式和 WebView2Loader.dll 匯出的同名，連結時會取代匯入，webview2-com 不用改。

type Create = unsafe extern "system" fn(*const u16, *const u16, *mut c_void, *mut c_void) -> HRESULT;
type Version = unsafe extern "system" fn(*const u16, *mut *mut u16) -> HRESULT;

#[no_mangle]
unsafe extern "system" fn CreateCoreWebView2EnvironmentWithOptions(
    browser: *const u16,
    data: *const u16,
    options: *mut c_void,
    done: *mut c_void,
) -> HRESULT {
    match find(s!("CreateCoreWebView2EnvironmentWithOptions")) {
        Some(f) => std::mem::transmute::<_, Create>(f)(browser, data, options, done),
        None => E_FAIL,
    }
}

#[no_mangle]
unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionString(browser: *const u16, version: *mut *mut u16) -> HRESULT {
    match find(s!("GetAvailableCoreWebView2BrowserVersionString")) {
        Some(f) => std::mem::transmute::<_, Version>(f)(browser, version),
        None => E_FAIL,
    }
}

#[no_mangle]
static __imp_CreateCoreWebView2EnvironmentWithOptions: Create = CreateCoreWebView2EnvironmentWithOptions;
#[no_mangle]
static __imp_GetAvailableCoreWebView2BrowserVersionString: Version = GetAvailableCoreWebView2BrowserVersionString;
