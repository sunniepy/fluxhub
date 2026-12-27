#!/usr/bin/env bash
# S2-D 真窗口门禁：自动挑空闲 display，起隔离 Xvfb（不碰用户桌面）。
set -euo pipefail
d=""
for n in $(seq 90 149); do
  if [ ! -e "/tmp/.X${n}-lock" ] && [ ! -S "/tmp/.X11-unix/X${n}" ]; then d=$n; break; fi
done
[ -n "$d" ] || { echo "no free display"; exit 1; }
Xvfb ":$d" -screen 0 1280x720x24 -nolisten tcp >/tmp/fluxhub-xvfb-$d.log 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
for _ in $(seq 1 50); do [ -S "/tmp/.X11-unix/X$d" ] && break; sleep 0.1; done

# 无 /dev/dri 时显式选 x11 vo：gpu vo 的 EGL/VA-API/VDPAU 探测失败回退会给
# 冷启动首帧加约 500ms，两条路径都会越过 2s 预算（与渲染正确性无关，实测
# gpu 冷启动 2341ms vs x11 冷启动 1863ms）。有 GPU 的机器仍走默认 gpu 验证。
if [ -z "${FLUXHUB_S2D_VO:-}" ] && [ ! -e /dev/dri/renderD128 ] && [ ! -e /dev/dri/card0 ]; then
  export FLUXHUB_S2D_VO=x11
  echo "no /dev/dri: using vo=x11 (set FLUXHUB_S2D_VO=gpu,x11 to override)"
fi

# 两个真窗口 test binary 必须顺序跑：cargo 默认并行执行多个 --test，
# 那会让两个 mpv 实例同时抢 vo，制造假失败。
DISPLAY=":$d" FLUXHUB_S2D_RUN=1 cargo test --offline --test s2d_gate -- --test-threads=1 --nocapture
DISPLAY=":$d" FLUXHUB_S2D_RUN=1 cargo test --offline --test attached_gate -- --test-threads=1 --nocapture
