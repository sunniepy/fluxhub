#!/usr/bin/env bash
# 硬解能力探测：不需要显示器，任何机器上都能回答「这台机能不能硬解 HEVC」。
#
# 为什么这样做：`hwdec-current` 是唯一可信的实况来源。只要把 mpv 真的解一次帧，
# 它就会如实报出实际后端（或 no），并把驱动层的失败原因打到 stderr。
# 比读 /dev/dri 更可靠：设备节点在、驱动初始化失败时也会被如实暴露。
#
# 设备节点**不写死名字**：不同方案差得很远——VAAPI 走 /dev/dri/renderD*，
# 海思/麒麟走 /dev/vcodec_vdec（sysfs 里是 vdec_class/vcodec_vdec），NVIDIA 走
# /dev/nvidia*。本机实测：驱动 vacore_drv_video.so 里硬编码的就是 /dev/vcodec_vdec。
# 靠猜（/dev/vcodec、/dev/vdec）会得到「无节点」的假结论，所以一律从 sysfs 反查。
#
# 用法：
#   ./scripts/probe-hwdec.sh                # 探测 HEVC
#   ./scripts/probe-hwdec.sh some.mp4       # 指定素材
#   FLUXHUB_HWDEC=vaapi ./scripts/probe-hwdec.sh   # 强制指定后端，验证降级
# 完整验收（节点 + 驱动 + 强制后端判据 + 软解兜底）用 scripts/verify-hwdec.sh。
set -euo pipefail
cd "$(dirname "$0")/.."

media="${1:-build/media/s2d_hevc.mp4}"
hwdec="${FLUXHUB_HWDEC:-auto-safe}"
if [ ! -f "$media" ]; then
  echo "素材不存在: $media" >&2
  exit 2
fi

echo "== 硬解设备节点 =="
found=0
# ① sysfs 里注册了解码器 class 的（海思 vdec_class 等）：DEVNAME 就是 /dev 下应有的名字
if [ -d /sys/class/vdec_class ]; then
  for d in /sys/class/vdec_class/*; do
    [ -r "$d/dev" ] || continue
    name=$(sed -n 's/^DEVNAME=//p' "$d/uevent" 2>/dev/null)
    dev=$(cat "$d/dev" 2>/dev/null)
    [ -n "$name" ] || continue
    p="/dev/$name"
    if [ -e "$p" ]; then
      if [ -c "$p" ]; then echo "  存在 $p (c $dev)"; found=1
      else echo "  异常 $p 存在但不是字符设备（假节点）"; fi
    else
      echo "  缺失 $p (应有 c $dev) ← 驱动真正要打开的是这个"
    fi
  done
fi
# ② 通用后端（VAAPI/VDPAU/NVDEC）的节点
for p in /dev/dri/renderD128 /dev/dri/card0 /dev/nvidiactl /dev/nvidia0; do
  if [ -e "$p" ]; then echo "  存在 $p"; found=1; fi
done
[ "$found" = 1 ] || echo "  无（硬解不可能生效）"

echo "== mpv 实况（hwdec=$hwdec） =="
# grep -v 只过滤进度行；stderr 里的驱动报错必须留着，那是判读的依据。
mpv --no-config --vo=null --ao=null --hwdec="$hwdec" --frames=3 \
  --term-playing-msg='RESULT hwdec-current=${hwdec-current} video-format=${video-format}' \
  "$media" 2>&1 | grep -vE '^(V:|Exiting)' || true

echo
cat <<'JUDGE'
判读（三种情况，后续动作完全不同）：
  hwdec-current=vaapi/vaapi-copy/nvdec/vdpau/drm  → 真硬解，可用。
  hwdec-current=no 且日志有 "open vcodec_vdec failed,errno:2"
      → 设备节点缺失（环境）。/dev 没暴露该节点时，造节点需要 CAP_MKNOD。
  hwdec-current=no 且节点在、日志有 "va_init fail" / "Failed to initialize VAAPI"
      → 驱动/内核/权限缺陷（真问题）。查 video 组、驱动版本、内核 ABI，别当成环境放行。
JUDGE
