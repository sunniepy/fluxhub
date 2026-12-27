#!/bin/sh
# 把 release 版 UI 壳装进 ~/.local/bin，并处理 KYSEC 的执行标签。
#
# 为什么需要这一步：麒麟 V10 的 KYSEC 执行控制会把**新出现的二进制**标成
# `exectl=unknown`。终端里能跑（shell 的进程树早就拿到过授权令牌，子进程继承），
# 但从桌面图标 / 应用菜单启动时没有令牌，内核侧拦截 → 拉起授权弹窗 → 弹窗
# 超时（实测 35s）→ execve 返回 EACCES。桌面上看到的就是「双击完全没反应」，
# 而 /var/log/kysec.log 里只留一行 `kysec_auth ... captured 14 signal`。
#
# `kysec_set -n exectl -v trusted` 等价于在弹窗里点「始终允许」，普通用户即可对
# 自己的文件执行，不需要 root；标签按**路径**记在 /etc/kysec/db/whlist.db 里，
# 之后用 cp 覆盖同一路径升级也不会掉（已实测：改内容后仍为 trusted）。
set -e

BIN=${1:-target/release/fluxhub_ui}
DEST=${DEST:-$HOME/.local/bin}

[ -f "$BIN" ] || { echo "找不到构建产物：$BIN（先跑 cargo build --release --bin fluxhub_ui）" >&2; exit 1; }
[ -x "$BIN" ] || { echo "构建产物没有可执行位：$BIN" >&2; exit 1; }
mkdir -p "$DEST"

for name in fluxhub-ui fluxhub_ui; do
    # 先写同目录临时文件再 rename：
    # ① 旧版本正在运行（桌面图标已拉起）时 `cp` 会 ETXTBSY（文本文件忙），rename 不受影响；
    # ② 中途失败不会留下半个二进制。
    tmp="$DEST/.$name.new.$$"
    cp "$BIN" "$tmp"
    chmod 755 "$tmp"
    mv -f "$tmp" "$DEST/$name"
    if command -v kysec_set >/dev/null 2>&1; then
        # 显式传 trusted；失败不致命（非麒麟系统没有这个工具）
        if kysec_set -n exectl -v trusted "$DEST/$name" 2>/dev/null; then
            label=$(kysec_get -n exectl "$DEST/$name" 2>/dev/null | awk -F': ' '{print $2}')
            printf '%-40s %s  exectl=%s\n' "$DEST/$name" "$(stat -c %A "$DEST/$name")" "${label:-?}"
        else
            printf '%-40s %s  (kysec_set 未生效，桌面启动可能被拦截)\n' "$DEST/$name" "$(stat -c %A "$DEST/$name")"
        fi
    else
        printf '%-40s %s\n' "$DEST/$name" "$(stat -c %A "$DEST/$name")"
    fi
done

echo
echo "已安装。桌面图标 $HOME/桌面/fluxhub.desktop 指向 $DEST/fluxhub-ui。"
