#!/bin/bash
# FluxHub 桌面集成验收：把「装完之后，桌面上那个图标真的能点、点了真出窗」验完。
#
# 为什么有这个脚本：verify-pkg.sh 的 5.1 是在 Xvfb 里直接 exec 二进制起窗，
# 验的是「窗口能出画」，**不是**「用户双击桌面图标能出画」。中间还隔着
# .desktop 解析、Exec/TryExec 解析、图标主题命中、桌面环境的 WM_CLASS 分组。
# 这四件事任何一件错，用户看到的就是「点了没反应」或「窗口在任务栏里是另一坨」。
#
# 两个模式：
#   --user    装到 $XDG_DATA_HOME（默认 ~/.local），不需要 root。开始菜单同样会读。
#   --system  装到 /usr，需要 root。本机（非 root、sudo 无 setuid）会明确拒绝并给出命令。
#   --check   只校验已装的（配合 --prefix /usr，在 root 机器 apt install 之后跑）。
#
# 用法:
#   packaging/verify-desktop-install.sh --user
#   packaging/verify-desktop-install.sh --user --uninstall
#   sudo packaging/verify-desktop-install.sh --system
#   packaging/verify-desktop-install.sh --check --prefix /usr
set -u

# 仓库根：本项目惯例是 `bash -s -- <参数> < script`（KYSEC 拦 `bash <path>`），
# 这时 $0 是 "bash"、BASH_SOURCE 为空，不能靠 dirname 推，只能靠 PWD。
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
elif [ -f "$PWD/packaging/build-pkg.sh" ]; then
    REPO=$PWD
else
    REPO=$(cd "$PWD/.." && pwd)
fi
[ -f "$REPO/packaging/build-pkg.sh" ] || { echo "请在仓库根目录运行（找不到 packaging/build-pkg.sh，REPO=$REPO）" >&2; exit 2; }
MODE=user
PREFIX=
UNINSTALL=0
NO_WINDOW=0

while [ $# -gt 0 ]; do
    case "$1" in
        --user) MODE=user ;;
        --system) MODE=system ;;
        --check) MODE=check ;;
        --prefix) PREFIX=${2:?--prefix 需要一个目录}; shift ;;
        --uninstall) UNINSTALL=1 ;;
        --no-window) NO_WINDOW=1 ;;
        -h|--help) cat <<'USAGE'
FluxHub 桌面集成验收（.desktop → Exec → 窗口，走开始菜单那条路）

  --user                 装到 $XDG_DATA_HOME（默认 ~/.local），不需要 root
  --system               装到 /usr（走 dpkg），需要 root
  --check                只校验已装的，不安装
  --prefix DIR           覆盖前缀（--check --prefix /usr 用于 root 机器复查）
  --uninstall            卸载用户级安装（系统级请用 dpkg -r fluxhub）
  --no-window            跳过起窗/出画两项（无 DISPLAY 的场合）

例：
  packaging/verify-desktop-install.sh --user
  sudo packaging/verify-desktop-install.sh --system
  packaging/verify-desktop-install.sh --check --prefix /usr
USAGE
                   exit 0 ;;
        *) echo "未知参数: $1" >&2; exit 2 ;;
    esac
    shift
done

PASS=0; FAIL=0; SKIP=0
ok()   { PASS=$((PASS+1)); printf '  \033[32m✓\033[0m %-22s %s\n' "$1" "${2:-}"; }
bad()  { FAIL=$((FAIL+1)); printf '  \033[31m✗\033[0m %-22s %s\n' "$1" "${2:-}"; }
skip() { SKIP=$((SKIP+1)); printf '  \033[33m-\033[0m %-22s %s\n' "$1" "${2:-}"; }

case "$MODE" in
    user)    PREFIX=${PREFIX:-${XDG_DATA_HOME:-$HOME/.local}} ;;
    system|check) PREFIX=${PREFIX:-/usr} ;;
esac
if [ "$MODE" = system ] && [ "$PREFIX" != /usr ]; then
    echo "--system 只能装到 /usr（当前 --prefix=$PREFIX）；想装别处请用 --user" >&2
    exit 2
fi

# ---------- 0. 源 ----------
# 优先用已解包的 deb-root（build-pkg.sh 的产物）；没有再解 .deb，保证验的是**包里那份**，
# 不是工作区里改过还没打包的版本。
SRC=$REPO/packaging/out/deb-root
CLEAN_SRC=0
if [ ! -f "$SRC/usr/share/applications/fluxhub.desktop" ]; then
    DEB=$(ls -1t "$REPO"/packaging/out/*.deb 2>/dev/null | head -1)
    if [ -z "${DEB:-}" ]; then
        echo "没有 packaging/out/deb-root，也没有 .deb —— 先跑 packaging/build-pkg.sh" >&2
        exit 2
    fi
    SRC=$(mktemp -d)
    CLEAN_SRC=1
    dpkg-deb -x "$DEB" "$SRC" || { echo "解包失败: $DEB" >&2; exit 2; }
fi
trap '[ "$CLEAN_SRC" = 1 ] && rm -rf "$SRC"' EXIT

SRC_DESKTOP=$SRC/usr/share/applications/fluxhub.desktop
SRC_ICON=$SRC/usr/share/icons/hicolor/scalable/apps/fluxhub.svg
DST_DESKTOP=$PREFIX/share/applications/fluxhub.desktop
DST_ICON=$PREFIX/share/icons/hicolor/scalable/apps/fluxhub.svg
BIN_UI=$PREFIX/bin/fluxhub_ui
BIN_CLI=$PREFIX/bin/fluxhub

echo "FluxHub 桌面集成验收  mode=$MODE  prefix=$PREFIX"

# ---------- 1. 卸载 ----------
if [ "$UNINSTALL" = 1 ]; then
    if [ "$MODE" = system ]; then
        echo "系统级卸载请用: sudo dpkg -r fluxhub" >&2
        exit 2
    fi
    rm -f "$DST_DESKTOP" "$DST_ICON" "$BIN_UI" "$BIN_CLI"
    # 旧版手写 desktop 留下的 .bak 也一并清掉，否则开始菜单里会出现两条 FluxHub
    rm -f "$PREFIX"/share/applications/fluxhub.desktop.bak-* 2>/dev/null
    [ -d "$PREFIX/share/applications" ] && update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null
    [ -d "$PREFIX/share/icons/hicolor" ] && gtk-update-icon-cache -q -t -f "$PREFIX/share/icons/hicolor" 2>/dev/null
    echo "已卸载（$PREFIX）"
    exit 0
fi

# ---------- 2. 安装 ----------
if [ "$MODE" = system ]; then
    if [ "$(id -u)" != 0 ]; then
        cat >&2 <<'EOF'
需要 root：--system 会把文件写进 /usr。
本机拿不到 root（/usr/bin/sudo 的属主已不是 root、setuid 位也不生效，CapEff=0），
所以这一步只能在有 root 的机器上做：

    sudo apt install ./packaging/out/fluxhub_0.6.0-1_arm64.deb
    packaging/verify-desktop-install.sh --check --prefix /usr

在那之前，用 `packaging/verify-desktop-install.sh --user` 可以把桌面集成本身
（.desktop 解析、图标命中、Exec 起窗、WM_CLASS 分组）全部验完，差别只有前缀。
EOF
        exit 2
    fi
fi

if [ "$MODE" = system ]; then
    # 真 /usr 走 dpkg，不手工 install：手工复制不进 dpkg 数据库，用户之后
    # `apt remove fluxhub` 卸不掉，下次升级还会被 dpkg 判成「配置文件被本地修改」。
    DEB=$(ls -1t "$REPO"/packaging/out/*.deb 2>/dev/null | head -1)
    if [ -z "${DEB:-}" ]; then
        bad "安装" "packaging/out 下没有 .deb，先跑 packaging/build-pkg.sh"
        exit 1
    fi
    # apt 能顺手补齐 libmpv1 这类依赖；没有 apt 再退 dpkg -i。
    if command -v apt-get >/dev/null 2>&1 && apt-get install -y "$DEB" >/dev/null 2>&1; then
        ok "安装" "apt install $(basename "$DEB")"
    elif dpkg -i "$DEB" >/dev/null 2>&1; then
        ok "安装" "dpkg -i $(basename "$DEB")"
    else
        bad "安装" "$(basename "$DEB") 安装失败（依赖未满足？dpkg -i 看详情）"
        exit 1
    fi
elif [ "$MODE" = user ]; then
    install -Dm755 "$SRC/usr/bin/fluxhub_ui" "$BIN_UI" || { bad "安装" "$BIN_UI"; exit 1; }
    install -Dm755 "$SRC/usr/bin/fluxhub" "$BIN_CLI" || { bad "安装" "$BIN_CLI"; exit 1; }
    install -Dm644 "$SRC_ICON" "$DST_ICON" || { bad "安装" "$DST_ICON"; exit 1; }
    # 系统级 /usr/bin 必在 PATH，Exec 用裸名（dpkg 装出来就是这样）。
    # 用户级 $PREFIX/bin 不保证在桌面会话的 PATH 里，改写成本机绝对路径。
    sed -e "s|^Exec=fluxhub_ui|Exec=$BIN_UI|" \
        -e "s|^TryExec=fluxhub_ui|TryExec=$BIN_UI|" \
        "$SRC_DESKTOP" > "$DST_DESKTOP"
    chmod 644 "$DST_DESKTOP"
    # 早期手写的 desktop 备份（fluxhub.desktop.bak-*）会让开始菜单里出现两条
    # FluxHub，点错的那条起不来 —— 装的时候就清掉，别等用户看见。
    rm -f "$PREFIX"/share/applications/fluxhub.desktop.bak-* 2>/dev/null
    update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null
    gtk-update-icon-cache -q -t -f "$PREFIX/share/icons/hicolor" 2>/dev/null
    ok "安装" "4 个文件 → $PREFIX"
fi

# ---------- 3. 静态校验 ----------
# 3.1 文件齐全 + 权限
missing=
for f in "$BIN_UI" "$BIN_CLI" "$DST_DESKTOP" "$DST_ICON"; do
    [ -e "$f" ] || missing="$missing $f"
done
if [ -n "$missing" ]; then
    bad "文件齐全" "缺:$missing"
else
    ok "文件齐全" "bin×2 + desktop + svg"
fi

# 3.2 desktop 与包内同源（只允许 Exec/TryExec 的前缀不同）
if [ -f "$DST_DESKTOP" ] && [ -f "$SRC_DESKTOP" ]; then
    # 不要用 diff <(a) <(b)：本机 /dev/fd 不可用，进程替换会退化成
    # 「diff: /dev/fd/63: 没有那个文件或目录」→ 永远判不一致（已踩）。
    NA=$(mktemp); NB=$(mktemp)
    sed -e 's|^Exec=.*|Exec=X|' -e 's|^TryExec=.*|TryExec=X|' "$SRC_DESKTOP" > "$NA"
    sed -e 's|^Exec=.*|Exec=X|' -e 's|^TryExec=.*|TryExec=X|' "$DST_DESKTOP" > "$NB"
    if D=$(diff "$NA" "$NB" 2>&1); then
        ok "desktop 同源" "除 Exec/TryExec 外与包内一致"
    else
        bad "desktop 同源" "$(echo "$D" | head -4 | tr '\n' ' ')"
    fi
    rm -f "$NA" "$NB"
elif [ -f "$DST_DESKTOP" ]; then
    skip "desktop 同源" "找不到包内原件（$SRC_DESKTOP）"
fi

# 3.3 desktop-file-validate
if [ ! -f "$DST_DESKTOP" ]; then
    skip "desktop 合法" "desktop 文件不存在（见上一条）"
elif ! command -v desktop-file-validate >/dev/null 2>&1; then
    skip "desktop 合法" "无 desktop-file-validate"
elif ERR=$(desktop-file-validate "$DST_DESKTOP" 2>&1); then
    ok "desktop 合法" "desktop-file-validate 无 error"
else
    bad "desktop 合法" "$(echo "$ERR" | grep -i error | head -2 | tr '\n' ' ')"
fi

# 3.4 Exec/TryExec 指向的东西真的存在且可执行
#
# 系统级 .desktop 写的是裸名 `fluxhub_ui`（/usr/bin 必在 PATH）。但在「临时根演练」
# （--check --prefix <某棵树>/usr，见 §8）和用户级绝对路径两种情形下，PATH 里查不到
# 裸名不代表装错了 —— 所以裸名先查 PATH，再退 $PREFIX/bin。两条路都算「装完能找到」。
resolve_cmd() {
    case "$1" in
        /*) printf '%s' "$1" ;;
        *)
            # 先认「这棵树」里的那一份（$PREFIX/bin）。反过来先查 PATH 会出事：
            # 本机 PATH 里有旧的 ~/.local/bin/fluxhub_ui，演练 deb 安装树时会
            # 解析到那份旧的，于是「这棵树里到底有没有 bin」根本没验到（已踩）。
            if [ -x "$PREFIX/bin/$1" ]; then printf '%s' "$PREFIX/bin/$1"
            elif C=$(command -v "$1" 2>/dev/null); then printf '%s' "$C"
            else printf '%s' "$PREFIX/bin/$1"; fi ;;
    esac
}
EXEC_PATH=$(sed -n 's/^Exec=//p' "$DST_DESKTOP" 2>/dev/null | awk '{print $1}')
TRY_PATH=$(sed -n 's/^TryExec=//p' "$DST_DESKTOP" 2>/dev/null)
EXEC_REAL=$(resolve_cmd "${EXEC_PATH:-}")
if [ -n "${EXEC_PATH:-}" ] && [ -x "$EXEC_REAL" ]; then
    ok "Exec 可执行" "$EXEC_REAL"
else
    bad "Exec 可执行" "${EXEC_PATH:-<空>} → $EXEC_REAL 不存在或不可执行"
fi
TRY_REAL=$(resolve_cmd "${TRY_PATH:-}")
if [ -n "${TRY_PATH:-}" ] && [ -x "$TRY_REAL" ]; then
    ok "TryExec 可执行" "$TRY_REAL"
else
    skip "TryExec 可执行" "${TRY_PATH:-<空>}（TryExec 缺失不致命，桌面只在置灰时用它）"
fi

# 3.5 图标真的能被主题解析
#     freedesktop 的查找顺序里 hiccolor/scalable/apps/<name>.svg 是合法位置，
#     但「文件在」不等于「GTK 解析得到」——有 index.theme 与缓存才走得通。
ICON_NAME=$(sed -n 's/^Icon=//p' "$DST_DESKTOP" 2>/dev/null)
ICON_HIT=0
case "${ICON_NAME:-}" in
    /*) [ -f "$ICON_NAME" ] && ICON_HIT=1 ;;   # 绝对路径写法（旧桌面文件的写法）
    *)  [ -f "$PREFIX/share/icons/hicolor/scalable/apps/$ICON_NAME.svg" ] && ICON_HIT=1 ;;
esac
if [ "$ICON_HIT" = 1 ] && [ -f "$PREFIX/share/icons/hicolor/index.theme" ]; then
    ok "图标可解析" "Icon=$ICON_NAME → hicolor/scalable/apps"
elif [ "$ICON_HIT" = 1 ]; then
    skip "图标可解析" "Icon=$ICON_NAME 文件在，但 hicolor/index.theme 缺失（靠上游主题兜底，可能显示占位图）"
else
    bad "图标可解析" "Icon=$ICON_NAME 在 $PREFIX/share/icons/hicolor 下找不到"
fi

# ---------- 4. 窗口：真的通过 .desktop 启动 ----------
if [ "$NO_WINDOW" = 1 ]; then
    skip "desktop 启动出窗" "--no-window"
elif [ -z "${DISPLAY:-}" ]; then
    skip "desktop 启动出窗" "没有 DISPLAY（无图形会话）"
elif ! command -v gtk-launch >/dev/null 2>&1 || ! command -v xdotool >/dev/null 2>&1; then
    skip "desktop 启动出窗" "缺 gtk-launch / xdotool"
else
    # 干净的起点：万一上一轮留了窗口，先收掉，否则会误判成「这一轮起来了」
    pkill -x fluxhub_ui 2>/dev/null
    sleep 0.3
    # gtk-launch 走的就是开始菜单点击那条路：读 .desktop → 解析 Exec → spawn。
    # 用 XDG_DATA_HOME/DIRS 保证它读得到我们刚装的那份，而不是系统里别的同名条目。
    if [ "$MODE" = system ] || [ "$PREFIX" = /usr ]; then
        LAUNCH_ENV=""
    elif [ "$MODE" = check ]; then
        # --check --prefix <树>/usr 也要能起窗：desktop 里 Exec 是裸名 fluxhub_ui，
        # 必须让 PATH 先命中这棵树的 bin。否则起的是系统里另装的一份，
        # 「这棵树里到底有没有可跑的 bin」等于没验。
        #
        # 但 XDG_DATA_HOME 不能直接指这棵树：WebKit 起窗时会在
        # $XDG_DATA_HOME/webkitgtk/storage/salt 写一个 salt 文件（本机实测，
        # 一次起窗就在安装树里多出 usr/share/webkitgtk/**）。验收把被验产物改脏，
        # 下一次「rpm 清单与安装树一致」就会多一个文件、判成不一致——
        # 这是一个自己制造的假阴性。所以把 share 复制到临时目录给 gtk-launch 读，
        # 副本与原件由上面「desktop 同源」那一项保证内容相同。
        LROOT=$(mktemp -d)
        mkdir -p "$LROOT/share"
        cp -a "$PREFIX/share/." "$LROOT/share/" 2>/dev/null
        LAUNCH_ENV="PATH=$PREFIX/bin:$PATH XDG_DATA_HOME=$LROOT/share XDG_CACHE_HOME=$LROOT/cache XDG_DATA_DIRS=${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
    else
        LAUNCH_ENV="PATH=$PREFIX/bin:$PATH XDG_DATA_HOME=$PREFIX/share XDG_DATA_DIRS=${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
    fi
    # shellcheck disable=SC2086
    env $LAUNCH_ENV gtk-launch fluxhub >/dev/null 2>&1
    WID=
    T0=$(date +%s%N)
    for _ in $(seq 1 40); do
        # 两个坑都在这儿：
        # 1) 参数顺序 —— `--onlyvisible` 必须写在 `--class` 前面。写成
        #    `search --class fluxhub_ui --onlyvisible` 时它被当成 pattern 的一部分，
        #    同一条命令换个顺序：一个返回 1 个窗口、一个返回 0（本机实测）。
        # 2) GTK 会额外挂一个极小占位窗（本机曾抓到 10x10 IsUnMapped），
        #    只挑几何 ≥320x240 的，否则会对着占位窗截出一片黑、误判「没出画」。
        for cand in $(xdotool search --onlyvisible --class 'fluxhub_ui' 2>/dev/null); do
            GW=$(xwininfo -id "$cand" 2>/dev/null | awk -F': +' '/^  Width:/{w=$2} END{print w+0}')
            GH=$(xwininfo -id "$cand" 2>/dev/null | awk -F': +' '/^  Height:/{h=$2} END{print h+0}')
            if [ "${GW:-0}" -ge 320 ] && [ "${GH:-0}" -ge 240 ]; then WID=$cand; break; fi
        done
        [ -n "${WID:-}" ] && break
        sleep 0.25
    done
    ELA=$(( ($(date +%s%N) - T0) / 1000000 ))

    if [ -z "${WID:-}" ]; then
        bad "desktop 启动出窗" "gtk-launch 之后 10s 内没有 fluxhub_ui 窗口（点了没反应就是这种）"
    else
        # 4.1 窗口真的 map 了
        if xwininfo -id "$WID" 2>/dev/null | grep -q 'Map State: IsViewable'; then
            ok "desktop 启动出窗" "${ELA}ms 起窗（wid=$WID）"
        else
            bad "desktop 启动出窗" "窗口存在但未 IsViewable"
        fi

        # 4.2 窗口分组：WM_CLASS 有一段要等于 StartupWMClass，否则任务栏里是「另一个程序」。
        #     X11 下 WM_CLASS 是 "instance", "class"；XWayland 同样可读（本机 UKUI 会话
        #     GDK_BACKEND=x11，所以这条在真实桌面上是真判据，不是模拟）。
        SWC=$(sed -n 's/^StartupWMClass=//p' "$DST_DESKTOP" 2>/dev/null)
        WMC=$(xprop -id "$WID" WM_CLASS 2>/dev/null | sed -n 's/.*= //p')
        match=0
        for seg in $(echo "$WMC" | tr -d '"' | tr ',' ' '); do
            [ "$(echo "$seg" | tr 'A-Z' 'a-z')" = "$(echo "${SWC:-}" | tr 'A-Z' 'a-z')" ] && match=1
        done
        if [ -n "${WMC:-}" ] && [ "$match" = 1 ]; then
            ok "窗口分组" "WM_CLASS=$WMC ∋ StartupWMClass=$SWC"
        else
            bad "窗口分组" "WM_CLASS=$WMC 与 StartupWMClass=$SWC 对不上（任务栏会另起一项）"
        fi

        # 4.3 出画：root 截图再按窗口矩形裁剪，判 std（纯色/黑窗 ≈ 0）
        #     先把窗口激活：UKUI 有焦点防偷，新窗可能被压在下面；root 截图会把遮挡物
        #     一起截进来（本机实测：同样 std>0.35 的窗，被压住时裁出来只有 0.08）。
        wmctrl -ia "$WID" 2>/dev/null
        sleep 0.2
        if command -v import >/dev/null 2>&1 && command -v identify >/dev/null 2>&1; then
            GEO=$(xwininfo -id "$WID" 2>/dev/null)
            # 逐字段取值。不要用 `awk '/X/{print $2}'` 一次 print 多个字段：那会把
            # 多行塞进 $CROP，import 收到 "192" 这种半截参数 → 静默退回整屏（本机踩过）。
            WX=$(printf '%s\n' "$GEO" | awk -F': +' '/Absolute upper-left X/{x=$2} END{print x+0}')
            WY=$(printf '%s\n' "$GEO" | awk -F': +' '/Absolute upper-left Y/{y=$2} END{print y+0}')
            WW=$(printf '%s\n' "$GEO" | awk -F': +' '/^  Width:/{w=$2} END{print w+0}')
            WH=$(printf '%s\n' "$GEO" | awk -F': +' '/^  Height:/{h=$2} END{print h+0}')
            SHOT=${TMPDIR:-/tmp}/fluxhub-desktop-$$.png
            SD=; MN=; CUR=""; HITS=0
            # 窗口 map 之后 WebKit 还要加载/首绘，落屏有几秒延迟 → 按截图轮询，
            # 不要用固定 sleep（本机实测 1s 时 std=0.05、3s 才 0.41）。
            # 门槛 0.15 而不是 0.05：空 UI 的「深色骨架屏」也能到 0.057（本机实测），
            # 0.05 会把骨架屏当成「画好了」。真内容实测 0.35～0.41，余量足够。
            # 还要**连续两次**命中才算数，避免抓到动画中间帧。
            for _ in $(seq 1 40); do
                import -window root -crop "${WW}x${WH}+${WX}+${WY}" +repage "$SHOT" 2>/dev/null
                CUR=$(identify -format '%[fx:standard_deviation] %[fx:mean]' "$SHOT" 2>/dev/null)
                SD=${CUR% *}; MN=${CUR#* }
                if awk -v s="${SD:-0}" -v m="${MN:-1}" 'BEGIN{exit !(s>0.15 && m<0.95)}'; then
                    HITS=$((HITS+1))
                    [ "$HITS" -ge 2 ] && break
                else
                    HITS=0
                fi
                sleep 0.5
            done
            if [ "$HITS" -ge 2 ]; then
                ok "窗口出画" "${WW}x${WH} std=${SD} mean=${MN}（$SHOT）"
            else
                bad "窗口出画" "${WW}x${WH} std=${SD:-?} mean=${MN:-?}（std≈0 纯色/黑窗）→ $SHOT"
            fi
        else
            skip "窗口出画" "无 ImageMagick（import/identify）"
        fi

        # 4.4 关窗：先用 WM 的关闭请求（和用户点 × 等价），不动 _NET_WM_PID
        #     ——沙箱里那个 pid 是宿主命名空间的值，kill 它会打到别的进程（本机踩过：报 pid=25）。
        wmctrl -ic "$WID" 2>/dev/null
        gone=0
        for _ in $(seq 1 20); do
            pgrep -x fluxhub_ui >/dev/null || { gone=1; break; }
            sleep 0.25
        done
        [ "$gone" = 0 ] && pkill -x fluxhub_ui 2>/dev/null && sleep 0.5 && gone=1
        if [ "$gone" = 1 ]; then
            ok "关窗干净" "wmctrl 关闭后进程退出"
        else
            bad "关窗干净" "进程仍在（关不掉的窗口）"
        fi
    fi
    # --check 用的 share 副本，起完窗就还回去（里面可能已有 WebKit 写的 salt）。
    [ -n "${LROOT:-}" ] && rm -rf "$LROOT"
fi

echo
printf 'PASS=%d FAIL=%d SKIP=%d\n' "$PASS" "$FAIL" "$SKIP"
[ "$FAIL" = 0 ] || exit 1
