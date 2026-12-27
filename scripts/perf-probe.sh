#!/usr/bin/env bash
# B 项第一步：前端采样钩子的跑法。
#
# 默认：隔离 Xvfb（不碰用户桌面）+ debug 二进制 → 抓前端 [perf] 单行 JSON →
# 出表 + 与 docs/perf-ui-baseline.json 比对判门禁。首次跑没有基线会自动建立。
#
# 三个开关（都走环境变量）：
#   FLUXHUB_BIN         指定二进制（默认 ./target/debug/fluxhub_ui；release 用 target/release/...）
#   FH_PERF_PROFILE     debug | release（不写则按 FLUXHUB_BIN 路径自动判断）
#   FH_PERF_DISPLAY     给定则**不启 Xvfb**，直接用该 DISPLAY（真机 :0）
#   FH_PERF_ALLOW_DESKTOP=1   真机跑法的第二次确认。必须同时给 FH_PERF_DISPLAY=:0，
#                       否则仍然走 Xvfb —— 免得手滑在用户桌面上弹窗。
#   FH_PERF_UPDATE=1    重立基线
#
# 为什么必须带 FLUXHUB_PERF=1：探针默认不跑，否则日常截图和启动都会被采样干扰。
set -euo pipefail
cd "$(dirname "$0")/.."

BIN=${FLUXHUB_BIN:-./target/debug/fluxhub_ui}
[ -x "$BIN" ] || { echo "缺少可执行文件 $BIN（先 cargo build）"; exit 1; }

# profile 跟着二进制走：拿 release 二进制去比 debug 基线，结论一定是「快了很多」，
# 那种通过毫无意义。
if [ -n "${FH_PERF_PROFILE:-}" ]; then
  profile=$FH_PERF_PROFILE
else
  case "$BIN" in
    */release/*) profile=release ;;
    *) profile=debug ;;
  esac
fi

d=""
real_display=""
if [ -n "${FH_PERF_DISPLAY:-}" ] && [ "${FH_PERF_ALLOW_DESKTOP:-0}" = "1" ]; then
  real_display=$FH_PERF_DISPLAY
  echo "真机采样：DISPLAY=$real_display（会短暂弹出应用窗口）"
else
  if [ -n "${FH_PERF_DISPLAY:-}" ]; then
    echo "忽略 FH_PERF_DISPLAY=$FH_PERF_DISPLAY：真机采样还需要 FH_PERF_ALLOW_DESKTOP=1" >&2
  fi
  for n in $(seq 90 149); do
    if [ ! -e "/tmp/.X${n}-lock" ] && [ ! -S "/tmp/.X11-unix/X${n}" ]; then d=$n; break; fi
  done
  [ -n "$d" ] || { echo "没有空闲 display"; exit 1; }
fi

xvfb=""
app=""
cleanup() {
  [ -z "$app" ] || kill "$app" 2>/dev/null || true
  [ -z "$xvfb" ] || kill "$xvfb" 2>/dev/null || true
}
trap cleanup EXIT

if [ -n "$real_display" ]; then
  backend="real-${real_display}-software-paint"
  log="/tmp/fluxhub-perf-real.log"
else
  Xvfb ":$d" -screen 0 1280x860x24 -nolisten tcp >"/tmp/fluxhub-perf-xvfb-$d.log" 2>&1 &
  xvfb=$!
  for _ in $(seq 1 50); do [ -S "/tmp/.X11-unix/X$d" ] && break; sleep 0.1; done
  real_display=":$d"
  backend="xvfb-llvmpipe"
  log="/tmp/fluxhub-perf-$d.log"
fi

runner=()
if command -v dbus-run-session >/dev/null 2>&1; then runner=(dbus-run-session --); fi
DISPLAY="$real_display" FLUXHUB_PERF=1 "${runner[@]}" "$BIN" >"$log" 2>&1 &
app=$!

line=""
for _ in $(seq 1 160); do
  line=$(grep -m1 '^\[perf\] ' "$log" || true)
  [ -n "$line" ] && break
  if ! kill -0 "$app" 2>/dev/null; then
    echo "壳在采到数据前退出：" >&2
    tail -20 "$log" >&2
    exit 1
  fi
  sleep 0.25
done
if [ -z "$line" ]; then
  echo "40s 内未收到 perf.report（检查 FLUXHUB_PERF 注入与 perf.report 分支）：" >&2
  tail -20 "$log" >&2
  exit 1
fi

report=/tmp/fluxhub-perf-report-${profile}.json
printf '%s\n' "${line#\[perf\] }" >"$report"
args=("$report" --profile "$profile" --backend "$backend")
if [ "${FH_PERF_UPDATE:-0}" = "1" ]; then
  args+=(--update)
fi
python3 scripts/perf_report.py "${args[@]}"
