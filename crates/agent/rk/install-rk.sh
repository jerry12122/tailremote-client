#!/bin/sh
# RK3588 的完整安裝：受控端 + 畫面。用法：sudo ./rk/install-rk.sh <帳號> [serve 的其他參數]
# 面板不是 1440x2560 直屏時：sudo RK_REMOTE_SIZE="1920 1080" RK_REMOTE_ROTATE=0 ./rk/install-rk.sh <帳號>
# 需要先備好：MediaMTX、ffmpeg、g++，以及 libdrm、librga、librockchip-mpp 的開發套件
set -eu
[ "$(id -u)" = 0 ] || { echo "請用 sudo 執行" >&2; exit 1; }
user=${1:?請指定執行身分：sudo ./rk/install-rk.sh <帳號>}
shift
here=$(cd "$(dirname "$0")" && pwd)

mediamtx=${MEDIAMTX:-$(command -v mediamtx || echo /opt/rk-remote/mediamtx)}
[ -x "$mediamtx" ] || { echo "找不到 MediaMTX，請放到 /opt/rk-remote/mediamtx 或用 MEDIAMTX= 指定" >&2; exit 1; }
for tool in g++ ffmpeg; do command -v "$tool" >/dev/null || { echo "缺少 $tool" >&2; exit 1; }; done

# root 會執行這裡的東西，整個目錄和裡面的執行檔都要歸 root
install -d -m 755 -o root -g root /opt/rk-remote
install -m 755 -o root -g root "$mediamtx" /opt/rk-remote/mediamtx.new
mv -f /opt/rk-remote/mediamtx.new /opt/rk-remote/mediamtx
g++ -std=gnu++20 -O2 -Wall -pthread -x c++ "$here/rk_vsync_enc.c" -o /opt/rk-remote/rk_vsync_enc \
    -I/usr/include/drm -I/usr/include/libdrm -I/usr/include/rga -I/usr/include/rockchip -ldrm -lrga -lrockchip_mpp
install -m 755 "$here/publish.sh" /opt/rk-remote/publish.sh
install -m 644 "$here/mediamtx.yml" /opt/rk-remote/mediamtx.yml

echo uinput >/etc/modules-load.d/tailremoted.conf
modprobe uinput
# 專用群組：加進 input 的話，遠端 shell 就讀得到實體鍵盤
groupadd -f -r tailremoted-uinput
echo 'KERNEL=="uinput", GROUP="tailremoted-uinput", MODE="0660"' >/etc/udev/rules.d/70-tailremoted-uinput.rules
udevadm control --reload
udevadm trigger --name-match=uinput

# 擷取畫面要 root；群組給受控端，控制用的 socket 它才寫得進去
cat >/etc/systemd/system/tailremoted-video.service <<UNIT
[Unit]
Description=TailRemote 受控端的影像服務
After=graphical.target

[Service]
Group=$(id -gn "$user")
Environment="RK_REMOTE_SIZE=${RK_REMOTE_SIZE:-1440 2560}"
Environment=RK_REMOTE_ROTATE=${RK_REMOTE_ROTATE:-270}
ExecStart=/opt/rk-remote/mediamtx /opt/rk-remote/mediamtx.yml
PrivateTmp=yes
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
UNIT
install -d /etc/systemd/system/tailremoted.service.d
printf '[Service]\nSupplementaryGroups=tailremoted-uinput\n' >/etc/systemd/system/tailremoted.service.d/rk.conf

"$here/../install.sh" "$user" -- --screen rk "$@"
systemctl enable --now tailremoted-video
systemctl restart tailremoted-video
