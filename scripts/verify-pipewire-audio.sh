#!/usr/bin/env bash
# S9 音频验收（PipeWire 专项）：验证「mpv → ao=pulse → pipewire-pulse → PipeWire 图 → sink」整链。
#
# 为什么单独一个脚本：
#   packaging/verify-pkg.sh 的第 19 项验的是「桌面现有会话里能出声」。麒麟要用 PipeWire
#   供声时走的是 pipewire-pulse 提供的同一个 PulseAudio socket，那条路径必须单独证明，
#   不能靠「桌面有 pulseaudio」推断。
#
# 设计约束（别"顺手优化"）：
# - 全程私有 XDG_RUNTIME_DIR，绝不动 /run/user/$UID、不 stop 用户已有的 pulseaudio；
#   桌面音频会话在验证前后保持原样（这是能安全跑在用户机上的前提）。
# - sink 用 PipeWire 的 support.null-audio-sink：ALSA 声卡通常被桌面会话独占，
#   去抢只会 device busy；空 sink 足够证明协议链路，且不产生真实声音。
# - 判据有两层，缺一不可：
#     1) current-ao = pulse        —— 客户端连上了 pipewire-pulse（协议层通）
#     2) audio-pts 在推进          —— PCM 真被消费（不是"连上但卡住"）
#   只看第 1 层会在 sink 挂起/underrun 时误判为通过。
set -uo pipefail

# KYSEC 会拦「直接执行改过的 .sh」，本项目的惯例是用 `bash < script` 跑。
# 那种方式下 BASH_SOURCE 是空的，所以不能只靠它定位仓库根目录。
if [ -n "${BASH_SOURCE[0]:-}" ]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
else
    _d=$PWD
    while [ "$_d" != "/" ] && [ ! -f "$_d/src-tauri/Cargo.toml" ]; do _d=$(dirname "$_d"); done
    [ -f "$_d/src-tauri/Cargo.toml" ] || { echo "FAIL  仓库根目录        请在 FluxHub 目录内运行"; exit 1; }
    ROOT=$_d
fi
BIN=${FLUXHUB_AUDIO_BIN:-$ROOT/target/debug/fluxhub}
MEDIA=${FLUXHUB_AUDIO_MEDIA:-$ROOT/build/media/s9_av.mkv}
SECS=${FLUXHUB_AUDIO_SECS:-4}

pass=0; fail=0; skip=0
ok()   { printf 'PASS  %-22s %s\n' "$1" "$2"; pass=$((pass+1)); }
bad()  { printf 'FAIL  %-22s %s\n' "$1" "$2"; fail=$((fail+1)); }
skp()  { printf 'SKIP  %-22s %s\n' "$1" "$2"; skip=$((skip+1)); }
# pactl 一律强制 C locale：中文环境下的字段名是「信宿/静音」，脚本里 grep 英文会全部落空
# （曾经因此把「有 1 条 sink-input」数成 0，属于会误报的坑）。
# 注意：`timeout` 只能执行外部命令，套在函数上会直接报 "failed to run command"，
# 所以超时放在包装函数内部，调用点不要再写 `timeout ... pactl_c`。
pactl_c() { LC_ALL=C timeout 8 pactl "$@"; }
# 桌面会话那个 pulse 服务端（不是私有实例）：显式指定 socket，别依赖 XDG_RUNTIME_DIR。
dpactl() { env -u PULSE_SERVER PULSE_SERVER="unix:$DSOCK" LC_ALL=C timeout 8 pactl "$@"; }
dparec() { env -u PULSE_SERVER PULSE_SERVER="unix:$DSOCK" LC_ALL=C timeout 8 parec "$@"; }
dpacat() { env -u PULSE_SERVER PULSE_SERVER="unix:$DSOCK" LC_ALL=C timeout 8 pacat "$@"; }
# s16le 原始 PCM 的 RMS/peak（0..1）。纯 python 算，不引 numpy。
pcm_rms() {
    python3 - "$1" <<'PY' 2>/dev/null || echo "0 0"
import struct, math, sys, pathlib
try:
    d = pathlib.Path(sys.argv[1]).read_bytes()
except OSError:
    print("0 0"); raise SystemExit
n = len(d) // 2
if n == 0:
    print("0 0"); raise SystemExit
v = struct.unpack("<%dh" % n, d[:n * 2])
print(f"{math.sqrt(sum(x*x for x in v)/n)/32768:.6f} {max(abs(x) for x in v)/32768:.4f}")
PY
}

# ---------- 0. 前置 ----------
for t in pipewire pipewire-pulse pw-cli pactl Xvfb; do
    command -v "$t" >/dev/null 2>&1 || { skp "环境" "缺 $t"; echo "PASS=$pass FAIL=$fail SKIP=$skip"; exit 0; }
done
[ -x "$BIN" ]   || { echo "FAIL  二进制              $BIN 不存在（先 cargo build --bins）"; exit 1; }
[ -f "$MEDIA" ] || { echo "FAIL  测试素材            $MEDIA 不存在"; exit 1; }

RUN=$(mktemp -d /tmp/fh-pw-audio.XXXXXX)
chmod 700 "$RUN"
# 桌面会话的 pulse 服务端地址要先记下来：下面 export XDG_RUNTIME_DIR=$RUN 之后，
# 裸 `pactl` 只会打到私有实例，看不见桌面那张真声卡。
ORIG_XDG=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
DSOCK=$ORIG_XDG/pulse/native
export XDG_RUNTIME_DIR=$RUN PIPEWIRE_RUNTIME_DIR=$RUN

PW_PID=""; PP_PID=""; XV_PID=""; PL_PID=""
# 第二跳会临时取消真卡静音；异常退出也必须还回去，不能只在正常路径恢复。
MUTE_RESTORE=""
cleanup() {
    for p in "$PL_PID" "$PP_PID" "$PW_PID" "$XV_PID"; do
        [ -n "$p" ] && kill "$p" 2>/dev/null
    done
    # pipewire 的 exec 段会拉起 media-session，一并收掉
    pkill -f "pipewire-media-session" 2>/dev/null
    if [ -n "$MUTE_RESTORE" ]; then
        dpactl set-sink-mute @DEFAULT_SINK@ 1 2>/dev/null
        MUTE_RESTORE=""
    fi
    sleep 0.3
    rm -rf "$RUN"
}
trap cleanup EXIT

# pipewire-pulse 侧配置：0.3.19 的 /etc 下没有 pipewire-pulse.conf，
# 缺它时 pulse 自己的 context 拿不到 audioconvert/adapter，建节点会静默失败。
cat > "$RUN/pipewire-pulse.conf" <<'CONF'
properties = { }
spa-libs = {
    audio.convert* = audioconvert/libspa-audioconvert
    support.* = support/libspa-support
}
modules = {
    libpipewire-module-protocol-native = null
    libpipewire-module-client-node = null
    libpipewire-module-client-device = null
    libpipewire-module-adapter = null
    libpipewire-module-metadata = null
}
CONF

# ---------- 1. 起 PipeWire 守护进程 ----------
# 用系统默认配置：自定义配置若去掉 libpipewire-module-access 会让 registry 空转
# （实测 pw-dump 拿不到任何对象），而带上它又会因沙箱检查失败拒客户端。
# 默认配置在本机是可用的，别改。
unset PIPEWIRE_CONFIG_FILE
pipewire > "$RUN/pw.log" 2>&1 &
PW_PID=$!
for _ in $(seq 1 40); do [ -S "$RUN/pipewire-0" ] && break; sleep 0.1; done
if [ -S "$RUN/pipewire-0" ]; then
    ok "pipewire 守护进程" "socket $RUN/pipewire-0（pid $PW_PID）"
else
    bad "pipewire 守护进程" "socket 未出现：$(tail -2 "$RUN/pw.log" | tr '\n' ' ')"
    echo "PASS=$pass FAIL=$fail SKIP=$skip"; exit 1
fi

# ---------- 2. 造一个空 sink ----------
# 注意：`pactl load-module module-null-sink` 在 0.3.19 上返回模块 id 但节点建不出来
# （模块 id 有、sink 列表空）。真正可行的是直接在 daemon 侧建 null-audio-sink 适配器，
# 这也是 media-session 造 "Dummy Output" 的同一条路。
pw-cli create-node adapter \
    '{ factory.name=support.null-audio-sink node.name=fh_null node.description=FluxHub-Null-Sink media.class=Audio/Sink object.linger=1 audio.position=[FL,FR] }' \
    > "$RUN/node.log" 2>&1

PIPEWIRE_CONFIG_FILE=$RUN/pipewire-pulse.conf pipewire-pulse > "$RUN/pp.log" 2>&1 &
PP_PID=$!
export PULSE_SERVER=unix:$RUN/pulse/native
for _ in $(seq 1 40); do [ -S "$RUN/pulse/native" ] && break; sleep 0.1; done

SRV=$(pactl_c info 2>/dev/null | sed -n 's/^Server Name:[[:space:]]*//p')
PROTO=$(pactl_c info 2>/dev/null | sed -n 's/^Server Protocol Version:[[:space:]]*//p')
case "$SRV" in
    *PipeWire*) ok "pipewire-pulse 服务" "$SRV（协议 $PROTO）" ;;
    "")         bad "pipewire-pulse 服务" "pactl info 无响应：$(tail -2 "$RUN/pp.log" | tr '\n' ' ')" ;;
    *)          bad "pipewire-pulse 服务" "连到了非 PipeWire 的服务端：$SRV" ;;
esac

SINKS=$(pactl_c list short sinks 2>/dev/null)
SINK_ID=$(echo "$SINKS" | awk '$2=="fh_null"{print $1; exit}')
if [ -n "${SINK_ID:-}" ]; then
    ok "空 sink 可用" "fh_null=#$SINK_ID $(echo "$SINKS" | awk '$2=="fh_null"{print $4, $5}')"
else
    bad "空 sink 可用" "sink 列表里没有 fh_null：$(echo "$SINKS" | tr '\n' ' ')"
fi

# ---------- 3. 播放并取证 ----------
# 音频不依赖像素，但仍要能开窗；用私有 Xvfb，避免锁屏遮住窗口导致别处的首帧判定失败。
d=""
for n in $(seq 180 219); do
    [ ! -e "/tmp/.X${n}-lock" ] && [ ! -S "/tmp/.X11-unix/X${n}" ] && { d=$n; break; }
done
[ -n "$d" ] || { bad "隔离显示" "找不到空闲 display"; echo "PASS=$pass FAIL=$fail SKIP=$skip"; exit 1; }
Xvfb ":$d" -screen 0 1280x720x24 -nolisten tcp > "$RUN/xvfb.log" 2>&1 &
XV_PID=$!
for _ in $(seq 1 40); do [ -S "/tmp/.X11-unix/X$d" ] && break; sleep 0.1; done

DISPLAY=":$d" FLUXHUB_AUDIO=1 FLUXHUB_REPORT=1 FLUXHUB_REPORT_SECS="$SECS" \
    FLUXHUB_ALLOW_SOFTWARE_GL="${FLUXHUB_ALLOW_SOFTWARE_GL:-1}" \
    timeout $((SECS + 16)) "$BIN" "$MEDIA" > "$RUN/play.log" 2>&1 &
PL_PID=$!

# 播放中抓 sink-input：证明流真的挂在这个 sink 上，而不是"连上服务但没送数据"。
# 必须**轮询**而不是 sleep 3 后单点采样：起播要先解码出首帧，机器忙（例如同时在跑
# cargo test）时 3s 内 sink-input 还没建起来，单点采样会把「慢」记成「没挂上」——
# 本机并发跑全量测试时实测出现过一次假阴性。
APP=""; CORKED=""; BOUND=""; NIN=0
for _ in $(seq 1 40); do
    SIN=$(pactl_c list sink-inputs 2>/dev/null)
    APP=$(echo "$SIN" | sed -n 's/.*application\.name = "\(.*\)"/\1/p' | head -1)
    CORKED=$(echo "$SIN" | sed -n 's/^[[:space:]]*Corked:[[:space:]]*//p' | head -1)
    BOUND=$(echo "$SIN" | awk -v id="${SINK_ID:-none}" '/^[[:space:]]*Sink:[[:space:]]*/{if ($2==id) print "yes"}' | head -1)
    NIN=$(echo "$SIN" | grep -c '^Sink Input #')
    [ -n "$APP" ] && [ "${BOUND:-}" = "yes" ] && break
    kill -0 "$PL_PID" 2>/dev/null || break   # 播放器已退出就别再等
    sleep 0.5
done
if [ -n "$APP" ] && [ "${BOUND:-}" = "yes" ] && [ "${CORKED:-}" != "yes" ]; then
    ok "播放流挂载" "mpv → sink #${SINK_ID}，corked=${CORKED:-?}，sink-input ${NIN} 条"
else
    bad "播放流挂载" "application.name=${APP:-<无>} 挂到=${BOUND:-否} sink-input=${NIN} 条"
fi

# 趁还在播，把 pipewire 图里真正产生的 PCM 录一段下来（第二跳要用它去喂真卡）。
# 采样率跟节点一致（48000），否则 parec 会重采样，电平值不好解释。
timeout 3 parec --device=fh_null.monitor --format=s16le --rate=48000 --channels=2 --raw \
    > "$RUN/hop1.raw" 2>/dev/null
read -r HOP1_RMS HOP1_PEAK <<< "$(pcm_rms "$RUN/hop1.raw")"

wait $PL_PID 2>/dev/null
AO=$(sed -n 's/^REPORT ao_current_after_[0-9]*s=//p' "$RUN/play.log" | head -1)
AP=$(sed -n 's/^REPORT audio_pts_after_[0-9]*s=//p' "$RUN/play.log" | head -1)
CD=$(sed -n 's/^REPORT audio_codec=//p' "$RUN/play.log" | head -1)
DF=$(sed -n 's/^REPORT dropped_frames_after_[0-9]*s=//p' "$RUN/play.log" | head -1)

[ "$AO" = "pulse" ] && ok "音频后端" "current-ao=pulse（经 pipewire-pulse）" \
                    || bad "音频后端" "current-ao=${AO:-<无>}（期望 pulse）"

if [ -n "$AP" ] && awk -v t="$AP" 'BEGIN{exit !(t > 0)}'; then
    ok "PCM 真被消费" "audio-pts=${AP}s / ${SECS}s，codec=${CD:-?}"
else
    bad "PCM 真被消费" "audio-pts=${AP:-<无>}（推进为 0 说明连上了但没出声）"
fi

echo "INFO  参考数值              dropped_frames_after_${SECS}s=${DF:-?}（软件渲染环境下与桌面 pulseaudio 同量级，非 PipeWire 问题）"

# ---------- 4. 真实声卡：两跳桥接，不用 null sink 冒充 ----------
# 一个 null sink 只能证明「mpv → pulse 协议 → pipewire 图」，证明不了「这张卡真的响」。
# 直接让 pipewire 自己开卡在本机做不到：pipewire 0.3.19 没有 alsa-monitor 模块，
# 不会自动发现声卡；手写 `create-node api.alsa.pcm.sink` 要能打开 /dev/snd，
# 而本沙箱里 /dev/snd 根本不存在（mknod 也被拒），真卡由宿主那个 pulseaudio 持有。
#
# 所以验「数据能驱动真卡」，而不是验「pipewire 持有 ALSA 句柄」：
#   跳 1：录 fh_null.monitor —— pipewire 图里真实产生的 PCM（上面 hop1.raw）
#   跳 2：把这段 PCM 原样 pacat 给桌面的**真** sink，同时录它的 monitor —— 真卡上出现同样的波形
# 两跳都有电平才算「接真实声卡」。中间只有一次重采样风险（跳过：两端都是 48k s16le 2ch）。
#
# 副作用与还原：为了让波形出现在 monitor 上必须临时取消静音（原值可能是 yes），
# 验完立刻按原值还原；音量不动（所以第二跳的 RMS 通常小于第一跳，比例≈音量）。
PCMN=$(ls /dev/snd/pcmC*D*p 2>/dev/null | wc -l)
[ "$PCMN" -gt 0 ] && ok "真实声卡节点" "/dev/snd 下 $PCMN 个 playback PCM" \
                  || skp "真实声卡节点" "/dev/snd 不存在或无 playback PCM（沙箱里常见；mknod 也被拒，真卡由宿主 pulseaudio 持有）"

DSINK=$(dpactl list short sinks 2>/dev/null | awk '$2 ~ /^alsa_output/ {print $1" "$2; exit}')
DSINK_NAME=$(printf '%s' "${DSINK:-}" | awk '{print $2}')
if [ -n "${DSINK_NAME:-}" ]; then
    ok "真卡在桌面会话里" "$DSINK_NAME（桌面 pulseaudio 持有 /dev/snd）"
else
    skp "真卡在桌面会话里" "桌面 pulseaudio 不可达（$DSOCK）或没有 alsa_output sink"
fi

if awk -v v="${HOP1_RMS:-0}" 'BEGIN{exit !(v > 0.001)}'; then
    ok "pipewire 侧 PCM" "monitor RMS=$HOP1_RMS peak=$HOP1_PEAK（$(stat -c%s "$RUN/hop1.raw" 2>/dev/null) 字节）"
else
    bad "pipewire 侧 PCM" "monitor RMS=${HOP1_RMS:-0}（图里没产生波形，第二跳无从谈起）"
fi

if [ -n "${DSINK_NAME:-}" ] && awk -v v="${HOP1_RMS:-0}" 'BEGIN{exit !(v > 0.001)}' \
   && command -v pacat >/dev/null 2>&1 && command -v parec >/dev/null 2>&1; then
    OMUTE=$(dpactl list sinks 2>/dev/null | awk '$1=="Mute:"{print $2; exit}')
    OVOL=$(dpactl list sinks 2>/dev/null | sed -n 's/.*front-left: *\([0-9]*\) \/ *\([0-9]*%\) \/ *\([-0-9.]* dB\).*/\2 (\3)/p' | head -1)
    [ "${OMUTE:-no}" = yes ] && MUTE_RESTORE=1
    dpactl set-sink-mute @DEFAULT_SINK@ 0 2>/dev/null
    ( dparec --device="$DSINK_NAME.monitor" --format=s16le --rate=48000 --channels=2 --raw \
          > "$RUN/hop2.raw" 2>/dev/null ) &
    RP=$!
    dpacat --playback --device="$DSINK_NAME" --format=s16le --rate=48000 --channels=2 --raw \
        < "$RUN/hop1.raw" 2>/dev/null
    wait "$RP" 2>/dev/null
    read -r HOP2_RMS HOP2_PEAK <<< "$(pcm_rms "$RUN/hop2.raw")"
    [ "${OMUTE:-no}" = yes ] && { dpactl set-sink-mute @DEFAULT_SINK@ 1 2>/dev/null; MUTE_RESTORE=""; }
    RMUTE=$(dpactl list sinks 2>/dev/null | awk '$1=="Mute:"{print $2; exit}')
    if awk -v v="${HOP2_RMS:-0}" 'BEGIN{exit !(v > 0.0005)}'; then
        ok "真实声卡出声" "真卡 monitor RMS=$HOP2_RMS peak=$HOP2_PEAK（音量 ${OVOL:-?}，第一跳→第二跳 ${HOP1_RMS}→${HOP2_RMS}）"
    else
        bad "真实声卡出声" "真卡 monitor RMS=${HOP2_RMS:-0}（PCM 送出去了但卡上没波形）"
    fi
    if [ "${RMUTE:-}" = "${OMUTE:-}" ]; then
        ok "静音已还原" "mute=${RMUTE:-?}（与验证前一致）"
    else
        bad "静音已还原" "验证前 ${OMUTE:-?}、现在 ${RMUTE:-?}（动过用户的音频状态没还回去）"
    fi
    # 真机（pipewire 自己持有 /dev/snd）的等价做法，留档免得重新摸索：
    #   systemctl --user stop pulseaudio.socket pulseaudio.service
    #   pw-cli create-node adapter '{ factory.name=api.alsa.pcm.sink node.name=fh_real \
    #       api.alsa.path="hw:0,0" object.linger=1 }'
    #   pw-cat --playback --target fh_real <wav>   # 验完 systemctl --user start pulseaudio
else
    skp "真实声卡出声" "缺条件：真卡=${DSINK_NAME:-无}、第一跳 RMS=${HOP1_RMS:-0}、pacat/parec=$(command -v pacat >/dev/null && command -v parec >/dev/null && echo 有 || echo 缺)"
    skp "静音已还原" "未接管真卡，无状态可还原"
fi

echo "PASS=$pass FAIL=$fail SKIP=$skip"
[ "$fail" -eq 0 ]
