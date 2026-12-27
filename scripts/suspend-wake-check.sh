#!/usr/bin/env bash
# 休眠唤醒验收：播放中真挂起（S3）→ 唤醒后继续验「还在播、还硬解、不崩、不留黄条」。
#
# 为什么必须单独一条脚本：休眠会挂起整机，**不能塞进 CI**，也不能由 agent 单方面
# 触发（会掐断当前会话）。所以做成「一条命令、人可以随时跑、结果自证」的形态：
# 它自己判挂起是否真的发生（靠 wall clock 跳变），没发生就记 SKIP 而不是 PASS。
#
# 用法：
#   bash < scripts/suspend-wake-check.sh            # 默认播 60s 素材窗口，10s 后挂起
#   bash < scripts/suspend-wake-check.sh --before 15 --secs 120
#   bash < scripts/suspend-wake-check.sh --dry-run  # 只跑「挂起前」阶段，不真挂起
#
# 判据的教训（2026-12-10，aarch64 麒麟真机）：
#   1. 采样窗口必须落在素材播放期内。素材 10s、采样 60s 时，唤醒后的采样点落在 EOF 之后，
#      mpv 的 current-ao / audio-pts / hwdec-current 全读成空值，门禁会把「已经停了」
#      判成「仍正常」——有 ffmpeg 时自动合成够长素材，没有才收敛 BEFORE/SECS。
#   2. 「有画面」不能用 root 截图亮度判：root 里绝大部分是桌面，播放器全黑时亮度照样 0.68。
#      必须抓窗口自身像素（import -window <wid>），且两帧都要非黑 + 有像素差。
#   3. 字段值为字面量 `none` 时代表「读不到」，不是「正常值」，一律记 SKIP 而不是 PASS。
#   4. 无 /dev/dri 的机器要显式声明 FLUXHUB_ALLOW_SOFTWARE_GL=1，否则默认路由起不了首帧。
#
# 退出码：0 = 唤醒后仍正常播放；1 = FAIL（进程/窗口/画面出问题）；3 = 没验完（SKIP）
set -uo pipefail

REPO=$PWD
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
fi
[ -f "$REPO/Cargo.toml" ] || { echo "请在仓库根目录运行（当前 $REPO）" >&2; exit 2; }

OUT=${FLUXHUB_SUSPEND_OUT:-/tmp/fluxhub-suspend}
MEDIA=${FLUXHUB_SUSPEND_MEDIA:-$REPO/build/media/decode_1080_h264.mp4}
BIN=${FLUXHUB_BIN:-$REPO/target/release/fluxhub}
BEFORE=10          # 起播多少秒后挂起
SECS=60            # 播放采样窗口（要覆盖 挂起+唤醒 全程）
DRY=0
while [ $# -gt 0 ]; do
    case "$1" in
        --before) BEFORE=${2:?}; shift ;;
        --secs) SECS=${2:?}; shift ;;
        --media) MEDIA=${2:?}; shift ;;
        --dry-run) DRY=1 ;;
        -h|--help) sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "未知参数: $1" >&2; exit 2 ;;
    esac
    shift
done

[ -x "$BIN" ] || { echo "找不到 $BIN（先 cargo build --release --bin fluxhub）" >&2; exit 2; }
[ -f "$MEDIA" ] || { echo "找不到素材 $MEDIA" >&2; exit 2; }
mkdir -p "$OUT"

# 采样窗口必须落在播放期内：否则唤醒后的采样点落在 EOF 之后，mpv 属性全空，
# 门禁会把「已经播完停了」误判成「唤醒后仍正常」。仓库自带素材只有 6–10s，
# 撑不住一次「挂起 + 唤醒 + 采样」，所以优先用 ffmpeg 循环合成一段等长素材
# （-c copy 原样复制码流，不改编码/内容），没有 ffmpeg 才退化成压窗口。
probe_dur() {
    command -v ffprobe >/dev/null 2>&1 || { echo ""; return; }
    local d; d=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$1" 2>/dev/null | head -1)
    echo "${d%.*}"
}
NEED=$((BEFORE + SECS + 5))   # 多留 5s：唤醒瞬间视频时钟会跳，两次抓图也要时间
DUR=$(probe_dur "$MEDIA")
if [ -n "$DUR" ] && [ "$DUR" -eq "$DUR" ] 2>/dev/null && [ "$DUR" -lt "$NEED" ] \
   && command -v ffmpeg >/dev/null 2>&1; then
    LOOPED="$OUT/media-${NEED}s.mp4"
    have=$(probe_dur "$LOOPED")
    if [ ! -f "$LOOPED" ] || [ -z "$have" ] || [ "$have" -lt "$NEED" ]; then
        n=$(( NEED / DUR + 1 ))
        # -nostdin 必需：本脚本常以 `bash < file` 形式从 stdin 读入，ffmpeg 默认也读 stdin
        # 做交互按键，会把脚本剩余内容当成按键吃掉，导致 bash 后半段语法错乱。
        if ffmpeg -nostdin -hide_banner -loglevel error -stream_loop "$n" -i "$MEDIA" -c copy -t "$NEED" "$LOOPED" -y 2>/dev/null; then
            echo "  素材只有 ${DUR}s，已循环合成 ${NEED}s 素材：$LOOPED（-c copy，码流不变）"
        fi
    fi
    if [ -f "$LOOPED" ]; then MEDIA="$LOOPED"; DUR=$(probe_dur "$MEDIA"); fi
fi
if [ -n "$DUR" ] && [ "$DUR" -eq "$DUR" ] 2>/dev/null && [ $((BEFORE + SECS + 2)) -gt "$DUR" ]; then
    old="$BEFORE/$SECS"
    BEFORE=3
    SECS=$((DUR - BEFORE - 2))
    if [ "$SECS" -lt 3 ]; then
        echo "素材仅 ${DUR}s：预热 3s 后剩余不足 3s 采样窗口，判据会失真。" >&2
        echo "请装 ffmpeg（自动合成够长素材）或换更长的素材：--media <file>" >&2
        exit 2
    fi
    echo "  采样窗口收敛：素材 ${DUR}s，预热/采样 ${old}s → ${BEFORE}s/${SECS}s"
fi

# 无 GPU 节点（aarch64 麒麟整机常见）时，默认渲染路由拿不到首帧（卡在 X11 snapshot），
# 只能走软件渲染。这一步必须显式声明，不能静默改测试条件：验的是「休眠唤醒」不是 GPU。
if [ ! -e /dev/dri ] && [ -z "${FLUXHUB_ALLOW_SOFTWARE_GL:-}" ]; then
    export FLUXHUB_ALLOW_SOFTWARE_GL=1
    echo "  本机无 /dev/dri → 已置 FLUXHUB_ALLOW_SOFTWARE_GL=1 走软件渲染（llvmpipe）。"
    echo "  说明：这是链路验收（进程/窗口/画面/崩溃记录），不是 GPU 或硬解验收。"
fi

PASS=0; FAIL=0; SKIP=0
ok()   { PASS=$((PASS+1)); printf '  \033[32m✓\033[0m %-22s %s\n' "$1" "${2:-}"; }
bad()  { FAIL=$((FAIL+1)); printf '  \033[31m✗\033[0m %-22s %s\n' "$1" "${2:-}"; }
skip() { SKIP=$((SKIP+1)); printf '  \033[33m-\033[0m %-22s %s\n' "$1" "${2:-}"; }
field() { sed -n "s/^REPORT $1=//p" "$2" 2>/dev/null | head -1; }

# 「有没有画面」只能看窗口自身像素：root 截图里绝大部分是桌面，播放器全黑时
# root 亮度照样很高（实测 0.68），据此判「出画」会把黑屏判成通过。
shot() { # shot <wid> <输出文件>
    if [ -n "${1:-}" ] && import -window "$1" "$2" 2>/dev/null; then return 0; fi
    import -window root "$2" 2>/dev/null || return 1
    echo "  （警告：抓不到窗口像素，已退回 root 截图——亮度判据不可信）"
    return 0
}
mean_of() { convert "$1" -colorspace Gray -format "%[fx:mean]" info: 2>/dev/null; }

echo "== FluxHub 休眠唤醒验收（out=$OUT, 起播 ${BEFORE}s 后挂起, 采样 ${SECS}s）=="
echo "   host: $(uname -sr) $(uname -m)   session: ${XDG_SESSION_TYPE:-?}"

# 崩溃标记：强杀/异常会留历史，下次启动弹黄条。验前先清，验后看有没有新增。
CRASH_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/fluxhub/crash"
before_crash=$(ls "$CRASH_DIR/history" 2>/dev/null | wc -l)

LOG="$OUT/player.log"
: >"$LOG"
FLUXHUB_REPORT=1 FLUXHUB_REPORT_SECS="$SECS" FLUXHUB_AUDIO=1 "$BIN" "$MEDIA" >>"$LOG" 2>&1 &
PID=$!

# 等首帧
for _ in $(seq 1 200); do
    grep -q "^REPORT first_frame_ms=" "$LOG" 2>/dev/null && break
    sleep 0.1
done
ff=$(field first_frame_ms "$LOG")
wid=$(field window_id "$LOG")
if [ -z "${ff:-}" ]; then
    bad "起播" "首帧没上报（看 $LOG）"
    kill "$PID" 2>/dev/null
    exit 1
fi
ok "起播" "首帧 ${ff}ms wid=${wid}"

pre_hw=$(field hwdec_current "$LOG")
pre_mis=$(field misalignment_px "$LOG")
echo "  挂起前：hwdec=${pre_hw:-?} misalign=${pre_mis:-?}px"
pre_mean=""
if shot "$wid" "$OUT/01-before.png"; then
    pre_mean=$(mean_of "$OUT/01-before.png")
    echo "  挂起前窗口平均亮度：${pre_mean:-?}（纯黑=0；这是对照基线）"
fi

sleep "$BEFORE"
t_wall=$(date +%s)
# 判「真挂起」不能用墙钟单独判：脚本自己 sleep 十几秒墙钟也跳。正确的判别器是
# **墙钟 vs CLOCK_MONOTONIC 的差值**——Linux 的 monotonic 在挂起期间是停的，
# 墙钟照走，所以挂起多久，两者差值就涨多少。
mono() { python3 -c 'import time; print(int(time.monotonic()))' 2>/dev/null || echo ""; }
t_mono=$(mono)

if [ "$DRY" = 1 ]; then
    skip "真挂起" "根因: --dry-run，未真正 suspend"
else
    echo "  == 现在挂起整机（唤醒后本脚本继续跑；若 60s 内没醒，请手动按键唤醒）=="
    if ! systemctl suspend 2>"$OUT/suspend.err"; then
        skip "真挂起" "根因: systemctl suspend 失败（$(head -1 "$OUT/suspend.err")）"
    fi
fi

# 醒来判定：墙钟增量 - 单调时钟增量 ≥ 3s，才算「真的挂起过」。
# --dry-run 时不等：没挂起就没有「醒来」这件事，硬等 600s 只会把干跑变成挂死。
woke=0; wall_gap=0; mono_gap=0
if [ "$DRY" = 1 ]; then
    wall_gap=0; mono_gap=0
else
for _ in $(seq 1 600); do
    now_wall=$(date +%s); now_mono=$(mono)
    wall_gap=$((now_wall - t_wall))
    if [ -n "${now_mono:-}" ]; then
        mono_gap=$((now_mono - t_mono))
        if [ $((wall_gap - mono_gap)) -ge 3 ]; then woke=1; break; fi
    elif [ "$wall_gap" -gt 5 ]; then
        # 没有 python3 时退回弱判据（墙钟跳变），并如实标注判据更弱。
        woke=1; break
    fi
    sleep 1
done
fi
if [ "$woke" = 1 ]; then
    if [ -n "${now_mono:-}" ]; then
        ok "真挂起+唤醒" "墙钟 ${wall_gap}s / 单调 ${mono_gap}s（差值 $((wall_gap - mono_gap))s，单调钟在挂起期间停走 ⇒ 真挂起过）"
    else
        ok "真挂起+唤醒" "墙钟跳变 ${wall_gap}s（无 python3，判据较弱）"
    fi
else
    [ "$DRY" = 1 ] || skip "真挂起" "根因: 墙钟与单调钟同步推进（wall=${wall_gap}s mono=${mono_gap}s）⇒ 没发生真挂起"
fi

# ---------- 唤醒后 ----------
alive_pid=0
kill -0 "$PID" 2>/dev/null && alive_pid=1
if [ "$alive_pid" = 1 ]; then ok "进程存活" "pid=$PID"; else bad "进程存活" "播放器已退出（看 $LOG 尾部）"; fi

win_alive=0
if [ -n "${wid:-}" ] && xwininfo -id "$wid" >/dev/null 2>&1; then win_alive=1; fi
if [ "$win_alive" = 1 ]; then
    ok "窗口存活" "$(xwininfo -id "$wid" | sed -n 's/^  Map State: //p')"
else
    bad "窗口存活" "wid=${wid:-无} 已不存在"
fi

# 唤醒后画面：等 2s 让它重画，抓**窗口自身**像素；再等 2s 抓第二张。
# 判据要同时满足「两张都非黑」+「两帧有像素差」——只看像素差会把「彩条→黑屏」判成「在动」。
sleep 2
post_mean=""; post_mean2=""; ae=""
if shot "$wid" "$OUT/02-after.png"; then
    post_mean=$(mean_of "$OUT/02-after.png")
    sleep 2
    shot "$wid" "$OUT/03-after2.png" || true
    [ -f "$OUT/03-after2.png" ] && post_mean2=$(mean_of "$OUT/03-after2.png")
    echo "  唤醒后窗口平均亮度：${post_mean:-?} → ${post_mean2:-?}（纯黑=0）"
    if [ -f "$OUT/03-after2.png" ] && command -v compare >/dev/null 2>&1; then
        ae=$(compare -metric AE "$OUT/02-after.png" "$OUT/03-after2.png" null: 2>&1 | head -1)
    fi
fi
near_black() { awk -v m="${1:-0}" 'BEGIN{exit !(m <= 0.02)}'; }
if [ -z "$post_mean" ]; then
    skip "唤醒后仍在出画" "根因: 抓不到窗口像素（wid=${wid:-无}）"
elif near_black "$post_mean"; then
    bad "唤醒后仍在出画" "唤醒后第一次抓窗口就是黑的（亮度 $post_mean）"
elif [ -z "$post_mean2" ]; then
    skip "唤醒后仍在出画" "根因: 第二次窗口抓取失败，无法判画面是否在动"
elif near_black "$post_mean2"; then
    bad "唤醒后仍在出画" "2s 后窗口变黑（${post_mean} → ${post_mean2}），画面中断（多为已到 EOF 或渲染停顿）"
elif [ -n "$ae" ] && [ "$ae" != "0" ]; then
    ok "唤醒后仍在出画" "两帧亮度 ${post_mean}/${post_mean2}，2s 像素差 ${ae}px"
elif [ -n "$ae" ]; then
    skip "唤醒后仍在出画" "根因: 两张窗口图像素完全相同（AE=0），静帧素材也会如此，不能据此判出画"
else
    skip "唤醒后仍在出画" "根因: 缺 compare，无法做像素差（亮度 ${post_mean}/${post_mean2}）"
fi

# 播放器自己报的实况（等采样窗口走完再读；期间它一直在抽事件）
for _ in $(seq 1 $((SECS + 30))); do
    grep -q "^REPORT audio_pts_after_${SECS}s=" "$LOG" 2>/dev/null && break
    sleep 1
done
post_hw=$(field "hwdec_current_after_${SECS}s" "$LOG")
drops=$(field "dropped_frames_after_${SECS}s" "$LOG")
apts=$(field "audio_pts_after_${SECS}s" "$LOG")
echo "  唤醒后：hwdec=${post_hw:-?} drops=${drops:-?} audio_pts=${apts:-?}"

# `none` 是「属性读不到」的占位串，不是正常值。之前 [ -n ] 判空会把 none 判成 ✓，
# 掩盖了「播放已停/属性不可用」——这条门禁不再接受 none 作为通过。
if [ -z "${post_hw:-}" ] || [ "$post_hw" = "none" ]; then
    skip "唤醒后仍硬解" "根因: hwdec-current 读不到（实测 ${post_hw:-空}）；属性为空通常表示播放已停或未就绪"
else
    ok "唤醒后仍硬解" "hwdec-current=$post_hw"
fi

# 有声不能只看 current-ao（会话建起来≠PCM 被消费），要看音频时钟是否在走。
if [ -z "${apts:-}" ] || [ "$apts" = "none" ]; then
    skip "唤醒后仍有声" "根因: audio-pts 读不到（实测 ${apts:-空}），无法证明唤醒后音频时钟在走"
elif awk "BEGIN{exit !(${apts:-0} > 0)}"; then
    ok "唤醒后仍有声" "audio-pts=${apts}s（音频时钟在走）"
else
    bad "唤醒后仍有声" "audio-pts=${apts}s（时钟没走，PCM 没被消费）"
fi

# 崩溃标记：唤醒不应留下「上次没有正常退出」
after_crash=$(ls "$CRASH_DIR/history" 2>/dev/null | wc -l)
if [ "$after_crash" -le "$before_crash" ]; then
    ok "无新增崩溃记录" "history $before_crash → $after_crash"
else
    bad "无新增崩溃记录" "history $before_crash → $after_crash（下次启动会弹黄条）"
fi

# 收尾：按 XID 关窗（窗口名/pid 在 WM 收进 frame 后都未必搜得到）
if [ -n "${wid:-}" ]; then xdotool windowclose "$wid" 2>/dev/null || true; fi
sleep 1
kill "$PID" 2>/dev/null || true
wait "$PID" 2>/dev/null || true

printf '\nPASS=%d FAIL=%d SKIP=%d\n' "$PASS" "$FAIL" "$SKIP"
if [ "$FAIL" -gt 0 ]; then
    echo "verdict=FAIL"; exit 1
elif [ "$SKIP" -gt 0 ]; then
    echo "verdict=INCOMPLETE（有 SKIP，不等于通过）"; exit 3
fi
echo "verdict=PASS"; exit 0
