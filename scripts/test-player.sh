#!/usr/bin/env bash
# 插件驱动播放门禁：先假引擎证链路（快、确定性），再真窗口证出画（隔离 Xvfb）。
#
# 为什么用隔离 Xvfb 而不是 $DISPLAY：门禁会反复开窗/切台，跑在用户桌面上
# 会弹窗、抢焦点，还会被桌面会话的进程管理杀掉（实测 exit 137）。
#
# 为什么自动挑 display：固定 :96 一旦被上一轮残留的 lock/socket 占住，
# 新 Xvfb 会直接 "Server is already active" 退出，门禁全挂且看不出原因。
#
# 用法：scripts/test-player.sh [额外的 cargo test 参数]
set -euo pipefail
cd "$(dirname "$0")/.."

cargo test --offline --test player_gate -- --test-threads=1

dm=""
for n in $(seq 90 149); do
  if [ ! -e "/tmp/.X11-unix/X$n" ] && [ ! -e "/tmp/.X$n-lock" ]; then
    dm=$n
    break
  fi
done
if [ -z "$dm" ]; then
  echo "no free X display in :90-:149" >&2
  exit 1
fi

export DISPLAY=":$dm"
Xvfb ":$dm" -screen 0 1280x720x24 -nolisten tcp >/tmp/fluxhub-xvfb-$dm.log 2>&1 &
pid=$!
cleanup() { kill "$pid" 2>/dev/null || true; }
trap cleanup EXIT

# 等 X socket 真就绪，别用固定 sleep 赌
for _ in $(seq 1 100); do
  [ -S "/tmp/.X11-unix/X$dm" ] && break
  sleep 0.1
done
if [ ! -S "/tmp/.X11-unix/X$dm" ]; then
  echo "Xvfb :$dm failed to start:" >&2
  cat "/tmp/fluxhub-xvfb-$dm.log" >&2 || true
  exit 1
fi
echo "using DISPLAY=:$dm"

FLUXHUB_S2D_RUN=1 FLUXHUB_S2D_SHOT=build/player_frame.ppm \
  cargo test --offline --test s2d_player_gate -- --test-threads=1 --nocapture "$@"
