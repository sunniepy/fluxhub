#!/usr/bin/env bash
# S9 rpm 验收：证明「.rpm 是真的打出来的、能装、装出来和 deb 是同一份东西」。
#
# 用法（KYSEC 会拦直接执行改过的 .sh）：
#   bash < packaging/verify-rpm.sh
#   PACK_RPM=packaging/out/fluxhub-0.6.0-1.aarch64.rpm bash < packaging/verify-rpm.sh
#
# 为什么需要这个脚本：`rpmbuild` 打出文件时会打印 `Wrote: ...rpm`，
# 一个只含空目录的包也会 Wrote。所以「打出来了」不算证据，下面每一条都要能复查：
#   1) 头能读、架构对、摘要对（rpmkeys --checksig）；
#   2) 清单与安装树逐条一致（rpm 会自动补父目录条目，比的是**非目录**文件）；
#   3) 属主全 root:root（%defattr 生效；不写它 rpmbuild 会写 uid 1000）；
#   4) %post/%postun 与 deb 的 postinst/postrm 等价（rpm 侧最容易漏的一段）；
#   5) 自动 SONAME 依赖里有 libmpv/EGL/X11（证明装进去的是真二进制，不是空壳）；
#   6) 真装进临时根：文件落地、内容 sha256 与安装树逐字节一致、卸载干净；
#   7) 升级路径：就地造一个旧版（多一个 legacy 文件）→ 装旧版 → -Uvh 新版，
#      断言版本换了、旧文件被清掉、二进制与安装树仍是同一份（deb 侧已有对等项）。
#
# 第 6 项为什么要 unshare：`rpm --root` 会 chroot，而本机没有 CAP_SYS_CHROOT；
# 在用户命名空间里 uid 0 拥有该 capability，且 chown 到 "root"（= 宿主自己）也合法。
# 这不是模拟：chroot 之后 rpm 看到的 `/usr` 就是那个根里的 /usr。
#
# 工具链：优先用系统 rpmbuild；没有就用 packaging/out/rpm-tc（build-pkg.sh 从 apt
# 源解出来的那一套），不写系统目录。
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]:-$PWD/packaging/verify-rpm.sh}")/.." && pwd)
cd "$ROOT"

PASS=0
FAIL=0
SKIP=0
declare -a ROWS
ok()   { PASS=$((PASS+1)); ROWS+=("PASS|$1|$2"); }
bad()  { FAIL=$((FAIL+1)); ROWS+=("FAIL|$1|$2"); }
skip() { SKIP=$((SKIP+1)); ROWS+=("SKIP|$1|$2"); }

STAGE=$ROOT/packaging/out/stage
TC=$ROOT/packaging/out/rpm-tc
MULTIARCH=$(dpkg-architecture -qDEB_HOST_MULTIARCH 2>/dev/null || echo aarch64-linux-gnu)

# ---------- 0. 找 rpm 工具链 ----------
RPM=""; RPMBUILD=""; RENV=(env)
if command -v rpm >/dev/null 2>&1; then
    RPM=$(command -v rpm)
    RPMBUILD=$(command -v rpmbuild 2>/dev/null || true)
elif [ -x "$TC/usr/bin/rpm" ]; then
    RENV=(env "PATH=$TC/usr/bin:${PATH:-/usr/bin:/bin}"
              "LD_LIBRARY_PATH=$TC/usr/lib/$MULTIARCH${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
              "RPM_CONFIGDIR=$TC/usr/lib/rpm")
    RPM=$TC/usr/bin/rpm
    [ -x "$TC/usr/bin/rpmbuild" ] && RPMBUILD=$TC/usr/bin/rpmbuild
fi
if [ -z "$RPM" ]; then
    echo "!! 找不到 rpm（系统没有，packaging/out/rpm-tc 也没有）" >&2
    echo "   先跑：bash < packaging/build-pkg.sh   # 会从 apt 源解一套本地工具链" >&2
    exit 2
fi
rpmx() { "${RENV[@]}" "$RPM" "$@"; }

# ---------- 1. 找产物 ----------
RPM_FILE=${PACK_RPM:-$(ls -1t "$ROOT"/packaging/out/*.rpm 2>/dev/null | head -1)}
if [ -z "${RPM_FILE:-}" ] || [ ! -f "$RPM_FILE" ]; then
    echo "!! 没有 .rpm 产物；先跑 bash < packaging/build-pkg.sh" >&2
    exit 2
fi
echo "FluxHub rpm 验收"
echo "  包: $RPM_FILE"
echo "  工具: $(rpmx --version 2>/dev/null | head -1)"
echo

# ---------- 2. 头 / 架构 / 摘要 ----------
NAME=$(rpmx -qp --qf '%{NAME}' "$RPM_FILE" 2>/dev/null)
VER=$(rpmx -qp --qf '%{VERSION}-%{RELEASE}' "$RPM_FILE" 2>/dev/null)
ARCH=$(rpmx -qp --qf '%{ARCH}' "$RPM_FILE" 2>/dev/null)
if [ -n "${NAME:-}" ] && [ -n "${VER:-}" ]; then
    ok "包头可读" "$NAME-$VER arch=$ARCH"
else
    bad "包头可读" "rpm -qip 读不出 Name/Version，包已损坏"
    # 头都读不出，后面的项全部无意义
    printf '%s\n' "${ROWS[@]}" | awk -F'|' '{printf "  %-4s %-18s %s\n", $1, $2, $3}'
    echo "PASS=$PASS FAIL=$FAIL SKIP=$SKIP"
    exit 1
fi

HOST_ARCH=$(uname -m)
if [ "$ARCH" = "$HOST_ARCH" ]; then
    ok "架构一致" "rpm=$ARCH = uname -m"
else
    bad "架构一致" "rpm=$ARCH，但本机是 $HOST_ARCH（装上去会 exec format error）"
fi

# rpm 4.14 的 rpm -K 会去 /usr/bin/rpmkeys 找外部程序，路径是编译期硬编码的，
# 所以本地工具链要用同目录的 rpmkeys，而不是让 rpm 自己去猜。
RPMKEYS=$(dirname "$RPM")/rpmkeys
CHECKSIG=$("${RENV[@]}" "$RPMKEYS" --checksig "$RPM_FILE" 2>/dev/null || true)
if printf '%s' "$CHECKSIG" | grep -q 'digests OK'; then
    ok "摘要完整" "rpmkeys --checksig: digests OK"
else
    bad "摘要完整" "${CHECKSIG:-rpmkeys 跑不起来}"
fi

# ---------- 3. 清单 ----------
TMPD=$(mktemp -d)
trap 'rm -rf "$TMPD" "$ROOT/packaging/out/rpmbuild-verify"' EXIT
rpmx -qp --qf '[%{FILEMODES:perms} %{FILENAMES}\n]' "$RPM_FILE" 2>/dev/null \
    | awk '$1 !~ /^d/ {print $2}' | sort > "$TMPD/in_rpm"
if [ -d "$STAGE" ]; then
    ( cd "$STAGE" && find . -type f | sed 's|^\.||' | sort ) > "$TMPD/in_stage"
    if cmp -s "$TMPD/in_rpm" "$TMPD/in_stage"; then
        ok "清单同源" "$(grep -c . "$TMPD/in_rpm") 个文件与安装树逐条相同"
    else
        bad "清单同源" "$(diff -u "$TMPD/in_stage" "$TMPD/in_rpm" 2>/dev/null | grep -E '^[-+][^-+]' | head -3 | tr '\n' ' ')"
    fi
else
    skip "清单同源" "没有 packaging/out/stage（先跑 build-pkg.sh）"
fi

# ---------- 4. 属主 ----------
BADOWN=$(rpmx -qp --qf '[%{FILEUSERNAME}:%{FILEGROUPNAME} %{FILENAMES}\n]' "$RPM_FILE" 2>/dev/null \
         | grep -v '^root:root ' || true)
if [ -z "$BADOWN" ]; then
    ok "属主 root" "全部 root:root（%defattr 生效）"
else
    bad "属主 root" "$(printf '%s' "$BADOWN" | head -2 | tr '\n' ' ')"
fi

# ---------- 5. scriptlets 与 deb 维护脚本等价 ----------
SCRIPTS=$(rpmx -qp --scripts "$RPM_FILE" 2>/dev/null || true)
POST=$(printf '%s' "$SCRIPTS" | sed -n '/^postinstall scriptlet/,/^postuninstall scriptlet/p')
POSTUN=$(printf '%s' "$SCRIPTS" | sed -n '/^postuninstall scriptlet/,$p')
miss=""
for c in update-desktop-database gtk-update-icon-cache; do
    printf '%s' "$POST"   | grep -q "$c" || miss="$miss post:$c"
    printf '%s' "$POSTUN" | grep -q "$c" || miss="$miss postun:$c"
done
if [ -z "$miss" ]; then
    ok "scriptlets" "post/postun 都刷新 desktop + 图标缓存（与 deb postinst/postrm 等价）"
else
    bad "scriptlets" "缺$miss —— rpm 装完开始菜单可能不刷新"
fi

# ---------- 6. 自动依赖里有真 SONAME ----------
REQ=$(rpmx -qp --requires "$RPM_FILE" 2>/dev/null | grep -vE '^rpmlib' || true)
miss=""
for so in libmpv.so.1 libEGL.so.1 libX11.so.6; do
    printf '%s' "$REQ" | grep -q "^${so}()(64bit)" || miss="$miss $so"
done
if [ -z "$miss" ]; then
    ok "运行期 SONAME" "libmpv/EGL/X11 由 rpmbuild 从 ELF 自动推导（不是手写）"
else
    bad "运行期 SONAME" "缺$miss —— 二进制可能被换成空壳/静态包"
fi

# ---------- 7. 真装进临时根 ----------
# rpm --root 会 chroot：没有 CAP_SYS_CHROOT 就 "Unable to change root directory"。
# 已经是 root 的机器直接跑；否则靠用户命名空间补这个能力。
#
# 但**不能假设 unshare 一定可用**：openEuler / Kylin Server 默认常把
# `user.max_user_namespaces` 关成 0（或 `kernel.unprivileged_userns_clone=0`），
# 那时 `unshare -Ur` 会 "Operation not permitted"。先探测再用——
# 否则在一台完全正常的 rpm 机器上，这一项会因为「没有 chroot 能力」判 FAIL，
# 把「环境不给」错记成「包有问题」。
RROOT=$TMPD/root
mkdir -p "$RROOT/var/lib/rpm"
chroot_at() {
    local r=$1; shift
    if [ "$(id -u)" = 0 ]; then
        "${RENV[@]}" "$RPM" --root "$r" --dbpath /var/lib/rpm "$@"
    else
        unshare -Ur "${RENV[@]}" "$RPM" --root "$r" --dbpath /var/lib/rpm "$@"
    fi
}
chroot_rpm() { chroot_at "$RROOT" "$@"; }
CANCHROOT=0
if [ "$(id -u)" = 0 ]; then
    CANCHROOT=1
elif command -v unshare >/dev/null 2>&1 && unshare -Ur true >/dev/null 2>&1; then
    CANCHROOT=1
fi

if [ "$CANCHROOT" = 0 ]; then
    # 如实说明是哪种情况，并给出在有 root 的机器上怎么补跑。
    NA="本机拿不到 chroot 能力（非 root，且用户命名空间不可用）；在有 root 的机器上跑本脚本即可"
    skip "临时根真装" "$NA"
    skip "内容同一份" "$NA"
    skip "升级路径"   "$NA"
    skip "卸载干净"   "$NA"
else
    INST=$(chroot_rpm -ivh --nodeps --noscripts "$RPM_FILE" 2>&1)
    if [ $? -eq 0 ] && [ -x "$RROOT/usr/bin/fluxhub_ui" ]; then
        ok "临时根真装" "rpm -i --root 落地 $(find "$RROOT/usr" -type f | wc -l) 个文件"
    else
        bad "临时根真装" "$(printf '%s' "$INST" | grep -iE 'error|错误' | head -2 | tr '\n' ' ')"
    fi

    # 内容必须与安装树逐字节一致：同一个安装树出 deb 和 rpm，
    # 两边装的必须是同一份二进制，否则「rpm 能装」只是形式。
    if [ -d "$STAGE" ] && [ -x "$RROOT/usr/bin/fluxhub_ui" ]; then
        diffn=0
        ( cd "$STAGE" && find . -type f | sed 's|^\.||' ) > "$TMPD/stage_files"
        # 不用 <(...)：本机 /dev/fd 不可用，进程替换会静默拿不到内容。
        while IFS= read -r rel; do
            a=$(sha256sum "$STAGE/$rel" 2>/dev/null | cut -d' ' -f1)
            b=$(sha256sum "$RROOT/$rel" 2>/dev/null | cut -d' ' -f1)
            [ "$a" = "$b" ] || diffn=$((diffn+1))
        done < "$TMPD/stage_files"
        if [ "$diffn" = 0 ]; then
            ok "内容同一份" "rpm 装出的文件 sha256 与安装树全等"
        else
            bad "内容同一份" "$diffn 个文件与安装树不同（rpm 和 deb 不是同一份二进制）"
        fi
    fi

    # ---------- 8. 升级路径 ----------
    # deb 侧已经验过「旧版 → 新版」（test-install.sh 的 upgrade-old/upgrade-new）。
    # rpm 侧不验就等于少一半：`%files` 漏掉旧版才有的文件、升级时不清理，
    # 这类问题在 `rpm -i` 上完全看不出来，只有 `-Uvh` 才会暴露。
    if [ -z "${RPMBUILD:-}" ]; then
        skip "升级路径" "没有 rpmbuild，造不出旧版包"
    elif [ ! -d "$STAGE" ]; then
        skip "升级路径" "没有 packaging/out/stage，造不出旧版安装树"
    else
        # 旧版 = 同一份安装树 + 一个 legacy 文件 + 更低的 Version。
        # 必须在项目目录内 build：rpmbuild 的临时脚本落在 _tmppath 下并由 /bin/sh 执行。
        # rpm 的 Version 字段不许出现 '-'（会被当成 Version-Release 分隔符），
        # 所以旧版用 0.0.1 + Release 1，靠版本号本身更低来触发升级判定。
        OLDVER=0.0.1
        OLDSTAGE=$TMPD/oldstage
        mkdir -p "$OLDSTAGE/usr/share/doc/fluxhub"
        # --no-preserve=timestamps：沙箱里 utime 被拒，保留时间会刷一屏 EPERM 警告
        cp -a --no-preserve=timestamps "$STAGE/." "$OLDSTAGE/" 2>/dev/null
        echo "legacy marker: 只应存在于旧版" > "$OLDSTAGE/usr/share/doc/fluxhub/legacy-marker.txt"
        OLDSPEC=$TMPD/fluxhub-old.spec
        sed -e "s|^Version:.*|Version:        $OLDVER|" \
            -e "s|^%define _stage .*|%define _stage $OLDSTAGE|" \
            "$ROOT/packaging/out/fluxhub.spec" > "$OLDSPEC"
        # 旧包多一个文件，%files 里必须有；插在 %files 段末尾（%changelog 之前）。
        awk '/^%changelog/{print "/usr/share/doc/fluxhub/legacy-marker.txt"} {print}' "$OLDSPEC" > "$OLDSPEC.2"
        mv "$OLDSPEC.2" "$OLDSPEC"
        RTOPD=$ROOT/packaging/out/rpmbuild-verify
        rm -rf "$RTOPD"; mkdir -p "$RTOPD/tmp"
        "${RENV[@]}" "$RPMBUILD" -bb --quiet \
            --define "_topdir $RTOPD" \
            --define "_tmppath $RTOPD/tmp" \
            "$OLDSPEC" > "$TMPD/oldbuild.log" 2>&1
        OLDRPM=$(find "$RTOPD/RPMS" -name '*.rpm' 2>/dev/null | head -1)
        if [ -z "${OLDRPM:-}" ]; then
            bad "升级路径" "旧版包没造出来：$(grep -iE 'error|错误' "$TMPD/oldbuild.log" | head -2 | tr '\n' ' ')"
        else
            # 必须用**干净的根**：上面已经把新版装进 RROOT 了，再 `-i` 旧版会被 rpm
            # 判成「包已安装/降级」而直接失败——而且加了 2>/dev/null 就会静默跳过，
            # 后面「版本没变、legacy 不存在」看起来像升级本身有问题。
            RROOT2=$TMPD/root2
            mkdir -p "$RROOT2/var/lib/rpm"
            OINST=$(chroot_at "$RROOT2" -ivh --nodeps --noscripts "$OLDRPM" 2>&1)
            QOLD=$(chroot_at "$RROOT2" -q --qf '%{VERSION}-%{RELEASE}' "$NAME" 2>/dev/null)
            L1=$([ -f "$RROOT2/usr/share/doc/fluxhub/legacy-marker.txt" ] && echo yes || echo no)
            chroot_at "$RROOT2" -Uvh --nodeps --noscripts "$RPM_FILE" >/dev/null 2>&1
            QNEW=$(chroot_at "$RROOT2" -q --qf '%{VERSION}-%{RELEASE}' "$NAME" 2>/dev/null)
            L2=$([ -f "$RROOT2/usr/share/doc/fluxhub/legacy-marker.txt" ] && echo yes || echo no)
            UISHA=$(sha256sum "$RROOT2/usr/bin/fluxhub_ui" 2>/dev/null | cut -d' ' -f1)
            STSHA=$(sha256sum "$STAGE/usr/bin/fluxhub_ui" 2>/dev/null | cut -d' ' -f1)
            # 四个条件缺一不可：旧版真装上了、版本真换了、旧文件真清了、二进制真换了。
            if [ "$L1" = yes ] && [ "${QOLD#0.0.1}" != "$QOLD" ] && [ "$QNEW" = "$VER" ] \
               && [ "$L2" = no ] && [ "$UISHA" = "$STSHA" ]; then
                ok "升级路径" "$QOLD → $QNEW，legacy 文件已清理，二进制与安装树同一份"
            else
                bad "升级路径" "旧版=$QOLD(legacy=$L1) 新版=$QNEW(legacy=$L2) 二进制$([ "$UISHA" = "$STSHA" ] && echo 一致 || echo 不一致)；装旧版输出：$(printf '%s' "$OINST" | grep -iE 'error|错误' | head -1)"
            fi
        fi
    fi

    # 卸载：留下 /usr/bin/fluxhub_ui 这种残留，下次升级就会被判成「被改过的文件」。
    chroot_rpm -e --noscripts "$NAME" >/dev/null 2>&1
    LEFT=$(find "$RROOT/usr" -type f 2>/dev/null | head -3 | tr '\n' ' ')
    if [ -z "$LEFT" ]; then
        ok "卸载干净" "rpm -e 之后 /usr 下无残留文件"
    else
        bad "卸载干净" "残留: $LEFT"
    fi
fi

printf '\n'
printf '%s\n' "${ROWS[@]}" | awk -F'|' '
    { mark = ($1=="PASS" ? "✓" : ($1=="FAIL" ? "✗" : "-")); printf "  %s %-16s %s\n", mark, $2, $3 }
'
printf 'PASS=%d FAIL=%d SKIP=%d\n' "$PASS" "$FAIL" "$SKIP"
[ "$FAIL" = 0 ]
