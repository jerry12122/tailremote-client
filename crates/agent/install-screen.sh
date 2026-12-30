#!/bin/sh
# 受控端 + 遠端畫面的安裝。用法：sudo ./install-screen.sh <帳號> [serve 的其他參數]
# 在這台機器上編譯畫面主機（DRM + uinput）。解除用 sudo ./install.sh --uninstall
set -eu
[ "$(id -u)" = 0 ] || { echo "請用 sudo 執行" >&2; exit 1; }
user=${1:?請指定執行身分：sudo ./install-screen.sh <帳號>}
shift
id "$user" >/dev/null
here=$(cd "$(dirname "$0")" && pwd)
src=$here/host

if command -v apt-get >/dev/null; then
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends gcc libc6-dev cmake ninja-build pkg-config \
        libssl-dev libdrm-dev libwayland-dev libpam0g-dev libpipewire-0.3-dev libx264-dev wl-clipboard >/dev/null
else
    echo "不是 apt 系統，請先自行裝好 gcc、cmake、ninja，以及 openssl / libdrm / wayland / pam / pipewire / x264 的開發套件"
fi

mpp=OFF
[ ! -f /usr/include/rockchip/rk_mpi.h ] || [ ! -f /usr/include/rga/im2d.h ] || mpp=ON
build=$(mktemp -d)
trap 'rm -rf "$build"' EXIT
echo "編譯畫面主機（Rockchip 硬體編碼：$mpp）…"
cmake -S "$src/linux/kms" -B "$build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DTAILREMOTE_MPP=$mpp >/dev/null
cmake --build "$build"

sh "$here/install.sh" "$user" -- --screen "$@"

# 以下的東西 root 會執行，全部歸 root
rm -rf /opt/tailremote-kms
install -d -m 755 /opt/tailremote-kms
install -m 755 "$build/tailremote" "$src/linux/tailremote-session.sh" /opt/tailremote-kms/
cp -r "$src/web" "$src/LICENSE" "$src/THIRD_PARTY_LICENSES.md" /opt/tailremote-kms/

echo uinput >/etc/modules-load.d/tailremote-screen.conf
modprobe uinput 2>/dev/null || [ -e /dev/uinput ] || echo "警告：這個核心沒有 uinput，遠端鍵鼠不會動" >&2

# 舊版 MediaMTX 的畫面服務
if [ -f /etc/systemd/system/tailremoted-video.service ]; then
    systemctl disable --now tailremoted-video
    rm -rf /etc/systemd/system/tailremoted-video.service /etc/systemd/system/tailremoted.service.d/rk.conf \
        /etc/udev/rules.d/70-tailremoted-uinput.rules /etc/modules-load.d/tailremoted.conf /opt/rk-remote
fi

# 套件附的使用者服務會自己開主機搶 7442，改由下面的服務統一啟動
systemctl --global mask tailremote-host.service
for u in $(loginctl list-users --no-legend 2>/dev/null | awk '{print $2}'); do
    systemctl --user -M "$u@" stop tailremote-host.service 2>/dev/null || true
done

# 設定檔放 /etc/default：/etc/tailremoted 歸 <帳號>，不能讓它決定 root 服務的環境變數
cat >/etc/systemd/system/tailremote-screen.service <<UNIT
[Unit]
Description=TailRemote 畫面主機
After=systemd-logind.service

[Service]
EnvironmentFile=-/etc/default/tailremote-screen
ExecStart=/bin/sh /opt/tailremote-kms/tailremote-session.sh $user
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable --now tailremote-screen
systemctl restart tailremoted tailremote-screen
echo "畫面服務已啟動：journalctl -u tailremote-screen"
