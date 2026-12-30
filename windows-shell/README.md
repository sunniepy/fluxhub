# FluxHub Windows 壳（Tauri 2 + WebView2）

同一份 Svelte bundle 的 Windows 宿主。命令语义复用 `fluxhub::shell::host_api`，
壳本身只做三件事：开窗、加载 bundle、把前端 `invoke` 翻成一次 dispatch。

## 状态（诚实标注）

| 项 | 状态 |
|---|---|
| Tauri2 入口 + 配置 | 已完成 |
| Tauri2 IPC 权限 | 已补齐（`capabilities/main.json` + `permissions/fluxhub.toml`）；没有 capability 时窗口完全没有 IPC |
| 原生事件桥 | 已接通 `plugin:event|listen/unlisten`，前端探测命令 `native_event_probe` |
| 复用 `host_api` 的依赖切分 | 已完成，`cargo check --lib --no-default-features` 通过 |
| 契约门禁 | 已完成（`tests/host_contract_gate.rs`，含 capability / 事件频道断言） |
| 本机编译验证 | 已在本机真机完成：GNU/MinGW-w64 路径，`verify.ps1 -SkipBundle` **16 pass / 0 fail / 1 unsupported / 1 skipped**（含几何 `1400×875px @120dpi` = 1120×700 logical） |
| 播放面（`play_open` / `player_cmd` / `player_area` / `player_state`） | 已实现：Win32 子窗口 + mpv `--wid` 嵌入，真机出画（首帧 ~0.83s） |
| 播放引擎 | 适配层 `src/engine.rs` + `MpvEngine`（唯一引擎，随包）；libVLC 已取消；`play_open { engine }` / `FLUXHUB_ENGINE` 只接受 `auto` / `mpv` |
| mpv | 随包 `tools/mpv/`（v0.42.0-269-gafd386480） |
| 安装 / 快捷方式 / 版本更新 | 已完成：`release.ps1` 一键「升版本 → 重建前端 → 打 MSI → 卸旧版 → 装新版 → 校验」；桌面 + 开始菜单快捷方式都由 MSI 管理，指向 `C:\Program Files\FluxHub\fluxhub.exe`；当前版本 **0.6.23** |
| 遥控 OSD（媒体键钩子） | 已完成：`src/remote_keys.rs` 低级键盘钩子把系统吃掉的音量/媒体键转成 `remote:key` 原生事件，`RemoteOsd` 右下角回显；实测安装版 0.6.11 可见 |

## 为什么是独立 crate

Tauri 2 的依赖树需要联网解析。如果把 `tauri` 塞进 `src-tauri/Cargo.toml`，
主仓库的 `cargo test --offline` 会立刻失败。所以这里单开一个 crate，
只在 Windows 机器上构建。

## 构建（在 Windows 机器上）

```powershell
# 前提：Rust stable、WebView2 Runtime，以及 MSVC 或 GNU 之一

# MSVC 路径（官方推荐；VS Build Tools 需能正常安装）
rustup target add x86_64-pc-windows-msvc

# GNU 回退路径（本机 VS 安装器反复 1602 时使用；winget 安装 MSYS2 后 pacman -S mingw-w64-x86_64-gcc）
rustup target add x86_64-pc-windows-gnu
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-gnu'   # 覆盖仓库 rust-toolchain.toml 的 MSVC 锁定
$env:PATH = 'C:\msys64\mingw64\bin;' + $env:PATH

# 1. 先构建内核（Windows 上不需要 X11，用 --no-default-features）
cd ..\src-tauri
cargo build --release --no-default-features

# 2. 构建壳
cd ..\windows-shell
cargo build --release

# 3. 验收（含编译、selftest、真机出窗、几何、关窗退出）
powershell -ExecutionPolicy Bypass -File verify.ps1

# 4. 打包安装器（可选，需要 cargo install tauri-cli）
cargo tauri build
```

`tauri.conf.json` 的 `frontendDist` 指向 `../src-tauri/assets`，即与 Linux 壳
**同一份** `index.html`，不存在第二份前端。

## Tauri 2 IPC 权限（2026-12-15 补齐）

Tauri 2 的硬规则：**窗口不匹配任何 capability 时，webview 完全没有 IPC 权限**。
旧壳只有 `#[tauri::command]`，没有 `capabilities/`，真机上 `invoke` 会全部被拒，
界面表现为"点了没反应"。现已补齐：

- `capabilities/main.json`：显式匹配窗口 label `main`，授予 `core:default`（含事件插件）
  与应用自有权限 `host-commands`；
- `permissions/fluxhub.toml`：放行 `host_info` / `host_command` / `set_hit_regions` /
  `native_event_probe` / `ui_telemetry` 五个命令（`ui_telemetry` 是前端单向遥测入口，
  见下方「前端遥测」）；
- `tauri.conf.json`：窗口 label 显式写死为 `main`，避免默认值漂移导致 capability 失配。

新增、改名命令时必须同时改这三处，否则静态探针会失败：

```powershell
npm run probe:win
```

同一轮还修了 Windows 下 `npm run probe:sync` 跑不起来的两个脚本缺陷：
`execFileSync` 不能直接执行 `.cmd`（`EINVAL`），改为用当前 node 跑 esbuild 的 JS 入口；
生成的 `entry.ts` 里 Windows 反斜杠被 esbuild 当转义符，import 说明符统一改 POSIX 斜杠。
两条现在都在本机实跑通过。

## 前端遥测（R35）

前端四类单向上报（`ui_first_frame` / `boot.report` / `perf.report` / `theme.report`）
原先只发 `window.webkit.messageHandlers.fluxhub`——那是 **Linux 壳** C shim 装的 handler
（`src-tauri/src/shell/webview.rs::on_message` 在命令分发前截住这四个名字）。Tauri 壳没有它，
可选链把上报全部静默吞掉：boot.log 里看不到 JS 的启动分段与首帧，主题切换也不留痕。

现在 `src/lib/telemetry.ts::postTelemetry` 是唯一出口：有 webkit handler 就发同一条 JSON
（Linux 行为不变），否则发完即忘地 `invoke('ui_telemetry', { name, args })`。
`windows-shell/src/main.rs::ui_telemetry` 只落盘（`[boot] ui first frame painted` /
`[boot] js {...}` / `[perf] {...}` / `[theme] X`），不回包、不进命令分发、未知名字静默忽略。
共享层 `shell::crash_hook` 是 `#[cfg(unix)]`，所以主题这条在 Windows 上暂时只有日志、没有崩溃报告。

## 原生事件桥

`src/lib/bridge/tauri.ts` 原先只监听 `fluxhub-event` 这个 `CustomEvent`，
壳侧没有任何派发者，订阅等于空转。现在改为直接调用 Tauri 2 事件插件命令
`plugin:event|listen` / `plugin:event|unlisten`（即 `@tauri-apps/api/event` 内部路径，
不新增前端依赖），频道为 `fluxhub://native-event`。

`App.svelte` 在订阅建立后调用 `probeNativeEvents()`，后端 `native_event_probe`
真发一次 `host:ready` 事件。这样"事件桥是否接通"有可观测证据，而不是靠猜测。
`RunEvent::Ready` 早于页面注册，不能用于这个验证。

## 遥控 OSD 与媒体键钩子（`src/remote_keys.rs`，0.6.11）

**问题**：Windows 上 `VK_VOLUME_UP/DOWN/MUTE`、`VK_MEDIA_*` 由系统外壳直接吃掉，
WebView2 页面收不到 `keydown`（实测数字键正常、音量键一条都没有），遥控链路根本没被触发，
所以右下角永远没有 OSD。

**做法**：

- `remote_keys.rs` 在独立线程装 `WH_KEYBOARD_LL` 低级钩子（该线程必须带 `GetMessageW`
  消息循环，否则钩子立即失效）；`dom_key(vk)` 映射到与 `shell/remote.rs::resolve` 同名、
  与页面 `KeyboardEvent.key` 一致的 DOM 键名；
- **仅当本进程是前台窗口**（`GetForegroundWindow` 的 PID == 本进程）才拦截；否则
  `CallNextHookEx` 放行，不影响系统音量键本来的行为；
- 按下（`WM_KEYDOWN`/`WM_SYSKEYDOWN`）发一次原生事件
  `{ topic: "remote:key", payload: { key } }`，**按下与抬起都 return 1 吞掉**——只吞按下时
  抬起仍会漏给系统，系统音量浮层照样弹出来盖住我们的 OSD；
- 前端 `src/lib/stores/remote.ts` 收到 `remote:key` 后走同一条 `sendKey(key,'down')` →
  宿主 `input_key` 翻译 → 动作落地 → `osd.set()`：翻译表仍然只有宿主那一份（停用遥控插件即失效）；
- `RemoteOsd.svelte` 加 `overPlayer` prop：播放页视频是原生 mpv 子窗口，永远盖住 WebView 内容，
  只有底部控制条露在 WebView 里，因此播放页 OSD 收进控制条右侧（`right:14px; bottom:6px`），
  常规视图 `bottom:92px` 浮在底栏上方；底色改实心 `--surface-2` + 强描边 + 投影
  （旧样式用的 `var(--line)` 与 `color-mix()` 并不存在/不支持，边框底色整条失效）。

真机验证（0.6.11 安装版）：`[remote-keys] 媒体键钩子已安装（仅前台生效）`；音量键后日志
`[remote] "AudioVolumeUp" down → ["volume_up"]`，右下角 OSD 出现（播放页落在控制条内）。
说明：自动化用 `keybd_event` 注入时系统音量浮层仍会跟随弹出（注入键在 shell 层另有通路）；
硬件媒体键的纯吞键效果未在真实键盘上复测。

## 依赖切分

`src-tauri/Cargo.toml`：

```toml
[features]
default = ["platform-linux"]     # X11 洞窗口 + libmpv 真窗口后端
platform-linux = ["dep:x11rb"]
```

关掉后 `shell::s2d` / `shell::webview` / 两个 Linux binary 全部不编译，
但 `host_api`、`capi`、`plugins`、`kernel` 保持可用——这正是 Windows 壳需要的子集。
本机已用 `cargo check --lib --no-default-features` 验证过这个子集能独立编译。

## 本机真机验证结果（2026-12-15）

1. `cargo build --release` 通过，产出 `windows-shell/target/release/fluxhub.exe`；
2. selftest 的 `host_info.platform` / `renderer` = `windows-tauri` / `WebView2`；
3. `plugin_scan_all` 返回 13 个插件；
4. 真机窗口出现，120 DPI 下 client area 1400×875（logical 1120×700，与 `tauri.conf.json` 一致）；
5. `WM_CLOSE` 后 5 秒内退出，退出码 0，无残留进程；
6. `verify.ps1`：**17 pass / 0 fail / 1 unsupported / 0 skipped**（bundle 用仓库本地
   `@tauri-apps/cli` 实打了 MSI，55.4 MiB，见下「打包」）。

注意：验收进程自身必须声明 Per-Monitor V2 DPI 感知，否则 Windows 会把
`GetClientRect` 虚拟化成逻辑像素，把正确的窗口误报成 1120×760。脚本已内置该处理。

本机 VS Build Tools 安装器反复返回 66/1602/5003（系统有未处理的文件重命名），
因此使用 GNU 回退路径完成验证；`rust-toolchain.toml` 仍锁定 MSVC，调用时需
显式设 `RUSTUP_TOOLCHAIN`。

## 播放面（`src/player.rs`，2026-12-15 真机出画）

- **方案**：`CreateWindowExW` 在主窗口客户区建 `STATIC` 子窗口（由独立宿主线程持有并抽消息），
  `mpv.exe --wid=<hwnd>` 嵌入；`--input-ipc-server=\.\pipe\fluxhub-mpv-<pid>` + `observe_property` 拿快照；
  100ms 推 `player:state`；事件/命令与 Linux 壳逐字段一致（`play_open` / `player_cmd` / `player_area` / `player_state`；
  `player:opened/state/first_frame/loaded/eof/error/video/closed`）。
- **z-order**：WebView2 的窗口与视频子窗口是兄弟窗口，宿主线程创建后与每 ~200ms 调
  `SetWindowPos(HWND_TOP, SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE)` 抬到顶（否则"已出画但一片黑"）。
- **mpv 查找**：`FLUXHUB_MPV` → `<exe>/mpv/mpv.exe` / `<exe>/tools/mpv/mpv.exe` → 逐级向上 `tools/mpv/mpv.exe`。
- **不伪造**：首帧用 mpv `playback-restart` 事件，不做像素回读（`non_black_ratio`/`misalignment_px` 回 `null`）；
  找不到 mpv、源不可播、播放驱动被停用一律明确报错。
- **冒烟开关**：`FLUXHUB_AUTOPLAY=1`（或媒体路径）→ 页面就绪 3s 后自动 `play_open(embedded=true)`，
  2.5s 后 `pause` 并回读 `player_state`；日志在 `<state>/boot.log` 与 `<state>/mpv.log`。
  - `FLUXHUB_AUTOSEQ=1`：续跑 `seek(5000)` → `seek_rel(+1000)` → `volume(55)` → `mute on/off` →
    `track audio=no` → `fullscreen on/off` → 恢复播放，每步回读 `player_state`，最后验两条拒绝路径；
  - `FLUXHUB_AUTOEXT=1`：只起外置 mpv 窗口（独立窗口，不切播放页）。
- **IPC 同步管道陷阱**：mpv 在 Windows 上只接受一条客户端连接，而同步命名管道上「挂起的阻塞读」
  会把同连接的写命令一起卡死（暂停后 mpv 不再推 `time-pos`，下一条 `seek` 永远写不进去）。
  读线程改为 `PeekNamedPipe` 轮询（有数据才 `ReadFile`，无数据睡 8ms），写端随时可下发命令。
- **`seek_rel` 必须 `relative+exact`**：mpv 0.42 的 `relative`（关键帧相对跳转）在暂停态会报
  `Seek failed (Operation not permitted)` 并把文件当 EOF 结束（实测复现，已绕开）。
- **外置播放**：`embedded=false` 起独立 mpv 窗口（标题 `FluxHub Player`），进程仍由壳托管：
  再次外置起播/`player_cmd stop`/退出应用都会收掉；看护线程在它自然播完后回收并发
  `player:closed { embedded:false, pid }`。
- **视频区指针透传**：宿主线程的消息泵截走视频子窗口的鼠标消息，经通道交给判定 worker：
  单击 = 播放/暂停（延迟 300ms 双击窗兑现）、双击 = 全屏、滚轮 = 音量 ±5%/格；
  动作走同一条 `player_cmd` 通路，全屏变化发 `player:fullscreen` 同步页面。
  阈值与滚轮合并复用 `fluxhub::shell::passthrough`（并修掉了 `WheelMerger` 孤立滚轮隔格吞步）。
  设计/优化细节见 `design/windows/player-interaction.md`。
- **DPI**：`player_area` 每次现读窗口 `scale_factor()`，跨屏 DPI 变化后按新比例换算视频区。
- **播放结束态**：`player:eof` 后页面显示「播放结束 / 已结束」，不再一直转「载入中…」。
- **`FLUXHUB_AUTOPTR=1`**：向视频子窗口 `PostMessageW` 投递左键/滚轮，逐项回读
  `player_state` / `fullscreen` 验证整条指针链路（见 `docs/change-note-2026-12-15.md` §8）。
- **单引擎 mpv（`src/engine.rs`）**：2026-12-15 已取消 libVLC（`vlc.rs` 与 `tools/vlc/` 已删除）。
  `play_open { engine: "auto"|"mpv" }` 或 `FLUXHUB_ENGINE`；`vlc` / `libvlc` 明确报错，其它值报
  `unknown player engine`。`EngineCommand` 归一化后由 `MpvEngine`（JSON IPC）执行；适配层
  （`EngineBackend` + `Snapshot`）保留，后续接新引擎只需实现 trait。取舍见 `design/windows/player-engines.md`。

## 发布与安装（release.ps1）

**每次改动后都跑这一条命令**，不要只 `cargo build` 或手工建快捷方式：

```powershell
powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1            # 默认 -Bump patch
powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1 -Bump minor
powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1 -Version 0.7.0
powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1 -Bump none  # 同版本重装
```

脚本按顺序做 5 步，任何一步失败都会以非 0 退出并留下报告：

1. **版本同步**（`-Bump` 默认 `patch`，保证每次发布严格递增）：写 `windows-shell/tauri.conf.json`
   （MSI ProductVersion）、`package.json`、`package-lock.json`、根 `Cargo.toml`
   （`[workspace.package]`）、`src-tauri/Cargo.toml`（`host_info.version` 就是它，
   界面/设置页显示的版本）、`windows-shell/Cargo.toml`、`src/lib/stores/marketModel.ts`
   （`KERNEL_VERSION`）；前端 `__APP_VERSION__` 由 `vite.config.ts` 从 `package.json` 注入，
   不再有手写回退版本号；
2. **重建前端**：`npm run check`（`tsc --noEmit` + `vite build` → `src-tauri/assets/index.html`）。
   这步必须在打 MSI 之前，否则 exe 里嵌的还是上一次的前端包；
3. **打 MSI**：`npx --no-install tauri build --bundles msi`；成功后清掉 `bundle/msi/` 里
   旧版本 MSI，目录里只留当前版本；
4. **卸旧装新**：结束残留 `fluxhub`/`mpv` 进程 → 按卸载项逐个 `msiexec /x /qn` →
   清掉残留快捷方式 → `msiexec /i <新 MSI> /qn`。全新安装会无条件让 WiX 创建桌面与开始菜单快捷方式；
5. **校验**（结果写入仓库根 `release-report.json`）：
   - 注册表卸载项**恰好一条**且 `DisplayVersion` = 新版本（旧版本不存在）；
   - 安装目录 exe 与 MSI 内 exe 哈希一致；MSI 内 exe 与本次构建产物一致（仅差 Tauri 打包时写入的
     3 字节 bundle 标记 `UNK → MSI`）；
   - `tools/mpv/mpv.exe` 在安装目录内；
   - 桌面快捷方式、开始菜单快捷方式都存在且目标 = `C:\Program Files\FluxHub\fluxhub.exe`；
     卸载快捷方式指向 `msiexec.exe`。

### 快捷方式与安装布局

| 项 | 路径 |
| --- | --- |
| 安装目录 | `C:\Program Files\FluxHub\`（perMachine，固定路径） |
| 桌面快捷方式 | `C:\Users\Public\Desktop\FluxHub.lnk` |
| 开始菜单快捷方式 | `C:\ProgramData\Microsoft\Windows\Start Menu\Programs\FluxHub\FluxHub.lnk` |
| 卸载入口 | `C:\Program Files\FluxHub\Uninstall FluxHub.lnk`（Tauri WiX 模板放在安装目录，不是开始菜单） |

- 快捷方式完全由 MSI 管理：安装创建、卸载删除、升级重建；不要再写脚本手工建 `.lnk`。
  旧的 `scripts/make-desktop-shortcut.py`（用 Edge `--app` 打开 `F:/download/FluxHub/...`
  的固定死路径，改动后一直显示旧包）已删除。
- `tauri.conf.json` 设置 `bundle.windows.allowDowngrades: false`：旧版本 MSI 不能盖掉新版本；
  同时 WiX 生成 `AllowSameVersionUpgrades="yes"`，同版本重装走正常升级替换而不是并存。

### 实测（2026-12-15）

- 0.6.0 → **0.6.1**：安装成功，桌面/开始菜单快捷方式均指向 `C:\Program Files\FluxHub\fluxhub.exe`；
- 0.6.1 → **0.6.2**：`release.ps1` 14 项校验全 PASS；卸载项只剩 `FluxHub 0.6.2`，
  `0.6.1` 已移除，`bundle/msi/` 只剩 `FluxHub_0.6.2_x64_en-US.msi`（55.49 MiB）；
- 0.6.2 → **0.6.3**（取消 libVLC）：14 项校验全 PASS，卸载项只剩 `FluxHub 0.6.3`，
  `bundle/msi/` 只剩 `FluxHub_0.6.3_x64_en-US.msi`（**55.46 MiB**）；安装版起播首帧 876ms、
  `engine=mpv`、`FLUXHUB_ENGINE=vlc` 明确拒绝且不起 mpv；
- 0.6.3 → **0.6.4**（VLC 残留清理）：删除 `PlayTarget.engine` 字段、VLC 截图与过期 arm64 包；
  14 项校验全 PASS，卸载项只剩 `FluxHub 0.6.4`，`bundle/msi/` 只剩
  `FluxHub_0.6.4_x64_en-US.msi`（**55.46 MiB**）；安装版首帧 852ms、`engine=mpv`、
  `FLUXHUB_ENGINE=vlc` 拒绝且不起 mpv；
- 0.6.2 截图：`docs/windows-installed-062-2026-12-15.png`、`docs/windows-installed-062-home-2026-12-15.png`；
  0.6.4 截图：`docs/windows-installed-064-2026-12-15.png`、`docs/windows-installed-064-home-2026-12-15.png`
  （主界面左下角 `v0.6.4 / windows-tauri`）。
- 0.6.9 → **0.6.10**（界面优化最终合并发布）：窗口默认 1120×700+居中、侧栏线性图标、
  ChronoRail 令牌化与窄屏堆叠、队列栏盒模型修正；14 项校验全 PASS，卸载项只剩 `FluxHub 0.6.10`，
  `bundle/msi/` 只剩 `FluxHub_0.6.10_x64_en-US.msi`（**55.46 MiB**）；
  截图 `docs/windows-ui-0610-home-2026-12-15.png`、`docs/windows-ui-0610-player-2026-12-15.png`。
  注：0.6.5–0.6.9 为界面迭代期的中间版本，已由 0.6.10 取代；之后小改动成批验证后再统一升版本。
- 0.6.10 → **0.6.11**（左栏十视图界面统一 + 遥控 OSD 修复）：14 项校验全 PASS，卸载项只剩
  `FluxHub 0.6.11`，`bundle/msi/` 只剩 `FluxHub_0.6.11_x64_en-US.msi`（**55.48 MiB**）；
  截图 `docs/windows-ui-0611-*.png`、`docs/windows-osd-0611-*.png`、
  `docs/windows-installed-0611-home-2026-12-15.png`、`docs/windows-installed-0611-osd-2026-12-15.png`
  （安装版左下角 `v0.6.11 / windows-tauri`，右下角 OSD「播放器未开启」可见）。
- 0.6.11 → **0.6.12**（播放页统一到新界面语言 + 窗高修正）：`PlayerView` 页头改
  `S2 · PLAYER` + 状态 pill + `v-btn ghost` 全屏，字符图标全部换 `UiIcon.svelte` 内联 SVG，
  控制条去掉重复全屏、时间等宽、进度滑块 hover 放大；`main.rs` 的 `set_size` 从 1120×760
  改回 1120×700，`verify.ps1` 几何断言同步为 1120×700（120 DPI 实测 1400×875），
  底栏/播放控制条不再被任务栏遮挡；14 项校验全 PASS，截图
  `docs/windows-ui-0612-player-2026-12-15.png`（及 `-light-` / `light-{chrono,market,settings}`）；
  安装版 `docs/windows-installed-0612-home-2026-12-15.png` 与 `docs/windows-installed-0612-player-2026-12-15.png`
  （左下角 `v0.6.12 / windows-tauri`，底栏与播放控制条均完整可见）。
- 0.6.12 → **0.6.13**（「观看」三模块设计与优化）：
  - 时间轴：修掉 `.track-lane` 相对偏移叠加导致卡片整体右移 90px、与刻度错位约 44 分钟且右缘
    被裁的 bug（改绝对定位 + 标签列 `box-sizing: border-box`）；页头并入 `vhead/v-hud`；
    轨区 `--rail-h: clamp(468px, calc(100vh - 240px), 560px)`，700 高窗口四轨 + 图例一屏；
    播放中进度条按 now 真实推进；刻度只画完整落在轨内的整点；意图队列加计数 pill / 条件 chip / 底部提示；
  - 内容场：去掉 `.node` 的 `overflow:hidden`（来源角标不再被削半）；画布 `clamp(240px, calc(100vh - 294px), 680px)` 让图例入屏；
  - 播放列表：整页定高 `calc(100vh - 168px)` + 列表体内滚（消除双层滚动条），加载态导入卡收紧凑、
    信息去重进 HUD pill、播放形态改 `seg` 分段控件、新增「清空列表」；
  - `main.wide` 底部留白 24 → 16；截图 `docs/windows-ui-0613-*.png` 与安装版
    `docs/windows-installed-0613-{chrono,flux}-2026-12-15.png`。
- 0.6.13 → **0.6.14**（观看三模块功能联动）：
  - 共享意图队列 `stores/intentQueue.ts`（localStorage，20 条上限，新意图插队首）：时间轴与内容场同一个队列，
    时间轴新增「前 4h / 回到现在 / 后 4h」工具条 + 视口范围提示 + `T` 键 + 点轨道落焦点 + 焦点卡 pill，
    意图行可点击定位（15min 对齐、居中该时刻）/ `×` 移除 / 空态；内容场主卡与详情卡「加入队列」写同一队列
    （`稍后看：…`），实测主卡点击后时间轴首行出现对应条目；
  - 内容场：焦点锚点改取扇区里半径档最接近 `RADII[radius_index]` 的节点（↑↓ 才有反馈）、点击节点选中并开详情、
    详情卡补 来源/相似度/半径档/时长 2×2 元信息、`DETAIL_EST_H = 280` 修正详情卡底边被画布裁掉动作行、
    分页改 `pager`（‹ 上一页 + 点阵 + 下一页 ›，单页禁用并提示）、档 2 列表卡可点；
  - 播放列表：双击播放、上次播放行标记（+「重播」文案）、搜索清除按钮与命中/总数计数、200 条渲染上限；
    起播写入 `stores/playQueue.ts`；
  - 播放页：上一集 / 下一集读播放队列（`player_cmd load`），无上下文/到队首队尾写进按钮 `title`，
    切集失败如实报错，头部标题随 `player:track` 更新，HUD 加「队列 i/n」；
  - **真 bug 修复**：`windows-shell/src/main.rs` 的 `host_command` 改 `#[tauri::command(async)]`——
    同步命令占着 UI 线程，而 `play_open` 建视频子窗口要主线程抽消息，死锁到 3s「创建视频子窗口超时」；
  - 14 项校验全 PASS，卸载项只剩 `FluxHub 0.6.14`，`bundle/msi/` 只剩
    `FluxHub_0.6.14_x64_en-US.msi`（**55.48 MiB**）；截图 `docs/windows-ui-0614-*.png`
    （含 `-light-`）与安装版 `docs/windows-installed-0614-{chrono,flux}-2026-12-15.png`。
- 0.6.14 → **0.6.15 / 0.6.16**（左栏「管理」四模块界面 + 功能加强：插件市场 / 节目单 / 双语字幕 / 阅读器）：
  - 插件市场：宿主注册表为真值（`plugin_scan_all` 进页即扫、开关走 `plugin_set_enabled` 并回读
    `pluginError / pluginStateStorage`，提示「已启用/已停用（宿主注册表）· 已落盘 / 临时库」，播放驱动拒停）；
    HUD「本机 N · 启用 M」pill、搜索清除 ×、筛选改分段（全部 / 仅已装 / 仅可更新 N）、卡片「本机」标与版本差异、
    「已存配置 N B」tag、权限按钮展开明细（逐项 `code` + 危险标 + sha256/大小/需内核）、未签名/危险权限安装前
    `.confirm` 二次确认条（取消 / 确认安装）；整页定高 `calc(100vh - 176px)` 网格自滚，并用
    `grid-auto-rows: max-content` 修掉定高容器里卡片行被压扁成 ~48px 的真机 bug；
  - 节目单：频道筛选（`shownChannels`，计数 N/M，空筛提示 + 清除）、「回到现在」（切回今天、横轴落 now 线左侧、
    纵轴落到有当前节目的首行、选中当前节目并提示）、频道列改按钮且显示「正在播节目 · 时间段」可点定位、
    详情条补时长/频道名、已播进度条与「正在播 · 已播 x% · 还剩 n 分钟」（改 grid 流式布局修掉 absolute 重叠）、
    「接下来 HH:MM「…」· N 分钟」/ 本频道到此结束、「‹ 上一节目 / 下一节目 ›」与键盘 ← →、Esc 收起详情；
    网格高 `max(260px, calc(100vh - 424px))`；
  - 双语字幕：新增 `stores/subtitleDemo.ts`（SRT / WebVTT / ASS 三格式示例与 `FORMAT_FILENAME`）；导入面板
    （格式分段、选本地文件读文本 + 文件名、三示例、粘贴框、解析并翻译，空提交报错）；统一经 `subtitle_query`
    按后缀选解析器；模拟播放（空格播放/暂停、100ms 推进、点字幕行/进度条 seek、← → 换句、Esc 关面板），
    pill 跟随当前句、进度条时间码 `mm:ss.d`、每句时长标注、播放头审计行；
  - 阅读器：字号 A−/A+ 0.1× 步进（0.8–1.6）写 `settings.reader.fontScale` 持久化、`--rfs` 作用于章节标题与正文；
    「‹ 上一章 / 下一章 ›」按钮 + 键盘 ←/→、PageUp/PageDown（边界 disabled 且如实报错）；底栏进度改真实计算
    （章序号 + 本章字数占比 → 全书% / 本章% / 偏移 x/y 字）+ 可拖滑块记忆每章偏移；渲染器 id 省略号；
  - **真机截图发现的布局 bug**：0.6.15 安装版在字号 1.20× 时正文变高把底栏（上一章/进度/下一章）顶出首屏 →
    `.reader` 改 `height: calc(100vh - 180px)` 三栏各自内滚、底栏 `flex: none` 固定；≤1100px 回归自然高度；
    0.6.16 重发后安装版底栏在屏内；
  - 门禁：`market_gate` 12、`s6_gate` 6、`s7_gate` 15、`s8_gate` 12、`host_contract_gate` 18、`theme_gate` 9、
    `shell_gate` 3 全通过，`probe:win` 20/20、`probe:sync` ALL PASS；14 项校验全 PASS，卸载项只剩
    `FluxHub 0.6.16`，`bundle/msi/` 只剩 `FluxHub_0.6.16_x64_en-US.msi`（**55.49 MiB**）；
    截图 `docs/windows-ui-0615-*.png` 与安装版 `docs/windows-installed-0616-{market,epg,subtitle,reader}-2026-12-15.png`。
- 0.6.16 → **0.6.17**（左栏「系统」四模块界面 + 功能加强：状态记忆 / 主题 / 设置 / 调试壳）：
  - 状态记忆：快照真落盘（`fluxhub.state.snapshot.v1` + 时间戳 `.at`，`normalize()` 逐域 `restoreDomain`）；
    HUD 增「有快照 · 时间 / 无快照」「有未写入改动 / 已与快照一致 / 默认值」三态；补第 5 域「侧栏开合」
    （`restoreSidebar(侧栏展开, 面板允许)`，面板被禁强制收起并落焦点）；「10 轮还原体检」逐域
    `restoreIsStable(domain, json, 10)` 出「10 轮偏差 0 · 稳定」；动作条 写入快照 S / 还原快照 L /
    模拟重启 / 清除快照 Del / 10 轮还原体检，整页定高、动作条常驻底部；
  - 主题：右侧「令牌实测」面板 `getComputedStyle` 现读 32 项（随主题/密度重读），循环主题 T / 双密度 D /
    导出令牌 E（`{theme, density, exportedAt, tokens}` → `fluxhub-theme-X.json`）与对应按钮；
    **真机验证发现并修掉**：单档密度下 HUD 第三枚胶囊多 2 字符在 1134 逻辑宽挤到第二行，切一次密度整页下跳
    48px（与「切变量不切几何」矛盾且按钮坐标漂移），缩胶囊文案与间距后两种密度 HUD 均单行；
  - 设置：Ctrl+K 聚焦搜索框、按已渲染 `.card > .field` 文本实时过滤（`data-hide` + 命中 N / M 项 + 无命中提示，
    Esc 清空）；导出设置 E（`fluxhub-settings.json`）、导入设置（兼容裸 settings 或 `{settings}`，缺
    appearance/playback 报错、成功走 `setSettings` 深合并校验）；卡片头「已改 N 项」徽标 +「恢复本组默认」
    （0 项禁用）；R 二次确认恢复全部（4 秒收回）；
  - 调试壳：日志升级为带时间戳定宽行（上限 30、失败行红字、复制/清空）；命令台（命令名 datalist 10 条 +
    参数 JSON 校验：非法 JSON / 非对象给红字 `.c-err`，通过后走同一 `run()`）；原生事件探测按钮
    （`native_event_probe` → 日志记「已发出」+ 紧随 `event host:ready`）；快捷键 Enter 探测 / P 播放 / S 扫描，
    扫描插件补记 `plugin_scan_all → N 个插件 · 启用 M`；两列布局（左插件清单带「播放驱动」标，右命令台 +
    Bridge 调用记录），`WIDE_VIEWS` 加入 `debug`；
  - 门禁：`host_contract_gate` 18、`market_gate` 12、`s6_gate` 6、`s7_gate` 15、`s8_gate` 12、`theme_gate` 9、
    `shell_gate` 3、`state_memory_gate` 9、`s3_remote_gate` 3 共 87 项全通过，`probe:win` 20/20、`probe:sync`
    ALL PASS；14 项校验全 PASS，卸载项只剩 `FluxHub 0.6.17`，`bundle/msi/` 只剩 `FluxHub_0.6.17_x64_en-US.msi`
    （**55.49 MiB**）；截图 `docs/windows-ui-0617-*.png` 与安装版 `docs/windows-installed-0617-{memory,theme,settings,debug}-2026-12-15.png`。
- 0.6.17 → **0.6.18**（左栏「系统」四模块第二轮加强：逐域差异 / 故障演练 / 对比度实测 / 只看已改 / 耗时与历史）：
  - 状态记忆：逐域改动标记「已改」（当前编辑 vs 上次写入/注入快照）；`normalize()` 从「任一域抛错整份回默认」
    改成逐域形状校验 + 单域兜底（坏哪一域只赔哪一域，缺域/畸形/残缺对象都不再拖累其它域）；还原快照给出逐域摘要
    （原样 / 兜底调整 / 缺域或畸形回默认）与提示条计数；新增「故障演练」条：坏 JSON / 缺域快照 / 全零权重
    三种测试快照写进 localStorage 后按 L 还原，兜底是真跑出来的；**验证时发现并修掉** `structuredClone($state 代理)`
    抛 DataCloneError 导致「全零权重」点了无反应（改 JSON 深拷贝）；
  - 主题：令牌实测增「本次变 N 项」差异计数 + 逐行「改」标记（底色用 accent 16% 淡染，避免 `--accent-weak`
    在 A/C/B 当底色与字色相撞）；新增 WCAG 对比度实测（正文/底色、按钮字/强调两组，`getComputedStyle` 现读值算
    相对亮度，给 x.xx : 1 与 AAA / AA / AA 大字分级）；
  - 设置：「只看已改」开关（F / 按钮），字段级 `data-key` 对比出厂默认，偏离字段带左侧强调条 +「已改」小标；
    与搜索叠加（命中 N / M 项 · 只看已改）；空态提示「没有已改的设置项…」；
  - 调试壳：日志每行带响应耗时（`X ms`，失败行也计）；命令名输入框 ↑↓ 回溯最近 20 条历史、Enter 直接发送；
    「仅失败」过滤（F / 按钮，带失败计数，空态提示）；HUD 记录数追加「· 失败 N」；清空日志同时退出仅失败；
  - 门禁：9 个相关门禁共 87 项全通过，`probe:win` 20/20、`probe:sync` ALL PASS；截图 `docs/windows-ui-0618-*.png`
    与安装版 `docs/windows-installed-0618-{memory,theme,settings,debug}-2026-12-16.png`。
- 0.6.18 → **0.6.19**（主题切换复测修复）：复测 A/B/C 与密度按钮时发现点按钮走 `pick()` / `pickDensity()` 只切值不写提示条，
  上一轮键盘动作留下的「已循环主题 → A」会挂在新主题旁边（实际已是 C）→ 抽出 `THEME_NAME` 与 `pick / cycle / pickDensity / toggleDensity`
  统一写「已切主题 → C 浅色」「已切密度 → 单档 / 紧凑」「已循环主题 → A 纯黑」，键盘 T/D 与按钮共用同一入口；
  C 主题对比度复测 `17.75 : 1 AAA`（正文/底色）与 `3.56 : 1 AA 大字`（按钮字/强调），A `16.33 : 1` / `3.56 : 1`、B `15.65 : 1` / `8.49 : 1`；
  截图 `docs/windows-ui-0619-theme-*.png` 与 `docs/windows-installed-0619-theme-{a,c}-2026-12-16.png`。
- 0.6.19 → **0.6.20 / 0.6.21**（插件市场安装/元数据 + 主题对比度修复）：
  - 0.6.20 的市场改动见变更日志 §23/§24；本轮主题修复采用「A 主题深字 / C 主题深强调底」组合：
    A `--text-on-accent=#0B0F15`，C `--accent/--focus-ring=#2563EB`、`--accent-weak=#2E6DD9`；
  - 三主题正文 / 按钮字 / 强调文字对比度：A `16.33 / 5.39 / 5.39`、B `15.65 / 8.49 / 8.62`、C `17.75 / 5.17 / 4.90`，全部达普通字号 AA；
  - `theme_gate` 新增 WCAG 回归测试（10/10），9 个相关门禁共 90 项全通过，`probe:win` 20/20、`probe:sync` ALL PASS；
  - 14 项发布校验全 PASS，`FluxHub_0.6.21_x64_en-US.msi` 55.58 MiB；安装版截图
    `docs/windows-installed-0621-theme-c-final.png`、`docs/windows-installed-0621-theme-a-final.png`，最终回到 A 纯黑 / 单档。
  - 2026-12-16 18:05 / 18:12 同版本重打纳入 §28/§29（未上架侧载识别 + 本机目录源）及 §29.5 的 entryId 绕过补丁，`FluxHub_0.6.21_x64_en-US.msi` 更新为 **55.61 MiB**（最终 sha256 `e1af129a…`），14 项校验再次全 PASS，安装版仍 `v0.6.21`。
- 0.6.21 → **0.6.22**（三主题危险按钮对比度全检 + C 主题补丁，见变更日志 §30）：
  - 元素级复检发现 C 主题危险确认按钮白字 on `--warning(#B37A18)` 仅 3.68:1；A/B 全达标；
  - 修复：`MarketView.svelte` 加 C 专用覆写 `.primary.danger { color: var(--text-1) }`（5.09:1），
    `ReaderDemo.svelte` 封面硬编码 `#fff` 改 `var(--text-on-accent)`，`theme_gate` 增对比度 + 源码断言；
  - 主色 / hover / 危险三场景三主题全部 ≥4.5:1；npm check + 90 门禁 + 探针全通过，真机 C 主题 `16.33 / 5.17 / 4.90`。
- 0.6.22 → **0.6.23**（卸载闭环：侧载插件零残留移除，见变更日志 §31）：
  - 宿主新增 `plugin_uninstall`（进 `SHARED_COMMANDS`）：只卸 `app.plugins/installed` 有记录的侧载 .fxp，
    随宿主发行插件报 `E_BUILTIN`；内核零残留 + 宿主持久库清五处（installed/disabled/catalog/kv 配置域/plugin_config），重启不复活；
  - 市场侧载行与详情抽屉加「卸载」按钮 + 二次确认（`danger-ghost` 沿用 warn 令牌三主题达标）；
  - lib 300 passed（新增卸载单测）、四门禁全绿、probe 20/20 + ALL PASS；
  - `FluxHub_0.6.23_x64_en-US.msi` 55.62 MiB（sha256 `25b03ad5…`），14/14 发布校验全 PASS，安装版 `v0.6.23`。

## 打包（installer）旧说明

- 产物：`windows-shell/target/release/bundle/msi/FluxHub_0.6.10_x64_en-US.msi`（**55.46 MiB**）。
- `tauri.conf.json` 的 `bundle.resources` 把 `tools/mpv/mpv.exe` 与 `d3dcompiler_43.dll`
  放进安装目录 `<install>/tools/mpv/`，正好命中 `find_mpv()` 的 `<exe>/tools/mpv/mpv.exe`。
- 已用「解包布局」真机验证：只带 `fluxhub.exe` + `tools/mpv/` 的独立目录能起播（首帧 ~1.0s）、
  关窗退出码 0、无 mpv 残留。
- NSIS 目标（`--bundles nsis`）在打包时需从 GitHub 下载 `nsis-3.13.zip`；本机网络对该地址
  返回 502/超时，故只产出 MSI，配置里 `targets` 仍保留 `msi`/`nsis`。

## 已知待办

- **原生菜单**：`nativeMenu('player')` 已接 Win32 弹出菜单（播放/暂停、全屏、音轨、字幕）；
  未知 kind 或未在播时明确报错；
- `set_hit_regions` 已按窗口 region 应用（`applied:true,input_capture:"window-region"`）；
  注意 Win32 窗口 region 同时裁可见区，只适合透明/裁切区域，当前无调用方；
- **像素回读**：Windows 不做像素回读，`non_black_ratio` / `misalignment_px` 如实为 `null`；
- **NSIS 安装包**：需网络能拉到 GitHub `nsis-3.13.zip`；MSI 已可用；
- **已取消 libVLC**：不再有第二引擎与 `tools/vlc/`；`FLUXHUB_ENGINE=vlc` 会明确报错；
  安装后的示例媒体：打包未内置 `build/media/s2e_av.mp4`，真实播放请通过 `play_open { path }` 传入媒体。
