#!/bin/sh
# 安裝或更新受控端服務。用法：sudo ./install.sh [執行身分] [-- serve 的參數]
# 例：sudo ./install.sh pi -- --listen eth0
# 解除：sudo ./install.sh --uninstall
set -eu
[ "$(id -u)" = 0 ] || { echo "請用 sudo 執行" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
unit=/etc/systemd/system/tailremoted.service

if [ "${1:-}" = --uninstall ]; then
    systemctl disable --now tailremoted 2>/dev/null || true
    rm -f "$unit" /usr/local/bin/tailremoted
    # install-screen.sh 裝的東西
    screen=/etc/systemd/system/tailremote-screen.service
    if [ -f "$screen" ]; then
        systemctl disable --now tailremote-screen 2>/dev/null || true
        rm -rf "$screen" /opt/tailremote-kms /etc/modules-load.d/tailremote-screen.conf
        systemctl --global unmask tailremote-host.service
        rm -f /etc/udev/rules.d/70-tailremote-screen.rules
        udevadm control --reload 2>/dev/null || true
    fi
    systemctl daemon-reload
    echo "已解除安裝。設定和憑證留在 /etc/tailremoted"
    exit 0
fi

user=${SUDO_USER:-}
if [ $# -gt 0 ] && [ "$1" != -- ]; then user=$1; shift; fi
[ "${1:-}" = -- ] && shift
# 密碼就等於這個帳號的 shell，不預設給 root
[ -n "$user" ] || { echo "請指定執行身分：sudo ./install.sh <帳號>" >&2; exit 1; }
id "$user" >/dev/null

arch=$(uname -m)
bin="$here/tailremoted-$arch"
[ -x "$bin" ] || { echo "沒有 $arch 的執行檔" >&2; exit 1; }
install -m 755 "$bin" /usr/local/bin/tailremoted
install -d -m 700 -o "$user" /etc/tailremoted

as_user() { runuser -u "$user" -- "$@"; }
[ -f /etc/tailremoted/config.json ] || as_user /usr/local/bin/tailremoted set-password

cat >"$unit" <<EOF
[Unit]
Description=TailRemote 受控端
After=network-online.target
Wants=network-online.target

[Service]
User=$user
Environment=SHELL=$(getent passwd "$user" | cut -d: -f7)
ExecStart=/usr/local/bin/tailremoted serve $*
Restart=on-failure
# 介面還沒拿到 IP 時一直重試
RestartSec=5
StartLimitIntervalSec=0
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable --now tailremoted
systemctl restart tailremoted
echo "已啟動。憑證指紋（客戶端第一次連線時核對）："
as_user /usr/local/bin/tailremoted fingerprint
