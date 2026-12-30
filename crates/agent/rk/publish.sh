#!/bin/sh
# VSync-locked DRM/KMS -> dual-core RGA3 -> RKMPP H.264 -> RTSP copy to MediaMTX
P1=""
P2=""
cleanup() {
    [ -n "$P1" ] && kill "$P1" 2>/dev/null || true
    [ -n "$P2" ] && kill "$P2" 2>/dev/null || true
    exit 0
}
trap cleanup TERM INT EXIT

FIFO="/tmp/rk_vsync_$$.h264"
mkfifo -m 600 "$FIFO" || exit 1
trap 'rm -f "$FIFO"; cleanup' TERM INT EXIT

# 解析度和旋轉角度跟著面板走，在 rk-remote-media.service 裡改
/opt/rk-remote/rk_vsync_enc ${RK_REMOTE_SIZE:-1440 2560} 14000000 24000000 60 ${RK_REMOTE_ROTATE:-270} "${RK_REMOTE_CONTROL:-/run/rk-remote.sock}" > "$FIFO" &
P1=$!
/usr/bin/ffmpeg -nostdin -loglevel error -nostats \
    -fflags +genpts -flags low_delay -probesize 32768 -analyzeduration 100000 \
    -use_wallclock_as_timestamps 1 -f h264 -i "$FIFO" \
    -c:v copy -f rtsp -rtsp_transport tcp rtsp://127.0.0.1:8554/screen &
P2=$!

wait "$P2"
