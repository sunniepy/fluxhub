#!/usr/bin/env bash
# S9 x86_64 出包：先体检这台机器有没有条件，**有就真构建真出包，没有就说清缺哪一项**。
#
# 为什么不能「加个 --target 就完事」：这个项目链的是 GTK3 + webkit2gtk + libmpv，
# 交叉编译需要目标架构的 .so 与 .pc（不是只要 rust-std）。少一样，链接阶段就报
# `cannot find -lwebkit2gtk-4.0`，而错误信息不会告诉你「你缺的是 amd64 的 dev 包」。
#
# 用法：
#   bash packaging/build-x86.sh           # 体检 + （有条件时）构建 + 出包
#   bash packaging/build-x86.sh --check   # 只体检，不动任何东西
#
# 退出码：0 = 已出包 / 体检全绿；2 = 本机条件不足（会逐项说明缺什么）
set -uo pipefail

if [ -n "${FLUXHUB_PKG_ROOT:-}" ]; then
    ROOT=$FLUXHUB_PKG_ROOT
elif [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
else
    ROOT=$(pwd)
fi
cd "$ROOT" || exit 2

CHECK_ONLY=0
[ "${1:-}" = "--check" ] && CHECK_ONLY=1

TARGET=x86_64-unknown-linux-gnu
HOST_ARCH=$(uname -m)
PASS=0; FAIL=0; SKIP=0
ok()   { PASS=$((PASS+1)); printf '  \033[32m✓\033[0m %-20s %s\n' "$1" "${2:-}"; }
bad()  { FAIL=$((FAIL+1)); printf '  \033[31m✗\033[0m %-20s %s\n' "$1" "${2:-}"; }
skip() { SKIP=$((SKIP+1)); printf '  \033[33m-\033[0m %-20s %s\n' "$1" "${2:-}"; }

echo "x86_64 出包条件体检  host=$HOST_ARCH  target=$TARGET"

# ---------- A. 宿主就是 x86_64：不需要任何交叉，直接构建 ----------
if [ "$HOST_ARCH" = "x86_64" ]; then
    ok "宿主架构" "x86_64（原生构建，不需要交叉工具链）"
    if [ "$CHECK_ONLY" = 1 ]; then
        echo; printf 'PASS=%d FAIL=%d SKIP=%d\n' "$PASS" "$FAIL" "$SKIP"; exit 0
    fi
    echo
    echo "=== cargo build --release --offline --bins"
    ( cd src-tauri && cargo build --release --offline --bins ) || { echo "!! 构建失败" >&2; exit 1; }
    echo
    echo "=== packaging/build-pkg.sh"
    # build-pkg.sh 会读 dpkg --print-architecture（x86 机器上是 amd64）并校验 ELF 架构，
    # 所以这里不需要再传任何架构参数 —— 架构只有一个来源。
    bash packaging/build-pkg.sh || exit 1
    ls -lh packaging/out/*.deb 2>/dev/null
    exit 0
fi

# ---------- B. 宿主不是 x86_64：逐项查交叉条件 ----------
# 本机 aarch64 已确认的实际缺口（作为判据来源）：无 x86_64 rust-std、无 x86_64 交叉 cc、
# 无 /usr/x86_64-linux-gnu sysroot、无 pkg-config、docker socket 不可连。
skip "宿主架构" "$HOST_ARCH（交叉构建，需要下面每一项都齐）"

# B1 rust-std for target
if rustup target list --installed 2>/dev/null | grep -qx "$TARGET"; then
    ok "rust-std" "$TARGET"
else
    bad "rust-std" "缺 $TARGET（rustup target add $TARGET）"
fi

# B2 交叉 C 编译器/链接器
CC_X=
for c in x86_64-linux-gnu-gcc x86_64-linux-gnu-cc clang; do
    if command -v "$c" >/dev/null 2>&1; then CC_X=$(command -v "$c"); break; fi
done
if [ -n "$CC_X" ]; then
    ok "交叉 cc" "$CC_X"
else
    bad "交叉 cc" "无 x86_64-linux-gnu-gcc / clang（cargo 无法链接 x86 目标）"
fi

# B3 目标架构的 libc 与启动文件
SYSROOT_HIT=
for d in /usr/x86_64-linux-gnu /usr/lib/x86_64-linux-gnu; do
    if [ -e "$d/libc.so.6" ] || [ -e "$d/crt1.o" ]; then SYSROOT_HIT=$d; break; fi
done
if [ -n "$SYSROOT_HIT" ]; then
    ok "x86 sysroot" "$SYSROOT_HIT（libc + crt1.o）"
else
    bad "x86 sysroot" "无 amd64 的 libc/crt1.o（dpkg --add-architecture amd64 + libc6-dev:amd64）"
fi

# B4 GUI 依赖的目标架构 .pc —— 这一条最容易被忽略：链接的是 GTK/webkit/mpv，不是纯 Rust。
if ! command -v pkg-config >/dev/null 2>&1; then
    bad "目标 pkg-config" "无 pkg-config，无法解析 gtk+-3.0/webkit2gtk-4.0/libmpv"
else
    miss=""
    for m in gtk+-3.0 webkit2gtk-4.0 mpv; do
        pkg-config --exists "$m" 2>/dev/null || miss="$miss $m"
    done
    LIBDIR=$(pkg-config --variable=libdir gtk+-3.0 2>/dev/null)
    case "${LIBDIR:-}" in
        *x86_64*) ok "目标 pkg-config" "gtk webkit mpv 齐，libdir=$LIBDIR" ;;
        "") bad "目标 pkg-config" "查不到：${miss:-gtk+-3.0}（需要 amd64 的 -dev 包）" ;;
        *)  bad "目标 pkg-config" "解到的是宿主架构（libdir=$LIBDIR），不是 amd64 的 .pc" ;;
    esac
fi

# B5 容器兜底（真的能在 arm 上跑 x86 镜像时，这是最省事的一条）
DOCKER_OK=0
if command -v docker >/dev/null 2>&1 && timeout 5 docker info >/dev/null 2>&1; then
    DOCKER_OK=1
    if [ -e /proc/sys/fs/binfmt_misc/qemu-x86_64 ]; then
        ok "容器兜底" "docker 可连 + binfmt qemu-x86_64（可跑 amd64 容器）"
    else
        skip "容器兜底" "docker 可连，但没注册 binfmt qemu-x86_64（跑不了 amd64 镜像）"
    fi
else
    skip "容器兜底" "docker 不可连（socket 属主是 root，本用户不在 docker 组）"
fi

echo
printf 'PASS=%d FAIL=%d SKIP=%d\n' "$PASS" "$FAIL" "$SKIP"

if [ "$FAIL" != 0 ]; then
    cat >&2 <<EOF

本机（$HOST_ARCH）产不出 x86_64 包：上面 $FAIL 项缺失。这不是"再试一次就能过"的问题 ——
缺的是整套 x86_64 运行时与工具链，装它们需要 root + dpkg 多架构支持。三条可行路线：

  A. 找一台 x86_64 的麒麟 V10 SP1（版本一致，依赖才对得上）：
       cd <仓库> && bash packaging/build-x86.sh
     （宿主是 x86_64 时本脚本跳过全部体检，直接 build + 出包；
       包名会自动是 fluxhub_<ver>_amd64.deb，架构只有一个来源：dpkg --print-architecture）

  B. 在这台 arm 机器上装齐交叉环境（需要 root）：
       sudo dpkg --add-architecture amd64 && sudo apt update
       sudo apt install gcc-x86-64-linux-gnu libc6-dev:amd64 \\
                        libgtk-3-dev:amd64 libwebkit2gtk-4.0-dev:amd64 \\
                        libmpv-dev:amd64 pkg-config
       rustup target add $TARGET
       bash packaging/build-x86.sh

  C. docker + buildx + binfmt（本机 docker socket 不可连，故不可行；换机器可试）

本脚本在缺少条件时**不会**产出任何 .deb —— 在 arm 上把 Architecture 字段改成 amd64
打出来的包 dpkg 也照装，装完 exec format error。build-pkg.sh 现在会拦这种假包
（readelf 的 ELF 机器类型必须与 dpkg 架构一致）。
EOF
    exit 2
fi

[ "$CHECK_ONLY" = 1 ] && exit 0

# ---------- C. 条件齐了：真交叉构建 ----------
echo
echo "=== cargo build --release --offline --bins --target $TARGET"
LINKER_ENV=""
[ -n "$CC_X" ] && LINKER_ENV="CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=$CC_X"
( cd src-tauri && env $LINKER_ENV cargo build --release --offline --bins --target "$TARGET" ) || {
    echo "!! 交叉构建失败；若是找不到 -lwebkit2gtk-4.0 之类，说明目标架构的 dev 包没装齐" >&2
    exit 1
}

echo
echo "=== packaging/build-pkg.sh（产物取自 target/$TARGET/release）"
FLUXHUB_BIN_DIR="target/$TARGET/release" bash packaging/build-pkg.sh || exit 1
ls -lh packaging/out/*.deb 2>/dev/null
