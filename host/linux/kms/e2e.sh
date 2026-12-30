#!/bin/sh
# KMS 主機 + tailremoted 的端到端測試（測試畫面，不需要顯示器）。在任何有 Docker 的機器上：
#   sh host/linux/kms/e2e.sh
# 輸出（log、截圖）放在 dist/e2e/。特權容器是為了 /dev/uinput；Docker 主機核心沒有 uinput 就驗不了輸入。
set -eu
root=$(cd "$(dirname "$0")/../../.." && pwd)
mkdir -p "$root/dist/e2e"
command -v cygpath >/dev/null && root=$(cygpath -m "$root")
export MSYS_NO_PATHCONV=1

docker build -q -t tr-e2e - <<'EOF'
FROM rust:1-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends cmake ninja-build pkg-config \
    libssl-dev libdrm-dev libwayland-dev libpam0g-dev libpipewire-0.3-dev libx264-164 \
    chromium python3-websocket
EOF

docker run --rm --init --privileged \
    -v "$root/host:/src/host:ro" -v "$root/crates/agent:/src/agent:ro" -v "$root/dist/e2e:/out" \
    -v tr-e2e-build:/build -v tailremoted-cargo:/usr/local/cargo/registry \
    tr-e2e sh -euc '
    cp -r /src/host /src/agent /tmp/
    cmake -S /tmp/host/linux/kms -B /build/host -G Ninja >/dev/null
    cmake --build /build/host >/dev/null
    CARGO_TARGET_DIR=/build/agent cargo build --release --manifest-path /tmp/agent/Cargo.toml
    cp /build/agent/release/tailremoted /build/
    exec python3 /tmp/host/linux/kms/e2e.py'
