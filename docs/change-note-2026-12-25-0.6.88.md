# 变更说明 · 0.6.88（桌宠 P1 MVP 落地：`fluxhub-pet.exe` 修复 + 随安装包分发 + 宿主拉起与 IPC）

> 日期：2026-12-25　｜　**已升版 0.6.88、已用户级覆盖安装（最终版同版本重建 3 次）**
> 依据：`design/windows/desktop-pet.md` v0.1（独立 Tauri 2 进程 `pet-shell/`，方案 B）
> 上游：`docs/change-note-2026-12-25-chrono-home-p2.md`（0.6.87 真机 24/24）

---

## 0. 背景：「桌宠没有出现」的根因

1. `pet-shell/` 在 06:08–06:16 只写到源码与 `dist/`，**从未编译成功**（5 处编译错误），也没有进入 `release.ps1` / `tauri.conf.json` 资源 / 主程序，所以 0.6.87 安装包里根本没有桌宠，主程序也不会拉起它。
2. 桌宠**不是按插件设计的**：FluxHub 插件（`plugins/acme.*`）是声明式能力包（manifest/capability），随宿主进程生命周期运行；桌宠的设计语义是「主程序关了/从未启动也在桌面」（`desktop-pet.md` §1），因此是独立 exe + 命名管道通信（方案 B），不接入插件市场。若要「插件页入口/设置分区」属后续「独立 exe + 设置页门面」，形态不变。

## 1. 源码改动

### `pet-shell/`（修 5 处编译错误，首次产出 release）
- `Cargo.toml`：`windows-sys` 0.61 补特性 `Win32_Security`（`CreateFileW` / `CreateNamedPipeW` / `CreateMutexW` 的 `SECURITY_ATTRIBUTES` 门控）与 `Win32_System_IO`（`ReadFile` / `WriteFile` / `ConnectNamedPipe` 的 `OVERLAPPED` 门控）。
- `src/ipc.rs`：`std::env::var(..).hash()` → `.unwrap_or_default().hash()`（`VarError` 不实现 `Hash`）；`ReadFile` / `WriteFile` 缓冲指针按 0.61 签名改 `*mut u8` / `*const u8`。
- 产物 `pet-shell/target/release/fluxhub-pet.exe`（约 24.2 MiB，GNU，依赖同目录 `WebView2Loader.dll`）。

### `windows-shell/src/pet_ipc.rs`（新增，约 300 行）
- 与 `pet-shell/src/ipc.rs` **同算法** `suffix()`（`USERNAME` + `LOCALAPPDATA` 的 `DefaultHasher`）→ 管道 `\\.\pipe\fluxhub-main-<suffix>` / `\\.\pipe\fluxhub-pet-<suffix>`。
- **宿主 → 桌宠**：`notify(name, data)` 只入内存队列，后台线程非阻塞写管道；桌宠不在线丢弃并 60 s 节流记一次 `[pet] notify skipped (pet offline)`；`text` 超 200 字截断（单条 ≤ 4 KB）。
- **桌宠 → 宿主**：管道服务线程收 `{"v":1,"cmd":"…"}`，`show_main` / `hide_main` / `toggle_main`（可见且未最小化→隐藏，否则唤起并前置，按设计 §5 不要求当前焦点）/ `open_settings`（前置主窗口 + 发 `pet:cmd` 让前端切设置）；日志 `[pet] ipc cmd=…`。
- **拉起桌宠**：`spawn_pet()` 候选顺序 `FLUXHUB_PET_EXE` → `FLUXHUB_PET=0` 禁用 → 同目录 `fluxhub-pet.exe`（安装版）→ `tools/pet/fluxhub-pet.exe` → 开发路径 `pet-shell/target/release/…`；日志 `[pet] spawned pid=… path=…` 或 `[pet] exe not installed, skip spawn`。宿主退出不杀桌宠（`followApp=false`）。
- 单测 1 条：`suffix_matches_pet_side_contract`。

### `windows-shell/` 接线
- `main.rs`：`mod pet_ipc;`；`setup ready` 后 `pet_ipc::spawn_listener(app.handle().clone()); pet_ipc::spawn_pet();`。
- `announce_producer.rs::produce()`：`voice_result→voice.result{ok:true}`、`task_done→task.done{text}`、`playback_failed→playback.failed{text}`、`live_error→live.error{text}`；`disk_low/component_fault` 不重复发（走 `announce.visual`）。
- `announce.rs`：`announcement:visual`（P0）→ `announce.visual{text,scene,priority,eventKey,requestId}`；Speak `started` → `announce.speak.start{text,scene,priority}`，收尾 → `announce.speak.end`。原 `engine::emit(app, "announcement:visual", payload)` 调用文本保持不变（探针契约）。
- `Cargo.toml`：`windows-sys` 补 `Win32_Security`、`Win32_System_IO`。

### 前端 `src/App.svelte`
- `onNativeEvent` 新增 `pet:cmd`：`view==='settings'` 时 `player=null; go('settings')`。

### 打包与安装
- `windows-shell/tauri.conf.json`：资源新增 `"../pet-shell/target/release/fluxhub-pet.exe": "fluxhub-pet.exe"`（**放安装根目录**，与主 exe / `WebView2Loader.dll` 同目录；见 §3 踩坑）。
- `windows-shell/release.ps1`：新增 `[1c/5] pet: cargo build --release --offline (pet-shell)` 门禁 `pet-build`（在 MSI 之前构建，因 MSI 资源引用该产物）；`Stop-FluxProcesses` 同时结束 `fluxhub-pet`。
- `windows-shell/user-install.ps1`：`Stop-Flux` 同时结束 `fluxhub-pet`；卸载时删除 `HKCU\…\Run\FluxHubPet`（仅用户显式勾选过才存在）。

### 契约探针 `scripts/probe-windows-contract.mjs`（+3 → **181 / 0**）
- `pet ipc suffix and pipe names match on both sides`；`pet wired into host setup: listener + spawn + events`；`pet exe built by release and bundled into MSI resources`。

## 2. 门禁（最终版，09:57–10:10 之间 3 次同版本重建）

| 项 | 结果 |
| --- | --- |
| `release.ps1 -Bump patch -SkipInstall`（首建 0.6.88） | 6 项全 PASS：frontend、`probe:win` 181/0、`probe:playlist` ALL PASS、`pet-build` 24,801 KiB、MSI 101.7 MiB、stale 0 |
| 同版本重建 ×2（`-Bump none`） | ① 补 `WebView2Loader.dll` 方案失败 → 改放安装根目录；② 修 `toggle_main` 去焦点条件 |
| 最终报告 | `release-report.json` / `user-install-report.json` / MSI 均 **0.6.88**；MSI SHA-256 `A71FA5B336E63C6E39BD7E4726567755EF31AC99FC0A8E18F2FA6D9BBBCDB366`、`user-install` 8/8 PASS、安装 exe `9AEF4AE426EC135C3DA12A289DA513EBF12D65097BAE6A1A84A30D73EB07ED5C`、`fluxhub-pet.exe` `D5E4FBB71B5FAC5A3F3E481589659144E2ADB8DC0A4CAE9EBFB0E49DF7E87310` |

## 3. 踩坑记录
1. **GNU release 是控制台子系统**：进程会多一个 `ConsoleWindowClass`（实测被系统放在 (-25600,-25600) 隐藏位置，桌面不可见）；启动失败（缺 DLL）时它会以 exe 路径为标题显现，是排查线索。本次未加 `#![windows_subsystem = "windows"]`（后续可补以彻底去掉控制台）。
2. **`0xC0000135 STATUS_DLL_NOT_FOUND`**：`fluxhub-pet.exe` 导入 `WebView2Loader.dll`。放进 `tools/pet/` 时因 MSI 按文件名去重，导致根目录 `WebView2Loader.dll` 丢失、`user-install` 报 `missing: WebView2Loader.dll`；改把桌宠放安装根目录，复用主 exe 自带的 `WebView2Loader.dll`。
3. **单实例互斥**：`Local\FluxHubPet` 被测试副本（`fluxhub-pet-copy.exe`）占用时新实例只记 `second instance ignored` 即退；已清理副本。
4. **`toggle_main` 初版要求主窗口持有焦点才隐藏**，合成点击/非焦点态下表现为「点了没反应」；改为设计稿口径「可见且未最小化→隐藏，否则唤起并前置」。

## 4. 真机验证（Explorer 启动链，安装版）

- 主程序 `fluxhub.exe` PID **31056** → boot 新段 `setup ready`，`[pet] spawned pid=46624 path=C:\Users\Guoguo\AppData\Local\Programs\FluxHub\fluxhub-pet.exe`。
- 桌宠 PID **46624**（`FluxHubPet`，`pet.log`：`start → window positioned x=1545 y=595 scale=1.25 → ready → cmd pet_init`），桌面右下角可见（水滴身体 + 天线 + 托盘图标），位置沿用此前拖拽保存的 `%LOCALAPPDATA%\fluxhub\pet.json`。
- 单击身体：`request sent cmd=toggle_main` → 宿主 `[pet] ipc cmd=toggle_main`，主窗口 隐藏→唤起→再隐藏 实测切换正常（`IsWindowVisible` 判定 True→False→True）。
- 右键菜单：显示主界面 / 锁定位置（点击穿透）/ 开机自启 / 退出桌宠；点「显示主界面」→ `request sent cmd=show_main` → `[pet] ipc cmd=show_main`。
- 证据：`docs/ui-audit-0.6.41/verify-pet/`（`pet-02-crop.png`、`pet-04-installed-desktop.png`、`pet-05-after-click1.png`、`pet-07-menu.png`、`pet-08-final-desktop.png`、`pet-08-final-crop.png`、`pet-log.txt`、`boot-0.6.88-pet.txt`）。

## 5. 未完成 / 后续
- 事件驱动表情与气泡（`announce.visual`/`speak.*`/`task.done`/`playback.failed`/`live.error`）仅完成接线与编译，**未做真机事件验收**；`voice.state`、`task.progress`、`player.state`、`app.visibility` 尚未接线。
- 设置页「桌宠」分区（启用/大小/穿透/自启/气泡/随主程序）、`open_settings` 菜单项（管道与前端 `pet:cmd` 已就绪）、全屏避让、`probe:pet` 探针、`followApp` 配置未做。
- 控制台宿主窗隐藏位（GNU 子系统）与 exe 体积（24.2 MiB，设计目标 ≤2 MiB）待优化；`windows_subsystem = "windows"` 待加。
