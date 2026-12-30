#requires -Version 7
# 本機打包到 dist/release-<版本>/。需要 VS 2022 C++、CMake、tauri-cli、Docker、Git for Windows。
# 版本取自 src-tauri/tauri.conf.json；不改版本、不發布。
[CmdletBinding()]
param(
    [string]$OutDir,
    [string]$HostVersion = '2.5.1'   # 內嵌引擎走官方協定版本，與 build-windows.bat 一致
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot -Parent
$version = (Get-Content "$root/src-tauri/tauri.conf.json" -Raw | ConvertFrom-Json).version
if (!$OutDir) { $OutDir = "$root/dist/release-$version" }
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
if (Test-Path $OutDir) { throw "輸出目錄已存在，不覆蓋：$OutDir" }

$cache = Join-Path $env:LOCALAPPDATA 'TailRemoteBuild'
$stage = Join-Path ([IO.Path]::GetTempPath()) "trpkg-$([guid]::NewGuid().ToString('N'))"
$out = New-Item -ItemType Directory "$stage/out"
# 用 status 不用 diff：只差 CRLF 的假改動，diff 不會列出檔名。
function Get-TauriModified { @(git -C $root status --porcelain -- src-tauri) -match '^ M ' -replace '^ M ' }
$dirtyBefore = @(Get-TauriModified)
$oldEnv = @{ PATH = $env:PATH; RUSTUP_TOOLCHAIN = $env:RUSTUP_TOOLCHAIN; TRC_ENGINE_BUILD = $env:TRC_ENGINE_BUILD }
Push-Location $root
try {
    # 客戶端連結這裡的靜態庫，不先重建會裝到舊引擎。
    & "$root/host/windows/build.ps1" -Version $HostVersion -Embed | Out-Host

    $env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
    $env:TRC_ENGINE_BUILD = "$cache/build-x64-embed"
    cargo build --release --locked --ignore-rust-version -p trc-cli
    Set-Location "$root/src-tauri"
    cargo tauri build --bundles nsis --config tauri.bundle.conf.json --features engine -- --ignore-rust-version
    Set-Location $root
    $exe = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes("$root/target/release/TailRemoteClient.exe"))
    if (!$exe.Contains('None of the selected network adapters')) { throw 'TailRemoteClient.exe 連到的是舊引擎' }
    Copy-Item "$root/target/release/bundle/nsis/TailRemote Client_${version}_x64-setup.exe" "$out/TailRemoteClient-$version-windows-x64-setup.exe"

    # Linux 受控端。build.sh 會回寫 crates/agent/Cargo.lock，打包不該留下改動，事後還原。
    $git = Split-Path (Split-Path (Get-Command git).Source)
    $lock = [IO.File]::ReadAllBytes("$root/crates/agent/Cargo.lock")
    try { & "$git/bin/sh.exe" crates/agent/build.sh }
    finally { [IO.File]::WriteAllBytes("$root/crates/agent/Cargo.lock", $lock) }
    $name = "tailremoted-$version"
    $tar = New-Item -ItemType Directory "$stage/tar/$name"
    $linux = "$root/dist/tailremoted-linux"
    Copy-Item "$linux/install.sh", "$linux/install-screen.sh", "$linux/README.md", "$linux/tailremoted-x86_64", "$linux/tailremoted-aarch64", "$root/LICENSE" $tar
    Copy-Item "$linux/host" $tar -Recurse
    # 工作目錄裡被編輯器存成 CRLF 的 .sh 在 Linux 上跑不動
    foreach ($f in Get-ChildItem $tar -Recurse -Filter *.sh) {
        [IO.File]::WriteAllText($f.FullName, [IO.File]::ReadAllText($f.FullName).Replace("`r`n", "`n"))
    }
    # Windows 沒有執行位元，用 GNU tar 的 --mode 補上。
    $env:PATH = "$git/usr/bin;$env:PATH"
    & "$git/usr/bin/tar.exe" --force-local --mode=755 -C "$stage/tar" -czf "$out/$name-linux.tar.gz" $name

    $sums = Get-ChildItem $out | Sort-Object Name | ForEach-Object { "$((Get-FileHash $_).Hash.ToLower()) *$($_.Name)" }
    [IO.File]::WriteAllText("$out/SHA256SUMS", ($sums -join "`n") + "`n")
    New-Item -ItemType Directory -Force (Split-Path $OutDir) | Out-Null
    Move-Item $out $OutDir
    Get-ChildItem $OutDir | Format-Table Name, Length | Out-Host
    Get-Content "$OutDir/SHA256SUMS"
} finally {
    Pop-Location
    foreach ($k in $oldEnv.Keys) { [Environment]::SetEnvironmentVariable($k, $oldEnv[$k]) }
    Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
    # Tauri 建置會把檔案改成只差 CRLF；只還原本次才變髒、且內容沒有差異的檔案。
    foreach ($f in @(Get-TauriModified)) {
        if ($f -notin $dirtyBefore -and !(git -C $root diff --ignore-cr-at-eol -- $f)) { git -C $root checkout -q -- $f }
    }
}
