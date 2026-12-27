#!/usr/bin/env bash
# 播放解码链一条命令验收：从「插件下命令」到「窗口里真的解出像素」。
#
# 为什么需要这个脚本：`test-player.sh` 只跑两条 cargo 门禁，`verify-hwdec.sh` 只回答
# 「硬解有没有生效」。而「解码链通不通」是另一件事，且**只能看实况**：
#   - 插件层：假引擎证明命令/状态/分层（不碰 X11、不碰 libmpv）；
#   - 真窗口：真 libmpv + 真 X11，判据是**窗口像素**（不信 file-loaded）；
#   - 产品二进制：release 版跑 1080p，判据是首帧耗时 / 丢帧 / 音频时钟推进；
#   - 硬解：只认 `hwdec-current`（请求值 `auto-safe` 不算数）。
# 四层缺一层就会出现「测试全绿但播不出来」或「播得出来但降级没人知道」。
#
# 为什么默认用隔离 Xvfb 而不是 $DISPLAY：**在 agent 沙箱里**跑时，沙箱把 /dev/shm
# 覆盖成私有 tmpfs、IPC 命名空间也隔离，X server 挂不上客户端建的共享段，mpv 的
# x11 vo 报 `BadAccess / BadShmSeg`（裸 mpv 同样复现）。隔离 Xvfb 里 SHM 正常，
# 判据才可信。
#
# **真桌面要验，别在这个沙箱里跑**：进用户会话作用域即可（真 /dev + 真硬解）：
#   systemd-run --user --pipe --wait --quiet /bin/bash -c 'export DISPLAY=:0; ...'
# 真机口径（首帧 / hwdec-current=vaapi-copy / 丢帧 / 错位）见 docs/decode-chain.md §4。
#
# 用法：
#   bash < scripts/decode-chain.sh                 # 全跑（含 1080p 素材，首次会现生成）
#   bash < scripts/decode-chain.sh --secs 10       # 播够 10s 再采样丢帧
#   bash < scripts/decode-chain.sh --skip-hwdec    # 只验链路，不验硬解
#   bash < scripts/decode-chain.sh --no-cargo      # 跳过两条 cargo 门禁（只验二进制）
#
# 退出码：0 = 全 PASS；1 = 有 FAIL；3 = 没验完（有 SKIP，**不等于通过**）
set -uo pipefail

REPO=$PWD
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
fi
[ -f "$REPO/Cargo.toml" ] || { echo "请在仓库根目录运行（当前 $REPO）" >&2; exit 2; }

SECS=8
OUT=${FLUXHUB_DECODE_OUT:-/tmp/fluxhub-decode}
DO_CARGO=1
DO_HWDEC=1
while [ $# -gt 0 ]; do
    case "$1" in
        --secs) SECS=${2:?--secs 需要秒数}; shift ;;
        --out) OUT=${2:?--out 需要目录}; shift ;;
        --no-cargo) DO_CARGO=0 ;;
        --skip-hwdec) DO_HWDEC=0 ;;
        -h|--help) sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "未知参数: $1" >&2; exit 2 ;;
    esac
    shift
done

mkdir -p "$OUT"
BIN="$REPO/target/release/fluxhub"
MEDIA_DIR="$REPO/build/media"
H264="$MEDIA_DIR/decode_1080_h264.mp4"
HEVC="$MEDIA_DIR/decode_1080_hevc.mp4"

PASS=0; FAIL=0; SKIP=0
ok()   { PASS=$((PASS+1)); printf '  \033[32m✓\033[0m %-26s %s\n' "$1" "${2:-}"; }
bad()  { FAIL=$((FAIL+1)); printf '  \033[31m✗\033[0m %-26s %s\n' "$1" "${2:-}"; }
skip() { SKIP=$((SKIP+1)); printf '  \033[33m-\033[0m %-26s %s\n' "$1" "${2:-}"; }

echo "== FluxHub 播放解码链验收（out=$OUT, secs=$SECS）=="
echo "   host: $(uname -sr) $(uname -m)"
echo "   mpv:  $(mpv --version 2>/dev/null | head -1)"
echo "   bin:  $BIN$([ -x "$BIN" ] || echo '（缺失，先 cargo build --release）')"

# ---------- Xvfb：动态找号 + xdpyinfo 真握手 ----------
# 不能只看 socket：本机 /tmp/.X11-unix 里躺着多个残留 socket，误当成可用显示
# 会得到 `connect: Broken pipe`，再被记成「解码失败」——这类假阴性踩过多次。
XDISPLAY=""; XVFB_PID=""
start_xvfb() {
    command -v Xvfb >/dev/null 2>&1 || return 0
    local n pid
    for n in $(seq 200 260); do
        [ -e "/tmp/.X11-unix/X$n" ] && continue
        [ -e "/tmp/.X$n-lock" ] && continue
        Xvfb ":$n" -screen 0 "${GEO:-1920x1200x24}" >"$OUT/xvfb-$n.log" 2>&1 &
        pid=$!
        local i
        for i in $(seq 1 50); do
            DISPLAY=":$n" xdpyinfo >/dev/null 2>&1 && {
                XDISPLAY=":$n"; XVFB_PID=$pid; return 0
            }
            kill -0 "$pid" 2>/dev/null || break
            sleep 0.1
        done
        kill "$pid" 2>/dev/null; wait "$pid" 2>/dev/null
    done
    return 1
}
stop_xvfb() {
    [ -n "$XVFB_PID" ] || return 0
    kill "$XVFB_PID" 2>/dev/null; wait "$XVFB_PID" 2>/dev/null
    XVFB_PID=""; XDISPLAY=""
}

# 关窗而不是 kill：启动写 crash marker、正常退出才清；强杀会让下次启动弹黄条。
close_window() {
    local d=$1 pid=$2 i w
    for i in $(seq 1 40); do
        kill -0 "$pid" 2>/dev/null || return 0
        for w in $(DISPLAY="$d" xdotool search --name '^FluxHub$' 2>/dev/null); do
            DISPLAY="$d" xdotool windowclose "$w" 2>/dev/null
        done
        sleep 0.25
    done
    kill "$pid" 2>/dev/null || true
    return 1
}

# ---------- 素材：1080p H.264+AAC / HEVC ----------
# 为什么现生成而不是复用 640×360 的 s2d_*：小分辨率解得快，验不出「1080p 软解够不够用」。
gen_media() {
    command -v ffmpeg >/dev/null 2>&1 || { echo "no ffmpeg"; return 1; }
    mkdir -p "$MEDIA_DIR"
    [ -f "$H264" ] || ffmpeg -y -hide_banner -loglevel error \
        -f lavfi -i "testsrc2=size=1920x1080:rate=25:duration=10" \
        -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=10" \
        -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 50 -c:a aac -b:a 128k \
        -shortest "$H264" || return 1
    [ -f "$HEVC" ] || ffmpeg -y -hide_banner -loglevel error \
        -f lavfi -i "testsrc2=size=1920x1080:rate=25:duration=6" \
        -c:v libx265 -preset ultrafast -x265-params log-level=error \
        -pix_fmt yuv420p -tag:v hvc1 -an "$HEVC" || return 1
}

# ---------- ① 插件层：假引擎证命令/状态/分层 ----------
if [ "$DO_CARGO" = 1 ]; then
    if cargo test --offline --test player_gate -- --test-threads=1 >"$OUT/01-player-gate.log" 2>&1; then
        ok "插件层链路 player_gate" "$(grep -o 'test result: ok\. [0-9]* passed' "$OUT/01-player-gate.log" | head -1)"
    else
        bad "插件层链路 player_gate" "见 $OUT/01-player-gate.log"
    fi

    # ---------- ② 真窗口真像素：真 libmpv + 真 X11 ----------
    if [ ! -f "$MEDIA_DIR/s2e_av.mp4" ]; then
        skip "真窗口出画 s2d" "根因: 缺 build/media/s2e_av.mp4（门禁素材未随仓库提供）"
    elif ! start_xvfb; then
        skip "真窗口出画 s2d" "根因: 起不了 Xvfb（无 X 环境，无法取窗口像素）"
    else
        if FLUXHUB_S2D_RUN=1 DISPLAY="$XDISPLAY" FLUXHUB_S2D_SHOT="$OUT/s2d_frame.ppm" \
            cargo test --offline --test s2d_player_gate -- --test-threads=1 --nocapture \
            >"$OUT/02-s2d-player.log" 2>&1; then
            PLAY=$(sed -n 's/^plugin play: //p' "$OUT/02-s2d-player.log" | head -1)
            SW=$(sed -n 's/^plugin switch: //p' "$OUT/02-s2d-player.log" | head -1)
            AO=$(sed -n 's/^s2e audio: //p' "$OUT/02-s2d-player.log" | head -1)
            ok "真窗口出画 s2d" "$PLAY"
            ok "切台复用+HEVC" "$SW"
            ok "音频链路 ao/codec" "$AO"
        else
            bad "真窗口出画 s2d" "见 $OUT/02-s2d-player.log（首帧/像素判定失败）"
        fi
        stop_xvfb
    fi
fi

# ---------- ③④ 产品二进制：release + 1080p ----------
# 两个分辨率都跑真 release 二进制，取 REPORT 实况。START 记「本脚本开跑时」的
# crash 记录数，结束时对比，避免把用户历史崩溃算进本轮。
play_and_report() { # $1=media $2=log $3=secs
    local media=$1 log=$2 secs=$3 d pid i
    start_xvfb || return 2
    d=$XDISPLAY
    DISPLAY="$d" FLUXHUB_REPORT=1 FLUXHUB_REPORT_SECS="$secs" FLUXHUB_AUDIO=1 \
        timeout 180 "$BIN" "$media" >"$log" 2>&1 &
    pid=$!
    for i in $(seq 1 360); do
        grep -qE "audio_pts_after_${secs}s=|dropped_frames_after_${secs}s=|播放失败|启动失败" "$log" && break
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.5
    done
    DISPLAY="$d" import -window root "$OUT/$(basename "$log" .log).png" >/dev/null 2>&1 || true
    close_window "$d" "$pid"
    wait "$pid" 2>/dev/null
    local rc=$?
    stop_xvfb
    return $rc
}

report_field() { sed -n "s/^REPORT $1=//p" "$2" | head -1; }

if [ ! -x "$BIN" ]; then
    skip "release 1080p H.264" "根因: 缺 target/release/fluxhub（先 cargo build --release）"
    skip "release 1080p HEVC" "根因: 同上"
elif [ "$DO_CARGO" = 1 ] && ! gen_media; then
    skip "release 1080p H.264" "根因: 无 ffmpeg 或素材生成失败，无法造 1080p 素材"
    skip "release 1080p HEVC" "根因: 同上"
else
    for spec in "H264:$H264:$SECS" "HEVC:$HEVC:4"; do
        tag=${spec%%:*}; rest=${spec#*:}; file=${rest%%:*}; secs=${rest##*:}
        low=$(echo "$tag" | tr 'A-Z' 'a-z')
        log="$OUT/03-1080p-$low.log"
        if [ ! -f "$file" ]; then
            skip "release 1080p $tag" "根因: 素材不存在 $file"
            continue
        fi
        play_and_report "$file" "$log" "$secs"
        rc=$?
        ff=$(report_field first_frame_ms "$log")
        fmt=$(report_field video_format "$log")
        size=$(report_field video_size "$log")
        drop=$(report_field "dropped_frames_after_${secs}s" "$log")
        hw=$(report_field "hwdec_current_after_${secs}s" "$log")
        apts=$(report_field "audio_pts_after_${secs}s" "$log")
        nblack=$(report_field first_frame_non_black "$log")
        want=$([ "$tag" = H264 ] && echo h264 || echo hevc)
        why=""
        [ "${ff:-0}" -gt 0 ] 2>/dev/null || why=" 首帧未上报"
        [ "${ff:-99999}" -le 2000 ] 2>/dev/null || why="$why 首帧 ${ff:-?}ms 超预算 2000ms"
        [ "$fmt" = "$want" ] || why="$why 解码格式 fmt=${fmt:-无}（期望 $want）"
        [ "$drop" = 0 ] || why="$why 丢帧 ${drop:-未上报}"
        awk -v v="${nblack:-0}" 'BEGIN{exit !(v>0.02)}' || why="$why 首帧像素非黑比 ${nblack:-无}（判据 >0.02）"
        if [ "$tag" = H264 ]; then
            [ -n "$apts" ] || why="$why 音频时钟未上报"
        fi
        if [ -z "$why" ]; then
            extra=""
            [ "$tag" = H264 ] && extra=" ao=$(report_field ao_current_after_${secs}s "$log") audio_pts=${apts}s"
            ok "release 1080p $tag" "首帧 ${ff}ms $size 非黑=${nblack} ${drop} 丢帧 hwdec=${hw:-?}$extra"
        else
            bad "release 1080p $tag" "rc=$rc$why（$log）"
        fi
    done
fi

# ---------- ⑤ 硬解实况：只认 hwdec-current ----------
if [ "$DO_HWDEC" = 1 ]; then
    if [ ! -f "$REPO/scripts/verify-hwdec.sh" ]; then
        skip "硬解矩阵" "根因: 缺 scripts/verify-hwdec.sh"
    else
        FLUXHUB_HWDEC_OUT="$OUT/hwdec" bash < "$REPO/scripts/verify-hwdec.sh" >"$OUT/04-hwdec.log" 2>&1
        hrc=$?
        line=$(grep -E '^PASS=[0-9]+ FAIL=[0-9]+ SKIP=[0-9]+' "$OUT/04-hwdec.log" | head -1)
        verdict=$(sed -n 's/^verdict=\([A-Z]*\).*/\1/p' "$OUT/04-hwdec.log" | head -1)
        cur=$(grep -o 'hwdec-current=[a-z0-9-]*' "$OUT/04-hwdec.log" | head -1)
        case "$verdict" in
            PASS) ok "硬解矩阵" "$line（$cur）" ;;
            INCOMPLETE)
                # 无设备节点 / 无 CAP_MKNOD 是环境限制，必须记 SKIP 并带根因，不能当通过
                skip "硬解矩阵" "根因: $line 未验完（$cur；节点缺失或无 CAP_MKNOD，见 $OUT/04-hwdec.log）" ;;
            *) bad "硬解矩阵" "$line verdict=${verdict:-?}（$OUT/04-hwdec.log）" ;;
        esac
        [ "$hrc" = 1 ] && bad "硬解矩阵退出码" "exit=1 存在 FAIL"
    fi
fi

# ---------- 汇总 ----------
echo
echo "PASS=$PASS FAIL=$FAIL SKIP=$SKIP"
if [ "$FAIL" -gt 0 ]; then
    echo "verdict=FAIL"; exit 1
elif [ "$SKIP" -gt 0 ]; then
    echo "verdict=INCOMPLETE（$SKIP 项未验，不等于通过；根因见上）"; exit 3
fi
echo "verdict=PASS"; exit 0
