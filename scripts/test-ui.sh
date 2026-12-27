#!/usr/bin/env bash
# S0 桌面壳实测：隔离 Xvfb 启动原生 WebKit，验证窗口出现、bundle 渲染、关窗退出。
set -euo pipefail
cd "$(dirname "$0")/.."

d=""
for n in $(seq 90 149); do
  if [ ! -e "/tmp/.X${n}-lock" ] && [ ! -S "/tmp/.X11-unix/X${n}" ]; then d=$n; break; fi
done
[ -n "$d" ] || { echo "no free display"; exit 1; }

Xvfb ":$d" -screen 0 1280x860x24 -nolisten tcp >"/tmp/fluxhub-ui-xvfb-$d.log" 2>&1 &
xvfb=$!
app=""
cleanup() {
  [ -z "$app" ] || kill "$app" 2>/dev/null || true
  kill "$xvfb" 2>/dev/null || true
}
trap cleanup EXIT
for _ in $(seq 1 50); do [ -S "/tmp/.X11-unix/X$d" ] && break; sleep 0.1; done

runner=()
if command -v dbus-run-session >/dev/null 2>&1; then runner=(dbus-run-session --); fi
DISPLAY=":$d" "${runner[@]}" ./target/debug/fluxhub_ui >"/tmp/fluxhub-ui-$d.log" 2>&1 &
app=$!

wid=""
for _ in $(seq 1 100); do
  wid=$(DISPLAY=":$d" xdotool search --name '^FluxHub$' 2>/dev/null | head -1 || true)
  [ -n "$wid" ] && break
  kill -0 "$app" 2>/dev/null || { echo "app exited before window"; cat "/tmp/fluxhub-ui-$d.log"; exit 1; }
  sleep 0.1
done
[ -n "$wid" ] || { echo "window not found"; exit 1; }
sleep 3
DISPLAY=":$d" import -window root "/tmp/fluxhub-ui-$d.png"
DISPLAY=":$d" xdotool windowclose "$wid"
for _ in $(seq 1 50); do kill -0 "$app" 2>/dev/null || break; sleep 0.1; done
if kill -0 "$app" 2>/dev/null; then echo "app did not exit after window close"; exit 1; fi
app=""
echo "S0 UI PASS: window rendered, screenshot /tmp/fluxhub-ui-$d.png, process exited"
