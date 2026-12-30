@echo off
rem Usage: build-windows.bat            -> TailRemoteClient.exe and trc.exe in dist\
rem        build-windows.bat installer  -> builds one installer that includes the host (needs CMake, Python)
setlocal
cd /d "%~dp0"
where cargo >nul 2>nul || (
  echo Rust not found. Install it from https://rustup.rs and choose the MSVC toolchain.
  goto fail
)
echo [1/3] Running tests...
cargo test --locked -p trc-core -p trc-net -p trc-cli || goto fail
echo [2/3] Building the programs...
cargo build --release --locked -p tailremote-client -p trc-cli || goto fail
if not exist dist mkdir dist
copy /y "target\release\tailremote-client.exe" "dist\TailRemoteClient.exe" >nul || goto fail
copy /y "target\release\trc.exe" dist\ >nul || goto fail
if /i not "%~1"=="installer" goto done
echo [3/3] Building the installer (remote control host included)...
powershell -NoProfile -ExecutionPolicy Bypass -File host\windows\release.ps1 -Version 2.5.1 -OutputDir "%~dp0target\host" || goto fail
powershell -NoProfile -Command "Remove-Item -Recurse -Force target\host\TailRemote -ErrorAction SilentlyContinue; Expand-Archive -Force target\host\TailRemote-2.5.1-windows-x64.zip target\host" || goto fail
cargo tauri --version >nul 2>nul || cargo install tauri-cli --version "^2" --locked || goto fail
pushd src-tauri
cargo tauri build --bundles nsis --config tauri.bundle.conf.json || (popd & goto fail)
popd
copy /y "target\release\bundle\nsis\*.exe" dist\ >nul || goto fail
:done
echo.
echo Done. Output is in the dist folder.
pause
exit /b 0
:fail
echo.
echo Build failed. See the messages above.
pause
exit /b 1
