#!/bin/sh
# 產生 .app 和 .dmg，放在 target/release/bundle/；指令列是 target/release/trc
set -eu
cd "$(dirname "$0")"
command -v cargo >/dev/null || { echo "請先從 https://rustup.rs 安裝 Rust"; exit 1; }
cargo test --locked -p trc-core -p trc-net -p trc-cli
cargo build --release --locked -p trc-cli
cargo tauri --version >/dev/null 2>&1 || cargo install tauri-cli --version "^2" --locked
cd src-tauri
cargo tauri build --bundles app,dmg
open ../target/release/bundle/macos
