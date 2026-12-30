//! Tauri 沒有包到的 WebView2 和作業系統功能。
#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use crate::state::AppState;
    use std::{
        path::{Path, PathBuf},
        sync::Arc,
        time::Instant,
    };
    use tauri::{Manager, Webview};
    use trc_core::hosts::same_origin;
    use url::Url;
    use webview2_com::{
        take_pwstr, BytesReceivedChangedEventHandler, DownloadStartingEventHandler, FocusChangedEventHandler,
        Microsoft::Web::WebView2::Win32::*, ServerCertificateErrorDetectedEventHandler, StateChangedEventHandler,
    };
    use windows::{
        core::{Interface, HSTRING, PWSTR},
        Win32::{
            Foundation::HWND,
            System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE},
            UI::{
                Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems},
                WindowsAndMessaging::{SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE},
            },
        },
    };

    /// 移到同一個視窗裡其他 WebView 的上面。
    pub fn raise(view: &Webview) {
        let _ = view.with_webview(|v| unsafe {
            let mut parent = HWND::default();
            if v.controller().ParentWindow(&mut parent).is_ok() {
                let _ = SetWindowPos(parent, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        });
    }

    /// 這個 WebView 每次拿到鍵盤焦點，都告訴攔截端。
    pub fn watch_focus(view: &Webview) {
        let (app, label) = (view.app_handle().clone(), view.label().to_owned());
        let _ = view.with_webview(move |v| unsafe {
            let handler = FocusChangedEventHandler::create(Box::new(move |_, _| {
                // 分頁可能換過視窗，所以每次都現查
                if let Some(view) = app.get_webview(&label) {
                    app.state::<AppState>().capture.focus(view.window().label(), &label);
                }
                Ok(())
            }));
            let mut token = 0;
            let _ = v.controller().add_GotFocus(&handler, &mut token);
        });
    }

    /// 把遠端傳來的下載列進傳輸視窗。存檔和右上角的下載清單仍由 WebView2 自己處理。
    pub fn watch_downloads(view: &Webview, host: String) {
        let (app, label) = (view.app_handle().clone(), view.label().to_owned());
        let _ = view.with_webview(move |v| unsafe {
            let Ok(core) = v.controller().CoreWebView2().and_then(|w| w.cast::<ICoreWebView2_4>()) else { return };
            let count = std::cell::Cell::new(0u64);
            let handler = DownloadStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let op = args.DownloadOperation()?;
                let mut path = PWSTR::null();
                args.ResultFilePath(&mut path)?;
                let path = PathBuf::from(take_pwstr(path));
                count.set(count.get() + 1);
                let key: Arc<str> = format!("{label}|{}", count.get()).into();
                app.state::<AppState>().transfers.receiving(key.to_string(), host.clone(), path);

                let (state, id) = (app.clone(), key.clone());
                let last = std::cell::Cell::new(None::<Instant>);
                let progress = BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
                    let Some(op) = op else { return Ok(()) };
                    if last.get().is_some_and(|t| t.elapsed().as_millis() < 100) {
                        return Ok(());
                    }
                    last.set(Some(Instant::now()));
                    let (mut got, mut all) = (0i64, 0i64);
                    op.BytesReceived(&mut got)?;
                    op.TotalBytesToReceive(&mut all)?;
                    state.state::<AppState>().transfers.receive_progress(&id, got.max(0) as u64, all.max(0) as u64);
                    Ok(())
                }));
                let state = app.clone();
                let finished = StateChangedEventHandler::create(Box::new(move |op, _| {
                    let Some(op) = op else { return Ok(()) };
                    let mut now = COREWEBVIEW2_DOWNLOAD_STATE::default();
                    op.State(&mut now)?;
                    if now != COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
                        // 使用者可能在另存新檔裡改了名字
                        let mut path = PWSTR::null();
                        op.ResultFilePath(&mut path)?;
                        let ok = now == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED;
                        state.state::<AppState>().transfers.received(&key, Some(take_pwstr(path).into()), ok);
                    }
                    Ok(())
                }));
                let mut token = 0;
                op.add_BytesReceivedChanged(&progress, &mut token)?;
                op.add_StateChanged(&finished, &mut token)
            }));
            let mut token = 0;
            let _ = core.add_DownloadStarting(&handler, &mut token);
        });
    }

    /// 只放行這台主機自己的網址，其他網站的憑證錯誤照樣擋下。
    pub fn accept_certificate_for(view: &Webview, home: Url) -> tauri::Result<()> {
        view.with_webview(move |v| unsafe {
            let Ok(core) = v.controller().CoreWebView2().and_then(|w| w.cast::<ICoreWebView2_14>()) else { return };
            let handler = ServerCertificateErrorDetectedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.RequestUri(&mut uri)?;
                let ours = Url::parse(&take_pwstr(uri)).is_ok_and(|u| same_origin(&u, &home));
                // 只放行和第一次記下的指紋相同的憑證
                let ours = ours && {
                    let mut pem = PWSTR::null();
                    args.ServerCertificate()?.ToPemEncoding(&mut pem)?;
                    trc_net::pins::check_pem(trc_net::authority(&home), &take_pwstr(pem))
                };
                args.SetAction(if ours {
                    COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_ALWAYS_ALLOW
                } else {
                    COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_DEFAULT
                })
            }));
            let mut token = 0;
            let _ = core.add_ServerCertificateErrorDetected(&handler, &mut token);
        })
    }

    /// 看不見的時候請 WebView2 少佔一點記憶體。
    pub fn memory_target(view: &Webview, low: bool) {
        let level = if low { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL };
        let _ = view.with_webview(move |v| unsafe {
            if let Ok(core) = v.controller().CoreWebView2().and_then(|w| w.cast::<ICoreWebView2_19>()) {
                let _ = core.SetMemoryUsageTargetLevel(level);
            }
        });
    }

    /// 在檔案總管裡選取檔案。直接呼叫系統，不經過指令列，檔名裡有什麼字元都沒關係。
    pub fn reveal_file(path: &Path) -> Result<(), String> {
        unsafe {
            let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
            let item = ILCreateFromPathW(&HSTRING::from(path));
            let shown = if item.is_null() {
                Err("找不到這個檔案，可能已經移走".to_string())
            } else {
                SHOpenFolderAndSelectItems(item, None, 0).map_err(|e| e.message())
            };
            if !item.is_null() {
                ILFree(Some(item));
            }
            if started {
                CoUninitialize();
            }
            shown
        }
    }
}

#[cfg(not(windows))]
mod other {
    use tauri::Webview;

    pub fn raise(_: &Webview) {}
    pub fn watch_focus(_: &Webview) {}
    pub fn memory_target(_: &Webview, _: bool) {}

    pub fn reveal_file(path: &std::path::Path) -> Result<(), String> {
        if !path.exists() {
            return Err("找不到這個檔案，可能已經移走".into());
        }
        std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn().map(drop).map_err(|e| e.to_string())
    }
}
#[cfg(not(windows))]
pub use other::*;
