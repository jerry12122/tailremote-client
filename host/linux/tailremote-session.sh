#!/bin/sh
# 跟著作用中的桌面工作階段啟動 Linux 主機，切換桌面時自動換一個。
# 用法：sudo sh tailremote-session.sh <tailremoted 的執行帳號>
#   GNOME / KDE / Sway / Hyprland → 上游主機，以該桌面的使用者執行
#   Weston / X11 / 登入畫面        → kms 主機（DRM + uinput），以 root 執行
# 主機只聽 127.0.0.1，另外要有 tailremoted serve --screen 代理它。
set -eu
agent_user=${1:?請指定 tailremoted 的執行帳號}
run=${TAILREMOTE_RUN_DIR:-/run/tailremote}
token_file=${TAILREMOTE_TOKEN_FILE:-$run/token}
portal_bin=${TAILREMOTE_PORTAL_BIN:-/usr/bin/tailremote}
portal_web=${TAILREMOTE_PORTAL_WEB:-}
kms_bin=${TAILREMOTE_KMS_BIN:-/opt/tailremote-kms/tailremote}
kms_web=${TAILREMOTE_KMS_WEB:-/opt/tailremote-kms/web}
auth_config=${TAILREMOTED_DIR:-/etc/tailremoted}/config.json
# 不在 logind 裡的 compositor，它的環境變數只信 root 和這個帳號的行程
compositor_uids=0
if u=$(id -u "${TAILREMOTE_COMPOSITOR_USER:-$agent_user}" 2>/dev/null); then compositor_uids=0,$u; fi

# 工作階段可能在查詢中途消失，不能讓 set -e 結束整個迴圈
prop() { loginctl show-session "$s" -p "$1" --value 2>/dev/null || true; }

# 沒改過的上游主機不認 TAILREMOTE_BIND，會聽所有介面
portal_ok() { [ -x "$portal_bin" ] && grep -qaF TAILREMOTE_BIND "$portal_bin"; }

# 印出 "kms <id> [runtime 目錄]" 或 "portal <pid> <uid> <桌面>"；沒有桌面就什麼都不印。
# ponytail: 同一個帳號在兩個 VT 同時開 GNOME 和 Weston 會認成 GNOME；要分得開得比對行程的 cgroup。
detect() {
    s=$(loginctl show-seat seat0 -p ActiveSession --value 2>/dev/null) || s=
    if [ -n "$s" ]; then
        # 上游主機不支援 X11，登入畫面也沒有 portal；沒裝（修改版）上游主機就一律用 kms
        if [ "$(prop Class)" = greeter ] || [ "$(prop Type)" = x11 ] || ! portal_ok; then
            echo "kms $s /run/user/$(prop User)"
            return
        fi
        uid=$(prop User)
        for c in gnome-shell:GNOME kwin_wayland:KDE sway:sway Hyprland:Hyprland; do
            if pid=$(pgrep -o -u "$uid" -x "${c%:*}"); then
                echo "portal $pid $uid ${c#*:}"
                return
            fi
        done
    fi
    # Weston 常由服務啟動（不在 logind 裡），Xorg 可能是 root 在跑
    if pid=$(pgrep -o -u "$compositor_uids" -x 'weston|Xorg'); then
        echo "kms $pid $(tr '\0' '\n' 2>/dev/null <"/proc/$pid/environ" | sed -n 's/^XDG_RUNTIME_DIR=//p')"
    fi
}

wayland_socket() { # $1=runtime 目錄
    ls -t "$1" 2>/dev/null | grep -m1 '^wayland-[0-9]*$' || echo wayland-0
}

# root 主機連到使用者的 compositor 時，剪貼簿指令以該使用者執行
clipboard_shims() { # $1=uid $2=gid
    mkdir -p "$run/bin"
    chmod 755 "$run/bin"
    home=$(getent passwd "$1" | cut -d: -f6)
    for c in wl-copy wl-paste; do
        real=$(command -v "$c") || continue
        {
            echo '#!/bin/sh'
            # 主機會在 wl-paste 檔案裡找協定名稱，決定能不能同步剪貼簿
            grep -aoE '(zwlr|ext)_data_control_manager_v1' "$real" | sort -u | sed 's/^/# /'
            echo "HOME='$home' exec setpriv --reuid=$1 --regid=$2 --clear-groups '$real' \"\$@\""
        } >"$run/bin/$c"
        chmod 755 "$run/bin/$c"
    done
}

# 改密碼或撤銷權杖會換掉這個檔；跟著重開主機，切斷已建立的畫面連線
auth_stamp() { stat -c '%i %y' "$auth_config" 2>/dev/null || true; }

start() { # $1=backend $2=pid $3=uid（kms 是 runtime 目錄） $4=桌面
    # 每次重建：主機要求設定檔的目錄歸它自己
    rm -rf "$run/host"
    mkdir -m 700 "$run/host"
    # 每開一次主機換一份權杖，上一個桌面使用者讀到的就沒用了
    # 權杖只經過檔案和 shell 內建指令，不會出現在任何行程的參數裡
    token=$(od -An -tx1 -N32 /dev/urandom | tr -d ' \n')
    host_uid=0
    [ "$1" != portal ] || host_uid=$3
    (umask 077 && printf '{"directNetwork":{"enabled":false,"token":"%s"}}\n' "$token" >"$run/host/settings.json")
    if [ "$1" = portal ]; then
        chown -R "$3" "$run/host"
        entry=$(getent passwd "$3")
        gid=$(echo "$entry" | cut -d: -f4)
        rt=/run/user/$3
        bin=$portal_bin web=$portal_web
        set -- setpriv --reuid="$3" --regid="$gid" --init-groups env \
            HOME="$(echo "$entry" | cut -d: -f6)" XDG_RUNTIME_DIR="$rt" \
            DBUS_SESSION_BUS_ADDRESS="unix:path=$rt/bus" WAYLAND_DISPLAY="$(wayland_socket "$rt")" \
            XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP="$4" SWAYSOCK="$rt/sway-ipc.$3.$2.sock"
    else
        bin=$kms_bin web=$kms_web
        rt=${3:-}
        # systemd 的 root 服務沒有 HOME，收到的檔案會落到 /tmp 底下猜得到的目錄
        set -- env HOME=/root
        # 以 root 執行沒有這兩個變數，Weston 下的聲音（PipeWire）和剪貼簿會找不到 socket
        if [ -n "$rt" ]; then
            set -- "$@" XDG_RUNTIME_DIR="$rt" WAYLAND_DISPLAY="$(wayland_socket "$rt")"
            owner=$(stat -Lc %u "$rt" 2>/dev/null) || owner=0
            if [ "$owner" != 0 ]; then
                clipboard_shims "$owner" "$(stat -Lc %g "$rt")"
                set -- "$@" PATH="$run/bin:$PATH"
            fi
        fi
    fi
    set -- "$@" TAILREMOTE_BIND=127.0.0.1 TAILREMOTE_SETTINGS_PATH="$run/host/settings.json" "$bin" up --direct
    [ -z "$web" ] || set -- "$@" --web-dir "$web"
    "$@" &
    child=$!
    # 第二行是主機的 uid，agent 送權杖前拿它比對 7442 的監聽者
    (umask 077 && printf '%s\n%s\n' "$token" "$host_uid" >"$token_file.new")
    chown "$agent_user" "$token_file.new"
    mv -f "$token_file.new" "$token_file"
}

stop() {
    [ -n "$child" ] || return 0
    kill "$child" 2>/dev/null || true
    # compositor 已經不在時，主機可能收不完尾
    n=0
    while kill -0 "$child" 2>/dev/null && [ $n -lt 25 ]; do sleep 0.2; n=$((n + 1)); done
    kill -9 "$child" 2>/dev/null || true
    wait "$child" 2>/dev/null || true
    child=
    rm -f "$token_file"
}

mkdir -p "$run"
chmod 755 "$run"
rm -f "$token_file"

child= current= seen=
trap 'stop; rm -rf "$run/host" "$token_file"; exit 0' INT TERM
while :; do
    want=$(detect)
    stamp=$(auth_stamp)
    if [ "$want" != "$current" ] || [ "$stamp" != "$seen" ] || { [ -n "$child" ] && ! kill -0 "$child" 2>/dev/null; }; then
        stop
        current=$want seen=$stamp
        echo "桌面工作階段：${want:-無}"
        # shellcheck disable=SC2086
        [ -z "$want" ] || start $want
    fi
    sleep "${TAILREMOTE_POLL:-2}"
done
