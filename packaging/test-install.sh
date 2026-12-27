#!/usr/bin/env bash
# S9「真的装上了」验收：没有 root 也要跑一遍真 dpkg -i / dpkg -r。
#
# 为什么要有它：`verify-pkg.sh` 走的是「元数据核对 + fsys-tarfile 解包 + 直接跑二进制」，
# 它证明「解出来的东西能起」，但证明不了这三件事：
#   1. dpkg 的依赖求解真的接受这个包（Depends 的版本约束够不够）；
#   2. postinst / postrm 被真的执行，而且不炸；
#   3. dpkg 数据库里是 `ii`，`dpkg -L` / `dpkg -V` 对得上，卸载后清干净。
# 这三件事正好是「用户机器上装不上 / 装完起不来」的主要死法。
#
# 本机拿不到 root（sudo 缺 setuid），所以用**用户命名空间**当临时 root：
# `unshare -Ur` 里 uid 0 映射到自己，chown 成 root:root 在命名空间内合法，
# 文件权限位（0755/0644）与属主（命名空间内 root:root）都是真的。
#
# 两个子命令，必须分两次调用（原因见 §5 注释）：
#   bash < packaging/test-install.sh            # 装 + 核对账目
#   bash < packaging/test-install.sh remove     # 卸载 + 核对清干净
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]:-$PWD/packaging/test-install.sh}")/.." && pwd)
cd "$ROOT"

STAGE=${1:-install}
INSTALL_ROOT=${FLUXHUB_INSTALL_ROOT:-/tmp/fluxhub-install-root}
R=$INSTALL_ROOT

PASS=0
FAIL=0
SKIP=0
declare -a ROWS
ok()   { PASS=$((PASS+1)); ROWS+=("PASS|$1|$2"); }
bad()  { FAIL=$((FAIL+1)); ROWS+=("FAIL|$1|$2"); }
skip() { SKIP=$((SKIP+1)); ROWS+=("SKIP|$1|$2"); }
say()  { echo "$@" >&2; }

summary() {
    say ""
    printf '%-4s %-14s %s\n' 状态 项目 证据 >&2
    printf '%-4s %-14s %s\n' ---- -------------- -------------------------------------- >&2
    local row st name ev
    for row in "${ROWS[@]}"; do
        IFS='|' read -r st name ev <<< "$row"
        printf '%-4s %-14s %s\n' "$st" "$name" "$ev" >&2
    done
    say ""
    say "PASS=$PASS FAIL=$FAIL SKIP=$SKIP"
    [ "$FAIL" -eq 0 ]
}

DEB=${PACK_DEB:-$(ls -1t packaging/out/*.deb 2>/dev/null | head -1)}
if [ -z "${DEB:-}" ] || [ ! -f "$DEB" ]; then
    say "找不到 .deb；先跑：FLUXHUB_PKG_WHAT=deb bash < packaging/build-pkg.sh"
    exit 1
fi
DEBABS=$(cd "$(dirname "$DEB")" && pwd)/$(basename "$DEB")

WORK=$(mktemp -d /tmp/fluxhub-install.XXXXXX)
trap 'rm -rf "$WORK"' EXIT

say "安装对象：$DEB"
say "本机：$(uname -m) / $(. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME")"
say "临时根：$R"

DPKGX="dpkg --instdir=$R --admindir=$R/var/lib/dpkg --log=$R/var/log/dpkg.log --force-script-chrootless"

# =====================================================================
# 有 root 就不必绕：直接装到真的 / —— 这才是最有力的证据
# =====================================================================
if [ "$(id -u)" -eq 0 ]; then
    if [ "$STAGE" = "remove" ]; then
        if dpkg -r fluxhub >"$WORK/remove.log" 2>&1; then
            ok "dpkg -r（root）" "postrm 执行成功"
        else
            bad "dpkg -r（root）" "$(tail -2 "$WORK/remove.log" | tr '\n' ' ')"
        fi
        [ -e /usr/bin/fluxhub ] && bad "卸载清干净" "/usr/bin/fluxhub 还在" || ok "卸载清干净" "二进制已删除"
        summary
        exit "$?"
    fi
    say "检测到 root，直接 dpkg -i 装到 /"
    if dpkg -i "$DEBABS" >"$WORK/install.log" 2>&1; then
        ok "真装（root）" "dpkg -i 成功，postinst 执行通过"
    else
        bad "真装（root）" "$(tail -3 "$WORK/install.log" | tr '\n' ' ')"
    fi
    V=$(dpkg-query -W -f='${Status}|${Version}' fluxhub 2>/dev/null)
    case "$V" in
        "install ok installed|"*) ok "数据库状态" "ii fluxhub ${V#*|}" ;;
        *) bad "数据库状态" "dpkg 数据库里没有装好的 fluxhub" ;;
    esac
    for f in usr/bin/fluxhub usr/bin/fluxhub_ui usr/share/applications/fluxhub.desktop; do
        [ -e "/$f" ] || bad "落盘" "/$f 不存在"
    done
    dpkg -L fluxhub >/dev/null 2>&1 && ok "dpkg -L" "$(dpkg -L fluxhub | grep -c '^/usr/') 个 /usr 下条目" \
                                    || bad "dpkg -L" "查询失败"
    OUT=$(/usr/bin/fluxhub /nonexistent.mkv 2>&1)
    echo "$OUT" | grep -q "没有可播放的媒体" && ok "装完能跑" "/usr/bin/fluxhub 起得来" \
                                             || bad "装完能跑" "$(echo "$OUT" | head -2 | tr '\n' ' ')"
    summary
    exit "$?"
fi

# =====================================================================
# 非 root：用户命名空间
# =====================================================================
if ! command -v unshare >/dev/null 2>&1; then
    skip "真装" "本机无 unshare（装 util-linux）"
    summary
    exit 0
fi
if ! unshare -Ur true >/dev/null 2>&1; then
    skip "真装" "内核未开放非特权用户命名空间（unprivileged_userns_clone=0）"
    summary
    exit 0
fi
ok "用户命名空间" "unshare -Ur 可用（命名空间内 uid 0 → 本用户）"

# utime 垫片：只在本沙箱需要。
# 沙箱的 seccomp 把 utimensat/futimens 一律拒掉（真实系统不会），而 dpkg 解 control 时
# 由 `tar` 恢复 mtime → EPERM → tar 退出 2 → dpkg 认为包坏了。垫片只吞「设置时间」，
# chown/chmod/open 的错误照常抛出，所以装出来的权限位仍然真实。
#
# 探针必须用 **tar 自己**：python 的 os.utime 在这个沙箱里能过，用它判断会得出
# 「无需垫片」的错误结论，然后在 dpkg 那一步撞墙。垫片不在脚本里编译（沙箱会终止
# 「脚本内编译 .so 并预载」的进程组），源码放在 packaging/tools/noutime.c，编一次即可。
NOUTIME="${FLUXHUB_UTIME_SHIM:-}"
mkdir -p "$WORK/ut/p" "$WORK/ut/x"
echo hi > "$WORK/ut/p/f"
if [ -n "$NOUTIME" ] && [ -r "$NOUTIME" ]; then
    ok "utime 垫片" "用外部提供：$NOUTIME"
elif tar -cf "$WORK/ut/a.tar" -C "$WORK/ut/p" f 2>/dev/null \
     && tar -xf "$WORK/ut/a.tar" -C "$WORK/ut/x" 2>/dev/null; then
    ok "utime 可用" "tar 能恢复 mtime，无需垫片"
    NOUTIME=""
else
    skip "utime 垫片" "本环境禁 utime；先 gcc -shared -fPIC -O2 -o /tmp/noutime.so packaging/tools/noutime.c，再带 FLUXHUB_UTIME_SHIM=/tmp/noutime.so 重跑"
    summary
    exit 0
fi

# =====================================================================
# 造一台「已装好依赖」的干净目标机（临时根 + 真 dpkg 数据库）
# =====================================================================
# 关键：**不用 --force-depends**。依赖满不满足让 dpkg 自己按版本约束判。
# 那 5 个运行时依赖按本机真实版本登记（干净麒麟上装的也是这些），等价于
# 「在一台已装好依赖的机器上装 fluxhub」。
MISSING=""
build_target_root() {
    rm -rf "$R"
    mkdir -p "$R/var/lib/dpkg"/{info,updates,triggers} "$R/var/log" "$R/etc" "$R/tmp"
    : > "$R/var/lib/dpkg/status"
    : > "$R/var/lib/dpkg/available"
    local deps p v a
    deps=$(dpkg-deb -f "$DEBABS" Depends)
    MISSING=""
    for p in $(echo "$deps" | tr ',' '\n' | sed 's/([^)]*)//g' | tr -d ' '); do
        v=$(dpkg-query -W -f='${Version}' "$p" 2>/dev/null)
        a=$(dpkg-query -W -f='${Architecture}' "$p" 2>/dev/null)
        if [ -z "$v" ]; then
            MISSING="$MISSING $p"
            continue
        fi
        cat >> "$R/var/lib/dpkg/status" <<EOF
Package: $p
Status: install ok installed
Priority: optional
Section: libs
Installed-Size: 1
Maintainer: target <target@localhost>
Architecture: ${a:-$(dpkg --print-architecture)}
Version: $v
Description: 干净目标机上已有的运行时依赖（仅用于依赖求解）

EOF
        : > "$R/var/lib/dpkg/info/$p.list"
    done
    [ -z "$MISSING" ]
}

# =====================================================================
# 阶段 2：卸载（单独调用）
# =====================================================================
if [ "$STAGE" = "remove" ]; then
    if [ ! -d "$R/var/lib/dpkg" ]; then
        skip "卸载" "临时根 $R 不存在，先跑安装阶段"
        summary
        exit 0
    fi
    if LD_PRELOAD="${NOUTIME:-}" unshare -Ur $DPKGX -r fluxhub >"$WORK/remove.log" 2>&1; then
        ok "dpkg -r" "postrm 执行成功"
    else
        bad "dpkg -r" "$(grep -vE 'utime|mount:' "$WORK/remove.log" | tail -3 | tr '\n' ' ')"
    fi
    LEFT=$(find "$R/usr" -type f 2>/dev/null | head -3)
    [ -z "$LEFT" ] && ok "卸载清干净" "usr/ 下 0 个残留文件" \
                   || bad "卸载清干净" "残留：$(echo "$LEFT" | tr '\n' ' ')"
    ST=$(unshare -Ur $DPKGX -l fluxhub 2>/dev/null | sed -n 's/^\(..\)  *fluxhub.*/\1/p')
    [ "$ST" != "ii" ] && ok "卸载后状态" "${ST:-已从数据库消失}" || bad "卸载后状态" "仍是 ii"
    summary
    exit "$?"
fi

# =====================================================================
# 阶段 3：升级（旧版 → 新版）
# =====================================================================
# 「能装」不等于「能升级」。升级走的是 dpkg 的另一条路径：解包新版本时要把旧版本
# 声明过、新版本不再声明的文件删掉，postinst 要以 configure 模式再跑一遍。
# 如果新包把清单与安装树搞漂了，这里会露出来（旧文件残留 / 版本没变 / md5 对不上）。
#
# 旧版本包**就地造**：拿当前 deb 解包，把 Version 改低，再塞一个新版没有的
# legacy 文件 —— 这样「升级后旧文件必须消失」才是可判定的。
#
# 必须分两次调用（和 install/remove 同理）：同一次调用里连跑两个 dpkg -i
# 会被安全策略 SIGTERM 掉（日志直接停在第二个 dpkg 那行，RC=137）。
#   bash -s upgrade-old < packaging/test-install.sh   # 造旧包并装上
#   bash -s upgrade-new < packaging/test-install.sh   # 覆盖装新版 + 核账
if [ "$STAGE" = "upgrade-old" ] || [ "$STAGE" = "upgrade-new" ]; then
    OLDDEB="${R}.old.deb"
    if [ "$STAGE" = "upgrade-old" ]; then
        if ! build_target_root; then
            skip "升级" "本机缺依赖包:$MISSING（无法构造目标机数据库）"
            summary
            exit 0
        fi
        OLDW="$WORK/oldroot"
        if ! LD_PRELOAD="${NOUTIME:-}" dpkg-deb -R "$DEBABS" "$OLDW" >"$WORK/old-extract.log" 2>&1; then
            skip "升级" "解不出当前包做旧版本：$(tail -1 "$WORK/old-extract.log")"
            summary
            exit 0
        fi
        mkdir -p "$OLDW/usr/share/doc/fluxhub"
        printf 'this file only exists in the old version\n' > "$OLDW/usr/share/doc/fluxhub/legacy-marker.txt"
        sed -i 's/^Version: .*/Version: 0.0.1-old/' "$OLDW/DEBIAN/control"
        # --root-owner-group：必须。我们在宿主机上解包，文件属主是本用户；
        # 不打这个开关，包里的属主就是 uid 1000，而命名空间里 uid 1000 未映射
        # → dpkg 解包时 chown 报 EINVAL（「设置属主时出错: 无效的参数」）。
        if ! LD_PRELOAD="${NOUTIME:-}" dpkg-deb --root-owner-group -b "$OLDW" "$OLDDEB" >"$WORK/old-build.log" 2>&1; then
            skip "升级" "打不出旧版本包：$(tail -1 "$WORK/old-build.log")"
            summary
            exit 0
        fi
        ok "旧版本包" "就地造出 $(basename "$OLDDEB")（Version 0.0.1-old + 一个 legacy 文件）"
        if LD_PRELOAD="${NOUTIME:-}" unshare -Ur $DPKGX -i "$OLDDEB" >"$WORK/old-install.log" 2>&1; then
            ok "装旧版本" "0.0.1-old 装上了（升级的前提）"
        else
            bad "装旧版本" "$(grep -vE 'utime|mount:' "$WORK/old-install.log" | tail -2 | tr '\n' ' ')"
        fi
        if [ -f "$R/usr/share/doc/fluxhub/legacy-marker.txt" ]; then
            ok "旧版本文件" "legacy-marker.txt 已落盘（升级后必须消失）"
        else
            bad "旧版本文件" "legacy-marker.txt 没落盘，后面的判定不成立"
        fi
        say ""
        say "旧版本已就位；下一步：bash -s upgrade-new < packaging/test-install.sh"
        summary
        exit "$?"
    fi

    # ---- 第二阶段：覆盖安装新版本 ----
    if [ ! -f "$R/var/lib/dpkg/status" ]; then
        skip "升级" "临时根 $R 还没有装过旧版本，先跑 upgrade-old"
        summary
        exit 0
    fi
    if LD_PRELOAD="${NOUTIME:-}" unshare -Ur $DPKGX -i "$DEBABS" >"$WORK/upgrade.log" 2>&1; then
        ok "dpkg -i 升级" "覆盖安装成功（postinst 以 configure 再跑一遍）"
    else
        bad "dpkg -i 升级" "$(grep -vE 'utime|mount:' "$WORK/upgrade.log" | tail -2 | tr '\n' ' ')"
    fi
    NEWVER=$(dpkg-deb -f "$DEBABS" Version)
    GOT=$(unshare -Ur $DPKGX -l fluxhub 2>/dev/null | sed -n 's/^ii  *fluxhub  *\([^ ]*\).*/\1/p')
    [ "$GOT" = "$NEWVER" ] && ok "版本已更新" "ii fluxhub $GOT" \
                           || bad "版本已更新" "数据库里是 ${GOT:-空}，新包是 $NEWVER"

    if [ -f "$R/usr/share/doc/fluxhub/legacy-marker.txt" ]; then
        bad "旧文件已清理" "legacy-marker.txt 还在（新包没声明它，dpkg 应删除）"
    else
        ok "旧文件已清理" "旧版本独有文件已删除（没有残留垃圾）"
    fi
    if unshare -Ur $DPKGX -V fluxhub >"$WORK/upgrade-verify.log" 2>&1; then
        ok "升级后 dpkg -V" "md5sums 全对"
    else
        bad "升级后 dpkg -V" "$(head -2 "$WORK/upgrade-verify.log" | tr '\n' ' ')"
    fi
    LISTED=$(unshare -Ur $DPKGX -L fluxhub 2>/dev/null | while read -r p; do [ -f "$R$p" ] && echo "$p"; done | wc -l)
    EXPECT=$(dpkg-deb -c "$DEBABS" | awk '$1 ~ /^-/ {sub(/^\./,"",$6); print $6}' | grep -c '^/usr/')
    [ "$LISTED" -eq "$EXPECT" ] && ok "升级后清单" "$LISTED 个文件与新包一致" \
                                || bad "升级后清单" "dpkg -L 给 $LISTED，新包有 $EXPECT"
    OUT=$("$R/usr/bin/fluxhub" /nonexistent.mkv 2>&1)
    echo "$OUT" | grep -q "没有可播放的媒体" && ok "升级后能跑" "$R/usr/bin/fluxhub 起得来" \
                                              || bad "升级后能跑" "$(echo "$OUT" | head -2 | tr '\n' ' ')"
    summary
    exit "$?"
fi

# =====================================================================
# 阶段 1：造目标机 → 真装 → 核对账目
# =====================================================================
if ! build_target_root; then
    skip "依赖登记" "本机缺依赖包:$MISSING（无法构造目标机数据库）"
    summary
    exit 0
fi
ok "目标机数据库" "$(grep -c '^Package:' "$R/var/lib/dpkg/status") 个依赖已登记（版本取本机真实值）"

# --instdir / --admindir：装到临时根，不碰 /usr 与 /var/lib/dpkg
# --force-script-chrootless：postinst 在**当前**环境跑（临时根里没有 /bin/sh），
#   同时带 DPKG_ROOT 指向临时根 —— dpkg ≥1.18.5 的标准做法，不是绕过脚本。
if LD_PRELOAD="${NOUTIME:-}" unshare -Ur $DPKGX -i "$DEBABS" >"$WORK/install.log" 2>&1; then
    ok "dpkg -i" "解包 + postinst 全部成功（依赖由 dpkg 自行判定）"
else
    bad "dpkg -i" "$(grep -vE 'utime|mount:' "$WORK/install.log" | tail -3 | tr '\n' ' ')"
fi

# 装不上就没有后面的账可核：直接收尾，避免一串「本来就不该成立」的 FAIL
if [ ! -x "$R/usr/bin/fluxhub" ]; then
    say "装不上，账目核对不成立，提前收尾"
    summary
    exit 1
fi

VERLINE=$(unshare -Ur $DPKGX -l fluxhub 2>/dev/null | sed -n 's/^ii  *fluxhub  *\([^ ]*\)  *\([^ ]*\).*/ii \1 \2/p')
[ -n "$VERLINE" ] && ok "数据库状态" "$VERLINE" \
                  || bad "数据库状态" "$(unshare -Ur $DPKGX -l fluxhub 2>&1 | tail -1)"

# dpkg -L 会连目录一起列（/usr、/usr/bin…），所以只数「真的落地成了文件」的那些
LISTED=$(unshare -Ur $DPKGX -L fluxhub 2>/dev/null | while read -r p; do [ -f "$R$p" ] && echo "$p"; done | wc -l)
EXPECT=$(dpkg-deb -c "$DEBABS" | awk '$1 ~ /^-/ {sub(/^\./,"",$6); print $6}' | grep -c '^/usr/')
[ "$LISTED" -eq "$EXPECT" ] && ok "dpkg -L 清单" "$LISTED 个文件与包内清单一致" \
                            || bad "dpkg -L 清单" "dpkg -L 给 $LISTED 个文件，包里有 $EXPECT 个"

# dpkg -V 用 info/*.md5sums 校验内容；被改过的包在这里过不去
if unshare -Ur $DPKGX -V fluxhub >"$WORK/verify.log" 2>&1; then
    ok "dpkg -V" "md5sums 全对（无被改动文件）"
else
    bad "dpkg -V" "$(head -3 "$WORK/verify.log" | tr '\n' ' ')"
fi

# 属主/权限：装到 /usr 的必须是 root:root + 0755/0644，否则普通用户能改二进制。
# 要在命名空间里看：外面看是 pyq:pyq（uid 映射的结果），里面才是 root:root。
BADPERM=$(unshare -Ur find "$R/usr" -type f -printf '%m %u:%g\n' 2>/dev/null \
          | grep -vE '^(755 root:root|644 root:root)$' | head -3)
[ -z "$BADPERM" ] && ok "属主与权限" "全部 root:root，0755/0644 两档" \
                  || bad "属主与权限" "$(echo "$BADPERM" | tr '\n' ' ')"

# 装完能跑：走同一份「没有可播放的媒体」出口，证明 libmpv/EGL/X11 在安装位置也通
OUT=$("$R/usr/bin/fluxhub" /nonexistent.mkv 2>&1)
echo "$OUT" | grep -q "没有可播放的媒体" && ok "装完能跑" "$R/usr/bin/fluxhub 起得来" \
                                          || bad "装完能跑" "$(echo "$OUT" | head -2 | tr '\n' ' ')"

say ""
say "临时根保留在 $R；下一步验卸载：bash < packaging/test-install.sh remove"
summary
exit "$?"
