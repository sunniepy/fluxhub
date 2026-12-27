# FluxHub 变更说明 · 2026-12-15

主题：**Windows 壳从「从未真机编译」到真机出窗 + 真机出画**；同时把三端混写的设计拆成分平台目录。

---

## 1. 概要

| 项 | 变更前 | 变更后 |
| --- | --- | --- |
| Windows 壳编译 | 从未在 Windows 真机编译过 | GNU 工具链（Rust 1.100.1 + MinGW-w64 GCC 16.2）编译通过，产出 `windows-shell/target/release/fluxhub.exe` |
| Tauri IPC 权限 | 无 capability（webview 完全没有 IPC 权限） | `capabilities/main.json` + `permissions/fluxhub.toml` 放行 4 个命令 |
| 原生事件桥 | `CustomEvent` 占位，订阅空转 | 真实 `plugin:event|listen`（频道 `fluxhub://native-event`）+ `native_event_probe` |
| `play_open` / 播放面 | 明确返回未实现 | Win32 子窗口 + mpv `--wid` 嵌入 + JSON IPC，真机出画 |
| 工具链 | 无 Rust、无 C++ 构建工具 | Rust（MSVC + GNU 双目标）、MSYS2 MinGW-w64、7zip；VS Build Tools 仍装不上（见 §6） |
| mpv | 无 | `tools/mpv/`（mpv v0.42.0-269-gafd386480）随包携带 |
| 设计文档 | 四端混在一份规格书里 | `design/{windows,linux,mobile,tablet}/` 各自独立，素材各自归档 |

---

## 2. Windows 壳改动

### 2.1 新增 `windows-shell/src/player.rs`（播放面）

- **方案**：主窗口客户区上建 Win32 子窗口（`CreateWindowExW`，`STATIC` 子窗口），
  `mpv.exe --wid=<hwnd>` 嵌入渲染；子窗口由**独立宿主线程**创建并抽消息（`PeekMessageW`/`DispatchMessageW`），
  避免 Tauri 命令线程退出导致窗口被系统销毁（该现象实测会让 mpv 报 `vo/gpu/win32: unable to create window!`）。
- **mpv 发现顺序**：`FLUXHUB_MPV` 环境变量 → 可执行文件同级 `mpv/mpv.exe` / `tools/mpv/mpv.exe` → 逐级向上 6 层找 `tools/mpv/mpv.exe`。
- **IPC**：`--input-ipc-server=\\.\pipe\fluxhub-mpv-<pid>`，`observe_property` 观察
  `time-pos / duration / pause / volume / mute / eof-reached / track-list / hwdec-current /
  video-format / current-vo / frame-drop-count`；读线程解析事件与属性变更，独立线程 100ms 推一次 `player:state`。
- **命令**（与 Linux 壳逐字段一致）：
  `play_open { path?, embedded? }` / `player_cmd { action, ... }` / `player_area { x, y, w, h }` / `player_state`；
  动作白名单：`stop` / `toggle` / `pause` / `seek` / `seek_rel` / `volume` / `mute` / `track` / `fullscreen`；未知动作明确报错。
- **事件**：`player:opened` / `player:state` / `player:first_frame` / `player:loaded` /
  `player:eof` / `player:error` / `player:video` / `player:closed`。
- **z-order**：WebView2 的窗口（`WRY_WEBVIEW` / `Chrome_WidgetWin_*`）与视频子窗口同为兄弟窗口，
  WebView2 重绘时会把自家抬回顶部盖住视频（表现为「已出画但整屏黑」）。宿主线程创建后与每 ~200ms 调
  `SetWindowPos(HWND_TOP, SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE)` 把视频子窗口抬回顶部。
- **不伪造的边界**：
  - 找不到 mpv / 源不可播 / 播放驱动被停用（准入读 `host_api::playback_admission()`）→ 明确报错；
  - 首帧判定用 mpv `playback-restart` 事件，**不做像素回读**，`non_black_ratio` / `misalignment_px` 如实回 `null`；
  - `embedded=false` 走独立 mpv 窗口（外置），事件 `embedded:false`，页面不切播放页。
- **生命周期**：`player_cmd stop` 与 `RunEvent::Exit` 都会 kill mpv 子进程、关宿主线程并销毁子窗口；
  `plugin_set_enabled` 停用播放驱动时连带 `stop`。

### 2.2 `windows-shell/src/main.rs`

- `host_command` 改为：共享命令走 `host_api::dispatch_shared`，播放命令路由到 `player::*`，
  其余返回 `unknown command: <name>`（不再用 `dispatch_or_unsupported` 一刀切）。
- `RunEvent::Exit` 先 `player::shutdown_from_app` 再 `host_api::storage_shutdown`。
- 冒烟开关 `FLUXHUB_AUTOPLAY`（`1` 或媒体路径）：页面就绪 3s 后自动 `play_open(embedded=true)`，
  2.5s 后 `player_cmd pause` 并回读 `player_state`，用于无人工点击的真机验证；不设该环境变量零行为。
- 保留之前的 DPI 修正：启动时 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` + `setup` 里 `LogicalSize(1120,760)`。

### 2.3 依赖与配置

- `windows-shell/Cargo.toml`：`windows-sys` 增开 `Win32_Foundation`、`Win32_UI_WindowsAndMessaging`、`Win32_System_LibraryLoader`。
- `windows-shell/tauri.conf.json`：窗口 label 显式 `main`（与 capability 匹配）。
- `windows-shell/capabilities/main.json`、`windows-shell/permissions/fluxhub.toml`（前一轮已建，本轮维持）。
- 根 `Cargo.toml`：`exclude = ["windows-shell"]`。
- `tools/mpv/`：解压 `mpv-x86_64-20261210-git-afd386480c.7z`（v0.42.0-269，含 `d3dcompiler_43.dll`、`mpv.com`、`doc/` 等）。

---

## 3. 前端 / 探针 / 文档

- `src/lib/bridge/tauri.ts`、`src/lib/bridge/types.ts`、`src/App.svelte`（前一轮）：真实事件订阅 + `probeNativeEvents`；本轮未改，播放事件（`player:*`）直接复用该通道。
- `scripts/probe-windows-contract.mjs`（`npm run probe:win`）：20 项静态契约检查，**20 passed / 0 failed**。
- `windows-shell/verify.ps1`：接受 MSVC 或 GNU 工具链；测量前声明 Per-Monitor V2 DPI。
- `windows-shell/README.md`、`docs/p3-windows-acceptance.md`：更新为「已真机编译出窗」。
- 新增 `design/`：
  - `design/README.md` 索引；
  - `design/windows/README.md`（Tauri+WebView2、DPI、mpv `--wid` 播放面、capability/事件桥、GNU 构建与验收）；
  - `design/linux/README.md`（Qt6/WebKitGTK、libmpv 洞、X11 子窗口、A/B 降级、渲染约束）；
  - `design/mobile/README.md`（<768 骨架、16:9/64h 控制行/52px 字幕/手势、系统播放器、S10 范围）；
  - `design/tablet/README.md`（768–1279、左导航 200、60/40 双栏、6px 抓手、手写笔与侧栏）；
  - 各目录 `assets/` 收录对应效果图与可交互标注（来自设计文档包与 `docs/ui-audit/`）。

---

## 4. 真机验证结果（2026-12-15）

| 项 | 结果 |
| --- | --- |
| `windows-shell/verify.ps1` | **16 pass / 0 fail / 1 unsupported / 1 skipped**，退出码 0；窗口标题 `FluxHub`、类名 `Tauri Window`、120 DPI 下 client 1400×950、关窗 5s 内退出 |
| `cargo test --release`（windows-shell） | **3 passed / 0 failed**（player 单元测试：源判定、管道名、快照字段契约） |
| `cargo test --release --no-default-features --lib`（内核） | 292 passed / 0 failed |
| `npm run probe:win` | 20 passed / 0 failed |
| `npm run check` | 退出码 0，bundle 309.00 kB |
| `npm run probe:sync` | ALL PASS |
| 自动起播冒烟（`FLUXHUB_AUTOPLAY=1`） | `play_open` 返回 `{"mode":"embedded","area":{...}}`；页面收到 `player:opened` 并挂载 PlayerView；`player_area` 上报后视频区 `1244x775+78,78`；mpv 日志 `playback restart complete`；`player:first_frame` 在 **~0.83–0.85s**；`player_cmd pause` 返回 `{"sent":"pause"}`，600ms 后 `player_state` 读到 `paused=true, position_ms=1720` |
| 真机截图（`E:\AI\.cache\fluxhub-autoplay5\shot1.png`） | 窗口内可见 mpv 彩条测试画面，标题栏显示「FluxHub 播放 / 内置 · core.mpv / 出画」 |
| 关闭清理 | 关窗后进程退出码 0，`mpv.exe` 无残留 |

---

## 5. 本轮踩到并修掉的问题（供以后排查）

1. **子窗口被 WebView2 盖住**：先出画后「一片黑」——z-order 被 `WRY_WEBVIEW` 抢先，需周期性 `HWND_TOP` 抬升。
2. **命令线程建窗口活不长**：`CreateWindowExW` 在临时命令线程里建，线程退出窗口即毁 → mpv 报 `unable to create window!`；改为独立宿主线程 + 消息泵。
3. **`property-change` 带 `event` 字段**：被一次性事件分支 `continue` 掉，导致 `player:state` 停在零值（暂停读回 `paused=false, position_ms=0`）；改为单独放行到快照更新。
4. **GNU 构建无 DPI 清单**：窗口建成 1120×760 物理像素；启动显式声明 Per-Monitor V2。
5. **验收脚本自身 DPI 未感知**：`GetClientRect` 被虚拟化成逻辑像素，误报窗口尺寸；测量前声明 DPI。
6. **Windows 脚本/编码**：`settings-sync-probe.mjs` 直接 `execFileSync(.cmd)` 报 `EINVAL`，改走 esbuild JS 入口并统一 POSIX 路径；GBK 播放列表改 `encoding_rs` 纯 Rust 解码，不再依赖 iconv。

---

## 6. 仍未完成 / 已知边界

- **MSVC 工具链**：VS Build Tools 在本机反复失败（直跑 66、winget 1602、离线布局 5003），系统有挂起的文件重命名，重启后再试；当前构建走 GNU 目标，仓库 `rust-toolchain.toml` 仍锁 MSVC，运行时需 `RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu`。
- **打包**：`cargo tauri build` 未执行（缺 `tauri-cli`，验收里为 SKIPPED）。
- **播放面未验证项**：`seek` / `seek_rel` / `volume` / `mute` / `track` / `fullscreen` 只做了命令映射，未经人工点按验证（`pause` 与 `toggle` 已冒烟）；`embedded=false` 外置窗口未真机验证。
- **像素回读**：Windows 无 `non_black_ratio` / `misalignment_px`（如实为 `null`）。
- **其它**：`set_hit_regions` 仍不穿透（`applied:false`）；PowerShell 原生菜单未做；移动端（S10）、平板专属交互未开工。

---

## 7. 续作（19:10–19:35）：控制条全量真机验证 + 外置播放 + MSI 打包

### 7.1 修掉的两个真问题

1. **IPC 同步管道死锁（暂停后所有命令失效）**
   - 现象：`pause` 成功后再发 `seek`，`sent` 返回了但 mpv 没收到，后续命令/状态全卡住。
   - 根因：mpv 在 Windows 上只接受**一条** IPC 客户端连接（实测第二条连接被拒）；而同步命名管道上
     同连接发出阻塞 `ReadFile` 时，写命令会被一起卡住——暂停后 mpv 不再推 `time-pos`，读线程就会
     阻塞在 `lines()` 上。
   - 修法：`windows-shell/src/player.rs` 读线程改成 `PeekNamedPipe` 轮询（`Win32_System_Pipes`），
     管道里有字节才 `ReadFile`，没有就睡 8ms；连接上不再有挂起的读，写端随时能下发命令。
2. **`seek_rel` 触发 mpv 误判 EOF**
   - 现象：暂停态下发 `seek_rel` 的相对跳转，mpv 日志 `Seek failed (Operation not permitted)` →
     `EOF reached`（`keep-open=no` 下文件直接被卸载、轨道清空）。
   - 修法：`seek_rel` 改发 `["seek", secs, "relative+exact"]`（最小复现脚本实测通过）。

### 7.2 真机控制条全序列（`FLUXHUB_AUTOPLAY=1 FLUXHUB_AUTOSEQ=1`，`boot.log` 实测）

| 步骤 | 下发 | 回读 `player_state` |
| --- | --- | --- |
| 起播 | `play_open` | 首帧 804ms，`pos=1720 dur=8000 vol=100`，轨道 `[video:1:true, audio:1:true]` |
| 暂停 | `pause true` | `paused=true pos=1760`（位置冻结） |
| 绝对跳转 | `seek 5000` | `pos=5000`（暂停态保持） |
| 相对跳转 | `seek_rel +1000` | `pos=6000`（不再误判 EOF） |
| 音量 | `volume 55` | `vol=55` |
| 静音 | `mute true` / `false` | `muted=true` → `false` |
| 音轨 | `track audio 0` | `audio:1:false` |
| 全屏 | `fullscreen true` | 窗口矩形 `1920x1080+0,0`（屏幕同尺寸），页面重排视频区；关全屏恢复 `1418x997` |
| 恢复播放 | `pause false` | `pos 6000→6360→7080`（自由跑动） |
| 拒绝路径 | 未知动作 / 未知 track kind | `unknown player action: nope` / `unknown track kind: video` |

截图：`docs/windows-player-fullscreen-2026-12-15.png`（全屏 + 控制条 00:06）、
`docs/windows-player-seek-2026-12-15.png`（窗口态 00:07）。

### 7.3 外置播放（`embedded=false`）真机验证 + 托管补强

- 起独立 mpv 窗口（标题 `FluxHub Player`，658×407，截图 `docs/windows-player-external-2026-12-15.png`），
  不切播放页；播完 8s 后进程退出码 0，宿主保持存活，日志 `外置播放结束 pid=... code=0`。
- 新增托管：`static EXTERNAL` 记录外置子进程——再次外置起播顶掉旧进程；`player_cmd stop` 与
  `RunEvent::Exit`（`shutdown`）都会收掉；看护线程在播完后回收并发 `player:closed { embedded:false, pid }`。
- 关宿主中途收尾实测：外置播放中关窗口 → `外置播放已停止 pid=23608`、残留 mpv 0。

### 7.4 打包（MSI）

- 新增 devDependency `@tauri-apps/cli@2.13.1`；`tauri.conf.json` 的 `bundle.resources` 把
  `../tools/mpv/mpv.exe` 与 `d3dcompiler_43.dll` 映射到 `<install>/tools/mpv/`（与 `find_mpv()` 对齐）。
- `npx --no-install tauri build --bundles msi` 产出
  `windows-shell/target/release/bundle/msi/FluxHub_0.6.0_x64_en-US.msi`（**55.45 MiB**）。
- 独立布局真机验证：仅 `fluxhub.exe` + `tools/mpv/{mpv.exe,d3dcompiler_43.dll}` 的目录启动，
  `play_open` 命中 `<dir>\tools\mpv\mpv.exe`、首帧 1016ms、关窗退出码 0、mpv 残留 0。
- NSIS 目标仍受网络限制：打包时需拉 `nsis-3.13.zip`（GitHub 返回 502/超时），故本轮仅产出 MSI；
  `verify.ps1` 的 bundle 步骤改为：优先 `cargo tauri`，否则仓库本地 `npx --no-install tauri`，
  只打 MSI 并以产物是否存在判 PASS。

### 7.5 回归结果

| 项 | 结果 |
| --- | --- |
| `windows-shell/verify.ps1` | **17 pass / 0 fail / 1 unsupported / 0 skipped**，退出码 0 |
| `cargo test --release`（windows-shell） | 3 passed / 0 failed |
| `cargo test --release --no-default-features --lib`（内核） | 292 passed / 0 failed |
| `npm run probe:win` / `probe:sync` / `check` | 20/20、ALL PASS、退出码 0 |

---

## 8. 续作二（19:35–19:55）：视频区指针透传 + 共享滚轮修复 + DPI/结束态优化

### 8.1 视频区指针透传（Windows）

- 背景：视频画面是 mpv `--wid` 嵌进的 `STATIC` 子窗口，压在 WebView2 之上，视频区上的鼠标
  消息到不了 DOM——此前单击/双击/滚轮在播放画面上完全无响应。
- 实现（`windows-shell/src/player.rs`、`main.rs`）：
  - `win::pump_once(hwnd, out)`：宿主线程泵里把指向视频子窗口的鼠标消息截走（不 `DispatchMessage`），
    `WM_LBUTTONUP → RawPointer::Click`、`WM_MOUSEWHEEL → RawPointer::Wheel`，其余鼠标消息吞掉；
  - `PointerGate`（纯逻辑，可单测）：`STATIC` 无 `CS_DBLCLKS`，单击先挂起，300ms 内第二击且位置差
    ≤12px → 双击全屏并丢弃单击；超窗 → 兑现为播放/暂停。阈值复用 `fluxhub::shell::passthrough`；
  - `spawn_pointer_worker`：独立线程用 `recv_timeout` 等双击窗，动作直接调 `player::command`，
    与页面控制条同一条 `player_cmd` 通路（泵线程与 `PLAYER` 锁都不被等待阻塞）；通道断开即退出；
  - 双击全屏后发 `player:fullscreen { value }`，`PlayerView.svelte` 收到后同步本地 `fullscreen`。
- 冒烟：`FLUXHUB_AUTOPLAY=1 FLUXHUB_AUTOPTR=1` 用 `PostMessageW` 向视频子窗口投递左键/滚轮，
  每步回读 `player_state`（`boot.log` 实测）：

| 步骤 | 投递 | 回读 |
| --- | --- | --- |
| 基线 | — | `paused=false pos=1600 vol=100 fs=false` |
| 滚轮上/下 | `WM_MOUSEWHEEL +120 / -120` | `vol=105` → `vol=100` |
| 单击 ×2（间隔 700ms） | 左键按下+抬起 | `paused=true pos=2960` → `paused=false pos=3320` |
| 双击 | 两次抬起间隔 ~110ms | `fs=true`，窗口矩形 `1418x997 → 1920x1080+0,0`，视频区重排 |
| 双击退全屏 | 同上 | `fs=false`，窗口恢复 `1418x997+96,83` |
| 收尾单击 | 左键按下+抬起 | `paused=true`；随后 8s 样片 EOF |

关窗后 mpv 残留 0；截图 `docs/windows-player-pointer-fullscreen-2026-12-15.png`。

### 8.2 共享层修复：`WheelMerger` 隔格吞步

- 现象：两格滚轮间隔 >20ms（真实鼠标常态）时，旧实现在窗口过期分支把新 `delta` 写入 `acc`、
  却只返回旧 `carry` 的 `emit`——孤立的一格总是被吞，下一格才带出来。
- 修法（`src-tauri/src/shell/passthrough.rs`）：窗口过期先清空旧轮再以当前格开新轮；出步后
  `acc %= 120` 保留不足一步余数。新增单测 `isolated_notches_each_emit_even_when_spaced_apart`、
  `wheel_keeps_sub_step_remainder`。

### 8.3 其它优化

- **跨屏 DPI**：`player_area` 每次从窗口现读 `scale_factor()`（不再用起播时缓存的旧值），
  变化时更新并记日志；
- **播放结束态**：截图暴露「播完后仍转『载入中…』占位圈」；`PlayerView` 增加 `ended` 状态，
  `player:eof` 后占位显示「播放结束」、页头 chip「已结束」，`player:first_frame` 复位。
  截图 `docs/windows-player-ended-2026-12-15.png`。

### 8.4 回归结果

| 项 | 结果 |
| --- | --- |
| `windows-shell/verify.ps1` | **17 pass / 0 fail / 1 unsupported / 0 skipped**（MSI 重打 55.5 MiB） |
| `cargo test --release`（windows-shell） | **8 passed**（PointerGate 5 + 原有 3） |
| `cargo test --release --no-default-features --lib`（内核） | **294 passed**（原 292 + 滚轮 2） |
| `FLUXHUB_AUTOSEQ=1` 控制条全序列 | 回读不变（暂停/seek/seek_rel/volume/mute/track/fullscreen/恢复） |
| `npm run probe:win` / `probe:sync` / `check` | 20/20、ALL PASS、退出码 0 |

设计与优化说明另见 `design/windows/player-interaction.md`。

---

## 9. 续作三（20:00–20:15）：播放引擎适配层 + libVLC 第二引擎

### 9.1 为什么要拆

此前 `windows-shell/src/player.rs` 把「子窗口宿主 + 指针透传 + 事件/快照契约」与「mpv 子进程 +
JSON IPC」写在一起，加别的引擎只能复制整段。内核 `shell::engine_select` 早已声明
「mpv 主引擎 / libVLC 补长尾协议与老旧容器」，壳侧这次对齐：

- **`windows-shell/src/engine.rs`（新，与引擎无关）**：`choose()` 选路、`EngineCommand` 归一化命令、
  `EngineBackend` trait（`kind` / `command` / `close`）、共享 `Snapshot` + 10Hz 快照泵、路径探测
  （`find_mpv` / `find_libvlc`）；
- **`player.rs`**：mpv 启动收成 `start_mpv()` + `MpvEngine` 实现 trait；`Player` 持有
  `Box<dyn EngineBackend>`；`player_cmd` 先把页面动作归一化成 `EngineCommand` 再下发；
- **`vlc.rs`（新）**：`VlcEngine` 动态加载 `libvlc.dll`（`LoadLibraryExW(LOAD_WITH_ALTERED_SEARCH_PATH)`
  + `GetProcAddress`），`libvlc_media_player_set_hwnd` 嵌进**同一个** `STATIC` 视频子窗口，
  50ms 轮询 getter 写快照，事件（首帧/EOF/错误）同口径发射。

选路（`play_open { engine }` > `FLUXHUB_ENGINE` > `auto`）：

| 请求 | 源 | 结果 |
| --- | --- | --- |
| `auto` | 普通 http/hls/本地 | mpv（不在位回退 libVLC） |
| `auto` | 长尾协议（udp/rtp/rtsp/mms/mmsh）或老容器（avi/wmv/mpg/vob/rmvb/asf/3gp…） | libVLC 在位 → libVLC；否则回退 mpv 并记原因 |
| 显式 `mpv`/`vlc` | 任意 | 只认指定引擎；不在位明确报错，不静默换 |
| `auto` | 主引擎启动失败 | 自动尝试另一个在位引擎一次 |
| `embedded=false` | 请求 `vlc` | 明确报错（外置目前仅 mpv） |

### 9.2 libVLC 3.0.x 实测踩到的 ABI 坑（均已修）

1. `libvlc_track_description_t` 在 VLC 3.0 是 `{ int i_id; char *psz_name; p_next; }`，
   4.x 才是 `psz_name` 在前——按记忆写反导致读野指针直接崩溃（先以 3.0.21 官方头文件核对后修正）；
2. `libvlc_audio_set_mute` 返回 `void`（不是 `int`），按返回值判错会误报「设置静音失败」；
3. 无字幕媒体上 `libvlc_video_set_spu(mp, -1)` 返回 `-1`：关闭轨道按幂等意图成功处理，
   只有选中具体轨道（`id > 0`）失败才报错。

### 9.3 真机验证

**libVLC 全序列**（`FLUXHUB_ENGINE=vlc` + `AUTOPLAY`/`AUTOSEQ`，VLC 3.0.21 便携版放 `tools/vlc/`）：

| 步骤 | 回读 |
| --- | --- |
| 起播 | 首帧 **326ms**（`state=Playing`），`engine=libvlc`，`tracks=[audio:1:true]` |
| 暂停 / `seek 5000` / `seek_rel +1000` | `paused=true pos=1905` → `pos=5000` → `pos=6000` |
| `volume 55` / `mute on` / `mute off` | `vol=55` → `muted=true` → `muted=false` |
| 关音轨 / 关字幕（无字幕） | `tracks=[audio:1:false]`；关字幕 `{"sent":"track"}` 不报错 |
| 全屏开 / 关 | 窗口 `1418x997 → 1920x1080+0,0` → 恢复；视频区随全屏重排 |
| 恢复 → 700ms → 暂停 | `pos 5990 → 6902`；`final paused=true` |
| 拒绝路径 | `unknown player action: nope` / `unknown track kind: video` |

**libVLC 指针透传**（`AUTOPTR`）：滚轮 `vol 55→60→55`；两次单击 `paused true→false`；双击全屏开/关；
**mpv 回归**（默认引擎）：`AUTOSEQ` 全序列与上轮一致（首帧 929ms，`tracks=[video:1:true,audio:1:true]`）。

### 9.4 打包与回归

- libVLC **不随 MSI**：`tools/vlc/`（138 MiB：`libvlc.dll` + `libvlccore.dll` + `plugins/` + `lua/`）
  仅作可选并排部署，MSI 仍为 **55.5 MiB**；
- `verify.ps1`：**17 pass / 0 fail / 1 unsupported / 0 skipped**；
- `windows-shell` 单测 **13/13**（新增 `engine::tests` 5 条：请求解析、长尾判定、auto 选路、
  显式不静默回退）；`npm run check`、`probe:win` 20/20、`probe:sync` ALL PASS；
- 截图（随 VLC 取消已删除）：`docs/windows-player-vlc-2026-12-15.png`、`docs/windows-player-vlc-fullscreen-2026-12-15.png`；
- 设计文档：`design/windows/player-engines.md`（选路、契约、命令映射、ABI 坑、对照表、后续引擎取舍）。

---

## 10. 续作四（20:07–20:25）：桌面/开始菜单快捷方式 + 一键发布（0.6.1 → 0.6.2）

### 10.1 问题

1. 之前只产出了 MSI，本机**从未安装**，桌面与开始菜单都没有 FluxHub 入口；
2. 仓库里的 `scripts/make-desktop-shortcut.py` 用 Edge `--app` 打开
   `file:///F:/download/FluxHub/src-tauri/assets/index.html` —— 既是死路径，又永远指向
   当时那份旧 bundle，改完 UI 不重新跑它就出现「上一次版本」；且它绕过安装包，卸载清不掉；
3. 版本号散落 7 处，前几轮只改代码不升版本，安装项/界面/前端回退文案都可能停在 0.6.0；
4. 重建时若只 `cargo build` 不先 `npm run build`，exe 里嵌的还是上一份前端 bundle。

### 10.2 方案

- **快捷方式交给 MSI 生命周期**：Tauri 2.13 的 WiX 模板本身会创建桌面 + 开始菜单快捷方式
  （`ApplicationDesktopShortcut` / `ApplicationStartMenuShortcut`，目标 `[!Path]`=安装目录
  `fluxhub.exe`）。`release.ps1` 每次先卸载旧版再全新安装，快捷方式必然重建；
  `tauri.conf.json` 增加 `bundle.windows.allowDowngrades: false`（旧 MSI 不能覆盖新版；
  WiX 同时带 `AllowSameVersionUpgrades="yes"`，同版本重装也是升级替换而不是并存）。
- **删除 `scripts/make-desktop-shortcut.py`**，不再用 Edge/固定路径造快捷方式。
- **`windows-shell/release.ps1`（新）**：默认 `-Bump patch`，一条命令完成
  「同步版本 → `npm run check` 重建前端 → `npx tauri build --bundles msi` → 清理旧 MSI →
  卸旧版 + 清残留快捷方式 → `msiexec /i /qn` 安装 → 14 项校验 → `release-report.json`」。
  校验含：卸载项恰好 1 条且版本=新版本、安装 exe 哈希 == MSI 内 exe、MSI 内 exe == 本次构建
  （仅 Tauri 打包标记 `__TAURI_BUNDLE_TYPE_VAR_UNK → _MSI` 3 字节）、`tools/mpv/mpv.exe` 在位、
  桌面/开始菜单快捷方式目标 == 安装 exe、卸载快捷方式 → `msiexec.exe`。快捷方式目标用纯字节解析
  `LinkInfo`，不依赖本机不可靠的 `WScript.Shell` COM。
- **版本单一化**：`vite.config.ts` 用 `define` 从 `package.json` 注入 `__APP_VERSION__`；
  `App.svelte` / `SettingsView.svelte` / `bridge/index.ts` / `bridge/webkit.ts` 的 `'0.6.0'`
  回退全部改为 `__APP_VERSION__`（新增 `src/globals.d.ts` 声明）。
- **`release.ps1` 同步清单**：`windows-shell/tauri.conf.json`、`package.json`、`package-lock.json`、
  根 `Cargo.toml`、`src-tauri/Cargo.toml`、`windows-shell/Cargo.toml`、
  `src/lib/stores/marketModel.ts` 的 `KERNEL_VERSION`；两份 `Cargo.lock` 由 cargo 自动刷新。
- **工具链自适配**：脚本把 `%USERPROFILE%\.cargo\bin` 补进 PATH；无 MSVC 链接器时自动切
  `stable-x86_64-pc-windows-gnu` 并把 `C:\msys64\mingw64\bin` 前置。

### 10.3 真机结果

| 步骤 | 结果 |
| --- | --- |
| 0.6.0 → 0.6.1 首次安装 | 安装成功；桌面 `C:\Users\Public\Desktop\FluxHub.lnk`、开始菜单 `C:\ProgramData\...\Programs\FluxHub\FluxHub.lnk` 均 → `C:\Program Files\FluxHub\fluxhub.exe` |
| 0.6.1 → 0.6.2 `release.ps1` | **14 项校验全 PASS**；卸载 `0.6.1` exit 0、`remaining=0`；卸载项只剩 `FluxHub 0.6.2`；`bundle/msi/` 只剩 `FluxHub_0.6.2_x64_en-US.msi`（55.49 MiB） |
| 安装 exe vs 构建产物 | 安装 exe SHA256 == MSI 内 exe；MSI 内 exe 与构建产物仅差 Tauri bundle 标记 3 字节（`UNK→MSI`），归一并比对通过 |
| 已安装版起播 | `C:\Program Files\FluxHub\fluxhub.exe` + `FLUXHUB_AUTOPLAY=s2d_h264.mp4`：首帧 **837ms**，日志确认用 `C:\Program Files\FluxHub\tools\mpv\mpv.exe`，关窗退出码 0，mpv 残留 0 |
| 版本展示 | 主界面左下角显示 `v0.6.2 / windows-tauri`：`docs/windows-installed-062-home-2026-12-15.png`；播放画面 `docs/windows-installed-062-2026-12-15.png` |
| 回归 | `npm run check`、`probe:win`、`probe:sync` 通过；`release.ps1` 生成 `release-report.json` |

### 10.4 备注

- 卸载快捷方式 `Uninstall FluxHub.lnk` 由 Tauri WiX 模板放在安装目录
  `C:\Program Files\FluxHub\`，开始菜单文件夹下只有应用快捷方式（`FluxHub.lnk`）。
- 之后每次改动只需运行 `windows-shell\release.ps1`（默认升 patch；要升 minor/major 传
  `-Bump minor|major`，固定版本传 `-Version x.y.z`）。


---

## 11. 续作五（20:28–20:45）：果断取消 libVLC，收敛为单引擎 mpv（0.6.2 → 0.6.3）

### 11.1 决定

评估结论：libVLC 对 FluxHub 没有加入的必要——mpv 底层是 FFmpeg，`udp/rtp/rtsp/mms` 与
`avi/wmv/rmvb` 等长尾源本来就能处理；libVLC 便携版约 138 MiB（整包 MSI 的 2.5 倍），
不随包则多数机器上根本不存在、选路永远走回退分支；且 libVLC 是进程内加载，崩溃连带宿主。
用户明确「果断取消 VLC」，因此把壳侧与内核里的 libVLC 代码、选路与资源全部删除。

### 11.2 改动

- **Windows 壳**：
  - 删除 `windows-shell/src/vlc.rs`（476 行）与 `main.rs` 的 `mod vlc;`；
  - `engine.rs` 重写：删除 `EngineKind` / `EngineRequest` / `choose` / `is_long_tail` /
    `find_libvlc` / `probe_engines`；`parse_engine_request` 只接受 `""` / `auto` / `mpv`，
    `vlc` / `libvlc` 明确报错「不支持 vlc：已取消 libVLC 引擎，当前仅支持 mpv」，其它值报
    `unknown player engine`；保留 `EngineCommand` / `EngineBackend`（`kind()` 改为 `name()`）/
    `Snapshot` / `spawn_snapshot_pump` / `find_mpv`；
  - `player.rs`：`Player` 去掉 `engine` 字段，`play_open` 不再有 auto 回退循环，mpv 启动失败
    直接关子窗口并报错；事件/返回值仍带 `engine: "mpv"` 与 `engine_reason`（显式指定/默认引擎）。
- **资源**：删除 `tools/vlc/`（约 138 MiB）与本地 VLC 冒烟缓存（`E:/AI/.cache/*vlc*`）。
- **内核**：`src-tauri/src/shell/engine_select.rs` 去掉 `EngineId::LibVlc`、`ProbeResult`、
  `probe_libvlc`、`long-tail-vlc` feature，所有源 `plan` 统一为 `primary = mpv`；
  `Cargo.toml` 删除 `long-tail-vlc`；`tests/s4_gate.rs` 引擎测试改为「全源走 mpv + 无降级引擎」。
- **文档**：重写 `design/windows/player-engines.md`（单引擎 mpv + 取消理由 + 历史 ABI 记录），
  更新 `design/windows/README.md`、`design/linux/README.md`、`windows-shell/README.md`、根 `README.md`。

### 11.3 验证

| 项 | 结果 |
| --- | --- |
| `windows-shell` 单测 | **10/10**（引擎请求解析 2 条：auto/mpv 通过、vlc 明确拒绝） |
| 内核库单测 | **294/294**（`--no-default-features --lib`，Windows GNU 工具链） |
| `s4_gate` | 引擎 2 条通过；整体 17 passed / 7 failed（均为 tvbox quickjs 仅 Unix 的既有平台限制） |
| 探针 | `probe:win` 20/20、`probe:sync` ALL PASS |
| `release.ps1 -Bump patch` | 0.6.2 → **0.6.3**，**14 项校验全 PASS**；卸载项只剩 `FluxHub 0.6.3`；`bundle/msi/` 只剩 `FluxHub_0.6.3_x64_en-US.msi`（55.46 MiB） |
| 安装版起播 | `C://Program Files\FluxHub\fluxhub.exe` + AUTOPLAY：首帧 **876ms**，`engine=mpv`，用安装目录 `tools/mpv/mpv.exe`，关窗退出码 0，mpv 残留 0 |
| 拒绝路径 | `FLUXHUB_ENGINE=vlc` 启动：boot.log 记录取消提示、mpv 进程数 0、退出码 0 |
| 界面版本 | 主界面左下角 `v0.6.3 / windows-tauri`：`docs/windows-installed-063-home-2026-12-15.png`、播放 `docs/windows-installed-063-2026-12-15.png` |


---

## 12. 续作六（20:45–20:55）：VLC 残留再清理（0.6.3 → 0.6.4）

11 节之后残留的最后几处一并清掉：

- `src-tauri/src/seam/source.rs`：删除 `PlayTarget.engine: Option<String>`（恒为 `None` 的 VLC 兼容字段），
  `s4_sources.rs` 三处构造同步去掉该字段；
- 删除 `docs/windows-player-vlc-2026-12-15.png`、`docs/windows-player-vlc-fullscreen-2026-12-15.png`；
- 删除 `packaging/out/` 下含旧 README 的过期 arm64 包（`fluxhub_0.6.0-1_arm64.deb`、
  `fluxhub-0.6.0-1.aarch64.rpm`、`rpmbuild/RPMS/aarch64/fluxhub-0.0.1-1.aarch64.rpm`），
  `deb-root` / `stage` 里的 README 同步为当前版本；
- `.cache/smoke-vlc-reject.ps1` 改名 `smoke-engine-reject.ps1`（测的是 vlc 被拒路径，保留）；
- 校验：内核库单测 294/294；`s4_gate` 17 pass / 7 fail（既有 quickjs Unix-only）；
  `release.ps1 -Bump patch` 0.6.3 → **0.6.4** 14 项全 PASS；安装版首帧 852ms engine=mpv，
  `FLUXHUB_ENGINE=vlc` rejected_log=True / no_mpv=True / exit=0。


---

## 13. 续作七（20:49–21:07）：界面优化（0.6.4 → 0.6.10，最终合并发布一次）

### 13.1 诊断（基于 0.6.4 真机截图）

1. **默认窗口超高**：1120×760（内高）+ 标题栏 31 = 791 CSS，在 1418×997@125% 屏幕的工作区
   （约 765 CSS）放不下，底部 30–40px 被任务栏盖住——播放页控制条、壳体底栏都被裁掉一截；
2. **时间轴窄窗**：`minmax(420px,1fr) + 278` 队列在平板宽度下把卡片压到 2px/min 下限，
   且 `.rail-wrap` 的 `overflow-x:auto` 让纵向也变 auto，加上队列栏没有 `border-box`，
   底部提示行被滚动条/裁切吃掉；
3. **配色割裂**：ChronoRail 写死一套深色 hex（#0b0f15 / #161f2b / #1a2a3f …），切主题 B/C 后不跟；
4. **导航信息弱**：侧栏只有圆点 + 文字，选中态整块 surface-3 偏重；版本脚注两行占位。

### 13.2 改动

- **窗口**：`windows-shell/tauri.conf.json` 默认 1120×**700**、`center: true`（外框 731 < 765）；
- **壳层 `src/App.svelte`**：侧栏 11 个视图加线性 SVG 图标（`navIcon` snippet，与手机页签同画法），
  选中态改 `surface-2` + accent 竖条并点亮图标；版本/平台脚注收成单行；
- **`ChronoRail.svelte`**：
  - 全部硬编码深色 hex 换成 `theme.css`/`shell.css` 语义令牌，随三主题切换；
  - 容器宽 < 820 时（960 最小窗）轨道与队列改为上下叠（`class:stacked`，`bind:clientWidth`），
    避免横向滚动；
  - 刻度带去掉内联宽度（`width:100%`），队列栏显式 `border-box` + 固定 560 高 + `overflow:hidden`，
    `.rail-wrap` 改 `overflow:hidden`（视口固定 4h，平移靠焦点驱动），去掉被裁的底部脚注行；
  - 卡片 `box-sizing:border-box`，修正底部 2px 溢出。

### 13.3 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | tsc + vite build 通过 |
| `chrono_gate` | **11/11**（几何常量/角标/唤醒门禁未破） |
| `probe:win` / `probe:sync` | 20/20、ALL PASS |
| 最终发布 `release.ps1` | 0.6.9 → **0.6.10**，14 项校验全 PASS；`FluxHub_0.6.10_x64_en-US.msi` 55.46 MiB |
| 安装版截图 | 主页 `docs/windows-ui-0610-home-2026-12-15.png`、播放页 `docs/windows-ui-0610-player-2026-12-15.png`：底栏与控制条完整可见 |
| 播放回归 | `FLUXHUB_AUTOPLAY`：`play_open=True`、`pause_state=True`、退出码 0、mpv 残留 0 |

### 13.4 流程约定（用户要求）

**不再每改一点就升一次版本**：界面/文案这类小步改动先累计并在本地构建（`cargo build --release`
后直接用 `windows-shell/target/release/fluxhub.exe` 截图核对），成批验证通过后再跑一次
`release.ps1` 统一升版本、安装并更新文档。本轮 0.6.5–0.6.9 是迭代期产生的中间版本，
已合并为最终 0.6.10；后续按新约定执行。

---

## 14. 续作八（21:10–21:50）：左栏各功能视图界面统一 + 遥控 OSD 修复（0.6.10 → 0.6.11）

### 14.1 界面统一（左栏十个功能视图）

时间轴之外的十个视图（播放列表、内容场、插件市场、节目单、双语字幕、阅读器、状态记忆、主题、设置、调试壳）
全部按同一套页面语言重写，**只动标记与样式，不动业务逻辑与门禁锁定的常量/字符串**：

- **页头统一**：`vhead`（`S N · EYEBROW` 等宽小标 + 18px 标题 + 一句说明）+ `v-hud`（状态 `v-pill` / 主操作 `v-btn`）；
- **控件统一**（`shell.css` 第 6 节）：`.v-btn`（`primary/ghost/sm/on`）、`.v-select`（`appearance:none` + 自绘箭头）、
  `.v-banner`（`ok/warn/err`）、`.v-pill`（`accent/ok/warn`）；
- **去硬编码色**：各视图里的 hex 全换语义令牌（`--surface-1/2/3`、`--text-1/2`、`--card-border`、`--accent-soft` 等），
  三主题（A 纯黑 / B 柔光 / C 浅色）一致；字号一律走 `--fs-N`；
- **App 侧栏分组**：导航项加 `group`，分「观看 / 管理 / 系统」三组渲染 `.rail-group`；
- **右栏说明**：`WIDE_VIEWS` 扩到十个视图，仅调试壳保留右 40% 说明栏；
- **逐视图要点**：
  - 播放列表：导入卡（拖放区 + 路径 + 主按钮 + 模式单选）收成一张卡，列表加表头与滚动体、空态带图标；
  - 内容场：画布颜色收进 `.field` 作用域变量（不再覆盖全局 `--accent`），无 GPU 回退改语义令牌；
  - 插件市场：搜索/排序上页头，卡片 `auto-fill minmax(260px,1fr)`，分类侧栏改左边框选中条 + 计数 pill，窄屏变横排 chip；
  - 节目单：网格容器圆角边框 + `height: max(320px, calc(100vh - 300px))`，详情移到网格外独立条；
  - 双语字幕：播放框控制条改 `play-dot / bar-track / tc`，字幕轨项显原文+译文两行，审计改两列；
  - 阅读器：三栏响应式（≥1280 250/1fr/330；<1280 200/1fr/260；<1100 两栏；<760 单栏），页头无衬线；
  - 状态记忆 / 主题：卡片网格 `auto-fit minmax(320px,1fr)`，滑块改 `label + 数值 + 满宽 range`；
  - 设置：卡片 12px 圆角、分段按钮 32h、`primary` 由实心 accent 承担、640px 以下堆叠；
  - 调试壳：`vhead` + 工具栏三按钮 + 插件卡片列表 + Bridge 调用记录，删除旧的全局 `button` 样式（曾渗入 `.v-btn`）。

### 14.2 遥控 OSD（用户报「右下方没有 OSD 提示」）

两层原因，都修了：

1. **样式层**：`RemoteOsd.svelte` 的 `.osd` 用了不存在的 `var(--line)` 与 `color-mix()`，边框/底色整条失效，
   看起来像一行裸字压在底栏上；改为实心 `--surface-2` + `--card-border-strong` + 投影，`bottom: 92px` 浮在底栏上方，
   文字用 `--text-1/--text-2` 与 `--fs-12/14/11`；
2. **输入层（Windows 专有）**：`VK_VOLUME_UP/DOWN/MUTE`、`VK_MEDIA_*` 被系统外壳直接吃掉，WebView2 页面收不到
   `keydown`（数字键正常，音量键一条都没有），遥控链路根本没被触发。新增 `windows-shell/src/remote_keys.rs`：
   `WH_KEYBOARD_LL` 低级钩子装在独立线程（带消息循环），**仅本进程是前台窗口时**把媒体键翻成 `AudioVolumeUp` 等
   DOM 键名，经原生事件桥 `topic: "remote:key"` 发给前端；按下与抬起都吞掉（只吞按下时系统音量浮层仍会弹出来盖住 OSD）。
   `src/lib/stores/remote.ts` 收到后仍走同一条 `input_key` 翻译 → 动作落地 → `osd.set()`，翻译表只有宿主一份；
3. **播放页遮挡**：视频是原生 mpv 子窗口，永远盖在 WebView 之上，只有底部控制条（约 78 CSS px）露在 WebView 里。
   `RemoteOsd` 新增 `overPlayer` prop，`App.svelte` 传 `<RemoteOsd overPlayer={!!player} />`，播放页 OSD 收进控制条右侧
   （`right:14px; bottom:6px`），音量键回显不再被画面吞掉。

### 14.3 门禁与验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | tsc + vite build 通过（323.44 kB / gzip 103.11 kB） |
| `probe:win` / `probe:sync` | 20/20、ALL PASS |
| `host_contract_gate` | 18/18（同步断言：Windows 壳必须经 `dispatch_shared` 且显式 `"play_open" => player::play_open`，旧 `dispatch_or_unsupported` 断言已随播放面落地更新） |
| `s3_remote_gate` | 3/3（OSD 断言放宽为 `<RemoteOsd`，允许 `overPlayer` prop） |
| `chrono/market/s6/s7/s8/flux_field/state_memory/theme/shell/s5/s9/s1_core/s3_input/s3_feedback/installer` | 全部通过 |
| `s4_gate` | tvbox 相关用例因 quickjs 仅 Unix 失败（平台既有，非本次改动） |
| 真机截图 | 11 视图逐张核对（`docs/windows-ui-0611-*.png` 选存），侧栏分组、页头、卡片、阅读器三栏均正常 |
| OSD 实测 | 常规视图：音量键 → 右下角 OSD「播放器未开启 / player not running」；播放页：`FLUXHUB_AUTOPLAY=1` + 音量键 → 控制条右侧 OSD「音量 105」，日志 `[remote] "AudioVolumeUp" down → ["volume_up"]` |
| 发布 | `release.ps1 -Bump patch` 0.6.10 → **0.6.11**，14 项校验全 PASS；`FluxHub_0.6.11_x64_en-US.msi` 55.48 MiB |
| 安装版 | `v0.6.11`、桌面/开始菜单快捷方式指向 `C://Program Files\FluxHub\fluxhub.exe`；安装版音量键同样出 OSD（`docs/windows-installed-0611-osd-2026-12-15.png`） |
| 已知边界 | 自动化 `keybd_event` 注入时系统音量浮层仍弹出（shell 层另有通路）；硬件媒体键吞键效果待真键盘复测 |

---

## 15. 续作九（21:40–22:05）：播放页统一到新界面语言 + 默认窗高修正（0.6.11 → 0.6.12）

### 15.1 播放页（`PlayerView.svelte`，此前唯一没统一的视图）

- **页头**改为与 `vhead` 同构：返回按钮（线性 chevron）+ `S2 · PLAYER` 等宽小标 + 15/600 标题；
  状态从自绘 `.chip` 换成全局 pill（贡献方 `core.mpv` / `硬解 d3d11va` / `丢帧` / `出画`
  用 `ok`，未出画用 `warn`）；全屏改成 `v-btn ghost sm` 带图标；
- **全部字符图标换内联 SVG**：新增 `UiIcon.svelte`（24 网格 / 1.8 描边 / currentColor：
  `back / close / fullscreen / fullscreen-exit / volume / volume-mute / mic`）。原先的
  ✕ ⤢ ⤡ 🔊 🔇 🎙 与回落播放键的 ▶ ⏸ 都依赖宿主字体，WebKitGTK 上出现过豆腐块；
- **控制条**：去掉与页头重复的全屏按钮；时间 `tabular-nums`；进度条滑块 hover 放大 1.2；
  静音键换喇叭 SVG；手机端 `.pinfo` 徽标改用 `v-pill`（原 `.chip` 样式已删除，避免悬空类名）；
  错误/告警条改用 `v-banner err/warn`；
- 控制条动作仍来自 `control_action` 插槽（主键 accent、其余 ghost、无列表上下文的上一集/下一集置灰）。
- 手机断点（≤767）同步：隐藏 eyebrow/pill、返回键 44、全屏 40、字号收为 14。

### 15.2 默认窗口高度 760 → 700（真 bug）

`tauri.conf.json` 早先已改为 1120×700 + 居中，但 `windows-shell/src/main.rs` 的 `setup`
里仍 `window.set_size(LogicalSize::new(1120.0, 760.0))` 把配置覆盖掉——外框 791 CSS 放不进
125% 屏工作区（约 765 CSS），**播放页控制条和壳体底栏都被任务栏盖掉一截**（见 0.6.10/0.6.11
的 `player` 截图）。现改为 700，并同步 `windows-shell/verify.ps1` 的几何断言
（`client area 1120x700 (logical)`，120 DPI 下实测 `1400x875px`）。

### 15.3 浅色主题 C 核对

逐视图截图核对（时间轴 / 播放列表 / 内容场 / 插件市场 / 节目单 / 双语字幕 / 阅读器 /
状态记忆 / 主题 / 设置 / 调试壳）：语义令牌在浅色下全部可读，卡片/边框/进度条/滑块正常；
内容场画布与阅读器「夜间」底色是视图自己的深色工作面（设计如此，不随主题反白）。

### 15.4 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（325.25 kB / gzip 103.69 kB） |
| `verify.ps1 -SkipBundle` | 16 pass / 0 fail / 1 unsupported / 1 skipped；几何 `1400x875px at dpi 120`（= 1120×700） |
| 门禁 | `chrono_gate` 11、`host_contract_gate` 18、`s1_core_gate` 22、`s3_remote_gate` 3、`shell_gate` 3、`theme_gate` 9 全通过 |
| 播放页截图 | `docs/windows-ui-0612-player-2026-12-15.png`（深色）、`docs/windows-ui-0612-player-light-2026-12-15.png`（浅色）：控制条完整可见，不再被任务栏遮挡 |
| 浅色主题截图 | `docs/windows-ui-0612-light-{chrono,market,settings}-2026-12-15.png` |
| OSD 回归 | 播放页音量键日志 `[remote] "AudioVolumeUp" down → ["volume_up"]`；OSD 位置仍为控制条右侧（全屏按钮移入页头后不再重叠） |
| 发布 | `release.ps1 -Bump patch` 0.6.11 → **0.6.12**，14 项校验全 PASS；`FluxHub_0.6.12_x64_en-US.msi` 55.47 MiB |
| 安装版 | `v0.6.12`；`docs/windows-installed-0612-home-2026-12-15.png`（侧栏分组 + 底栏完整）、`docs/windows-installed-0612-player-2026-12-15.png`（新播放页，控制条不再被任务栏遮挡） |

---

## 16. 续作十（22:05–22:25）：「观看」三模块设计与优化（0.6.12 → 0.6.13）

### 16.1 时间轴（`ChronoRail.svelte`）

- **真 bug 修复：轨道整体右移 90px、卡片与刻度错位约 44 分钟**。`.track-lane` 是 flex 子项
  （已排在 90px 标签列之后），却写了 `position: relative; left: 90px` —— 相对偏移又推一次，
  导致轨道起点被推到 192px、右侧约 44 分钟被 `.tracks { overflow:hidden }` 裁掉，卡片相对
  刻度线整体错位（像素实测：21:00 卡片左缘 693px，刻度线在 565px）。改为绝对定位
  `position:absolute; top:0; right:0; left:{LABEL_W}px`，并给 `.track-label` 补
  `box-sizing: border-box`（否则 padding-left 把列宽撑成 102，刻度/轨道/卡片各差 12px）。
  修复后卡片左缘与 21:00 刻度线逐像素对齐，23:48 结束的卡完整收在轨内。
- **页头统一**：`vhead`（`S11 · CHRONO RAIL` + 18px 标题 + 说明）+ `v-hud`（`现在 HH:MM`
  accent pill、`焦点 轨 HH:MM` pill）+ `v-btn sm` 加入意图队列；`notice` / 意图提示改 `v-banner`。
- **一屏放得下**：轨区高度改 `--rail-h: clamp(468px, calc(100vh - 240px), 560px)`，
  `.tracks` 与 `.intent` 共用（468 = 刻度 38 + 3×116 + 82 的几何下限）；700 高窗口下
  四轨完整、底部图例与快捷键提示首次拿到首屏内（旧版写死 560 + 560，图例被挤出屏）。
- **卡片**：播放中卡的进度条不再写死 40%，按 `now` 真实推进（`progressPct`）；hover 描边/淡卡提亮。
- **刻度**：只渲染完整落在轨内的整点刻度（`x + TICK_INSET + 38 <= trackW`），去掉右缘被裁的
  半截「00」。
- **意图队列**：标题加计数 pill、条件改 chip（`--chip-bg`）、行 hover、底部操作提示；
  图例右侧加键盘提示（←→↑↓ / Enter / I）。

### 16.2 内容场（`FluxField.svelte`）

- **来源角标不被裁**：`.node` 去掉 `overflow: hidden`（`src-tag` 骑在卡片上边框 `top:-9px`，
  旧版把它削掉一半）；折叠节点不再渲染空角标。
- **画布/图例一屏**：画布 `height: clamp(240px, calc(100vh - 294px), 680px)`
  （旧版 `100vh - 232` 在 712 视口下溢出 ~40px，图例被压在折页外）；窄窗下限 240 生效。
- `.node:hover` accent 描边；`main.wide` 底部留白 24 → 16（时间轴/内容场/播放列表共用）。

### 16.3 播放列表（`PlaylistImport.svelte`）

- **整页定高一屏、单层滚动**：`.playlist` 高 `calc(100vh - 168px)`（去掉顶栏 56、底栏 76、
  main 上下 36），`.list` 吃剩余高度且 `min-height: 140px`，`.list-body` 只在内部滚动；
  旧版固定 400 导致「整页滚 + 列表滚」两层滚动条打架。
- **加载态导入卡收紧凑**：有列表时藏掉拖放说明、模式说明与「最近」chips，只留路径行 +
  分段控件；无源态则占满一屏（空态卡 `flex:1` 垂直居中）。
- **分段控件**：内置/外置两种形态收进 `.seg` 分段框（与内容场焦点导航同套语言）。
- **信息去重**：删除独立 meta 行，条数 / 分组数 / 编码 / 截断 / 预览态全部进 `v-hud` pill；
  「清空列表」ghost 按钮回到无源态；搜索框 `flex: 1 1 200px; max-width: 320px`。

### 16.4 验证

| 项 | 结果 |
| --- | --- |
| 像素核对 | 时间轴卡片左缘 557px ↔ 21:00 刻度线 557px（修复前 693 vs 565）；23:48 卡右缘 984px < 轨右缘 1028px |
| 门禁 | `chrono_gate` 11、`flux_field_gate` 13、`host_contract_gate` 18、`s3_remote_gate` 3、`shell_gate` 3、`theme_gate` 9 全通过 |
| `probe:win` / `probe:sync` | 20/20、ALL PASS |
| 截图（深色） | `docs/windows-ui-0613-chrono-2026-12-15.png`、`-playlist-empty-`、`-playlist-data-`（示例 m3u 10 条 4 分组）、`-flux-` |
| 截图（浅色 C） | `docs/windows-ui-0613-light-{chrono,playlist,flux}-2026-12-15.png`：令牌可读，内容场画布保持深色工作面 |
| 窄窗 960×600 | 三模块无横向溢出；内容场图例完整；时间轴 4 轨在 600 高窗口内可滚动查看 |
| 发布 | `release.ps1 -Bump patch` 0.6.12 → **0.6.13**，14 项校验全 PASS；`FluxHub_0.6.13_x64_en-US.msi` 55.47 MiB |
| 安装版 | `v0.6.13`；`docs/windows-installed-0613-chrono-2026-12-15.png`（时间轴对齐修复 + 新页头/队列）、`docs/windows-installed-0613-flux-2026-12-15.png`（角标完整、图例入屏） |

---

## 17. 续作十一（22:25–22:45）：观看三模块功能联动（0.6.13 → 0.6.14）

### 17.1 共享意图队列（时间轴 ↔ 内容场）

- 新增 `src/lib/stores/intentQueue.ts`：`writable<IntentRow[]>`，落 `localStorage['fluxhub.intent.queue']`，
  上限 20 条；`pushIntent(input)` 新意图**插到队首**并持久化，`removeIntent(id)`、`clearIntents()`。
  时间轴与内容场读写同一个 store，不再各留一份演示数据。
- **时间轴**（`ChronoRail.svelte`）：删掉 `demoIntents` 常量与 `intentShown` 状态，队列直接渲染 `$intents`。
  - 新工具条 `.v-toolbar`：`‹ 前 4h` / `回到现在` / `后 4h ›`（±4h 夹在当日 00:00–24:00，同步平移焦点）、
    `＋ 加入意图队列 (I)`、右侧 `.hint` 显示当前视口范围（如 `视口 20:37–00:37`）；
  - 键盘 `T` = 回到现在（重设 `dayStart/viewStart/focus`）；点轨道空白（`onLaneClick`）把焦点落到该时刻；
  - 页头 `v-hud` 增加焦点卡标题 pill（`.v-pill.clip`，空时显示「—」）；
  - 意图行改为可点条目：`<button class="i-main">`（点击 `jumpToIntent`：15min 对齐并把该时刻居中到视口，
    必要时钳制在当日范围）+ `<button class="i-del">×</button>`（移除）；首行 `.intent-row.first` 加 accent 条；
    空态 `.intent-empty`「队列为空」；底部提示改为「点击行定位到该时刻 · × 移除 · I 或长按 OK 插到队首」。
- **内容场**（`FluxField.svelte`）：主卡与详情卡上的 `加入队列` 统一走
  `pushIntent({ time_ms: Date.now(), action: '稍后看：' + title, condition: '内容场 · ' + source })`，
  notice 明确指向「时间轴右栏可见」。

### 17.2 内容场：选中 / 详情 / 分页

- **焦点锚点按半径档取**：`focusAnchor` 由「取扇区第一个节点」改为在扇区内取 `radius` 最接近
  `RADII[focus.radius_index]` 的节点——旧版 ↑↓ 改半径档时焦点环纹丝不动，没有反馈。
- **节点可选**：新增 `selectedId`；`detailNode = 选中节点 ?? focusAnchor`；详情卡锚在该节点（`ax/ay`），
  不再永远贴着焦点。
- `selectNode(n)`：折叠卡 → `turnPage(1)`；普通卡 → 反推 `radius_index`、聚焦、置 `selectedId`、
  打开详情（仅 `profile.polarFocus`），notice 显示 `选中「…」· S x.xx · r###`；
  `move()` 换扇区后若本页无节点给 `S# 扇区本页无节点（可翻页或换扇区）` 并清选中；Enter 清 `selectedId`。
- **详情卡补元信息**：新增 `<dl class="d-meta">` 2×2 网格——来源 / 相似度 / 半径档 / 时长（`duration_min`）。
- **详情卡被画布裁切**：`.canvas { overflow: hidden }`，`detailTop` 之前按 212 估高，实际卡高约 240，
  底边把「播放 / 详情 / 加入队列」动作行削掉。改 `DETAIL_EST_H = 280` 并把 `top` 夹在
  `[8 - ext.hy, ext.hy - 280]` 与 `ay - 80` 之间；实测详情卡完整可见（含动作行）。
- **分页**：`‹ 上一页` + `.dots` 点阵（当前页加宽成 14px 胶囊）+ `下一页 ›` 收进 `.pager` 分段框；
  单页时按钮 `disabled` 且点击提示「只有 1 页（N 卡/页）」；档 2 列表卡片改 `<button class="list-card">`
  可点选中，焦点卡同步 `focusAnchor`。提示文案改为「方向键导航 · Enter 详情 · 点节点看详情 · PgUp / PgDn 翻页」。

### 17.3 播放列表（`PlaylistImport.svelte`）

- **双击播放**：行加 `ondblclick`；`.item.last` 标出上次播放行（inset accent 条 + 标题后「上次」小标），
  主按钮文案按状态切「起播… / 重播 / 播放」。
- **起播写入播放队列**：新增 `src/lib/stores/playQueue.ts`（`PlayQueue{items, index}`，不落盘，
  `setPlayQueue / clearPlayQueue / peekQueueStep / stepQueueIndex`）；内置形态起播时把当前可见列表与位置
  写入队列，notice 带「队列 3 / 3」；外置形态 `clearPlayQueue()`；重新导入 / 清空列表同时清 `lastPlayed` 与队列。
- **搜索**：有查询词时出现清除按钮 `.qclear`，右侧 `.qcount` 显示 `命中/总数`。
- **渲染上限**：`RENDER_CAP = 200`，超出只给一行 `.more`「还有 N 条，请缩小搜索范围」，
  避免几千条列表一次性建 DOM。

### 17.4 播放页上一集/下一集 + Windows 壳

- `PlayerView.svelte`：`media_prev / media_next` 走 `step(±1)` 读播放队列；
  `unavailableReason(item)` 给出「暂无播放列表上下文 / 已在队列首 / 已在队列尾」并写进按钮 `title`；
  切集成功 `stepQueueIndex(dir)`、清 ended/error、重置进度；失败 `error = '切集失败：…'`（不假装成功）；
  `v-hud` 加「队列 i/n」pill；订阅 `player:track` 同步标题。
- `App.svelte`：`closePlayer` / `player:closed` 清队列；新增 `player:track` 事件——有 `player` 时更新
  `title/url` 并 `setPlayerContext`，否则 `openPlayer`。
- `windows-shell`：`EngineCommand::Load(String)` → mpv `["loadfile", url, "replace"]`；
  `player.rs` 的 `command()` 增 `"load"` 分支（校验 `is_playable_source`、更新 `title/url`、
  打日志 `[player] 切集 → …`、`emit(app, "player:track", …)`）。
- **真 bug：播放列表点「播放」报「创建视频子窗口超时」**。`host_command` 是同步 Tauri 命令，在 UI 线程执行；
  `play_open` → `VideoHost::spawn` 创建视频子窗口需要主线程抽消息，UI 线程自己堵在命令里 → 死锁到 3s 超时。
  `FLUXHUB_AUTOPLAY` 走后台线程所以此前没暴露。改为 `#[tauri::command(async)]`（在后台线程跑）后
  实测日志 `[player] 切集 → 测试片 B` / `测试片 A`，控制条上一集/下一集正常。

### 17.5 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 342.7 kB，无 a11y 警告） |
| 门禁 | `chrono_gate` 11、`flux_field_gate` 13、`host_contract_gate` 18、`s3_remote_gate` 3、`shell_gate` 3、`theme_gate` 9 全通过 |
| `probe:win` / `probe:sync` | 20/20、ALL PASS |
| 内容场 → 时间轴联动 | 主卡「加入队列」→ notice「已加入意图队列：「晚间新闻·直播」」；切到时间轴队列 9 条，首行「22:35 稍后看：晚间新闻·直播 / 内容场 · 当前内容」（`docs/windows-ui-0614-flux-queued-2026-12-15.png`、`-chrono-queue-`） |
| 内容场详情 | `docs/windows-ui-0614-flux-detail-2026-12-15.png`：详情卡含 来源/相似度/半径档/时长 2×2 网格，底部三动作完整不被裁 |
| 播放列表 / 播放页 | `docs/windows-ui-0614-playlist-data-2026-12-15.png`（3 条本地 m3u，上次播放行 + 计数）、`docs/windows-ui-0614-player-next-2026-12-15.png`（下一集切到「测试片 B」，队列 pill 2/3） |
| 截图（浅色 C） | `docs/windows-ui-0614-light-{chrono,flux,playlist}-2026-12-15.png`：工具条、队列行、pager、点阵、空态均按语义令牌可读；内容场画布保持深色工作面 |
| 发布 | `release.ps1 -Bump patch` 0.6.13 → **0.6.14**，14 项校验全 PASS；`FluxHub_0.6.14_x64_en-US.msi` 55.48 MiB |
| 安装版 | `v0.6.14`；`docs/windows-installed-0614-chrono-2026-12-15.png`（新工具条 + 共享队列首行）、`docs/windows-installed-0614-flux-2026-12-15.png`（pager 点阵 + 焦点 pill） |

## 18. 续作十二（22:50–23:40）：左栏「管理」四模块界面 + 功能加强（0.6.14 → 0.6.15 → 0.6.16）

范围：插件市场 `MarketView.svelte`、节目单 `EpgGrid.svelte`、双语字幕 `SubtitleDemo.svelte`（+ 新增 `stores/subtitleDemo.ts`）、
阅读器 `ReaderDemo.svelte`。每条功能都跑到 release 壳 / 安装版里点过、截过图（见 18.5）。

### 18.1 插件市场：宿主注册表为真值 + 筛选/权限/确认

- **真值来源**：`onMount` 首次进页 `scanPlugins()`（store 空时）+ `loadPluginConfigs()`；派生 `hostMap`、
  `installedIds`（演示 + 宿主并集）、`hostOn`、`updateCount`。`verOf(e)` 宿主版本优先、否则演示兜底；
  `switchOn(e)` 宿主取 `enabled`、非宿主取 `demoEnabled`。
- **开关写宿主**：`toggle(e)` 对宿主插件 await `setPluginEnabled(id, !enabled)`，随后读 `pluginError` /
  `pluginStateStorage` / 重新取 `pluginStore` 里的条目，toast 写「`「名」已启用/停用（宿主注册表）· 已落盘 / 临时库`」；
  `playDriver && enabled` 拒停并提示去设置页；非宿主条目才改 `demoEnabled`（title 写明「演示开关」）。
- **HUD / 工具条**：`本机 13 · 启用 13` pill（title 指向 `plugin_scan_all`）；搜索框有词时出现 × 清除；
  筛选从原原生 `<select>` 改 `.seg` 分段（全部 / 仅已装 / 仅可更新 N）——弹层难自动化也更顺手；排序 select 保留；
  `$pluginError` 非空出红色 banner。
- **卡片信息**：名字旁 `本机` 标（宿主已装载）；ver 行在宿主版本 ≠ 索引版本时追加 `· 本机 vX`；开关仅在有已装版本时显示
  （`role="switch"` + `aria-checked`）；tags 里 `已存配置 N B`（`$pluginConfigs`）；权限从静态文字改按钮 `N 项权限 ▾`，
  点开 `.perm-list`：逐项 `<code>网络/…</code>`、`DANGEROUS_PERMISSIONS` 项标 `危险`（`.perm.hot` 红色）、
  末行 `sha256 前 12 位… · KB · 需内核 ≥ min_kernel`；未签名卡片顶部保留 `danger-bar`。
- **安装前二次确认**：`act(e)` 对 `risk(e).needsConfirm`（未签名 / 含危险权限）不直接装，置 `pending` 出 `.confirm` 条
  （`role="alertdialog"`）：「安装「社区主题包 v0.3.2」需要确认 / 未签名包（无法验证发布者）· 含 1 项危险权限（system）；
  安装后默认禁用，启用前可先看权限明细。」+ 取消 / 确认安装（`.primary.danger` 琥珀色）；确认后 `install(e)` 提示
  「已排入安装（演示：真实壳走 .fxp 九步安装，默认禁用）」并把卡片切到 `已装 · vX` + 开关 + 配置按钮。
- **布局**：`.market { height: calc(100vh - 176px) }` 整页定高，`.body { flex:1; min-height:0; align-items:stretch }`，
  `.side` / `.grid` 各自内滚（页头 / 分类 / 提示条不再被滚出屏）。
  - **真机 bug**：定高后卡片行被压扁成 ~48px、内容被 `overflow:hidden` 切掉（m9 之后的新构建 k1-base 截图可见）。
    用无头 Edge 加载组件编译后的 CSS 复现，确认是「定高滚动容器 + `align-content:start` 的 auto 行」被压缩，
    加 `grid-auto-rows: max-content` 后恢复；复现页 `E:\AI\.cache\mkt-test.html` / `mkt-test2.html`。
- 空筛选结果 `.no-hit`「没有匹配的插件：清掉搜索词或把筛选切回『全部』」；`＋ 从文件安装 .fxp` 虚线卡保留。

### 18.2 节目单：频道筛选 + 回到现在 + 当前节目 + 上/下一节目

- **频道筛选**：`channelQuery` + `shownChannels`（按 `name`/`id` 小写包含），`first/last/visible/gridHeight/now-line 高度`
  全部改基于 `shownChannels`；标题计数 `{shown}/{total} 频道`；`.v-toolbar.epg-bar` 内 `.search-box`（`input.ch-search` + × 清除）
  + `.hint`「点频道名跳到该频道正在播的节目 · ← → 换节目 · Esc 收起详情」；筛出 0 条给 `.empty` + 清除筛选按钮。
- **回到现在** `jumpNow()`：不在今天先 `loadEpgDay(today)`；rAF 里横轴滚到 `nowX - 160`、纵轴落到首个有当前节目的行、
  选中该节目并 notice「已定位到现在：北京卫视 ·「晚间新闻」」；`onMount` 载入后与 `loadSample()` 后自动调用；
  v-hud 日期导航加「回到现在」按钮。
- **频道列改按钮**：`.channel` 纵向排 `.ch-name` + `.ch-now`（当前节目名 · 起止时间），点击 `selectCurrentOf(ch)`
  选中该频道当前节目并滚到可见；无当前节目给 notice。
- **详情条扩展**：时长 / 频道名；`progressPct` 给出正在播的 0–100 与剩余分钟 → `.d-progress`（进度条 + `em`
  「正在播 · 已播 53% · 还剩 56 分钟」）；`nextOf` → 「接下来 22:00「晚间新闻」· 120 分钟」，本频道无后续且不跨零点 →
  「本频道当天节目到此结束」；`.detail-acts` 三按钮「‹ 上一节目 / 下一节目 › / 播放 / 回看」。
  - **修 bug**：`.d-progress` 原先 `position:absolute` 压字，和「接下来…」「跨零点续播」行重叠（e3-now 截图可见），
    改 `.d-progress { display:grid; gap:4px }` 流式 + `.detail:has(.d-progress){ align-items:flex-start }`。
- **换节目与键盘**：`stepProgramme(±1)` 同频道上一/下一个（`listOf` 按 `start_ms` 定位），边界 notice
  「已是本频道当天第一个/最后一个节目」；`<svelte:window onkeydown={onKey}>` ←/→ 换、Esc 收起详情，
  `input/textarea/select` 里不抢键；`scrollToProgramme(p, center)` 横纵向都滚到可见。
- **高度**：`.sidebar` / `.grid-scroll` 改 `max(260px, calc(100vh - 424px))`（留出工具栏与详情条），
  窄屏补 `@media (max-width: 860px)` / 760px 规则。

### 18.3 双语字幕：三格式示例 + 导入面板 + 模拟播放

- 新增 `src/lib/stores/subtitleDemo.ts`：`SubFormat = 'srt'|'vtt'|'ass'`；`SUBTITLE_SAMPLES` 三份：
  SRT 4 句（hello / world / play / mystery phrase）；WebVTT 5 句（带 `WEBVTT` 头、`NOTE`、cue id、`00:00:01.000 --> 00:00:03.000`）；
  ASS 4 句（`[Events]` + `Dialogue: 0,0:00:01.00,0:00:03.00,...`）；`FORMAT_FILENAME` 把格式映射成
  `import.srt / import.vtt / import.ass` 供 `subtitle_query` 按后缀选解析器。
- 组件删内嵌 `DEMO_SRT`，统一 `load(text, filename, label)` → `subtitle_query` → 写 `cues / pill / chain / degraded /
  originalOnly / selected=0 / playMs=0 / playing=false / sourceName / sourceLabel / notice`。
- **导入面板**（`showImport`）：格式分段（`{#each FORMATS as f}` SRT/VTT/ASS）、`选择本地文件…`（隐藏
  `input[type=file][accept=".srt,.vtt,.ass"]`，`f.text()` + 用真实文件名）、三示例按钮、`textarea` 粘贴框、
  `解析并翻译` / `取消`；空文本提交 `error = '请先粘贴字幕文本，或选择示例 / 本地文件'`（红色 banner）。
- **模拟播放**：`playing / playMs`，`$effect` 在播放时 `setInterval 100ms` 推进并按当前句更新 `selected`（到底停）；
  `togglePlay()`（空格）、`seek(i)`（点字幕行）、进度条点击按 `clientX` 换算 `playMs`、`step(±1)`（←/→）、Esc 关导入面板；
  `fmtPrecise` 给 `mm:ss.d`；v-hud 增「▶ 播放 / ⏸ 暂停」按钮与 `{cues} 条字幕 · {sourceName}` pill。
- **界面**：画面 pill 用当前播放句；控制条 `.play-dot` + `.bar-track`（`i` 进度）+ `.tc {当前} / {总长}`；
  字幕轨每句加 `.dur`（`(end-start)/1000 s`）、`class:playing` 高亮正在播句、点击即 seek；audit 加
  「播放头 {mm:ss.d} · 第 i / n 句」。

### 18.4 阅读器：字号持久化 + 章节切换 + 真实进度 + 定高

- **字号**：`fontScale = $derived($settings.reader.fontScale)`；`stepFont(±0.1)` 夹 0.8–1.6、四舍五入两位后
  `setSettings({ reader: { fontScale } })`；v-hud 加 `.font-scale`（`A−` / `1.20×` / `A+`，边界 disabled）；
  `<article class="content" style:--rfs={fontScale}>`，章节标题/小标题/正文的字号全改 `calc(var(--fs-*) * var(--rfs, 1))`。
- **章节切换**：`goChapter(±1)` 越界写 `error = '已经是第一章' / '已经是最后一章'`；`openChapter(id, comic, reveal)`
  带上 `offsets[id] ?? 0` 发 `book_chapter`，成功后记 `progress` 与 `offset` 并 rAF `scrollIntoView`；
  底栏加「‹ 上一章 / 下一章 ›」（`.navch`，`busy` 或到边界 disabled）；键盘 ←/PageUp 上一章、→/PageDown 下一章（输入控件不抢键）。
- **进度真实计算**：`chapterIndex`、`chapterChars`（blocks 字数）、`blockText`、`bookPct = ((i + 分章占比)/total)*100`、
  `chapterPct`；`.progress-track`（`role="progressbar"` + `aria-valuenow`）宽度 = `bookPct`；`input.scrub[type=range]`
  `min=0 max=chapterChars`，`scrub(v)` 设 `offset` 并写入 `offsets[chapterId]`；`.pos` 显示
  「第二章 · 炉边 · 全书 50% · 本章 0% · 偏移 0 / 56 字」。`.rnd` 加 `max-width:170px; text-overflow:ellipsis` 防长渲染器 id 挤掉按钮。
- **定高（0.6.16 修复）**：0.6.15 安装版截图发现字号 1.20× 时正文卡片变高，底栏被顶出首屏（要滚到底才看见上一章/进度/下一章）。
  `.reader` 改 `display:flex; flex-direction:column; height: calc(100vh - 180px)`；`.layout { flex:1; min-height:0; align-items:stretch }`；
  `.catalog/.side/.content { overflow:auto; min-height:0 }`；`.bottom { flex:none }`；`@media (max-width:1100px)` 下
  `.reader{height:auto}`、`.layout{flex:none}`、三栏 `overflow:visible`、正文 `min-height:380px`（窄窗回归页面滚）。

### 18.5 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 365.16 kB / gzip 115.65 kB，无警告） |
| 门禁 | `market_gate` 12、`s6_gate` 6、`s7_gate` 15、`s8_gate` 12、`host_contract_gate` 18、`theme_gate` 9、`shell_gate` 3 全通过 |
| `probe:win` / `probe:sync` | 20/20、ALL PASS |
| 市场 · 宿主开关 | 点「双语翻译」开关 → banner「『双语翻译』已停用（宿主注册表）· 已落盘」、pill `启用 12`、开关变灰、卡片失 accent；再点 → 「已启用（宿主注册表）· 已落盘」、`启用 13`（`docs/windows-ui-0615-market-toggle-2026-12-15.png`、`-market-`） |
| 市场 · 权限明细 | 点 `2 项权限 ▾` 展开 `network / local_config` + `sha256 aaaaaaaa… · 20 KB · 需内核 ≥ 0.6.0`（`-market-perm-`） |
| 市场 · 二次确认 | 滚到底点「社区主题包」安装 → 确认条「未签名包（无法验证发布者）· 含 1 项危险权限（system）」；取消 → 卡片仍「安装」；再点 → 确认安装 → banner「已排入安装…」、卡片变开关 + 配置 + `已装 · v0.3.2`（`-market-confirm-`、`-market-installed-`） |
| 市场 · 定高滚动 | 滚到底卡片保持整高、页头/分类/侧栏说明不动、网格自带滚动条（`-market-`；修复前 k1-base 卡片压扁） |
| 节目单 · 回到现在 / 当前节目 | 进页与点「回到现在」→ banner「已定位到现在：北京卫视 ·「晚间新闻」」、now 线在视口内、详情条「正在播 · 已播 53% · 还剩 56 分钟」单行不重叠（`-epg-now-`、`-epg-next-`） |
| 节目单 · 上一/下一节目 + 键盘 | 点「‹ 上一节目」→ 详情「纪录片 20:00–22:00 · 120 分钟 · 北京卫视 / 接下来 22:00「晚间新闻」· 120 分钟」（`-epg-prev-`）；点「下一节目 ›」回到晚间新闻并显示「本频道当天节目到此结束」；键盘 ← 同样从晚间新闻退回纪录片；Esc 收起详情条（e6-keyleft / e6-esc） |
| 节目单 · 频道筛选 | 搜索框输入 `cctv` → 标题 `2/3 频道`、列表只剩 CCTV-1 综合 / CCTV-5 体育、底部「筛出 2」（`-epg-filter-`） |
| 字幕 · 模拟播放 | 点播放 → pill 变 ⏸、进度条推进、画面 pill 与右侧字幕轨高亮随当前句切换（s2-playing1 → s2-playing2 从 hello 到 play）；空格播放 / 再按暂停；→ 跳第 2 句 world `00:03.0`、← 回第 1 句（`-subtitle-play-`、s4-pause/right/left） |
| 字幕 · 导入 | 展开面板含 SRT/VTT/ASS 分段 + 选择本地文件 + 三示例 + 粘贴框；切 VTT / ASS 示例后字幕轨分别为 `WEBVTT` 5 句 / `[Events]` 4 句；空提交红条报错；Esc 关面板（`-subtitle-import-`、`-subtitle-vtt-`、s3-ass / s3-empty-err / s4-panel / s4-esc） |
| 阅读器 · 字号持久化 | A+ 两次 → `1.20×`，重启壳后仍 `1.20×`（r2-big 与 r3-persist 同字号不同次进程） |
| 阅读器 · 章节 + 键盘 + 滑块 | 点「下一章 ›」→ 第二章 · 炉边、全书 50%；键盘 ← 回第一章；点滑块改偏移（`-reader-next-`、`-reader-scrub-`、r4-key-prev） |
| 阅读器 · 定高 | 0.6.16 安装版 `1.20×` 字下三栏各自内滚、底栏「‹ 上一章 / 进度条 + 滑块 / com.acme.renderer.epub-rich / 下一章 ›」整条在首屏（`-reader-`、`windows-installed-0616-reader-2026-12-15.png`） |
| 发布 | `release.ps1 -Bump patch` x2：0.6.14 → **0.6.15**（14 项校验 PASS，`FluxHub_0.6.15_x64_en-US.msi` 55.49 MiB）→ 阅读器定高修复 → **0.6.16**（14 项校验 PASS，`FluxHub_0.6.16_x64_en-US.msi` 55.49 MiB，卸载项只剩 `FluxHub 0.6.16`） |
| 安装版 | `docs/windows-installed-0616-{market,epg,subtitle,reader}-2026-12-15.png`：左下 `v0.6.16 / windows-tauri`，四模块新界面与功能均在 |


## 19. 续作十三（22:30–23:45）：左栏「系统」四模块界面 + 功能加强（0.6.16 → 0.6.17）

范围：状态记忆 `StateMemoryDemo.svelte`、主题 `ThemeDemo.svelte`、设置 `SettingsView.svelte`、
调试壳 `App.svelte` 内联 `<section class="debug">`。每条功能都在 release 壳里点过 / 按键过、截过图（见 19.5）。

### 19.1 状态记忆：五域补齐 + 快照脏标记 + 10 轮还原体检

- **真持久化**：快照写 `fluxhub.state.snapshot.v1`，写入时刻另存 `fluxhub.state.snapshot.v1.at`；新增
  `readRaw() / readAt() / normalize(parsed)`（逐域 `restoreDomain`）并让 `load()` 统一走 `normalize`，
  坏 JSON / 缺域不再把整份快照读成空。
- **脏标记**：`saved`（上次写入的 JSON 串）与 `snap` 对比 → `dirty = JSON.stringify(snap) !== saved`；
  v-hud 增两枚 pill：「有快照 · HH:MM:SS / 无快照」「有未写入改动 / 已与快照一致 / 默认值」；
  动作条 note 在 dirty 时提示「当前有未写入改动：写入后刷新才算真持久化。」。
- **第五域「侧栏开合」**：卡片 `state.sidebar/open` 两个复选（侧栏展开 / 面板允许），派生
  `sidebarOpen = restoreSidebar(snap.Sidebar, panelEnabled)`、`sidebarForced`；结果行给 `开/收` +
  「面板被禁，强制收起并焦点落播放键」/「保持用户选择」。
- **体检卡**：`runStability()` 对 `ALL_DOMAINS` 逐域 `restoreIsStable(domain, JSON.stringify(snap[domain]), 10)`，
  `.check-list` 每域（`DOMAIN_META[key].ns`）显示「10 轮偏差 0 · 稳定」（有漂移标红 `.bad`），
  空态有说明；note「10 轮还原校验：5 域全部偏差 0（首轮兜底收敛后恒定）」。
- **动作条**：写入快照 `<kbd>S</kbd>`（primary）/ 还原快照 `<kbd>L</kbd>` / 模拟重启（刷新）/ 清除快照 `<kbd>Del</kbd>` /
  10 轮还原体检；`restoreSaved()` 无快照给「还没有快照：先点「写入快照」（S）」，成功给
  「已从快照还原 5 域：逐域走 restoreDomain，畸形/冲突按兜底落点」；`onKey` 处理 s/l/Delete（输入控件与修饰键不抢）。
- **布局**：`.state-demo { display:flex; flex-direction:column; gap:10px; height: calc(100vh - 176px) }`，
  `.grid { flex:1; min-height:0; overflow:auto; grid-auto-rows:max-content; align-content:start }`，
  体检卡 `grid-column: 1 / -1`，`.actions { flex:none }` 常驻底部；`@media (max-width:1100px)` 回到自然高整页滚。

### 19.2 主题：令牌实测面板 + T / D / E + 导出令牌

- **令牌实测**：右列 `<aside class="inspector">`「令牌实测 · getComputedStyle 现读 32 项」，`TOKENS` 32 项与
  `theme.css` / `theme_gate` 键集一一对应；`$effect` 随 `$theme` / `$density` 调 `readTokens()` 现读
  `getPropertyValue`（不是抄常量），每项色块 + `<code>` 令牌名 + 现值；切主题整列即变。
- **键盘与按钮**：T → `cycleTheme()`（A→B→C→A）；D → `toggleDensity()`；E → `exportTokens()`；
  控制条加「循环 `<kbd>T</kbd>`」「双密度 `<kbd>D</kbd>`」「导出令牌 `<kbd>E</kbd>`」三按钮，动作后 `.io-note`
  给「已循环主题 → X」「已切密度 → 单档 / 紧凑」「已导出 32 个令牌（主题 X / 密度 single|compact）→ fluxhub-theme-X.json」。
- **导出**：`{ theme, density, exportedAt, tokens }` 经 Blob `<a download>` 落成 `fluxhub-theme-<theme>.json`。
- **布局**：`.theme-layout` 两列 `minmax(0, 1fr) 380px`，`.inspector` 内滚（`max-height: max(360px, calc(100vh - 250px))`）；
  `@media (max-width:1100px)` 单列。
- **真机验证发现并修掉的布局 bug**：单档密度的密度胶囊「单档 32 / 112 / 16」比紧凑多 2 个字符，
  1134 逻辑宽下 HUD 刚好挤到第二行 → 切一次密度整页下跳 48px（与页头「切变量不切几何」自相矛盾，
  且控制条按钮从逻辑 y≈143 漂到 y≈180，自动化点击全部落空，排查了半天以为是按钮点击失效）。
  修：密度胶囊去空格「单档 32/112/16 / 紧凑 26/90/12」、令牌胶囊「令牌 32 · fluxhub.settings.v1」、
  局部 `.theme-demo :global(.vhead){gap:8px 12px}` 与 `:global(.v-hud){gap:6px}`；两种密度 HUD 都单行、
  按钮坐标不再漂。

### 19.3 设置：Ctrl+K 搜索过滤 + 导出 / 导入 + 「已改 N 项」

- **搜索条** `.v-toolbar.settings-bar`：`.search-box`（放大镜 + `input.search` + 有词时 `×` 清除）、
  `.hit`「命中 N / M 项」或「共 M 项设置」、`.bar-acts`（导出设置 `<kbd>E</kbd>` / 导入设置 + 隐藏 `input[type=file].json`）。
- **过滤不抄字段表**：`applyFilter()` 直接遍历 `root > .card` 的 `:scope > .field`，按 `textContent` 小写包含
  `query` 切 `data-hide` 属性（无 `.field` 的卡片按整卡文本）；维护 `hitCount / totalCount`；`$effect` 随
  `query` / `$settings` 重算；显示靠 `.settings :global([data-hide]) { display:none !important }`。
  无命中 banner「没有匹配的设置项：试试「主题」「音量」「日志」「字号」，或点 × 清空搜索。」。
- **键盘**：Ctrl/⌘+K 聚焦并全选搜索框；输入态 Esc 清空并失焦；非输入态无修饰键 E 导出、R 恢复全部。
- **导出** `saveJson('fluxhub-settings.json', { exportedAt, version, settings })`，note「已导出设置（rev …）→ fluxhub-settings.json」。
- **导入**：抽出 `readTextFile(file)` 复用；`pickSettings()` 兼容裸 settings 与 `{ settings }` 两种包法；
  缺 `appearance` / `playback` 抛「缺少 appearance / playback 字段，不是 FluxHub 设置文件」；成功走
  `setSettings`（深合并 + 逐字段校验 + 重打 rev + 写库）note「已从 x 导入设置：未知字段保留、坏值按校验回默认，并写回内核库」；
  失败红字 `.op-note.errline`「导入失败：…」；`finally` 清空 input 便于重选同一文件。
- **已改 N 项**：`diffCount(group)` 对比 `$settings[g]` 与 `SETTINGS_DEFAULTS[g]`；三组外观/播放/阅读卡片头改
  `.head-acts`：`已改 N 项` 徽标（0 项转灰 `.badge.zero`）+「恢复本组默认」按钮（0 项 disabled）。
- **恢复全部默认**：保留二次确认（首按 / 首按 R note「再点一次「恢复全部默认」（或 4 秒内再按一次 R）确认」，
  二按 note「已恢复全部默认（四组设置回出厂值；插件配置与播放记录未动）」）。
- 门禁须有的 `window.confirm(`、`p.playDriver`、`播放驱动`、`queryRemoteState` 全部保留。

### 19.4 调试壳：日志升级 + 命令台 + 原生事件探测 + 快捷键

- **日志**：`LogRow { t, text, err? }`，`record()` 头插并 `slice(0, 30)`；模板每行 `code` 带 `.lt` 时间列、
  失败行 `.err` 红字；块头 `.log-meta`「最近在前 · 上限 30 条」+ 复制（`navigator.clipboard.writeText`，
  1.6s 内显示「已复制」，不可用记红行）/ 清空（记「日志已清空」）；v-hud 增 `{log.length} 条记录`。
- **命令台** `.console`：`input.c-cmd` + `<datalist id="dbg-cmds">`（`DBG_COMMANDS` 10 条）、`textarea.c-args`、
  `.c-row` 发送（primary）+ 说明；`runConsole()` 校验：空命令「先填命令名（或从下拉里选一条）」、
  参数必须是 JSON 对象（`参数必须是 JSON 对象，例如 {"path":"E:/video/test.mp4"}`）、非法 JSON
  「参数不是合法 JSON：…」出红色 `.c-err[role=alert]` 且不发送；通过后走与按钮同一条 `run()`。
- **原生事件探测**：仅当 `bridge.probeNativeEvents` 存在时出按钮；`probeEvents()` 调 `probeNativeEvents()`，
  日志记「native_event_probe → 已发出，等待事件回流（见下一条 event 记录）」，壳回发的事件进日志 `event host:ready`。
- **快捷键**：`<svelte:window onkeydown={onAppKey}>`（仅 `view === 'debug'`、非播放页、非输入控件、无修饰键）：
  Enter → `run('host_info')`（焦点在按钮上时让按钮自己响应）、P → `play_open`（空路径，被拒走全局拒绝提示条）、
  S → 扫描插件。
- **扫描插件留痕**：验证时发现 S 键只刷新清单不写日志 → 新增 `rescanPlugins()`（工具条「扫描插件」与 S 共用），
  扫完记 `plugin_scan_all → N 个插件 · 启用 M`。
- **布局**：`.dbg-grid` 两列 `minmax(0,1fr) minmax(0,440px)`；左列插件卡（名字旁 `<em class="drv">播放驱动</em>`、
  副行 `id · v版本 · 分类`、启用 pill、`providersOn/总数 启用 · 清单来自 plugin_scan_all`）；右列命令台 +
  Bridge 调用记录；工具条加提示「Enter 探测 · P 播放 · S 扫描」；`WIDE_VIEWS` 加入 `debug`（平板不再分栏）；
  `installRemote()` / `<RemoteOsd` / `PlaybackDeniedNotice` / `onGoSettings` / `play_open` → `denyPlayback(` 等门禁断言保留。

### 19.5 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 386.97 kB / gzip 122.66 kB，无警告） |
| 门禁 | `host_contract_gate` 18、`market_gate` 12、`s6_gate` 6、`s7_gate` 15、`s8_gate` 12、`theme_gate` 9、`shell_gate` 3、`state_memory_gate` 9、`s3_remote_gate` 3 共 87 项全通过 |
| `probe:win` / `probe:sync` | 20/20、ALL PASS |
| 状态记忆 · 未写入改动 + 写入 | 取消「模块启用」→ HUD「无快照」+「有未写入改动」、还原落点变 `hero-2`、动作条 note「当前有未写入改动：写入后刷新才算真持久化。」（`-memory-edit-`）；按 S → 绿条「快照已写入 localStorage（402 B · 五域）· 刷新页面即可验证重启恢复」、HUD「有快照 · 00:19:47」「已与快照一致」（`-memory-save-`） |
| 状态记忆 · 还原 / 重启 / 体检 | 重启壳后快照仍在（未启用状态保持，m3-relaunch）；按 L → 「已从快照还原 5 域：逐域走 restoreDomain，畸形/冲突按兜底落点」；点「10 轮还原体检」滚到底见「侧栏开合」卡（侧栏展开 / 面板允许 / 还原结果）与「体检 · 10 轮还原稳定性」卡，五域 `state.home / flux / graph / player / sidebar` 均「10 轮偏差 0 · 稳定」（`-memory-check-`） |
| 主题 · 键盘 T / D / E | T → B 柔光（整壳转暖、右侧实测 `--bg-base #14110E` / `--accent #E0A458`）；D → 紧凑（HUD「密度 紧凑 26/90/12」、note「已切密度 → 紧凑」）；E → note「已导出 32 个令牌（主题 B / 密度 compact）→ fluxhub-theme-B.json」（t2-B / t2-compact / t2-export） |
| 主题 · 按钮点击 | 点「单档密度」→ 单档；点「C 浅色」→ 整壳浅色、右侧实测浅色令牌（`-theme-light-`）；点「A 纯黑」→ 回纯黑、实测 `#0B0F15` / `#4285F4`；点「循环 T」→ B 再点 A 回来；点「导出令牌」→ note「已导出 32 个令牌（主题 A / 密度 single）→ fluxhub-theme-A.json」（`-theme-`）；HUD 两种密度都单行、按钮坐标不再漂 |
| 设置 · 搜索 | Ctrl+K 输入 `120` → 命中 1 / 13 项、只剩外观·字号；输入 `999` → 命中 0 / 13 项 +「没有匹配的设置项：试试「主题」「音量」「日志」「字号」，或点 × 清空搜索。」（`-settings-nohit-`）；Esc 清空回「共 13 项设置」；Ctrl+V 粘贴「音量」→ 命中 1 / 13 项、只剩播放·音量滑块（`-settings-search-`） |
| 设置 · 已改徽标 / 分组恢复 | 点 C 浅色 → 外观卡「已改 1 项」亮起、「恢复本组默认」可点；点它 → 回 A 纯黑、「已改 0 项」、按钮禁用（s1-C / s1-resetgroup） |
| 设置 · E / R / 导出 | E → 绿条「已导出设置（rev 1797373808503）→ fluxhub-settings.json」（`-settings-export-`）；R 首按 →「再点一次「恢复全部默认」（或 4 秒内再按一次 R）确认」；再按 →「已恢复全部默认（四组设置回出厂值；插件配置与播放记录未动）」（`-settings-reset-`） |
| 设置 · 导入 | 按钮与隐藏 file input 在屏内；系统文件对话框未自动化；代码路径：缺字段抛「缺少 appearance / playback 字段，不是 FluxHub 设置文件」，成功走 `setSettings` 并写 note |
| 调试壳 · 命令台 | 发送 `host_info` → `host_info → {"platform":"windows-tauri","renderer":"WebView2","shell":"1","version":"0.6.16"}`；`ping` → `ping → "pong"`；`nope` → 红行 `nope → unknown command: nope`（`-debug-send-`）；参数 `{bad` → 红字「参数不是合法 JSON：Expected property name or '}' in JSON at position 1 (line 1 column 2)」、记录数不变（`-debug-badjson-`） |
| 调试壳 · 原生事件 / 复制 / 清空 | 点「原生事件探测」→ 日志「native_event_probe → 已发出，等待事件回流（见下一条 event 记录）」+ 紧接 `event host:ready`；点「复制」→ 按钮变「已复制」（`-debug-probe-`）；点「清空」→ 只剩「日志已清空」、HUD「1 条记录」 |
| 调试壳 · 键盘 | 空焦点按 Enter → 新增 `host_info` 行（2 条记录）；按 S → `plugin_scan_all → 13 个插件 · 启用 13`（`-debug-scan-`；首版 S 不留痕，已补 `rescanPlugins`） |
| 发布 | `release.ps1 -Bump patch`：0.6.16 → **0.6.17**（14 项校验全 PASS，`FluxHub_0.6.17_x64_en-US.msi` 55.49 MiB，卸载项只剩 `FluxHub 0.6.17`） |
| 安装版 | `docs/windows-installed-0617-{memory,theme,settings,debug}-2026-12-15.png`：左下 `v0.6.17 / windows-tauri`，四模块新界面均在；状态记忆已清回「无快照 / 默认值」、主题 A 纯黑 / 单档 |


## 20. 续作十四（06:42–07:00）：左栏「系统」四模块第二轮加强（0.6.17 → 0.6.18）

范围同 §19：状态记忆 `StateMemoryDemo.svelte`、主题 `ThemeDemo.svelte`、设置 `SettingsView.svelte`、
调试壳 `App.svelte` 内联 `<section class="debug">`。这一轮全部围绕「让演示变成可验证的工具」：
差异看得见、兜底可演练、对比度现算、过滤叠着用、调用有耗时/历史/只看失败。每条功能都在 release 壳里真点真按键并截图。

### 20.1 状态记忆：逐域改动 + 逐域兜底 + 故障演练

- **逐域「已改」标记**：`savedSnap = JSON.parse(saved)`（派生，解析失败为 null），`isChanged(d)` 比较
  `snap[d]` 与上次写入/注入快照的 `savedSnap[d]`；五张卡片头各自出 `.chg`「已改」胶囊。
- **`normalize()` 逐域兜底（修掉真问题）**：早先任一域 parse/restore 抛错会让整个 `load()` 回默认——缺一域就把
  另外四域也拖丢。新增 `wellFormed(domain, v)` 逐域形状校验 + `restoreOne()`：缺域 / 类型不对 / 残缺对象
  回该域默认，合法才走 `restoreDomain`（并 JSON.parse 回来）。
- **还原摘要**：`restoreSaved()` 逐域判因 `same`（原样）/ `adjusted`（`restoreDomain` 改过值，如全零权重回默认、
  模块禁用焦点落近邻）/ `default`（缺域或畸形回默认）；提示条给「N 域原样 · M 域兜底调整 · K 域缺域/畸形回默认」，
  其下 `.report` 摘要条逐域列 `state.home 原样 / state.flux 兜底调整 / …`（`.rp.adjusted` 用 warn 色）。
- **故障演练条**（常驻底部、动作条之上）：`injectFault(kind)` 只写 localStorage 不动当前编辑——
  「坏 JSON」写 `{"HomeFocus":`（按 L 应如实报错且不改当前值）；「缺域快照」只写 HomeFocus = hero-4
  （按 L 还原：1 域原样 + 4 域缺域/畸形回默认）；「全零权重」把当前快照克隆后权重置 0（按 L 还原：4 域原样 +
  1 域兜底调整，权重回 0.5/0.3/0.2）。
- **真机验证中发现并修掉**：`injectFault('zero')` 里 `structuredClone(snap)` 对 Svelte 5 的 `$state` 代理抛
  DataCloneError，按钮点了无任何反应（焦点环亮但 notice 不变）→ 改 `JSON.parse(JSON.stringify(snap))` 深拷贝。
- 底部两条（`.faults` + `.actions`）都是 `flex: none`，横幅/摘要条出现时只压缩中间滚动区，不挪按钮坐标。

### 20.2 主题：令牌差异标记 + WCAG 对比度实测

- **差异标记**：`readTokens()` 保留上一次读数（普通变量 `prevVals`，避免在 `$effect` 内读写同一 `$state` 自触发），
  切换后 `changedTokens = TOKENS.filter(prev[t] !== next[t])`；inspector 头出 `.delta`「本次变 N 项 / 与上次相同」，
  列表差异行 `li.chg` 左侧 2px 强调条 + 16% accent 淡染 + 行尾「改」字。
- **对比度实测**：`parseRgb` 吃 `#rgb/#rrggbb/rgb()/rgba()`，按 WCAG 2.1 相对亮度算 `contrastRatio`；
  `contrastRows`（派生）对「正文 `--text-1` / 底色 `--bg-base`」「按钮字 `--text-on-accent` / 强调 `--accent`」
  两组给出 `x.xx : 1` 与分级（≥7 AAA / ≥4.5 AA / ≥3 AA 大字 / 否则不达标，`em.ok` 绿、否则 warn）。
  实测：A `16.33:1 AAA` / `3.56:1 AA 大字`；B `15.65:1 AAA` / `8.49:1 AAA`；C `17.75:1 AAA` / `3.56:1 AA 大字`。
- **样式修正**：`--accent-weak` 在 A 是浅蓝、B 是浅橙、C 是深蓝——当底色会与 accent 字撞（C 主题首版截图里
  胶囊与差异行是整块深蓝底）。改用 `color-mix(in srgb, var(--accent) 16%, transparent)` 淡染 + `--text-1` 字色，
  三主题都可读。

### 20.3 设置：「只看已改」字段级过滤

- 模板为 12 个 `.field` 补 `data-key`（`appearance.theme/density/motion/textScale`、`playback.mode/hwdec/resume/volume`、
  `reader.theme/fontScale`、`privacy.logLevel/telemetry`）；`applyFilter()` 同时算 `chg = isChangedKey(key)`
  并挂 `data-chg`，`ok = okQ && (!onlyChanged || chg)`；插件卡（无 `.field`）在「只看已改」下隐藏。
- 工具栏加「只看已改 `<kbd>F</kbd>`」开关（`.ghost.on` + `aria-pressed`），与搜索叠加：`命中 N / M 项 · 只看已改`；
  空态分两种 banner：「没有匹配的设置项…」/「没有已改的设置项：四组设置都还是出厂默认，按 F 可恢复显示全部字段。」；
  `toggleOnlyChanged()` 写 op-note。
- 偏离字段样式：`.field[data-chg]` 左侧 3px 强调 inset 条 + `.label::after`「已改」小标（accent 18% 淡染）。
- 键盘：非输入态 E 导出 / R 恢复全部 / **F 只看已改**（输入态 Ctrl+K、Esc 行为不变）。

### 20.4 调试壳：耗时 / 命令历史 / 仅失败

- **耗时**：`LogRow.ms`，`run()` 用 `performance.now()` 包住 `bridge.sendCommand`，成功失败都记 `Math.round(ms)`；
  日志行 flex 三段：时间 `.lt` / 正文 `.lx`（可换行）/ `.ms` 右对齐等宽数字。
- **命令历史**：`cmdHistory`（最近 20、去连续重复、校验通过才记），输入框 `onkeydown={cmdKey}`：
  ↑ 回溯（`histAt` 从末条往前）、↓ 前进到空、**Enter 直接发送**；placeholder 提示「↑↓ 历史 · Enter 发送」。
- **仅失败过滤**：`onlyErr` + `shownLog` 派生；日志块头加「仅失败 N」按钮（`.v-btn.sm.on`），空态「没有失败记录（按 F 看全部）」；
  快捷键 F；`clearLog()` 同时退出仅失败；HUD `N 条记录 · 失败 K`。

### 20.5 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 398.45 kB / gzip 126.12 kB，无警告） |
| 门禁 | `host_contract_gate` 18、`market_gate` 12、`shell_gate` 3、`s6_gate` 6、`s7_gate` 15、`s8_gate` 12、`theme_gate` 9、`state_memory_gate` 9、`s3_remote_gate` 3 共 87 项全通过 |
| `probe:win` / `probe:sync` | 20/20、ALL PASS |
| 状态记忆 · 已改 + 写入 | 取消「模块启用」→ 首页焦点卡出「已改」、HUD「无快照」+「有未写入改动」、还原落点 `hero-2`（`-memory-changed-`）；按 S → 绿条「快照已写入 localStorage（402 B · 五域）…」、HUD「有快照 · 00:49:22」「已与快照一致」、「已改」消失（`-memory-save-`） |
| 状态记忆 · 坏 JSON | 点「坏 JSON」→ 提示已注入；按 L → 绿条「快照不是合法 JSON，未还原（可「清除快照」回默认）」，当前编辑与落点未被改（`-memory-badjson-`） |
| 状态记忆 · 缺域 | 点「缺域快照」→ 按 L → 焦点卡 hero-4、模块启用恢复；绿条「已从快照还原 5 域：1 域原样 · 4 域缺域/畸形回默认（逐域走 restoreDomain）」；摘要条 `state.home 原样` + 其余四域 `回默认`（`-memory-missing-`） |
| 状态记忆 · 全零权重 | 点「全零权重」→ 内容场卡「已改」、提示已注入；按 L → 绿条「4 域原样 · 1 域兜底调整」，摘要条 `state.flux 兜底调整`（warn 色），权重回 0.5/0.3/0.2（`-memory-zero-`；首轮点击无反应已定位为 structuredClone 代理问题并修复） |
| 主题 · T 切换差异 | A→B：右侧「本次变 24 项」+ 24 行左侧强调条与「改」字；对比度 B `15.65 : 1 AAA` / `8.49 : 1 AAA`（`-theme-delta-`）；再 T→C：`17.75 : 1 AAA` / `3.56 : 1 AA 大字`，差异行淡蓝染不撞字（`-theme-contrast-`）；再 T 回 A |
| 主题 · 首屏 | 安装版 A 主题 inspector「与上次相同」+ 两组对比度 + 32 项现值，HUD 单行 |
| 设置 · 只看已改空态 | 按 F → 「命中 0 / 13 项 · 只看已改」、banner「没有已改的设置项：四组设置都还是出厂默认，按 F 可恢复显示全部字段。」、op-note、卡片全隐（`-settings-onlychanged-empty-`）；再按 F 恢复 |
| 设置 · 字段级标记 + 只看已改 | 点「C 浅色」→ 整壳浅色、外观卡「已改 1 项」、「主题」字段左侧强调条 +「已改」小标（`-settings-field-tag-`）；按 F → 「命中 1 / 13 项 · 只看已改」、只剩外观卡的主题字段（`-settings-onlychanged-one-`）；R 两次 → 回 A 纯黑、已改 0 项、note「已恢复全部默认…」 |
| 调试壳 · 耗时 + Enter 发送 | 输入 `ping` 按 Enter（不点按钮）→ 日志 `06:51:32 ping → "pong" 1 ms`；再发 `nope` → 红行 `nope → unknown command: nope` + 耗时，HUD「3 条记录 · 失败 1」，「仅失败 1」按钮亮（`-debug-ms-` / `-debug-error-`） |
| 调试壳 · 仅失败 | 按 F → 日志只剩那条红色失败行、按钮高亮；再按 F 恢复全部（`-debug-onlyerr-`） |
| 调试壳 · 历史 | 输入框内 ↑ ↑ → 依次回溯 `nope` → `ping`，输入框显示 `ping`（`-debug-history-`） |
| 发布 | `release.ps1 -Bump patch`：0.6.17 → **0.6.18**（版本、manifest 同步；首跑 MSI 打包因残留 `fluxhub.exe` 占用 target exe 报 os error 32，杀进程后 `-Bump none` 重跑通过：14 项校验全 PASS，`FluxHub_0.6.18_x64_en-US.msi` **55.5 MiB**，卸载项只剩 `FluxHub 0.6.18`） |
| 安装版 | `docs/windows-installed-0618-{memory,theme,settings,debug}-2026-12-16.png`：左下 `v0.6.18 / windows-tauri`；状态记忆「无快照 / 默认值」+ 故障演练条，主题「与上次相同」+ 对比度，设置「只看已改 F」+ 共 13 项，调试壳「仅失败」+「Enter 探测 · P 播放 · S 扫描 · F 仅失败」 |


## 21. 续作十五（07:03–07:12）：主题切换与 C 主题对比度复测（0.6.18 → 0.6.19）

### 21.1 复测过程与结果

- **键盘循环** T：A（`16.33 : 1 AAA` / `3.56 : 1 AA 大字`，与上次相同）→ B（`15.65 : 1 AAA` / `8.49 : 1 AAA`，本次变 24 项）
  → C（`17.75 : 1 AAA` / `3.56 : 1 AA 大字`，本次变 24 项）→ A（本次变 18 项：C 与 A 的 accent 系相同，只差 18 个令牌）；
  右侧令牌实测同步现读 `--bg-base #F7F9FC / --accent #4285F4 / --text-1 #0B1220 / --text-on-accent #FFFFFF`（C）。
- **按钮切换**：A 纯黑 / B 柔光 / C 浅色、单档密度 / 紧凑密度、循环 T 逐个点过；三种对比度数值与独立 Python 复算一致。
- **发现并修掉一个真界面问题**：点「C 浅色」/「A 纯黑」/ 密度按钮走 `pick()` / `pickDensity()`，只切值不写 `note`，
  上一轮键盘留下的「已循环主题 → A」提示条仍挂在屏上，而主题已经变成 C（截图为证）→ 误导用户。
  修：抽 `THEME_NAME` 映射，新增 `cycle()`；`pick / cycle / pickDensity / toggleDensity` 各自统一写
  「已切主题 → C 浅色」「已切密度 → 单档」「已循环主题 → A 纯黑」，键盘 T/D 与按钮共用同一入口。
- **C 主题对比度说明**：按钮字/强调 C 与 A 同为 `#FFFFFF on #4285F4` = `3.56 : 1`，只达 AA 大字（普通字号未达 4.5:1），
  面板以 warn 色标出「AA 大字」而不是绿色；要达 AA 需调 `--accent` 或 `--text-on-accent`，属主题令牌设计变更（`theme_gate` 与内核同构锁定），本轮未动。

### 21.2 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 429.37 kB / gzip 134.64 kB） |
| 门禁 / 探针 | `theme_gate` 9、`shell_gate` 3、`host_contract_gate` 18 全通过；`probe:win` 20/20 |
| 按钮提示条 | 修复后点 C → 「已切主题 → C 浅色」；点 A → 「已切主题 → A 纯黑」；点紧凑 → 「已切密度 → 紧凑」；点单档 → 「已切密度 → 单档」；点循环 → 「已循环主题 → C 浅色」/「→ A 纯黑」（r2-Cbtn / r2-Abtn / r3-*） |
| 发布 | `release.ps1 -Bump patch`：0.6.18 → **0.6.19**（首跑 MSI 打包再遇残留进程占用 os error 32，清进程后 `-Bump none` 重跑 14 项校验全 PASS，`FluxHub_0.6.19_x64_en-US.msi` 55.5 MiB） |
| 安装版 | `docs/windows-installed-0619-theme-{c,a}-2026-12-16.png`：左下 `v0.6.19`，C 主题提示条「已切主题 → C 浅色」、对比度 `17.75 : 1 AAA` / `3.56 : 1 AA 大字`；回到 A 后「已切主题 → A 纯黑」、`16.33 : 1` / `3.56 : 1` |


## 22. 续作十六（06:50–07:15）：插件市场「插件详情 / 配置 / 本机未上架」设计与优化（0.6.17 → 0.6.19）

范围：`src/lib/components/MarketView.svelte`、`src/lib/stores/marketModel.ts`、`src-tauri/tests/market_gate.rs`。
判定规则仍全部由 `marketModel.ts` 算（与 `shell/market.rs` 同构），视图不重写 `decide/browse/verifyPackage`。

### 22.1 模型：权限/信任/升级幅度的人话词表

- `PERMISSION_INFO` + `permissionInfo(key)`：五类权限逐项给中文名与后果（网络 / 本地文件 / 本地配置 / 设备 / 系统），
  `device` / `system` 标危险；未知权限给兜底说明（索引校验会以 `bad_permission` 拒收）。
- `trustInfo(trust)`：official / signed / unsigned / tampered 四种信任等级各自的后果文案（黄条只是提示，这里说清「为什么」）。
- `UPDATE_LEVEL_LABEL` + `updateLevelLabel`：patch「补丁更新」/ minor「次版本更新」/ major「主版本更新（可能不兼容）」及提示。
- `fmtBytes`、`dependencyStates(entry, installedIds)`、`conflictStates(entry, installedIds)`：依赖 / 互斥逐条标出「已装 / 缺少」。

### 22.2 详情抽屉（卡片「详情」或点插件名打开）

- 右侧 390px 抽屉（`position:absolute` 覆盖网格，不改卡片列宽；窄屏 100%），Esc / × 关闭，`/` 聚焦搜索框（输入控件内不抢键）。
- 头部：图标、名称、`v版本 · 发布者 · 分类`、信任胶囊、`本机已装载 vX`、`可更新 · 级别` / `已是最新` / `未安装`。
- 操作条：与卡片同一套 `actionText/act()` 主按钮（`upToDate` 显 ok 软底，不再被 `.muted:disabled` 压灰）+ 详情内独立开关（`aria-label` 带「详情」后缀，不与卡片同名）。
- 更新 / 阻塞说明：`可更新` 时给出级别提示与 `已装 vOld → vNew`；`blocked` 给 `reasonText`（缺依赖 / 冲突 / 需内核 / 不可降级）。
- **权限**：逐项 `code + 中文名 + 危险标 + 人话解释`，危险项整卡琥珀底；0 权限给「未申请任何权限（最小权限）」。
- **信任与完整性**：信任等级后果说明 + 完整 sha256（等宽断行）+ 包大小（含上限 64 MB）+ 内核门槛与当前内核。
- **依赖与互斥**：逐条 `依赖/互斥 + id + 已装/缺少/冲突`，缺少或命中冲突标琥珀；无声明给「可独立安装」。
- **插件配置**：宿主已装载且清单有 `config_schema` 时直接渲染表单，否则说明「未声明 config_schema / 宿主未装载」。
- 卡片改动：名字改按钮（可点开详情）；`可更新 · 级别` 胶囊（major 琥珀）；`配置` 按钮只在宿主有 schema 时出现并直达配置段；
  侧栏新增「已装 / 可更新 / 本机启用」三格摘要。

### 22.3 宿主插件配置表单（详情抽屉内，真读写宿主配置表）

- 读：`readPluginConfig`（`plugin_config_get`，未配过给 `{}`）→ 按 `config_schema` 逐字段取存储值或 `fieldDefault`（number 取 `minimum ?? 0`）。
- 控件：boolean 开关 / enum 下拉 / number 数字（带 min·max）/ array 每行一项 / string 文本；标签带「必填」与字段 key。
- 校验：`validateCfg` 先查必填缺失，再查数字类型与 `minimum/maximum` 越界，错误落在 `.cfg-msg.err[role=alert]`（例：`「字幕字号」不能大于 72`）。
- 写：`savePluginConfig`（`plugin_config_set` 整份覆盖）→ 重拉 `plugin_config_list`，成功提示带字节数（`已保存「MPV 播放引擎」配置 · 58 B`），
  抽屉头「插件配置」同步为 `已存配置 58 B`；`清空已存` 走 `clearPluginConfig`（`plugin_config_delete`），表单回到清单默认值。
- 提示出现后 `revealCfg()`（`scrollIntoView({block:'nearest'})`）把提示滚进可视区——否则提示把「保存配置」挤出抽屉折叠线，看起来像点了没反应。

### 22.4 「本机已装 · 未上架」区块

- 宿主 `plugin_scan_all` 回 13 个插件，本地索引只有 10 条：不在索引里的 6 个（MPV 播放引擎、M3U 源提供器、内核存储、
  键盘输入提供器、A 纯黑主题、单列视图）原先只在 pill 计数里存在、市场里找不到，`com.fluxhub.core.mpv` 的配置表单也就无处可点。
- 现在网格末尾（分类/搜索为空且非「仅可更新」时）出「本机已装 · 未上架」区块，逐行：图标、名称按钮、播放驱动标、`id · v版本 · 分类`、宿主开关、`配置/详情` 按钮；
  没有 schema 的行按钮写「详情」。点开走宿主详情抽屉（插件 ID / 分类 / 来源 / 开关 / 配置表单）。
- 顺带修：`labelOf` 之前只认 snake_case，宿主回的是 PascalCase（`PlayEngine`）导致本机行直接露出英文 key；现两种都映射到中文分类。

### 22.5 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 429.47 kB / gzip 134.61 kB，无警告） |
| `market_gate`（`cargo test --no-default-features --test market_gate`） | 12/12；`frontend_mirrors_kernel_contract` 增断言：model 必有 `permissionInfo/trustInfo/dependencyStates/conflictStates`，view 必有「插件详情 / 本机已装 · 未上架 / 保存配置 / 清空已存 / 依赖与互斥 / 信任与完整性 / plugin_config_set」 |
| `probe:win` / `probe:sync` | 20/20、ALL PASS |
| 详情抽屉 | 点「双语翻译」详情 → 头部 `已签名 / 本机已装载 / 已是最新`、权限 `network 网络` + `local_config 本地配置` 人话解释、完整 sha256、`已装 · v0.6.0` ok 软底（`windows-ui-0619-market-detail-2026-12-15.png`） |
| 未签名确认 | `/` 聚焦搜索 → 输入 `theme` 只剩「社区主题包」→ 详情：`未信任 / 未安装`、`system 系统` 危险项琥珀底 + 确认条「安装…需要确认 / 未签名包（无法验证发布者）· 含 1 项危险权限（system）」→ Esc 关抽屉 → 安装 → 取消/确认安装 → 确认后 banner「已排入安装…」、卡片变开关 + `已装 · v0.3.2`、已装 14（`-market-search-`、`-market-untrusted-`、`-market-confirm-`、`-market-installed-`） |
| 配置表单 · 校验 | 本机区点 MPV 播放引擎「配置」→ 硬解 `auto` / 记住播放位置 开 / 字幕字号 20；改字幕字号 200 点保存 → 红字「「字幕字号」不能大于 72」且不落库（`-market-cfg-err-`） |
| 配置表单 · 保存 | 字幕字号 28、硬解 `yes` → 保存配置 → 绿字「已保存「MPV 播放引擎」配置（plugin_config_set）· 58 B」、小节头 `已存配置 58 B`（`-market-cfg-saved-`） |
| 配置表单 · 真持久化 | 重启安装版 0.6.19 再开同一抽屉：`已存配置 58 B`、硬解 `yes`、字幕字号 28（`windows-installed-0619-market-cfg-persisted-2026-12-15.png`） |
| 配置表单 · 清空 | 点「清空已存」→ 「已清空「MPV 播放引擎」的配置（plugin_config_delete），表单回到清单默认值。」、字幕字号回 20、小节头回 `尚未保存`（`-cfg-cleared-`） |
| 宿主详情 | 点本机区行内按钮 → 宿主详情抽屉：`插件 ID com.fluxhub.core.mpv / 分类 播放引擎 / 来源 宿主注册表`、开关、配置表单（`-market-host-cfg-`） |
| 筛选与分类 | 「仅已装」→ 4 张本机卡且都带 `已装 · v0.6.0` ok 胶囊；分类「内容源」→ 2 条、只剩「本地文件源」、「本机已装 · 未上架」隐藏（`windows-installed-0619-market-installed-filter-2026-12-15.png`、mk13-cat-source） |
| 发布 | 0.6.18 / 0.6.19 两次 `release.ps1 -Bump patch`（与并发会话的系统/主题批次共用发布），`release-report.json`：0.6.19 `FluxHub_0.6.19_x64_en-US.msi` 55.5 MiB、校验全 PASS；真机截图左下 `v0.6.19 / windows-tauri` |

### 22.6 已知边界

- 市场「安装 / 更新」仍是演示路径（改本地 `installed` 映射 + banner 说明真实壳走 `.fxp` 九步），未接内核 `inspect/commit`；
  「本机已装 · 未上架」里的插件没有索引元数据，因此没有安装/更新判定，只有开关与配置。
- 可更新条目在当前机器为 0（宿主 `com.fluxhub.core.*` 版本已是 0.6.x 且 `com.acme.*` 同名条目以宿主版本为真值），「仅可更新」空态沿用 `.no-hit` 文案。

## 23. 续作十七（11:35–12:25）：插件市场「安装 / 更新」接内核 `.fxp` 九步（0.6.19 工作树）

范围：`src-tauri/src/kernel/{installer.rs,registry.rs}`、`src-tauri/src/shell/{market_repo.rs,host_api.rs,mod.rs}`、
`src-tauri/tests/{market_gate.rs}`、`src/lib/components/MarketView.svelte`、`src/lib/bridge/index.ts`。
把 §22.6 的「安装/更新是视图态演示」换成真链路：市场安装、市场更新、从文件安装（选择框 / 本机路径）三种入口
全部走同一个宿主命令对 `plugin_install_inspect`（①–⑥）→ 确认 → `plugin_install_commit`（⑦–⑨）。

### 23.1 内核：同 id 替换更新

- `Registry::replace_disabled(plugin)`：先校验清单与 slot 白名单、旧插件必须存在；旧插件启用中则先 `on_disable`
  并移出 enabled 表 → 撤旧插槽贡献、登记新贡献 → 原地替换 → 返回「旧是否启用」。
- `installer::commit_replace(reg, pending, user_confirmed, verifier)`：步骤 ⑦ 复用抽出的 `confirm_and_recheck`
  （未签名 / 危险权限未确认仍拒），步骤 ⑧ 改走 `replace_disabled`，原启用则 `set_enabled(true)` 复原，
  写 `market.catalog` 版本；失败在校验阶段即返回，旧插件原样保留、无半装状态。
- 原 `commit` 行为不变（新装默认禁用），`installer_gate` 8/8 不动。

### 23.2 宿主：本地仓库 + 两段式安装命令（三壳共享 `SHARED_COMMANDS`）

- `shell/market_repo.rs`（新）：`include_bytes!` 编译期嵌入 `build/fxp/*.fxp` 10 个真实包；
  `list()` 用 `sha256_hex` 现算摘要/体积 + 解析清单（跳过坏包/清单 id 与文件名不一致的包，按 id 排序）。
- `plugin_repo_list`：返回 10 条真实清单事实（id/name/version/category/runtime/permissions/dependsOn/
  conflictsWith/trust/sha256/size），前端不再用任何内置假条目。
- `plugin_install_inspect { entryId | path | base64 | data, expectSha256?, expectSize?, mode }`：
  - 取字节（仓库条目 / 本机路径限 `.fxp` 且 ≤64 MB / base64 剥 `data:` 前缀）→ 体积/摘要闸
    （`E_SIZE_MISMATCH` / `E_HASH_MISMATCH`，仓库来源也再比一次）→ 空包/超限拒；
  - 模式判定：同 id 已装时 `mode=install` → `E_CONFLICT`；候选版本 `<=` 已装 → `E_CONFLICT`（市场不降级、
    不重装同版本）；`mode=update` 但未装 → `E_NOT_INSTALLED`；`auto` / `update` 且版本更高 → `update`；
  - 把目标 id 从 `existing_ids` 去掉后调 `installer::inspect(&bytes, &AllowUnsignedDevVerifier, &existing_ids)`；
  - 宿主侧再防御一次 `conflicts_with`（`E_CONFLICT`）与 `depends_on`（`E_DEPS_MISSING`），不只信前端；
  - 生成一次性 ticket，把 `PendingInstall` 暂存在进程级 `STAGED_INSTALL`，回安装计划
    `{ticket,id,name,version,category,runtime,permissions,dangerousPermissions,trust,needsSecondConfirm,needsUserConfirm,mode,replaces,sha256,size,source,steps[6]}`；
    `needsUserConfirm = 内核 needs_second_confirm || 含 device/system 危险权限`。
- `plugin_install_commit { ticket, confirm }`：ticket 不符 `E_TICKET`、无计划 `E_NO_PLAN`、需确认却 `confirm=false`
  `E_NEED_CONFIRM`（并把计划放回可重试）；持注册表锁执行 `installer::commit`（install）或 `commit_replace`（update）；
  成功后写：`app.plugins/installed`（`{manifest, trust, sha256, size}`，清单取 `pending.files` 里原始
  `flux.plugin.json` 字节）、`app.plugins/disabled`（默认停用名单）、`market.catalog/<id>.version`；
  回 `{id,name,version,trust,enabled,mode,replaced,sha256,size,source,storage,path,problem}`。
- `build_registry()`：启动时在 `load_host_plugins()` 之后按 `app.plugins/installed` 逐条重建已装插件
  （同 id 已存在走 `replace_disabled`，否则 `load_disabled` 新装默认停用），再套停用名单，名单外才恢复启用。
  真实库实测：装完默认停用的插件重启后仍在注册表里、仍停用；停用名单清空则恢复启用。
- 内核首片边界照实上报：`runtime != builtin`（如 `com.acme.tvbox` 为 quickjs）inspect 能过，commit 报
  `E_KERNEL: runtime QuickJs not supported in first slice`，不落库、不留半装状态。

### 23.3 前端 `MarketView.svelte`

- 删掉 `demo` 假数据与本地 `installed / demoEnabled` 演示状态；目录来自 `plugin_repo_list`，`MARKET_COPY`
  只保留展示文案（简介/标签/评分/下载量/发布者/内核门槛）；「已装」唯一真值仍是 `plugin_scan_all`。
- 卡片 / 详情主按钮：`install` / `update` → `plugin_install_inspect`（带 `expectSha256/expectSize` 与 mode）；
  `needsUserConfirm` 或主版本更新 → 顶部确认条（危险权限清单 / 未签名 / `v旧 → v新` 覆盖说明 / 取消 · 确认更新|安装）；
  否则直接提交（`confirm=false`）。提交后 `plugin_scan_all` 重扫，banner 写清 `.fxp 九步 · 信任 · 保持启用|默认禁用 · 已落盘|临时库`，
  失败红条 `安装/更新失败：<宿主错误>`。详情抽屉正开着该条目且清单有 schema 时顺手把配置表单拉起来。
- 「＋ 从文件安装 .fxp」：`<label>` 包隐藏 `<input type=file accept=".fxp">`（原生激活选择框）+ 旁边新增
  「粘贴本机 .fxp 完整路径 → 按路径预检」输入条（宿主 `path` 入参，同样九步 ①–⑥）；两者都传 `mode:'auto'`，
  同 id 更高版本自动走更新，否则新装。
- 浏览器预览 `BrowserBridge`：`plugin_repo_list` 回同形状 10 条；`plugin_install_inspect/commit` 给内存态模拟
  （`E_CONFLICT` / `E_NOT_INSTALLED` / `E_NEED_CONFIRM` / `E_NO_PLAN` / `E_SIZE_MISMATCH` / `E_HASH_MISMATCH`），
  `base64|path` 入口明确报 `E_PACKAGE_READ`（真解析/验签只在原生宿主）。

### 23.4 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 436.04 kB / gzip 137.53 kB，无警告） |
| `market_gate` | 14/14（新增 `local_repo_embedded_fxps_are_real_signed_packages`：10 个嵌入包与 `plugin_repo_list` 摘要/体积/清单一致；`kernel_commit_replace_upgrades_same_id_preserving_state`；契约断言增「按路径预检 / mode: 'auto'」） |
| `installer_gate` / `host_contract_gate` / `selftest_gate` | 8/8、18/18、4/4（`selftest_gate` 需 PATH 上有可用 `python3`，否则 `selftest_diff.py` 起不来会误红） |
| 库单测 `plugin_` | 10/10（含九步安装+重启仍在、危险权限确认/E_KERNEL 边界、更新同 id 保留启停） |
| 真机 · 市场安装 | 真实库点「XTream Codes 源 v0.7.0 安装」→ 无需确认直接提交 → banner「已安装「XTream Codes 源」v0.7.0（.fxp 九步完成 · 已签名 · 默认禁用 · 已落盘）」、顶栏 `本机 14 · 启用 13`（`docs/plugin-install-shots/0620-market-installed.png`）；重启后仍 `已装 · v0.7.0` 且无开关（`0620-persist-restart.png`）。测试记录已从真实库清理（备份 `.cache/backup-fluxhub-real-1216.db`） |
| 真机 · 内核边界 | 点 `TVBox BoxJS 薄壳`（未信任 quickjs）安装 → 红条 `安装失败：E_KERNEL at CommitDisabled: E_MANIFEST_INVALID: runtime QuickJs not supported in first slice`，计数仍 `本机 14 · 启用 13`，未落库（`0620-kernel-limit.png`） |
| 真机 · 危险权限确认（隔离库 `FLUXHUB_DATA_DIR`） | 自制 `com.acme.qa-probe` v1.0.0（`device` 权限）按路径预检 → 确认条「安装「QA 探针插件 v1.0.0」需要确认 / 含 1 项危险权限（device）；安装后默认禁用…」（`0620-confirm.png`）→ 确认安装 → banner「已安装「QA 探针插件」v1.0.0（.fxp 九步完成 · 已签名 · 默认禁用 · 已落盘）」（`0620-installed.png`） |
| 真机 · 更新 | 再喂同 id v2.0.0 → 确认条「更新「QA 探针插件 v2.0.0」需要确认 / 含 1 项危险权限（device）；从 v1.0.0 覆盖更新到 v2.0.0；更新后保留原启停状态…」（`0620-update-confirm.png`）→ 确认更新 → banner「已更新「QA 探针插件」v1.0.0 → v2.0.0（.fxp 九步 · 已签名 · 已停用 · 已落盘）」（`0620-updated.png`）→ 重启后本机区仍 `com.acme.qa-probe · v2.0.0`、开关停用（`0620-restart.png`） |
| 真机 · 详情 | 点 G23 Pro「详情」→ 抽屉：权限 `device` 危险标、信任 `官方`、完整 sha256、包大小与内核门槛（`0620-detail.png`） |
| 发布 | `release.ps1 -Bump patch`：0.6.19 → **0.6.20**，`FluxHub_0.6.20_x64_en-US.msi` 55.57 MiB，卸载旧版 → 安装新版 → 版本/哈希/快捷方式全 PASS；安装版实测 `本机 13 · 启用 13 · 已装 13`、左下 `v0.6.20`、`＋ 从文件安装 .fxp` 与「按路径预检」入口均在（`0620-installed-release.png`），测试用已装记录已从真实库清除 |

### 23.5 已知边界

- WebView2 159 实机上 `<input type=file>`（包括包在 `<label>` 里）不弹文件选择框、无任何窗口产生（同版本 WebView2 有
  「顶层窗口 < 400×300 抑制文件选择框」的新限制，此处窗口 1120×700 仍复现，原因待查），故加了「按路径预检」入口兜底；
  选择框入口保留，其他机器/壳（Linux GTK、Electron）仍可用。
- 市场可更新条目在当前机器为 0（仓库与宿主同版本），市场内「更新」卡片按钮的真机路径由同 id `.fxp` 文件更新覆盖验证，
  二者共用 `inspect/commit` 与 `commit_replace`。
- 仍是「单包」语义：不处理依赖连带安装（缺依赖直接 `E_DEPS_MISSING` 拒）；未做卸载；`runtime != builtin` 仍首片不支持。
- 内核版本门槛、互斥冲突判定沿用 `marketModel.ts` 的前端提示 + 宿主防御两层，宿主为最终边界。


## 24. 续作十八（12:25–12:45）：本机未上架插件补齐索引元数据（0.6.20 工作树）

范围：`src-tauri/src/shell/host_api.rs`（`plugin_scan_all` 字段）、`src/lib/bridge/{types.ts,index.ts}`、
`src/lib/components/MarketView.svelte`、`src-tauri/tests/{market_gate.rs,host_contract_gate.rs}`。

### 24.1 问题

§22/§23 后市场卡片有完整索引元数据（摘要/标签/评分/下载量/发布者/权限/信任/依赖），但网格末尾
「本机已装 · 未上架」区块的内置插件（`com.fluxhub.core.*` 6 个）只有 `id · v版本 · 分类`，详情抽屉
里也没有摘要、发布者、权限、信任、依赖与内核门槛——因为 `plugin_scan_all` 只回
`id/name/version/category/enabled/playDriver/configSchema`，前端 `INDEX_COPY` 也没写它们的展示文案。

### 24.2 改动

- **宿主（事实）**：`plugin_scan_all` 每条新增 `permissions`（manifest 权限字符串数组）、`trust`
  （`trust_level`，经 `market_repo::trust_str`）、`dependsOn`、`conflictsWith`，全部取自 manifest，
  不另写一份。`host_contract_gate` 增断言：`core.mpv` 必须有 `permissions: ["system"]` 且
  `trust == "official"`、依赖/互斥是数组。
- **前端（元数据 + 展示）**：
  - `plugin_repo_list` 的展示文案表 `MARKET_COPY` 更名 `INDEX_COPY`（现在同时服务仓库条目与内置插件），
    补 6 个 `com.fluxhub.core.*` 条目（摘要/标签/评分/下载量/发布者 `fluxhub`/内核门槛）。
  - 新增 `snakeOf()`（分类键归一，PascalCase ↔ snake_case）与 `localEntryOf(p)`：把宿主
    `PluginMeta` 组装成 `MarketEntry` 形状（事实取 `permissions/trust/dependsOn/conflictsWith`，
    展示元数据查 `INDEX_COPY`；不在索引里的从文件安装包回退为「暂无索引简介 / 暂无索引评分 /
    发布者 本机」，不冒充 fluxhub 或 0 分）。
  - 「本机已装 · 未上架」行升级：官方/播放驱动标、`id · v版本 · 分类 · 发布者`、摘要一句、
    标签 + `★ 评分` + 下载量 + 权限合计（危险项标红）；开关与配置按钮不变。
  - 未上架插件详情抽屉补全为与索引详情同构：信任胶囊 + 「本机装载 · 未上架」+ 启停胶囊、
    摘要、权限人话解释（`permissionInfo`，危险项高亮）、信任与完整性（说明改为「随宿主发行、
    清单 trust_level=official；不经本地 .fxp 下载安装链」+ 插件 ID/分类/包来源/评分下载/内核门槛）、
    依赖与互斥（`dependencyStates`/`conflictStates`）、原有开关与配置表单、标签行。
- `market_gate`：`frontend_mirrors_kernel_contract` 增断言 `function localEntryOf` 与 6 个 core id
  必须出现在视图里，防止以后又退化成「只有 id/版本/分类」。

### 24.3 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 442.60 kB / gzip 139.69 kB，无警告） |
| `market_gate` / `host_contract_gate` / `selftest_gate` | 14/14、18/18、4/4 |
| 真机（隔离库 `FLUXHUB_DATA_DIR=E:/AI/.cache/fluxhub-inst-1216`，含 1 个从文件安装的 `com.acme.qa-probe`） | 「本机已装 · 未上架」行显示 `官方`、`id · v版本 · 分类 · fluxhub`、摘要、`内置/核心 · ★ 4.2 · 7430 次下载 · 1 项权限 · 1 项危险`；`qa-probe` 兜底为 `· 本机` + `暂无索引评分` + `1 项权限 · 1 项危险`（`docs/plugin-install-shots/0620-local-index.png`） |
| 真机 · 抽屉 | 点 `键盘输入提供器` 详情：胶囊 `官方 / 本机装载 · 未上架 / 已启用`，摘要、开关、`权限 1 项 · 1 项危险 · 清单 permissions`（`device` 危险高亮 + 解释）、信任与完整性、依赖与互斥、插件配置、标签（`0620-local-detail-top.png`、`0620-local-detail.png`） |

### 24.4 已知边界

- 展示元数据（摘要/标签/评分/下载量/发布者）仍是按 id 的内置文案表，不是宿主索引下发；
  不在表里的从文件安装插件走通用兜底（明确显示「暂无索引评分」）。
- 当前机器上「本机已装 · 未上架」仍不参与搜索/筛选/排序（区块仅在无搜索、无分类、非「仅可更新」时显示）。

## 25. 续作十九（12:35–12:55）：主题对比度方案 A/B 合并修复（0.6.20 → 0.6.21）

### 25.1 根因与改动

- A/C 原先共用 `#4285F4` 作为强调背景，C 又使用白字，普通字号仅 `3.56:1`；A 使用深字但只有 `3.56:1` 的另一组旧读数实际来自白字版本。强调色同时承担背景与文字两种角色，单一令牌无法同时满足。
- **方案 B（A 主题）**：`--text-on-accent` 从 `#FFFFFF` 改为 `#0B0F15`，保留 A 的蓝色强调背景；按钮字与强调文字均为 `5.39:1`。
- **方案 A（C 主题）**：`--accent` 与 `--focus-ring` 从 `#4285F4` 加深为 `#2563EB`，保留白字；`--accent-weak` 微调为 `#2E6DD9`，使弱强调文字在浅底上也达到 `4.62:1`。
- `src/theme.css`、`src-tauri/src/shell/theme.rs`、`src-tauri/src/plugins/core_theme_a.rs` 三处同步；`ThemeDemo.svelte` 新增第三组「强调文字 / 底色」对比度。
- `theme_gate` 新增 WCAG 相对亮度回归测试，自动守住三主题正文、按钮字、强调文字及 C 弱强调文字的普通字号 AA（≥4.5:1）。

### 25.2 验证结果

| 主题 | 正文 / 底色 | 按钮字 / 强调 | 强调文字 / 底色 | 结论 |
| --- | ---: | ---: | ---: | --- |
| A 纯黑 | 16.33:1 | 5.39:1 | 5.39:1 | 全部 AA |
| B 柔光 | 15.65:1 | 8.49:1 | 8.62:1 | 全部 AA |
| C 浅色 | 17.75:1 | 5.17:1 | 4.90:1 | 全部 AA |

- 独立 Python 复算与页面 `getComputedStyle` 读数一致；C hover 白字 `#FFFFFF on #2B63CC` 为 `5.59:1`，C 弱强调文字 `#2E6DD9 on #F7F9FC` 为 `4.62:1`。
- `npm run check` 通过；9 个相关门禁共 **90 项**全通过（`theme_gate` 由 9 增至 10）；`probe:win` 20/20、`probe:sync` ALL PASS。
- release 壳真机截图：`docs/windows-ui-0620-theme-{a-key,b-key,c}.png`；安装版复验：`docs/windows-installed-0621-theme-c-final.png`、`docs/windows-installed-0621-theme-a-final.png`，最终回到 A 纯黑 / 单档。
- 发布：`release.ps1 -Bump patch` 升到 **0.6.21**；首跑 MSI 再遇残留 `fluxhub.exe` 文件占用（`os error 32`），清进程后 `-Bump none` 重跑，14 项校验全 PASS，`FluxHub_0.6.21_x64_en-US.msi` 55.58 MiB。
- 2026-12-16 18:05 同版本重打：把 §28/§29（未上架插件区分「随宿主 / 侧载」+ 本机目录源 `FLUXHUB_LOCAL_REPO_DIR`）打进 0.6.21；18:12 再打进 §29.5 的 entryId 绕过补丁；两次 `release.ps1 -Bump none` 均 14 项全 PASS，MSI 更新为 **55.61 MiB**（最终 sha256 `e1af129a…`），安装版仍 `v0.6.21`。


## 25. 续作十九（12:51–12:58）：「仅可更新」可更新为 0 专属空态（0.6.21 工作树）

范围：`src/lib/components/MarketView.svelte`、`src-tauri/tests/market_gate.rs`（对应 §22.6 / §24.4 未做项之一）。

### 25.1 改动

- 网格空态分支：`list.length === 0` 时若 `filter === 'updates' && updateCount === 0`，显示专属「已是最新」空态
  （`role="status"`）：标题「已是最新：没有可更新的插件」+ 说明「宿主已装 N 个 · 可更新 0 个；本地仓库
  M 个 .fxp 的版本都不高于宿主当前版本，所以『仅可更新』为空是正常状态（市场不做降级，同版本不重装）」+
  「查看全部插件」按钮（`filter = 'all'`）；其余空态（有搜索词/分类无命中或可更新>0 但被过滤掉）仍走原
  通用 `.no-hit` 文案。样式 `.no-hit.up-to-date`（居中堆叠、标题 `--ok-fg`、说明限宽 460px）。
- `market_gate::frontend_mirrors_kernel_contract` 增断言：视图必须含「已是最新：没有可更新的插件」、
  `filter === 'updates' && updateCount === 0`、「查看全部插件」，防以后退回复用通用文案。

### 25.2 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 443.50 kB / gzip 139.93 kB，无警告） |
| `market_gate` | 14/14 |
| 真机（隔离库，`docs/plugin-install-shots/`） | 点顶栏「仅可更新 0」→ 空态显示「已是最新：没有可更新的插件 / 宿主已装 14 个 · 可更新 0 个；本地仓库 10 个 .fxp 的版本都不高于宿主当前版本…（市场不做降级，同版本不重装）」+「查看全部插件」（`0620-updates-empty.png`）→ 点按钮回到「全部」筛选与卡片网格（`0620-updates-back-all.png`） |

### 25.3 仍未做（承接 §22.6 清单）

- 未上架插件的安装/更新判定与纳入搜索/筛选/排序（§24.4）。
- 「可更新条目为 0」的真机根因仍在本机仓库与宿主同版本；市场卡片「更新 vX」按钮仍缺由仓库条目直接触发的真机场景。


## 26. 续作二十（12:55–13:10）：「可更新条目」真机场景（旧版本 fixture + 市场卡片更新按钮）

对应 §22.6 / §25.3 第 2 项：仓库与宿主同版本导致可更新恒为 0，市场卡片「更新 vX」按钮缺真机触发。

### 26.1 场景搭建（不改生产仓库包）

- 新增 `scripts/qa_update_fixture.py`：从 `plugins/<dir>/flux.plugin.json` 复制清单、只改 `version`
  （默认 `acme.xtream` → `0.6.0`，低于仓库 `0.7.0`），按改写后的清单重新算 `sha256:` 签名并打成
  `build/qa/<id>-<version>.fxp`；不触碰 `build/fxp/` 里的 10 个仓库包（`market_gate` 的仓库断言不变）。
  用法：`python3 scripts/qa_update_fixture.py [--plugin acme.xtream] [--version 0.6.0] [--out build/qa]`。
- 真机场景在隔离库 `FLUXHUB_DATA_DIR=E:/AI/.cache/fluxhub-upd-1220` 上跑（不碰真实库）：
  ① 启动 → 插件市场 → 滚到底在「按路径预检」粘贴 `build/qa/com.acme.xtream-0.6.0.fxp` 回车；
     `auto` 判定未装 → 九步 install（签名合法、仅 `network`）→ banner「已安装…v0.6.0…默认禁用」；
  ② 市场卡片立刻按「已装 v0.6.0 < 仓库 v0.7.0」显示 `可更新 · 次版本更新` 标签与 `更新 v0.7.0` 按钮，
     顶栏 `已装 14 · 仅可更新 1`、卡片副标题 `v0.7.0 · acme · 本机 v0.6.0`；
  ③ 打开卡片开关启用旧版（`已启用` toast、本机 14 启用 14）后重启；
  ④ 重启后点 `已装` 筛选，卡片仍指 `更新 v0.7.0`，点击卡片自身更新按钮（前端传 `mode: 'update'`）→
     `plugin_install_inspect` 判 `update`（`replaces: 0.6.0`，无需确认）→ `plugin_install_commit`
     走 `installer::commit_replace` → banner「已更新「XTream Codes 源」v0.6.0 → v0.7.0
     （.fxp 九步 · 已签名 · 保持启用 · 已落盘）」、卡片变 `已装 · v0.7.0`、开关仍开、仅可更新 0；
  ⑤ 再次重启：仍 `v0.7.0` 且启用（`本机 14 · 启用 14`、`仅可更新 0`）；点 `仅可更新 0` 显示 §25 的
     「已是最新」专属空态（此时是真实更新后的 0，而不是初始基线）。

### 26.2 验证

| 项 | 结果 |
| --- | --- |
| `python scripts/qa_update_fixture.py` | 生成 `build/qa/com.acme.xtream-0.6.0.fxp`（821 B，清单 `id=com.acme.xtream version=0.6.0`，`sha256:` 签名自洽） |
| 真机 · 旧版包安装 | 隔离库按路径预检 → banner「已安装「XTream Codes 源」v0.6.0（.fxp 九步完成 · 已签名 · 默认禁用 · 已落盘）」、`本机 14 · 启用 13 · 仅可更新 1` |
| 真机 · 更新卡片 | `已装` 筛选下卡片显示 `本机 v0.6.0`、`可更新 · 次版本更新`、`更新 v0.7.0`（`0621-update-card.png`） |
| 真机 · 启用后更新 | 开关启用（`已启用` toast）→ 重启后点卡片 `更新 v0.7.0` → 直接提交无确认条 → banner「已更新…v0.6.0 → v0.7.0（已签名 · 保持启用 · 已落盘）」、卡片 `已装 · v0.7.0`、顶栏 `仅可更新 0`（`0621-update-enabled.png`、`0621-update-done.png`） |
| 真机 · 重启持久化 | 重启后 `已装` 筛选仍 `已装 · v0.7.0`、开关启用、`已装 14 · 可更新 0 · 本机启用 14/14`（`0621-update-restart.png`）；点 `仅可更新 0` → 「已是最新」空态（`0621-update-empty.png`） |

### 26.3 边界

- 这是 QA 夹具场景（旧版本 `.fxp` 只放在 `build/qa/`，不随宿主发布，也不混进本地仓库 `build/fxp/`），
  用来验证「仓库高于本机」时的市场卡片更新入口；生产仓库当前仍与宿主内置版本同版本。
- `scripts/qa_update_fixture.py` 改版本号后重算签名，只适用于 `trust_level: signed` 且未签第三方密钥的开发夹具。


## 27. 续作二十一（13:06–13:22）：未上架区块接入搜索 / 分类 / 排序 + 筛选态收起文件入口

承接 §24.4 / §25.3：`本机已装 · 未上架` 此前只在「无搜索词、无分类、非仅可更新」时整块展示，
既搜不到也按分类筛不到（例如 `core.keyboard` 搜「键盘」无结果、侧栏没有「播放引擎」类）。内置插件
仍不做本机更新源（§26 结论），但索引元数据既然已补齐，就应能像上架条目一样被检索。

### 27.1 改动（`MarketView.svelte` + `market_gate`）

- 新增 `localEntries = $derived(localOnly.map(localEntryOf))`；`localList = $derived(filter === 'updates'
  ? [] : browse(localEntries, { category: cat, text, sort }))`——未上架插件与仓库条目共用 `marketModel.browse`
  的搜索（名称/ID/摘要/标签）、分类与排序，不另写一套匹配规则；「仅可更新」明确排除未上架（没有更新包）。
- 空态与列表判定改为「仓库 + 本机」合并：`list.length === 0 && localList.length === 0` 才画空态；
  搜「键盘」/点「播放引擎」只命中本机条目时不再先冒出「没有匹配的插件」。
- 未上架区块只在 `localList.length > 0` 时显示；被搜索/分类收窄时标题追加
  ` · 命中 n/m`（如 `本机已装 · 未上架 · 命中 1/6`），说明文字补「搜索、分类与排序对它们同样生效；
  「仅可更新」不含未上架插件」。
- 侧栏 `countOf` 改为统计 `[...demo, ...localEntries]`：侧栏新出现「播放引擎 1」，输入设备 1→2、
  视图扩展 1→3；标题从「10 个插件」改为「10 个上架 · 6 个本机」。
- 「＋ 从文件安装 .fxp / 按路径预检」是动作不是结果：仅在 `!text.trim() && cat === null && filter === 'all'`
  时渲染，搜索/分类/仅已装/仅可更新时收起，命中结果直接贴顶（避免空分类下安装卡挡在唯一命中行前面）。
- `market_gate::frontend_mirrors_kernel_contract` 增断言：`localEntries/localList`、`browse(localEntries, ...)`、
  合并空态条件、`all = [...demo, ...localEntries]`、`命中 ${localList.length}/${localOnly.length}`、
  「个上架 · {localOnly.length} 个本机」、文件入口显隐条件。

### 27.2 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 443.96 kB / gzip 140.22 kB，无警告） |
| `market_gate` | 14/14 |
| 真机 · 标题/侧栏（隔离库 `fluxhub-upd-1220`：xtream 0.7.0 + 6 个内置） | 标题「10 个上架 · 6 个本机」；侧栏 全部 16、播放引擎 1、输入设备 2、视图扩展 3（`0621-local-filter-top.png`） |
| 真机 · 分类 | 点「播放引擎」→ 无仓库卡片、无「没有匹配」空态、文件安装卡收起，直接显示 `本机已装 · 未上架 · 命中 1/6` 与 `MPV 播放引擎` 行（`0621-local-cat-play.png`） |
| 真机 · 搜索 | 搜索框粘贴「键盘」→ `命中 1/6`、`键盘输入提供器 com.fluxhub.core.keyboard · v0.6.0 · 输入设备 · fluxhub`（`0621-local-search-keyboard.png`） |
| 真机 · 无命中 | 搜 `zzz-no-match` → 仅通用「没有匹配的插件：清掉搜索词或把筛选切回『全部』。」、无本机区块、文件入口收起（`0621-local-search-nohit.png`） |

### 27.3 边界

- 侧栏「全部」16 = 10 上架 + 6 本机；底部统计仍写本机已装/可更新（14 / 0），`仅可更新` 不含未上架。
- 未上架插件仍无安装/更新判定与本机更新源（内置随宿主升级，侧载插件继续走「从文件安装 .fxp」）。
- 排序对未上架行同样生效（共用 `browse` 的 rating/downloads/name），未给未上架行单独做排序控件。

## 28. 续作二十二（13:15–13:40）：未上架条目区分来源（随宿主 / 侧载 .fxp）+ 侧载更新入口

承接 §27.3 边界：`本机已装 · 未上架` 把「随宿主发行的内置插件」和「从文件安装的侧载 .fxp」
混成同一行，原来只能靠 `trust === 'official'` 猜（官方签名的侧载包合法，会误判成内置）；
侧载包落库的真实 sha256 / 体积也从没露出来；侧载更新只能自己翻到底部找「从文件安装 .fxp」。

### 28.1 宿主：扫描结果带来源与已装包事实（`host_api.rs`）

- `plugin_scan_all` 每条新增三个字段：`origin`（`"builtin"` / `"sideload"`）、`sha256`（侧载为
  已装 .fxp 的真实摘要，内置为 `null`）、`size`（侧载为包体积，内置 `null`）。
  来源只认 `app.plugins/installed` 有记录（经 `plugin_install_inspect/commit` 写入），不靠 trust 猜。
- `installed_map()` 改为锁内 `handle.storage.ns_get` 的纯读实现；`plugin_scan_all` 不再走 `with_db/ensure_db`
  ——保留「扫一眼插件清单不凭空造临时库」（`fh_host_shutdown.closed` 可解释）的边界。
- 单测：九步安装后 scan 里 `origin=sideload / sha256 / size` 与仓库索引一致、内置 `core.mpv` 为
  `origin=builtin` 且 `sha256/size` 为显式 `null`，重启后来源不丢；升级后 sha256/size 换成新包。
  `host_contract_gate` 增 scan 字段断言（18/18）。

### 28.2 前端：来源可辨、摘要可见、侧载更新有入口（`MarketView.svelte` / `types.ts` / `bridge/index.ts`）

- `PluginMeta` 增 `origin / sha256 / size`，预览桥扫描项补齐同形状。
- `localEntryOf`：`sha256: p.sha256 ?? ''`、`size: p.size ?? 0`；兜底摘要/标签按来源区分
  （侧载：「从本机 .fxp 侧载安装」/`['侧载']`；内置：「本机已装载」/`['内置']`）。
- 未上架行：来源徽章 `侧载 .fxp`（title 写明 `app.plugins/installed` 有包记录）/`随宿主`；
  侧载行多一枚 `sha 前 12 位…` 标签；区块说明改为 `N 个侧载 .fxp · M 个随宿主`。
- 宿主详情抽屉：徽章按来源写 `侧载 .fxp · 未上架` / `随宿主发行 · 未上架`；新增 `sideloadTrustText()`
  （侧载不再套用「下载后仍以索引 sha256 为准」，而是「完整性以已装记录里的真实包摘要为准」）；
  `kv` 对侧载展示完整「已装包 sha256」与「包大小（上限 64 MB）」；新增「更新方式」段：
  - 侧载：说明同 ID 更高版本 .fxp 预检自动走 update 并保留启停，同版本/更低版本会被拒；
    按钮「去选择 .fxp 更新」→ `gotoSideloadUpdate()`：关抽屉、清搜索/分类、切回全部、
    `scrollIntoView` 到 `.fxp-pick` 并聚焦路径输入框（`fxpPathEl`）。不另写更新逻辑，复用 `mode=auto`。
  - 内置：写「随宿主发行：版本跟宿主一起升级，不在市场里单独安装或更新」。
- `scripts/qa_update_fixture.py` 增 `--id` / `--name`（改清单 id/显示名并重算签名），用于造仓库里
  没有的侧载包；`market_gate::frontend_mirrors_kernel_contract` 增对应源码断言（14/14）。

### 28.3 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 446.68 kB / gzip 141.63 kB，无警告） |
| 门禁 | `market_gate` 14/14、`host_contract_gate` 18/18、`installer_gate` 8/8；`host_api::tests::plugin_` 4/4 |
| 探针 | `probe:win` 20/20、`probe:sync` ALL PASS |
| 真机 · 侧载安装（隔离库 `fluxhub-side-1222`：`qa_update_fixture.py --id com.acme.xtream.side --name "XTream 侧载测试" --version 0.7.1` → 按路径预检） | toast「已安装「XTream 侧载测试」v0.7.1（.fxp 九步完成 · 已签名 · 默认禁用 · 已落盘）」；标题 `10 个上架 · 7 个本机`；未上架区块写 `7 个不在本地仓库的已装插件：1 个侧载 .fxp · 6 个随宿主`（`0621-sideload-installed.png`） |
| 真机 · 未上架行（重启后无 toast 复核） | `XTream 侧载测试` 行：`侧载 .fxp` 徽章 + `com.acme.xtream.side · v0.7.1 · 内容源 · 本机`；标签 `侧载 / 暂无索引评分 / 1 项权限 / sha 9ec7a371393…`；其余内置行均为 `随宿主`（`0621-sideload-row.png`） |
| 真机 · 启用 | 点该行开关 → toast「「XTream 侧载测试」已启用（宿主注册表）· 已落盘」、`本机 14 · 启用 14`、`本机启用 14/14`（`0621-sideload-enabled.png`） |
| 真机 · 详情抽屉 | 徽章 `已签名 / 侧载 .fxp · 未上架 / 已启用`；信任说明「包内签名在安装链里校验过；侧载 .fxp 不在本地仓库索引里，完整性以已装记录里的真实包摘要为准」；kv `已装包 sha256 9ec7a371…e351269`、`包大小 834 B（上限 64.00 MB）`、包来源写明 `app.plugins/installed`；「更新方式 · 侧载 .fxp」+「去选择 .fxp 更新」按钮（`0621-sideload-detail-integrity.png`） |
| 真机 · 去选择更新 | 点按钮 → 抽屉关闭、筛选回「全部」、路径输入框获焦并居中，banner「「XTream 侧载测试」是侧载插件：在下面填同 ID、更高版本的 .fxp 路径预检（自动判定为「更新」并保留启停状态）」（`0621-sideload-goto-update.png`） |
| 真机 · 侧载更新 | 粘贴 `com.acme.xtream.side-0.7.2.fxp` 回车 → toast「已更新「XTream 侧载测试」v0.7.1 → v0.7.2（.fxp 九步 · 已签名 · 保持启用 · 已落盘）」，`本机启用 14/14`（`0621-sideload-updated.png`） |
| 真机 · 重启 | 重启同库：未上架行 `com.acme.xtream.side · v0.7.2 · 内容源`、`侧载 .fxp`、开关仍启用、`sha 819d0b34f5dc…` 已换成新包摘要（`0621-sideload-restart.png`） |
| 真机 · 内置对照 | 键盘输入提供器详情：`官方 / 随宿主发行 · 未上架 / 已启用`，包来源「内置于宿主发行（未上架本地 .fxp 仓库，无包摘要与体积）」；「更新方式 · 随宿主升级」写「版本跟宿主一起升级，不在市场里单独安装或更新」（`0621-builtin-detail.png`、`0621-builtin-update.png`） |

### 28.4 边界

- 侧载更新仍需用户自备更高版本 `.fxp`；可选「本机目录源」与内置插件更新源仍未做（§26 结论不变）。
- 来源/摘要/体积只覆盖经 `plugin_install_commit` 落库的 .fxp；没有「卸载」与「回滚到旧版本」。
- 详情抽屉里的 `sha256` 是当前已装记录值；仓库条目的索引摘要仍只在仓库卡片详情里展示。

## 29. 续作二十三（13:40–14:20）：可选「本机目录源」——侧载插件的仓库式安装/更新（§22.6 收尾）

承接 §28.4 边界：侧载插件只能手动贴 `.fxp` 路径更新。本轮加一个**显式可选、默认关闭**的
本机目录源：设置 `FLUXHUB_LOCAL_REPO_DIR` 后，目录第一层的 `.fxp` 进市场列表（标 `本机源 · 未上架`），
未装的可从卡片安装、已装更低版本的可从卡片更新；不内置默认目录、不联网、**不给随宿主发行的
内置插件做更新源**（§26 结论不变）。

### 29.1 宿主：`shell/local_repo.rs`（新）+ `host_api.rs`

- 新模块 `shell/local_repo.rs`：`ENV_DIR = "FLUXHUB_LOCAL_REPO_DIR"`、`MAX_LOCAL_FILES = 32`；
  `dir() / list(excluded) / find(id) / list_in(dir, excluded)`。
  - 只看目录第一层 `*.fxp`（扩展名大小写不敏感、按文件名排序保证结果确定），最多 32 个；
    空文件、超过 64MB、坏 zip、读不到清单、非法 semver 一律跳过并记日志。
  - 同一 id 多个包取 semver 最高版本（`1.10.0 > 1.9.0` 按数字序）；同版本先到先得。
  - `excluded` 里的 id 跳过：本地仓库已上架的 10 个 id 以仓库为准；`host_builtin_ids()` 把
    「注册表里有、但 `app.plugins/installed` 无记录」的随宿主插件（`com.fluxhub.core.*` 等）排除。
  - 这里只解析清单 + 现算真实字节 sha256/体积；验签与完整性仍在内核九步 ①–⑥ 的 `inspect`。
- `plugin_repo_list`：每条新增 `source: "repo" | "local"`，`local` 项额外带 `path`；仓库 10 条在前、
  本机源按 id 排序追加。
- `resolve_install_bytes`：`entryId` 先查编译期仓库，再查 `local_repo::find(id)`（`source = "local:{id}"`）；
  抽出 `read_fxp_file()`（`.fxp` 后缀 + ≤64MB）给「按路径预检」与本机源共用。前端仍带
  `expectSha256 / expectSize`：列表之后目录被换包的 TOCTOU 由完整性闸在九步前拦下。
- 单测：
  - `shell::local_repo::tests::list_in_picks_highest_version_and_skips_bad_or_excluded`（最高版本、
    扩展名大小写、排除名单、坏包/非 .fxp、真实摘要与体积、目录不存在返回空）。
  - `shell::host_api::tests::local_repo_dir_lists_sideload_source_and_updates_from_card`（环境变量
    启用后列表 = 10 repo + 1 local；与仓库/内置重复 id 被跳过；卡片装 → 九步落库 → 启用；
    目录换 1.1.0 → 更新走 `commit_replace` 保持启用、catalog 写 1.1.0；过期列表 expect 被摘要/体积闸挡下）。
  - `plugin_install_nine_steps_repo_and_persist_across_restart` 与
    `market_gate::local_repo_embedded_fxps_are_real_signed_packages` 改为按 `source == "repo"` 计数
    10 条，环境变量偶然设置时也稳健，并断言 `source` 只可能是 `repo` / `local`。

### 29.2 前端：`MarketView.svelte` / `marketModel.ts` / `bridge/index.ts`

- `MarketEntry.source?: 'repo' | 'local'`；`RepoItem.source/path`；`loadRepo` 按来源装配，
  兜底摘要/标签/发布者改为本机源口径（`（本机目录源 .fxp，未上架）` / 空标签 / `本机`）。
- 标题 `本地索引 · 内核 v… · {repoCount} 个上架 · +{localSrcCount} 本机源 · {localOnly.length} 个本机`；
  侧栏说明 `本地仓库 N 个真实 .fxp（体积）＋ 本机目录源 n 个（FLUXHUB_LOCAL_REPO_DIR，未上架）`；
  「已是最新」空态文案改「本地仓库与本机目录源 N 个 .fxp」。
- 卡片：本机源条目在标签行首加 `本机源 · 未上架`（`.tag.src` 强调色），装后 `.name` 只留通用 `本机` 徽章；
  `.name` 改 `flex-wrap: wrap; gap: 2px 6px`——徽章多到一行放不下时折行，不再把插件名截成 `XT…`。
- 详情抽屉：徽章加 `本机源 · 未上架`；`localSourceTrustText()` 说明「未上架本地仓库，摘要取目录内
  真实包字节，验签仍在九步预检」；kv 加 `包来源 本机目录源（FLUXHUB_LOCAL_REPO_DIR）· 未上架本地仓库`。
- `commitPlan` 成功并 `scanPlugins()` 后 `await loadRepo()`：本机目录换包后卡片状态立即对齐；
  `updateCount` / 「仅可更新」自动包含本机源列出的侧载插件。
- 侧载未上架宿主详情「更新方式」补一句：可把更高版本 `.fxp` 放进本机目录源重开市场直接出「更新」卡片。
- 预览桥 `previewRepo` 项补 `source: 'repo'`。
- `market_gate` 断言新增：`source?: 'repo' | 'local'` / `source: localSrc ? 'local' : 'repo'` /
  `localSrcCount` / `+{localSrcCount} 本机源` / `tag src` / `本机源 · 未上架` / `localSourceTrustText` /
  `FLUXHUB_LOCAL_REPO_DIR` / `await loadRepo();` / `flex-wrap: wrap` / `gap: 2px 6px` 等。

### 29.3 验证

| 项 | 结果 |
| --- | --- |
| `npm run check` | 通过（`src-tauri/assets/index.html` 448.28 kB / gzip 142.13 kB，无警告） |
| 门禁 | `market_gate` 14/14、`host_contract_gate` 18/18、`installer_gate` 8/8、`selftest_gate` 4/4；`cargo test --no-default-features --lib` 299 passed |
| 探针 | `probe:win` 20 passed / 0 failed、`probe:sync` ALL PASS |
| 真机准备（隔离库 `fluxhub-localsrc-1222e`，`FLUXHUB_LOCAL_REPO_DIR=build/qa/local-src-1222`） | 目录含：`xtream-side.fxp`（`com.acme.xtream.side` v0.7.1）、`com.acme.xtream-9.9.9.fxp`（与仓库重复 id）、`com.fluxhub.core.mpv-9.9.9.fxp`（内置 id）、`broken.fxp`（坏包） |
| 真机 · 顶部与排除 | 标题 `10 个上架 · +1 本机源 · 6 个本机`；侧栏 `全部 17`；说明 `本地仓库 10 个真实 .fxp（9.6 KB）＋ 本机目录源 1 个（FLUXHUB_LOCAL_REPO_DIR，未上架）`；重复 id / 内置 id / 坏包都没有出现（`0622-local-src-top.png`） |
| 真机 · 卡片 | `XTream 侧载测试` + tags `内容源 / 本机源 · 未上架 / 1 项权限`、`v0.7.1 · 本机`、0.0 评分、按钮「详情 / 安装」（`0622-local-src-card.png`） |
| 真机 · 详情 | 徽章 `已签名 / 本机源 · 未上架 / 未安装`；信任说明「包内签名在九步预检里校验；本机目录源未上架本地仓库，摘要取目录内真实包字节（列表时现算）」；kv `包来源 本机目录源（FLUXHUB_LOCAL_REPO_DIR）· 未上架本地仓库`、sha256 `9ec7a371…e351269`、`834 B（上限 64.00 MB）`（`0622-local-src-detail-top.png`、`0622-local-src-detail-trust.png`） |
| 真机 · 卡片安装 | 点「安装」→ toast「已安装「XTream 侧载测试」v0.7.1（.fxp 九步完成 · 已签名 · 默认禁用 · 已落盘）」；卡片变 `已装 · v0.7.1`、开关关闭、`已装 14`、`本机启用 13/14`（`0622-local-src-installed.png`） |
| 真机 · 目录换包重启 | 把目录文件换成 0.7.2 后重启同库：卡片 `v0.7.2 · 本机 · 本机 v0.7.1`、tag `可更新 · 补丁更新`、按钮 `更新 v0.7.2`、`仅可更新 1`、`可更新 1`（`0622-local-src-update-available.png`） |
| 真机 · 启用 | 点该卡开关 → toast「「XTream 侧载测试」已启用（宿主注册表）· 已落盘」、`本机启用 14/14`（`0622-local-src-enabled.png`） |
| 真机 · 更新 | 点「更新 v0.7.2」→ toast「已更新「XTream 侧载测试」v0.7.1 → v0.7.2（.fxp 九步 · 已签名 · 保持启用 · 已落盘）」；卡片 `已装 · v0.7.2`、开关开启、`可更新 0`、`已装 14`（`0622-local-src-updated.png`） |
| 真机 · 重启复核 | 重启同库：仍 `v0.7.2`、开关开启、`已装 · v0.7.2`、`可更新 0`、`本机启用 14/14`；本机已装 · 未上架区块回到 `0 个侧载 .fxp · 6 个随宿主`（`0622-local-src-restart.png`） |

### 29.5 补丁：堵住 `entryId` 绕过列表过滤（18:08，0.6.21 工作树）

- **问题**：`local_repo::find(id)` 原用 `list(&[])`，不带排除名单；而列表 `plugin_repo_list` 用
  `仓库 id + host_builtin_ids()` 排除。于是有人把同 id（仓库 id 或 `com.fluxhub.core.*` 内置 id）的
  `.fxp` 放进目录，直接对 `plugin_install_inspect { entryId }` 传该 id 就能绕开列表过滤，
  把仓库条目/宿主内置插件顶替成侧载包（`origin=sideload`、不再随宿主升级）。正常 UI 点不到
  （卡片已被列表过滤），但命令台/直接 invoke 可达。
- **修复**：
  - `local_repo::find(id, excluded)` 改为接受排除名单，与 `list(excluded)` 同口径；
  - 抽出 `local_source_excluded_ids(repo)`（仓库 id + 随宿主内置 id），`plugin_repo_list` 与
    `resolve_install_bytes` 共用同一份名单——后者按 `entryId` 取包前先算排除名单再 `find`；
  - 失败文案明确「仓库/内置 id 不从本机目录安装」。
- **门禁**：`local_repo_dir_lists_sideload_source_and_updates_from_card` 增绕过断言——目录里放
  `com.acme.xtream`（仓库）与 `com.fluxhub.core.mpv`（内置）的同名 9.9.9 冒充包，从 `entryId`
  预检仓库 id 必须解析成 `repo:…` 且版本是仓库的 0.7.0、内置 id 必须 `E_NO_PACKAGE` 拒绝。
- **验证**：lib 299 passed；`market_gate` 14/14、`host_contract_gate` 18/18、
  `installer_gate` 8/8、`selftest_gate` 4/4。

### 29.4 边界

- 目录源必须显式设置 `FLUXHUB_LOCAL_REPO_DIR`；未设置时市场行为与之前完全一致（无默认目录、不联网）。
  目录内容在打开市场时读取；安装/更新成功后自动 `loadRepo()`，其余时刻换包需重开市场。
- 最多 32 个 `.fxp`、单包 ≤64MB、只看第一层；同 id 取最高版本；与仓库重复的 id 以仓库为准；
  随宿主内置插件不从本机目录更新（可用但必须显式走「从文件安装」路径，与之前一致）。
- 没有网络仓库/下载、没有「卸载」与「回滚」；Windows 安装版快捷方式不会自动带该环境变量，需用户
  自行在系统环境变量或命令行里设置。

## 30. 续作二十四（18:11–18:20）：三主题危险按钮对比度全检 + C 主题补丁（0.6.22）

承接 §25 的三主题对比度工作：用户要求把「方案 B 的 `--text-on-accent` 影响元素」那套元素级检查
扩展到 B、C 主题，覆盖 `--text-on-accent` 的全部落点（主色底 / hover 底 / 危险确认底）。

### 30.1 三主题对比度矩阵（WCAG 2.1，相对亮度）

| 场景（背景令牌） | A 纯黑 | B 柔光 | C 浅色 | 判定 |
| --- | ---: | ---: | ---: | --- |
| 主按钮/胶囊/播放键/分段选中/开关点/时间胶囊（`--accent`） | 5.39 | 8.49 | 5.17 | 全达标 |
| hover 态主按钮（`--accent-hover`） | 7.15 | 10.60 | 5.59 | 全达标 |
| 危险确认按钮（`--warn-fg` = `--warning`） | 9.93 | 7.02 | **3.68 → 5.09** | **C 修复前不达标** |

- 根因：C 主题 `--warning=#B37A18` 上 `--text-on-accent=#FFFFFF` 仅 3.68:1（普通字号 AA 需 4.5:1）；
  之前只验过「按钮字 / --accent」，未覆盖「危险按钮 / --warn-fg」这一组合。
- 附带发现：SettingsView 分段选中内等宽备注 `.seg button.on em` 带 `opacity:.82`，合成后 A=4.36、C=4.01；
  属刻意弱化的辅助小字，非本次修复目标，记录为已知临界项。
- 附带发现：ReaderDemo `.cover` 封面首字原为硬编码 `#fff` on `--accent`，A/B 仅 3.56 / 2.18。

### 30.2 修复（不动令牌同构表、不影响 A/B）

- `MarketView.svelte`：危险确认按钮 `.primary.danger` 原 `color: var(--text-on-accent)`，
  新增 C 专用覆写 `:global([data-theme='C']) .primary.danger { color: var(--text-1) }`，
  用 C 正文深色 `#0B1220` on `#B37A18 = 5.09:1`；A/B 保持原样。
- `ReaderDemo.svelte`：`.cover` 硬编码 `color: #fff` 改 `color: var(--text-on-accent)`，
  三主题分别 5.39 / 8.49 / 5.17，全达标且语义正确（封面首字=强调底上的文字）。
- `theme_gate.rs` 的 `text_contrast_meets_wcag_aa` 增断言：C 危险按钮 `text-1` on `warning` ≥4.5；
  并做源码扫描锁定前端两处覆写存在，防「只改令牌忘改组件」。

### 30.3 验证

- `npm run check` 通过；9 个门禁 90/90（theme_gate 10/10，含新增断言）。
- `probe:win` 20/20、`probe:sync` ALL PASS；release 壳构建成功。
- 真机（release 壳）：C 主题令牌面板 `正文 16.33 / 按钮字 5.17 / 强调文字 4.90` 全 AA，
  `--warning=#B37A18`、`--text-1=#0B1220` 已生效；阅读器封面首字深色清晰。
  截图：`docs/windows-ui-0622-theme-page.png`（C）、`docs/windows-ui-0622-reader-c.png`。
- 危险确认按钮需实际安装流程（有副作用）才出现，未实装；由源码断言 + 数学复算（5.09:1）锁定。
- 安装版 **0.6.22** 复验：`v0.6.22`（左下角）、C 主题 `17.75 / 5.17 / 4.90`、
  `--warning=#B37A18` / `--text-1=#0B1220` 已生效；最终回到 A 纯黑 / 单档。
  截图：`docs/windows-installed-0622-theme-c.png`、`docs/windows-installed-0622-theme-a-final.png`。
  MSI `FluxHub_0.6.22_x64_en-US.msi` 55.61 MiB，14/14 发布校验全 PASS。

## 31. 续作二十五（18:26–）：卸载闭环——侧载插件零残留移除（0.6.22 工作树）

承接 §23.5 / §29.4 反复点名的「没有卸载」边界。安装→更新已走真九步并落库，唯独卸载
只有内核能力（`Registry::uninstall`）没接出来。本轮把它接成完整闭环：**侧载 .fxp 可卸载、
随宿主发行插件不可卸载**，卸载后配置/插槽/已装记录一并清除、重启不复活。

### 31.1 宿主：`plugin_uninstall`（`host_api.rs`，进 `SHARED_COMMANDS` 三壳共享）

- 只认 `app.plugins/installed` 有记录的 `.fxp` 侧载包：内置插件（注册表有、无已装记录）
  报 `E_BUILTIN`（随宿主升降级、无卸载语义），未知 id 报 `E_NOT_INSTALLED`，缺 id 明确报错——
  都不是静默 no-op。这条与 §29.5 的 `entryId` 过滤同口径：内置 id 不从「安装/卸载」路径被顶替。
- 内核 `Registry::uninstall` 禁用 + 撤插槽 + 移出注册表，返回**内存库**残留条数，≠0 报 `E_RESIDUE`。
  注意内核注册表用的是内存库，它清的配置域不是宿主持久库——这点本轮专门核实过（`plugins/mod.rs`
  的 `Registry::new()` → `Storage::open_in_memory()`）。
- 宿主在**持久库**再清五处，漏一处就会复活或读回旧配置：
  ① `app.plugins/installed` 删该 id；② `app.plugins/disabled` 摘该 id；③ `market.catalog/<id>.version`；
  ④ `kv(ns = plugin_id)` 配置域（`wipe_namespace`）；⑤ `plugin_config(plugin_id)`。
  新增对称 helper `drop_installed_record` / `drop_catalog_version`，与安装侧 `save_*`/`persist_*` 呼应。
- 回包带 `residue/storage/path/problem`：`storage: ephemeral` 时界面说明「临时库，本次进程有效」。

### 31.2 前端：卸载入口 + 二次确认（`MarketView.svelte` / `pluginStore.ts` / `bridge/index.ts`）

- `pluginStore.ts` 新增 `uninstallPlugin(id)` 封装（走 `plugin_uninstall` + 重扫；失败也重扫，
  真值以宿主为准，不做本地乐观删除）+ `UninstallReport` 类型。
- 侧载行、详情抽屉「更新方式」区各加「卸载」按钮（`danger-ghost`，仅 `origin==='sideload'` 出现；
  随宿主插件不显示）；内置插件详情注明「没有卸载语义」。
- 二次确认条复用安装确认样式，写明「清除配置/插槽/已装记录、重启不复活、需重新 .fxp 安装」；
  确认后 `uninstallPlugin` → `loadRepo()` 刷新（目录源同 id 包变回「可安装」卡片）→ 关掉正开着的详情。
- 预览桥补 `plugin_uninstall` mock（删 `previewInstalled`/`previewDisabled`，`residue:0`），
  浏览器预览也能演示卸载闭环。

### 31.3 验证

- 新增单测 `plugin_uninstall_clears_every_store_and_does_not_resurrect`：
  装真实仓库 .fxp → 启用 + 写 `plugin_config` + 写 kv 域 → 卸载（residue=0/storage=persistent/problem=null）
  → 断言五处落库全清、注册表无该插件而内置插件不受影响 → 重启确认不复活 →
  内置 `E_BUILTIN` / 未知 `E_NOT_INSTALLED` / 缺 id 拒绝。
- `npm run check` 通过（450.48 kB）；四门禁 market 14/14、host_contract 18/18、installer 8/8、
  selftest 4/4；全量 lib 300 passed；`probe:win` 20/20、`probe:sync` ALL PASS。
- 卸载走的是前端既有 `host_command` → `dispatch_shared` 通路（与已真机验证过的安装同款），
  命令级真机由上述单测直接驱动 `dispatch_shared` 覆盖；GUI 点击层由 market_gate 文案断言锁定。
- 发布 `release.ps1 -Bump patch` 升到 **0.6.23**：MSI `FluxHub_0.6.23_x64_en-US.msi` 55.62 MiB
  （sha256 `25b03ad5…`），卸旧装新 + 注册表版本 + 安装 exe 哈希 == MSI payload + 三处快捷方式
  14/14 校验全 PASS，安装版 `v0.6.23`。

### 31.4 边界

- 随宿主发行插件（core 13 个）没有卸载语义，只能停用；版本跟宿主升降级。
- 本机目录源里若还留着已卸载插件的同 id 包，卸载后重开市场会把它显示成「可安装」卡片
  （已装记录已删）；这是预期行为——想彻底消失就删掉目录里那个 .fxp。
- 仍不做「回滚到上一版本」「卸载带依赖连带移除」；依赖不构成级联（沿用 §23.5 边界）。

## 32. 续作二十六（18:41–）：插件市场评审后四项修复（0.6.23 工作树；随 0.6.24 发布）

对插件市场做了一次规格对照评审（§4.10 / O8 / §578），修了 4 处落差；当轮未升版本、未出 MSI（用户指示「先不发」），**后随 0.6.24 一并发布**（见 `docs/change-note-2026-12-16.md` §6）。

### 32.1 评审纠正的两处误判（先核实再动手）

- 「宿主未做依赖/冲突预检」→ 实际 `host_api.rs:563-587` 已实现 `E_CONFLICT`/`E_DEPS_MISSING` 拦截，无需改动。
- 「内核门槛未下沉」→ `Manifest` 根本没有 `min_kernel` 字段（只在前端索引 `MarketEntry` 里作展示元数据），无法下沉，设计自洽。
- 保留要修的两项真落差：验签是开发期 `AllowUnsignedDevVerifier`、卸载未走 `on_unload` + 确认未显示影响面。

### 32.2 Plugin on_unload 逆序 dispose（`kernel/registry.rs`）

- `Plugin` trait 增 `on_unload(&mut self, _host)` 默认空实现——20 个 builtin 零改动，仅持子进程/句柄的插件覆写。
- `Registry::uninstall`：`disable`（可逆停用）→ 对目标插件调 `on_unload`（资源级回收）→ 清配置域 → 撤插槽 → 移除；`disable/enable` 不触发 `on_unload`。
- 门禁 `s1_core_gate::uninstall_calls_on_unload_but_disable_does_not`：覆写计数插件断言停用/启用 0 次、卸载恰好 1 次。

### 32.3 卸载确认补全（§578）

- 宿主 `plugin_scan_all` 增 `slots`/`seams`（manifest `contributes` 事实）；`PluginMeta`（`types.ts`）+ 预览桥 mock 同步。
- 确认条列出：插件 ID、影响服务/插槽（seams+slots）、依赖它的已装插件、让出的权限、**此操作不可撤销**。
- 一键重装：卸载成功落 `justUninstalled` → 恢复条「重装」按 id 从仓库/本机源找回条目走九步（`reinstallJustUninstalled`）；纯文件侧载找不到包则引导贴 .fxp。
- market_gate 加断言（`此操作不可撤销`/`影响服务/插槽`/`justUninstalled`/`reinstallJustUninstalled`/`一键重装` + types 的 slots/seams）；host_contract_gate 加 `plugin_scan_reports_contributions_for_uninstall_impact`。

### 32.4 ED25519 双轨验签（`kernel/installer.rs`）

- 内置开发公钥 `TRUSTED_PUBKEY_HEX`（`examples/gen_signing_key.rs` 生成，**私钥 seed 存仓库外 `E:/AI/.fluxhub-signing/dev.seed`**）。
- 新增 `TrustedVerifier`：`ed25519:<128hex>` 用内置公钥验签 → Signed（验不过 Tampered）；`sha256:<64hex>` 走旧 `Sha256DevVerifier` 兼容（不破坏已发版 10 包）；`unsigned` → Unsigned；其它格式 → Tampered。宿主三处 `AllowUnsignedDevVerifier` 切到 `TrustedVerifier`。
- 公开 `verify_ed25519(payload, sig_hex, pubkey_hex)` 供门禁用临时测试密钥验证算法链路（不泄露 dev seed）。
- 工具：`examples/gen_signing_key.rs`（产 seed + 公钥）、`examples/sign_fxp.rs`（读仓库外 seed 给 manifest 产 `ed25519:` 签名，端到端验证通过）。
- 门禁 `installer_gate::trusted_verifier_three_tracks_and_tamper_rejection`：正向 Signed / 错公钥·篡改·非法 hex→Tampered / sha256 兼容 / unsigned / 未知格式 / 测试签名喂生产 verifier 被拒。

### 32.5 验证（0.6.23 工作树；后随 0.6.24 发布）

- `npm run check` 通过（451.94 kB）；lib **300 passed**；门禁 market 14、host_contract 19（+1）、installer 9（+1）、selftest 4、s1_core 23（+1）；`probe:win` 20/20、`probe:sync` ALL PASS。
- 新增依赖 `ed25519-dalek v2`（rsproxy 镜像拉取）。

### 32.6 边界

- 现有 10 个仓库包仍走 sha256 兼容通道（未重签为 ED25519）；新包签名工具已就绪，可逐步替换后摘除 legacy 通道。
- 卸载一键重装只覆盖「仓库/本机目录源里还有同 id 包」的侧载；纯文件路径侧载改为引导贴 .fxp（无包可取，不伪造）。
- 未升版本、未重打 MSI；dev/release exe 未重建。

