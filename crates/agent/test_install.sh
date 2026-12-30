#!/bin/sh
# 安裝 / 解除安裝檢查：真的跑 apt 和編譯，再照裝出來的 unit 啟動 session 腳本，
# 確認起來的是上游主機。systemd、logind、udev、compositor 行程是假的。
# 先建出 agent（sh crates/agent/build.sh），再跑：
#   sh crates/agent/test_install.sh [映像，預設 debian:bookworm-slim]
set -eu
if [ "${1:-}" != --inside ]; then
    root=$(cd "$(dirname "$0")/../.." && pwd)
    command -v cygpath >/dev/null && root=$(cygpath -m "$root")
    MSYS_NO_PATHCONV=1 exec docker run --rm --init -v "$root:/repo:ro" "${1:-debian:bookworm-slim}" \
        sh /repo/crates/agent/test_install.sh --inside
fi

fail() { echo "FAIL  $1"; cat /tmp/log/* 2>/dev/null | tail -n 40; exit 1; }
pass() { echo "PASS  $1"; }

# 和 build.sh 產出的目錄一樣的擺法
pkg=/tmp/pkg
mkdir -p $pkg/host /tmp/fake /tmp/log
cp /repo/crates/agent/install.sh /repo/crates/agent/install-screen.sh "$pkg/"
cp "/repo/dist/tailremoted-linux/tailremoted-$(uname -m)" "$pkg/"
chmod 755 $pkg/tailremoted-*
tar -C /repo/host --exclude=.deps -cf - linux shared tailrtc web LICENSE THIRD_PARTY_LICENSES.md | tar -C $pkg/host -xf -

for c in systemctl modprobe udevadm; do
    printf '#!/bin/sh\necho "%s $*" >>/tmp/log/calls\n' $c >/tmp/fake/$c
done
cat >/tmp/fake/loginctl <<'EOF'
#!/bin/sh
case $1 in
    show-seat) cat /tmp/active 2>/dev/null ;;
    show-session) sed -n "s/^$4=//p" "/tmp/session-$2" ;;
esac
EOF
# /tmp/procs 每行：名稱 uid pid
cat >/tmp/fake/pgrep <<'EOF'
#!/bin/sh
u= ; [ "$2" != -u ] || u=$3
for p; do :; done
awk -v p="^($p)\$" -v u="$u" '$1 ~ p && (u == "" || index("," u ",", "," $2 ",")) { print $3; f = 1; exit } END { exit !f }' /tmp/procs
EOF
chmod 755 /tmp/fake/*
mkdir -p /etc/systemd/system /etc/udev/rules.d /etc/modules-load.d
useradd -m desk
useradd -m agent
export PATH=/tmp/fake:$PATH

# 較嚴的 umask：上游主機以桌面使用者執行，裝出來的檔案仍要讀得到
(umask 077 && printf 'testpassword\ntestpassword\n' | sh $pkg/install-screen.sh agent >/tmp/log/install 2>&1) || fail "安裝失敗"
grep -q '硬體編碼：OFF' /tmp/log/install || fail "沒有 MPP 的機器應該建不含 MPP 版"
pass "安裝"

opt=/opt/tailremote-kms
unit=/etc/systemd/system/tailremote-screen.service
for l in libpipewire-0.3 libsystemd; do
    ldd $opt/tailremote-portal | grep -q $l || fail "上游主機沒連到 $l"
done
pass "上游主機建出來，含 PipeWire 和 sd-bus（portal）"
if ldd $opt/tailremote-portal | grep -q libei; then echo "      libei：有"; else echo "      libei：無（發行版沒有 1.1 以上）"; fi
grep -q 'KERNEL=="mpp_service|rga", TAG+="uaccess"' /etc/udev/rules.d/70-tailremote-screen.rules || fail "沒有 udev 規則"

# 照 unit 的 Environment= 啟動 session 腳本，前景是 desk 的 GNOME
uid=$(id -u desk)
mkdir -p /run/user/$uid
chown desk /run/user/$uid
printf 'User=%s\nClass=user\nType=wayland\n' "$uid" >/tmp/session-1
echo 1 >/tmp/active
echo "gnome-shell $uid $$" >/tmp/procs
(
    for kv in $(sed -n 's/^Environment=//p' $unit); do export "$kv"; done
    TAILREMOTE_POLL=0.2 exec sh $opt/tailremote-session.sh agent
) >/tmp/log/session 2>&1 &
sup=$!

listener() { awk '$2 == "0100007F:1D12" && $4 == "0A" { print $8 }' /proc/net/tcp; }
n=0
while [ "$(listener)" != "$uid" ]; do
    n=$((n + 1))
    [ $n -lt 100 ] || fail "desk 的主機沒有在 127.0.0.1:7442 監聽"
    sleep 0.1
done
found=
for p in /proc/[0-9]*; do
    case $(tr '\0' ' ' 2>/dev/null <$p/cmdline) in "$opt/tailremote-portal up "*) found=$(awk '/^Uid:/ { print $2 }' $p/status) ;; esac
done
[ "$found" = "$uid" ] || fail "7442 上的不是以 desk 執行的上游主機"
pass "session 腳本選用上游主機，以桌面使用者執行"

apt-get install -y -qq --no-install-recommends curl >/dev/null
token=$(sed -n 1p /run/tailremote/token)
[ "$(sed -n 2p /run/tailremote/token)" = "$uid" ] || fail "權杖檔沒記主機的 uid"
curl -sf -H "Cookie: tr_auth=$token" http://127.0.0.1:7442/app.js | cmp -s - $pkg/host/web/app.js || fail "上游主機拿不到裝好的網頁"
pass "上游主機用權杖送得出 host/web"

# 執行中換桌面：登入畫面 → kms，回到 GNOME → 上游主機
printf 'User=%s\nClass=greeter\nType=wayland\n' "$uid" >/tmp/session-2
echo 2 >/tmp/active
sleep 2
grep -q '^桌面工作階段：kms 2 ' /tmp/log/session || fail "沒切到 kms"
echo 1 >/tmp/active
n=0
while [ "$(listener)" != "$uid" ] || [ "$(grep -c '^桌面工作階段：portal' /tmp/log/session)" -lt 2 ]; do
    n=$((n + 1))
    [ $n -lt 100 ] || fail "沒切回上游主機"
    sleep 0.1
done
pass "執行中在 kms 和上游主機之間切換"
kill $sup
wait $sup || true

: >/tmp/log/calls
sh $pkg/install.sh --uninstall >/tmp/log/uninstall 2>&1 || fail "解除安裝失敗"
for f in $opt $unit /etc/udev/rules.d/70-tailremote-screen.rules /etc/modules-load.d/tailremote-screen.conf \
    /etc/systemd/system/tailremoted.service /usr/local/bin/tailremoted; do
    [ ! -e "$f" ] || fail "解除安裝後還有 $f"
done
grep -q '^systemctl --global unmask tailremote-host.service' /tmp/log/calls || fail "沒有 unmask"
grep -q '^udevadm control --reload' /tmp/log/calls || fail "沒有重新載入 udev"
pass "解除安裝"
echo "全部通過"
