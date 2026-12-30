#!/bin/sh
# 在 Docker 裡跑測試並建出 x86_64 和 aarch64 的靜態執行檔，輸出到 dist/。
# 在 repo 根目錄執行：sh crates/agent/build.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out="$here/../../dist/tailremoted-linux"
mkdir -p "$out"
mount() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else echo "$1"; fi; }

MSYS_NO_PATHCONV=1 docker run --rm \
    -v "$(mount "$here"):/src:ro" -v "$(mount "$out"):/out" \
    -v tailremoted-target:/target -v tailremoted-cargo:/usr/local/cargo/registry \
    -e CARGO_TARGET_DIR=/target rust:1-bookworm sh -euc '
    apt-get update -qq && apt-get install -qq -y musl-tools gcc-aarch64-linux-gnu >/dev/null
    rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl >/dev/null
    cp -r /src /work && cd /work
    cargo test
    cargo build --release --target x86_64-unknown-linux-musl
    CC_aarch64_unknown_linux_musl=aarch64-linux-gnu-gcc \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
        cargo build --release --target aarch64-unknown-linux-musl
    for arch in x86_64 aarch64; do cp /target/$arch-unknown-linux-musl/release/tailremoted /out/tailremoted-$arch; done
    cp Cargo.lock /out/Cargo.lock'
cp "$out/Cargo.lock" "$here/Cargo.lock" && rm "$out/Cargo.lock"
cp "$here/install.sh" "$here/install-screen.sh" "$here/README.md" "$out/"
# 畫面主機帶原始碼，安裝時在目標機器上編譯（RK 的 MPP/RGA 只有廠商套件）
rm -rf "$out/host" "$out/rk"
mkdir "$out/host"
tar -C "$here/../../host" --exclude=.deps -cf - linux shared tailrtc web LICENSE THIRD_PARTY_LICENSES.md | tar -C "$out/host" -xf -
ls -l "$out"
