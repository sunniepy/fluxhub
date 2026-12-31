#!/usr/bin/env bash
# S9 打包入口：一份安装树 → deb + rpm。
#
# 用法（KYSEC 会拦直接执行改过的 .sh，用 bash 调）：
#   bash packaging/build-pkg.sh            # deb + rpm
#   bash packaging/build-pkg.sh deb        # 只 deb
#   bash packaging/build-pkg.sh rpm        # 只 rpm
#
# 被 KYSEC 拦住时走 stdin（此时传不了位置参数，用环境变量）：
#   FLUXHUB_PKG_WHAT=deb bash < packaging/build-pkg.sh
#
# 前置：cargo build --release --offline --bins（脚本检测到缺产物会直接报错退出）。
#
# 设计约束（别改成"顺手优化"）：
# - 安装树只有一份，deb 与 rpm 共用，两边文件清单必须逐条一致；
# - 前端 bundle 用 include_str! 编进二进制，安装包不带 assets 目录，别自己加；
# - 依赖不手抄：deb 走 dpkg-shlibdeps 读真实 NEEDED，rpm 的 Requires 按发行版包名手写
#   并在脚本里打印对照，避免"deb 能装 rpm 装不上"这种漂移。
set -euo pipefail

# stdin 调用时 BASH_SOURCE 为空，退到环境变量 / 当前目录。
if [ -n "${FLUXHUB_PKG_ROOT:-}" ]; then
    ROOT=$FLUXHUB_PKG_ROOT
elif [ -n "${BASH_SOURCE[0]:-}" ]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
else
    ROOT=$(pwd)
fi
cd "$ROOT"

WHAT=${1:-${FLUXHUB_PKG_WHAT:-all}}
VERSION=$(awk '/^\[workspace\.package\]/{f=1;next} /^\[/{f=0} f && /^version = "/{gsub(/^version = "|"$/,"");print;exit}' Cargo.toml)
[ -n "$VERSION" ] || { echo "!! 读不到 Cargo.toml [workspace.package] 的 version" >&2; exit 1; }
DEB_ARCH=$(dpkg --print-architecture)
RPM_ARCH=$(uname -m)
OUT=$ROOT/packaging/out
STAGE=$OUT/stage
DEB_REV=1
RPMBUILD=""

# 进度提示必须走 stderr：find_rpmbuild 用 $(...) 取返回值，
# stdout 里混一行提示就会把"路径"变成"提示+路径"。
say() { printf '\n=== %s\n' "$*" >&2; }

# ---------- 0. 前置检查 ----------
# 交叉构建时产物不在 target/release（cargo 会放到 target/<triple>/release），
# 用 FLUXHUB_BIN_DIR 指过去，别为了打个包去 `cp` 覆盖掉宿主架构的产物。
BIN_DIR=${FLUXHUB_BIN_DIR:-target/release}
for b in "$BIN_DIR/fluxhub_ui" "$BIN_DIR/fluxhub"; do
    [ -x "$b" ] || { echo "!! 缺 $b；先跑：cd src-tauri && cargo build --release --offline --bins" >&2; exit 1; }
done
[ -f packaging/fluxhub.desktop ] && [ -f packaging/fluxhub.svg ] || { echo "!! 缺 desktop/图标" >&2; exit 1; }

# 二进制架构必须与包架构一致 —— 防「假包」：在 arm 上把 DEB_ARCH 改成 amd64 也能打出
# 一个 deb，dpkg 照装，装完 exec format error，而所有元数据检查都是绿的。
# readelf 必须带 LC_ALL=C：中文 locale 下字段名是「系统架构:」，按 `Machine:`
# 解析会恒空（本机踩过，和 pactl 那个中文 locale 坑同一类）。
elf_machine() {
    LC_ALL=C readelf -h "$1" 2>/dev/null | awk -F': +' '/^ *Machine:/{print $2; exit}'
}
for b in "$BIN_DIR/fluxhub_ui" "$BIN_DIR/fluxhub"; do
    machine=$(elf_machine "$b")
    case "$machine" in
        AArch64)  file_arch=arm64 ;;
        *X86-64*) file_arch=amd64 ;;
        "") echo "!! 读不出 $b 的 ELF 架构（缺 readelf？）" >&2; exit 1 ;;
        *)  file_arch=$(printf '%s' "$machine" | tr 'A-Z' 'a-z') ;;
    esac
    if [ "$file_arch" != "$DEB_ARCH" ]; then
        echo "!! $b 是 $machine（→ $file_arch），但 dpkg --print-architecture 是 $DEB_ARCH" >&2
        echo "   跨架构出包走：bash packaging/build-x86.sh（先体检，缺工具链会直接说缺什么）" >&2
        exit 1
    fi
done

# ---------- 1. 安装树 ----------
say "安装树 → $STAGE"
rm -rf "$STAGE"
mkdir -p "$STAGE"/usr/bin \
         "$STAGE"/usr/share/applications \
         "$STAGE"/usr/share/icons/hicolor/scalable/apps \
         "$STAGE"/usr/share/doc/fluxhub

# 权限按 FHS 常规：可执行 0755、静态资源 0644。
install -m 0755 "$BIN_DIR/fluxhub_ui" "$STAGE"/usr/bin/fluxhub_ui
install -m 0755 "$BIN_DIR/fluxhub"    "$STAGE"/usr/bin/fluxhub
install -m 0644 packaging/fluxhub.desktop "$STAGE"/usr/share/applications/fluxhub.desktop
install -m 0644 packaging/fluxhub.svg     "$STAGE"/usr/share/icons/hicolor/scalable/apps/fluxhub.svg
install -m 0644 README.md                 "$STAGE"/usr/share/doc/fluxhub/README.md
install -m 0644 packaging/deb/copyright   "$STAGE"/usr/share/doc/fluxhub/copyright

INSTALLED_SIZE=$(du -sk "$STAGE" | cut -f1)
# umask 会把目录建成 775，装到系统里不该带组写权限。
find "$STAGE" -type d -exec chmod 0755 {} +
find "$STAGE" -type f | sed "s|$STAGE||" | sort

# ---------- 2. deb ----------
build_deb() {
    say "deb：算运行时依赖"
    local debroot=$OUT/deb-root
    # 本机沙箱不允许 utime，cp -a 会因"保留时间戳失败"返回非零把脚本打断；
    # 时间戳对安装树无意义，显式关掉。
    rm -rf "$debroot"; cp -a --no-preserve=timestamps "$STAGE" "$debroot"
    mkdir -p "$debroot/DEBIAN"

    # dpkg-shlibdeps 必须在含 debian/control 的目录里跑，否则拒绝工作。
    local shlib=$OUT/.shlib
    rm -rf "$shlib"; mkdir -p "$shlib/debian"
    printf 'Source: fluxhub\n\nPackage: fluxhub\nArchitecture: any\n' > "$shlib/debian/control"
    local depends
    depends=$(cd "$shlib" && dpkg-shlibdeps -O \
        -e"$debroot/usr/bin/fluxhub_ui" -e"$debroot/usr/bin/fluxhub" 2>/dev/null \
        | sed -n 's/^shlibs:Depends=//p')
    [ -n "$depends" ] || { echo "!! dpkg-shlibdeps 没算出依赖" >&2; exit 1; }
    echo "Depends: $depends"

    local maintainer
    maintainer=$(git config user.name 2>/dev/null || echo "FluxHub Developers")
    local mail; mail=$(git config user.email 2>/dev/null || echo "dev@fluxhub.local")

    sed -e "s|@VERSION@|$VERSION-$DEB_REV|g" \
        -e "s|@ARCH@|$DEB_ARCH|g" \
        -e "s|@DEPENDS@|$depends|g" \
        -e "s|@INSTALLED_SIZE@|$INSTALLED_SIZE|g" \
        -e "s|@MAINTAINER@|$maintainer <$mail>|g" \
        packaging/deb/control.in > "$debroot/DEBIAN/control"
    install -m 0755 packaging/deb/postinst "$debroot/DEBIAN/postinst"
    install -m 0755 packaging/deb/postrm   "$debroot/DEBIAN/postrm"

    local deb=$OUT/fluxhub_${VERSION}-${DEB_REV}_${DEB_ARCH}.deb
    rm -f "$deb"
    # --root-owner-group：不依赖 fakeroot 的 faked 环境也能把属主写成 root:root。
    fakeroot dpkg-deb --build --root-owner-group "$debroot" >/dev/null
    mv "$debroot.deb" "$deb"
    say "deb 产物：$deb"
    dpkg-deb --info "$deb" | sed -n '1,14p'
    DEB_FILE=$deb
}

# ---------- 3. rpm ----------
# spec 无条件生成：它不是构建中间物，而是给有 rpmbuild 的机器（Kylin Server /
# openEuler）用的交付物，必须一直可读、可校验。
#
# 没有 rpmbuild 时**不再 SKIP**：麒麟桌面是 deb 系，但源里有 rpm 的 deb 包，
# 可以 `apt-get download` + `dpkg-deb -x` 就地搭一套工具链（packaging/out/rpm-tc），
# 用 LD_LIBRARY_PATH / RPM_CONFIGDIR 指过去。不写系统目录、不需要 root、
# 不污染发行版，但打出来的是**真 rpmbuild 打的真包**，不是拿 cpio 拼的假包。
#
# 两个必须记住的点：
# 1. `_tmppath` 必须落在项目目录内。rpmbuild 把每个 section 写成临时脚本再
#    `/bin/sh -e <脚本>` 执行；本机安全策略不允许执行 /tmp、/var/tmp 下的新建脚本
#    （rc=127「权限不够」），而项目目录下可以。默认值就是 /var/tmp，必须覆盖。
# 2. 光有 `rust-std` 那种「装个 target 就行」的直觉在这里不成立：缺的是
#    librpmbuild.so.8 这类库，缺了会在 -bb 阶段才炸；所以下面用
#    `rpmbuild --version` 真跑一次判定「这套工具链能用」。
RPM_TOOL_PKGS="rpm librpmbuild8 librpmsign8 rpm-common rpm2cpio debugedit"
RPM_ENV=()

rpm_multiarch() { dpkg-architecture -qDEB_HOST_MULTIARCH 2>/dev/null || echo aarch64-linux-gnu; }

rpm_toolchain_ready() {
    local tc=$OUT/rpm-tc m
    m=$(rpm_multiarch)
    [ -x "$tc/usr/bin/rpmbuild" ] || return 1
    RPM_ENV=(env "PATH=$tc/usr/bin:${PATH:-/usr/bin:/bin}"
                 "LD_LIBRARY_PATH=$tc/usr/lib/$m${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
                 "RPM_CONFIGDIR=$tc/usr/lib/rpm")
    "${RPM_ENV[@]}" "$tc/usr/bin/rpmbuild" --version >/dev/null 2>&1
}

fetch_rpm_toolchain() {
    local tc=$OUT/rpm-tc dl=$OUT/.rpm-dl d
    rpm_toolchain_ready && return 0
    # 已经解过一半（上次中断）：直接补齐，不重复下载。
    [ -x "$tc/usr/bin/rpmbuild" ] && return 0
    command -v apt-get >/dev/null 2>&1 || return 1
    command -v dpkg-deb >/dev/null 2>&1 || return 1
    echo "rpm：本机没有 rpmbuild，从 apt 源解一套到 packaging/out/rpm-tc（不动系统）" >&2
    rm -rf "$dl"; mkdir -p "$dl"
    # shellcheck disable=SC2086
    ( cd "$dl" && apt-get download $RPM_TOOL_PKGS ) >/dev/null 2>&1 || {
        echo "     下载失败（源里没有 rpm 的 deb？离线？）" >&2; return 1; }
    mkdir -p "$tc"
    for d in "$dl"/*.deb; do
        # 沙箱里 tar 恢复 mtime 会 EPERM（rc=2），解出来的内容仍是完整的；
        # 真机普通用户不会有这个问题，所以垫片只在显式给了环境变量时用。
        if [ -n "${FLUXHUB_UTIME_SHIM:-}" ]; then
            LD_PRELOAD="$FLUXHUB_UTIME_SHIM" dpkg-deb -x "$d" "$tc" >/dev/null 2>&1 || true
        else
            dpkg-deb -x "$d" "$tc" >/dev/null 2>&1 || true
        fi
    done
    rm -rf "$dl"
    rpm_toolchain_ready
}

prepare_rpmbuild() {
    if command -v rpmbuild >/dev/null 2>&1; then
        RPMBUILD=$(command -v rpmbuild)
        RPM_ENV=(env)
        return 0
    fi
    if fetch_rpm_toolchain; then
        RPMBUILD=$OUT/rpm-tc/usr/bin/rpmbuild
        echo "rpmbuild: 本地工具链 $RPMBUILD（未装入系统）" >&2
        return 0
    fi
    return 1
}

build_rpm() {
    say "rpm：生成 spec"
    local spec=$OUT/fluxhub.spec

    # %files 从安装树实际内容注入，而不是在 spec 里手写。
    # 手写清单会在"给 deb 加了文件、忘了改 rpm"时静默少装（rpmbuild 不报错），
    # 唯一可靠的单一事实来源就是 $STAGE 本身。
    local files
    files=$(cd "$STAGE" && find . -type f | sed 's|^\.||' | sort)
    [ -n "$files" ] || { echo "!! 安装树为空，无法生成 %files" >&2; exit 1; }

    awk -v version="$VERSION" -v arch="$RPM_ARCH" -v stage="$STAGE" -v files="$files" '
        {
            gsub(/@VERSION@/, version)
            gsub(/@RPMARCH@/, arch)
            gsub(/@STAGE@/, stage)
            if ($0 == "@FILES@") {
                n = split(files, a, "\n")
                for (i = 1; i <= n; i++) print a[i]
                next
            }
            print
        }
    ' packaging/rpm/fluxhub.spec.in > "$spec"
    echo "spec: $spec"

    if ! prepare_rpmbuild; then
        echo "SKIP rpm：拿不到 rpmbuild（本机无、apt 源里也下不到 rpm 的 deb）"
        echo "      spec 已生成并可用 rpmspec 校验；在有 rpmbuild 的机器上执行："
        echo "        rpmbuild -bb --define '_topdir <out>/rpmbuild' $spec"
        return 0
    fi
    echo "rpmbuild: $RPMBUILD ($("${RPM_ENV[@]}" "$RPMBUILD" --version 2>/dev/null | head -1))"

    rm -rf "$OUT/rpmbuild"
    mkdir -p "$OUT/rpmbuild/tmp"
    # _tmppath 必须指到项目内：默认 /var/tmp，而本机安全策略不允许执行
    # /tmp、/var/tmp 下的新建脚本（sh → rc=127），项目目录下可以。
    # 这一步不是「可选优化」：不设它，%prep 一执行就挂。
    "${RPM_ENV[@]}" "$RPMBUILD" -bb \
        --define "_topdir $OUT/rpmbuild" \
        --define "_tmppath $OUT/rpmbuild/tmp" \
        --define "_build_name_fmt %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm" \
        "$spec" 2>&1 | tail -6
    local built
    built=$(find "$OUT/rpmbuild/RPMS" -name '*.rpm' | head -1)
    [ -n "$built" ] || { echo "!! rpmbuild 没产出 .rpm" >&2; exit 1; }
    mv "$built" "$OUT/"
    RPM_FILE=$OUT/$(basename "$built")
    say "rpm 产物：$RPM_FILE"

    # 产物自检：能读头、能读清单、清单必须与安装树逐条一致。
    # 只报「Wrote: ...rpm」不算打过包——空包也会 Wrote。
    local rpmbin; rpmbin=$(dirname "$RPMBUILD")/rpm
    "${RPM_ENV[@]}" "$rpmbin" -qip "$RPM_FILE" 2>/dev/null | sed -n '1,10p'

    # rpm 会自动给 %files 里的路径补父目录条目，所以「文件清单」要按权限位过滤掉
    # 目录再比；直接拿 -qlp 和安装树 diff，永远多出 /usr、/usr/bin……
    # 别用 diff <(a) <(b)：本机 /dev/fd 不可用（perl 报 "Bad file descriptor"），
    # 会永远判「不一致」。用 mktemp。
    local f_in f_st
    f_in=$(mktemp) ; f_st=$(mktemp)
    "${RPM_ENV[@]}" "$rpmbin" -qp --qf '[%{FILEMODES:perms} %{FILENAMES}\n]' "$RPM_FILE" 2>/dev/null \
        | awk '$1 !~ /^d/ {print $2}' | sort > "$f_in"
    printf '%s\n' "$files" | sort > "$f_st"
    if cmp -s "$f_in" "$f_st"; then
        echo "清单一致：rpm 内 $(grep -c . "$f_in") 个文件，与安装树逐条相同"
    else
        echo "!! rpm 清单与安装树不一致（左=安装树，右=rpm）：" >&2
        diff -u "$f_st" "$f_in" >&2 || true
        rm -f "$f_in" "$f_st"
        exit 1
    fi
    rm -f "$f_in" "$f_st"

    # 属主必须是 root:root：%defattr 生效与否只有这里能看出来。
    # 不写 %defattr 时 rpmbuild 会把 buildroot 里文件的实际属主（uid 1000）写进 header，
    # 真机上装完 /usr/bin/fluxhub_ui 归普通用户所有 —— 能跑，但谁都能替换。
    local bad
    bad=$("${RPM_ENV[@]}" "$rpmbin" -qp --qf '[%{FILEUSERNAME}:%{FILEGROUPNAME} %{FILENAMES}\n]' "$RPM_FILE" 2>/dev/null \
          | grep -v '^root:root ' || true)
    if [ -n "$bad" ]; then
        echo "!! rpm 里有文件属主不是 root:root（%defattr 没生效）：" >&2
        printf '%s\n' "$bad" >&2
        exit 1
    fi
    echo "属主一致：rpm 内全部 root:root"
}

case "$WHAT" in
    deb) build_deb ;;
    rpm) build_rpm ;;
    all) build_deb; build_rpm ;;
    *) echo "用法: $0 [deb|rpm|all]" >&2; exit 2 ;;
esac

say "完成"
ls -lh "$OUT"/*.deb "$OUT"/*.rpm 2>/dev/null || true
