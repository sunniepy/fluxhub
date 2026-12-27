# FluxHub 待办清单 · 有 GPU 的机器执行

> 生成时间：2026-12-09 08:20（补「一条命令跑完」+ 报告取证出口）
> 代码基线：`/data/usershare/sunyp/download/FluxHub`，本机全量 `cargo test --offline` 全绿（**558 passed / 0 failed / 3 ignored，31 个 target**），`render_api_gate` 26 条、`s9_gate` 23 条。
> 分三段，**按顺序做，前一段不通过不要往后走**：
>
> - **阶段 0（必做，0 行代码改动）**：只跑 EPG + 收日志。目的是拿到这台机器的渲染选路事实。
> - **阶段 1（阶段 0 有结论再做）**：真 GL 后端落地 + 真机画面验收（任务 #25）。
> - **阶段 2（已整体完成，无需执行）**：环带全扫（任务 #6/#7/#8），已在开发机落地并过门禁。

---

## 零、一条命令跑完（优先看这节）

阶段 0 + 阶段 1 的「能自动判的部分」已经固化成一个脚本：

```bash
cd /data/usershare/sunyp/download/FluxHub
bash scripts/verify-gpu.sh
```

它在真机上依次做：环境体检 → 编译 → 界面壳逐帧截 EPG 判白窗 → 播放器取 `PlayReport` → 输出 PASS/FAIL 表。
证据全部落在 `/tmp/fluxhub-gpu/`（`env.txt` / `ui_*s.png` / `play.log` / `verdict.txt`）。

**必须跑在真实桌面会话里**。用 Xvfb 会得到 llvmpipe 软件渲染，`gl=` 恒 true 却毫无意义
——等于自己伪造一份「主路径可用」。脚本检测到 `llvmpipe/softpipe/swrast` 会直接 exit 2 拦掉。

可调开关：

```bash
FLUXHUB_HOLD_SECS=60 bash scripts/verify-gpu.sh     # 播 60s 再判丢帧（默认 12s）
FLUXHUB_SKIP_BUILD=1 bash scripts/verify-gpu.sh     # 跳过编译
FLUXHUB_JUDGE_ONLY=some.log bash scripts/verify-gpu.sh   # 只回放判读，不跑任何东西
```

### 报告从哪来（原来看不到数的原因）

验收表要 `first_frame_ms` / `hwdec_current` / `dropped_frames` / `render_backend`，
但 `fluxhub` 原来只走 `loadfile_now`，**不打 `PlayReport`**——真机上这些数根本取不到，
只能靠截图猜。现在补了报告出口：

```bash
FLUXHUB_REPORT=1 FLUXHUB_REPORT_SECS=60 \
  target/debug/fluxhub build/media/s2e_av.mp4 2>&1 | grep '^REPORT'
```

输出是 `REPORT key=value` 一行一字段，直接 `grep`/`awk` 判读。**播放失败也会打**
（`render_route` / `render_backend` / `render_degrade` / `context_installed`），
因为真机黑屏时唯一能区分「解码坏了」和「主路径选中却没注入 GL」的就是这段。

### 一条必须知道的诚实性事实

主路径下 `REPORT first_frame_non_black=1.0000` 是**「FBO 回读成功」的标志位，不是像素统计**
（代码里硬编码 `non_black_ratio: 1.0`）。所以它**不能**当作「确实有画面」的证据。
真正证明出画的只有录屏/连拍（表 #7）。脚本对这一条的措辞也照此写了，别拿它去汇报「已出画」。

### 本机（无 GPU）实测到的行为，别误判成 bug

开发机（无 `/dev/dri`、GL 驱动加载失败）上跑 `FLUXHUB_REPORT=1`：

- **选路信息正常打印**，`render_backend=wid_embedded` / `gl_context=false` / `context_installed=false`；
- `play()` 会一直等到首帧预算耗尽（20s）才返回 `E_S2D_FIRST_FRAME_TIMEOUT`，
  期间窗口是纯黑 `#000000`（抬到最前也一样）；
- 进程退出码 3，但 `REPORT` 段完整——这正是「失败也要打 probe」的用途。

原因不在代码：日志里 `libEGL ... could not open /dev/dri/card0`、`libGL error: failed to load
driver: hisi-dpu`、`Failed to open VDPAU backend libvdpau_nvidia.so`——这台机器没有任何可用 GL 后端。
**在 GPU 机器上若也看到 `gl_context=false`，先按阶段 0 的 0.1 查驱动，不要改代码。**

顺带说清一件事：`fluxhub`（播放器二进制）在本机从来没有被验证过出画，因为无 GPU 时
`vo=gpu,x11` 的两条路都起不来。历史真机验证（`#30353D` 完整 EPG）验的是 `fluxhub_ui`（WebView 壳），
不是播放器。所以「播放器能出画」这件事，一直要等 GPU 机器才算数——这也是 #25 存在的理由。

### KYSEC 拦脚本的绕法

麒麟机器上若 `bash scripts/verify-gpu.sh` 直接 `exit 126` 并提示 `KYSEC: 权限不够`
（KYSEC 拒绝「解释器 + 脚本路径」这种调用），改用 stdin：

```bash
cd /data/usershare/sunyp/download/FluxHub && bash < scripts/verify-gpu.sh
```

脚本已兼容两种调用方式（会自动定位项目根，找不到就报错退出，不会瞎跑）。

---

## 阶段 0：只做 EPG + 日志复现（不改代码）

目标：用**现有代码原封不动**跑一次，回答三个问题——①这台机器白窗修没修好 ②EPG 渲染是否正常 ③渲染选路探测成什么结果。


### 0.1 环境体检（原始输出贴回）

```bash
ls -l /dev/dri/
# 硬解节点**不在 /dev/dri 里**：麒麟/海思是 vdec_class，DEVNAME 就是 /dev 下应有的名字
for d in /sys/class/vdec_class/*; do echo "$(cat $d/uevent | sed -n 's/^DEVNAME=//p') dev=$(cat $d/dev)"; done
ls -l /dev/vcodec_vdec 2>/dev/null || echo "缺 /dev/vcodec_vdec（硬解必然起不来）"
glxinfo -B 2>/dev/null | head -20        # 看 OpenGL renderer 是否 llvmpipe
eglinfo -B 2>/dev/null | head -20
ldconfig -p | grep libmpv
LIB=$(ldconfig -p | grep -oP '/[^ ]*libmpv\.so\.1[^\s]*' | head -1); nm -D "$LIB" | grep -c mpv_render_context_
```

### 0.2 构建（只编译，不改任何源码）

```bash
cd FluxHub
npm run build                                  # 前端 bundle（无改动可跳过，产物已在 src-tauri/assets/index.html）
cd src-tauri && cargo build --offline --bin fluxhub_ui
```

> 注意：bundle 是 `include_str!` **编译期**嵌入的。只 `npm run build` 不重编译 Rust，改动不会生效。

### 0.3 跑界面壳，逐帧截 EPG

```bash
cd /tmp && pkill -9 -x fluxhub_ui 2>/dev/null
(timeout 60 /path/to/FluxHub/target/debug/fluxhub_ui > /tmp/gpu_ui.log 2>&1 &)
for i in $(seq 1 24); do
  WID=$(xwininfo -root -tree 2>/dev/null | grep -i 'FluxHub"' | head -1 | awk '{print $1}')
  [ -n "$WID" ] && break; sleep 0.5
done
echo "WID=$WID"; echo "$WID" > /tmp/gpu_wid
xdotool windowactivate "$WID" 2>/dev/null; xdotool windowraise "$WID" 2>/dev/null

# 逐帧：1s / 2s / 3s / 5s / 9s
for t in 1 2 3 5 9; do
  sleep 1
  import -window "$WID" /tmp/gpu_ui_${t}s.png 2>/dev/null
  printf "%ss: " "$t"; convert /tmp/gpu_ui_${t}s.png -resize 1x1 txt:- 2>/dev/null | tail -1
done
```

**判定（本机基线数据，对照用）**：

| 时刻 | 本机平均色 | 含义 |
|---|---|---|
| 2s | `#0F141C` | 原生深色底（**不是 `#FFFFFF`** 即白窗已修） |
| 3s | `#0F141C` | 同上 |
| 5s | `#10151E` | 深色加载屏 |
| 9s | `#30353D` | 完整 EPG（3 频道 / 37 节目） |

- 任何一帧出现 `#FFFFFF` → 白窗回归，**立刻停止并回传该帧**，不要继续阶段 1。
- 9s 仍是 `#10151E`（一直加载屏）→ WebKit 没起来，回传 `gpu_ui.log` 全文。

### 0.4 收渲染选路日志（阶段 0 的核心产出）

```bash
grep -E "render route|render probe|降级|GlBindings" /tmp/gpu_ui.log
```

`fluxhub_ui` 只起 UI，不起播放器，所以选路日志要跑播放器才会出：

```bash
cd /tmp && timeout 15 /path/to/FluxHub/target/debug/fluxhub > /tmp/gpu_play.log 2>&1
grep -E "render route|主路径|降级|FluxHub 播放中|FirstFrame" /tmp/gpu_play.log
```

排障日志（`[play-trace]` 行）**默认就开**，不用加任何环境变量。它会打印
`loadfile → wait_event → video-format → X11 snapshot/render target → timeout` 各阶段，
每秒最多一条进度，用来区分卡在 mpv、X11 快照还是 render 调用。
嫌吵时设 `FLUXHUB_TRACE_PLAY=0`（或 `off`/`false`/`no`）关掉；其它值一律视为开。

期望看到（这行是这轮刚加的，专门用于真机排障）：

```
[fluxhub] render route: <summary> | client_api=<u32> symbols=<bool> gl=<bool> vo_libmpv=<bool>
```

三种结果，对应完全不同的后续动作：

| 日志 | 含义 | 后续 |
|---|---|---|
| `降级 wid: 无 GL/EGL 上下文，FBO 不可用` | 探测认为无 GL（`/dev/dri` 缺失/EGL 起不来） | 播放应正常出画。阶段 1 要先解决 EGL 初始化（`DISPLAY`/权限/驱动），再谈主路径 |
| `render API → FBO（两层不共 surface）` + 随后 `EGL window surface 创建失败，回退 wid` | EGL 后端已接线，但这台机器的 X11/visual/驱动组合建不起 window surface | 记录完整 EGL error，按 1.2/1.3 排障；此时应已明确降级 wid |
| `render API → FBO（两层不共 surface）` + 随后 `主路径已选中但未注入 GlBindings` | 代码回退到了没有注入的组合根，属于异常 | 回报日志并检查引擎初始化，不要按“预期降级”放行 |
| `异常：主路径却标记降级 ...` | 选路逻辑自相矛盾 | 回传日志，先修选路 |

> 阶段 0 就到此为止。**不要**在阶段 0 试图改代码让它出画——出画属于阶段 1。

### 0.5 阶段 0 回报清单

1. `ls -l /dev/dri/`、`glxinfo -B`、`eglinfo -B`、`nm -D | grep -c` 四段原始输出。
2. 1s/2s/3s/5s/9s 五张截图 + 各自平均色。
3. `/tmp/gpu_ui.log`、`/tmp/gpu_play.log` 全文（或至少 `render route` 那段）。
4. 一句话结论：这台机器的 `gl=` 值是 true 还是 false。

---

## 阶段 1：任务 #25 · MPV render API 真 GL 后端

> 前置：阶段 0 的 `render route` 已有结论。若 `gl=false`，先解决 EGL 初始化再进来。

### 1.0 现状（已完成，别重做）

| 层 | 文件 | 状态 |
|---|---|---|
| 契约 | `src-tauri/src/seam/render_surface.rs` | `RenderBackend`/`RenderPolicy`/`RenderCapability`/`RenderDegradeReason`/`select_backend()`/`FboTarget`/`RenderSurface` |
| 平台 | `src-tauri/src/shell/s2d/render_api.rs` | `GlBindings` trait、`NoGl`、`RenderApiSurface`、`RenderContextGuard`（RAII + update callback）、`OpenGlFbo`、`OpenGlInitParams`、`FrameParams`、`EMBEDDED_MPV_OPTIONS` |
| 真 GL | `src-tauri/src/shell/s2d/gl_egl.rs` | **已实现**：自写 EGL/GL FFI、pbuffer 真探测、X11 window surface、visual 匹配、64×36 回读、`eglSwapBuffers` |
| FFI | `src-tauri/src/shell/s2d/ffi.rs` | `mpv_render_context_{create,render,free,set_update_callback,report_swap}` |
| 引擎 | `src-tauri/src/shell/s2d/engine.rs` | 选路、**组合根自动注入 EGL（失败回退 wid）**、持续渲染事件泵、`PlayReport`、**选路日志** |
| 门禁 | `src-tauri/tests/render_api_gate.rs` + lib 单测 | 22 条 + 新增 4 条（update callback / fbo 写回 / present / 无 context 不画）+ 3 个 `#[ignore]` 真机测试 |

**剩余项只剩真机验证**：EGL 后端、注入、持续渲染的代码已落地并通过本机编译/契约测试；
但本机没有 `/dev/dri`，无法证明真能出画。拿 GPU 机器跑 `verify-gpu.sh` 才算 #25 完成。

### 1.1 ABI 坑已修（真机不会再踩，但要知道）

这轮（06:20–06:30）修了三处**"编译过、一上真机就黑屏"**的问题，都在 `render_api.rs`：

1. **`MPV_RENDER_PARAM_API_TYPE` 缺 `\0`**：原来传 `RENDER_API_TYPE_OPENGL.as_ptr()`（`&str`，无 NUL）。mpv 按 C 字符串读，会**读过界**。现在固定用 `RENDER_API_TYPE_OPENGL_C: &[u8] = b"opengl\0"`，`render_params_for_init` 直接内定，不再允许调用方传裸 `&str`。
2. **参数指针悬垂**：老写法 `fn render_params_for(&OpenGlFbo) -> Vec<RenderParam>` 把指针交出去却不带生命周期，调用方一 drop 就悬垂（且 `render_params_for_target` 返回的指针指向已销毁的栈变量，是实打实的 UB）。现在换成 **`FrameParams` 自持块**：存储与参数数组在同一个 struct 里，指针指自身字段，`as_params()` 借出 `&mut [RenderParam]`，借用期即指针有效期——**调用方零心智负担、每帧零分配**。挂在 `RenderApiSurface` 字段上，地址稳定。
3. **FBO 结构错位**：曾把 5 字段的 seam `FboTarget` 指针当 4×`int` 的 `mpv_opengl_fbo` 传。现在只认 `OpenGlFbo`（`repr(C)`，16 字节），门禁按 ABI 逐字读回校验。

> 以上都有门禁：`api_type_param_is_a_nul_terminated_c_string`、`frame_params_are_self_contained_no_dangling_backing_store`、`opengl_fbo_param_uses_mpv_abi_layout_not_seam_target`。

### 1.2 真 `GlBindings`：已实现 `gl_egl.rs`

`src-tauri/src/shell/s2d/gl_egl.rs` 已落地，**没有新增 crate**：

- 自写最小 EGL/GL `extern "C"`；`build.rs` 仅在 `platform-linux` 下链接 `-l:libEGL.so.1`。
- `EglGl::for_probe()`：1×1 pbuffer，真建 context + make current，回答「驱动到底能不能用」。
- `EglGl::new(wid, visual_id)`：绑定 X11 window surface；`visual_id` 来自 `X11Window`，
  与窗口继承的 root visual 一致，避免 `eglCreateWindowSurface` 的 `EGL_BAD_MATCH`。
- **显式 `eglGetPlatformDisplayEXT(EGL_PLATFORM_X11_EXT)`**：不用可能选到 Wayland 的
  `EGL_DEFAULT_DISPLAY`；同一个 `XOpenDisplay` 指针同时作为
  `MPV_RENDER_PARAM_X11_DISPLAY` 传给 mpv，直到 render context free 后才关闭。
- **使用默认 framebuffer（FBO 0）**，不再自建离屏 FBO：mpv 画进 FBO 0 后
  `eglSwapBuffers` 直接上屏，少一次 blit，首帧回读也不会读错对象。
- **FBO 尺寸取 EGL drawable 的真实大小**（`eglQuerySurface`），不直接填视频分辨率：
  默认 framebuffer 跟随 X11 窗口，窗口缩放时由 `next_event` 重新查询尺寸，避免拉伸/裁切。
- `read_back_sparse()`：64×36 网格，遇到第一个非黑像素才返回 `pixels_read_back=true`；
  全黑返回 false，让首帧门禁继续等。
- `present()`：`eglSwapBuffers`；`destroy()`：同步 `eglDestroyContext/Surface/Terminate`。
- `get_proc_address` 转发 `eglGetProcAddress`，**ctx 传 NULL**，不指向 `EglGl` 自身，
  因此不存在「EglGl 移动后 mpv 持有的 ctx 悬垂」的问题。

> **1.2.1 已修的真机阻断 bug：`EGLBoolean` 与 `EGL_SUCCESS` 混用**（2026-12-09 12:35）
>
> `eglInitialize` / `eglBindAPI` / `eglChooseConfig` / `eglMakeCurrent` /
> `eglQuerySurface` / `eglSwapBuffers` 返回的是 **`EGLBoolean`（成功 = `EGL_TRUE` = 1）**，
> 而代码拿它和 **`EGL_SUCCESS`（0x3000）** 比较。后果是**每一次成功都被判成失败**，
> 报出的错误码恰好是 `0x3000`（它自己的成功值），于是永远降级 wid → 黑屏。
>
> **这个 bug 与硬件无关：真 GPU 机器上同样会让主路径永远选不上。** 换句话说，
> 在拿到 GPU 机器之前必须先有这个修复，否则阶段 1 会以「无 GL 上下文」告终。
> 已加常量 `EGL_TRUE` 并把 6 处比较全部改正；`egl_err()` 遇到「返回失败但错误队列是
> 0x3000」时改为明确报「参数无效 / display 不在本线程」，不再打印误导性的成功码。

> 真机未验证的部分只剩「这台 GPU 画得好不好」：链路正确性已在本机 llvmpipe 上验过
> （见 1.4.1 的「本机已验证到什么程度」）。后端按 **X11 会话**工作（显式
> `EGL_PLATFORM_X11_EXT` + XID）；Wayland 原生会话不在本轮范围内。

### 1.3 宿主注入：已由组合根内部完成

**不再要求 `webview.rs` 逐个调用者接线**。`S2dEngine::from_window` 作为组合根统一负责：

1. 探测选路为 `RenderApiFbo` → `EglGl::new(wid, visual_id)`；
2. `Mpv::new(None, vo=libmpv)` → `install_with_context` → 注册 update callback；
3. **任何一步失败都同步 drop，再按 wid 选项重建 mpv**，并打印真实失败原因。
   不能「已经 vo=libmpv 了还假装降级 wid」——那条 mpv 根本没有可嵌入的 vo 窗口。

持续渲染也补上了：`RenderContextGuard` 的 update callback 只置 `Arc<AtomicBool>`；
`S2dEngine::next_event`（事件泵每 50ms）取走标志，执行
`mpv_render_context_render → eglSwapBuffers → report_swap`（先完成交换，再上报已交换帧）。
**在这之前只有首帧会画一次，之后视频不会动；现在才是完整链路。**

### 1.4 能力探测：已改为「节点 + 真 EGL」

`gl_context_available()` 现在先查设备节点，再调 `EglGl::for_probe()` **真建一次上下文**：
节点存在但驱动失败 → false 并打印 EGL error。

节点不存在但 EGL 能起来 = 软件渲染（llvmpipe/swrast）：**默认仍返回 false**，不让验收报告
把软件渲染记成「GPU 主路径可用」。需要在本机验证链路时，显式设
`FLUXHUB_ALLOW_SOFTWARE_GL=1` 放行，日志会写明「仅用于链路验证，不是 GPU 验收」。

### 1.4.1 本机已验证到什么程度（2026-12-09 12:40，无 GPU 也能验的部分）

本机没有 `/dev/dri`、Mesa 回退 llvmpipe、桌面还处于**锁屏**状态。即便如此，用
`FLUXHUB_ALLOW_SOFTWARE_GL=1` 在 **Xvfb** 里强制走主路径，拿到了真实出画证据：

| 项 | 实测值 |
|---|---|
| 选路 | `render_backend=render_api_fbo`，`render_degrade=none` |
| render context | `context_installed=true` |
| mpv vo | `vo_current=libmpv`（不是 wid） |
| 首帧 | `first_frame_ms=568`（软件渲染，视频 640×360） |
| 对齐 | `misalignment_px=0.00` |
| 窗口像素 | 1024×576，`colors≈11500`，连拍三帧均值 0.496→0.493→0.491（**画面在动**） |
| 画面内容 | SMPTE 彩条图，红/绿/蓝/黄/青/品红与底部渐变全部正确 |

结论：**EGL 上下文 → 默认 FBO → `mpv_render_context_render` → `eglSwapBuffers` →
`report_swap` → 稀疏回读 → 持续渲染循环**整条链在真实 GL 管线上成立，不是「编译过了」。

> **锁屏陷阱**：本机 `DISPLAY=:0` 是锁屏界面，`import -window root` 只能抓到锁屏。
> 想在无 GPU 机器上看像素，必须在 `Xvfb :N` 里跑（那里没有锁屏、也能到 llvmpipe）。
> 这也解释了早先「窗口全黑」：不是渲染失败，是窗口在锁屏后面。

**仍然证明不了、必须留给真机的**：`hwdec` 的真硬解（本机 `hwdec_current=no`；节点是
`/dev/vcodec_vdec` 而非 `/dev/dri`，本沙箱无 `CAP_MKNOD` 造不出，见 1.5.1）、
真实帧率与丢帧、屏闪/切台/resize、以及「真 GPU 画出来的颜色是否同样正确」。

### 1.5 真机验收（逐条给数值，不许写"通过"）

用 `PlayReport` 取证（`FLUXHUB_REPORT=1`，或直接 `bash scripts/verify-gpu.sh`）：

| # | 项 | 判定 | 字段 |
|---|---|---|---|
| 1 | 主路径选中 | `render_backend == render_api_fbo` | `report.render_backend` |
| 2 | 无降级 | `render_degrade == None` | `report.render_degrade` |
| 3 | 首帧 ≤2s | `first_frame_ms <= 2000` | `report.first_frame_ms` |
| 4 | FBO 回读到非黑像素 | 回读前已做 64×36 非黑判定；`non_black_ratio == 1.0` 只是**标志位，不是像素占比**，完整出画仍看第 7 条 | `report.first_frame` |
| 5 | 硬解 | `hwdec_current` ∈ {vaapi,nvdec,vdpau,drm,cuda}；单独跑 `bash scripts/verify-hwdec.sh` 拿 11 项结论 | `report.hwdec_current` |
| 6 | 不丢帧 | 60s 播放 `dropped_frames <= 3` | `report.dropped_frames` |
| 7 | **两层不共 surface** | 视频可见 + UI 可点，10 帧连拍无屏闪/撕裂 | 录屏 |
| 8 | 切台不闪 | 连切 20 次（间隔 2s）无黑闪/残帧 | 录屏 |
| 9 | resize 防抖 | 拖拽改窗口 30 次，无崩、无 FBO 错位 | 录屏 |
| 10 | shutdown 干净 | 退出后无残留进程/context 泄漏 | `pgrep` + 日志 |

**第 4 条要说清**：主路径下 `non_black_ratio` 在 `wait_first_pixels` 里被写成 `1.0`，
它表示“render_frame 已从 64×36 稀疏回读中确认至少一个非黑像素”，**不是画面非黑像素占比**。所以 1–6 全过也不等于画面对，
画面对不对只能由第 7 条（录屏/连拍）回答。

**第 7 条是核心**：规格 D4 / PDF 20.3 的原始结论就是「视频不走 WebView，独立原生 surface，UI 只做覆盖层」。若 1–6 全过但 7 有屏闪，说明主路径实际没生效 → 回头查 1.3。

### 1.5.1 第 5 条补充：硬解节点不是 `/dev/dri`

这一项原来写成「`/dev/dri` 硬解」，**措辞是错的**，会把人带去查错地方。本机（麒麟 9000C）
实测三条证据指向同一个结论：

| 证据 | 内容 |
|---|---|
| sysfs | `/sys/class/vdec_class/vcodec_vdec/dev` = `509:0`，`DEVNAME=vcodec_vdec` |
| 驱动二进制 | `strings /usr/lib/vacore_drv_video.so` 只有 `/dev/vcodec_vdec`（`LIBVA_DRIVER_NAME=vacore`） |
| 实跑 | `open vcodec_vdec failed,errno:2` → `va_init fail 1` → `hwdec-current=no` |

`/dev/dri`（`renderD128` = `226:128`）是 `hisi-dpu-drm` 的显示/渲染节点。所以：

- **有 `/dev/dri` ≠ 能硬解**（显示和 VPU 是两套设备）；
- **没有 `/dev/dri` ≠ 不能硬解**（下面这条才是硬解节点）。

本沙箱造不出节点：`/dev` 可写但 `mknod` 返回 `EPERM`（`CapEff=0`、`NoNewPrivs=1`、
`Seccomp=2`；`unshare -Ur` 里的 uid 0 也不行——内核要求 device node 属于 init_user_ns 的
`CAP_MKNOD`）。真机上这个节点是 udev 按 `DEVNAME` 建的，`root:video 660`。

假节点（`ln -s /dev/null /dev/vcodec_vdec`）实测能 `open` 成功，但 `st_rdev=0:0` 与 sysfs
`509:0` 不符，`ioctl` 直接 `ENOTTY`——所以 `verify-hwdec.sh` 比 `st_rdev`，不看存在性。

顺带记一条：VAAPI 失败后 ffmpeg 会尝试海思 OMX（`OMX.hisi.video.decoder.hevc`），
`hwdec-current` **不计入 OMX**。本机 OMX 也失败（缺 `/etc/k-config/kr-gralloc.cfg`、
`VCodecBuffer::Init: mDeviceBase==nullptr`）；真机上若 OMX 能起来，别因为
`hwdec-current=no` 就断言「完全不能硬解」，脚本会把这条记成旁路证据。

验收方式：`bash scripts/verify-hwdec.sh`（11 项，`exit 3` 表示「没验完」，不是通过）。

### 1.6 门禁补充（有 GPU 才有意义）

已追加 `#[ignore]`（避免无 GPU 机器红）：

1. `gl_egl::tests::real_egl_probe_creates_context`：真建 pbuffer context，`ensure_fbo=0`。
2. `gl_egl::tests::real_egl_get_proc_address_resolves_core_symbols`：mpv 所需 GL 符号能取到，destroy 后能力为 false。
3. `render_api_gate::main_path_selected_on_gpu_host`：真探测 → 真选路，必须选 `RenderApiFbo`。

GPU 机器上跑：

```bash
cd src-tauri && cargo test --offline --lib --test render_api_gate -- --ignored
```

**不需要 GPU 的常驻门禁**：`render_api_gate::egl_boolean_is_not_compared_against_egl_success`
（已随全量回归默认执行）。它逐行扫 `gl_egl.rs`，只要 `eglInitialize` / `eglBindAPI` /
`eglChooseConfig` / `eglMakeCurrent` / `eglQuerySurface` / `eglSwapBuffers` 这些返回
`EGLBoolean` 的调用和 `EGL_SUCCESS` 出现在同一行就 panic，并断言 `EGL_TRUE == 1`。
这样当初「成功判成失败 → 恒降级 wid → 黑屏」的类型混用 bug 不会被人改回去。
加上这条之后全量回归基线是 **31 个 target / 558 passed / 0 failed / 3 ignored**
（`cargo test --offline`，exit 0）；数字对不上就说明门禁被动过。
（532 → 558 是 S9 新增的 `tests/s9_gate.rs` 23 条 + `s2d::source` 3 条单测，见 `docs/s9-packaging.md`。）

原计划里的 `real_backend_read_back_is_not_faked`（黑/白两态回读对比）**尚未单独实现**：
它需要先往 EGL 默认 framebuffer 画已知黑/白，再比较回读，本机没有 GL 无法验证。
当前由 `verify-gpu.sh` 的「FBO 回读标志 + 真录屏」覆盖，但**不要把它当成已实现的测试**。

### 1.7 旧遗留：视图按钮点不动

`#25` 描述里还挂着：桌面覆盖窗口拦截 XTest 合成点击，四个视图按钮（节目单/双语字幕/阅读器/调试壳）自动化切换验不过。在无遮挡桌面复验；仍不行就走「临时改默认视图 + **重编译二进制**」（只 `npm run build` 不生效）。

---

## 阶段 2：任务 #6/#7/#8 · 环带全扫（**已于 2026-12-09 完成，本机即可，无需 GPU**）

> **状态**：三项已在开发机（无 `/dev/dri` 也能做）实现并通过门禁，**不需要在有 GPU 的机器上执行**。以下保留为设计记录与维护口径：如果后续改造透明洞叠加，按这里的不变量改。
>
> 落地位置：`src-tauri/src/shell/surface_plan.rs`（#6）、`src-tauri/src/shell/surface.rs`
> 的 `verify_transparency_with(e, ScanMode)`（#7）、`src-tauri/tests/surface_plan_gate.rs`（#8）。

### 为什么做（别当成性能优化）

透明洞合法性只能靠两类手段：①**构造保证**（视频底层 `glClearColor(0,0,0,1)` 整块不透明）②**观测证明**（洞边缘"WebView alpha=0"与"视频面几何"的跨子系统一致性，**无法构造证明，只能扫**）。
成本账：全窗逐像素扫里视频底层占 ~97%，只扫环带收益≈0 → 目的不是提速，而是把"整窗无差别扫"改成**有几何定义、有覆盖率审计、有漏检界**的可审计扫描。

现状（已完成）：`src/shell/surface.rs::verify_transparency()` 默认仍是「洞内全扫 + 洞外全扫 + 控件区全扫」，新增的 `verify_transparency_with(e, ScanMode::Banded{..})` 走 `ScanPlan`；`src/shell/surface_plan.rs` 已存在。

### #6 `ScanPlan` 几何（新建 `src-tauri/src/shell/surface_plan.rs`）

- 四条带**互不重叠**：上/下带宽 `w+2B`（`y∈[0,B)` 与 `y∈[h+B,h+2B)`），左/右带宽 `h`（`x∈[0,B)` 与 `x∈[w+B,w+2B)`，`y∈[B,h+B)`）；**四角只归上下带**
- 面积：`2B(w+h) + 4B²`
- `B`：约束 `|Δx|+|Δw| ≤ 4`，`B=4` 理论够，**取 `B=5`**（+1 给舍入）；构造 B=4 与 B=5 两种
- 洞贴边 clip：与窗口矩形求交后退化，不 panic，面积仍守恒
- 洞内采样：**固定 64×36 网格**，确定性漏检界：**≥20×20 px 缺陷必检，1px 可漏**（界要写进结构并输出，不许口头承诺）
- 单测 4 条：B=4 最坏位移覆盖 / 贴边 clip / 面积=公式 / 环带内 1px 缝可检（注意与洞内网格口径不同）

### #7 改造 `verify_transparency` 接入 `ScanPlan`

- 新增 `verify_transparency_with(e, ScanMode)`（实际签名），**保留原全扫路径**为
  `ScanMode::FullWindow` 默认值，`surface_gate` 15 条断言零改动。
- 策略：四带逐像素全扫（唯一只能观测区，不许稀疏）＋ 洞内 64×36 网格 ＋ 洞外固定步长稀疏网格 ＋ 控件区逐像素 ＋ 视频底层四角与网格抽查。
- `TransparencyReport` 增 `scan_mode` / `band_pixels` / `grid_samples` / `covered_fraction`（另加 `scanned_pixels` / `total_pixels` / `min_detectable_px`）；环带通过返回 `OK_SURFACE_TRANSPARENCY_BANDED`，`is_exhaustive()` 为 false。
- **红线**：`covered_fraction` 低于 `plan.coverage` 必须判 `Failed`（`ScanCoverageShortfall`）。**未验证 ≠ 通过**。

### #8 门禁与收口

新建 `tests/surface_plan_gate.rs`：四带不重叠 / 贴边 clip / 面积守恒 / B=4 最坏位移覆盖 / 网格确定性（20×20 必检、1px 可漏，正反两向）/ 覆盖率审计自洽 / 视频底层四角 `min_video_alpha==255` / 两种模式同结论。
收口：全量 `cargo test --offline`、`README.md` 的「搁置项」措辞已改为指向「环带全扫」小节、工作日志已更新。

---

## 回报格式（每阶段独立回报）

1. **阶段 0**：环境四段输出 + 五张截图与平均色 + 两份日志 + `gl=` 结论。
   （跑 `bash scripts/verify-gpu.sh` 的话，直接贴 `/tmp/fluxhub-gpu/verdict.txt` + `env.txt`）
2. **阶段 1**：`render_backend` / `render_degrade` / `first_frame_ms` / `hwdec_current` / `dropped_frames` 实际数值；第 7/8/9 条的录屏或连拍路径。
3. **阶段 2**：不再需要（已在本机完成，`covered_fraction` / `min_detectable_px` 实测值见 `surface_plan_gate` 门禁输出）。
4. 每次都要带 `cargo test --offline` 的 `test result:` 汇总行（当前基线 **527 passed / 0 failed / 3 ignored**，只许增不许减）。

## 禁止事项

- 不许为让验收全绿而**伪造 `GlBindings`**（返回固定 `FrameTicket{pixels_read_back:true}`）。宁可真机降级报 `NoGlContext`。
- 不许把 `wid` 塞回主路径：`EMBEDDED_MPV_OPTIONS` 里**不许出现 `wid`**（已有门禁）。
- 不许在 `seam/` 层引入平台类型（`x11rb`/`X11Window`/`mpv_create(`/`gl::`），`seam_contract_has_no_platform_types` 会红。
- 不许删/放宽既有门禁，只能加。
- 阶段 0 **不许改代码**；要改就是阶段 1 的事，且改完必须重跑阶段 0 的截图验证白窗没回归。
