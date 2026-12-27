#!/usr/bin/env bash
# 有 GPU 的机器上跑的任务 #25 验收：一条命令出 PASS/FAIL 表 + 留证据。
#
# 为什么要有这个脚本：
#   验收表里 first_frame_ms / hwdec_current / dropped_frames / render_backend
#   的数值只在 PlayReport 里，靠截图和肉眼判不了。脚本把「取数 → 逐项判定 →
#   留证据」固定下来，避免每次手敲一堆 grep 还漏项、避免「看起来出了画」就写通过。
#
# 必须跑在**真实桌面会话**里（DISPLAY 指向真 X）。
#   用 Xvfb 会得到 llvmpipe 软件渲染，gl= 恒 true 但毫无意义，
#   等于自己伪造了一份「主路径可用」——这正是本项目禁止的谎报。
#
# 用法：
#   scripts/verify-gpu.sh                        # 全套（约 90s）
#   FLUXHUB_HOLD_SECS=60 scripts/verify-gpu.sh   # 播 60s 再判丢帧（默认 12s）
#   FLUXHUB_SKIP_BUILD=1 scripts/verify-gpu.sh   # 跳过编译
#   FLUXHUB_JUDGE_ONLY=play.log scripts/verify-gpu.sh   # 只回放判读，不跑任何东西
#
# 产出（全部落在 $OUT）：
#   env.txt          前置检查原始输出
#   ui_<t>s.png      EPG 逐帧截图
#   ui.log / play.log
#   verdict.txt      PASS/FAIL 表
set -uo pipefail
# 优先按脚本自身位置定位项目根；`bash < script` 这类 stdin 调用下 $0 不是脚本，
# 退化为「必须在项目根执行」。麒麟的 KYSEC 会拒 `bash <path>` 却允许 stdin，
# 两种调用都得能跑。
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
  cd "$(dirname "${BASH_SOURCE[0]}")/.."
fi
if [ ! -f src-tauri/Cargo.toml ]; then
  echo "请在项目根执行：cd FluxHub && bash scripts/verify-gpu.sh" >&2
  echo "（若被 KYSEC 拦成 exit 126，改用：bash < scripts/verify-gpu.sh）" >&2
  exit 2
fi

OUT="${FLUXHUB_GPU_OUT:-/tmp/fluxhub-gpu}"
HOLD="${FLUXHUB_HOLD_SECS:-12}"
UI_BIN="target/debug/fluxhub_ui"
PLAY_BIN="target/debug/fluxhub"
MEDIA="${FLUXHUB_MEDIA:-build/media/s2e_av.mp4}"
JUDGE_ONLY="${FLUXHUB_JUDGE_ONLY:-}"

mkdir -p "$OUT"
PASS=0
FAIL=0
SKIP=0
TAG="PASS"

ok()   { echo "[PASS] $*" >>"$OUT/verdict.txt"; echo "[PASS] $*"; PASS=$((PASS + 1)); }
ng()   { echo "[FAIL] $*" >>"$OUT/verdict.txt"; echo "[FAIL] $*"; FAIL=$((FAIL + 1)); }
skip() { echo "[SKIP] $*" >>"$OUT/verdict.txt"; echo "[SKIP] $*"; SKIP=$((SKIP + 1)); }
note() { echo "       $*" >>"$OUT/verdict.txt"; echo "       $*"; }

get() { sed -n "s/^REPORT $1=//p" "$OUT/play.log" | tail -1; }

# ── 判读：唯一一条「什么算过」的地方，回放模式与实跑共用 ──────────────
judge() {
  local route backend degrade ffms hwdec drop ctx nf
  route=$(grep -m1 'render route:' "$OUT/play.log" | sed 's/^\[fluxhub\] //')
  if [ -z "$route" ]; then
    ng "没有 render route 日志——选路没跑到"
  else
    note "选路：$route"
  fi

  backend=$(get render_backend)
  degrade=$(get render_degrade)
  ffms=$(get first_frame_ms)
  hwdec=$(get hwdec_current)
  drop=$(get "dropped_frames_after_${HOLD}s")
  ctx=$(get context_installed)
  nf=$(get first_frame_non_black)

  # ① 主路径选中（表 #1/#2）
  case "$backend" in
    render_api_fbo)
      ok "① render_backend=render_api_fbo（主路径选中）"
      if [ "$degrade" = "none" ]; then
        ok "② render_degrade=none（无降级）"
      else
        ng "② 主路径却带降级原因：$degrade"
      fi
      ;;
    wid_embedded)
      ng "① 仍走 wid 降级（${degrade:-无原因}）——任务 #25 未达成，先按清单 1.3 接宿主注入"
      skip "③④⑤⑥ 依赖主路径，已跳过"
      # ⑦⑧⑨⑩ 由第 4 节统一处理，这里不重复打。
      return
      ;;
    *)
      ng "① 拿不到 render_backend（播放可能直接失败了）"
      tail -15 "$OUT/play.log" | sed 's/^/       /'
      return
      ;;
  esac

  # ③ 首帧预算
  if [ -n "$ffms" ] && [ "$ffms" -le 2000 ] 2>/dev/null; then
    ok "③ first_frame_ms=$ffms ≤ 2000"
  else
    ng "③ first_frame_ms=${ffms:-?} 超过 2000ms 预算"
  fi

  # ④ 出画：主路径下 non_black_ratio 是「回读成功」标志位（恒 1.0），
  #    不是像素统计 —— 不能拿它当「确实有画面」的证据。
  if [ "$nf" = "1.0000" ]; then
    ok "④ FBO 回读成功（non_black_ratio=1.0 是标志位，不是像素统计）"
    note "   真正「有没有画面」只能看录屏/截图：表 #7 才是这条的证据"
  else
    ng "④ FBO 回读未成功（non_black_ratio=${nf:-?}）"
  fi

  # ⑤ 硬解
  case "$hwdec" in
    vaapi | vaapi-copy | nvdec | nvdec-copy | vdpau | drm | cuda | videotoolbox)
      ok "⑤ hwdec_current=$hwdec（真硬解）" ;;
    "" | none)
      ng "⑤ hwdec_current 为空/无——软解，看 scripts/probe-hwdec.sh 的驱动报错" ;;
    *)
      ng "⑤ 硬解后端名不在白名单：$hwdec" ;;
  esac

  # ⑥ 丢帧
  if [ -z "$drop" ] || [ "$drop" = "none" ]; then
    ng "⑥ 拿不到 dropped_frames（HOLD=${HOLD}s 采样缺失）"
  elif [ "$drop" -le 3 ] 2>/dev/null; then
    ok "⑥ dropped_frames=$drop ≤ 3（观察 ${HOLD}s）"
  else
    ng "⑥ dropped_frames=$drop 超过 3（观察 ${HOLD}s）"
  fi

  if [ "$ctx" = "true" ]; then
    ok "render context 已安装（context_installed=true）"
  else
    ng "render context 未安装——attach_render_backend 没接上"
  fi
}

# ── 回放模式：只判读既有日志，不作验收结论 ──────────────────────────
if [ -n "$JUDGE_ONLY" ]; then
  echo "[JUDGE] 回放 $JUDGE_ONLY —— 只验证判读逻辑，不作验收结论" | tee "$OUT/verdict.txt"
  cp "$JUDGE_ONLY" "$OUT/play.log"
  judge
  echo
  echo "SUMMARY pass=$PASS fail=$FAIL skip=$SKIP（JUDGE-ONLY，非验收结论）"
  exit 0
fi

: >"$OUT/verdict.txt"

# ── 0. 前置检查：只记录，不在这里判死 ──────────────────────────────
{
  echo "== 时间 =="; date -Is
  echo "== DISPLAY =="; echo "DISPLAY=${DISPLAY:-<unset>}"
  echo "== /dev/dri =="; ls -l /dev/dri/ 2>&1
  echo "== glxinfo -B =="; glxinfo -B 2>&1 | head -20
  echo "== eglinfo -B =="; eglinfo -B 2>&1 | head -20
  echo "== libmpv =="; ldconfig -p 2>/dev/null | grep -i libmpv
  LIB=$(ldconfig -p 2>/dev/null | grep -oP '/[^ ]*libmpv\.so\.1[^\s]*' | head -1)
  echo "libmpv=$LIB"
  if [ -n "${LIB:-}" ]; then
    echo "render_ctx_symbols=$(nm -D "$LIB" 2>/dev/null | grep -c mpv_render_context_)"
  else
    echo "render_ctx_symbols=0(nolib)"
  fi
  echo "== 素材 =="; ls -l "$MEDIA" 2>&1
} >"$OUT/env.txt" 2>&1

# 缺工具会让后面某项静默 FAIL，原因却不明显——先点出来。
for c in glxinfo eglinfo import convert xdotool xwininfo; do
  command -v "$c" >/dev/null 2>&1 || note "缺工具 $c（相关检查会跳过，装 imagemagick / x11-utils / xdotool）"
done

# 软件渲染下所有 GL 结论都不作数，必须提前拦死。
if grep -qi 'llvmpipe\|softpipe\|swrast' "$OUT/env.txt"; then
  ng "OpenGL renderer 是软件渲染（llvmpipe/softpipe/swrast）——本机测不出主路径"
  note "换一台有真 GPU 驱动的机器，或装好厂商驱动再跑。"
  echo
  echo "SUMMARY pass=$PASS fail=$FAIL skip=$SKIP（软渲染，结论不可用）"
  exit 2
fi
ok "OpenGL renderer 非软件渲染"

if [ ! -d /dev/dri ] || [ -z "$(ls -A /dev/dri 2>/dev/null)" ]; then
  ng "/dev/dri 为空或不存在——EGL 起不来，主路径不可能生效"
else
  ok "/dev/dri 有设备节点"
fi

if grep -q 'render_ctx_symbols=0' "$OUT/env.txt"; then
  ng "libmpv 未导出 mpv_render_context_* 符号"
else
  ok "libmpv 导出 render context 符号"
fi

# ── 1. 构建（bundle 是 include_str! 编译期嵌入，改了前端必须重编 Rust）──
if [ "${FLUXHUB_SKIP_BUILD:-0}" = "1" ]; then
  skip "编译（FLUXHUB_SKIP_BUILD=1）"
else
  echo "== 编译 =="
  if (cd src-tauri && cargo build --offline --bin fluxhub --bin fluxhub_ui) >"$OUT/build.log" 2>&1; then
    ok "编译通过"
  else
    ng "编译失败，看 $OUT/build.log"
    tail -20 "$OUT/build.log" | sed 's/^/       /'
    echo
    echo "SUMMARY pass=$PASS fail=$FAIL skip=$SKIP"
    exit 2
  fi
fi

# ── 2. 界面壳逐帧：白窗回归检查 ────────────────────────────────────
pkill -9 -x fluxhub_ui 2>/dev/null
sleep 0.3
(timeout 40 "$UI_BIN" >"$OUT/ui.log" 2>&1 &)
WID=""
for _ in $(seq 1 40); do
  WID=$(xwininfo -root -tree 2>/dev/null | grep -i 'FluxHub"' | head -1 | awk '{print $1}')
  [ -n "$WID" ] && break
  sleep 0.25
done

if [ -z "$WID" ]; then
  ng "找不到 FluxHub 窗口（界面壳没起来），看 $OUT/ui.log"
else
  ok "窗口出现 WID=$WID"
  xdotool windowactivate "$WID" 2>/dev/null
  xdotool windowraise "$WID" 2>/dev/null
  WHITE_HIT=0
  for t in 1 2 3 5 9; do
    sleep 1
    p="$OUT/ui_${t}s.png"
    import -window "$WID" "$p" 2>/dev/null
    if [ ! -f "$p" ]; then
      ng "${t}s 截图失败（import 不可用？）"
      continue
    fi
    hex=$(convert "$p" -resize 1x1 txt:- 2>/dev/null | grep -oE '#[0-9A-Fa-f]{6}' | tail -1)
    note "${t}s 平均色 ${hex:-?}"
    case "$hex" in
      \#FFFFFF | \#FEFEFE | \#FDFDFD) WHITE_HIT=1 ;;
    esac
  done
  if [ "$WHITE_HIT" = "1" ]; then
    ng "出现纯白帧——白窗回归，立刻停下回传该帧，不要继续"
  else
    ok "1/2/3/5/9s 无纯白帧（白窗未回归）"
  fi
  pkill -9 -x fluxhub_ui 2>/dev/null
fi

# ── 3. 播放器：选路事实 + PlayReport ──────────────────────────────
pkill -9 -x fluxhub 2>/dev/null
sleep 0.3
FLUXHUB_REPORT=1 FLUXHUB_REPORT_SECS="$HOLD" \
  timeout $((HOLD + 40)) "$PLAY_BIN" "$MEDIA" >"$OUT/play.log" 2>&1 &
PLAY_PID=$!

# 窗口一起来就抬到最前。wid 降级路径的首帧判定走 X11 GetImage，
# 窗口被遮挡时 X 会读到黑，会被误判成「没出画」；主路径走 FBO 回读，不受影响。
for _ in $(seq 1 24); do
  PWID=$(xwininfo -root -tree 2>/dev/null | grep -i 'FluxHub"' | head -1 | awk '{print $1}')
  if [ -n "$PWID" ]; then
    xdotool windowactivate "$PWID" 2>/dev/null
    xdotool windowraise "$PWID" 2>/dev/null
    note "播放器窗口已抬到最前 WID=$PWID"
    break
  fi
  sleep 0.25
done

wait "$PLAY_PID" 2>/dev/null
note "播放器退出码 $?"

judge

# ── 4. 只能人工看的项（脚本不代判）──────────────────────────────
skip "⑦ 两层不共 surface：视频可见 + UI 可点 + 10 帧连拍无屏闪 —— 需录屏"
skip "⑧ 切台不闪：连切 20 次（间隔 2s）无黑闪/残帧 —— 需录屏"
skip "⑨ resize 防抖：拖拽 30 次无崩、无 FBO 错位 —— 需录屏"
if pgrep -x fluxhub >/dev/null; then
  ng "⑩ 退出后仍有 fluxhub 进程残留"
else
  ok "⑩ 退出后无残留进程"
fi

echo
echo "SUMMARY pass=$PASS fail=$FAIL skip=$SKIP"
echo "证据目录：$OUT"
[ "$FAIL" -eq 0 ] || exit 1
