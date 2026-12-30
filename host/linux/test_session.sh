#!/bin/sh
# tailremote-session.sh 的切換檢查：logind、compositor 行程和兩個主機都是假的，
# 降權（setpriv）和檔案權限是真的。在任何有 Docker 的機器上：
#   sh host/linux/test_session.sh
set -eu
if [ "${1:-}" != --inside ]; then
    here=$(cd "$(dirname "$0")" && pwd)
    command -v cygpath >/dev/null && here=$(cygpath -m "$here")
    MSYS_NO_PATHCONV=1 exec docker run --rm --init -v "$here:/src:ro" debian:bookworm-slim sh /src/test_session.sh --inside
fi

t=/tmp/t
mkdir -p $t/bin $t/log /run/user
chmod 755 $t $t/bin
chmod 777 $t/log
useradd -m desk
useradd -r agent
uid=$(id -u desk)
mkdir /run/user/$uid
touch /run/user/$uid/wayland-1

cat >$t/bin/loginctl <<'EOF'
#!/bin/sh
if [ "$1" = show-seat ]; then cat /tmp/t/active 2>/dev/null; else sed -n "s/^$4=//p" "/tmp/t/session-$2"; fi
EOF
# /tmp/t/procs 每行：名稱 uid pid
cat >$t/bin/pgrep <<'EOF'
#!/bin/sh
u= ; [ "$2" != -u ] || u=$3
for p; do :; done
awk -v p="^($p)\$" -v u="$u" '$1 ~ p && (u == "" || index("," u ",", "," $2 ",")) { print $3; f = 1; exit } END { exit !f }' /tmp/t/procs
EOF
for b in portal kms; do
    cat >$t/bin/$b <<EOF
#!/bin/sh
sed 's/.*"token":"\([0-9a-f]*\)".*/\1/' "\$TAILREMOTE_SETTINGS_PATH" >/tmp/t/log/token
echo "home=\$HOME clip=\$(wl-copy) paste=\$(wl-paste)" >/tmp/t/log/env
echo "$b uid=\$(id -u) bind=\$TAILREMOTE_BIND desktop=\${XDG_CURRENT_DESKTOP:-} wayland=\${WAYLAND_DISPLAY:-} rt=\${XDG_RUNTIME_DIR:-} args=\$*" >>/tmp/t/log/starts
echo \$\$ >/tmp/t/log/pid
trap 'echo "$b stop" >>/tmp/t/log/starts; exit 0' TERM
while :; do sleep 0.1; done
EOF
done
# 假的剪貼簿指令回報自己是誰在跑
for c in wl-copy wl-paste; do
    printf '#!/bin/sh\n# zwlr_data_control_manager_v1\nid -u\n' >$t/bin/$c
done
chmod 755 $t/bin/*
mkdir $t/conf
echo 1 >$t/conf/config.json

session() { # $1=id $2=Class $3=Type
    printf 'User=%s\nClass=%s\nType=%s\n' "$uid" "$2" "$3" >$t/session-$1
    echo "$1" >$t/active
}
fail() { echo "FAIL  $1"; cat $t/log/starts $t/log/out; exit 1; }
# 等到最後一行啟動紀錄以指定字串開頭
expect() {
    n=0
    while [ $n -lt 50 ]; do
        case $(tail -n1 $t/log/starts 2>/dev/null) in "$2"*) echo "PASS  $1"; return ;; esac
        sleep 0.1
        n=$((n + 1))
    done
    fail "$1（預期 $2）"
}

: >$t/procs
: >$t/log/starts
: >$t/log/pid
: >$t/log/token
: >$t/log/env
chmod 666 $t/log/token $t/log/env
chmod 666 $t/log/starts $t/log/pid # 降權後的假主機要寫得進去
PATH=$t/bin:$PATH TAILREMOTE_RUN_DIR=$t/run TAILREMOTE_PORTAL_BIN=$t/bin/portal TAILREMOTE_KMS_BIN=$t/bin/kms \
    TAILREMOTE_KMS_WEB=/web TAILREMOTE_POLL=0.2 TAILREMOTED_DIR=$t/conf sh /src/tailremote-session.sh agent >$t/log/out 2>&1 &
sup=$!
# 權杖檔的兩行：權杖、主機 uid
token() { sed -n 1p $t/run/token; }
token_uid() { sed -n 2p $t/run/token; }
# 等主機回報的權杖和權杖檔一致
synced() {
    n=0
    while [ $n -lt 50 ]; do
        [ -s $t/run/token ] && [ "$(cat $t/log/token)" = "$(token)" ] && return 0
        sleep 0.1
        n=$((n + 1))
    done
    fail "主機拿到的權杖和權杖檔不一致"
}

rt=/run/user/$uid
gnome="portal uid=$uid bind=127.0.0.1 desktop=GNOME wayland=wayland-1 rt=$rt args=up --direct"
kms="kms uid=0 bind=127.0.0.1 desktop= wayland= rt= args=up --direct --web-dir /web"
kms_user="kms uid=0 bind=127.0.0.1 desktop= wayland=wayland-1 rt=$rt args=up --direct --web-dir /web"

session 1 user wayland
echo "gnome-shell $uid 100" >$t/procs
expect "GNOME → 上游主機（以桌面使用者執行）" "$gnome"

synced
[ "$(token_uid)" = "$uid" ] || fail "權杖檔沒記主機的 uid"
first=$(token)
[ "$(stat -c '%U %a' $t/run/token)" = "agent 600" ] || fail "權杖檔權限"
[ "$(stat -c '%U %a' $t/run/host/settings.json)" = "desk 600" ] || fail "設定檔權限"
for f in /proc/[0-9]*/cmdline; do
    if tr '\0' ' ' <"$f" 2>/dev/null | grep -qF "$first"; then fail "權杖出現在命令列"; fi
done
echo "PASS  權杖檔權限，命令列沒有權杖"

# 切到另一個 VT 上由服務啟動的 Weston（不在 logind 裡）
session 2 user tty
: >$t/procs
echo "weston 0 200" >$t/procs
expect "GNOME → Weston 服務 → kms 主機" "$kms"
grep -q '^portal stop' $t/log/starts || fail "舊主機沒停"
synced
[ "$(token)" != "$first" ] || fail "換主機沒換權杖"
[ "$(token_uid)" = 0 ] || fail "kms 主機的 uid 應該是 0"
grep -q '^home=/root ' $t/log/env || fail "kms 主機的 HOME 不是 /root"
echo "PASS  換主機換權杖，kms 主機 uid=0、HOME=/root"

session 1 user wayland
printf 'weston 0 200\ngnome-shell %s 100\n' "$uid" >$t/procs
expect "背景有 Weston、前景是 GNOME → 上游主機" "$gnome"

echo "gnome-shell $uid 101" >$t/procs
: >$t/log/starts
expect "GNOME 重新登入（pid 變了）→ 主機重開" "$gnome"

synced
old=$(token)
: >$t/log/starts
echo 2 >$t/conf/config.tmp
mv $t/conf/config.tmp $t/conf/config.json
expect "改密碼 / 撤銷權杖（設定檔換掉）→ 主機重開" "$gnome"
synced
[ "$(token)" != "$old" ] || fail "重開後權杖沒換"

: >$t/log/starts
kill -9 "$(cat $t/log/pid)"
expect "主機當掉 → 自動重開" "$gnome"

echo "sway $uid 300" >$t/procs
expect "Sway → 上游主機" "portal uid=$uid bind=127.0.0.1 desktop=sway"

session 3 user x11
printf 'gnome-shell %s 400\nXorg 0 401\n' "$uid" >$t/procs
expect "GNOME on Xorg → kms 主機" "$kms_user"

session 4 user wayland
echo "kwin_wayland $uid 500" >$t/procs
expect "KDE → 上游主機" "portal uid=$uid bind=127.0.0.1 desktop=KDE"

session 5 greeter wayland
echo "gnome-shell 999 600" >$t/procs
expect "登入畫面 → kms 主機" "$kms_user"

echo gone >$t/active # 剛登出：seat 還指著查不到的工作階段
: >$t/procs
expect "沒有桌面 → 停掉主機" "kms stop"

session 1 user wayland
echo "Hyprland $uid 700" >$t/procs
expect "桌面回來 → 再啟動" "portal uid=$uid bind=127.0.0.1 desktop=Hyprland"

# runtime 目錄讀自 compositor 行程的環境變數；只信 root 和服務帳號的行程
: >$t/active
chown desk $rt
XDG_RUNTIME_DIR=$rt sleep 60 &
env_pid=$!
: >$t/log/starts
echo "weston $uid $env_pid" >$t/procs
sleep 1
! grep -q '^kms uid' $t/log/starts || fail "其他使用者冒充的 weston 被接受"
echo "PASS  其他使用者名為 weston 的行程被忽略"

echo "weston $(id -u agent) $env_pid" >$t/procs
expect "服務帳號的 Weston → kms 主機拿到它的 runtime 目錄" "$kms_user"
: >$t/active
: >$t/procs
expect "停掉" "kms stop"
sleep 0.5 # 腳本等主機結束後才刪權杖
[ ! -e $t/run/token ] || fail "沒有主機時權杖還在"

echo "weston 0 $env_pid" >$t/procs
expect "root 的 Weston → kms 主機" "$kms_user"
synced
grep -q "clip=$uid paste=$uid$" $t/log/env || fail "剪貼簿指令沒降權成 compositor 使用者"
grep -q '^# zwlr_data_control_manager_v1' $t/run/bin/wl-paste || fail "轉接腳本沒保留協定名稱"
echo "PASS  root 主機的剪貼簿指令以 compositor 使用者執行"

chmod -x $t/bin/portal
session 1 user wayland
echo "gnome-shell $uid 800" >$t/procs
: >$t/log/starts
expect "沒裝上游主機 → GNOME 也用 kms" "$kms_user"
chmod +x $t/bin/portal
expect "裝回上游主機 → 換回來" "$gnome"

: >$t/active
: >$t/procs
expect "停掉" "portal stop"
sed 's/TAILREMOTE_BIND/SOMETHING_ELSE/g' $t/bin/portal >$t/bin/stock
mv $t/bin/portal $t/bin/portal.ours
mv $t/bin/stock $t/bin/portal
chmod 755 $t/bin/portal
session 1 user wayland
echo "gnome-shell $uid 800" >$t/procs
expect "上游原版主機（不認 TAILREMOTE_BIND）→ 改用 kms" "$kms_user"
mv $t/bin/portal.ours $t/bin/portal
expect "換回修改版 → 上游主機" "$gnome"
echo "Hyprland $uid 700" >$t/procs
expect "換桌面" "portal uid=$uid bind=127.0.0.1 desktop=Hyprland"

kill $sup
wait $sup || true
expect "結束時停掉主機" "portal stop"
[ ! -e $t/run/token ] && [ ! -e $t/run/host ] || fail "結束後權杖沒清掉"
echo "全部通過"
