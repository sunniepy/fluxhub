#!/bin/bash
# FluxHub 硬解验收（#25 的 hwdec 项）：把「这台机器能不能硬解 H.264/HEVC」验成
# 一组可复查的数值，而不是一句「装了驱动」。
#
# 为什么要单独一个脚本：`probe-hwdec.sh` 只回答「现在解一次是什么后端」，
# 但验收要回答的是**四个不同的问题**，混在一起就会假绿：
#
#   ① 设备节点在不在      —— 环境事实（不在就 SKIP，不是包的缺陷）
#   ② 节点在但驱动起不来  —— 真缺陷（必须 FAIL，不能拿「自动降级」糊过去）
#   ③ 强制后端到底用没用  —— 唯一判据是 mpv 实报 `hwdec-current`，不是命令退出码
#   ④ 硬解不可用时软解还在不在 —— 降级兜底必须仍然出帧，否则「适配」等于没做
#
# 本机（麒麟 V10 SP1 / aarch64 / 无 CAP_MKNOD）实测到的关键事实，脚本据此判读：
#   - 硬解不走 /dev/dri，走 `/dev/vcodec_vdec`（海思 VPU，sysfs 509:0）；
#   - VAAPI 驱动 `/usr/lib/vacore_drv_video.so` 里硬编码这个路径；
#   - 本机 /dev 没有该节点 → `open vcodec_vdec failed,errno:2` → `va_init fail 1`。
#   所以「节点缺失」和「驱动初始化失败」必须分开判，否则会把环境限制记成缺陷，
#   或者把缺陷记成环境限制——两种都发生过。
#
# 共 11 项：节点 2 + 驱动 2 + 真解码 5（HEVC/H.264/软解两次/证据一致）+ 稳定性 2；
# 另有 1 条「SKIP 必须写根因」的自检，只在漏写时计 FAIL。
#
# 用法：
#   bash scripts/verify-hwdec.sh                     # 默认验 vaapi + HEVC/H.264
#   bash scripts/verify-hwdec.sh --hwdec nvdec       # 换后端（NVIDIA 机器）
#   bash scripts/verify-hwdec.sh --media x.mp4       # HEVC 素材换一份
#   bash scripts/verify-hwdec.sh --out /tmp/hw       # 证据目录
#
# 退出码：0 = 全过；1 = 有 FAIL；3 = 没验完（有 SKIP，**不等于通过**）
set -u

# 仓库根：本项目惯例是 `bash -s -- <参数> < script`（KYSEC 拦 `bash <path>`），
# 这时 $0 是 "bash"、BASH_SOURCE 为空，不能靠 dirname 推，只能靠 PWD。
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
elif [ -f "$PWD/scripts/probe-hwdec.sh" ]; then
    REPO=$PWD
else
    REPO=$(cd "$PWD/.." && pwd)
fi
[ -f "$REPO/scripts/probe-hwdec.sh" ] || { echo "请在仓库根目录运行（REPO=$REPO）" >&2; exit 2; }

HWDEC=${FLUXHUB_HWDEC:-vaapi}
OUT=${FLUXHUB_HWDEC_OUT:-/tmp/fluxhub-hwdec}
MEDIA_HEVC="$REPO/build/media/s2d_hevc.mp4"
MEDIA_H264="$REPO/build/media/s2d_h264.mp4"
FRAMES=${FLUXHUB_HWDEC_FRAMES:-6}

while [ $# -gt 0 ]; do
    case "$1" in
        --hwdec) HWDEC=${2:?--hwdec 需要后端名}; shift ;;
        --media) MEDIA_HEVC=${2:?--media 需要文件}; shift ;;
        --out) OUT=${2:?--out 需要目录}; shift ;;
        -h|--help) sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "未知参数: $1" >&2; exit 2 ;;
    esac
    shift
done

mkdir -p "$OUT"
rm -f "$OUT"/*.log 2>/dev/null
PROBE="$OUT/probe.txt"
: >"$PROBE"

PASS=0; FAIL=0; SKIP=0; SELFCHECK=0
ok()   { PASS=$((PASS+1)); printf '  \033[32m✓\033[0m %-24s %s\n' "$1" "${2:-}"; }
bad()  { FAIL=$((FAIL+1)); printf '  \033[31m✗\033[0m %-24s %s\n' "$1" "${2:-}"; }
# SKIP 必须自带「根因:」，否则脚本自己判自己不诚实（下面 skip() 里做）。
skip() {
    SKIP=$((SKIP+1)); printf '  \033[33m-\033[0m %-24s %s\n' "$1" "${2:-}"
    case "${2:-}" in *"根因:"*) ;; *) SELFCHECK=1 ;; esac
}
note() { printf '%s\n' "$*" >>"$PROBE"; printf '      %s\n' "$*"; }

# ldconfig 一行里库名会出现两次（soname + 路径），grep -o 会把两个都打出来，
# 直接取该行最后一个字段（路径）最省事。函数必须先定义后使用（bash 不做提升）。
libva_path() { ldconfig -p 2>/dev/null | awk '/libva\.so\.2 /{print $NF; exit}'; }

echo "== FluxHub 硬解验收（hwdec=$HWDEC，证据 $OUT）=="

# ────────────────────────────────────────────────────────────────
# 0. 环境取证：先把「这台机器到底有什么」写进 probe.txt。
#    这一段不计数——它是判读的输入，不是结论。
# ────────────────────────────────────────────────────────────────
note "host: $(uname -srm)"
note "libva: $(libva_path)"
note "mpv: $(mpv --version 2>/dev/null | head -1)"
note "LIBVA_DRIVER_NAME=${LIBVA_DRIVER_NAME:-<未设置>}"
note "caps: $(grep -E '^CapEff|^NoNewPrivs|^Seccomp:' /proc/self/status | tr '\n' ' ')"

# /dev/dri 里的真实节点（渲染/显示；**不是**硬解节点，别混）
if [ -d /dev/dri ]; then
    note "/dev/dri: $(ls /dev/dri 2>/dev/null | tr '\n' ' ')"
else
    note "/dev/dri: 不存在"
fi

# 硬解节点：一律从 sysfs 反查，不在脚本里写死名字。
# 原因：本机驱动 open 的是 `/dev/vcodec_vdec`，而 probe-hwdec.sh 原来猜的
# `/dev/vcodec`、`/dev/vdec` 都不对；写死清单等于「用错误的期望去判环境」。
hw_expect() {
    local d dev name
    for d in /sys/class/vdec_class/*; do
        [ -r "$d/dev" ] || continue
        dev=$(cat "$d/dev" 2>/dev/null)
        name=$(sed -n 's/^DEVNAME=//p' "$d/uevent" 2>/dev/null)
        [ -n "$dev" ] && [ -n "$name" ] && printf '%s %s\n' "$name" "$dev"
    done | sort -u
}
EXPECT=$(hw_expect)
if [ -n "$EXPECT" ]; then
    while read -r name dev; do
        note "sysfs 硬解设备: /dev/$name (dev=$dev)"
    done <<<"$EXPECT"
else
    note "sysfs 硬解设备: 无（/sys/class/vdec_class 为空或不存在）"
fi
for d in /sys/class/drm/renderD*; do
    [ -e "$d/dev" ] && note "sysfs 渲染设备: $(basename "$d") (dev=$(cat "$d/dev"))"
done

# mknod 能力实测：节点缺失时，得说清「是没权限造，还是内核里根本没有」。
# 这两种都是环境，但排障动作完全不同。
MKNOD_NOTE=未测
if [ -d /dev ] && [ -w /dev ]; then
    if mknod /dev/.fluxhub_mknod_probe c 1 3 2>/dev/null; then
        rm -f /dev/.fluxhub_mknod_probe
        MKNOD_NOTE="可创建（有 CAP_MKNOD）"
    else
        MKNOD_NOTE="被拒绝（无 CAP_MKNOD；CapEff=$(awk '/^CapEff/{print $2}' /proc/self/status)）"
    fi
fi
note "mknod 设备节点: $MKNOD_NOTE"

# ────────────────────────────────────────────────────────────────
# 1. 设备节点（2 项）
# ────────────────────────────────────────────────────────────────
# 判「节点是否真的是那个设备」不能只看存在性：一个指向 /dev/null 的符号链接
# 同样能 open 成功（实测 open rc=0，ioctl ENOTTY）。所以比 st_rdev 与 sysfs 的 dev。
dev_of_stat() { # $1=path → "major:minor"（十进制，与 sysfs 同口径）
    local t T
    read -r t T <<<"$(stat -c '%t %T' "$1" 2>/dev/null)" || return 1
    [ -n "$t" ] || return 1
    echo "$((16#$t)):$((16#$T))"
}

# 1.1 渲染节点（EGL / 主路径用；与硬解是两件事，但要一起看，否则会把
#     「/dev/dri 缺失」当成「硬解不能做」，实际硬解走 vcodec_vdec）
DRI_OK=0
for n in /dev/dri/renderD*; do
    [ -e "$n" ] || continue
    if [ -c "$n" ]; then DRI_OK=1; break; fi
done
if [ "$DRI_OK" = 1 ]; then
    ok "渲染节点 /dev/dri" "$(ls /dev/dri | tr '\n' ' ')"
else
    skip "渲染节点 /dev/dri" "根因: /dev/dri 不存在或无可用的 renderD*；主路径（EGL）不可用与硬解是两件事，本项只记录渲染侧事实"
fi

# 1.2 硬解节点：逐个比对 sysfs 期望
# 三态很关键：missing（真没有节点＝环境）与 fake（有节点但不是那个设备＝被骗/udev 错）
# 在后续判读里必须分开——把 fake 当 missing 去 SKIP，等于用假节点换一张「未验证」的通行证。
HW_NODE_OK=0; HW_NODE_NAME=; HW_NODE_STATE=nosys
if [ -n "$EXPECT" ]; then
    HW_NODE_STATE=missing
    while read -r name dev; do
        p="/dev/$name"
        if [ ! -e "$p" ]; then
            skip "硬解节点 /dev/$name" "根因: sysfs 有 dev=$dev 但 /dev 无节点；$MKNOD_NOTE"
            continue
        fi
        if [ ! -c "$p" ]; then
            bad "硬解节点 /dev/$name" "存在但不是字符设备（$(stat -c %F "$p")）——假节点会让「open 成功」看起来很绿"
            HW_NODE_STATE=fake
            continue
        fi
        got=$(dev_of_stat "$p")
        if [ "$got" != "$dev" ]; then
            bad "硬解节点 /dev/$name" "st_rdev=$got 与 sysfs dev=$dev 不一致——udev 规则错或节点被人替换"
            HW_NODE_STATE=fake
            continue
        fi
        HW_NODE_OK=1; HW_NODE_NAME=$name; HW_NODE_STATE=ok
        ok "硬解节点 /dev/$name" "c $dev 与 sysfs 一致"
    done <<<"$EXPECT"
else
    skip "硬解节点" "根因: /sys/class/vdec_class 无设备——内核没注册硬解器（或不是海思 VPU 方案），不是节点权限问题"
fi

# ────────────────────────────────────────────────────────────────
# 2. VAAPI 驱动（2 项）
# ────────────────────────────────────────────────────────────────
DRV=""
for c in /usr/lib/vacore_drv_video.so /usr/lib/*/dri/vacore_drv_video.so \
         /usr/lib/*/dri/${HWDEC}_drv_video.so /usr/lib/dri/${HWDEC}_drv_video.so; do
    [ -f "$c" ] && { DRV=$c; break; }
done
if [ -n "$DRV" ]; then
    ok "VAAPI 驱动" "$DRV（$(stat -c '%s' "$DRV") 字节）"
    # 驱动要 open 的设备路径直接从二进制里读，比任何文档都准。
    devs=$(strings -a "$DRV" 2>/dev/null | grep -E '^/dev/' | sort -u | tr '\n' ' ')
    [ -n "$devs" ] && note "驱动内硬编码设备路径: $devs"
else
    skip "VAAPI 驱动" "根因: 未找到 ${HWDEC} 的 *_drv_video.so；后端没装，与本机节点无关"
fi

LIBVA=$(libva_path)
if [ -n "$LIBVA" ]; then
    ok "libva 已加载" "$LIBVA"
else
    bad "libva 已加载" "ldconfig 里没有 libva.so.2——mpv 的 vaapi 后端必然起不来"
fi

# ────────────────────────────────────────────────────────────────
# 3. 真解码（4 项）
# ────────────────────────────────────────────────────────────────
# 判据只有一条来源：mpv 自己报的 `hwdec-current`。
# 不用退出码（软解同样 exit 0）、不用 video-format（copy 模式下已是软格式）、
# 不用「节点存在」（节点在但驱动坏是最常见的真缺陷）。
HW_LIST="vaapi vaapi-copy nvdec nvdec-copy vdpau vdpau-copy drm drm-copy cuda cuda-copy videotoolbox videotoolbox-copy"
is_hw() { case " $HW_LIST " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

# copy 变体：直接模式要求 vo 支持硬件帧，`--vo=null` 下会被 mpv 判为不可用，
# 于是真机也会报 hwdec=no——那是验收脚本自己的坑，不是机器的坑。
copy_variant() {
    case "$1" in
        *-copy) echo "$1" ;;
        *) echo "$1-copy" ;;
    esac
}
HWCOPY=$(copy_variant "$HWDEC")

# $1=label $2=hwdec $3=media → 打印 "hwdec|fmt"；日志落 $OUT/$1.log
run_mpv() {
    local label=$1 hw=$2 media=$3
    timeout 120 mpv --no-config --vo=null --ao=null --hwdec="$hw" \
        --frames="$FRAMES" \
        --term-playing-msg='RESULT hwdec=${hwdec-current} fmt=${video-format}' \
        "$media" >"$OUT/$label.log" 2>&1
    local hw_cur fmt
    hw_cur=$(sed -n 's/^RESULT hwdec=\([^ ]*\).*/\1/p' "$OUT/$label.log" | tail -1)
    fmt=$(sed -n 's/^RESULT hwdec=[^ ]* fmt=\(.*\)$/\1/p' "$OUT/$label.log" | tail -1)
    printf '%s|%s\n' "${hw_cur:-MISSING}" "${fmt:-?}"
}

# 节点缺失的证据链：不是「ls 看不到就 SKIP」，而是实跑一次，让驱动自己说原因。
# 这样 SKIP 的根因来自日志，不是来自推测。
va_err() { # $1=log → 归一化的失败原因
    if grep -q 'open vcodec_vdec failed' "$1" 2>/dev/null; then echo "vcodec_vdec 打开失败"; return; fi
    if grep -q 'Failed to initialize VAAPI' "$1" 2>/dev/null; then echo "VAAPI 初始化失败"; return; fi
    if grep -q 'va_init fail' "$1" 2>/dev/null; then echo "va_init 失败"; return; fi
    if grep -q 'libvdpau' "$1" 2>/dev/null; then echo "VDPAU 后端缺失"; return; fi
    echo "无相关错误行"
}

# 3.1 / 3.2：HEVC 与 H.264 各一次（copy 模式，与 vo 无关）
declare -A R
for spec in "hevc_hwdecode|$MEDIA_HEVC" "h264_hwdecode|$MEDIA_H264"; do
    label=${spec%%|*}; media=${spec#*|}
    if [ ! -f "$media" ]; then
        skip "$label" "根因: 素材不存在 $media"
        continue
    fi
    r=$(run_mpv "$label" "$HWCOPY" "$media")
    hw_cur=${r%%|*}; fmt=${r##*|}
    R[$label]=$hw_cur
    # 第二证据：mpv 的 vd 模块会打 `Using hardware decoding (xxx).`
    used=$(grep -c 'Using hardware decoding' "$OUT/$label.log" 2>/dev/null || echo 0)
    if is_hw "$hw_cur"; then
        if [ "$used" -ge 1 ] && grep -q "Using hardware decoding ($hw_cur)" "$OUT/$label.log"; then
            ok "$label" "hwdec-current=$hw_cur fmt=$fmt（日志同时确认 Using hardware decoding）"
        else
            bad "$label" "hwdec-current=$hw_cur 但日志没有对应的 Using hardware decoding —— 两个证据打架，不许放行"
        fi
    else
        why=$(va_err "$OUT/$label.log")
        if [ "$HW_NODE_STATE" = ok ]; then
            # 节点是真的、st_rdev 也对，仍起不来 → 这是适配缺陷（权限/组/内核 ABI/驱动版本）
            bad "$label" "节点在但硬解没起来：hwdec-current=$hw_cur，$why（看 $OUT/$label.log）"
        elif [ "$HW_NODE_STATE" = fake ]; then
            # 节点存在但根本不是那个设备（symlink→/dev/null 就是这种，open 会成功、ioctl ENOTTY）。
            # 这种情况**不许** SKIP：环境没问题，是有东西在冒充。
            bad "$label" "节点是假的（见上一条）却报 hwdec-current=$hw_cur，$why——先查 udev 规则/是否被人替换"
        elif [ "$HW_NODE_STATE" = missing ]; then
            skip "$label" "根因: 实跑 hwdec-current=$hw_cur，$why；sysfs 有设备但 /dev 无节点；$MKNOD_NOTE"
        else
            # 既没节点也没 sysfs 设备，还报了个说不清的原因 → 不许 SKIP 糊过去
            bad "$label" "hwdec-current=$hw_cur 且无设备节点，但失败原因无法归因（$why）——先查驱动，别当环境放行"
        fi
    fi
done

# 3.3 软解兜底：硬解不可用时，软解必须仍然能解。
#     这一项在**任何**机器上都应该有结论；它不过，说明问题不在硬解而在解码链本身。
soft_ok=1
for spec in "soft_hevc|$MEDIA_HEVC" "soft_h264|$MEDIA_H264"; do
    label=${spec%%|*}; media=${spec#*|}
    [ -f "$media" ] || { soft_ok=0; skip "$label" "根因: 素材不存在 $media"; continue; }
    r=$(run_mpv "$label" no "$media")
    hw_cur=${r%%|*}; fmt=${r##*|}
    # 软解判据：hwdec-current=no 且确实解出了帧（mpv 打了 VO/[null] 与视频参数）
    if [ "$hw_cur" = no ] && grep -q 'VO: \[null\]' "$OUT/$label.log"; then
        ok "$label" "软解出帧 fmt=$fmt（硬解不可用时这条必须成立）"
    else
        soft_ok=0
        bad "$label" "软解也没出帧（hwdec-current=${hw_cur}）——问题在解码链，不在硬解"
    fi
done
[ "$soft_ok" = 1 ] || note "警告：软解兜底不成立，硬解项的任何 PASS 都不可信"

# 3.4 证据一致性：hwdec-current 说硬件，日志却报 VAAPI 错误 → 自相矛盾
#     （这类矛盾在真机上通常意味着「报了硬解但每帧都在 copy/重建」，画质与时序都会坏）
contra=0
for label in hevc_hwdecode h264_hwdecode; do
    [ -f "$OUT/$label.log" ] || continue
    hw_cur=${R[$label]:-}
    if is_hw "$hw_cur" && grep -qE 'va_init fail|Failed to initialize' "$OUT/$label.log"; then
        bad "证据一致性 $label" "报了 hwdec=$hw_cur 但日志里有初始化失败行——不许采信"
        contra=1
    fi
done
[ "$contra" = 0 ] && ok "证据一致性" "hwdec-current 与日志无矛盾"

# 旁路硬解（不计数，只记录）：麒麟的 ffmpeg 带 OMX（hisi）解码组件，
# mpv 的 hwdec-current **不认**它。本机实测：VAAPI 失败后 ffmpeg 会自动尝试
# hevc_omx_dec（日志 OMX.hisi.video.decoder.hevc），再因缺设备/缺配置失败。
# 若真机上 OMX 起来了，hwdec-current 仍可能是 no —— 只看它就会错误地得出
# 「这台机完全不能硬解」。所以把它记下来，别让判据的盲区变成结论。
if grep -q 'OMX\.hisi\.video\.decoder' "$OUT/hevc_hwdecode.log" 2>/dev/null; then
    note "旁路硬解：日志出现 OMX.hisi.video.decoder.hevc（mpv 的 hwdec-current 不计入 OMX）"
    if [ -r /etc/k-config/kr-gralloc.cfg ]; then
        note "  OMX 配置 /etc/k-config/kr-gralloc.cfg 存在"
    else
        note "  OMX 配置 /etc/k-config/kr-gralloc.cfg 不存在（本机实测 OMX 在 VCodecBuffer::Init 就失败）"
    fi
fi

# ────────────────────────────────────────────────────────────────
# 4. 稳定性（仅硬解成立才有意义，2 项）
# ────────────────────────────────────────────────────────────────
if [ "${R[hevc_hwdecode]:-}" != "" ] && is_hw "${R[hevc_hwdecode]:-}"; then
    r=$(run_mpv "hevc_repeat" "$HWCOPY" "$MEDIA_HEVC")
    hw2=${r%%|*}
    if [ "$hw2" = "${R[hevc_hwdecode]}" ]; then
        ok "hevc_repeat_stable" "两次都是 $hw2（不是偶发选中）"
    else
        bad "hevc_repeat_stable" "第一次 ${R[hevc_hwdecode]}，第二次 $hw2 —— 后端选择不稳定"
    fi
    if grep -qE 'va_init fail|Failed to initialize|Using software decoding' "$OUT/hevc_repeat.log"; then
        bad "no_fallback_on_success" "硬解成功那次仍有失败/软解行，说明中途回退过"
    else
        ok "no_fallback_on_success" "日志里没有初始化失败或软解回退"
    fi
else
    skip "hevc_repeat_stable" "根因: 首次 HEVC 就未走硬解（hwdec-current=${R[hevc_hwdecode]:-未跑}），重复一次也只会得到同一个软解结果"
    skip "no_fallback_on_success" "根因: 同上，没有硬解成功路径可验"
fi

# ────────────────────────────────────────────────────────────────
# 5. 汇总
# ────────────────────────────────────────────────────────────────
# 自检：SKIP 行必须都写了根因。少写一条就说明脚本自己在「糊过去」。
if [ "$SELFCHECK" = 1 ]; then
    bad "SKIP 必须写根因" "有 SKIP 没写「根因:」——未验证不等于通过，也不等于没发生"
fi

echo
printf 'PASS=%d FAIL=%d SKIP=%d\n' "$PASS" "$FAIL" "$SKIP"
if [ "$FAIL" -gt 0 ]; then
    echo "verdict=FAIL（有真缺陷，见上）"
    exit 1
elif [ "$SKIP" -gt 0 ]; then
    # 关键：有 SKIP 就不能返回 0。硬解最容易「因为没节点而全绿」，
    # 退出码必须让 CI 区分「验过且过」与「没验成」。
    echo "verdict=INCOMPLETE（$SKIP 项未验，不等于通过；根因见上）"
    exit 3
else
    echo "verdict=PASS（$PASS 项全过）"
    exit 0
fi
