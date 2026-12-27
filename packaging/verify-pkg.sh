#!/usr/bin/env bash
# S9 打包验收：证明「麒麟包可安装运行」，并且把每一项都变成可复查的证据。
#
# 用法（KYSEC 会拦直接执行改过的 .sh）：
#   bash packaging/verify-pkg.sh
#   PACK_DEB=packaging/out/fluxhub_0.6.0-1_arm64.deb bash < packaging/verify-pkg.sh
#
# 为什么不是 `dpkg -i`：本机 sudo 的属主是 nobody 且缺 setuid，拿不到 root；
# 沙箱内核又拒绝 chown/utime，所以 `dpkg --instdir=... --force-not-root` 也走不通
# （dpkg-deb 解 control 时 chown 报 EINVAL）。这里用等价且更严格的方式：
#   1) 包元数据与清单逐条核对（dpkg-deb -I / -c）；
#   2) 按包内记录的原样解包（fsys-tarfile，不丢权限与路径）；
#   3) 直接跑解包出来的二进制，验证动态库、mpv、X11 全通。
# 三条都过，等价于「装到系统上能起来」；真正落盘装到 /usr 留给有 root 的机器。
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]:-$PWD/packaging/verify-pkg.sh}")/.." && pwd)
cd "$ROOT"

PASS=0
FAIL=0
SKIP=0
declare -a ROWS

ok()   { PASS=$((PASS+1)); ROWS+=("PASS|$1|$2"); }
bad()  { FAIL=$((FAIL+1)); ROWS+=("FAIL|$1|$2"); }
skip() { SKIP=$((SKIP+1)); ROWS+=("SKIP|$1|$2"); }

# 起一个隔离 Xvfb，可用号写进 XDISPLAY，进程号写进 XVFB_PID。
#
# 为什么号是动态找的、不是写死 :197：这台机器上常有多个会话同时占着 Xvfb
# （:90/:152/:162/:197…）。固定号被占时 Xvfb 直接退出（"Server is already active"），
# 而 DISPLAY 仍指向那个号 → 播放器起不了窗口 → 一行 REPORT 都打不出来，
# 验收却被记成「没声音」，误判成播放器/打包的问题。所以逐号试并确认 socket 真的出现。
# 「:N 上真的有活着的 X server 吗」——必须真握手，不能只看 socket 在不在。
# /tmp/.X11-unix/X* 上常留着一堆**残留 socket**（之前的 Xvfb 被 kill 后没清干净，
# 本机就有 X152/X153/X162/X165/X166/X167 六个）。只看 `-S` 会把残留 socket 当成
# 可用显示，播放器一 connect 就是 `E_S2D_X11: connect: Broken pipe`，
# 验收却被记成「没声音 / 网络源播不了」——和 display 号被占是同一类假阴性。
xvfb_ready() {
    if command -v xdpyinfo >/dev/null 2>&1; then
        DISPLAY="$1" timeout 5 xdpyinfo >/dev/null 2>&1
    else
        [ -S "/tmp/.X11-unix/X${1#:}" ]
    fi
}

# start_xvfb [几何尺寸]：默认 800x600（播放器窗口会自适应），
# 但要截 GUI 时必须给足屏幕——`fluxhub_ui` 的主窗是 1120x760，
# 屏幕比它小时窗口会被裁到屏幕大小、超出部分不落 drawable，
# 截出来就是**纯色**（本机实测 800x600 下 std=0，换 1440x900 才 std=0.31）。
start_xvfb() {
    XDISPLAY=""
    XVFB_DISPLAY=""
    command -v Xvfb >/dev/null 2>&1 || return 0
    local geo=${1:-800x600x24}
    local n=197 pid i
    while [ "$n" -lt 260 ]; do
        if [ ! -e "/tmp/.X11-unix/X$n" ] && [ ! -e "/tmp/.X$n-lock" ]; then
            Xvfb ":$n" -screen 0 "$geo" >/dev/null 2>&1 &
            pid=$!
            for i in 1 2 3 4 5 6 7 8 9 10; do
                [ -S "/tmp/.X11-unix/X$n" ] && break
                sleep 0.3
            done
            if [ -S "/tmp/.X11-unix/X$n" ] && xvfb_ready ":$n"; then
                XDISPLAY=":$n"
                XVFB_DISPLAY=":$n"
                XVFB_PID=$pid
                return 0
            fi
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
        n=$((n+1))
    done
}

stop_xvfb() {
    [ -n "${XVFB_PID:-}" ] || return 0
    kill "$XVFB_PID" 2>/dev/null || true
    wait "$XVFB_PID" 2>/dev/null || true
    # 等 socket 真的消失再还号：残留 socket 会让下一次 start_xvfb 误判。
    if [ -n "${XVFB_DISPLAY:-}" ]; then
        local i=0
        while [ -e "/tmp/.X11-unix/X${XVFB_DISPLAY#:}" ] && [ "$i" -lt 20 ]; do
            sleep 0.1
            i=$((i+1))
        done
    fi
    XVFB_PID=""
    XVFB_DISPLAY=""
}

DEB=${PACK_DEB:-$(ls -1t packaging/out/*.deb 2>/dev/null | head -1)}
if [ -z "${DEB:-}" ] || [ ! -f "$DEB" ]; then
    echo "找不到 .deb；先跑：FLUXHUB_PKG_WHAT=deb bash < packaging/build-pkg.sh" >&2
    exit 1
fi
echo "验收对象：$DEB"
echo "本机：$(uname -m) / $(. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME") / glibc $(ldd --version 2>/dev/null | head -1 | awk '{print $NF}')"

WORK=$(mktemp -d /tmp/fluxhub-pkg.XXXXXX)
# 静音还原必须写进 EXIT trap，而不是只在正常路径上做一次：
# 这一项会临时取消用户默认输出的静音（否则 monitor 上拿到的是精确的 0），
# 中途被 kill / 超时 / 任何提前 exit 都会跳过「后面那行恢复」，
# 结果是用户的机器被验完留下一个不静音的桌面。
MUTE_RESTORE=""
restore_mute() {
    [ -n "$MUTE_RESTORE" ] || return 0
    pactl set-sink-mute @DEFAULT_SINK@ 1 2>/dev/null
    MUTE_RESTORE=""
}
trap 'restore_mute; rm -rf "$WORK"; [ -n "${XVFB_PID:-}" ] && kill "$XVFB_PID" 2>/dev/null' EXIT
trap 'exit 130' INT TERM HUP

# ---------- 1. 元数据 ----------
INFO=$(dpkg-deb -I "$DEB" 2>/dev/null)
field() { echo "$INFO" | sed -n "s/^ *$1: *//p" | head -1; }

PKG=$(field Package); VER=$(field Version); ARCH=$(field Architecture)
DEPS=$(field Depends); ISIZE=$(field Installed-Size)

[ "$PKG" = "fluxhub" ] && ok "包名" "$PKG" || bad "包名" "期望 fluxhub，实际 '$PKG'"

case "$VER" in
    [0-9]*-[0-9]*) ok "版本" "$VER" ;;
    *) bad "版本" "'$VER' 不是 上游版本-Debian修订 的形式" ;;
esac

[ "$ARCH" = "$(dpkg --print-architecture)" ] \
    && ok "架构" "$ARCH（与本机一致）" \
    || bad "架构" "包是 $ARCH，本机是 $(dpkg --print-architecture)"

[ -n "$ISIZE" ] && [ "$ISIZE" -gt 0 ] 2>/dev/null \
    && ok "Installed-Size" "${ISIZE} KiB" || bad "Installed-Size" "缺失或非数字：'$ISIZE'"

# ---------- 2. 依赖在本机可满足 ----------
MISSING=""
for d in $(echo "$DEPS" | tr ',' '\n' | sed 's/([^)]*)//g' | tr -d ' '); do
    [ -z "$d" ] && continue
    if ! dpkg -s "$d" >/dev/null 2>&1; then
        MISSING="$MISSING $d"
    fi
done
[ -z "$MISSING" ] \
    && ok "运行时依赖" "$DEPS（本机全部已装）" \
    || bad "运行时依赖" "缺:$MISSING"

# ---------- 3. 文件清单 ----------
LIST=$(dpkg-deb -c "$DEB" 2>/dev/null)
BADOWN=$(echo "$LIST" | awk '$2 !~ /^root\/root$/ {print $6}' | head -5)
BADPERM=$(echo "$LIST" | awk '$1 ~ /^d/ && $1 != "drwxr-xr-x" {print $1" "$6}' | head -5)
GOODPERM=$(echo "$LIST" | awk '$1 ~ /^-/ && $1 !~ /^-rwxr-xr-x$/ && $1 !~ /^-rw-r--r--$/ {print $1" "$6}' | head -5)

[ -z "$BADOWN" ] && ok "属主" "全部 root:root" || bad "属主" "非 root: $(echo $BADOWN)"
[ -z "$BADPERM" ] && ok "目录权限" "全部 0755" || bad "目录权限" "$(echo $BADPERM)"
[ -z "$GOODPERM" ] && ok "文件权限" "0755/0644 两档" || bad "文件权限" "$(echo $GOODPERM)"

DANGER=$(echo "$LIST" | grep -E '\.\./|^l' | head -5)
[ -z "$DANGER" ] && ok "路径安全" "无 ../、无符号链接" || bad "路径安全" "$(echo $DANGER)"

# 与安装树逐条对照：包内容必须和 packaging/out/stage 完全一致
STAGE=packaging/out/stage
if [ -d "$STAGE" ]; then
    A=$(dpkg-deb -c "$DEB" 2>/dev/null | awk '$1 ~ /^-/ {sub(/^\./,"",$6); print $6}' | sort)
    B=$(cd "$STAGE" && find . -type f | sed 's|^\./|/|' | sort)
    # 沙箱不保证支持 <(...) 进程替换，用临时文件比，稳。
    printf '%s\n' "$A" > "$WORK/.deb.list"
    printf '%s\n' "$B" > "$WORK/.stage.list"
    if cmp -s "$WORK/.deb.list" "$WORK/.stage.list"; then
        ok "清单一致性" "deb 与安装树 $(echo "$A" | wc -l) 个文件逐条相同"
    else
        bad "清单一致性" "差异：$(diff "$WORK/.deb.list" "$WORK/.stage.list" | head -6 | tr '\n' ' ')"
    fi
else
    skip "清单一致性" "安装树不在（先跑 build-pkg.sh）"
fi

# ---------- 4. 解包后真跑 ----------
if dpkg-deb --fsys-tarfile "$DEB" 2>/dev/null | tar -x -m --no-same-owner -C "$WORK" 2>/dev/null; then
    ok "解包" "$WORK（按包内结构还原）"
else
    bad "解包" "fsys-tarfile 失败"
fi

BIN=$WORK/usr/bin/fluxhub_ui
if [ -x "$BIN" ]; then
    ok "可执行位" "usr/bin/fluxhub_ui 可直接执行"
else
    bad "可执行位" "解包后没有执行权限"
fi

NOTFOUND=$(ldd "$BIN" 2>/dev/null | grep -c "not found")
[ "$NOTFOUND" -eq 0 ] \
    && ok "动态依赖" "ldd 无 not found（$(ldd "$BIN" 2>/dev/null | wc -l) 个库）" \
    || bad "动态依赖" "$NOTFOUND 个库找不到"

# 真跑 headless 入口：能走到「没有可播放的媒体」说明 libmpv/EGL/X11 全链路可用
OUT=$("$WORK/usr/bin/fluxhub" /nonexistent.mkv 2>&1)
if echo "$OUT" | grep -q "没有可播放的媒体"; then
    ROUTE=$(echo "$OUT" | sed -n 's/.*render route: \([^|]*\)|.*/\1/p' | head -1 | sed 's/ *$//')
    ok "二进制可运行" "启动到参数校验，选路=$ROUTE"
else
    bad "二进制可运行" "$(echo "$OUT" | head -2 | tr '\n' ' ')"
fi

# ---------- 4.5 依赖可解析（apt 模拟安装）----------
# dpkg-shlibdeps 只保证 soname → 包名的映射对，不保证这个包名在当前发行版的仓库里
# 真的存在、版本约束真的能满足（麒麟上 `libmpv1` 与 `libmpv2` 就是两个包）。
# 「deb 能装」最常见的死法是 Depends 指向不存在的包，而本机开发时库都在、看不出来。
# apt 的模拟求解器能在不碰系统的前提下回答：只给这一个 deb，依赖能不能解出来。
if command -v apt-get >/dev/null 2>&1; then
    # apt 只把带路径分隔符的参数当文件，且要求是绝对路径才不会退化成「按包名找」
    DEBABS=$(cd "$(dirname "$DEB")" && pwd)/$(basename "$DEB")
    ASIM=$(LC_ALL=C timeout 120 apt-get -y -s install "$DEBABS" 2>&1)
    if echo "$ASIM" | grep -q '^Inst fluxhub '; then
        if echo "$ASIM" | grep -qiE 'unmet dependencies|is not installable|is not going to be installed|Depends: .*but '; then
            bad "依赖可解析" "$(echo "$ASIM" | grep -iE 'Depends:|unmet' | head -2 | tr '\n' ' ')"
        else
            ok "依赖可解析" "apt 模拟安装：只装 fluxhub，无未满足依赖"
        fi
    else
        bad "依赖可解析" "apt 没有给出 Inst fluxhub：$(echo "$ASIM" | tail -2 | tr '\n' ' ')"
    fi
else
    skip "依赖可解析" "本机无 apt-get（非 deb 系）"
fi

# ---------- 5. 桌面入口 ----------
if [ -f "$WORK/usr/share/applications/fluxhub.desktop" ]; then
    if command -v desktop-file-validate >/dev/null 2>&1; then
        if desktop-file-validate "$WORK/usr/share/applications/fluxhub.desktop" 2>/dev/null; then
            ok "desktop 文件" "desktop-file-validate 通过"
        else
            bad "desktop 文件" "$(desktop-file-validate "$WORK/usr/share/applications/fluxhub.desktop" 2>&1 | head -2 | tr '\n' ' ')"
        fi
    else
        skip "desktop 文件" "本机无 desktop-file-validate（已核对 Exec/Icon/Type 存在）"
    fi
    EXEC=$(sed -n 's/^Exec=//p' "$WORK/usr/share/applications/fluxhub.desktop")
    [ -x "$WORK/usr/bin/$EXEC" ] \
        && ok "Exec 指向" "$EXEC 在包内存在" \
        || bad "Exec 指向" "Exec=$EXEC 在包内找不到"
    ICON=$(sed -n 's/^Icon=//p' "$WORK/usr/share/applications/fluxhub.desktop")
    [ -f "$WORK/usr/share/icons/hicolor/scalable/apps/$ICON.svg" ] \
        && ok "Icon 指向" "$ICON.svg 在包内存在" \
        || bad "Icon 指向" "Icon=$ICON 找不到对应 svg"
else
    bad "desktop 文件" "包内没有 fluxhub.desktop"
fi

# ---------- 5.1 桌面入口真的起窗并出画 ----------
# S9 的验收句是「麒麟包可安装运行」。前面几项证明的是：包能解、库能链、CLI 能起、
# desktop 字段合法。**但用户双击的是 .desktop 的 Exec（fluxhub_ui）**，这条路径一直没验：
# 它要 GTK 起窗 + WebKit 加载 `include_str!` 进来的 bundle + HostBridge 接上，
# 任何一环断（缺 webkit 运行时、bundle 没嵌进去、schema 写错）都是「双击没反应」，
# 而 metadata 与 ldd 全都看不出来。
#
# 判据三条，缺一不可：
#   1) 窗口真的被 map（IsViewable）且尺寸正常 —— 只看「窗口存在」会被 GTK 的 10x10
#      隐藏占位窗骗过去（本机实测就有：按名字抓到的第一个窗是 0x200001，10x10、UnMapped）；
#   2) 不是白窗（历史回归过：WebKit 起来前是纯 #FFFFFF，用户看到的就是一块白）；
#   3) 不是纯色空屏 —— 用像素标准差判：真画出 UI 时 std ≈ 0.35，纯色只有 ≈ 0。
# 截图落在 $WORK/ui.png，报告里写均值/标准差，人工能复核。
if ! command -v Xvfb >/dev/null 2>&1 || ! command -v xwininfo >/dev/null 2>&1 \
   || ! command -v import >/dev/null 2>&1 || ! command -v convert >/dev/null 2>&1; then
    skip "桌面入口出画" "缺 Xvfb / xwininfo / import / convert"
else
    # 屏幕必须容得下 1120x760 的主窗：窗口比屏幕大时超出部分不落 drawable，
    # 截出来是纯色（本机实测 800x600 下 std=0）。
    start_xvfb 1440x900x24
    if [ -z "$XDISPLAY" ]; then
        skip "桌面入口出画" "起不到可用的 Xvfb"
    else
        DISPLAY=$XDISPLAY "$WORK/usr/bin/fluxhub_ui" >"$WORK/.ui.log" 2>&1 &
        UIPID=$!
        WID=""; UGEOM=""
        # 最多等 25s：本机（纯软渲染 + WebKit 冷启动）首屏约 2s，
        # 慢机器上给足余量；判「起没起窗」不该卡在 5s 上。
        for _ in $(seq 1 50); do
            while read -r id w h; do
                [ -z "$id" ] && continue
                # 尺寸门槛：GTK 会先建一个 10x10 的隐藏窗，按名字抓它会截出一片黑。
                [ "$w" -ge 320 ] && [ "$h" -ge 240 ] || continue
                if DISPLAY=$XDISPLAY xwininfo -id "$id" 2>/dev/null | grep -q 'Map State: IsViewable'; then
                    WID=$id; UGEOM="${w}x${h}"; break
                fi
            done <<< "$(DISPLAY=$XDISPLAY xwininfo -root -tree 2>/dev/null \
                        | grep -i 'fluxhub' \
                        | sed -n 's/^ *\(0x[0-9a-f]*\).* \([0-9][0-9]*x[0-9][0-9]*\)[+-].*/\1 \2/p' \
                        | awk '{split($2,a,"x"); print $1, a[1], a[2]}')"
            [ -n "$WID" ] && break
            kill -0 "$UIPID" 2>/dev/null || break
            sleep 0.5
        done
        if [ -n "$WID" ]; then
            # 截 **root 再按窗口矩形裁剪**，不要 `import -window $WID`：GTK 把 WebKit
            # 的内容画在子窗口里，直接抓父窗口拿到的是它自己的空白 drawable
            # （同一时刻实测：root 裁剪 std≈0.31，父窗直抓 std=0）。
            #
            # 几何解析用 awk 按 `: +` 切，不要用 sed 匹配固定空格数：xwininfo 各字段
            # 的空格数并不一致，写死会全部落空 → CROP 退化成 0x0+0+0 → ImageMagick
            # 当成「整屏」处理，截出来带大片黑边，std 被稀释到 0.04（本机实测）。
            GEO=$(DISPLAY=$XDISPLAY xwininfo -id "$WID" 2>/dev/null)
            WX=$(printf '%s\n' "$GEO" | awk -F': +' '/Absolute upper-left X/{print $2}')
            WY=$(printf '%s\n' "$GEO" | awk -F': +' '/Absolute upper-left Y/{print $2}')
            WW=$(printf '%s\n' "$GEO" | awk -F': +' '/^  Width:/{print $2}')
            WH=$(printf '%s\n' "$GEO" | awk -F': +' '/^  Height:/{print $2}')
            CROP=$(awk -v w="${WW:-0}" -v h="${WH:-0}" -v x="${WX:-0}" -v y="${WY:-0}" \
                   'BEGIN{printf "%dx%d%+d%+d", w, h, x, y}')

            # 「画上去」要等到真的画上去为止：日志里的 content ready 只代表 WebKit
            # 文档加载完，落屏还要几秒（本机实测 1s 时 std=0.05、3s 才 0.31），
            # 拿日志当同步点会截到半成品黑屏。所以按判据本身轮询，最多 20s。
            SD=0; MN=0; ELA=0
            for i in $(seq 1 20); do
                DISPLAY=$XDISPLAY import -window root -crop "$CROP" +repage "$WORK/ui.png" 2>/dev/null
                STATS=$(convert "$WORK/ui.png" -format '%[fx:standard_deviation] %[fx:mean]' info: 2>/dev/null)
                SD=$(printf '%s' "$STATS" | awk '{print $1}')
                MN=$(printf '%s' "$STATS" | awk '{print $2}')
                ELA=$i
                # std 门槛 0.05：排除纯色窗（0）与「只有一条标题栏」的退化情形。
                awk -v s="${SD:-0}" -v m="${MN:-0}" 'BEGIN{exit !(s > 0.05 && m < 0.95)}' && break
                kill -0 "$UIPID" 2>/dev/null || break
                sleep 1
            done
            if awk -v s="${SD:-0}" -v m="${MN:-0}" 'BEGIN{exit !(s > 0.05 && m < 0.95)}'; then
                ok "桌面入口出画" "窗口 $UGEOM 已 map，${ELA}s 后画出内容（std=$SD mean=$MN；$WORK/ui.png）"
            else
                bad "桌面入口出画" "$UGEOM 已 map 但 ${ELA}s 内未画出内容：std=${SD:-?} mean=${MN:-?}（std≈0=纯色/黑窗，mean≈1=白窗；$WORK/ui.png）"
            fi
        else
            bad "桌面入口出画" "25s 内没有出现已 map 的窗口；$(grep -iE 'error|failed|panic' "$WORK/.ui.log" 2>/dev/null | head -1)"
        fi
        kill "$UIPID" 2>/dev/null || true
        wait "$UIPID" 2>/dev/null || true
        stop_xvfb
    fi
fi

# ---------- 5.5 音频出声 ----------
# 「装上了能出声」也是「可安装运行」的一部分，但只在**真的有声卡会话**时验：
# `current-ao` 只证明会话建起来了，`audio-pts` 才证明 PCM 真被消费。
#
# 用 mpeg4 素材（s9_av.mkv）而不是 s2e_av.mp4：本机这套 libmpv 对那个 h264 素材
# 在 wid 路径上会首帧超时（软件渲染+无 /dev/dri，与本项无关），拿它验音频会把
# 「视频解码慢」误判成「没声音」。
MEDIA=""
for c in "$ROOT/build/media/s9_av.mkv" "$ROOT/build/media/s2e_av.mp4"; do
    [ -f "$c" ] && { MEDIA=$c; break; }
done
if ! command -v pactl >/dev/null 2>&1 || ! pactl info >/dev/null 2>&1; then
    skip "音频出声" "本机没有可用的音频会话（pactl info 失败）"
elif [ -z "$MEDIA" ]; then
    skip "音频出声" "缺测试素材 build/media/s9_av.mkv（mpeg4 + aac）"
else
    # 音频本身与显示无关，但首帧判定依赖「窗口里真有像素」：本机桌面处于锁屏时
    # 窗口被盖住 → 首帧 20s 超时 → play() 报错，REPORT 一行都打不出来。
    # 所以有 Xvfb 就换到隔离 display 上跑，锁屏/无头都不会误判。
    ADISPLAY=${DISPLAY:-}
    XVFB_PID=""
    start_xvfb
    [ -n "$XDISPLAY" ] && ADISPLAY=$XDISPLAY
    AOUT=$(DISPLAY=$ADISPLAY FLUXHUB_AUDIO=1 FLUXHUB_REPORT=1 FLUXHUB_REPORT_SECS=3 \
           timeout 15 "$WORK/usr/bin/fluxhub" "$MEDIA" 2>&1)
    stop_xvfb
    AO=$(echo "$AOUT" | sed -n 's/^REPORT ao_current_after_3s=//p' | head -1)
    AP=$(echo "$AOUT" | sed -n 's/^REPORT audio_pts_after_3s=//p' | head -1)
    if [ -n "$AO" ] && [ "$AO" != "none" ] && [ -n "$AP" ] && [ "$AP" != "none" ] \
       && awk -v t="$AP" 'BEGIN{exit !(t > 0)}'; then
        ok "音频出声" "ao=$AO，播 3s 后 audio-pts=${AP}s（$(basename "$MEDIA")，PCM 真被消费）"
    else
        # 失败要能自证是哪一步断的：一个字都没输出＝窗口/首帧没起来（display 或锁屏），
        # 有 REPORT 但 ao 为空＝音频后端打不开。
        WHY=$(echo "$AOUT" | grep -iE 'panic|error|failed|E_S2D|无可用' | head -1)
        [ -z "$AOUT" ] && WHY="无任何输出（首帧未起：display=$ADISPLAY 是否有效/是否锁屏）"
        bad "音频出声" "ao=${AO:-?} audio-pts=${AP:-?}（$(basename "$MEDIA")，display=$ADISPLAY）${WHY:+；$WHY}"
    fi
fi

# ---------- 5.9 硬件 sink 出声（真到 ALSA 卡；FLUXHUB_REAL_SINK=0 可关）----------
# 「能出声」有三种强度，别混：
#   a) ao=pulse + audio-pts 推进  —— PCM 被 pulse 消费（sink 可能是 null）
#   b) sink-input 挂在 alsa_output.* —— 流到了真硬件 sink
#   c) sink monitor 录到非零电平   —— 真的在往那张卡送数据
# 5.5 只到 (a)。这一项做 (b)+(c)：临时取消默认输出的静音，播 6s，抓 sink-input 的
# Sink 名，再用 parec 录 sink.monitor 算 RMS，最后把静音恢复成原样。
#
# 两个本机踩过的坑：
# - pactl 13.99.1 的 set-sink-mute 只认 `@DEFAULT_SINK@`：写 `0` 报「未指定有效的命令」、
#   写 `#0` 报「无效参数」，两种都**不改变状态**（静默失败，最容易误判成「没声音」）。
# - 字段名在中文 locale 下是「静音/音量」，一律 LC_ALL=C，否则 grep 全落空。
if [ "${FLUXHUB_REAL_SINK:-1}" = 0 ]; then
    skip "硬件 sink 出声" "FLUXHUB_REAL_SINK=0（本项会临时改桌面静音状态，故留了开关）"
elif ! command -v pactl >/dev/null 2>&1 || ! pactl info >/dev/null 2>&1; then
    skip "硬件 sink 出声" "没有可用的音频会话（pactl info 失败）"
elif ! command -v parec >/dev/null 2>&1 || ! command -v python3 >/dev/null 2>&1; then
    skip "硬件 sink 出声" "缺 parec / python3"
elif [ -z "${MEDIA:-}" ]; then
    skip "硬件 sink 出声" "缺测试素材 build/media/s9_av.mkv"
else
    DSINK=$(LC_ALL=C pactl list short sinks 2>/dev/null | awk '$2 ~ /^alsa_output/ {print $2; exit}')
    if [ -z "${DSINK:-}" ]; then
        skip "硬件 sink 出声" "桌面默认输出不是 ALSA 卡（当前：$(LC_ALL=C pactl list short sinks 2>/dev/null | awk '{print $2}' | head -3 | tr '\n' ' ')）"
    else
        ORIGMUTE=$(LC_ALL=C pactl list sinks 2>/dev/null | awk '$1=="Mute:"{print $2; exit}')
        # 先登记再改：登记与改之间被打断的概率极低，但顺序反了就是「改了没人还」。
        [ "$ORIGMUTE" = yes ] && MUTE_RESTORE=1
        [ "$ORIGMUTE" = yes ] && pactl set-sink-mute @DEFAULT_SINK@ 0 2>/dev/null
        # 5.5 结束时已经把它的 Xvfb 停了，ADISPLAY 指向一个死 display。
        # 这里必须自己起一个：窗口起不来 → 播放器不建 audio stream → sink-input 抓不到。
        RS_DISPLAY=${DISPLAY:-}
        XVFB_PID=""
        start_xvfb
        [ -n "$XDISPLAY" ] && RS_DISPLAY=$XDISPLAY
        ( DISPLAY=$RS_DISPLAY FLUXHUB_AUDIO=1 timeout 20 "$WORK/usr/bin/fluxhub" "$MEDIA" \
              >"$WORK/.realsink.log" 2>&1 ) &
        RS_PID=$!
        sleep 2
        SID=$(LC_ALL=C pactl list sink-inputs 2>/dev/null \
              | awk '$1=="Sink:"{id=$2} /application.name = "mpv"/{print id}' | tail -1)
        RNAME=""
        [ -n "${SID:-}" ] && RNAME=$(LC_ALL=C pactl list short sinks 2>/dev/null | awk -v i="$SID" '$1==i {print $2}')
        STATE=$(LC_ALL=C pactl list short sinks 2>/dev/null | awk -v n="$DSINK" '$2==n {print $NF}')
        timeout 2.5 parec --device="$DSINK.monitor" --format=s16le --rate=48000 --channels=2 --raw \
            > "$WORK/.cap.raw" 2>/dev/null
        wait "$RS_PID" 2>/dev/null
        stop_xvfb
        restore_mute
        RMSPK=$(python3 - "$WORK/.cap.raw" <<'PY'
import sys, struct, math, pathlib
d = pathlib.Path(sys.argv[1]).read_bytes()
n = len(d) // 2
if n == 0:
    print("0 0")
else:
    v = struct.unpack("<%dh" % n, d[:n * 2])
    print(f"{math.sqrt(sum(x*x for x in v)/n)/32768:.6f} {max(abs(x) for x in v)/32768:.4f}")
PY
)
        R=${RMSPK% *}; PK=${RMSPK#* }
        if [ -n "${RNAME:-}" ] && [ "$RNAME" = "$DSINK" ] && awk -v r="${R:-0}" 'BEGIN{exit !(r > 0.0005)}'; then
            ok "硬件 sink 出声" "sink-input→$RNAME（state=$STATE）monitor RMS=$R peak=$PK，静音已恢复=$ORIGMUTE"
        else
            bad "硬件 sink 出声" "sink-input=${SID:-无}→${RNAME:-?} state=${STATE:-?} RMS=${R:-0}（原静音=$ORIGMUTE，已恢复）"
        fi
    fi
fi

# ---------- 5.6 PipeWire 出声（opt-in）----------
# 为什么要单列：麒麟可能用 PipeWire 供声，客户端连的是 pipewire-pulse 提供的
# **同一个** PulseAudio socket。5.5 只证明「桌面当前会话能出声」，证明不了这条路。
# 它会起一套私有 pipewire + pipewire-pulse（独立 XDG_RUNTIME_DIR，不动桌面会话），
# 约 30s，所以默认不跑，免得每次打包验收都变慢。
if [ "${FLUXHUB_PIPEWIRE_TEST:-0}" != "1" ]; then
    skip "PipeWire 出声" "需显式开启：FLUXHUB_PIPEWIRE_TEST=1（起私有 pipewire 实例，约 30s）"
elif ! command -v pw-cli >/dev/null 2>&1; then
    skip "PipeWire 出声" "本机没有 pw-cli（pipewire 未安装）"
else
    # KYSEC 拦 `bash <path>`，本项目惯例是走 stdin；脚本靠 PWD 推断仓库根目录。
    POUT=$(cd "$ROOT" && FLUXHUB_AUDIO_BIN="$WORK/usr/bin/fluxhub" \
           FLUXHUB_AUDIO_MEDIA="$MEDIA" FLUXHUB_AUDIO_SECS=3 \
           timeout 90 bash < scripts/verify-pipewire-audio.sh 2>&1)
    PFAIL=$(echo "$POUT" | sed -n 's/^PASS=\([0-9]*\) FAIL=\([0-9]*\).*/\2/p' | tail -1)
    POK=$(echo "$POUT" | sed -n 's/^PASS=\([0-9]*\) FAIL=.*/\1/p' | tail -1)
    if [ "${PFAIL:-1}" = "0" ] && [ "${POK:-0}" -ge 4 ]; then
        ok "PipeWire 出声" "$(echo "$POUT" | sed -n 's/^PASS  PCM 真被消费 *//p' | head -1)；$POK 项全过"
    else
        bad "PipeWire 出声" "PASS=${POK:-?} FAIL=${PFAIL:-?}：$(echo "$POUT" | grep '^FAIL' | head -1)"
    fi
fi

# ---------- 5.7 坏输入要快速失败 ----------
# 桌面双击一个不存在的文件、脚本里传错参数，都必须立刻非 0 返回。
# 这一项曾经是坏的：报完「没有可播放的媒体」继续落进事件泵，窗口活着就永不退出，
# 调用方看到的是「卡死」（实测要外部 timeout 75s 才被杀掉）。
BDISPLAY=${DISPLAY:-}
start_xvfb
[ -n "$XDISPLAY" ] && BDISPLAY=$XDISPLAY
B0=$(date +%s)
DISPLAY=$BDISPLAY timeout 12 "$WORK/usr/bin/fluxhub" /tmp/.fluxhub-no-such-file.mkv >"$WORK/.bad.log" 2>&1
BRC=$?
BEL=$(( $(date +%s) - B0 ))
stop_xvfb
if [ "$BRC" = "2" ] && [ "$BEL" -le 5 ]; then
    ok "坏输入快速失败" "exit=2，${BEL}s 返回（没有落进事件泵）"
else
    bad "坏输入快速失败" "exit=$BRC，${BEL}s；$(tail -1 "$WORK/.bad.log" 2>/dev/null)"
fi

# ---------- 5.8 网络源出声（opt-in）----------
# IPTV 的输入是 URL 而不是本地文件：本地素材验的是「文件存在性 + 本地 demuxer」，
# 网络源验的是「协议层 + 分片 HLS + 音视频两条时钟」。两条路不一样，不能互相代替。
# 默认不跑（依赖外网、约 20s），给一个真实 m3u8 才跑。
if [ -z "${FLUXHUB_LIVE_SRC:-}" ]; then
    skip "网络源出声" "需真实源：FLUXHUB_LIVE_SRC=https://…/x.m3u8（约 20s，依赖外网）"
else
    LDISPLAY=${DISPLAY:-}
    start_xvfb
    [ -n "$XDISPLAY" ] && LDISPLAY=$XDISPLAY
    LOUT=$(DISPLAY=$LDISPLAY FLUXHUB_AUDIO=1 FLUXHUB_REPORT=1 FLUXHUB_REPORT_SECS=6 \
           timeout 120 "$WORK/usr/bin/fluxhub" "$FLUXHUB_LIVE_SRC" 2>&1)
    LRC=$?
    printf '%s\n' "$LOUT" > "$WORK/.live.log"
    stop_xvfb
    LC=$(echo "$LOUT" | sed -n 's/^REPORT audio_codec=//p' | head -1)
    LP=$(echo "$LOUT" | sed -n 's/^REPORT audio_pts_after_6s=//p' | head -1)
    LS=$(echo "$LOUT" | sed -n 's/^REPORT video_size=//p' | head -1)
    LF=$(echo "$LOUT" | sed -n 's/^REPORT first_frame_ms=//p' | head -1)
    if [ -n "$LC" ] && [ "$LC" != "none" ] && [ -n "$LP" ] && [ "$LP" != "none" ] \
       && [ -n "$LS" ] && [ "$LS" != "none" ] && awk -v t="$LP" 'BEGIN{exit !(t > 0)}'; then
        ok "网络源出声" "$LS $LC，audio-pts=${LP}s，首帧 ${LF}ms（$(basename "$FLUXHUB_LIVE_SRC")，URL 直接起播）"
    else
        bad "网络源出声" "rc=$LRC display=$LDISPLAY size=${LS:-?} codec=${LC:-?} audio-pts=${LP:-?}；$(printf '%s' "$LOUT" | grep -viE '^\[play-trace\]|libEGL|VDPAU' | tail -2 | tr '\n' ' ')"
    fi
fi

# ---------- 6. rpm ----------
# 本机没有 rpmbuild 不等于没有 rpm：build-pkg.sh 会从 apt 源解一套到
# packaging/out/rpm-tc。所以这里优先核对**真的 .rpm 产物**，拿不到实物才退回 spec 文本。
# 只核对 spec %files 是不够的：%defattr 写错、%post 缺失、属主变成 uid 1000，
# 这些在 spec 文本里都看不出来，只有读包里 header 才知道。
SPEC=packaging/out/fluxhub.spec
RPM_FILE=$(ls -1t packaging/out/*.rpm 2>/dev/null | head -1)
RPMBIN=""; RPMENV=(env)
if command -v rpm >/dev/null 2>&1; then
    RPMBIN=$(command -v rpm)
elif [ -x packaging/out/rpm-tc/usr/bin/rpm ]; then
    MMA=$(dpkg-architecture -qDEB_HOST_MULTIARCH 2>/dev/null || echo aarch64-linux-gnu)
    RPMBIN=$PWD/packaging/out/rpm-tc/usr/bin/rpm
    RPMENV=(env "PATH=$PWD/packaging/out/rpm-tc/usr/bin:$PATH"
                "LD_LIBRARY_PATH=$PWD/packaging/out/rpm-tc/usr/lib/$MMA"
                "RPM_CONFIGDIR=$PWD/packaging/out/rpm-tc/usr/lib/rpm")
fi
rpm_q() { "${RPMENV[@]}" "$RPMBIN" "$@"; }

if [ -n "${RPM_FILE:-}" ] && [ -n "$RPMBIN" ]; then
    QF=$(rpm_q -qp --qf '%{NAME}|%{VERSION}-%{RELEASE}|%{ARCH}' "$RPM_FILE" 2>/dev/null)
    if [ -n "$QF" ]; then
        ok "rpm 产物" "$(basename "$RPM_FILE") → $QF"
    else
        bad "rpm 产物" "$(basename "$RPM_FILE") 头读不出来（包损坏）"
    fi
elif [ -f "$SPEC" ] && command -v rpmspec >/dev/null 2>&1; then
    QF=$(rpmspec -q --qf '%{NAME}|%{VERSION}|%{ARCH}' "$SPEC" 2>/dev/null)
    [ -n "$QF" ] && ok "rpm spec" "rpmspec 解析：$QF" || bad "rpm spec" "rpmspec 解析失败"
elif [ -f "$SPEC" ]; then
    skip "rpm 产物" "只有 spec，没有 .rpm（bash < packaging/build-pkg.sh 会就地解一套 rpmbuild）"
else
    skip "rpm 产物" "未生成（FLUXHUB_PKG_WHAT=rpm 可单独生成）"
fi

# 两边装的东西必须逐条一致：deb 装了新文件、rpm 静默少装，是最典型的跨格式漂移。
# 清单只取非目录项：rpm 会自动给 %files 里的路径补父目录条目。
dpkg-deb -c "$DEB" 2>/dev/null | awk '$1 ~ /^-/ {sub(/^\./,"",$6); print $6}' | sort > "$WORK/.deb2.list"
if [ -n "${RPM_FILE:-}" ] && [ -n "$RPMBIN" ] && [ -s "$WORK/.deb2.list" ]; then
    # 路径格式对齐：dpkg-deb -c 给的是 ./usr/...，去掉前导点后是 /usr/...；
    # rpm 的 FILENAMES 本来就是 /usr/...。两边都保留前导 / 才能逐行比。
    rpm_q -qp --qf '[%{FILEMODES:perms} %{FILENAMES}\n]' "$RPM_FILE" 2>/dev/null \
        | awk '$1 !~ /^d/ {print $2}' | sort > "$WORK/.rpm.list"
    if cmp -s "$WORK/.rpm.list" "$WORK/.deb2.list"; then
        ok "rpm 清单一致" "rpm 与 deb 的 $(wc -l < "$WORK/.deb2.list") 个文件逐条相同"
    else
        bad "rpm 清单一致" "$(diff "$WORK/.deb2.list" "$WORK/.rpm.list" | head -6 | tr '\n' ' ')"
    fi
elif [ -f "$SPEC" ]; then
    # 没有实物时退回 spec 文本。注意 %files 段里有 %defattr 这类以 % 开头的指令，
    # 不能见到 % 就结束（那会把清单截成空，误报「rpm 少装 6 个文件」）。
    awk '/^%files/{f=1;next} /^%changelog/{f=0} f && $0 !~ /^#/ && $0 !~ /^[[:space:]]*$/ && $0 !~ /^%defattr/ && $0 !~ /^%attr/ && $0 !~ /^%doc/' \
        "$SPEC" | sort > "$WORK/.spec.list"
    if [ -s "$WORK/.spec.list" ] && cmp -s "$WORK/.spec.list" "$WORK/.deb2.list"; then
        ok "rpm 清单一致" "spec %files 与 deb 的 $(wc -l < "$WORK/.deb2.list") 个文件逐条相同"
    else
        bad "rpm 清单一致" "$(diff "$WORK/.spec.list" "$WORK/.deb2.list" | head -6 | tr '\n' ' ')"
    fi
else
    skip "rpm 清单一致" "既无 .rpm 也无 spec"
fi

# ---------- 汇总 ----------
echo
printf '%-6s %-14s %s\n' 状态 项目 证据
printf '%-6s %-14s %s\n' ---- ------------ ------------------------------------
for r in "${ROWS[@]}"; do
    IFS='|' read -r s k v <<< "$r"
    printf '%-6s %-14s %s\n' "$s" "$k" "$v"
done
echo
echo "PASS=$PASS FAIL=$FAIL SKIP=$SKIP"
[ "$FAIL" -eq 0 ] || exit 1
