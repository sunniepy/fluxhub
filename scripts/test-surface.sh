#!/usr/bin/env bash
# 首帧 + 透明洞验收门禁（不需要显示器）。
#
# 这两组门禁只接受像素证据：
# - 首帧必须等新文件就绪、属于当前 epoch、真实非黑且不超时；
# - 透明洞必须洞区 alpha=0、控件 alpha=1、视频底层 alpha=1、几何 ≤4px。
#
# 真实 GLArea/X11 surface 接好后，宿主的截图/FBO 回读直接喂同一组
# `FirstFrameGate` / `verify_transparency`，不需要再写一套判据。
set -euo pipefail
cd "$(dirname "$0")/.."

cargo test --offline --test first_frame_gate --test surface_gate -- --test-threads=1 "$@"
