# FluxHub · Windows 桌面设计

> 本目录只放 **Windows 桌面（Tauri 2 + WebView2）** 这一形态的设计，不再混入 Linux / 手机 / 平板内容。
> 上游依据：`FluxHub_开发规格说明书.md`（下称「规格书」）与 `docs/p3-windows-acceptance.md`。

## 1. 定位与冻结决策（规格书 §1 · D4）

| 项 | 内容 |
| --- | --- |
| 代码起点 | 全新仓库；Linux 先验证，Windows 随后（S11 收口） |
| 壳体 | Tauri 2 + WebView2（`windows-shell/`，独立 crate） |
| 视频渲染 | **Tauri 2 + mpv `--wid` 子进程嵌入**（不是 WebView 透明合成） |
| 同源前端 | 与 Linux 壳加载**同一份** Svelte 5 bundle（`src-tauri/assets`），不存在第二份前端 |

## 2. 窗口与 DPI（本轮真机验收结论）

- 形态：桌面/电视断点 **≥1280px**，骨架 = 顶栏 56 + 左 Rail 150 + 主区 + 底栏 76（规格书 §7.2）。
- 初始窗口：逻辑 **1120×760**；120 DPI 下 client area = **1400×950 物理像素**。
- 坑位（已修）：GNU 工具链构建的 exe 不会嵌入 DPI 清单，tao 会把配置里的宽高当物理像素。
  壳启动时显式 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` 并在 `setup` 里按
  `LogicalSize(1120,760)` 再设一次尺寸。
- 验收测量前，PowerShell 侧也要先声明 Per-Monitor V2，否则 `GetClientRect` 会被系统
  虚拟化成逻辑像素（曾把正确的 1400×950 误报成 1120×760）。

## 3. 内置播放面：Win32 子窗口 + mpv `--wid`（本轮实现）

实现文件：`windows-shell/src/player.rs`（mpv 后端与窗口）、`windows-shell/src/engine.rs`
（命令归一化、后端契约与共享快照），与 Linux 壳 `src-tauri/src/shell/player_window.rs`
**同一份命令/事件契约**：

- 命令：`play_open { path?, embedded?, engine? }` / `player_cmd { action, ... }` / `player_area { x, y, w, h }` / `player_state`
- 事件：`player:opened` / `player:state`（10Hz）/ `player:first_frame` / `player:loaded` /
  `player:eof` / `player:error` / `player:video` / `player:closed`

窗口层级（「透明洞」的 Windows 实现）：

1. `play_open(embedded=true)` 取主窗口 HWND，用 `CreateWindowExW` 在客户区建一个
   `STATIC` 子窗口，初始区域为窗口居中 62% 宽、16:9（物理像素）；
2. 启动 `tools/mpv/mpv.exe --wid=<子窗口 HWND> --input-ipc-server=\\.\pipe\fluxhub-mpv-<pid> ...`；
3. 页面 `PlayerView` 挂载后上报 `player_area`（CSS 像素）→ 壳按窗口**当前**缩放因子换算成
   物理像素（每次现读 `scale_factor()`，跨屏 DPI 变化后不错位）→ `SetWindowPos` 移动/缩放子窗口；
4. 子窗口天然叠在 WebView2 之上，不需要给 WebView 开透明，也没有透明合成的黑块/闪烁问题。

视频区指针透传（与 Linux 壳 `passthrough` 同一套语义，详见 [`player-interaction.md`](player-interaction.md)）：

- 宿主线程的消息泵截走视频子窗口的鼠标消息（不派发给 `STATIC`）：左键抬起 → 单击/双击判定，
  滚轮 → 音量；`STATIC` 无 `CS_DBLCLKS`，双击用 300ms 双窗 + 12px 容差判定；
- 单击 = 播放/暂停（延迟到双击窗到期兑现）、双击 = 全屏、滚轮 = 音量 ±5%/格（20ms 合并）；
- 所有动作都走与页面控制条同一条 `player_cmd` 通路；全屏变化发 `player:fullscreen { value }`
  同步页面本地状态。

边界（不伪造）：

- 找不到 mpv（`FLUXHUB_MPV` / `<exe>/mpv/mpv.exe` / 逐级向上 `tools/mpv/mpv.exe`）或源不可播 → 明确报错；
- 首帧判定用 mpv `playback-restart` 事件，**不做像素回读**，`non_black_ratio` / `misalignment_px` 如实回 `null`；
- `embedded=false` 走独立 mpv 窗口（外置），事件里 `embedded:false`，页面不切播放页；外置进程由壳托管
  （再次起播/`stop`/退出都会回收，播完发 `player:closed { embedded:false, pid }`）。

mpv 随包位置：`tools/mpv/`（v0.42.0，`mpv.exe` + `d3dcompiler_43.dll`，解压自 `mpv-x86_64-20261210`）。

单引擎 mpv（详见 [`player-engines.md`](player-engines.md)）：2026-12-15 已**取消 libVLC**
（`vlc.rs` 与 `tools/vlc/` 已删除），壳侧只保留随包的 mpv。`EngineCommand` + `EngineBackend` +
`Snapshot` 适配层仍在，后续接新引擎只需实现 trait。`play_open { engine }`（或 `FLUXHUB_ENGINE`）
只接受 `auto` / `mpv`；`vlc` 或其它值明确报错，不静默换引擎。MSI 维持 ~55.5 MiB。

播放结束态：`player:eof` 后页面占位层显示「播放结束」、页头 chip 显示「已结束」，不再转「载入中…」。

## 4. 宿主桥接与权限（本轮补齐）

- `windows-shell/capabilities/main.json` + `permissions/fluxhub.toml`：窗口 label `main` 的
  capability，放行 `host_info` / `host_command` / `set_hit_regions` / `native_event_probe`。
  **Tauri 2 里不匹配 capability 的窗口完全没有 IPC 权限**。
- 原生事件桥：`src/lib/bridge/tauri.ts` 走 `plugin:event|listen`，频道 `fluxhub://native-event`；
  订阅建立后由前端调 `native_event_probe` 触发一次真实后端事件（`RunEvent::Ready` 早于页面 listen，必丢）。

## 5. 构建与验收（GNU 工具链可用）

```powershell
$env:PATH='C:\Users\Guoguo\.cargo\bin;C:\msys64\mingw64\bin;'+$env:PATH
$env:RUSTUP_TOOLCHAIN='stable-x86_64-pc-windows-gnu'   # 仓库 rust-toolchain.toml 仍锁 MSVC

cd E:\AI\FluxHub\windows-shell
cargo build --release
# 真机验收：17 pass / 0 fail / 1 unsupported / 0 skipped（含 MSI 重打）
.\verify.ps1
```

冒烟自动起播（无人工点击）：

```powershell
$env:FLUXHUB_AUTOPLAY='1'   # 或给具体媒体路径
# 可选：FLUXHUB_AUTOSEQ=1 控制条全序列；FLUXHUB_AUTOPTR=1 视频区指针透传；
#       FLUXHUB_AUTOEXT=1 外置 mpv 窗口
$env:FLUXHUB_STATE_DIR='E:\AI\.cache\fluxhub-autoplay'
.\windows-shell\target\release\fluxhub.exe
# 日志：<state>/boot.log、<state>/mpv.log
```

## 6. 打包（MSI，2026-12-15 已产出）

- `@tauri-apps/cli@2.13.1` 为仓库 devDependency；`tauri.conf.json` 的 `bundle.resources`
  把 `../tools/mpv/mpv.exe`、`../tools/mpv/d3dcompiler_43.dll` 映射到安装目录 `<install>/tools/mpv/`，
  与 `find_mpv()` 的 `<exe>/tools/mpv/mpv.exe` 对齐；
- 产物：`windows-shell/target/release/bundle/msi/FluxHub_0.6.10_x64_en-US.msi`（约 55.5 MiB）；
- 安装/更新统一走 `windows-shell/release.ps1`（默认每次 `patch` 升版本 + 重建前端 + 打 MSI +
  卸旧装新 + 校验桌面/开始菜单快捷方式，详见 `windows-shell/README.md`）；
- 桌面快捷方式 `C:\Users\Public\Desktop\FluxHub.lnk` 与开始菜单
  `...\Programs\FluxHub\FluxHub.lnk` 都由 MSI 创建，目标固定为 `C:\Program Files\FluxHub\fluxhub.exe`；
- 已用「解包布局」真机验证：仅 `fluxhub.exe` + `tools/mpv/` 的目录可起播、关窗退出码 0、无 mpv 残留；
- NSIS 目标可按需通过 `npx --no-install tauri build --bundles nsis` 生成（`tauri.conf.json`
  默认 `targets` 仍为 `["msi"]`，`release.ps1` / `verify.ps1` 显式只打 msi）：
  2026-12-31 已产出 `windows-shell/target/release/bundle/nsis/FluxHub_0.6.140_x64-setup.exe`
  （104,294,260 B / 99.46 MiB，SHA256 `30B18090…928B8DEF8`）。打包首次需联网获取
  `nsis_tauri_utils` 与 `nsis-3.13.zip`；注意本机 `D:\tools\nsis` 的 `share/nsis/Stubs`
  缺 x86 stub（仅 amd64-unicode），直接跑会报 `reading stub "...zlib-x86-unicode"`，
  应把完整官方 `nsis-3.13` 解压目录放进 `PATH` 并设 `NSISDIR` 指向该目录。

## 7. 素材

- `assets/01_桌面沉浸主界面.png`、`assets/ui_home_v2.png`：桌面主界面效果图
- `assets/11_布局标注.png`、`assets/ui_layout_annot.html`：10 区域布局标注

## 8. 仍未做

- 透明洞的字面形态（WebView2 `transparent:true`）——已按决策改用子窗口覆盖；
- ~~NSIS 安装包（需网络）~~ → 已补齐（0.6.140，见 §6）；NSIS 安装/卸载真机实测待人工复核；安装包未内置示例媒体（真实播放经 `play_open { path }` 传媒体，设计如此）；
- Linux WebKit / Qt6 的 `nativeMenu` 仍明确回未实现；Windows `set_hit_regions` 已用窗口 region 实现
  （`applied:true,input_capture:"window-region"`，会同时裁可见区）；**前端有意不调用**——D16 决定不在
  原生视频子窗上叠 DOM 穿透层，命令保留给壳/测试与未来的非视频穿透区；
- 像素回读：Windows 侧 `non_black_ratio` / `misalignment_px` 如实为 `null`；
- 其它候选引擎（FFmpeg / Media Foundation / HTML5 `<video>` / GStreamer）未接，取舍见 [`player-engines.md`](player-engines.md) §6；
  libVLC 已取消（不随包、不再有代码或选路分支）。
