# 0.6.96 变更说明（2026-12-25）桌宠去附带窗口：不再带控制台黑框，不再有任务栏/Alt+Tab 窗口

## 一、需求

用户：「桌宠启动后，带的窗口，能取消吗」。

桌宠 `fluxhub-pet.exe` 本应只有一个 300×340 的透明贴图窗（设计稿 `design/windows/desktop-pet.md` §4 明写 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`），实测它启动时**多带了两样东西**：

1. **一个控制台窗口**：`pet-shell` 是控制台子系统（没有 `windows_subsystem` 属性），Windows 为它配了 `ConsoleWindowClass` 窗（标题是 `…\FluxHub\fluxhub-pet.exe`，最小化态挂在屏幕外，但仍进窗口列表/任务栏）。
2. **任务栏 / Alt+Tab 里的「FluxHubPet」应用窗口**：实测桌宠主窗扩展样式 `ex = 0x40118`（`WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_ACCEPTFILES | WS_EX_TOPMOST`）——既没有 `WS_EX_TOOLWINDOW`（0x80），也没有 `WS_EX_NOACTIVATE`（0x08000000）。

根因：`apply_exstyle` 确实设过 `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`，但它排在 `window.show()` **之前**；tao 在显隐标志变化（`show` / `hide`）时会按自己的窗口标志用 `to_window_styles()` 整份重写 `GWL_EXSTYLE`（并把 `WS_EX_APPWINDOW` 塞回去），把刚设的位抹掉。`skipTaskbar: true` 在 tao 里只是对 `ITaskbarList::DeleteTab` 的一次性调用，窗体重显后被系统重新判定，仍可能出现任务栏按钮。设计稿要求的「三无」样式此前实际从未生效。

## 二、改动

### 1. `pet-shell/src/main.rs`

- 文件头加 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`：release 走 GUI 子系统，不再分配控制台窗口；debug 保留控制台便于看日志。
- 重写 `apply_exstyle`：
  - `next = (cur | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW`；
  - 有变化才 `SetWindowLongPtrW`，随后 `SetWindowPos(..., SWP_NOMOVE|SWP_NOSIZE|SWP_NOZORDER|SWP_NOACTIVATE|SWP_FRAMECHANGED)` 让任务栏/桌面重新判定归属（否则按钮可能残留到下次显隐）；
  - 注释写明「tao 显隐时会整份重写 `GWL_EXSTYLE`，必须在每次 `show()` 之后重贴」。
- 贴样式时机：
  - `setup_window`：`if visible { window.show(); }` **之后**再 `apply_exstyle(&window)`；
  - `apply_visible`：`win.show()` 后立刻 `apply_exstyle(&win)`（托盘 / 设置页 / 右菜单 / 双击四入口都经它显隐）。

### 2. `windows-shell/src/pet_ipc.rs`

- `spawn_pet()` 里 `Command` 加 `creation_flags(CREATE_NO_WINDOW)`（`0x0800_0000`）：即便有人用 debug 版桌宠（仍是控制台子系统），主程序拉起时也不会闪黑窗。

### 3. `scripts/probe-windows-contract.mjs`

- 新增 1 条断言 `pet is windowless: no console subsystem, toolwindow/no-taskbar style reapplied after show`：锁 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`、`WS_EX_TOOLWINDOW`、`& !(WS_EX_APPWINDOW as isize)`、`SWP_FRAMECHANGED`、`show()` 后重贴的两处精确文本、`CREATE_NO_WINDOW` 常量与 `creation_flags` 调用 → **209 passed / 0 failed**（原 208）。

未改：桌宠前端（`src/pet/*`）、`tauri.conf.json`（`skipTaskbar/decorations/transparent` 等原样）、托盘/显隐/语音/管道逻辑、主程序其余代码、版本外的其他契约。

## 三、验证

- 构建：`release.ps1 -Bump patch -SkipInstall` 全链 PASS（0.6.95 → 0.6.96；`probe:win` 209/0、`probe:playlist` ALL PASS、`build:pet` 60 KiB、`pet-shell` release 24,662 KiB、MSI 101.89 MiB）。
- 安装：`user-install.ps1 -Msi FluxHub_0.6.96_x64_en-US.msi` 全项通过（exe FileVersion 0.6.96）。
- 真机（安装版 0.6.96，脚本 `.workbuddy/tmp/pet-nowin/check.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/pet-nowin-result.json` + 截图）**7 / 7 PASS**：
  - S1 桌宠进程窗口列表无 `ConsoleWindowClass`（旧版有：标题为 exe 全路径的可见最小化控制台窗）；
  - S2 主窗 `Tauri Window` 可见、300×340；
  - S3 扩展样式 `ex = 0x8000198` = `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_WINDOWEDGE | WS_EX_ACCEPTFILES | WS_EX_TOPMOST`，**无** `WS_EX_APPWINDOW`（对比旧版 `0x40118` 带 APPWINDOW、无 TOOLWINDOW/NOACTIVATE）；
  - S4 宿主 `pet_visibility_set {visible:false}` → 窗口隐藏；
  - S5 `pet_visibility_set {visible:true}` → 同 hwnd 恢复显示，`show` 之后 `ex` 仍是 `0x8000198`（重贴生效，未被 tao 抹掉）；
  - S6 无其它可见的非工具顶层窗口残留（仅 `Tauri Window`、不可见的 `tray_icon_app`、`Tao Thread Event Target` 小工具窗、隐藏 IME 窗）。
- 任务栏对照：桌宠隐藏/杀掉前后截任务栏（`02-taskbar-while-hidden.png` 与临时对照图）图标不变，桌宠不再占任务栏位；桌宠区域截图 `01-pet-before-toggle.png`、`03-pet-after-toggle.png` 显示形象与气泡正常。
- 收尾后再起（不带调试参数）复核：fluxhub PID 44692 / pet PID 35688，桌宠窗 `ex = 0x8000198`、300×340 可见，无控制台窗；`boot.log` `[window] setup ready`、`[pet] spawned pid=35688`，9222 已关闭、无 mpv 残留。

## 四、产物与收尾

- MSI：`FluxHub_0.6.96_x64_en-US.msi` 106,835,968 B（101.89 MiB），SHA-256 `DCCC835515A1D5DC31522CF83345D80736E47BC7BA334138217D27A574543954`。
- 安装 `fluxhub.exe`：30,600,475 B，SHA-256 `02E444663E294ABD87CEA18CCDE1D734737E6446BF3EC85DCFC31C4D24A21A01`（FileVersion 0.6.96）；`fluxhub-pet.exe`：25,253,893 B，SHA-256 `6A2D9F08B7DE10115193CF35C7CCA1C8F330A08E8C521919D3E1C4A79ED0B793`。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`、重启 Explorer 后经 Explorer 正常启动；`design/windows/desktop-pet.md` §4 补「窗口整洁（v0.5）」条目；项目记忆与当日日志已更新。


## 五、桌宠随软件启动，随软件关闭而关闭（同版本 0.6.96 再次重建，2026-12-25 22:2x）

### 需求
用户：「桌宠随软件启动，随软件关闭而关闭」。旧版桌宠是独立生命周期（设计稿旧口径「主程序退出不杀桌宠」），宿主关闭/崩溃后 `fluxhub-pet.exe` 仍留在桌面。

### 改动
1. `windows-shell/Cargo.toml`：windows-sys 增 `Win32_System_JobObjects`。
2. `windows-shell/src/pet_ipc.rs`
   - 新增宿主 Job（`CreateJobObjectW` + `JOBOBJECT_LIMIT_KILL_ON_JOB_CLOSE`，全局 `static PET_JOB: AtomicIsize` 持有到进程结束）；`spawn_pet` 成功后 `AssignProcessToJobObject`，`boot.log` 记 `[pet] job assigned pid=N kill-on-host-exit`（失败记 `job create/assign failed … (fallback: pet watchdog)`）。宿主任何死法（正常退出、taskkill /F、崩溃）内核关句柄即终止桌宠。
   - 新增 `pub fn shutdown()`：直接同步写一行 `{"v":1,"name":"pet.quit"}` 到桌宠管道，记 `[pet] quit notified (host exit)`。
3. `windows-shell/src/main.rs`：`RunEvent::Exit` 开头调 `pet_ipc::shutdown()`（先通知优雅退出，Job 强杀兜底）。
4. `pet-shell/src/ipc.rs`
   - `dispatch` 最前（可见性过滤之前）处理 `pet.quit`：记 `quit from host` → `app.exit(0)`（隐藏态也照退）。
   - 新增 `spawn_host_watchdog(app)`：每 0.7s `OpenMutexW("Local\FluxHubHost")`（宿主单实例互斥量）；连续 4 次查不到（约 2.8s）→ 记 `host gone, exit` → `app.exit(0)`。覆盖桌宠被单独启动、旧版残留、Job 绑定失败等边缘情况。
5. `pet-shell/src/main.rs`
   - `setup` 中 `spawn_listener` 后启动 `ipc::spawn_host_watchdog`。
   - `set_autostart` 重写：新增 `host_exe()`（安装版 `<install>/fluxhub.exe`、开发版 `windows-shell/target/release/fluxhub.exe`）与 `reg_run`；自启项写 `HKCU\…\Run\FluxHub` 指向主程序 exe（开机起 FluxHub，桌宠随宿主拉起），写入时顺手删除旧版 `Run\FluxHubPet`；日志 `autostart host={enabled} ok={ok}`。
6. `src/pet/PetApp.svelte`：右键菜单文案 `开机自启` → `随软件开机自启`（开启后显示 `取消开机自启`，152px 菜单不溢出；保持 CRLF）。
7. `src/lib/components/SettingsView.svelte`：桌宠卡说明改为「随 FluxHub 启动和关闭：主程序运行时桌宠在桌面，退出主程序桌宠一并退出。…」。
8. `scripts/probe-windows-contract.mjs`：新增 1 条断言 `pet lifecycle follows host: job kill-on-close + quit notify + host watchdog + autostart runs host`（锁 Job 常量/Assign/shutdown/pet.quit/看门狗互斥量名与日志串/自启写宿主/两处文案）→ **212 passed / 0 failed**。
未改：桌宠形象/语音/托盘/显隐与管道协议其余部分，主程序其余逻辑；版本号不变（用户「小改动，不升级」）。

### 验证（真机安装版 0.6.96 重建版，脚本 `.workbuddy/tmp/pet-life-verify/verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/pet-life/`）**13 / 13 PASS**
- A 快捷方式启动：1 宿主 + 1 桌宠；`[pet] spawned pid=…` + `[pet] job assigned pid=… kill-on-host-exit`；桌宠日志 `ready`；主窗与桌宠窗可见、桌宠无 ConsoleWindowClass（截图 `01-pet-running.png`）。
- E 运行中再次点快捷方式：仍单宿主单桌宠，`[instance] 已有实例，唤起主窗口`。
- B 正常关闭（WM_CLOSE 主窗）：0.26 s 内宿主与桌宠均退出；`boot.log` `[pet] quit notified (host exit)`、`pet.log` `quit from host`。
- C 强杀（taskkill /F）：桌宠 0.129 s 内消失（Job），`pet.log` 无 `host gone, exit`（未被看门狗先碰到）。
- D 独立启动桌宠（无宿主，经 explorer 拉起）：`ready` 后约 3 s 记 `host gone, exit` 自退（`D-watchdog.json`）。
- F 隐藏态（`pet.json visible=false`）：桌宠进程在、窗口隐藏；宿主正常关闭 0.25 s 内桌宠退出并记 `quit from host`；随后恢复 `pet.json`。
- Z 收尾：经快捷方式正常启动（25044 / 19536），`job assigned`、主窗与桌宠窗可见（截图 `99-final-running.png`）。
- 结论：`result.json` SUMMARY 13/13 PASS。

### 产物哈希（0.6.96 二次重建）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,840,064 B，SHA-256 `ad505fae8fb483bc43c55f30007adc13034eef35b7fb9b37945be581e149d0f2`。
- `fluxhub.exe` 30,638,960 B，SHA-256 `4794f7722c481d441f51ff7f5b033ea8b57d89b4de4c3cb979ccdc4437546d63`。
- `fluxhub-pet.exe` 25,267,635 B，SHA-256 `b651d5d50128cb9119fc842bf4af7153dfb62630657ad7e069a40f67f8d5b292`。


## 六、遥控语音键后台拦截（同版本 0.6.96 三次重建，2026-12-25 22:5x）

### 需求
用户：「摁下遥控器语音键，软件应该拦截微软语音输入」「按了」「弹出微软语音输入框」。

### 根因
旧 `remote_keys.rs` 只在 `own_window_is_foreground()` 为真时处理 `Win+H`（其余键/后台全部放行）；主窗不在前台时遥控器语音键（固件发 `LWin 点按 + 孤立 H`，两键同毫秒、四键 2ms 内成对抬起）原样进系统 → 触发微软「Windows 输入体验」语音输入框，FluxHub 完全不响应。

### 改动（`windows-shell/src/remote_keys.rs`）
- 新增 `REMOTE_VOICE_BURST_MS = 40` 与 `claims_voice_key(foreground, lwin_to_h_ms)`：前台一律归本程序；**后台只认遥控连发**（Win→H ≤ 40ms）整组吞掉发 `Voice`；后台 Win→H > 40ms 判物理键盘 Win+H，整组补发还系统（`bg_win_h_replay` 日志 + `inject`），保留系统语音输入热键。后台其余键照旧放行。
- 状态机加 `bg_swallow`：后台吞键期间 `GetAsyncKeyState` 异步键态不可信 → 自愈退回时长兜底（`trust_async = !foreground && !st.bg_swallow`）；钩子 `take` 条件在后台也覆盖 `LWin` / `H` 与在途接管状态；`combo_key` 抬起收尾把注入 down 配平。
- 单测：`claims_voice_key_foreground_or_remote_burst_only`、`heal_trusts_async_only_when_not_bg_swallow`；探针 +1（`remote voice key: background intercepts remote Win+H burst…`）→ **213/0**。

## 七、后台语音键不再闪窗 + 全局「正在聆听」浮窗（同版本 0.6.96 四次重建，2026-12-25 23:0x–23:3x）

### 用户复测现象
「按了，现在出现窗口猛闪，窗口消失，没有出现 FluxHub 的聆听提示」。

### 根因（两条，均已实测定位）
1. **窗口猛闪 = 每次起录闪出的控制台黑框**：`asr_voice_start` 每按一次都会 `relay::find_ffmpeg()`（`where.exe ffmpeg`）和 `asr::dshow_audio_device()`（`ffmpeg -list_devices`）各起一个控制台子进程，两处都没带 `CREATE_NO_WINDOW`；宿主是 GUI 子系统，拉控制台程序即新建控制台窗并瞬间关闭 → 「窗口猛闪，窗口消失」。`util::where_exe` 同样漏标。
2. **没有聆听提示 = OSD 只画在主窗里**：主窗在后台/托盘隐藏时 `RemoteOsd` 不可见；后台语音虽然真的起录（`boot.log` 有 `voice_gesture tap` → `VoiceSession recording` → `asr voice_start`），但用户看不到任何反馈。另：主窗隐藏久了 Chromium 节流定时器，2.2s transient 结果条也可能挂很久。

### 改动
1. **控制台子进程隐藏**（`windows-shell/src`）：
   - `asr.rs::dshow_audio_device`：`list_cmd.creation_flags(CREATE_NO_WINDOW)`；枚举无音频设备时加 `[asr] dshow_audio_none ffmpeg=… status=… stdout=… stderr=… head=…` 诊断日志。
   - `relay.rs::find_ffmpeg`：`where.exe` 命令加 `creation_flags(CREATE_NO_WINDOW)`。
   - `util.rs::where_exe`：`where.exe` 命令加 `creation_flags(CREATE_NO_WINDOW)`。
2. **全局语音 OSD 浮窗**（`windows-shell/src/voice_osd.rs` 新增，`main.rs` 接线）：
   - Tauri 第二 webview 窗 `voice-osd`（启动即建、隐藏常驻、460×140 透明无边框、`always_on_top/skip_taskbar/focus:false/shadow:false`）；`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`（清 `APPWINDOW`）+ `set_ignore_cursor_events(true)` + `SetWindowPos(..., HWND_TOPMOST, SWP_NOACTIVATE|SWP_SHOWWINDOW)`：**不抢焦点、鼠标穿透、不占任务栏**；位置 = 前台窗口所在显示器顶部居中（`MonitorFromWindow` + `GetDpiForWindow` 缩放）。
   - 只做**镜像**：`host_command` 新增 `osd_overlay`（主窗推当前 OSD 状态）与 `osd_overlay_get`（浮窗页面挂载后拉快照并标 ready，宿主收到 ready 才补 Show，避免露未上色底）；主窗在前台时不显（主窗内 OSD 已可见），`on_window_event(main, Focused)` → `voice_osd::on_main_focus` 收/放；transient/critical 由壳侧 TTL 兜底收窗（2200/4000ms，与前端 `T_TRANSIENT_MS/T_CRITICAL_MS` 同值），sticky（聆听中）等主窗显式清。
   - `windows-shell/capabilities/osd.json` 新增：窗口 `["voice-osd"]`，权限 `core:default` + `host-commands`。
3. **前端**：
   - `src/osd/VoiceOsdApp.svelte`（新）：轻量 OSD 页（顶部居中胶囊：聆听态 4 根声波动画 + 文案/细节；transient 圆点；critical 危险色），`html/body` 强制透明，主题读 `fluxhub.settings.v1` 对齐主窗；订阅事件 `fluxhub://voice-osd` + 调 `osd_overlay_get` 拉初值。
   - `src/main.ts`：按 `window.__TAURI_INTERNALS__.metadata.currentWindow.label === 'voice-osd'` 分派到 `VoiceOsdApp`（删加载屏、不跑主窗 boot 逻辑），其余仍挂 `App`。
   - `src/lib/stores/remote.ts`：`osd` store 订阅（同 payload 去重）→ `bridge.sendCommand('osd_overlay', …)`；非 Windows 壳/浏览器预览静默忽略。
4. **契约探针**（`scripts/probe-windows-contract.mjs`）+2 条：`voice path: console tools spawn hidden`、`global voice OSD: background voice shows topmost no-activate overlay window` → **215 passed / 0 failed**。

### 验证
- `npm run check`（tsc + vite build）通过；`probe:win` **215/0**；`cargo test --offline -- --test-threads=1`（GNU 工具链）**344 passed / 13 ignored / 0 failed**（注：并行跑时 `ai_derived` 4 条与 `asr::voice_cancel_old_id` 因共享全局计数/状态互相干扰，串行全绿，非本次改动引入）。
- 构建：`release.ps1 -Version 0.6.96 -Bump none -SkipInstall` 全链 PASS（frontend、probe:win 215/0、probe:playlist、build:pet、pet-shell、MSI 101.92 MiB）→ `user-install.ps1 -Msi` 全项通过。
- **真机安装版（Explorer 快捷方式路径 + 诊断端口，脚本 `.workbuddy/tmp/voice-osd/verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/osd-overlay/`）14 / 14 PASS**：
  - 后台（前台 = WorkBuddy）注入 `remote:key Voice down`：`voice-osd` 顶层窗 6ms 内可见；`WS_EX` = `0x80801b8`（NOACTIVATE|TOOLWINDOW、无 APPWINDOW）；rect 在前台显示器顶部居中（center_dx 0.5px）；前台窗口仍是 WorkBuddy（不抢焦点）；页面 `body/html` 背景 `rgba(0,0,0,0)`，胶囊文案「正在聆听… / 松开结束」（sticky，声波动画），截图 `01-listening-background.png`。
  - 主窗抢前台 → 浮窗隐藏（主窗内 OSD 接管）；切回后台且仍在聆听 → 浮窗重新出现。
  - 松手 tap → 壳侧 VAD 4.27s 自动收尾 → 浮窗文案流转「正在聆听… / 说完自动结束」→「未识别到语音 / 请靠近麦克风再说一次」→ transient TTL 后自动隐藏；`boot.log` `voice_start dev=麦克风 (USBAudio2.0)`、`voice_auto_end no-speech`、`voice_stop noSpeech`。
  - **控制台闪窗守卫**：全程 12ms 轮询顶层窗口，无任何 `ConsoleWindowClass` / Windows Terminal 窗口出现（`console_hits=[]`）。
  - 前台对照（`foreground-check.txt`）：FluxHub 前台按语音键 → 浮窗保持隐藏、主窗 `.osd` 正常显示「正在聆听… / 松开结束」→「未识别到语音…」，无重复提示。
- 观察：从 WorkBuddy 沙箱内直接 `Start-Process fluxhub.exe` 启动的实例，子进程（where/ffmpeg）继承受限令牌会返回 code=5/空输出（`dshow_audio_none` 日志可见）；经 Explorer 快捷方式（真实用户路径）一切正常 — 属测试启动方式差异，非产品缺陷。

### 产物哈希（0.6.96 四次重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,872,832 B（101.92 MiB），SHA-256 `FD2B31788609A68C29FE52C66F11E105130C2D45DA3FD56A13629C7FB858504F`。
- 安装 `fluxhub.exe` 30,786,581 B，SHA-256 `F0C136AFF7C099424D6CAAF6FB71619DB2E2A1B133D4EF8D0D36D935D2BC97EA`（与 MSI payload 一致）。
- 安装 `fluxhub-pet.exe` 25,267,635 B，SHA-256 `F6D0703A712FBED5392DFB08F24B3A8E767E855129AE7EF827759D0077AD98F3`。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`，经桌面快捷方式正常重启（fluxhub PID 30520 / pet PID 28284，`setup ready`、`[voice-osd] 浮窗已创建/页面就绪`、9222 已关闭）。


## 八、语音键只在 FluxHub 聚焦时拦截；聆听胶囊改为聚焦时顶部居中显示（同版本 0.6.96 五次重建，2026-12-25 23:5x）

### 用户口径修正
「只有 fluxhub 软件拦截微软语音输入，其他任何软件都不要拦截，仍使用微软语音输入。焦点在 fluxhub 软件时，摁下遥控器语音键，才在屏幕顶部中间出现 FluxHub 的『正在聆听…』小胶囊」。

### 改动
1. **钩子只在 FluxHub 前台拦截**（`windows-shell/src/remote_keys.rs`）：
   - 删除后台遥控连发识别（`REMOTE_VOICE_BURST_MS`、`claims_voice_key` 双参版、`bg_swallow` 状态与自愈特判、`bg_win_h_replay` 补发）；
   - 新增 `takes_foreground_keys(foreground) -> foreground` 归属门，`hook_proc` 仅在 `own_window_is_foreground()` 为真时调用 `handle_real`；其他任何软件前台**不吞任何键**，遥控器 Win+H 原样交给系统触发微软语音输入；后台媒体/音量/浏览器键同样全部放行；
   - 钩子安装日志改为「仅本程序前台接管…其他软件前台一律放行交给系统」；单测改为 `takes_foreground_keys_only_when_fluxhub_focused`（9/9）。
2. **顶部胶囊只在焦点位于 FluxHub 时显示**（`windows-shell/src/voice_osd.rs`）：
   - Overlay 增加 `key`，只接管 `key == "voice"` 的语音聆听/识别/结果条；显示条件由「`!own_window_is_foreground()`」反转为「`own_window_is_foreground()`」；`on_main_focus` 改为 `focused && visible && ready && key == "voice"` 才 Show，失焦立即 Hide；
   - 非语音 OSD（音量/频道/播报等）不进胶囊，仍留在主窗内嵌 OSD。
3. **主窗不再重复画语音条**：`remote.ts` 镜像 payload 增加 `key`，成功后置 `osdCapsuleHost = writable(true)`；`RemoteOsd.svelte` 在宿主接管时跳过 `key === 'voice'` 的渲染（计时/`osdExpired` 照常运行，过期由主窗 store + 壳侧 TTL 双保险）；浏览器预览/无胶囊宿主仍走主窗内嵌 OSD。
4. 契约探针更新 2 条（仍 **215/0**）：`remote voice key: only FluxHub foreground intercepts; other apps keep Microsoft Win+H`、`voice OSD capsule: top-center capsule only while FluxHub is focused, no duplicate inner OSD`；`npm run check` 通过、GNU `cargo test --offline remote_keys -- --test-threads=1` 9/9。

### 真机验证（安装版 0.6.96，Explorer 快捷方式 + 诊断端口；脚本 `.workbuddy/tmp/voice-capsule/verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/voice-capsule/`）15 / 15 PASS
- A 基线：主窗 + `voice-osd` 存在，胶囊初始隐藏。
- B 焦点在 FluxHub 主窗按语音键：胶囊 33ms 内可见；页面文案「正在聆听… | 松开结束」（sticky）、`body/html` 透明；`WS_EX = 0x80801b8`（NOACTIVATE|TOOLWINDOW 无 APPWINDOW）；`rect=[672,35,575,175]` 居中于 1920 显示器 `center_dx=0.5px`；前台仍是 FluxHub（不抢焦点）；截图 `01-focused-listening.png`。
- B 主窗内 `.osd` 不再出现语音条（全程轮询 `main_osd_voice_hits=[]`，无重复显示）。
- C 焦点切到其他软件（Fluxio.exe 前台）：胶囊立即隐藏；同一轮录音在后台走完（VAD 4.2s 收尾）全程胶囊 0 次出现。
- D 焦点回 FluxHub 再按一轮 tap：胶囊「正在聆听… / 松开结束」→「正在聆听… / 说完自动结束」→「未识别到语音 / 请靠近麦克风再说一次」（transient）→ 自动隐藏（结果条后 1.16s）；`boot.log` `voice_start dev=麦克风 (USBAudio2.0)`、`voice_auto_end no-speech`、`voice_stop noSpeech`。
- 控制台闪窗守卫：全程 12ms 轮询无 `ConsoleWindowClass` / Terminal 窗口（`console_hits=[]`）。

### 产物哈希（0.6.96 五次重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,864,640 B（101.91 MiB），SHA-256 `C19F752E6ECB3D6B6AFCBF05084D2886370819EB5394E2ECB635DCE996C436BD`。
- 安装 `fluxhub.exe` 30,730,274 B，SHA-256 `640F5B1F06BB1C5E7F36D569493E14575C3F970D252649A62A1810EE283CC107`。
- 安装 `fluxhub-pet.exe` 25,267,635 B，SHA-256 `36E1BE134DB0AC4DED6F6B81E6B6FB52DEA47202F7CF251DD8489C5A1501071F`。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`，经桌面快捷方式正常重启（fluxhub PID 13504 / pet PID 28524，`setup ready`、`[voice-osd] 浮窗已创建/页面就绪`、9222 已关闭）。


## 九、主窗关闭即退出（消除无主窗残留）+ 快捷方式无反应自愈（同版本 0.6.96 六次重建，2026-12-25 23:4x–23:5x）

### 用户报障
「桌面快捷方式没反应」；随后强调「不要出现类似错误，已出现多次」。

### 根因（实测确认）
1. 上一轮新增常驻隐藏浮窗 `voice-osd` 后，点主窗 X（WM_CLOSE）只销毁主窗、进程与桌宠继续活着（Tauri 认为还有窗口不退出）→ 进程成了**无主窗僵尸**（枚举：进程 13504 只剩 `FluxHub OSD` / `FluxHubRawMouse` 等隐藏窗，无 `FluxHub` 主窗）。
2. 此时再点桌面快捷方式：`instance.rs` 单实例互斥量 `Local\FluxHubHost` 已存在 → `FindWindowW("Tauri Window","FluxHub")` 找不到主窗 → 只写一行 `[instance] 已有实例运行，但未找到主窗口` 就退出 = **点了没反应**，多次启动均如此（`boot.log` 两条 `fluxhub start pid=25240/19332` 后即止）。

### 改动
1. **主窗关闭 = 退出整个应用**（`windows-shell/src/main.rs`）：`on_window_event` 对 `main` 的 `CloseRequested` `api.prevent_close()` + `request_exit(app)`（一次性 `AtomicBool`，`elog "[window] 主窗关闭 → 退出应用"` + `app.exit(0)`）→ 走 `RunEvent::Exit` 清理并发 `pet.quit`（桌宠随软件关闭）；`Destroyed` 同样兜底 `request_exit`。隐藏（`hide_main`/`toggle_main`）不走关闭事件，语义不变。
2. **单实例自愈加固**（`windows-shell/src/instance.rs` 重写 + `Cargo.toml` 加 `Win32_System_Diagnostics_ToolHelp`）：
   - 已有互斥量时先 `wait_main_window(WAIT_MAIN_MS=2500ms)`（100ms 轮询 `FindWindowW`）覆盖连点快捷方式的新实例启动竞态，找到即唤回；
   - 唤回 `wake_existing` 增加 `AttachThreadInput`（挂当前线程到前台线程/目标线程）+ `BringWindowToTop` + `SetForegroundWindow`，解除后台进程前置被系统拒绝的前台锁；仍先按 `IsIconic`/`IsWindowVisible` 决定 `SW_RESTORE`/`SW_SHOW`；
   - 等不到主窗 = 无主窗残留：`reclaim_from_stale()` 用 Toolhelp32 枚举同名 `fluxhub.exe`（排除本进程）→ `OpenProcess(PROCESS_TERMINATE|SYNCHRONIZE)` + `TerminateProcess` + 等待退出（旧宿主 Job 关句柄同时收掉桌宠）→ 本进程接管互斥量继续正常启动，日志 `[instance] 结束无主窗旧宿主 pid=…` / `[instance] 自愈：已结束无主窗旧实例，本次启动接管`。
3. 契约探针：单实例断言补 `WAIT_MAIN_MS`/`wait_main_window`/`AttachThreadInput`/`reclaim_from_stale`/`sibling_host_pids`/`TerminateProcess`；新增 `main window close exits whole app (hidden voice-osd must not leave a windowless zombie)` → **216 passed / 0 failed**；`npm run check` 通过；GNU `cargo check` 通过。

### 真机验收（安装版 0.6.96，脚本 `.workbuddy/tmp/close-exit/verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/close-exit/result.json`）6 / 6 PASS
- A 快捷方式启动：fluxhub 24564 + pet 7316，主窗可见。
- B `PostMessage(WM_CLOSE)` 主窗：**0.26s** 内宿主与桌宠均退出；`boot.log` 有 `[window] 主窗关闭 → 退出应用`、`[pet] quit notified (host exit)`（不再留僵尸）。
- C 再点快捷方式：新实例 fluxhub 30152 + pet 16580，主窗可见。
- D `ShowWindow(SW_HIDE)` 隐藏主窗后点快捷方式：同一 PID 被唤回可见（`[instance] 已有实例，唤起主窗口 …`），无第二进程。
- E 连点两次快捷方式（间隔 0.15s，启动竞态）：仍 1 宿主 1 桌宠、1 可见主窗（第二个实例等主窗出现后唤回退出）。
- F 无主窗残留自愈：以同名占用程序（`fake/fluxhub.exe`，`CreateMutexW("Local\FluxHubHost")` 后空睡、无窗口）模拟旧僵尸 → 点快捷方式 2.5s 后日志 `[instance] 结束无主窗旧宿主 pid=24200` + `[instance] 自愈：已结束无主窗旧实例，本次启动接管`，新主窗可见（fluxhub 24308 + pet 9768），fake 进程已死。

### 产物哈希（0.6.96 六次重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,872,832 B（101.92 MiB），SHA-256 `6AE32D50BFAF238EE2C45CF04A5F8B1A00BF32DC7A3DC5FAEFE0F40C7C4CCB4D`。
- 安装 `fluxhub.exe` 30,740,666 B，SHA-256 `817E4238E0BD51A8FC6819F71F0AE0264A228BBC62350BA53444BCD5E4537EED`。
- 安装 `fluxhub-pet.exe` 25,267,635 B，SHA-256 `C63DE3D03C78CC15713B59290D5D5B0CE81945CC2D05D8F6401C0D66C2980E65`。
- 收尾：验收结束实例保持运行（fluxhub 24308 / pet 9768，主窗可见），无调试端口残留。


## 十、焦点在 FluxHub 按遥控语音键仍弹微软输入 → 根因：遥控器 LWin 是驱动注入事件（同版本 0.6.96 七次重建，2026-12-26 00:0x–00:3x）

### 用户报障
「打开软件，摁遥控器语音键，焦点在软件上，仍然出现微软语音输入窗口」。

### 根因（抓包实证）
1. `verify-0.6.96/voice-bg/keys-before.txt` 里遥控语音键的真实事件：
   `291.207 vk=0x5B scan=0x5B flags=0x1 extra=0x0 down`（LWin，**LLKHF_INJECTED=1**，由遥控器接收器/驱动注入）
   `291.207 vk=0x48 scan=0x23 flags=0x0 extra=0x0 down`（H，物理）
   `291.208 vk=0x5B flags=0x81 up`；`291.209 vk=0x48 flags=0x80 up`。
2. `remote_keys.rs::hook_proc` 旧过滤 `let injected = (info.flags & LLKHF_INJECTED) != 0 || info.dwExtraInfo == INJECT_MARK; if !injected {…}`
   把带 `LLKHF_INJECTED` 的 LWin 按下/抬起整条跳过 → 状态机见不到 Win，H 到达时 `(st.win_down || st.pending_tap)` 为假 → H 放行进系统。
   系统拿到「驱动注入的 LWin + 物理 H」→ Win+H 热键触发微软「Windows 输入体验」语音输入窗口，即使焦点在 FluxHub。`boot.log` 无 `voice_gesture`/`voice_start`（FluxHub 完全没响应）。

### 改动（`windows-shell/src/remote_keys.rs`）
- 过滤改为**只跳过本进程注入的重放键**：新增 `fn is_own_injected(extra_info: usize) -> bool { extra_info == INJECT_MARK }`，`hook_proc` 改 `if !is_own_injected(info.dwExtraInfo) { … }`；移除 `LLKHF_INJECTED` 导入与用法。
- 注释写清抓包事实与不可回退原因：遥控器驱动注入的 LWin（extra=0）必须像真实按键一样进状态机与 H 配对；其他程序/驱动注入键当真实按键处理。
- 单测新增 `skips_only_own_injected_replays_not_remote_driver_win`（`INJECT_MARK` 跳过；extra=0 / 任意 extra 不跳过）→ `cargo test --offline remote_keys -- --test-threads=1` **10 passed**；探针 `remote voice key…` 断言更新（`is_own_injected`、`!includes('(info.flags & LLKHF_INJECTED)')`）→ **216 passed / 0 failed**；`cargo check` 通过。
- 无前端改动，同版本重建。

### 真机验收（安装版 0.6.96，脚本 `.workbuddy/tmp/voice-inject-own/verify2.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/voice-inject/`）8 / 8 PASS
- 注入序列按抓包复刻（SendInput：LWin down + H down 同毫秒 + LWin up + H up，驱动注入 extra=0）。
- A 焦点在 FluxHub（pid 30816）：`boot.log` `[remote-keys] voice_gesture mode=tap heldMs=0 repeats=0 lwinToHMs=0` → `[asr] voice_start dev=麦克风 (USBAudio2.0)` → `voice_auto_end no-speech` → `voice_stop noSpeech`；`FluxHub OSD` 顶部胶囊可见（截图 `A1-focused-listening.png`，文案「正在聆听… / 说完自动结束」）；全程无 TextInputHost 小窗（微软语音输入面板）、无 ConsoleWindowClass/终端闪窗；主窗 `.osd` 不重复。
- B 焦点在别的软件（自建 dummy 窗口）：FluxHub 无 `voice_gesture`/`Voice`/`voice_start`（全量 `CallNextHookEx` 放行，不拦截）。
- 说明：Bash 沙箱里 SendInput 的事件要先有同会话 python 抓包钩子（key_spy2）才能穿越到 FluxHub 钩子（无 spy 时沙箱注入不被 FluxHub 钩子看到；真实物理遥控器输入不受此限制）。测试后已清理 spy/dummy，9222 关闭，实例 30816 正常运行。

### 产物哈希（0.6.96 本次同版本重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,868,736 B（101.91 MiB），SHA-256 `E4C356966F8138E10CEC69FA715DC4A5CC1D62AB64E0EF5AFBFD5C25DB238A5D`。
- 安装 `fluxhub.exe` 30,740,841 B，SHA-256 `48C19910866197FF095D464BE89AB76A7BB6385AF8F4325B8B8C581713F2B47A`。
- 安装 `fluxhub-pet.exe` 25,267,635 B，SHA-256 `D6BD02FDF0C5F150F0A7AC17B8004EE5AD070D11C0E881070F232FEA05FA30EC`。


## 十一、按钮行为全栈核查与优化（同版本 0.6.96 八次重建，2026-12-26 01:0x）

### 用户请求
「全栈核查各个按钮的行为逻辑，优化」。

### 审查范围
- 前端 Svelte 5 组件：`PlayerView`、`MarketView`、`DownloadPanel`、`SettingsView`、`SourceManager`、`EpgGrid`、`ChronoRail`、`VodHub`、`PlaylistImport`、`TrackSelect`，以及演示页/浮窗（`ReaderDemo`/`SubtitleDemo`/`StateMemoryDemo`/`ThemeDemo`/`FluxField`/`CrashNotice`/`PlaybackDeniedNotice`/`SlotHost`/`PetApp`/`RemoteOsd`/`VoiceOsdApp`）；约 346 个 `<button>`、76 个 `sendCommand` 全部与宿主实现比对（均有实现）。
- 状态层：`vodStore`、`epgStore`、`pluginStore`、`watchStore`、`sourceStore`、`remote.ts`。
- 后端：`windows-shell/src/remote_keys.rs`、`src-tauri/src/shell/host_api.rs` 等按钮对应命令实现。

### 发现并修复的按钮缺陷
1. **晚到回包覆盖新状态（竞态）**：
   - `vodStore.ts`：新增模块级 `browseSeq`/`searchSeq`；`loadVodBrowse`、`showMoreVodBrowse`、`runVodSearch`、`showMoreVodSearch` 每个 `await` 后校验序号，过期回包直接丢弃（成功/失败路径都校验）；`clearVodSearch` 递增 `searchSeq` 作废在途搜索，防止清空后旧结果「复活」。
   - `epgStore.ts`：新增 `dayLoadSeq`；`loadEpgDay` 快速切日时旧日 `epg_channels`/`epg_programmes`/错误/加载态回包全部丢弃，避免旧日节目覆盖新日。
2. **异步按钮连点无锁（重复发命令/状态反转）**：
   - `PlayerView.svelte`：`bilingualBusy`/`liveDualBusy`/`liveAsrBusy`/`liveVoiceBusy` 四把在途锁，`toggleLiveDual`/`toggleLiveAsr`/`toggleLiveVoice`/`toggleBilingual` 入口防重入 + `try/finally`；桌面与手机两套模板对应按钮加 `disabled`/`aria-busy`。
   - `MarketView.svelte`：`toggleBusy`（按 host id）锁 `toggleHost`；三处启用开关 `disabled={!!toggleBusy}`；`act()` 全部动作按钮/文件选择/路径输入在任意动作在途时统一禁用，避免并发动作；「按路径预检」同时校验空输入。
   - `DownloadPanel.svelte`：`actBusy` 锁 `act()`，`start()`/`playDone`/`importDone` 入口重入保护；各任务操作按钮与直接播放/入库按钮在途禁用。
   - `SettingsView.svelte`：`togglePlugin` 去 `window.confirm` 改**原地两段式确认**（首次点击只置 `pluginConfirm`，4s 超时收回；再点一次才真正停用播放驱动）+ `pluginBusy` 共用锁（插件开关/清空配置）；`clearPluginConfigOne` 抽函数；`petBusy`、`draftBusy` 锁桌宠开关与保存草稿；AI 状态卡刷新/清缓存/复位熔断合并 `runAiAction(kind)` 共用 `aiActBusy` 并统一 `disabled`/在途文案。
   - `refreshAiUsage` 在途时再次调用改为**排队补跑一次**（`aiUsageQueued`），清缓存/复位熔断后的联动刷新不再被吞。
   - `SourceManager.svelte`：`pausing`/`noticeBusy` 锁暂停/忽略/确认刷新，`doDiscover`/`doRefresh`/`doRollback` 入口防重入；对应按钮 `disabled`。
   - `EpgGrid.svelte`：`doClear` 防重入；`loadSample` 改为 `importing` 在途锁 + 失败提示「加载失败：…」+ 按钮 `disabled`。
3. **阻塞式原生确认框**：`SettingsView` 停用播放驱动不再调用 `window.confirm`（QtWebKit 模态会卡消息循环、WebView2 可能吞模态），统一为页面内二次确认文案 `role="alert"` + 开关 `confirming` 样式。
4. **契约探针新增 2 条**（`scripts/probe-windows-contract.mjs`）：
   - `button behavior: in-flight guards for async toggles and no blocking window.confirm`
   - `button behavior: stale late responses dropped for vod browse/search and epg day load`
   → **219 passed / 0 failed**。

### 门禁
- `npm run check`（`tsc --noEmit` + `vite build`）通过（bundle 约 734 kB）。
- `npm run probe:win` **219 / 0**。
- Rust 零改动（本轮仅前端 + 探针）。
- 构建：`release.ps1 -Bump none -SkipInstall`；安装：`user-install.ps1 -Msi <MSI>` 全部检查通过；从桌面快捷方式 `explorer.exe "C:\Users\Guoguo\Desktop\FluxHub.lnk"` 启动核验。

### 真机验收（安装版 0.6.96，脚本 `.workbuddy/tmp/buttons-verify/verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/buttons/`）10 / 10 PASS
- A 启动渲染时间轴主页，注入错误收集器（`window.__btnErrs`）。
- B 设置页点「MPV 播放引擎」开关一次：只出原地确认文案（「再点一次确认停用…」），`aria-checked` 仍为 true，4.3s 后确认收回，无原生弹窗。
- C 非驱动插件「M3U 源提供器」同一任务双击：MutationObserver 抓到在途 `disabled`，只翻转一次并恢复，测试后已恢复启用（`plugin_scan_all` disabled plugins: []）。
- D AI 状态卡三按钮（刷新/清缓存/复位熔断）：在途三按钮同禁并恢复，无错误行。
- E 节目单连点两次「后一天」：日期到 12月28日周一，点「今天」回到 12月26日周六，无错误横幅，加载态归零。
- F 点播搜索提交期间按钮 `disabled`、文案「搜索中…」，回包后恢复「搜索」。
- G 源管理刷新确认条开→取消→Reset 提示「已重置界面状态（配置与列表未动）」。
- H 插件市场渲染 13 张卡片。
- I 全程无未捕获异常/未处理拒绝。截图：`settings.png`/`epg.png`/`vod.png`/`source.png`/`market.png`、结果 `result.json`。

### 产物哈希（0.6.96 本次同版本重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,868,736 B（101.91 MiB），SHA-256 `482A80CA822F9F73C8E04E3C56BF52EE67F8F86C56F06CA4C6A9F77E57FD2374`。
- 安装 `fluxhub.exe` 30,680,496 B，SHA-256 `C9A719678FB98CAC5A8F4173B1912947E03FEBC3FE6D39BF92ED6A7EA7E32D73`。
- 安装 `fluxhub-pet.exe` 25,267,635 B，SHA-256 `4F2847C7D8A7B24B33D6C1EF6E7BB4EBB7406D2EDC20AA89F5508813C1E6259C`。
- 收尾：清除 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 后从桌面快捷方式重启，确认主窗/桌宠正常且无 9222 监听。


## 十二、UI 设计全栈审查与优化（同版本 0.6.96 九次重建，2026-12-26 09:0x–10:1x）

### 触发
用户切换到「UI 设计全栈专家团」并说「继续」。按专家团 SOP：Phase 1 视觉设计审查（frontend-design-architect）→ Phase 2 体验/无障碍审查与交叉复核（ux-ui-designer）→ Phase 3 前端落地（frontend-engineer），主理人编排、拍板与验收。只改前端与截图/脚本，**不改 Rust、theme.css、安装脚本**。

### 主要改动
1. **描边令牌层与层级**：`shell.css` 三主题新增 `--edge / --edge-strong`（显式 rgba；A `.28/.42`、B `.26/.40`、C `.26/.34`），`--card-border / --card-border-strong / --btn-border` 全部映射；C 主题两处裸 hex 去掉；`--line` 未采用（避免撞阅读器局部纸面色板）。`PlaybackDeniedNotice` 失效的 `var(--line)` 改 `var(--card-border-strong)`。
2. **去强调色通胀（状态不再抢焦点）**：统一选中态语法为 `accent-soft 底 + text-1 字 + 600 字重`（合规，A 主题 accent 小字仅 3.92–4.23 不达 4.5）：`shell.css .v-btn.on`（+ inset `accent-edge` 环，hover 不叠双环）、`SettingsView .seg button.on` / `.ghost.on`、`VodHub .seg-btn.on/.chip.on/.ep.on`、`ChronoRail .seg.on`；`MarketView .card.enabled/.lrow.enabled` 改左侧 `inset 3px accent` 竖条 + hover `--accent-edge`；`EpgGrid .programme.current` 改 `accent-soft` 底 + `transparent` 边 + `inset 3px accent` 竖条，`.focused` outline 保留（正在播 = 底+条，焦点 = 唯一描边）。
3. **对比度收口（AA 4.5）**：C 浅色主题派生文字色覆写 `--ok-fg rgba(15,114,51,1)` / `--warn-fg rgba(132,86,0,1)` / `--err-fg rgba(180,35,24,1)`（三底实测 4.94–6.57）；连带 `MarketView .primary.danger` 实底/边改回 `--warning`、`App .badge.ok` 及绿点改 `--ok-fg`；`MarketView .rating span`、`PlayerView .asr-err/.asr-warn/.bi-btn.err`、`EpgGrid .v-btn.danger` 等改 `--warn-fg/--err-fg`；`ChronoRail .i-flag.soon` 改 `warn-soft + warn-fg` 对称方案；`SettingsView .pill.driver` 字色 `text-1` + `accent-edge` 边；`DownloadPanel .dl-badge/.dl-eng`、`MarketView .tag.upd/.tag.src`（`.major` 保留 warn 环）、`PlaylistImport .tag.last/.row.on .idx`、`VodHub .ep-st` 改 compliant 配色。
4. **信息性 10px → 11px**：`DownloadPanel` ×4、`VodHub` ×2、`PlaybackDeniedNotice` ×1、`ReaderDemo` ×2；保留装饰性 10px（caret/kbd/图标）。
5. **布局与控件度量统一**：`VodHub`/`SourceManager` 去掉自加 padding（标题左起点与 settings/market/epg 一致，真机量得均 x=235）；`shell.css` 新增 `--ctl-h: 32px / --ctl-h-sm: 28px`（≤1279 → 44/40，≤767 → 48/44），`.v-btn/.v-btn.sm/.v-select` 与两页自建 `.btn`、Market `.primary/.ghost` 统一吃令牌；两页 `.bar.*` 去实边 + fs-12；`MarketView .desc` 高度改 `calc(var(--fs-12)*1.75*2)` 修第三行被切。
6. **页头与文案去工程口径**：7 处内部阶段码 eyebrow 改用户语（调试/节目单/字幕/阅读/内容场/状态/主题；Chrono「主页 · HOME」保留）；EPG 副标题去掉频道列/行高/每小时实现参数；`Reset` → 「重置界面」；`App META` 11 个视图键位与说明按真实实现订正（保留 `META.chrono.ops` 探针锁定四行与 `vod about: '点播：` 前缀）；底栏键位提示改「↑↓ 移动 / Enter 打开 / Tab 进主区」。
7. **减动效与密度如实**：`shell.css` 增 `:root[data-motion="reduce"] *` 规则；`App`/`ReaderDemo` 的 `scrollIntoView` 与 `RemoteOsd` 的 reduceMotion 读 `data-motion`；设置页密度下注明「仅记录偏好，不改变布局」（不接几何）。
8. **键盘与焦点契约**：
   - 新增 `src/lib/a11y/modalFocus.ts`（不用 inert；Tab 首尾循环；过滤 `tabindex=-1`；关闭归还触发元素）；接入 `App` 抽屉/导航/说明/手机 sheet、`VodHub` 配置与详情抽屉、`PlayerView` 三个 vsheet；`openPlayer/closePlayer` 焦点记还。
   - `PlayerView onKey`：焦点在 `button/a/[role=slider]/[role=switch]/[role=button]/[contenteditable]` 内时放行，空格不再被全局播放快捷键截走；Esc 仍逐层关闭。
   - `EpgGrid` 网格可聚焦：`role=region` + `tabindex=0`，↑↓ 换频道行、PgUp/PgDn 翻屏、焦点随节目块（`data-pid`）；`PlaylistImport` 行 roving tabindex、↑↓/PgUp·PgDn/Home·End 跨虚拟窗口滚动聚焦；行内按钮保留 Tab 可达（不加 -1）。
   - 破坏性动作原地确认条（EPG 清空、Source 刷新/回滚、Market 安装/卸载、Settings 导入）打开即聚焦「取消」，关闭归还；**设置导入**改为先预览（文件名/组数/组名，`role=alertdialog`）确认后才 `setSettings`，取消提示未改动，全程无 `window.confirm`。
   - 状态播报：`App .hit/.rail-empty` `role=status`、`railStop` 防筛选后无 Tab 停靠；EPG 日期 `aria-live=polite`；各加载文案 `role=status`；EPG 箭头 `aria-hidden`。

### 门禁与真机验收
- `npm run check` 通过（`tsc --noEmit` 0 错；bundle `src-tauri/assets/index.html` 752.49 kB / gzip 236.65 kB）；`npm run probe:win` **219 passed / 0 failed**（未新增断言）；`probe:playlist` ALL PASS；`probe:sync` ALL PASS。
- 构建：`release.ps1 -Version 0.6.96 -Bump none -SkipInstall` 全 PASS（frontend / probe:win / playlist / pet / MSI）；安装：`user-install.ps1 -Msi …` 全部检查通过；桌面快捷方式启动核对（pid 26208 + pet 17412）。
- 真机验收（`.workbuddy/tmp/ui-round-verify/verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/ui-round/`：`result.json` + `01-settings-A.png` `02-market-A.png` `03-epg-A.png` `04-source-A.png` `05-vod-A.png` `06-settings-C.png`）**12 / 12 PASS**：
  A 启动时间轴主页 + 错误收集器；B 令牌解析 `--edge`=rgba(148,176,220,.28)、`--card-border` 同值、`--btn-border`=rgba(...,.42)，密度说明在、选中态 accent-soft 底 + text-1 字；C 五视图 h3 左起点均 235；D EPG 日期 aria-live=polite、`.programme.current` 底 accent-soft + border transparent + inset 3px accent、`.focused` outline solid；F 点播配置抽屉打开焦点落关闭按钮、14 次 Tab 不出抽屉、Esc 关闭后焦点回「配置」；G 切 C 主题派生色 rgba(15,114,51,1)/(132,86,0,1)/(180,35,24,1)、`.v-pill.ok` 字色 rgb(15,114,51)，再恢复 A；H 全程无未捕获错误。
- 视觉复核：architect 只读复核 P0/P1/P2 均已核对；残余 4 项（`.pill.driver`、`.v-btn.on` 悬停双环、VodHub 分段环、C 绿点）与 META 订正、`ChronoRail .i-flag.soon`、`modalFocus` 加固均已在构建前落盘并复跑门禁。

### 产物哈希（0.6.96 第九次同版本重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,864,640 B（101.91 MiB），SHA-256 `458BFC422B5A4C66AFED11802F6E9F2C17125BA952246DD0FFB5589FB1CDFFF1`。
- 安装 `fluxhub.exe` 30,682,544 B，SHA-256 `D97375ECC6C3FF629898EF507A5C76B535FED461D85BAD9B9D803A377072A31F`。
- 安装 `fluxhub-pet.exe` 25,267,635 B，SHA-256 `627DD53338054ED4BF6A19FE5CD4B0206AC88DD17256AE6BB9E14F47E35EA1C2`。
- 收尾：已清除 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 并正常关闭旧实例后从桌面快捷方式重启（fluxhub pid 40224 + pet 22292，主窗响应正常，9222 无监听）。

### 未做/已知边界（后续可选）
- 密度开关不接布局几何（仅如实标注）；`WIDE_VIEWS` 维持 13 项（平板 60/40 分栏仍不渲染，META 仅用于竖屏说明抽屉；`.gutter/.inspector` 死代码保留）。
- U6b 触控目标（`.seg/.qclear/.help-x/.switch` 断点放大）本轮未做；`EpgGrid .arrow` 仍 accent（图形 3:1 合规）；VodHub 实底徽标 10px 保留。
- 模态焦点契约已接 App/VodHub/PlayerView 弹层；`MarketView` 详情侧栏刻意保持非模态（`aria-modal=false`）不接；真实手柄遥控器语音键与桌宠全屏避让仍待用户实机复测。

## 十三、基线以下小项收尾：EPG 箭头 / 徽标字号 / 触控放大 / 平板分栏恢复 / 密度接线（同版本 0.6.96 十次重建，2026-12-26 10:1x–10:3x）

### 触发
用户指定做 §十二「未做/已知边界」里的基线以下细小项：`EpgGrid .arrow` 颜色、VodHub 实底徽标字号、`.seg/.qclear/.help-x/.switch` 触控放大、`WIDE_VIEWS` 平板分栏恢复、密度接线。原有长期待办（点播 P2、桌宠全屏避让、遥控语音键实机复测）不动。只改前端 + 探针，**不改 Rust、theme.css、安装脚本**。

### 主要改动
1. **EPG 续播箭头达标**：`.arrow` 由 `var(--accent)` 改 `var(--text-2)`（三主题在节目块底 / `accent-soft` 底均 ≥5.78:1；真机实测 `rgb(165,176,190)`）。
2. **VodHub 实底徽标回 11px 地板**：`.corner`（accent 实底 + `--text-on-accent`）`--fs-10` → `--fs-11`；该文件已无 `fs-10`。
3. **触控小件放大（U6b）**：桌面尺寸不变，≤1279 平板吃 `--ctl-h`=44、≤767 手机 48：
   - `ChronoRail`：`.filter-phases` `min-height: var(--ctl-h)`；`.seg` 高 `calc(var(--ctl-h) - 6px)`（38）；`.help-x` `var(--ctl-h)` 方形。
   - `MarketView`：`.seg .v-btn` `min-height: var(--ctl-h)`；`.switch` 44×26（旋钮 20 / 平移 18）→ 48×28（22 / 20）；`.qclear::after` 透明命中层 `var(--ctl-h)` 方形。
   - `SettingsView`：两个分段组 `min-height: var(--ctl-h)`；`.help-x`、`.qclear::after` 命中层、`.switch i` 22。
   - `EpgGrid` / `SourceManager` / `PlaylistImport`：`.qclear::after`、`.help-x` 同法；`VodHub .seg-btn` 改 inline-flex + `min-height: var(--ctl-h); padding: 0 14px`；`SubtitleDemo .seg .v-btn` 吃令牌。
   - `qclear` 命中层只扩可点区域、不改视觉（EPG 视觉 18、市场视觉 20），不撑破 30 高搜索框。
4. **平板 60/40 分栏恢复**：`WIDE_VIEWS` 由 13 项收缩回自带第二栏/多列的 7 项（`chrono / playlist / vod / flux / market / epg / reader`，含探针锁定 `vod`）；单栏 6 视图（`source / subtitle / memory / theme / settings / debug`）在平板横屏 1024–1279 重新渲染分栏 + 中缝 + 右栏说明。`.work.split` 主区仅约 60% 宽，视口媒体查询不触发，故在分栏容器内把 `.dbg-grid`、`:global(.theme-layout)`、`:global(.stage)` 收成单列，避免压扁 / 横向溢出。
5. **密度接线（`data-density="compact"` 真正生效）**：`shell.css` 新增 `--density-space-1..5`（单档 8/12/16/20/24，紧凑 6/8/10/12/16）、`--density-field-pad`（10→6）、`--density-row-h`（38→34）、`--density-card-gap`（18→12）、`--density-card-min-h`（236→190）；**单档每项都等于改动前现值（默认视觉零变化）**，紧凑档触控目标 44/48 不回退。
   - 接线点：`shell.css` `.vhead` / `.v-toolbar` / `.v-banner`；`App` `--nav-h: var(--density-row-h)` 与主区 padding；`MarketView` 根 gap、网格 gap / 底部留白、卡片 gap / min-height / padding、480px 卡 padding；`SettingsView` 卡片 padding / 下边距与 `.field` 内距、`.field.row` gap；`ChronoRail` 内边距。
   - 文案同步：设置页密度说明改为真实档位口径（单档 32/112/16，紧凑 0.8 → 26/90/12，触控 44/48 不回退）；`META.theme.ops` 改「切换密度（单档 / 紧凑） D」。
   - 顺带修 `SettingsView` 「恢复全部默认」漏 `ai` 组（补 `ai: SETTINGS_DEFAULTS.ai`）。
6. **探针 +4 条（219 → 223）**：箭头色 + 徽标字号；触控断点断言（各组件 `@media (max-width: 1279px)` 与 `--ctl-h`）；`WIDE_VIEWS` 7 项 + split 单列兜底 + `splitOn` 定义；密度令牌与接线点 + 恢复默认含 `ai`。同步修正 §十二 遗留的旧断言口径（`WIDE_VIEWS` 13 项 → 7 项）。

### 门禁与真机验收
- `npm run check` ✓（`tsc --noEmit` 0 错）；`npm run probe:win` **223 passed / 0 failed**；`probe:playlist` ALL PASS；`probe:sync` ALL PASS。
- 构建前用无头 Chrome 打开单文件产物，桌面 1440 / 平板 1180 / 手机 390 三形态预览核对布局与截图（含 split 单列兜底、文档流溢出、qclear 命中层点击）。
- `release.ps1 -Version 0.6.96 -Bump none -SkipInstall` 全 PASS（frontend / probe:win 223/0 / playlist / pet 24,675 KiB / MSI 101.92 MiB）；`user-install.ps1 -Msi …` 全部检查通过（安装 exe == MSI payload sha256 `C01731C8…`）。
- 真机验收（`.workbuddy/tmp/dup-verify/device_verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/dup/`：`result.json` + `01-desktop-settings-single.png` … `15-desktop-market-compact.png`）**22 / 22 PASS**：
  - A 启动时间轴主页、版本 `v0.6.96 windows-tauri`、`data-density=single`。
  - B 桌面单档令牌=现值（20/24/38、main 20、rail 38、无分栏）；桌面触控保持原小尺寸（settings seg 32 / switch 32 / help-x 26）；EPG `.arrow` 计算色 `rgb(165,176,190)`。
  - C 平板 1180×820：settings / source / memory / theme / subtitle / debug 六视图真实分栏（main 610 + inspector 347 + 中缝，横向溢出 0），debug 网格单列；7 宽视图保持满宽；全程无未捕获错误。
  - D 平板触控：settings seg 44 / switch 44 / help-x 44；market switch 44×26、qclear 命中层 44（视觉 20，另以点上半 12px 实测清空 `a`→空）；EPG qclear 命中层 44（视觉 18）；chrono seg 38 / phases 44；vod seg-btn 44；subtitle seg 44。
  - E 手机 390×844：settings seg 48 / switch 48、无分栏、4 页签；market switch 48×28。
  - F 密度：点「紧凑」→ `data-density=compact`、`--density-space-4=12px`、main paddingTop 12、field paddingTop 6、rail 行高 34、market 卡片 padding 16 / row-gap 12 / min-h 190；点回「单档」恢复 20px。

### 产物哈希（0.6.96 第十次同版本重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,868,736 B（101.92 MiB），SHA-256 `437428914E159F8D9C9F83EF8382ACC7B20810FFF07D6518DAB351651B893719`。
- 安装 `fluxhub.exe` 30,683,282 B，SHA-256 `C01731C881B18A67E48B2C1BC438360BFB521DD4A62B39F1D821236E952AC64F`。
- 安装 `fluxhub-pet.exe` 25,267,635 B，SHA-256 `3B238C8FC2A78E1329809F10F2796A75EE16A9E3C206C221A2136DA086B3B871`。
- 收尾：已清除 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 并结束旧实例后从桌面快捷方式重启（fluxhub pid 37128 + pet 17756，9222 无监听）。

### 未做/已知边界
- 本轮暂不改动：`WIDE_VIEWS` 平板分栏下点播/EPG/时间轴等宽视图的二级排版；密度只接主区/卡片/字段/左栏行高，未接 EPG 网格行高与播放列表行高（按需后续）。
- 长期待办不变：点播 P2 未启动；桌宠全屏避让；用户遥控器实键复测（焦点 FluxHub 出顶部胶囊 / 其他软件仍弹微软语音输入）。

## 十四、待办清账：桌宠全屏避让 / 密度补行高 / 宽视图平板二级排版 / 点播 P2 复核 / 语音键复测清单（同版本 0.6.96 十一次重建，2026-12-26 10:3x–10:5x）

### 触发
用户「全做」：清掉 §十三 尾列的全部待办与未做项（遥控器语音键实机复测、点播 P2、桌宠全屏避让、密度补 EPG/播放列表行高、宽视图平板二级排版）。

### 先核对：点播 P2 已落地（本轮零代码改动）
- 点播 P2（P2a 前置 / P2b vodhub 内核 + 壳侧 7 条 `source_vod_*` / P2c 点播页）已随 **0.6.94** 落地并真机 26/26（见 `docs/change-note-2026-12-25-0.6.94.md`、`design/windows/vod.md` v0.10–v0.12）。上轮总结里的「点播 P2 未启动」是沿用旧记录。
- 本轮只复跑门禁确认无回退：`vodhub_gate` **14/14**、`source_vod_commands_are_routed` **1/1**（windows-shell 357 filtered）。

### 本轮改动
1. **桌宠全屏避让（`pet-shell`，Rust）**
   - `Cargo.toml` 加 `Win32_UI_Shell` feature。
   - 判据双轨：`SHQueryUserNotificationState` 命中 `QUNS_BUSY(2)` / `QUNS_RUNNING_D3D_FULL_SCREEN(3)` / `QUNS_PRESENTATION_MODE(4)`；**兜底**前台窗口占满所在显示器（`GetForegroundWindow` + `GetWindowRect` + `MonitorFromWindow` + `GetMonitorInfoW`，排除 `IsZoomed` 最大化、`Progman/WorkerW/Shell_TrayWnd/Shell_SecondaryTrayWnd` 与自进程窗口）。
   - 新增 `AUTO_HIDDEN` 与 `apply_auto_hide`：只切窗口显隐、不写 `pet.json`、不动托盘勾选、不发 `sys.visibility`；约 **1.2s** 轮询（`spawn_fullscreen_watch`），启动瞬间先判再 show（不闪窗）；退出全屏按 `user_visible()` 恢复并重贴 `exstyle` 与命中区域。
   - 口径解耦：`user_visible()` 供托盘勾选/双击/设置页；`is_visible()` = `user_visible() && !auto_hidden()` 供 IPC 事件门禁（避让期间事件照旧丢弃、不补播）；全屏期间用户点「显示桌宠」只记偏好不弹窗，退出后自动恢复。
   - 单测 `fullscreen_avoid_only_for_busy_d3d_presentation`；`cargo test` **3/3**。
2. **密度补全 EPG 网格行高与播放列表行高**
   - `EpgGrid`：`ROW_H_COMPACT = 56`，`rowBase = density === 'compact' ? 56 : 62`，仍乘 `textScale`（虚拟化窗口 / `gridHeight` / 定位全由 `ROW_H` 推出，一处改全表对齐）。
   - `shell.css` 新增 `--density-list-row`（52 → 46）、`--density-list-detail`（66 → 58）；`PlaylistImport .row` / `.detail` 吃令牌；单档等于旧值；手机断点 `.row{min-height:56px}` 仍覆盖，触控不回退。
   - 设置页密度说明补「节目单网格行高 62 → 56、播放列表行高 52 → 46」。
3. **宽视图平板二级排版（实测后定点修）**
   - 先逐视图审计 7 宽视图 @1180×820 与 @1024×768：chrono（stacked 轨道+右栏上下叠）、reader（文本 + 目录/卡片折列）、flux（画布缩放）、epg（网格横滚）、playlist、vod 均自适配且无页面级横向溢出。
   - `MarketView` @1024 暴露两处真问题：卡片网格两列最小内容宽 ≈265×2+20，实际只有 498 → `.grid` 横向滚动条（溢出 51px）；排序下拉 `.v-select` 的 `padding-inline: 12px` 覆盖了 shell 的右侧 26px 箭头位，自绘箭头压住文字裁掉末字。
   - 修：`@media (max-width: 1079px)`（替换旧 980 断点）工具栏 `flex-wrap: wrap` + 卡片单列（1180 起仍两列）；`.v-select { padding: 0 26px 0 12px; }`。
4. **遥控器语音键实机复测（自动化部分 + 清单）**
   - 复跑 `remote_keys` 单测 **11/11**（本版未改 `remote_keys.rs` / `voice_osd.rs`）；前次真机注入 `voice-inject` 8/8、`voice-capsule` 15/15 记录保留。
   - 新建 `docs/voice-key-recheck-2026-12-26.md`：FluxHub 前台（不出微软面板 / 顶部胶囊 / 松手识别 / `boot.log` 的 `[remote-keys] voice_gesture mode= heldMs=` 判据）→ 其他软件前台（照旧弹微软输入、FluxHub 无胶囊）→ 切回再验；**物理遥控器按压仍待用户实手确认**。
5. **探针 +3（223 → 226）**：桌宠全屏避让源码/单测断言；密度行高令牌与说明断言；市场 ≤1079 单列 + 工具栏换行（且旧 980 断点移除）。

### 门禁与真机验收
- `npm run check` ✓（`tsc --noEmit` 0 错；bundle 755.53 kB / gzip 237.23 kB；仅既有 EpgGrid `role=region tabindex` a11y 提示）；`npm run probe:win` **226 passed / 0 failed**；`probe:playlist`、`probe:sync` ALL PASS；`vodhub_gate` 14/14；`source_vod_commands_are_routed` 1/1；`remote_keys` 11/11；`pet-shell cargo test` 3/3。
- 构建前无头 Chrome 预览核对：市场 @1024 单列 `gridOver=0`、工具栏换行、下拉 88px 完整；@1180 两列单行；EPG 行高单档 62 / 紧凑 56；`--density-list-row/detail` 52/66 → 46/58。
- `release.ps1 -Version 0.6.96 -Bump none -SkipInstall` 全 PASS（frontend / probe 226/0 / playlist / pet 24,708 KiB / MSI 101.93 MiB）；`user-install.ps1 -Msi …` 全 PASS（installed exe == payload `B4F53F91…`）。
- 真机验收（`.workbuddy/tmp/wide-verify/device_verify.py`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/wide/`：`result.json` + `01-desktop-1440-market.png` `02-desktop-1440-epg-compact.png` `03-tablet-1180-market.png` `04-tablet-1024-market.png`）**9 / 9 PASS**：
  - A 启动 `v0.6.96 windows-tauri`、`data-density=single`。
  - B 桌面 1440：EPG 频道行 62、`--density-list-row 52px / detail 66px`、市场两列 `sw==cw`、下拉 88；点「紧凑」→ EPG 行 56、令牌 46/58、说明含新文案；点回「单档」→ 62。
  - C 平板 1180：市场两列无溢出、下拉 88 完整；D 平板 1024：单列无溢出、工具栏换行（高 120）、下拉 88 完整；其余 6 宽视图 @1024 页面级横向溢出均 0。
  - E 桌宠全屏避让：真机起无边框全屏窗口 → `pet.log` 出现 `autoHide=true state=2 source=shell`，关闭后 `autoHide=false state=5 source=foreground`，`pet.json` 前后一致（`"visible":true`，用户偏好未改写）；另以 Win32 `EnumWindows/IsWindowVisible` 复核桌宠主窗 `FluxHubPet` **可见 → 全屏期间隐藏 → 退出后恢复可见**。
  - F 全程无未捕获错误 / 未处理拒绝。

### 产物哈希（0.6.96 第十一次同版本重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,881,024 B（101.93 MiB），SHA-256 `951550947DD8871A78A0B20C20DE082632BA8357367EA56C8607F78D4277591C`。
- 安装 `fluxhub.exe` 30,683,568 B，SHA-256 `B4F53F9103DF8E72F07BD73E7D5D6BBAABE27FCD11D0CB87F12259342084B96F`。
- 安装 `fluxhub-pet.exe` 25,301,344 B，SHA-256 `D1C954CCF536223687BE6F9F72AEE3306EBF0C8A58DA5FB2FC563E45EA72FE39`。
- 收尾：清除 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`、结束旧实例后从桌面快捷方式重启（fluxhub pid 41828 + pet 39396，9222 无监听）。

### 仍未做 / 待用户
- **遥控器语音键实键复测**：按 `docs/voice-key-recheck-2026-12-26.md` 三步按物理遥控器确认（自动化部分全绿）。
- 桌宠 P2 其余项（design/windows/desktop-pet.md §7 未勾）：`listening/busy` 态、气泡队列与去重、主窗口前台抑制、大小三档、多显示器恢复、设置页「桌宠」分区余项（size/position/passThrough/bubble/followApp）、`probe:pet` 契约探针。
- 点播：真实 Xtream 服务端差异（字段漂移/限流/压缩）仍需真实账号验证；P3 备选（轨道可见进度列）未启动。

## 十五、收尾：桌宠 P2 v0.7 / 全栈快捷键 · SVG 图标 · tooltip / 首帧空值修复（同版本 0.6.96 十二次重建，2026-12-26 10:5x–12:3x）

### 触发
用户「继续执行未完成」：§十四 尾列的桌宠 P2 与随后并行推进的全栈快捷键/图标/tooltip 已完成源码与构建（12:08 build-only，探针 228/0），但中断在安装、真机验收、文档与收尾前。本轮接续清账。

### 已落地内容（10:59–12:05 源码 + 本轮修复）
1. **桌宠 P2 完善（`pet-shell` + `src/pet/PetApp.svelte` + `windows-shell/src/pet_ipc.rs`，设计 v0.7）**
   - `listening` / `thinking` 由宿主 `voice_session_update` 接线；`busy` 态由宿主约 900ms 巡检三引擎 → `task.progress`（头顶进度环），全部结束回 `idle`。
   - 气泡队列与去重：1 当前 + 1 排队位（`queuedBubble`）；`critical` 抢占并把被顶掉的 transient 压回排队位（更近发生者优先）；同 `eventKey` 2s 合并；transient 2.2s / critical 4.2s 到期自动接上排队位；`bubble=false` 全部不出。
   - 主窗口前台抑制：`app.visibility` 只抑制 transient 气泡、`critical` 仍出；启动与 `sys.visibility` 唤回时发 `pet_request sync_state` 对齐隐藏期间丢失的边沿。
   - 大小三档 96 / 128 / 160（`pet.json size`，托盘 / 右键 / 设置页三入口同源）；多显示器恢复（设备名 + 归一化坐标，断屏回主屏右下角，「归位」清记忆）；设置页「桌宠」补 size / position / passThrough / bubble / followApp 分区。
   - 6 个系统级全局快捷键（`RegisterHotKey`，任意软件前台生效）：`Ctrl+Alt+H` 显隐、`M` 显示主界面、`L` 锁定位置、`V` 语音、`B` 气泡、`S` 大小循环；右键菜单右侧标键帽。
   - 启动问候 / 退出告别：可见且未静音时 650ms 后念启动问候；退出由 `request_exit` 先隐藏主窗 → `pet_ipc::farewell()` 写 `app.exit` 并留 3.0s 告别窗口 → `pet.quit`（隐藏/静音/离线不等）。桌宠改名「果果」。
   - 契约探针 `npm run probe:pet` **18 / 18**；`pet-shell cargo test` **4 / 4**。
2. **全栈快捷键 · 图标 · tooltip（前端）**
   - `src/lib/shortcuts.ts` 单一真值表：13 视图按左栏顺序 `Ctrl+1…9` 与 `Ctrl+Shift+1…4`（设置另有 `Ctrl+,`），`matchViewShortcut` 用 `event.code`（物理键位，中文输入法/Shift 下不漂）；全局键 `Ctrl+K` / `Ctrl+,` / `Ctrl+Shift+T` / `?` / `Esc`；`PET_SHORTCUTS` 与 `pet-shell` 同口径。
   - `ShortcutHelp.svelte` 快捷键面板（`?` 开关，三块内容同源：全局 / 当前视图 / 桌宠），接 `modalFocus`。
   - `UiIcon.svelte` 21 个内联 SVG 线性图标（24 网格 / 1.8 描边 / `currentColor`）替换导航、顶栏与视图中的字符图标，避免字体豆腐块。
   - `src/lib/a11y/tooltip.ts` + `shell.css`：body 下单例 `position:fixed` 共享浮层 `#fh-tip-layer`，`use:tip` 接左栏/顶栏/设置/EPG/播放器；悬停 320ms、键盘聚焦 0ms、越界翻面、键帽、非 `aria-label` 控件补 `aria-describedby`、触摸不弹、滚动/按下/Esc 收起。
3. **真机发现并修复首帧 TypeError（本轮）**
   - 现象：CDP 收集到 `TypeError: Cannot read properties of null (reading 'seq')`，栈指向 `App.svelte` 的 `$effect`；`chronoSearchRequest` 初值为 `null`，首帧直接读 `.seq`。
   - 修：`App.svelte` 改 `const seq = $chronoSearchRequest?.seq ?? 0;`；契约探针 +1 锁定（`probe:win` 228 → **229 / 0**）。

### 门禁与真机验收
- `npm run check` ✓；`probe:win` **229 / 0**；`probe:pet` **18 / 18**；`probe:playlist` / `probe:sync` ALL PASS；`windows-shell cargo test` **346 / 0**（含 `remote_keys` **11 / 11**）；`pet-shell cargo test` **4 / 4**。
- `release.ps1 -Version 0.6.96 -Bump none -SkipInstall` 全 PASS；`user-install.ps1 -Msi …` 全 PASS（installed exe == MSI payload sha256 `027976A6…`）。
- 主窗真机（`.workbuddy/tmp/final-verify/main_verify.mjs`，证据 `docs/ui-audit-0.6.41/verify-0.6.96/final/result-main.json` + `01-tooltip-nav.png` `02-shortcut-help.png` `03-keys-settings.png`）**9 / 9 PASS**：13 视图导航 + 17+ 内联 SVG；左栏 tooltip `fixed`/body 下/右侧/键帽 `Ctrl+1`/视口内，移开即收；快捷键面板 3 块 / 20 键帽含桌宠 6 键、Esc 关；真键 `Ctrl+2`→播放列表、`Ctrl+Shift+2`→主题、`Ctrl+,`→设置、`Ctrl+Shift+T` 循环主题、`?` 开面板；**0 未捕获异常**（另有 22 条 WebView2 CDP 下 Tauri `ipc.localhost` 的既有 CSP 日志，不影响功能）。
- 桌宠真机（`.workbuddy/tmp/final-verify/pet_verify.py`，证据 `final/result-pet.json` + `10-pet-listening.png` … `14-pet-final.png`）**9 / 9 PASS**：启动问候 + 6 键注册；listening/thinking/busy 与进度环；主窗前台抑制 transient、队列 + `critical` 抢占、4.2s 后被顶 transient 自动接上；`Ctrl+Alt+S` 三档循环写 `pet.json`；`Ctrl+Alt+H` 任意前台显隐且窗口同步；`B/V/L` 开关复原；`Ctrl+Alt+M` 显示主界面。另核对设置页 `#grp-pet` 分区齐全；退出告别 `page voice end tag=app.exit` + `boot.log` `farewell grace ms=3000` + `quit from host`。

### 产物哈希（0.6.96 第十二次同版本重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,905,600 B（101.95 MiB），SHA-256 `59AB2BCF75A66C1CA1E523676787B0504F429D46AA56E184BE6C8A90CA958822`。
- 安装 `fluxhub.exe` 30,799,585 B，SHA-256 `027976A60AD9B6C182B4C95A3CB9217CE4FBF67F0302F82579334CF4B8A8634A`。
- 安装 `fluxhub-pet.exe` 25,356,706 B，SHA-256 `2AD68FE48E641CADF7CC7241B555EFFBC78903F62675852C24B74C597D7F4FB4`。

### 仍未做 / 待用户
- **遥控器语音键实键复测**：自动化复刻序列已按清单三步跑通 **13 / 13 PASS**（2026-12-26 12:41，`SendInput` 驱动风格 Win+H 长按 1s，证据 `docs/ui-audit-0.6.41/verify-0.6.96/voice-recheck/`：Step1/3 `voice_gesture mode=hold heldMs≈1000` + `voice_start` + 顶部胶囊可见 + 无微软浮窗；Step2 无拦截 + 微软语音输入浮窗出现）；**物理遥控器实手按压**仍待用户按 `docs/voice-key-recheck-2026-12-26.md` 三步确认（自动化 `remote_keys` 11/11、此前注入真机 8/8 与胶囊 15/15 均绿）。
- 点播真实 Xtream 服务端差异：静态 12 项差异矩阵 + 只读体检脚本已就绪（`docs/vod-xtream-server-diff-2026-12-26.md`、`scripts/xtream-server-probe.py`，本地 mock 9/9 自测通过）；**6 项高风险已按报告 §六改源码并补单测（见 §十六）**；真实账号实测仍待用户提供；P3（桌宠更多皮肤 / 漫步、轨道可见进度列）未启动。

## 十六、点播 Xtream 6 项高风险服务端差异修复 + 差异矩阵 Excel（2026-12-26 下午，同版本 0.6.96 源码，未重建安装包）

### 触发与前置
- 用户「先按这 6 项高风险差异改代码」「把这份差异矩阵导出成 Excel」。依据 `docs/vod-xtream-server-diff-2026-12-26.md`（12 项差异矩阵，本地无真实账号）。
- 同时产出 `docs/vod-xtream-server-diff-2026-12-26.xlsx`（单 sheet「差异矩阵」12 行 × 6 列：冻结表头 / 筛选 / 分级条件格式与下拉验证 / 长文本换行列宽；引擎构建含 AIGC 标识）。

### 6 项修复（`s4_sources.rs` + `net_transport.rs`）
1. **剧集直链扩展名**：`resolve_series` 每集读 `container_extension`（`clean_ext`：去 `.`/小写/限 ASCII），`series_url_with_ext` 拼链，缺省回落 `series_ext`；`vod_url` 同步清洗扩展名。
2. **`get_series` 体量**：`XTREAM_SERIES_MAX_BYTES` **8 MiB → 48 MiB**（真实源 3.6 万部 ≈ 39.35 MB）；新增 `VODHUB_MAX_TEXT = 56 MiB`，`WinHttpTransport::new` clamp 上限与 `vodhub_transport` / 探活 worker 改用它（其它爬取入口仍 `CRAWL_MAX_TEXT = 16 MiB`）；超限仍 `E_SOURCE_PARSE` 不静默截断。
3. **`episodes` 形态**：兼容季号 map（`"0"` 季保留第 0 季、非数字季键用集内 `season` 兜底）、索引式季数组、单集对象数组；缺失/`null`/`[]`/`{}` → `NotFound`（不再报 `no episodes map`）；非数字 `episode_num` 用数组顺序兜底；`parse_meta.episode_count` 同步支持数组。
4. **`direct_source`**：`public_direct_source` 仅接受公网 `http(s)` 直链（拒本机/私网/保留地址、非 http、含空白）；直播/电影条目与剧集单集优先采用，否则回退自拼模板。
5. **鉴权类型与状态码**：`check_auth` 兼容整数 `0`/字符串 `"0"`/`"false"`/布尔 `false`；HTTP **401/403 → `SourceError::Auth`**。
6. **429 / 5xx**：429 明确限流文案「请稍后重试」且不重试；5xx 350ms 重试 1 次，仍失败报「已重试 1 次」；其它 4xx 保持 `HTTP N`。
7. **凭据 URL 编码（#9，追加）**：新增 `pct_encode`（RFC 3986，unreserved 保留、其余按 UTF-8 大写 `%XX`），`api()` 的 `username/password` query 与 `live_url` / `vod_url` / `series_url_with_ext` 路径段统一编码；`& # + % / 空格 @ ?` 与中文账号不再截断参数或错位路径。体检脚本凭据风险降为 `low / CREDENTIAL_SPECIAL_CHARS`（仅提示个别面板不解码路径段 `%XX` 的残余风险）。

### 门禁
- `cargo test --offline --no-default-features --test s4_gate xtream`：**17 passed / 0 failed**（原 10 + 新增 7：字符串 auth/401/403、429 文案与不重试、5xx 重试 1 次成败两路、episodes 真实形态、索引季数组、direct_source 公网/私网、超限 48 MiB、凭据 percent-encode）。
- `s4_gate` 全量：29 passed / 7 failed（7 个 TVBox 用例为 Windows 上 quickjs unix-only 既有平台失败，非本轮引入）；`vodhub_gate` **14 / 14**。
- `windows-shell cargo test`：**346 passed**（344 一次过 + `translate_online` 2 个既有偶发重跑单过）；`npm run check` ✓；`probe:win` **229 / 0**。
- `scripts/xtream-server-probe.py` 阈值与风险口径同步（48/56 MiB、鉴权/状态码/episodes/direct_source、凭据特殊字符降为 `low`）；改完复跑体检：常规 mock **9/9 端点 200、0 风险**；特殊字符凭据 mock（`u&x=1` / `p@ss w/rd+#%&中文`）**9/9 端点 200、`auth` 返回 `Active`**，仅 1 条 `low / CREDENTIAL_SPECIAL_CHARS` 提示（证据 `.workbuddy/tmp/xtream-probe/mock-selfcheck.json`、`mock-selfcheck-special-cred.json`）。
- 未重建 MSI（源码级改动，等后续发版一起打包）。

### 仍未做
- 真实账号实测（待用户提供 base_url + 账号）；#7 压缩协商、#8 直播格式白名单、#10 BOM/`"N/A"`、`Retry-After` 读取；凭据编码后个别面板若不解码路径段 `%XX`，需真账号实测确认。

## 十七、直播格式白名单 + BOM/`"N/A"` + gzip 协商 + 0.6.96 第 13 次同版本重建（2026-12-26 13:1x）

### 背景与拍板
- 用户「把直播那几项也一起补上」「真服体检跑不了先出上线清单」「最终你定」→ 实际无真实 Xtream 账号，体检只能跑本地 mock；由执行方拍板：① 直播扩展名 **ts 优先 → m3u8 → 配置 live_ext**；② `Retry-After` 本轮不动 `HttpResponse` 契约、不做；③ br/zstd 解码器不引依赖、只做 gzip 协商 + zstd 魔数明确报错。
- 执行顺序：补源码 → 门禁 → 体检脚本与 mock 自检 → 重建安装包并真机核对。

### 改动
- **#8 直播格式白名单**（`s4_sources.rs`）：`account_info_url()` / `parse_allowed_formats()` / `choose_live_ext()` / `ensure_account_info()`；首次直播列表前拉一次 `player_api.php`（无 action）读 `user_info.allowed_output_formats`（数组或单字符串，只认 `ts`/`m3u8`）；`ts` 优先、其次 `m3u8`、空数组/缺字段/仅未知格式回退 `config.live_ext`；每源只尝试 1 次，失败/auth=0/非 JSON 静默回退不阻断列表；`live_url()` 改用解析结果；公网 `direct_source` 仍最优先。
- **#10 BOM / `"N/A"`**（`s4_sources.rs`）：`parse_json_body()` 剥离 UTF-8 BOM 与前导空白（去后为空 → `Parse("empty body")`）；`is_placeholder`/`jopt` 把 `"N/A"`（大小写与空白不敏感）当缺失，`jstr` 不动。
- **#7 压缩协商（轻量）**（`net_transport.rs`）：`WinHttpTransport::fetch` 默认补 `Accept-Encoding: gzip`（调用方自带不覆盖）；`decode_text_bytes()` 抽离解码：gzip 魔数解压（上限守卫）、zstd 魔数 `28 B5 2F FD` 明确报「暂不支持 zstd/br」、其余原样。
- **体检脚本**（`scripts/xtream-server-probe.py`）：请求头加 `Accept-Encoding: gzip`；`ALLOWED_FORMATS` 拆 `LIVE_M3U8_ONLY(low)` / `ALLOWED_FORMATS_EMPTY(low)` / `ALLOWED_FORMATS(high)`；`UTF8_BOM` → `low`；`COMPRESSED_UNSUPPORTED` → `medium`。

### 门禁
- `cargo test --offline --no-default-features --test s4_gate xtream`：**20 / 20**（原 17 + 新增 3：`xtream_live_ext_follows_allowed_output_formats`、`xtream_allowed_formats_failure_falls_back_and_account_info_is_cached`、`xtream_tolerates_utf8_bom_and_n_a_placeholders`）；同步把缓存计数用例口径改为「6 + 账号信息 1」。
- `s4_gate` 全量 **32 passed / 7 failed**（既有 Windows quickjs TVBox 平台失败）；`vodhub_gate` **14 / 14**；`windows-shell cargo test` **347 passed + 1 既有偶发**（`fluxdown::real_hls_download_with_local_ffmpeg_completes` 单跑过，新增 `decode_text_bytes_handles_gzip_rejects_zstd_and_passes_plain` 通过）；`npm run check` ✓、`probe:win` **229 / 0**、`probe:pet` **18 / 18**。
- 体检 mock 自检 6 组（全 9/9 端点 200）：常规 0 风险；特殊字符凭据 `low/CREDENTIAL_SPECIAL_CHARS`；`allowed=["m3u8"]` `low/LIVE_M3U8_ONLY`；`allowed=[]` `low/ALLOWED_FORMATS_EMPTY`；`allowed=["rtmp"]` `high/ALLOWED_FORMATS`；BOM auth `low/UTF8_BOM`。证据 `.workbuddy/tmp/xtream-probe/mock-selfcheck*.json`。
- 文档：差异报告 §八；上线清单 `docs/xtream-golive-checklist-2026-12-26.md`（按最终状态更新）。

### 0.6.96 第 13 次同版本重建（`-Bump none -SkipInstall`）
- `release.ps1`：frontend ✓ / probe:win 229-0 ✓ / playlist ✓ / pet build ✓ / MSI 101.94 MiB ✓ / failed 0，报告 at `2026-12-26T13:17:40+08:00`。
- 产物：MSI `B89D63763D7C6D77834A785190E85DCDA34B25941731821BDF7E3F7AFC8E421F`；exe `E62871E23A8A45D29C16C5AE0D6BD7781E35C02518E58D84F5FDCE13D5D34344`；pet `00194F4DC7C4301E6B2FDE4DC3D7FB42110A66F892BF679D1D8EAA14DA6BEEC8`。
- 安装：`user-install.ps1` 全 PASS（0.6.96）；桌面快捷方式启动 fluxhub PID 39328 + pet PID 41148，`setup ready` + 桌宠 `app.launch` 问候完成；`9222` 无监听、`HKCU\Environment` 无调试变量。

### 仍余
- 真实 Xtream 账号实测（拿到后先跑 `scripts/xtream-server-probe.py`）；br/zstd 解码器；`Retry-After` 头读取；#10 之外的低风险项已免疫。
## 十八、桌宠 P3 第一批：皮肤换色 + 桌面漫步 + 0.6.96 第 14 次同版本重建（2026-12-26 13:3x–13:5x）

### 触发与范围
- 用户「继续」：上一轮（§十七）Xtream 已上线终态，余下可做项为桌宠 P3。本轮落 **皮肤换色（四套配色）** 与 **桌面漫步（默认关）** 两项；「按住说话直接与桌宠对话」与配件留待后续，不做养成数值。

### 改动
- `pet-shell/src/main.rs`：`PetSkin`（classic/peach/grape/ocean，未知回落 classic）+ `apply_skin` / `pet_set_skin`（写 pet.json `skin` + 广播 `sys.skin`）；`apply_walk` / `pet_set_walk` + `spawn_walk` 线程（每 40 ms 2 px ≈ 50 px/s 水平挪窗、y 不动；`walk_step` 纯函数按当前显示器工作区 `GetMonitorInfoW.rcWork` 夹边折返；隐藏 / 全屏避让 / 锁定穿透 / 按住左键拖动自动暂停，停下与每 5 s 把落点按拖拽同格式 `x/y + monitor/fx/fy` 写回 `pet.json`）；`HOTKEY_WALK` `Ctrl+Alt+W`（第 7 个 `RegisterHotKey`）；托盘勾选「桌面漫步」（`TRAY_WALK`）；`apply_host_config` 接 `skin`/`walk`；`pet.json` 默认 `skin: classic`、`walk: false`；单测 **5 / 5**（新增 `skins_and_walk_step_contract`）。
- `pet-shell/permissions/pet.toml`：`pet_set_skin`、`pet_set_walk` 入白名单（15 条 = `#[tauri::command]` 全集）。
- `src/pet/PetApp.svelte`：`.stage[data-skin]` 四套 CSS 变量色板（`--skin-0..3 / -l0/-l1 / -f0/-f1 / -line / -rim`），SVG 渐变停靠点改类名 `.g0..3 / .l0 .l1 / .f0 .f1` 取色、描边改 `var(--skin-line)`；`sys.skin` 换肤 + `petLog('skin applied …')`；`sys.walk` 驱动 `walking` / `dir-left`（`.rig` 以身体中线镜像转身）+ `waddle` 摇摆步态 + `petLog('walk visual walking=… dir=…')`；右键菜单加「皮肤：…（点击切换）」「桌面漫步：开/关 `Ctrl+Alt+W`」——菜单变 10 行后收紧行距并把锚点下移到 `4px + pet-h × 0.14`（不越出 300×340 窗口），菜单自身接住右键并关闭（不再漏到桌面/WebView 默认菜单）；`prefers-reduced-motion` 关摇摆与转身过渡。
- `windows-shell/src/pet_ipc.rs`：`settings()` 增 `skin`/`walk`，`set_settings` 接 `skin`/`walk` 并热同步 `pet.config`；`normalize_skin` + 单测断言（`pet_ipc` **3 / 3**）。
- `src/lib/components/SettingsView.svelte`：「桌宠皮肤」四分段（经典 / 蜜桃 / 葡萄 / 海蓝）、「桌面漫步」开关（默认关）与说明；「显示桌宠」说明补 `Ctrl+Alt+W`。
- `scripts/probe-pet.mjs`：热键 / 事件 / 默认值 / 设置页断言更新，新增 2 条（P3 skin、P3 walk）→ **20 / 0**。
- `design/windows/desktop-pet.md`：v0.8（§4 漫步规则、§5 皮肤换色、§8 P3 已落两项、§9 验收 18/19）。

### 门禁
- `npm run check` ✓（780.14 kB / gzip 245.13）；`probe:win` **229 / 0**；`probe:pet` **20 / 0**；`pet-shell cargo test` **5 / 5**；`windows-shell cargo test pet_ipc` **3 / 3**。
- 构建：`release.ps1 -Version 0.6.96 -Bump none -SkipInstall` → 报告 at `2026-12-26T13:44:27+08:00`、MSI 101.97 MiB、failed 0；`user-install.ps1` 全 PASS（0.6.96）。
- 真机 `.workbuddy/tmp/petp3/verify.mjs` **14 / 14 PASS**（证据 `docs/ui-audit-0.6.41/verify-0.6.96/pet-p3/`：`result.json` + 11 张 png）：
  - 皮肤：设置页四选一点击 → `pet.json skin` + 桌宠页 `page skin applied <id>` + 身体中心采样色相（经典 `[90,183,177]` / 蜜桃 `[203,154,145]` / 葡萄 `[158,143,209]` / 海蓝 `[146,205,248]`，截图 `02–05`）；
  - 右键菜单：身体中心真实右键弹出（像素差 78.16，`06-pet-menu.png` 十项含皮肤 / 漫步 + `Ctrl+Alt+W`），再右键菜单自身接住收回（diff 0.34）；
  - 漫步：默认关静止；设置页开 → 3 s 窗口 x `1489→1285`（≈50 px/s）、y 不变、页日志 `walk visual walking=1 dir=-1`（`07/08` 截图）；锁定位置暂停并记 `walk stop`、解锁恢复；关 → 停稳且 `pet.json x` 与落点一致；`Ctrl+Alt+W` 开 / 关走同一路径（`source=hotkey`）；
  - 收尾：归位清多屏记忆、`skin=classic / walk=false / passThrough=false`、主窗 0 未捕获异常。
- 验收备注：期间屏幕右下出现输入法候选浮层（环境侧并发输入），一度遮挡抓图与右键；脚本改为先按 Esc 收浮层 + 色相采样重试 + 右键收回阈值收紧后一次全绿。桌宠页无独立 CDP（与主窗共用 9222），页面侧以 `pet.log` 页面日志 + 抓图采样为证。
- 产物（第 14 次同版本重建，终版）：
  - MSI `FluxHub_0.6.96_x64_en-US.msi` 106,926,080 B（101.97 MiB），SHA-256 `BFD6BD2D8D71D40C649917003911D74C01FD98B751B0E2A9C76A5001459D1AD5`
  - 安装 `fluxhub.exe` 30,778,120 B，SHA-256 `FD55A7CF36A8E8C26081A326D57BE31722EE18BA054D27F5A612EADC4D131E9E`
  - 安装 `fluxhub-pet.exe` 25,468,292 B，SHA-256 `0F725512F2DD33967843F481D468734BA1FA1848B56D52F82BF1E4237FF5A1D8`
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` + 广播环境变更，结束调试实例后从桌面快捷方式正常重启（fluxhub PID 40392 + pet PID 49452，`hotkey registered count=7`、`app.launch` 问候完整、`9222` 无监听、`pet.json` 默认 classic / false / 默认位）。

### 仍余
- 桌宠 P3 余项：按住说话直接与桌宠对话（复用 ASR 链路）、配件；真实 Xtream 账号实测；物理遥控器实键复测；br/zstd 与 `Retry-After` 仍随上线清单带走。

## 十九、桌宠 P3 第二批：配饰（蝴蝶结 / 小皇冠 / 围巾 / 小披风）+ 0.6.96 第 15 次同版本重建（2026-12-26 14:0x）

### 触发与范围
- 用户「继续设计和优化」；第 14 次重建已落 P3 第一批（皮肤换色 + 桌面漫步），P3 里可自主落地的余项为**配饰**（「按住说话直接与桌宠对话」要动 ASR 链路，未做）。
- 落地 `pet.json accessory` = `none`（默认）/ `bow` / `crown` / `scarf` / `cape`：只戴装饰、不改配色与表情，四套皮肤通用。

### 改动
- `pet-shell/src/main.rs`：`enum PetAccessory`（None/Bow/Crown/Scarf/Cape + `parse`/`as_str`，未知回落 `none`）；`default_config` 增 `"accessory": "none"`；`apply_accessory(app, raw, source)` 写 `pet.json` + 广播 `sys.accessory{accessory}` + 日志 `accessory=<id> source=<menu|host>`；`pet_set_accessory` 命令（来源 `menu`）；`apply_host_config` 接 `data["accessory"]`（来源 `host`）；`invoke_handler` 注册；单测 `accessories_contract` + `default_config` 断言。
- `pet-shell/permissions/pet.toml`：`pet_set_accessory` 入白名单（16 条 = `#[tauri::command]` 全集）。
- `src/pet/PetApp.svelte`：`type PetAccessory` / `ACCESSORY_ORDER` / `ACC_LABEL` / `normalizeAccessory` / `menuAccessory()` 轮换并 `invoke('pet_set_accessory')`；`case 'sys.accessory'` → `petLog('accessory applied <id>')`；`pet_init` 读 `config.accessory`；右键菜单在皮肤行后插「配饰：<当前>（点击切换）」（共 11 行，菜单收紧 `.menu` padding 5 / gap 1、按钮 line-height 1.25 / padding 5px 8px，实测 11 行逻辑中心 y=32.8 + 26.0·(i-1)，仍在 300×340 舞台内）；四件配饰为固定配色 SVG（`bowGrad` / `crownGrad` / `capeGrad` 渐变 + `scarfClip` / `scarfTailClip` 裁剪，`{#snippet capeSide()}` 单侧 + 镜像；动效 `accSway / tailSway / capeWave`，`.pet.walking` 下加快 `capeFlutter`，`prefers-reduced-motion` 全关）。
- `windows-shell/src/pet_ipc.rs`：`normalize_accessory`；`settings()` 增 `accessory`；`set_settings` 白名单 + 校验；单测补白名单断言。
- `src/lib/components/SettingsView.svelte`：`PET_ACCESSORIES` 五段（无 / 蝴蝶结 / 小皇冠 / 围巾 / 小披风）、`petAccessory` 状态、`PetView.accessory`、`applyPetView`、`data-key="pet.accessory"` 分段（`aria-labelledby="lbl-pet-accessory"` + `#pet-accessory-note`）。
- `scripts/probe-pet.mjs`：事件白名单加 `sys.accessory`、`default_config` / 权限 / 设置页断言、新增 `P3 accessory` 检查 → **21 条**。
- `design/windows/desktop-pet.md`：随 §二十 一并升 v0.10（含 v0.9 配饰小节）。

### 门禁与构建
- `npm run check` ✓（781.32 kB / gzip 245.43）；`probe:pet` **21 / 0**；`probe:win` **229 / 0**；`pet-shell cargo test` **6 / 6**；`windows-shell cargo test pet_ipc` **3 / 3**。
- `release.ps1 -Version 0.6.96 -Bump none -SkipInstall` → 报告 `2026-12-26T14:05:14+08:00`：pet 页 79 KiB、`fluxhub-pet.exe` 24,863 KiB、MSI 101.96 MiB、failed 0；`user-install.ps1` 全 PASS（0.6.96）。
- 真机：第 15 次重建期间桌面被占用（另有用例在跑单测、宠物被拖到 1545,549 后从菜单退出），前 6 项（设置页字段 + 基线 + 四件配饰特征色差分）通过但两次全量脚本均未跑完；**配饰真机验收并入 §二十 的 `verify16.mjs` 一次性 14/14 通过并落盘**。

### 产物哈希（0.6.96 第 15 次同版本重建，已被第 16 次覆盖）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,917,888 B（101.96 MiB），SHA-256 `B5AC405C00950914D86AD5FCBDA69822CF0F67FB95C3BBF9EABE80734270F179`
- 安装 `fluxhub.exe` 30,777,122 B，SHA-256 `22A64F590AF7465BBC49418478833930494A18949C91955738B0194DCF0327EA`
- 安装 `fluxhub-pet.exe` 25,459,802 B，SHA-256 `7147F5137BAB9E9932A1C1362FC8F5197EEB04B5113251B36A3102A00F19CB5A`

## 二十、果果形象打磨（小手套）+ 语音音色两档（柔和默认 / 儿童）+ 0.6.96 第 16 次同版本重建（2026-12-26 14:2x–14:4x）

### 触发与范围
- 用户：「果果形象再优化，手啊其他什么。。。。声音柔和点，语音加一个儿童」。
- 三件事：① 形象——手（原为两个圆球）改「小手套」并补脚 / 天线细节与手部动效；② 语音默认改柔和（低基频、慢语速、略收音量、去笑声短尾）；③ 设置页语音新增音色分段「柔和 / 儿童」（儿童 = 既有 v0.7 童声）。

### 改动
- `src/pet/PetApp.svelte`（形象）：
  - `{#snippet handSide(cls)}` 单侧左手 + 右侧 `<g transform="translate(160 0) scale(-1 1)">` 镜像：手臂胶囊 `hand-arm`（`rotate(-24)` 无描边、径向渐变融进身体）+ 上侧小拇指 `hand-thumb` + 圆手掌 `hand-palm`（`--skin-line` 1.2 描边）+ 两指缝弧 `hand-crease` + 斜向高光 `arm-shine`；图层从天线前移到**身体高光 / 腮红之后、配饰之前**（手臂压在身体上，披风 / 围巾仍盖在手臂之上、露出手掌外缘）。
  - 小脚 `rx=12.4 / ry=7.2` + 脚背高光 `foot-shine`；天线灯下加底座 `antenna-base`。
  - 动效：待机 `handBob 3.4s`（`.hand-r` 延迟 -1.7s 差半拍）、走路 `.pet.walking .hand` → `handSwing 0.44s`（右手 -0.22s 反相）、开心 `.state-happy .hand` → `handCheer 0.55s ×2` 举手；`prefers-reduced-motion` 列表加 `.hand / .pet.walking .hand / .state-happy .hand`。
- `src/pet/PetApp.svelte`（音色）：`type VoiceTone = 'soft' | 'child'` + `normalizeVoiceTone`；`VOICE_STYLES` 单表改为 `VOICE_TONES: Record<VoiceTone, Record<string, VoiceStyle>>`（`soft` 默认：`intent.due 0.98/1.16/0.9`「到时间啦，一起去看看吧～」、`task.done 1.04/1.22/0.9`「辛苦啦，真棒呀～」、`playback.failed 0.94/1.08/0.88`「别着急，再试一次就好啦～」、`live.error 0.94/1.08/0.88`「线路有点不稳，稍后再试试吧～」、`app.launch 0.98/1.18/0.9`「今天也请多关照呀～」、`app.exit 1.16/1.12/0.9`；`child` = v0.7 童声原参数原短尾）+ `VOICE_FALLBACK`；`voiceTone` state（默认 `soft`）；`speakAloud` 取 `VOICE_TONES[voiceTone][tag] ?? VOICE_FALLBACK[voiceTone]`；`voice start` 日志末尾加 `tone=${voiceTone}`；`case 'sys.voiceTone'` → `petLog('voice tone applied <tone>')`；`pet_init` 读 `config.voiceTone`。
- `pet-shell/src/main.rs`：`enum PetVoiceTone { Soft, Child }`（`parse`/`as_str`，未知回落 `soft`）；`default_config` 增 `"voiceTone": "soft"`；`apply_voice_tone(app, raw, source)` 写 `pet.json` + 广播 `sys.voiceTone{tone}` + 日志 `voiceTone=<soft|child> source=<host|page>`；`pet_set_voice_tone` 命令（来源 `page`，为页面直调预留）；`apply_host_config` 接 `data["voiceTone"]`；`invoke_handler` 注册；单测 `voice_tones_contract` + `default_config` 断言。
- `pet-shell/permissions/pet.toml`：`pet_set_voice_tone` 入白名单（**17 条** = `#[tauri::command]` 全集）。
- `windows-shell/src/pet_ipc.rs`：`normalize_voice_tone`（`child` / 其余 `soft`）；`settings()` 增 `voiceTone`；`set_settings` 白名单 + 校验；单测补断言。
- `src/lib/components/SettingsView.svelte`：`PET_VOICE_TONES`（柔和 / 儿童）、`petVoiceTone` 状态、`PetView.voiceTone`、`applyPetView`、在「语音提示」开关后新增 `data-key="pet.voiceTone"` 分段（`aria-labelledby="lbl-pet-voicetone"` + `#pet-voicetone-note`，`setPetField({ voiceTone })`）。
- `scripts/probe-pet.mjs`：启动问候 / 退出告别断言改查两档预设、事件白名单加 `sys.voiceTone`（21 分支）、`default_config` 九键；新增 `v0.10 voiceTone` 与 `v0.10 look` 两条 → **23 条**。`scripts/probe-windows-contract.mjs`：`VOICE_STYLES` 断言同步为 `VOICE_TONES` 两档 + `tone=` 日志（保持 **229 / 0**）。
- `design/windows/desktop-pet.md`：升 v0.10（v0.9 / v0.10 版本行、§3 `sys.skin/accessory/walk/voiceTone`、§5 形象打磨 + 两档语气 + 配饰 + 音色、§8 P3 已落三项 + 23 条、§9 验收 20 / 21）。

### 门禁
- `npm run check` ✓（782.33 kB / gzip 245.83）；`probe:pet` **23 / 0**；`probe:win` **229 / 0**；`probe:sync` / `probe:playlist` ALL PASS；`pet-shell cargo test` **7 / 7**（新增 `voice_tones_contract`）；`windows-shell cargo test pet_ipc` **3 / 3**。
- 离线目检（`preview.py` 无头 Edge 渲染 17 张）：小手套在四皮肤 / 四配饰 / 走路 / 开心 / 委屈 / 聆听各态下无遮挡错位；披风下露出手掌外缘、皇冠 / 蝴蝶结不挡手；证据 `verify-0.6.96/pet-p5/look-*.png`。

### 0.6.96 第 16 次同版本重建（`release.ps1 -Version 0.6.96 -Bump none -SkipInstall`）
- 报告 `2026-12-26T14:38:25+08:00`：frontend ✓、probe:win 229/0、probe:playlist ALL PASS、pet 页 82 KiB、`fluxhub-pet.exe` 24,897 KiB、MSI 101.99 MiB、failed 0；`user-install.ps1` 全 PASS（EXIT=0，0.6.96）。

### 真机验收（安装版，`.workbuddy/tmp/petp5/verify16.mjs`）**14 / 14 PASS**
证据 `docs/ui-audit-0.6.41/verify-0.6.96/pet-p5/`（`result.json`、`verify16.log`、主窗 `20-settings-pet-tone-accessory.png`、桌宠抓图 `01b…10`、`look-*.png` 6 张）：
1. 设置页：桌宠配饰五项分段（无 / 蝴蝶结 / 小皇冠 / 围巾 / 小披风），归零后选中「无」；皮肤四项不变（`note=true`）。
2. 设置页：桌宠音色两段分段（柔和 / 儿童），默认「柔和」，`data-key=pet.voiceTone`，说明含 `voiceTone`。
3. 启动问候用默认柔声：本次启动 `page voice start tag=app.launch` 带 `tone=soft rate=0.98 pitch=1.18`。
4. 基线：`pet.json accessory=none`，同状态两次抓图特征色差分全 0（`{bow:0,crown:0,scarf:0,cape:0}`）。
5. 四件配饰（设置页点选 → `pet.json` + `accessory=<id> source=host` + `page accessory applied <id>` + 相对基线差分特征色，其余配饰 ≤ max(25, 15%)）：
   - 蝴蝶结 bow 431（diff 1.15）；小皇冠 crown 343 / bow 41（diff 0.81）；围巾 scarf 385（diff 1.4）；小披风 cape 1484 / bow 49 / scarf 8（diff 4.04）。
6. 右键菜单：身体中心真实右键 → 11 行弹出（相对菜单前 diff 59）；左键点第 8 行「配饰」（逻辑 y=215）→ `accessory=bow source=menu` + `page accessory applied bow`，菜单收起、抓图 bow 439（一次即中）。
7. 音色切「儿童」：`pet.json voiceTone=child` + `voiceTone=child source=host` + `page voice tone applied child`。
8. 重启保持（配饰）：选「围巾」重启 → `pet.json accessory=scarf`，启动即戴围巾（启动图与摘掉后差分 scarf 403 / bow 0 / crown 0 / cape 0）。
9. 重启保持（音色）：重启后 `voiceTone=child`，启动问候 `voice start tag=app.launch` 带 `tone=child rate=1.06 pitch=1.58`。
10. 收尾：音色切回柔和（`voiceTone=soft source=host` + `voice tone applied soft`）、配饰无、皮肤经典、漫步关、主窗 0 未捕获异常。
- 源码层 21…23：`pet.log` 真实链路样例：`voice start tag=app.launch chars=21 rate=1.06 pitch=1.58 tone=child` → `voice tail … rate=1.02 pitch=1.66` → `voice end`；柔声：`rate=0.98 pitch=1.18 tone=soft` → `tail chars=9`（短尾「今天也请多关照呀～」9 字）→ `end`。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` + 广播环境变更；结束调试实例后从桌面快捷方式正常重启（`fluxhub` PID 35488 + `fluxhub-pet` PID 45728；9222 监听 0；`hotkey registered count=7`；`pet.json`：`voiceTone=soft / accessory=none / skin=classic / walk=false`）。

### 产物哈希（0.6.96 第 16 次同版本重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,942,464 B（101.99 MiB），SHA-256 `D66BEC8E2977275D1CA21E88BF0860C179525EABC61E4034566C8E83D8703741`
- 安装 `fluxhub.exe` 30,850,723 B，SHA-256 `A6508C17C91C2C56CF8ADCA43F1B2D989A640D527B84DDCBF36BDD2AB46CFB1C`
- 安装 `fluxhub-pet.exe` 25,494,155 B，SHA-256 `C879A69C93B2183A3F90F8D013D5F8E1C60040692F47248C5D8D77001F6ACE78`

### 仍余
- 桌宠 P3「按住说话直接与桌宠对话」（复用 ASR 链路）；配饰 / 音色最终听感与观感请用户实机主观确认（柔声是否够柔、儿童音是否合适）。
- 真实 Xtream 账号实测；物理遥控器实键复测（`docs/voice-key-recheck-2026-12-26.md`）；br/zstd 解码与 `Retry-After` 随上线清单带走。

## 二十一、桌宠 P3 收官：按住果果说话、对话气泡与语音作答（v0.11）+ 0.6.96 第 17 次同版本重建（2026-12-26 14:5x–15:1x）

### 触发与范围
- 用户：「桌宠 P3」。P3 清单最后一项「按住说话直接与桌宠对话」落地，桌宠 P3 全部收官（皮肤 / 漫步 / 配饰 / 音色 / 按住说话）。
- 交互：按住果果本体 ≥600ms 起录（短按 280ms 仍切主窗、移动 >5px 仍拖拽），松手 → 复用宿主 ASR 链路（`voice_stop {route:false}` 只取文本、不当指令路由）→ 本机回环模型 Qwen3-4B（`127.0.0.1:8080`）按「果果」人设作答 → 宿主回推 `talk.reply` / `talk.error` → 桌宠对话气泡（主窗可见时也显示）+ 语音念出（随 `voiceTone` 柔和 / 儿童）；失败给口语兜底，`seq` 丢弃旧轮回包。

### 改动
- `windows-shell/src/pet_talk.rs`（新建）：人设 `SYSTEM`（「果果」、40 字以内、简体中文、不能替用户操作电脑 / 设闹钟 / 放视频 / 改设置、不知道就坦白说不知道）；`TASK="pet"`、`MAX_HEARD_CHARS=120`、`MAX_REPLY_CHARS=72`、`REPLY_TIMEOUT_MS=8000`；`MSG_*` 文案（起录失败 `busy` / `plugin-disabled|no-engine|no-ffmpeg|mic-unavailable`、识别失败 `too-short|unrecognized`、模型 `unavailable` / `failed`）；`TalkState{seq,phase,asr_id,asr_epoch}` + `TALK: Mutex`；`still_current(seq)` 守卫；`sanitize_reply`（去 markdown / 引号 / 「果果：」前缀 / 表情符号，按标点截 ≤72 字）；`converse` = `ai_voice::local_cfg()` + `ai_derived::infer_cached_with_cfg(&cfg, "pet", key, SYSTEM, heard, 8000, gen)`；`on_start` 调 `asr::voice_start`、`on_stop` 起线程 `asr::voice_stop {route:false, id, voiceEpoch}` 后作答并 `deliver`；单测 7 条 + `#[ignore] live_local_model_answers`。
- `windows-shell/src/asr.rs`：新增 `route_wanted(args)`（`route` 缺省 true；false 时 `voice_stop` 不走 `route_json_with_fallback` 指令路由）；新单测 `voice_stop_route_flag_defaults_true_and_can_be_disabled`。
- `windows-shell/src/pet_ipc.rs`：dispatch 加 `"talk_start"` / `"talk_stop"`；`windows-shell/src/main.rs`：`mod pet_talk;`。
- `pet-shell/src/ipc.rs`：抽 `send_line`，新增 `send_request_with(cmd, extra)`（合并 extra，不覆盖 `v` / `cmd`）；`pet-shell/src/main.rs`：`pet_talk_start(seq)` / `pet_talk_stop(seq)`（日志 `talk start seq=…` / `talk stop seq=…`）+ `invoke_handler` 注册；`pet-shell/permissions/pet.toml` 加两条（**19 条**）。
- `src/pet/PetApp.svelte`：`TALK_HOLD_MS=600`、`TALK_MAX_MS=15000`；`TalkPhase = 'idle'|'starting'|'listening'|'thinking'`；`beginTalk` / `endTalk` / `talkFail` / `clearHoldTimer` / `clearTalkTimers` / `onPointerCancel`（按住说话中 `downId=-1` 不触发 `pet_click`）；`Bubble.force` + `showTalkBubble`（绕开主窗前台时气泡抑制，仅用于对话回复）；`VOICE_TONES` 加 `'talk.reply'` / `'talk.error'`（soft `1.0/1.16/0.92`、`0.96/1.10/0.88`；child `1.08/1.50/1`、`1.0/1.28/1`）；`case 'talk.reply'` / `'talk.error'`；`sys.visibility` 隐藏时放弃本轮并 `pet_talk_stop`；对话中不开始点击 / 拖拽。
- `scripts/probe-pet.mjs`：事件白名单加 `talk.reply` / `talk.error`（23 分支）；气泡断言同步 `force` 两处；新增 `v0.11 talk` 断言 → **24 条**。`scripts/probe-windows-contract.mjs`：新增 `pet P3 talk` 断言 → **230 / 0**。
- `design/windows/desktop-pet.md`：头部 v0.11 行；§3 方向加 `talk_start/talk_stop`；事件表加 `talk.reply` / `talk.error`；§5 新增「和果果说话（v0.11 / P3 收官）」六条；§8 P3 改「v0.8–v0.11 已全部落地」+ 24 条；§9 新增第 22 条验收。

### 门禁
- `npm run check` ✓（782.33 kB / gzip 245.83）；`probe:pet` **24 / 0**；`probe:win` **230 / 0**；`probe:sync` / `probe:playlist` ALL PASS；`pet-shell cargo test` **7 / 7**；`pet_talk` **7 / 7 + 1 live ignored**（live 实跑通过：`reply=开心啦！今天阳光正好，陪你聊天超舒服的～`）；`pet_ipc` **3 / 3**；`asr` 新单测通过。
- 人设实测（本机 Qwen3-4B，推理 0.2–1.3s）：「你好呀」→「你好呀！今天桌面开心吗？」（表情被净化掉）；「帮我定个十分钟的闹钟」→「我不会设闹钟哦，你要不要试试手机？」；「把音量调小一点」→「呜～我不会调音量的…」。

### 0.6.96 第 17 次同版本重建（`release.ps1 -Version 0.6.96 -Bump none -SkipInstall`）
- 报告 `2026-12-26T15:0x+08:00`：frontend ✓、probe:win 230/0、probe:playlist ALL PASS、pet 页 85 KiB、`fluxhub-pet.exe` 24,974 KiB、MSI 102.01 MiB、failed 0（3m14s，EXIT=0）；`user-install.ps1` 全 PASS（EXIT=0，`staged/installed exe == MSI payload sha256 320812EF833DE214…`，0.6.96 覆盖安装）。

### 真机验收（安装版，`.workbuddy/tmp/petp6/verify17.mjs`）**7 / 7 PASS**
证据 `docs/ui-audit-0.6.41/verify-0.6.96/pet-p6/`（`result.json`、`verify17.log`、`30-pet-listening.png`、`31-pet-unheard.png`、`32-pet-listening-*.png`、`33-pet-talk-reply.png`、`34-pet-talk-reply-child.png`）：
1. 前置：设置页点选同源，音色柔和 / 皮肤经典 / 配饰无 / 漫步关。
2. 短按 280ms 仍是单击切主窗：只出 `click action=forwarded`，无 `talk start/stop`，主窗先隐后显。
3. 拖拽（按住移动 120px 后静止 1.3s 松手）仍是拖动：`drag end x=1435`（左移 110px，前 10px 耗在 >5px 阈值与 IPC）→ 再拖回 `1545`，无 talk。注：桌宠贴右屏沿（x=1545 = 1920−375），±40px 落在 `EDGE_SNAP`（40×1.25=50）吸附区内会被归位，故用例向左拖 120px。
4. 按住 1.5s 无语音：气泡「我在听，慢慢说～」→ 松手 `voice_stop tooShort bytes=0` → `talk reply seq ok=0 code=too-short chars=17 heardChars=0 ms=13` → `voice start tag=talk.error … tone=soft` + 气泡「我没听清呀，靠近一点再说一次好吗」。
5. 按住 + 播报「你今天开心吗」（4.6s）：`[asr] voice_start dev=麦克风 (USBAudio2.0)` → 识别文本 → 本机模型 `talk reply ok=1 code=ok chars=19 heardChars=4 ms=1431` → 气泡（主窗可见时也显示）+ `voice start tag=talk.reply rate=1.00 pitch=1.16 tone=soft`。
6. 音色切「儿童」再问「讲个笑话吧」：`ok=1 ms=1930` → `voice start tag=talk.reply rate=1.08 pitch=1.50 tone=child`。
7. 收尾：音色柔和 / 配饰无 / 皮肤经典 / 漫步关；主窗 0 未捕获异常。

- 测试口径与现象说明：
  - 广播环境变量后由 PowerShell 沙箱启动的实例无音频设备访问权限（`ffmpeg -list_devices` 无设备 → `mic-unavailable`），从桌面快捷方式（Explorer）启动即正常；非应用缺陷（同一 ffmpeg 在沙箱外用 `CREATE_NO_WINDOW` / 不同 cwd / 独立 shell 均正常列出 3 个麦克风）。
  - 本机默认播放设备 Realtek 扬声器、录音设备 USB Audio2.0，SAPI 朗读外放被 USB 麦克风拾到的是近似音（「你今天开心吗」→ ASR 识别「新房」/「欢迎新港」；「讲个笑话吧」→「效果。」）；ASR→模型→气泡→语音全链路真实走通，回复随听到的话自然作答（听到「新房」→「新房呀？我好想搬去住呢，要不一起装修？」）。真人对着麦克风说话请用户实机按一下确认。
  - 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` + 广播环境变更；结束调试实例后从桌面快捷方式正常重启（`fluxhub` PID 38296 + `fluxhub-pet` PID 49524；9222 监听 0；`hotkey registered count=7`；`pet.json`：`voiceTone=soft / skin=classic / accessory=none / walk=false / x=1545 y=549`；启动问候 `voice start tag=app.launch rate=0.98 pitch=1.18 tone=soft`）。本机模型服务（Qwen3-4B / `127.0.0.1:8080`）保持运行，方便直接按住果果试说话；不想常驻结束 `llama-server` 即可（下次用 `D:\llama.cpp\start-local-translate.ps1` 启动）。

### 产物哈希（0.6.96 第 17 次同版本重建，最终安装版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 106,967,040 B（102.01 MiB），SHA-256 `F7F4991F5877C1985C843FBD79D3C7E199DBF0FAABBB15C46B198465677276FE`
- 安装 `fluxhub.exe` 30,851,101 B，SHA-256 `320812EF833DE2149E81F2DE825552C65A76D96E961B5973FB51B87A3EABC3F9`
- 安装 `fluxhub-pet.exe` 25,573,456 B，SHA-256 `F31FA44AC06E621C23262C788D2B8E09E9722AC18058DD1C3A994F91F9A830F6`

### 仍余
- 按住说话的实际听感 / 气泡停留时长 / 儿童音色念对话是否合适，请用户实机主观确认。
- 真实 Xtream 账号实测；物理遥控器实键复测（`docs/voice-key-recheck-2026-12-26.md`）；br/zstd 解码与 `Retry-After` 随上线清单带走。

## 二十二、Xtream 收尾补课：br/zstd 解码 + `Retry-After` 限流冷却 + 0.6.96 第 18 次同版本重建（2026-12-26 15:4x–16:0x）

### 触发与范围
- 用户：「br/zstd 和 Retry-After 随上线清单一起补上」→ 把 `docs/xtream-golive-checklist-2026-12-26.md`「仍未做」的两项补齐，重打上线包并覆盖安装；差异报告 #1–#10 至此全部闭环（仅余真实账号实测）。

### 改动
- `windows-shell/Cargo.toml`：新增 `brotli-decompressor = "6"`、`ruzstd = "0.9"`（均纯 Rust，GNU 工具链无 C 编译器依赖）。
- `windows-shell/src/net_transport.rs`：
  - 默认请求头 `Accept-Encoding: gzip` → `gzip, br, zstd`；
  - 新增 `brotli_limited` / `unzstd_limited`（`take(max+1)` 截断 + 超限报「解压后超过 N MiB 上限」）、`decode_body(raw, content_encoding, max)`（魔数 gzip/zstd 优先 → 头 `br` → 头 `zstd` → 原样；坏 br / 坏 zstd 明确报错）；`decode_text_bytes` 保留为只看魔数版本（gzip/zstd 都真解，不再报「暂不支持」）；
  - `RawResp{status, location, retry_after, content_encoding, body}` + `request_once_meta`（仅 `WinHttpTransport::fetch` 用）；`request_once` / `request_once_cancellable` 的旧调用方保持三元组零改动；`query_header(req, name)`（`WINHTTP_QUERY_CUSTOM`）读 `Retry-After` / `Content-Encoding`；`fetch` 把这两个头写进 `HttpResponse.headers`（小写键）。
- `src-tauri/src/seam/source.rs`：`HttpResponse` 增 `pub headers: Vec<(String, String)>` + `header(name)`（大小写无关、去空白、空值当 None）+ `with_header()` 构造器；`HttpResponse::ok` 头表为空（既有桩零改动）；`source_probe_dedup.rs` 两处、`s4_gate.rs` 桩一处补 `headers`。
- `src-tauri/src/plugins/s4_sources.rs`：`parse_retry_after(value, now)`（delta-seconds 或 HTTP-date IMF-fixdate → 秒，封顶 600 s，过期 → 0，坏值 → None）+ `parse_http_date` / `days_from_civil`；`retry_gate`（全局 `Mutex<HashMap<host[:port], Instant>>`）+ `retry_gate_remaining` / `set_retry_gate`（到点自动清）；`fetch_json`：入口先查同 host 冷却（冷却中直接报「HTTP 429 请求过于频繁（服务端限流），请 N 秒后重试」不发请求）；429 带 `Retry-After` → 写冷却 + 文案带秒数（无头保持「请稍后重试」）；5xx 带 `Retry-After` 且 >2 s → 跳过 350 ms 重试、写冷却、报「HTTP N 服务端错误（限流/过载），请 S 秒后重试」；≤2 s 或无头仍按原口径重试 1 次。
- `src-tauri/tests/s4_gate.rs`：桩加 `resp_headers` + `with_header(url,k,v)`；新增 3 条：`xtream_retry_after_parses_seconds_and_http_date`、`xtream_429_retry_after_cools_down_host_and_blocks_followup_requests`、`xtream_5xx_with_long_retry_after_skips_retry_and_short_one_still_retries`（各用独立 host `rl429.test` / `rl503.test` / `rl503b.test`，互不污染）。
- `scripts/xtream-server-probe.py`：`br`/`zstd` → low `COMPRESSED_ALT_ENCODING`（已支持），`compress`/`deflate` 仍 medium `COMPRESSED_UNSUPPORTED`；429 / 5xx 提示补 Retry-After 语义。mock 自检 `mock_probe_j7.py` → `mock-selfcheck-j7.json`。
- 文档：差异报告 §八 #7 行更新 + 新增 §九；上线清单顶部说明 + §四 两行 + §六 口径 + 新增 §七（最终包）。

### 门禁
- `s4_gate xtream` **23 / 23**；`s4_gate` 全量 **35 passed / 7 failed**（仍为既有 Windows quickjs TVBox 平台失败）；`vodhub_gate` **27 / 27**、`source_probe_dedup` **14 / 14**；
- `windows-shell cargo test --offline -- --test-threads=1` **356 passed / 0 failed / 14 ignored**；
- `npm run check` ✓（782.33 kB / gzip 245.83）；`probe:win` **230 / 0**；`probe:pet` **24 / 0**；`probe:playlist` ALL PASS。

### 0.6.96 第 18 次同版本重建（`release.ps1 -Version 0.6.96 -Bump none -SkipInstall`）
- `EXIT=0`（3m47s）：frontend ✓、probe:win 230/0、probe:playlist ALL PASS、pet 页 85 KiB、`fluxhub-pet.exe` 24,974 KiB、MSI **102.12 MiB**、failed 0；`user-install.ps1` 全 PASS（`EXIT=0`，`staged/installed exe == MSI payload sha256 E865CD2CA4C6F65B…`）。
- 启动核对：桌面快捷方式启动 `fluxhub` PID 49156 + `fluxhub-pet` PID 54976；9222 无监听；`boot.log` 0 WARN/ERROR；`pet.json` 保留 `voiceTone=child / skin=classic / accessory=none / walk=false / x=1545 y=549`；问候 `tone=child rate=1.06 pitch=1.58`。

### 产物哈希（0.6.96 第 18 次同版本重建，最终上线包）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 107,085,824 B（102.12 MiB），SHA-256 `1B4305FCC57F5F2B40E063824A79380E3FE5F8BD3940EEB7F42F5A26833F333F`
- 安装 `fluxhub.exe` 31,107,000 B，SHA-256 `E865CD2CA4C6F65B005C26C2F9F45D23DBF358691975909455DAE44D2317A4C1`
- 安装 `fluxhub-pet.exe` 25,573,456 B，SHA-256 `5F624D31F5736BFDF41B736E9234845A7ACF3186D8ECBF4A9C22B1D8F4276C6B`

### 仍余
- **真实 Xtream 账号实测**（#1–#10 唯一未做项；上线清单 §七 有步骤）；物理遥控器实键复测；br/zstd 与 Retry-After 尚未在真实 429/重压缩源上观测（由单测 + mock 自检覆盖）。


## 二十三、物理遥控器语音键在 FluxHub 前台弹微软听写：根因与根治（tao 键盘 Raw Input → 整条 LL 钩子链被跳过）+ 0.6.96 第 19 次同版本重建（2026-12-26 16:3x–16:5x）

### 触发
- 16:3x 用户反馈：「焦点在（FluxHub）软件，摁遥控器语音键，屏幕右下出现了 Windows 自带的语音键入提示」（16:33 的实键观察同现象）。实键复测已按用户 16:36 指示取消、不要求用户再按；改用「外部进程 SendInput、不带任何 spy 钩子」复现与验证。

### 根因（本次定位，前几轮只做到「重挂」这一步）
1. **Windows 未公开规则**：前台窗口所属进程登记过键盘 Raw Input、且其低级键盘钩子在链头时，系统跳过整条 `WH_KEYBOARD_LL` 链（其它进程的钩子同样收不到；见 StackOverflow q/13128692、hex#1910、SDL #9409）。
2. **Tauri 2 的 tao 0.38 把键盘也登记了 Raw Input**：`event_loop.rs:200` `register_all_mice_and_keyboards_for_raw_input(thread_msg_target, Default::default())` + `set_device_event_filter` 再登记一次（`DeviceEventFilter::Unfocused` → `RIDEV_DEVNOTIFY`）。所以 FluxHub 窗口在前台时，真实遥控器按键（媒体/音量/浏览器/Win+H 语音）全被整链跳过、直通系统 → 微软语音键入提示。
3. **为什么之前自动化 13/13 会过**：`voice-recheck/recheck.py` 自己在 python 进程装了一只 spy 钩子且最后安装（在链头、非 raw 登记进程）→ 把整条链「解封」成假阳性；`rearm_hook`（前台切回时先装新钩再摘旧钩）也因本进程仍带键盘 Raw Input 登记，重挂后条件仍在、对真实物理键无效。
4. **最小实验（`.workbuddy/tmp/hookraw`，脚本与输出存 `voice-hookfix/experiments/`）**：同进程「窗口 + 键盘 Raw Input + LL 钩子」在前台 → 钩子 **0 事件**；不登记 → 4/4；先 `RIDEV_REMOVE` 再装钩子 → 4/4；`REMOVE` + 重挂（窗口在前台/不在前台两种时序）→ 4/4。

### 改动
- `windows-shell/src/remote_keys.rs`：
  - 新增 `raw_keyboard_remove_device()`（`RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_REMOVE, hwndTarget: null }`）与 `release_raw_keyboard()`（`RegisterRawInputDevices` 整进程撤本进程键盘 Raw Input 登记；只撤 0x01/0x06，`raw_mouse` 的飞鼠与 tao 的鼠标登记不动）。
  - `install()` 在用钩子线程装钩子**之前**调用并记日志：`[remote-keys] 已撤销本进程键盘 Raw Input（RIDEV_REMOVE ok=true；前台时低层键盘钩子链不再被系统跳过）`（tao 只在事件循环创建 / `set_device_event_filter` 时登记，setup 撤掉后不会再登记）。
  - `rearm_hook` / 模块注释改写成「两步修复」口径：撤销键盘 Raw Input 为根因修复，前台重挂保留作保险；新增单测 `raw_keyboard_remove_targets_keyboard_usage_with_null_hwnd`（`remote_keys` **12/12**）。
- `scripts/probe-windows-contract.mjs`：新增断言 `remote voice key: revoke own keyboard Raw Input (tao) before installing LL hook`（函数、0x01/0x06、`RIDEV_REMOVE`、空 hwnd、`install` 内调用先于 `.spawn`、单测名）→ `probe:win` **231/0**。

### 门禁
- `npm run check` ✓（782.33 kB）；`probe:win` **231/0**；`probe:pet` **24/0**；`probe:playlist` ALL PASS；windows-shell 串行 **357 passed / 0 failed / 14 ignored**（`remote_keys` 12/12）。
- `release.ps1 -Version 0.6.96 -Bump none -SkipInstall` EXIT=0（3m47s，MSI 102.12 MiB）；`user-install.ps1` 全 PASS（EXIT=0，`staged/installed exe == MSI payload sha256 9E215DEC3D994FAF…`）。

### 真机验证（安装版 0.6.96 第 19 次，走桌面快捷方式启动 fluxhub 49324 + pet 12968）
证据 `docs/ui-audit-0.6.41/verify-0.6.96/voice-hookfix/`：
1. **启动日志**：`已撤销本进程键盘 Raw Input（RIDEV_REMOVE ok=true…）` → `键盘钩子已安装` → `[raw-mouse] G23 飞鼠 Raw Input 已安装`；0 WARN/ERROR；之后 `[raw-mouse] device=65641 g23=false` 仍随物理鼠标出现（鼠标 Raw Input 未受影响）。
2. **无 spy 钩子的外部 SendInput 对照（`repro_voice.py`，FluxHub 主窗前台，LWin down + H down 按住后抬起，驱动风格）**：
   - 修复前 `repro-before.json`：`gestures=[]`、`voice=[]`、`osd_seen=[]`、无微软面板 → 钩子完全没收到（用户实键现象的可重复复现）。
   - 修复后 `repro-after.json` / `repro-after2.json`：`voice_gesture mode=hold heldMs=705 repeats=0 lwinToHMs=2`、`[asr] voice_start id=1 … dev=麦克风 (USBAudio2.0)`、`voice_stop tooShort durationMs=16`、`FluxHub OSD` 胶囊可见 `(538,28,998,168)`、无微软面板；1.6 s 按住时 `heldMs=1607` + `voice_start id=2`/`voice_stop tooShort durationMs=959`，抓图 `repro-after2-osd.png`（裁剪 `repro-after2-osd-crop.png` 可见顶部居中「正在聆听… / 松开结束」胶囊）。
3. **旧三步自动化回归（`regress_recheck.py`，复制自 `recheck.py`、输出落本目录 `result.json`）**：**13 / 13 PASS**（步骤 1/3 FluxHub 前台：`voice_gesture mode=hold heldMs≈1000` + ASR 启动收尾 + 顶部胶囊 + 无微软小窗；步骤 2 其他软件前台：FluxHub 0 gesture / 0 voice / 无胶囊，系统 Win+H 放行，右下微软浮窗暗像素比 0.000→0.633）。

### 产物哈希（0.6.96 第 19 次同版本重建，终版）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 107,085,824 B（102.12 MiB），SHA-256 `950A25C050F765761C05F9A610A244D8C8191C03BB3618D7446DAE899D8E43BC`
- 安装 `fluxhub.exe` 31,077,542 B，SHA-256 `9E215DEC3D994FAF6C3C57150279367CA772AB01C0F87A773BE7EA0E4C2432A7`
- 安装 `fluxhub-pet.exe` 25,573,456 B，SHA-256 `E072F664B3E0920C85D84EC694EB3510FF502C70A6427E6B4C2BB8CF867C581A`

### 说明与仍余
- 实键复测按用户指示保持「取消」，本次不要求用户复按；修复以「用户实键现象 → 无 spy 外部注入等价复现（修复前 0 事件）→ 根因最小实验 → 安装版修复后收键走完整链路 → 旧三步回归 13/13」闭环。若用户日后顺手按一次遥控语音键：FluxHub 前台应出顶部「正在聆听…」胶囊、不再弹微软听写；其他软件前台仍归系统。
- 仍余：真实 Xtream 账号实测；br/zstd 与 Retry-After 的真实源观测；按住说话/音色等主观体验确认。

---

## 二十四、TVBox（runtime=quickjs）市场前置阻断：不再让用户点到提交阶段吃 E_KERNEL + 0.6.96 第 22 次同版本重建（2026-12-26 18:5x–19:0x）

### 背景
- 用户在插件市场点 TVBox BoxJS 薄壳（`com.acme.tvbox`）安装：预检与确认都通过，提交时报 `安装失败：E_KERNEL at CommitDisabled: E_MANIFEST_INVALID: runtime QuickJs not supported in first slice`。
- 根因：`plugins/acme.tvbox/flux.plugin.json` 是仓库里唯一 `"runtime": "quickjs"` 的包；内核安装器第 ⑧ 步 `PendingInstall::builtin_plugin()`（`src-tauri/src/kernel/installer.rs:339-352`）首片只收 `Runtime::Builtin`，其余运行时统一拒装；同时 `rquickjs` 只在 `[target.'cfg(unix)'.dependencies]` 声明（`src-tauri/Cargo.toml:26-29`），Windows 上 `kernel/script.rs` 与 `plugins/s4_tvbox.rs` 的非 unix 实现也都是显式降级（`E_SCRIPT_RUNTIME` / unix-only），且 `load_s4_sources()` 未接入宿主装载。三条路（接受边界 / Rust 重写 BoxJS / 打通 Windows QuickJS）中选「接受边界并把死路挡住」：改动最小、诚实、不假装修好。

### 改动
- `src/lib/stores/marketModel.ts`：`MarketEntry` 加 `runtime?: string`；`BlockReason` 加 `{ kind: 'runtimeUnsupported'; runtime: string }`；`decide()` 在内核门槛之后、依赖/冲突之前判运行时（非 `builtin` 一律 blocked）；新增 `runtimeLabel()`（builtin→内置 / quickjs→QuickJS / process→进程 / resource→资源）。
- `src/lib/components/MarketView.svelte`：`loadRepo()` 把 `plugin_repo_list` 的 `runtime` 带进条目；`actionText` 对 `runtimeUnsupported` 返回「需 QuickJS」；`reasonText` 返回「需要 QuickJS 运行时，当前内核只支持 builtin 插件（首片）」；详情抽屉 `d-badges` 增「运行时 · QuickJS」徽标；卡片按钮保持既有 `disabled + title` 形态（不再可点，不会进预检/确认/提交）。
- `scripts/probe-windows-contract.mjs`：新增一条断言锁定上述阻断链路与内核第 ⑧ 步边界，`probe:win` **231→232**。
- 未改内核安装器、未删/改 TVBox 包与仓库清单（仍 13 个仓库包、市场共 19 项，TVBox 保持上架可查）；未改 `MarketView` 既有文案与九步安装链。其他 `runtime != builtin` 的包以后也自动按同样方式显示为不可安装。

### 门禁
- `npm run check` ✓（tsc + vite build）；`probe:win` **232 passed / 0 failed**；`probe:playlist` ALL PASS（`release.ps1` 内置复核）。
- `release.ps1 -Version 0.6.96 -Bump none -SkipInstall` EXIT=0（MSI 102.13 MiB）；`user-install.ps1` 全 PASS（MSI payload 与安装 exe 一致 `05FF6ED5…`）。
- 真机（安装版 0.6.96 第 22 次，CDP 走调试端口启动，证据 `docs/ui-audit-0.6.41/verify-0.6.96/tvbox-block/` 4/4 PASS，截图 `01-tvbox-blocked-detail.png` / `02-market-tvbox-card.png`）：
  1. TVBox 卡片按钮为「需 QuickJS」且 `disabled=true`，`title` 为「需要 QuickJS 运行时，当前内核只支持 builtin 插件（首片）」。
  2. 详情抽屉显示「未签名」「运行时 · QuickJS」徽标与 `不可安装：需要 QuickJS 运行时，当前内核只支持 builtin 插件（首片）`。
  3. 会话期 0 条 JS 异常 / `console.error`。
  - 验后已清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 并广播，正常重启 fluxhub PID 25680 + pet PID 24556，`9222` 无监听，`boot.log` 无 WARN/ERROR。

### 产物哈希（0.6.96 第 22 次同版本重建）
- MSI `FluxHub_0.6.96_x64_en-US.msi` 107,089,920 B（102.13 MiB），SHA-256 `A16875B821AC4DFC408093FCD36B9ACDA8CA55088CE4A2B113BA414E67E756CE`
- 安装 `fluxhub.exe` SHA-256 `05FF6ED511D8B3CBB551792F61855FD37AFA88AF059CD6EBE7A6EE195C4AAB6C`
- 安装 `fluxhub-pet.exe` SHA-256 `5145A52135A27F327FB1EC813F935203EE2B7B722B5702281902A12DE3D99021`

### 后续
- 若以后要把 TVBox 真跑起来（选项 3）：需把 `rquickjs` 从 unix-only 放开、让 `script.rs`/`s4_tvbox.rs` 在 Windows 编译、安装器与注册表支持 `runtime != builtin` 的包装载与 BoxJS 宿主桥；届时 `marketModel.decide()` 的 `runtimeUnsupported` 判定要同步按平台能力放开。

## 二十五、AI 增强：桌宠多轮记忆 + 直播 AI 摘要上屏 + AI P3（版本化缓存 / TTL / 延迟指标）+ 0.6.96 第 23 次同版本重建（2026-12-26 19:0x–19:2x）

### 一、桌宠多轮记忆（pet_talk v0.12）
- `pet_talk.rs`：新增 `PROMPT_VERSION="pet-v2"`、`HISTORY_ROUNDS=3`、`HISTORY_TTL_MS=5*60*1000`、`static HISTORY: Mutex<VecDeque<Turn>>`（仅进程内存，不落盘、不记原文日志）、`history_snapshot(now)`（静置超时即清空）、`remember`（按 `MAX_HEARD_CHARS`/`MAX_REPLY_CHARS` 截断，超轮数丢最旧）、`history_len/reset_history`。
- `build_user(heard, history)`：有上文拼「刚才聊过的几句：… 用户：… 果果：… 现在用户说：「…」」，无上文保持 `用户说：「…」`；`prompt_key` 带版本 + 归一化原话 + 上文摘要（同句换上文不再命中旧缓存）；`converse` 成功后 `remember` 本轮；SYSTEM 尾部补「如果上面给了刚才聊过的几句，可以自然接上，但别复述原话。」；`[pet] talk reply` 日志加 `turns=`。
- 单测：`build_user_without_history_is_plain_and_with_history_is_contextual`、`history_keeps_latest_rounds_and_drops_oldest`、`history_expires_after_idle_ttl`、更新 `prompt_key_is_normalized_and_namespaced`；新增 live ignored `live_local_model_remembers_previous_turn`（实跑本机 Qwen3-4B：`first=记住了呀，草莓是最好吃的水果…` → `second=当然是草莓呀，你不是最喜欢吃草莓吗？`，`turns=2`）。
- 门禁：`pet_talk` 10 passed / 1 live ignored，两项 live 实跑 ok；`probe:pet` **25/0**（+1 `v0.12 talk memory`）；`probe:win` 增 `pet P3 v0.12` 断言。

### 二、直播 AI 摘要上屏（PlayerView）
- `PlayerView.svelte`：`aiSummary/aiSummaryBusy/aiSummaryTick` 状态 + `pollAiSummary()`（调 `ai_summary_status` 只读拉取，失败静默），挂在既有 1s watchdog 上（仅 `liveDual.on` 时每 3 tick 一次）；关双轨 / `player:track` / `player:closed` 清空。
- `.banner-slot` 增 `<p class="banner v-banner ai-sum">AI 摘要 · {aiSummary}</p>`；样式 `.banner-slot .banner.ai-sum` 用中性卡片 + 左侧 `var(--accent)` 描边（只读派生，不抢告警语义色）。

### 三、AI P3：版本化缓存 + TTL + 延迟指标
- 提示词/缓存版本进键：`ai_epg::PROMPT_VERSION="epg-v2"`（`program_key` hash 前缀）、`ai_summary::PROMPT_VERSION="summary-v2"`（`summary_key`）、`ai_voice::PROMPT_VERSION="voice-v2"`（`semantic_key`）、`pet_talk::PROMPT_VERSION="pet-v2"`；改提示词升档旧缓存自然失效。
- 派生域 TTL（`ai_derived.rs`）：`EPG_TTL_MS=24h`、`SUMMARY_TTL_MS=30min`、`ttl_ms/is_expired`；`get` 过期按未命中并清理，`has/list/domain_status` 过滤过期，`EXPIRED` 计数；`put` 走 `put_at`，测试专用 `put_aged`。
- aux 持久缓存 TTL（`backend_router.rs`）：`AUX_CACHE_TTL_MS=7天`，`attach_disk` 回灌时跳过并删除过期 aux 记录（`mt` 译文缓存不受限）；单测 `attach_disk_drops_expired_aux_rows_and_keeps_fresh_or_mt`。
- 延迟指标（`ai_derived.rs`）：`record_latency` 只在真发包（成功或 `attempted` 失败）记录 `LAST_LATENCY_MS/TOTAL_LATENCY_MS/TIMED`；`status()` 增 `expired/lastLatencyMs/avgLatencyMs/timed` 与每域 `ttlMs`；`ai_summary::status()` 增 `lastMs`（`last` 值里带 `ms`）。设置页只读行补「（N ms）· 平均耗时 N ms · 过期 N」。
- 单测：`derived_entries_expire_after_domain_ttl`、`latency_metrics_record_real_aux_attempts`、`status_reports_domains_and_readonly_isolation` 扩充、`summary_key_and_prompt_carry_order_and_count` 增版本断言。

### 四、门禁与真机
- `npm run check` ✓ 783.85 kB（gzip 246.54 kB）；`probe:win` **236/0**（232+4）、`probe:pet` **25/0**（24+1）、`probe:sync` ALL PASS、`probe:playlist` ALL PASS。
- windows-shell 串行 `cargo test --offline -- --test-threads=1`：**362 passed / 1 failed / 15 ignored**，唯一失败 `fluxdown::real_hls_download_with_local_ffmpeg_completes`（既有偶发 flaky，单跑通过）；AI 定向：`ai_derived` 15、`ai_summary` 6、`ai_epg` 6、`ai_voice` 12、`backend_router` 41、`pet_talk` 10 全过。
- release `-Version 0.6.96 -Bump none -SkipInstall` EXIT=0（3m19s）：MSI 107,102,208 B（102.14 MiB）SHA-256 `66ABA3213DF22880E6E2F1F19341C94ACB9883FFA808A63AE21248B9302C08B6`。
- `user-install.ps1` EXIT=0：安装 `fluxhub.exe` 31,198,887 B `E3CC6784CF25AAB2242C4AFFB248888B37E8F4CFC1219A8F53DFDEBA21303708`、`fluxhub-pet.exe` 25,573,456 B `46996728AA2E6A6474A2B8A7257271AC53078806D50A345CB53A98775FD5C7C4`。
- 真机（安装版，CDP 9222 临时诊断环境，证据 `docs/ui-audit-0.6.41/verify-0.6.96/ai-enhance/`）：`verify-ai.mjs` **4/4 PASS**（`ai_summary_status` 带 `lastMs`；`ai_summary_submit`→buffered 1→`reset`→0；`ai_status.derived` 带 `epgTtl=86400000/summaryTtl=1800000/expired/timed`；`sourceWrites=0`）；安装版 WebView 包内已含 `ai_summary_status` / `AI 摘要` / `ai-sum` 片段。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` + 广播，桌面快捷方式正常重启 fluxhub 8428 + pet 41168，9222 已关，boot.log 0 WARN/ERROR，`[cache] 译文缓存落盘已挂载 · 回灌 14 条`。

### 后续
- 直播 AI 摘要需开启直播双轨且翻译后端可用才会出现（默认云关时不显示属预期）；真实 Xtream 账号实测与桌宠音色/配饰/对话听感主观确认仍待。
\n
## 二十六、直播双语翻译实测与加强：在线超时改批量感知 + 在线命中/失败日志 + 0.6.96 第 25 次同版本重建（2026-12-26 20:5x–21:3x）

### 一、实测（第 24 次安装版，CNN/NHK）暴露的问题
- `backend_router::scene_timeout(Live, 在线)` 为 1400ms（§7.16 C 1.2–1.5s），而在线 Hunyuan-MT-7B 实测单句耗时 275–1938ms（`[translate] online hit … elapsedMs=`），批量（最多 4 句合成一次 chat 请求）更慢；超过 1400ms 即被应用层 deadline 掐断记 degraded 保留原文（当时直播状态 `translated:3 degraded:4`，大量行只有原文）。
- 在线批量命中/失败此前无日志（只有单句 hit 一条），排障只能看计数。
- 本机环境：8080 未运行 Hy-MT3（此前为 Qwen3-4B），`local-hymt3` 连接被拒（WinHTTP 12029，约 2.04s/次）；15s 冷却后的半开探测每批再花约 2s 才切在线。

### 二、改动
- `backend_router.rs`：`scene_timeout(Live, 非 local)` 1400→**2500ms**；新增 `LIVE_ONLINE_BATCH_STEP_MS=600`、`LIVE_ONLINE_BATCH_MAX_MS=4500` 与 `request_timeout(scene, backend, batch_len)`（Live 在线按批句数每多一句 +600ms、封顶 4500ms；本地 6000ms、Movie 8000ms 不变）；`route_batch` 改用 `request_timeout`。单测 `scene_timeouts_match_design` 更新为 2500，新增 `live_online_batch_timeout_scales_with_sentence_count`（1/2/3/4/12 句 = 2500/3100/3700/4300/4500；local 6000；Movie 8000）。
- `translate_online.rs`：补日志 —— 单句失败 `[translate] online fail provider=… chars=… elapsedMs=… err=…`、批量命中 `[translate] online batch hit provider=… n=… chars=… elapsedMs=…`、批量失败 `online batch fail …`；不改任何返回语义。
- 门禁：`npm run check` 784.79 kB（gzip 246.78 kB）；`probe:win` **239/0**、`probe:pet` **25/0**、`probe:sync`/`probe:playlist` ALL PASS；`cargo test --offline -- --test-threads=1` **368 passed / 0 failed / 15 ignored**。

### 三、第 25 次重建产物与安装
- release EXIT=0（3m16s）：MSI 107,102,208 B（102.14 MiB）SHA-256 `fca7978c3c7b1b42ad46f58ea65838d8d669286e4879f11174d5e278661cd6a4`。
- `user-install.ps1` EXIT=0：`fluxhub.exe` 31,117,019 B `3ea267f454a016b9cc5fabc847877f9d65c5b69cec36b2d3adacfb0323e71d85`；`fluxhub-pet.exe` 25,573,456 B `8632dd0290fcf3d29e960d4d445c5f2d8b4f66e5858d46d3ee22312d1f99179b`。

### 四、安装版实测（NHK World-Japan，CDP 诊断，约 9 分钟）
- 运行：第 9 代 `live_bilingual`，ASR `windows=13 windows/segments=42/drafts=44/finals=7/calls=806`，`translated=7 / degraded=0 / translationRenders=7 / originalRenders=46`，`sinkErrors=0 / discarded=0`。7 次定稿全部译出，无一次降级（第 24 次同源实测为 3 译 / 4 降级）。
- 在线命中耗时（每次先 local 探测失败 ~2.04s 再走在线，日志成对出现）：442 / 788 / 1172 / 1408 / 1477 / 1988 / 1477… ms，全部 < 2500ms；单条 116 字在 local 探测 + 在线尝试后两次都失败（12029、2500ms deadline）→ degraded 保留原文 1 次（第 13 窗口）。
- 译文样例（ASS 双语行）：`And thus, volunteered out of necessity.` →「于是，出于无奈，我选择了自愿帮忙。」；另一次 `いらっしゃいまし`（日语台词 ASR 误识）→「好的。」（误识导致误译）。
- 摘要：`ai_summary` 已产出（`lastMs=1727`）：「在应对更大规模灾害的机构中，野田局长和他的团队正在调查怪物并制定措施；曾与哥斯拉战斗的飞行员选择留在家人身边提供安慰…」。
- 日志样本：`[translate] online fail provider=openai chars=116 elapsedMs=2025 err=发送请求失败（WinHTTP 错误 12029）` / `[translate] online fail … elapsedMs=2505 err=翻译请求超过 2500ms 未完成（应用层 deadline）`。

### 五、遗留问题（根因已定位，待后续处理）
- 本机 8080 未运行 Hy-MT3 时，每个直播批次都会先做一次 15s 冷却后的半开探测（失败 ~2.04s）再切在线，等于翻译时延多 ~2s；建议 Live 场景对已判死的本地后端做跳过/|更长冷却。
- ASR 对 NHK 日语对白常整段漏定稿（13 窗口仅 7 finals、44 drafts），定稿率约 1/6；属于 ASR 尾确认窗口策略，可另开话题调参。
- 主窗关闭后宿主进程偶发残留（日志 `[window] 主窗关闭 → 退出应用`、`[asr_stream] done` 后进程未退），残留互斥量会让后续点快捷方式起不来（本次用户遇到的「软件不能打开」）；处置：结束残留 fluxhub.exe + 清 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 后正常启动。后续应在 `request_exit` 的 `app.exit(0)` 后加兜底看门狗 `std::process::exit(0)`。
- 收尾：清 User 级 CDP 环境变量并广播；正常启动 fluxhub 60884 + pet 62360（主窗标题 FluxHub，Responding=True），9222 无 LISTEN，boot.log 0 WARN/ERROR；截图 `verify-0.6.96/live-bilingual-run/v25-relaunch.png`。

## 二十七、AI 翻译/识别优化加强 + 退出看门狗（0.6.96 第 26、27 次同版本重建，2026-12-26 21:4x–22:0x）

### 一、第 26 次：主窗关闭退出看门狗
- 现场：第 25 次收尾时主窗关闭日志已打、进程残留占 `Local\FluxHubHost` → 再点快捷方式起不来；上一轮实测该版本关闭能正常退（3.73s），但第 27 次实测关闭再次复现挂起（6.48s 后由看门狗强杀）。
- 改动 `main.rs::request_exit`：`app.exit(0)` 前起 2s 兜底线程，超时写 `[window] 退出看门狗触发 → 强制结束进程` 并 `std::process::exit(0)`。正常退出不触发（10 次示例日志 0 次）。
- 探针：`probe-windows-contract.mjs` 主窗退出项追加 `退出看门狗` / `std::process::exit(0)` 断言。
- 产物（第 26 次）：MSI 107,110,400 B `dd259095f93d05b333e3d09e0666b94ea3ded36c54e5f6f595b9f1a22241b115`；`fluxhub.exe` 31,129,242 B `75f8eebde6564814eebcdacab13fca311c366776facb8671770b456ebbe202af`；`fluxhub-pet.exe` 25,573,456 B `9e8e784e5d54ec0de5972651ca5c521886fb2f263f5b4d311cef29cb3c71358a`。

### 二、第 27 次：AI 优化加强（三处，均带单测与探针）
1. **直播攒批真正合成一次请求**（`backend_router.rs::route_batch`）：原先候选循环逐句调 `translate(slice::from_ref(text))`，批量接口从未被生产使用（攒批 4 句 = 4 次串行请求）。新增批量路径：`pending.len()>1 && provider=="openai"` 时整批一次 `b.translate(&texts,…)`（`translate_batch_remote_timed`，超时走 `request_timeout` 随句数放宽），结果按批内顺序回填 + 逐句写缓存/代次校验；条数不符 `batch_len:` 整批降级不写缓存；libre 等非 openai 通道仍逐句。单测 `multi_sentence_live_batch_is_one_request_and_maps_in_order`、`batch_length_mismatch_degrades_and_caches_nothing`；同步更新空项/落盘两条旧断言（call 数 2→1）。
2. **本地后端探活失败即续期冷却**（`mark_healthy`）：原实现只在 `open_until` 为空时打开冷却（15s 一次），过期后不再续，于是每 15s 就有一次半开探测；本机 8080 未跑 Hy-MT3 时每批白等 ~2s WinHTTP 12029 才切在线。改为探活失败无条件 `open_until = now + CONNECT_COOLDOWN`（5s 一次探活持续续期），本地复活后探活成功立即恢复。单测在 `health_probe_marks_unhealthy_loopback_without_listener` 追加续期断言。
3. **直播 ASR 定稿链路**（`asr_stream.rs`）：
   - 只对**本窗口新切出**的段做段尾确认（原 `for i in 0..n` 把历史窗口的段再跑一遍前缀识别，前缀 WAV 是当前窗口 → 必然跑偏且白烧调用：上一轮实测 13 窗 42 段 `calls=806`）；新增 `tail_confirmation_only_runs_for_segments_of_the_current_window`。
   - 单调前缀改归一化词元比对（`norm_tokens` / `consistent_prefix`，小写+去标点+CJK 单字；批 SRT 与逐段前缀是两次调用，标点/大小写差异不再误判回跳）；新增 `punctuation_and_case_differences_do_not_block_finalization`。
   - 末窗确认假设为空/跑偏时退回本窗口粗筛全文兜底定稿（计入 `finalFallbacks`，日志 `fallbacks=`），整句进翻译好过整句丢失；改写 `reordered_hypothesis_never_rewrites_shown_text_and_falls_back_to_coarse`、新增 `empty_prefix_falls_back_to_coarse_text`。
- 门禁：`npm run check` 784.79 kB；`probe:win` **241/0**、`probe:pet` **25/0**；`cargo test --offline -- --test-threads=1` **373 passed / 0 failed / 15 ignored**。
- 产物（第 27 次）：MSI 107,110,400 B（102.15 MiB）`5642ef1911e75193b61aea674bdbae1298f04ba7789da3e6039e2ca361c34e75`；`fluxhub.exe` 31,184,337 B `814b9901e6e70d9f5c3c157dabd3c8963f12b80b720640ee7221fa7e3be553bd`；`fluxhub-pet.exe` `ec98e9c3f2e8b06ac72d9e6b2ba00dbd3889a3485ee871ffaf9f1c7240ab52ee`。

### 三、安装版实测（NHK World-Japan，CDP，gen=22，约 5 分钟）
- 识别：`windows=10 segments=24 drafts=26 finals=23 calls=70 fallbacks=13`（运行中 9 窗/19 段/19 定稿/60 调用/11 兜底）；对比第 25 次同源实测 `13 窗 42 段 7 定稿 calls=806` —— 定稿率 ~17% → **~96%**，调用数 806 → 70。
- 翻译：`translated=19 degraded=0 translationRenders=19 sinkErrors=0 discarded=0`；在线命中 179–1115ms（本地探测 12029 本代 0 次，熔断 `local-hymt3 open=true` 持续续期）；长句样例「Traditionally, Katsuben was performed alongside live music, stepping onto the stage in that format for the first time with a contemporary sound mix, I look forward to letting this experience guide my ongoing exploration of the art.」→「传统上，Katsuben表演总是伴随着现场音乐进行的。而这次，它首次以结合了现代音乐元素的表演形式登上了舞台。我很期待这种全新的体验能够为我后续对这一艺术形式的探索提供方向。」；AI 摘要 `lastMs=598`「这段直播讨论了如何通过法律手段为某人的死亡赋予意义，以及传统艺术形式与现代音乐的结合。」（截图 `verify-0.6.96/live-bilingual-run/ai27-run.png`）。
- 退出看门狗实锤：关闭主窗后 6.48s 才结束，日志末行 `[window] 退出看门狗触发 → 强制结束进程`（说明退出挂起仍会偶发，看门狗兜住了单实例互斥量）；随后清 CDP env + 广播、正常启动 fluxhub 59788 + pet 53968（主窗响应，9222 无 LISTEN，boot.log 0 WARN/ERROR）。

## 二十八、桌宠右键菜单文案去括号说明 + 0.6.96 第 28 次同版本重建（2026-12-26 22:2x）

- 用户要求：桌宠右键菜单内容去掉多余的解释。
- 改动 `src/pet/PetApp.svelte`（仅文案，11 项菜单与全部处理函数不变）：
  - `锁定位置（点击穿透）` → `锁定位置`；
  - `大小：{SIZE_LABEL[size]}（点击切换）` → `大小：{SIZE_LABEL[size]}`；
  - `皮肤：{SKIN_LABEL[skin]}（点击切换）` → `皮肤：{SKIN_LABEL[skin]}`；
  - `配饰：{ACC_LABEL[accessory]}（点击切换）` → `配饰：{ACC_LABEL[accessory]}`。
- 未动：设置页「锁定位置（点击穿透）」与托盘文案、菜单项顺序/快捷键提示/开关态显示。
- 探针同步：`scripts/probe-pet.mjs` 三处断言改为新文案 + `!petApp.includes('（点击切换）')`、快捷键列表项改为 `<span>锁定位置</span>`，`probe:pet` **25/0**；`scripts/probe-windows-contract.mjs` 追加 PetApp 不含 `（点击切换）`/`（点击穿透）`，`probe:win` **241/0**。
- 门禁：`npm run check` ✓（built 5.70s）、`npm run build:pet` ✓（pet-shell/dist/index.html 85 KiB / gzip 28.70 KiB）、`release.ps1 -Version 0.6.96 -Bump none -SkipInstall` 全 PASS（含 probe:playlist、MSI 102.15 MiB）。
- 第 28 次产物：MSI 107,114,496 B（102.15 MiB）`7bce01198f88e93da5148d016745c46cb918c96227c54e92a7f84f0c52ea7fab`；`fluxhub.exe` 31,184,337 B `775346ee36002873c900e5cabb1d185b7723a0c200fd92610f4ee2cae2435516`；`fluxhub-pet.exe` 25,573,456 B `b26ad37023234de765362cd905ff181fbaade806450e7c24c6c53dff66597b97`。
- 真机：`user-install.ps1 -Msi` 覆盖安装全 PASS；explorer 快捷方式启动 fluxhub 62988 + pet 41844；右键桌宠截图 11 行：显示主界面/隐藏桌宠/锁定位置/关闭语音提示/关闭气泡提示/大小：大/皮肤：经典/配饰：蝴蝶结/桌面漫步：关/随软件开机自启/退出桌宠，括号说明已无（证据 `docs/ui-audit-0.6.41/verify-0.6.96/petmenu-clean/01-menu-clean.png`）。
- 备注：验证期间 `pet.log` 记录两次 `source=hotkey` 穿透切换（`passThrough=true` 6s 后 `false`，Ctrl+Alt+L 被触发），属外部热键/人工操作，非本次改动；最终状态 `pet.json passThrough=false`。
## 二十九、AI 链路与退出稳健性再优化：退出死锁根治 + ASR 确认起点对齐段首（末窗钳位防串段）+ 0.6.96 第 29、30 次同版本重建（2026-12-26 22:0x–23:1x）

> 编号说明：§二十八（桌宠右键菜单，第 28 次）为并行会话产出；本队两条构建在其之后，按时间顺序记为第 29 次（根因修复包）/ 第 30 次（钳位加固包，终版）。

### 一、调查（Vera，`.agent-runs/2026-12-26/task-001/investigation-report.md`）
1. **退出挂起根因（确定性死锁，不是偶发）**：只要退出时内嵌播放器处于 `Slot::Active`。`RunEvent::Exit`（main.rs:891-906）在主线程同步清理且不再泵消息：`player::shutdown → stop_locked(1330-1361) → p.host.close()(1342) → join 泵线程(364-369)`；泵线程退出循环后 `win::destroy_child(hwnd)`（player.rs:331）→ `DestroyWindow` 销毁属主线程的子窗，Windows 向父线程同步投递消息等应答 → 主线程在 `join` 等泵线程 = 死锁 → 2s 看门狗 `std::process::exit(0)` 强杀。独立 ctypes 实验：父线程停泵 3s 时 `DestroyWindow` 精确阻塞 3.001s 直到父线程恢复泵消息；日志佐证：`[tts] stop` 之后无 `[player] 已停止`、无 `[storage] 关库`，下次启动出现 `[audio_session] 启动收口未结束会话 1 条`。
2. **ASR 定稿大量走粗文本兜底根因（结构性）**：`asr::stream_prefix(wav, upto_ms)` 固定 `wav_window(wav, 0, ms_to_frames(upto_ms))`（asr.rs:1466-1473），返回**本窗口从 0 帧起的整窗全文**；`confirm_window` 却拿它与本段局部 `shown = mask_prefix(本段粗文本)` 做 `consistent_prefix` → 每窗只有第 1 段能对齐，其余 `usable=false → final_fallbacks++`。与第 27 次实测 `windows=10 segments=24 finals=23 fallbacks=13` 一一吻合（每窗首段 ~10 条成功、其余 13 条兜底）。真实 SenseVoice 夹具复现：`win_distinct3.wav`（3 段）baseline `finals=3 fallbacks=2 dropped=6`；按段起点切片后 `fallbacks=0`、调用数不变。
3. **8080 本地翻译后端**：`mark_healthy(false)` 无条件续期冷却（5s 探活 < 15s 冷却）+ `breaker_open` 在调用前短路 → 无每批浪费，仅启动后 <~0.8s 首批可能试一次 local（现实碰不到）；本轮不改 `backend_router.rs`。

### 二、改动（Max；仅授权文件）
- `windows-shell/src/player.rs`：新增 `static EXITING: AtomicBool = AtomicBool::new(false)`（~502）；`shutdown_from_app`（~2095）先 `EXITING.store(true, SeqCst)` 再 `shutdown(app)`；泵线程末尾 `#[cfg(windows)] if !EXITING.load(SeqCst) { win::destroy_child(hwnd); }`（~332-335，退出时窗口交 OS 随进程回收；非退出路径 `player_cmd stop`/切台/`disable` 不置位照常销毁）。2s 看门狗保留为其它未知挂起兜底。
- `windows-shell/src/asr.rs`：`pub(crate) fn stream_prefix(wav: &Path, from_ms: u64, upto_ms: u64)`：`a=ms_to_frames(from_ms); b=ms_to_frames(upto_ms); take=b.saturating_sub(a); take==0 → Ok("")；否则 wav_window(wav, a, take)`（~1465-1485）。
- `windows-shell/src/asr_stream.rs`：`StreamSlicer::seg_start_rel(idx)`（窗口相对段首，~401）；`PrefixRecognizer::prefix` / `SenseVoicePrefix` / 测试假件签名加 `from_ms`；确认循环（~745-787）：`let from = slicer.seg_start_rel(i)`；**M2 钳位** `next_from = if i+1<n { Some(slicer.seg_start_rel(i+1)) } else { None }`，`eff = match next_from { Some(nx) if nx > from && nx < bound => nx, _ => bound }`，`prev_eff` 去重但 `bi+1==nb` 末窗必调 `is_last=true`，`eff<=from` 跳过，调用 `prefix.prefix(&wav, from, eff)`（防 `end+456ms` 越过紧邻下一段起点把别段首词并进本段定稿）。
- `src-tauri/src/lib.rs`：补 `pub fn log(line: &str) { logfile::append(line); }`（只落盘不写 stderr；并行会话在 `player.rs:2071` 画中画代码里调用了未定义的 `fluxhub::log` 导致全仓编译失败，本队以最小加法接口解除阻塞，未改其 PIP 代码）。`elog!` 未动。
- 测试（Tess）：`player.rs::exiting_guard_skips_destroy_window_only_on_app_exit`（源码级锁 EXITING 默认 false / 守卫 / 先 store 后 shutdown，截掉 `#[cfg(test)]` 防自证）、`asr.rs::stream_prefix_empty_slice_returns_empty_without_engine`（(5000,5000)/(6000,4000) → Ok("")，(0,1000) 缺失文件仍 Err 防吞错）、`asr_stream.rs::seg_start_rel_is_window_relative_and_saturates`、`multi_segment_window_confirms_each_segment_from_its_own_start`（单窗口 3 段，from 去重 {0,4000,7000}、finals=3/fallbacks=0/dropped=0、各段 final 不含他段词）、`gap_under_confirm_pad_clamps_last_bound_to_next_segment_start`（段间 200ms<456ms：seg1 所有 upto≤3200 且至少一次==3200、不串段、fallbacks=0）。
- 探针（`scripts/probe-windows-contract.mjs`，CRLF）：本轮 check 锁 `EXITING` 守卫/`shutdown_from_app` 顺序、`mainRs.includes('player::shutdown_from_app(app);')`、`stream_prefix` 3 参签名/`wav_window(wav, a, take)`、`seg_start_rel`/`next_from`/`eff` 钳位/`prefix.prefix(&wav, from, eff)` 与 5 条新单测名。

### 三、审查（Ray：APPROVE，0 CRITICAL / 3 MAJOR / 7 MINOR）
- M1（前提未验证：泵线程退出时窗口清理是否也阻塞父线程）→ 由安装版播放中关闭实测关闭（3.03s/3.22s/3.24s 干净退出，无看门狗）。
- M2（对齐段首后新暴露串段风险）→ 已实现末窗钳位 + 回归单测（同上）。
- M3（main.rs 退出接线无断言）→ 探针已补 `player::shutdown_from_app(app);`。
- MINOR 留档：段已定稿后剩余 bound 仍调用（可后续 `if slicer.is_final(i) { break; }`，本轮未改）；`stream_prefix` 若 `from_ms` 超窗口时长会交 0 帧 WAV（可后续与 take==0 同短路）；live 夹具未断言多段/fallbacks；既有 `fluxdown` 测试偶发。

### 四、门禁（Vic）
- `cargo test --offline -- --test-threads=1`：393 tests → 4 次中 1 次 **378 passed / 0 failed / 15 ignored**；另 3 次 377 passed / 1 failed / 15 ignored，唯一失败为既有偶发 `fluxdown::tests::real_hls_download_with_local_ffmpeg_completes`（旧玩具 HTTP 夹具半包/连接中断；单跑 ×3 + 模块跑 + 失败后单跑共 5/5 全绿，`fluxdown.rs` 未改）。5 条新单测 4/4 次全部 ok。
- `npm run check` exit 0：794.50 kB / gzip 249.94（并行会话 PiP 前端增量 +9.71 kB，tsc 0 error）。
- `probe:win` **246/0**（含并行会话追加）、`probe:pet` 25/0、`probe:sync`/`probe:playlist` ALL PASS；真机夹具复跑 `FLUXHUB_ASR_FIXTURE=…win_distinct3.wav --ignored` 1 passed（13.43s）。
- 行尾：player.rs CRLF、probe CRLF、asr.rs/asr_stream.rs/lib.rs LF；Rust 源哈希在复审验证期间未变。

### 五、安装版真机实测（CDP 诊断；完测后已清 env 并正常重启）
- **第 29 次包（根因修复）**
  - 空闲关闭：3.03s 正常退出（无 `[player] 已停止`、无看门狗）。
  - 播放中 + 双轨/ASR 开：WM_CLOSE → 0.07s `主窗关闭` → 3.05s `farewell grace ms=3000` → 3.11s `[asr_stream] done gen=2 windows=5 segments=25 drafts=28 finals=25 calls=67 fallbacks=12` → 3.19s `[player] 已停止（引擎=mpv）` → 3.19s `[storage] 关库` → **3.24s 进程退出**；boot.log 无新增 `退出看门狗触发`（仅历史 1 条），无残留 fluxhub/mpv/ffmpeg。对比第 27 次同场景 6.48s 看门狗强杀、`[player] 已停止` 与关库均未执行。
  - NHK 直播约 5 分钟：`windows=5 segments=25 finals=25 calls=67 finalFallbacks=12`（兜底率 48%，第 27 次 57%；非首段 13/25 走前缀确认，修复前非首段 100% 兜底），`translated=18 / degraded=4`，截图 `verify-0.6.96/live-bilingual-run/ai28-run.png`。
- **第 30 次包（终版，含末窗钳位）**
  - NHK 直播约 3 分钟：运行中采样 `windows=4 segments=4 drafts=4 finals=4 calls=8 finalFallbacks=0 droppedFrames=0 translated=4 degradation=0 originalRenders=9`；关闭时 `[asr_stream] done gen=2 windows=5 segments=5 drafts=5 finals=5 calls=10 fallbacks=1`。
  - 播放中关闭：0.07s `主窗关闭` → 3.07s `farewell grace ms=3000` → 3.17s `asr_stream done` → `[player] 已停止（引擎=mpv）` + `[storage] 关库` → **3.22s 退出**；无新增看门狗，无残留进程。

### 六、产物
- 第 29 次：MSI 107,114,496 B（102.15 MiB）`79f78d3cde28fac07171614b38981a590b5aa422c0dadb3d6dfb5bec2bc1b0f9`；`fluxhub.exe` 31,183,382 B `4280f9800f493e285ef70091f8f4a545b97d41c9da41147ad06506a83ff0ff10`；`fluxhub-pet.exe` `cf6ebfc6633c273fc1efc730562247a8139d09f36a9847fa5fdaee70aa0ff013`。
- 第 30 次（终版，已安装）：MSI 107,110,400 B（102.15 MiB）`86ecbd690e5a1c9e6054e8ea6ca20cc6b1d392be70b5003e2ed64566f9d7e9b9`；`fluxhub.exe` 31,134,183 B `f3549ec6c7bd96b9734bdf6de361d4ae6b6e322722dadbcd3991916f176e4273`；`fluxhub-pet.exe` 25,573,456 B `c8e4a522245f348043ebe0fbe7b10d7813d56b994f93f85c698e271fc17a5625`。该包同时打入了并行会话尚未交付的 PiP/前端改动（`npm run check`/探针均绿），交付前已如实告知。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 并广播；正常启动 fluxhub 40468 + pet 54624（主窗标题 FluxHub、Responding=True），9222 无 LISTEN，boot.log 本次会话 0 WARN/ERROR。

### 七、遗留
1. 本机 8080 仍无 Hy-MT3（本地翻译通道不可用，全走在线兜底，已有冷却续期不再白等）。
2. NHK 混合语言/极短句场景残余兜底（第 29 次 12/25 兜底、`droppedFrames=27` 因 VAD 段首偏移或粗 SRT 与纯文本假设分歧）；第 30 次时段每窗仅 1 段 4/4 定稿 0 兜底，后续可在快语速新闻场景再观察。
3. `fluxdown::tests::real_hls_download_with_local_ffmpeg_completes` 既有偶发（玩具 HTTP 夹具半包）待加固。
4. 并行会话的画中画/PIP 改动不在本队任务范围，本轮仅补了其缺失的 `fluxhub::log` 编译接口；其功能/交互需另行验收。

---

## 三十、播放器界面电视盒子化：图标化控制条居中 + 左栏分组媒体库/遥控焦点 + 悬停互斥 + 调台横幅/直播红点/交互 OSD + F1–F4（2026-12-26 23:0x–23:5x，0.6.96 同版本重建）

### 1. 控制条：两排三区、图标化、两侧按钮向中间靠
- 上排进度行（`seek-row`）保留给点播；直播（`liveNow = isLiveSource(activeUrl)`，按协议/扩展名判定）整行不渲染，`.controls.no-seek` 单行居中。
- 下排 `left / center / right` 三区：主键（播放/暂停）居中放大；两侧按键组向中间靠拢（`.side.left { justify-content: flex-end }` / `.side.right { justify-content: flex-start }`，`.center-act` 留 12px 间距）。
- 右翼改纯图标 `.ct-btn`（`title`/`aria-label` 提示）：画中画（壳 `pip` 420×266 置顶小窗，`player:pip`）、倍速循环（`SPEED_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2]`，壳 `EngineCommand::Speed` + `Snapshot.speed`）、流信息（`dwidth/dheight/container-fps/video-codec/audio-codec/demuxer-cache-state` → 编解码短名 H.264 / AAC、硬解、丢帧、缓存秒数）、AI 单键（星形图标 + 已开圆点/错误红边；展开 banner 槽 5 键工具条：双语/转译/双轨/识别/配音，各带内联 SVG）、全屏；倍速显示实测回读值 `1×`/`1.25×`。
- 音量条竖放（`.vol { writing-mode: vertical-lr; direction: rtl; width: 18px; height: 34px }`）；`TrackSelect` 音轨 `lang` 中文化（jpn→日语/eng→英语…），下拉经 `onPanelToggle` 并入 `videoCovered`（隐藏视频子窗但不暂停），修掉 Tab 关闭漏通知。

### 2. 左栏媒体面板（频道 / 本地文件 / 收藏 / 最近观看）
- 桌面停靠左侧 300px，`stage` 收缩并重报 `player_area`；窄屏改底部浮层并计入 `videoCovered`。
- 频道页加电视盒子式分组：左侧分组列（`全部 + 后端 groups` 计数）+ 右侧频道列表（`drawerChannels` 按组过滤；列表 key 用 `url#序号`）。本地文件（`local_scan` 目录/单文件扫描）、收藏（`favoritesStore` localStorage 上限 300）、最近观看（`watchStore`，首帧后 `seek` 续播）。
- **真机抓到的两个白屏/裁切问题已修**：① `{#each channelItems as it (it.id)}` 在 `id` 重复/缺失时抛 `each_key_duplicate`，面板打开即崩只留空 stage → 频道/收藏/最近观看全部改 `({url}#序号)` key；② `.md-tabs` 作为列 flex 子项被压缩到 23px、标签文字被裁 → `flex: 0 0 auto`（实测 45px）。抽屉打开时（≥768px）横幅槽 `padding-left: 300px`，调台横幅仍居中于视频区。
- **遥控焦点模型（三段横向、各自纵向）**：`panelZone = 'tabs' | 'groups' | 'list'` + `listIdx`/`groupIdx`（`drawerGroup` 派生）。打开默认落 `list` 并定位正在播的频道（`.kb` 焦点环，与 `.on` 当前播放底色区分）。标签栏 `←/→` 切分类、`↓/OK` 进内容（频道→分组列，其他→列表）；分组列 `↑↓` 换组即时过滤并回列表第 1 行、`→/OK` 进列表、`←` 回标签栏；列表 `↑↓` 循环选台、`Enter/Space` 起播（原地 load，不退出面板）、`←` 退分组/标签栏；面板打开期间播放器快捷键整体让位，`F1/Esc` 收起；本地路径输入框内不劫持按键。
- **面板与控制条互斥（桌面 ≥768px）**：`.player.drawer-open` 网格改三行 `56px minmax(0,1fr) auto` 且 `.controls { display: none }`，控制条高度让给画面；面板展开不自动隐藏（`canAutoHide` 加 `!drawerOpen`）。控制条可见 = 面板必已收起。
- **鼠标悬停**：左缘 `clientX ≤ 8 && y > 56` 呼出（`drawerByHover`），离开面板右缘 +12px 自动收起；按钮 / F1 打开为固定态（鼠标移开不误收，直到再按按钮/F1/Esc）。触摸与窄屏不启用悬停。

### 3. 直播、调台 OSD、沉浸、F1–F4
- 直播徽标 `.v-pill.live` 实心红点 `.live-dot` 仅播放中 `live-blink 1.2s` 闪烁（尊重 reduced-motion）；`isLiveSource` 按协议/扩展名判定（http 无扩展名=直播，mp4/mp3 等=点播）。
- 电视盒子式调台横幅 `.banner.ch-osd`：大号 `当前/总数` + 当前频道名 + 「下一个 N 频道名」（末尾回绕），`step()` / 抽屉起播 / 遥控 `player:track` 触发，2.8s 自动收；频道号 `--fs-20/700`。
- 交互 OSD：`remote.ts FEEDBACK_TEXT` 增 toggle/seek/speed/fullscreen/pip/favorite/ai——播放/暂停、快退/快进、倍速、全屏、画中画、收藏、AI 条均回显在 banner 槽；控制条软失败只闪 `ctrlErr`。
- 沉浸自动隐藏：播放中空闲 3s 隐藏顶栏/banner/控制条，画布铺满整窗；`pointermove/pointerdown/keydown` 唤回；抽屉/横幅/AI 条/流信息/选轨菜单/画中画/窄屏不自动隐藏。空 banner 槽 `min-height: 0` 塌为 0 高度。
- 视频区单击/双击/滚轮由壳 `PointerGate`（`player.rs`）处理：单击延迟 300ms 等双击窗后 `toggle`（播放↔暂停），双击 `fullscreen`，滚轮音量 ±5%，有单测。
- 遥控 F1–F4（PlayerView `onKey`，电视盒子习惯）：**F1 媒体库**（开/收，焦点进面板）、**F2 收藏当前**（星标同步 + OSD 已收藏/已取消）、**F3 AI 字幕工具条**（双语/转译/双轨/识别/配音 + OSD）、**F4 全屏**（初版为「返回」，因遥控器自带返回键重复，已改为全屏/退出全屏；见 §三十一）。

### 4. 门禁与真机验收
- `npm run check` 821.72 kB；`probe:win` **255 / 0**（新增：抽屉 key、`.md-tabs` 不收缩、分组列表/焦点三段断言、`.player.drawer-open .controls display:none`、悬停进出阈值、F1–F4 与 OSD 文案）；`probe:playlist` ALL PASS；`build:pet` 85 KiB。
- 最终产物：MSI 107,122,688 B `0E5A35D4…C324A407A`；exe 31,140,327 B `741DFBDE…08B9E23E88`；pet 25,573,456 B `655ED1F4…B4A5071064`。
- CDP 真机（1120×700@1.25，证据 `verify-0.6.96/player-box/result.json`、`01…07-*.png`）：F1 开面板 → `drawer-open`、controls `display:none`、抽屉 301×644 / 舞台 819×644、tabs 45px、分组 11 项（全部63/央视18/地方14/卫视12/国际新闻6/纪录探索4/多语新闻3/CGTN2/财经新闻2/综合1/音乐时尚1）；焦点 初始 `1 CCTV-2 财经` → ← 分组 `全部 63` → ↓ `央视 18`（18 行）→ → ↓ `2 CCTV-2 财经（备用）`；悬停左缘呼出、移到 800px 收起且 controls 回 grid；F3 AI 条 5 键、F2 收藏 `aria-pressed false→true`（F4 后改为全屏，见 §三十一）。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`（ctypes 广播 `WM_SETTINGCHANGE/Environment`）→ explorer 重开 → 9222 关闭、boot.log `setup ready`、0 WARN/ERROR。中间重建包（MSI `363CC9C0…`、`BB95F4C2…`）已被最终包覆盖。


## 三十一、F4 改全屏 + 收藏星标从顶栏移到播放列表每行右侧（2026-12-27 00:0x–00:1x，0.6.96 同版本重建）

- **F4 = 全屏/退出全屏**（遥控器自带返回键，F4「返回」重复）：`onKey` 顶部先判 F4（输入框内不劫持）→ `toggleFullscreen()`（带 OSD「全屏/退出全屏」）；面板打开时 F4 也生效且面板保持展开。面板收起只由 `F1` / `Esc` / 遥控器返回键（`back` 三级）负责；旧「抽屉→全屏→退出播放」链路删除。
- **收藏星标移出播放页顶栏**：`PlayerView` 顶栏删掉星标按钮（保留 媒体库 / 说明 / 手机全屏；遥控 F2 仍可收藏当前并在 OSD 回显），收藏夹空态文案指向「播放列表」行内星标。
- **播放列表每行右侧常显星标**（`PlaylistImport.svelte`）：行第四列改 `auto`（`.racts` = 星标 28×28 + 播放按钮），`$favorites.some(f => f.url === item.url)` 决定 `.on` 实心高亮（`var(--accent)`），`aria-pressed` + `aria-label` 收藏/取消收藏，点击 `stopPropagation` 不改选中行，切换写 `favoritesStore`（localStorage `fluxhub.player.favorites`，全站共用，媒体库「收藏」tab 实时反映）；手机选中态列模板同步补 `auto` 列。
- 门禁：`npm run check` 822.59 kB；`probe:win` **256 / 0**（新增行内星标断言 + 顶栏无星标断言，更新 F1/F4 断言）；`probe:playlist` ALL PASS。
- 最终包：MSI 107,114,496 B `15902A5704302D9AE25A1B5DB3AF2737E211847DA82E0613221E3260BEBB1418`；exe 31,140,272 B `50D65CA9B56C37021698FD1D19600C4248D0011B0E3B97175812DD6204532906`；pet 25,573,456 B `3426B2259A3A5F5F6C8E5D45B5AE7FA5353A8804979636E7F7C7A055AFDBB462`。
- CDP 真机（1120×700）：播放页顶栏按钮 = 关闭播放/媒体库/说明/切换全屏（无收藏）；F4 全屏 `全屏→退出全屏→全屏`；面板开时 F4 仍切全屏且 `drawer-open` 保持、控制条保持 `none`，F1 收起恢复；播放列表行 `.racts` 含 `.fav-btn`（28×28，已收藏色 `rgb(66,133,244)` 实心，未收藏空心描边），点第 2 行星标 `aria-pressed false→true`、localStorage 增项、行选中态不变，再点还原；证据 `verify-0.6.96/player-box/08-playlist-row-fav.png`。
- 收尾清 User env + 广播 → explorer 重开：9222 关、boot.log `setup ready`、0 WARN/ERROR。


## 三十二、本地离线翻译服务（llama-server @8080）随宿主自动启停：启动加载、退出停止（2026-12-27 00:1x–00:4x，0.6.96 同版本重建）

背景：用户明确「默认使用本地模型，在线模型兜底。所以随软件启动，本地模型加载，软件退出，本地模型停止」。此前本地翻译靠手动开终端跑 `D:/llama.cpp/start-local-translate.ps1`；应用端 `default_local_cfg()` 早已指向 `http://127.0.0.1:8080/v1/chat/completions`，只差生命周期。用户同时指示 whisper **不要下载**（本轮未下载任何模型）。

- **新增 `windows-shell/src/local_translate.rs`**（LF）：`setup` 后起后台线程；`port_in_use(8080)` **或** `process_running("llama-server.exe")` 任一成立即视为已有实例 → 打 `[local-translate] 127.0.0.1:8080 已在运行（外部实例：不接管、退出时不停止）` 返回。进程名检查是实测补的：llama-server 加载模型要几秒、端口在加载完成才 bind，只看端口会让「脚本手动启动 + 应用自动拉起」在加载窗口期各起一个（llama-server 开了地址复用，两个同时 LISTENING 8080、多占约 4 GB 显存，真机复现后修复）。否则以与脚本逐项相同的参数拉起：`-m D:/llama.cpp/models/Qwen3-4B-Instruct-2507-Q5_K_M.gguf --host 127.0.0.1 --port 8080 -c 8192 -ngl 99 -fa on -ctk q8_0 -ctv q8_0 -np 1 --jinja --temp 0.2`，`CREATE_NO_WINDOW` 不闪黑框，stdin 空、stdout/stderr 追加到 `%LOCALAPPDATA%/fluxhub/local-translate.log`（超 4 MiB 轮清），并 `pet_ipc::assign_to_job(&child, pid, "local-translate")` 放进宿主 Job（`KILL_ON_JOB_CLOSE`，宿主崩溃或被强杀时内核一并回收）。
- **多模型解析**：`FLUXHUB_LLAMA_MODEL` 显式指定优先；未指定时用默认 Qwen3-4B（目录里另有 `Hy-MT3-1.8B-StreamRevise-Q4_K_M.gguf`，不写死单文件），默认文件缺失则 `pick_model` 取 `models/` 下字典序第一个 `*.gguf` 并打日志说明所选模型。环境覆盖：`FLUXHUB_LOCAL_TRANSLATE=0/false/off/no` 关闭自动拉起（仍可手动跑脚本）；`FLUXHUB_LLAMA_SERVER/ MODEL/ PORT/ NGL`，其中 `NGL=0` → `-ngl 0 -fa off` 即 CPU 模式（等价脚本 `-NoCuda`）。
- **`pet_ipc.rs`**：`assign_to_job(child, pid, tag)` 加日志前缀参数（`pet` / `local-translate`），桌宠与本地翻译共用同一宿主 Job；`spawn_pet` 调用改为 `assign_to_job(&child, child.id(), "pet")`，桌宠日志逐字不变。
- **`main.rs`**：`mod local_translate;`；`setup` 在 `pet_ipc::spawn_pet()` 之后调 `local_translate::spawn_service();`；`RunEvent::Exit` 在 `pet_ipc::shutdown()` 之后调 `local_translate::shutdown();`——只 `kill + wait` 宿主自己拉起的那个子进程（`static CHILD`），外部手动实例绝不误杀；强杀/崩溃路径交给 Job。
- **单测 7 条**（`local_translate::tests`）：`args_match_start_script_defaults`、`cpu_mode_sets_zero_layers_and_flash_attention_off`、`invalid_env_values_fall_back_to_defaults`、`disabled_values_are_recognised`、`picks_default_model_else_first_sorted_gguf`、`process_running_sees_child_by_exe_name`、`port_probe_detects_listener_and_free_port`。
- **门禁**：`local_translate` 7/7；`probe:win` **257 / 0**（新增自动启停接线/参数/Job/外部实例/多模型兜底断言）；`probe:pet` 25/0；`npm run check` 822.59 kB；`release.ps1` 5 步全 PASS。
- **真机验收**（安装 00:36 构建；脚本 `verify_lifecycle.py` / `verify_external.py`，输出在 `.tmp-verify/local-translate-autostart/`）：
  1. 双击桌面快捷方式：3.9 s 主窗起来，7.6 s 内 `llama-server.exe` 自动拉起（仅 1 个实例）、`/health` 200；按应用同款请求（model=`Hy-MT3-1.8B-StreamRevise`，注意 llama-server 忽略 model 字段）译文「本地模型与应用程序一起启动和停止。」predicted 231 ms；boot.log 有 `[local-translate] spawned pid=… model=…Qwen3-4B… ngl=99 port=8080` 与 `[local-translate] job assigned pid=… kill-on-host-exit`。
  2. WM_CLOSE 关主窗：5.57 s 内 fluxhub / 桌宠 / llama-server 全部退出、8080 释放、`/health` 连接失败；boot.log 有 `[local-translate] stopped pid=… (host exit)`、`[player] 已停止（引擎=mpv）`、`[storage] 关库`。
  3. 外部实例：先手动跑脚本起 llama-server（PID 62312）→ 再开应用只打「已在运行（外部实例：不接管、退出时不停止）」、全程仍只有 1 个 `llama-server.exe` → 关应用后 62312 仍在、`/health` 200。
  4. 强杀路径：验证中途并行会话强杀宿主（boot.log 无退出回调），Job 关闭同步回收 llama-server，无残留、8080 释放。
- 未做/说明：whisper 未下载（用户 00:20 明确「不要下载」）；ASR 仍为本机 FunASR SenseVoice 按需拉起（非常驻）；应用路由未改（直播已 local→online 兜底，点播维持既有 online→local 回落）。
- 产物（00:36 构建 / 00:37 安装）：MSI 107,130,880 B `400041c25b44066f3261332903b0fc4589f0f76ef014c4a1cf4f6e2bf435e089`；构建 exe 31,202,711 B `74c1e3eb02bdae905a7bc260400158288b8d161434aaa9ca1b6dab69541d3b2b`；安装 `fluxhub.exe` `f66b3b2fa08509ef3b4b2d5d003b11bf34aa9f7466a5d63f858a2ce1fc1dd0f0`；`fluxhub-pet.exe` 25,573,456 B `a544e2d8002a849980ca8e769dafb1a94ff71ef95392e79afd110e96ec6595e9`。
- 备注：本节点与并行会话（§三十/§三十一 播放器界面）交错发布，安装包内含其前端改动（check 822.59 kB）。


## 三十三、手机端（≤767px）两处网格修正：播放列表行第 4 列 40px→auto + 底部浮层抽屉打开时收起控制条（2026-12-27 00:2x–00:5x，0.6.96 同版本重建）

- 用户「手机端的网格布局也截图给我看」→ CDP 手机视口 390×844@2x（`Emulation.setDeviceMetricsOverride mobile:true` + touch 模拟，`hover:none` 生效）截图 + 实测几何，发现两处问题：
  - **播放列表未选中行星标/播放按钮溢出压标题**：手机断点 `.row` 第 4 列写死 `40px`，而 `.racts`（收藏星标 28 + gap 4 + 播放按钮 52）实际 84px → 向 title 列溢出 44px，`.fav-btn` 左缘 279.6 压住 `.tt` 右缘 316.6（重叠 37px；本次 16 条短标题无碰撞，长标题会从星标底下穿过去）。改 `@media (max-width:767px) .row` 第 4 列为 `auto`（选中行原本就是 `auto`）：未选中 `20px 28px 188.2px 84px`，标题右缘→星标左缘 gap 122/96px、overlap 0；选中行 `20px 28px 244.2px 28px`（高度 97px 展开态）不变。
  - **手机底部浮层媒体库与控制条重叠**：手机抽屉是底部浮层（`position: fixed; bottom: 0; height: min(64vh,540px)`，实测 [0,303,390,541]），而「面板开 → 控制条隐藏」的 `.player.drawer-open .controls{display:none}` 只写在 `@media (min-width:768px)` → 390 宽时 controls（y 264–328）被抽屉盖去下半、暂停键在上沿露出半截。在 `@media (max-width:767px)` 补 `.player.drawer-open .controls { display: none; }`；实测 drawer-open 时 controls `display:none`。
- 探针：`probe:win` 新增手机未选中行 `auto; column-gap: 7px` 断言 + drawer-open `.controls` 规则计数 === 2（桌面一段 + 手机一段）断言；**257 / 0**；`npm run check` 822.67 kB；`probe:playlist` ALL PASS。
- 手机端证据（`docs/ui-audit-0.6.41/verify-0.6.96/player-box/mobile/`，390×844 dsf2）：`m1-playlist.png`（空态）、`m2-playlist-rows.png`（修复前列表行，含已收藏实心星标 + 选中行展开「复制地址/播放」）、`m3-player.png`（手机播放页：44px 顶栏 / 16:9 stage 220px / 直播无进度行 → 控制行单列 `"center"` 48px 暂停键 / pinfo 516px）、`m4-drawer.png`（修复前抽屉，暂停键半截）、`m5-playlist-fixed.png`、`m6-drawer-fixed.png`（修复后）；`result.json` 增 `round33_mobile_fix`。
- 产物（00:37:57 构建 / 00:39 安装；与并行会话 §三十二 本地翻译自动启停共用同一安装包）：MSI 107,130,880 B `702ec748c2acca2ccbe5b5b064efe501f16b058a4eab881973b17563822e8dfa`；安装 `fluxhub.exe` 31,202,711 B `f66b3b2fa08509ef3b4b2d5d003b11bf34aa9f7466a5d63f858a2ce1fc1dd0f0`；`fluxhub-pet.exe` 25,573,456 B `a544e2d8002a849980ca8e769dafb1a94ff71ef95392e79afd110e96ec6595e9`。
- 收尾：清 User env + 广播 → `Start-Process explorer.exe <快捷方式>` 重开：9222 关、boot.log `setup ready`、0 WARN/ERROR、桌宠随启。**踩坑**：直接 `Start-Process '<lnk>'`（不经 explorer.exe 作参数）会复现白板卡在建窗（boot.log 停 `[announce] action=Config`、无 `[window] setup begin`、无 pet），杀进程改 `Start-Process explorer.exe -ArgumentList <lnk>` 即正常。


## 三十四、双本地模型并行：翻译 8081 Hy-MT3-1.8B + 通用 8080 Qwen3-4B（2026-12-27 06:3x–06:4x，0.6.96 同版本重建）

用户问「Hy-MT3 能当翻译助手一起用吗」并要求「按方式 B 实现，两个端口都加上」：此前宿主只自启 8080 Qwen3-4B，而翻译路由请求里 model 写的是 `Hy-MT3-1.8B-StreamRevise`（llama-server 忽略 model 字段），实际翻译由 Qwen 兼任；同机另一个专用翻译模型 `Hy-MT3-1.8B-StreamRevise-Q4_K_M.gguf` 一直闲置。实测同一套应用提示词：Hy-MT3 单句 61–130ms、4 句 JSON 批 324ms；Qwen3-4B 单句 115–247ms、批 765ms，且 Hy-MT3 译文更贴切。方案：两个 llama-server 同时常驻、随宿主启停，翻译走 8081 Hy-MT3，AI 摘要/EPG/语音语义/桌宠对话等 aux 走 8080 Qwen3。

- **`local_translate.rs`**：`LaunchSpec` 增 `ctx`；`build_args` 的 `-c` 取 `spec.ctx`（通用 8192；翻译 4096 足够短句批，省显存）。新增 `DEFAULT_MT_MODEL`（`D://llama.cpp//models//Hy-MT3-1.8B-StreamRevise-Q4_K_M.gguf`）、`DEFAULT_MT_PORT=8081`、`DEFAULT_MT_CTX=4096`、`resolve_mt()`/`FLUXHUB_LLAMA_MT_MODEL/MT_PORT/MT_CTX`（另有 `FLUXHUB_LLAMA_CTX`）。`spawn_service` 先按进程名判外部实例（已有 `llama-server.exe` 则 8080/8081 都不拉起、只打日志「外部实例：不接管、退出时不停止」）；否则 `spawn_checked("general", …)` + `spawn_checked("mt", …)`，端口已有监听逐个跳过；两端口相同、或通用兜底模型与 Hy-MT3 相同时跳过 MT 并打日志。两个子进程都 `CREATE_NO_WINDOW`、入宿主 Job（`assign_to_job(..., "local-translate")`），日志分别落 `%LOCALAPPDATA%\fluxhub\local-translate.log`（通用）与 `local-translate-mt.log`（翻译），各自 >4 MiB 轮清；`CHILDREN: Mutex<Vec<Child>>`，`shutdown()` 逐个 `kill+wait` 并打 `stopped pid=… (host exit)`。
- **`backend_router.rs`**：`default_local_cfg()` 改为 8081 `Hy-MT3-1.8B-StreamRevise`（`FLUXHUB_LLAMA_MT_PORT` 可覆盖）；新增 `default_aux_local_cfg()` → 8080 `Qwen3-4B-Instruct-2507-Q5_K_M`（`FLUXHUB_LLAMA_PORT` 可覆盖）。`Router` 增 `aux_local: Option<B>` 与 `with_aux_local(aux)` / `aux_backend()` / `aux_local_cfg()`；`route_aux_inner` 的本地兜底改走 `aux_backend()`（即 8080 Qwen）；`prod()` 同时挂 `local-hymt3`(8081) 与 `local-qwen3`(8080)；`spawn_health_probe` 每轮同时探两个本地端口并各自 `mark_healthy`；`status()` 增 `auxLocal` 字段（`breakers` 里两个本地通道都可见）。翻译 `cache_key` 用 `local-hymt3` 8081 cfg，aux 用 `local-qwen3` 8080 cfg，缓存命名空间与 D8 分区不变。
- **`ai_voice.rs`**：`local_cfg()` 的默认回退由 `prod().local_cfg()` 改为 `prod().aux_local_cfg()`——语音语义与桌宠对话（`pet_talk::converse` 复用此函数）走 8080 通用模型，不再被翻译小模型接走；用户若在 `com.acme.translate` 配了本机回环端点仍优先。测试 `semantic_key_is_normalized_and_namespaced` 的 voice/summary 键改用 `default_aux_local_cfg()`、mt 键用 `default_local_cfg()`。
- **`asr.rs`**：两条 `#[ignore]` 真机测试端点/说明由 8080 改 8081（Hy-MT3 专用口）。
- **测试**：`local_translate` 8 条（新增 `mt_defaults_are_hymt3_on_8081_with_compact_context`；`cpu_mode…` 测试端口 8081→8082 避免与 MT 默认端口重名）；`backend_router` 新增 `dual_local_endpoints_default_to_mt_and_general_ports`、`aux_uses_general_model_while_translation_uses_mt_model`（验证 aux 只打 8080、翻译只打 8081、`status` 含 `auxLocal`、未挂 aux 时兼容退回 local）。全量 `388 passed / 0 failed / 15 ignored`；`probe:win` **258 / 0**（local_translate 与双端口路由断言）；`probe:pet` 25/0；`probe:sync`/`playlist` ALL PASS。
- **真机验收**（安装 06:37 构建，CDP 驱动应用内 host_command；日志 `.tmp-verify/local-translate-autostart/`）：
  1. 双击桌面快捷方式：约 8s 内两个 `llama-server.exe`（general 8080 Qwen3-4B ctx 8192、mt 8081 Hy-MT3 ctx 4096）同时起来，`/health` 双 200；boot.log 有两条 `spawned role=… port=…` 与两条 `job assigned`；显存占用 5334 MiB / 6144（空载剩 622 MiB）。
  2. `translation_route`（live/auto 单句）→ `backend=local-hymt3`，译文「晚上好，欢迎收听新闻。」，456ms；live 批 4 句 → 337ms、1 条缓存命中 + 3 条 hit，译文正确；movie/local 单句 → 138ms。`ai_status.translation`：`local=local-hymt3`、`auxLocal=local-qwen3`，breakers `local-hymt3` / `local-qwen3` / `online-openai` 均 healthy。
  3. 语音语义兜底 `ai_voice_request`（「我觉得电视声音有点太大了，帮我弄小一点」）→ `source=semantic`、`action=volume_down`、置信度 0.95；通用实例日志对应出现 215 prompt tokens 的请求，证明确实走 8080 Qwen，而非 8081 Hy-MT3。
  4. WM_CLOSE 关主窗：9s 内 fluxhub / 桌宠 / 两个 llama-server 全部退出、8080+8081 释放，boot.log 有两条 `[local-translate] stopped pid=… (host exit)`、`[storage] 关库`，无看门狗日志。
- **产物**（06:38 构建 / 06:39 安装）：MSI 107,151,360 B `d34fff9bb731b8571af99dba963c0c7ab6f8f5aca67ede31bdd1236b079c1166`；构建 exe 31,281,541 B `edbd6c98b6b1f3a6baf3ad15af6e0ff27e44c4c60c208b13045986756c77408c`；安装 `fluxhub.exe` `a6e14dea79e0ae7253a015496d0878d9422e826718ff5e8d85b63ac8e50f2be4`；`fluxhub-pet.exe` 25,573,456 B `23b9f4b6ab63921643a52e0148eb34889030fb132e07ecbd3be9e7df344c5d2e`。
- **说明**：`start-local-translate.ps1` 仍只手动起 8080 Qwen 单个实例（用户手动跑脚本时应用检测到 `llama-server.exe` 就不接管、两个端口都不会自动拉起；如需手动双实例，另起 8081 Hy-MT3 `-c 4096` 即可）。显存偏紧提示写进答复：双模型空载剩 ~0.6 GiB，若播放硬解 4K 紧张可把 `FLUXHUB_LLAMA_CTX` 降到 4096 或 `FLUXHUB_LLAMA_MT_CTX` 降到 2048。

## 三十五、本地模型回到单模型：双击桌面图标只拉起 8080 Qwen3-4B（2026-12-27 07:0x 构建/安装，0.6.96 同版本重建）

用户看过 §三十四 双模型后要求「要双击桌面图标拉起单模型」：双实例空载已占 5334/6144 MiB（仅余 ~0.6 GiB），4K 硬解放不下；因此把自动拉起改回 8080 Qwen3-4B 单实例（翻译与 aux 共用），Hy-MT3 不再自启（模型文件仍在 `D://llama.cpp//models//`，手动可起）。

- **`local_translate.rs`**：删 `DEFAULT_MT_MODEL` / `DEFAULT_MT_PORT` / `DEFAULT_MT_CTX` / `resolve_mt()` / MT 日志与 `spawn_checked("mt", …)` 分支，`spawn_service` 只 `spawn_checked(&general)`；`spawn_checked` / `log_path` / `open_log` / 日志文案去掉 role；保留外部 `llama-server.exe` 检测（`process_running`，防脚本手动起时端口未 bind 的竞态）、`port_in_use`、宿主 Job 回收、`shutdown()`、env 覆盖（去掉 `FLUXHUB_LLAMA_MT_*`）。测试 8 条：新增 `single_model_mode_only_spawns_qwen3_on_8080`（断言 `spawn_checked(&general)`、无 `resolve_mt` / `DEFAULT_MT_PORT` / `local-translate-mt.log`；用 `format!("resolve{}", "_mt")` 拼接避免 `include_str!` 自命中），删 `mt_defaults_are_hymt3_on_8081_with_compact_context`。
- **`backend_router.rs`**：删 `aux_local: Option<B>` / `with_aux_local` / `aux_backend` / `aux_local_cfg` / `default_aux_local_cfg` / `status.auxLocal` / 双口健康探测；`default_local_cfg()` 改为 `http://127.0.0.1:{FLUXHUB_LLAMA_PORT|8080}/v1/chat/completions` + `Qwen3-4B-Instruct-2507-Q5_K_M`；`prod()` 单本地后端 `local-hymt3`（通道名沿用历史）；`ai_voice.rs` `local_cfg()` 回退改回 `prod().local_cfg()`；`asr.rs` 两条 `#[ignore]` 真机测试端点改回 8080 Qwen3。新测试 `single_local_endpoint_defaults_to_qwen3_on_8080_for_aux_and_translation`（aux 与翻译同落一个实例、`status` 无 `auxLocal`、`local_cfg().endpoint` 为 8080）。
- **`scripts/probe-windows-contract.mjs`**：local-translate 断言切到单实例（`spawn_checked(&general)`、无 `resolve_mt` / `DEFAULT_MT_PORT` / `local-translate-mt.log` / `spawn_checked("mt"`、`single_model_mode_only_spawns_qwen3_on_8080`），新增「single local model 8080 Qwen3 serves translation and aux (no 8081 Hy-MT3 autostart)」；**probe:win 258 / 0**。
- **门禁**：`local_translate` 8/8；`probe:pet` 25/0；`npm run check` 822.67 kB；全量 `cargo test --offline -- --test-threads=1` → **386 passed / 1 failed / 15 ignored**，唯一失败为既有偶发 `fluxdown::tests::real_hls_download_with_local_ffmpeg_completes`（单跑 5/5 通过）；release 5 步 PASS。
- **真机**（安装版，`Start-Process explorer.exe FluxHub.lnk`）：14s 内 fluxhub + 桌宠 + **仅 1 个** `llama-server.exe`（`--port 8080 -c 8192 -ngl 99 -fa on …Qwen3-4B…`），8080 监听、8081 无监听；boot.log 仅一条 `[local-translate] spawned pid=20016 … port=8080` + `job assigned`；空载显存 4031/6144 MiB；CDP `translation_route`（4 句未命中缓存、`backend=local`）→ `backend=local-hymt3`、4 句中文译文正确；`WM_CLOSE` 关主窗后 `[local-translate] stopped pid=20016 (host exit)`、进程与 8080 端口全清。
- **产物**（07:07 安装 / 07:08 构建）：MSI **107,130,880 B** `9b58a3999743e1e3c7e38670c130642ba3ed727936b02198ce37fef6541df323`；构建 exe 31,146,583 B `5029068c8549f56b9d5d41feb9c0a31f6af6d6476cfbe98e56937e74e8469c16`；安装 `fluxhub.exe` 31,146,583 B `a2232624dfb85d94465dbe6d097369b3f8de32d2060c90eec198813575c21a88`；`fluxhub-pet.exe` 25,573,456 B `ce865ffc6897d516a808e7a94f776411f7671334fe065ac7fdad0f6e43aa47d8`。
- **说明**：本节取代 §三十四 的双模型自动拉起；`start-local-translate.ps1` 手动脚本仍只起 8080 Qwen，手动起了 `llama-server.exe` 时应用视为外部实例不接管、退出不杀。

## 三十六、4K 硬解显存复测：4K60 HEVC 10-bit（d3d11va）+ 本地翻译并发，峰值 ~5.0/6.14 GiB 不爆显存（2026-12-27 12:1x）

用户「再测一下 4K 硬解，看会不会爆显存」（背景：§三十四 双模型空载 5334 MiB 放不下 4K 硬解；§三十五 已回单模型）。测试：桌面快捷方式启动单模型（应用+桌宠+Qwen3-4B 空载 4031–4036 MiB），CDP `play_open` 内嵌播放自产 4K 样片（ffmpeg `hevc_nvenc` Main10 p010le 3840×2160，60fps 20s 142,847,164 B ≈57 Mbps / 30fps 30s 131,561,753 B；夹具在 `.tmp-verify/4k-hwdec/`），`player_state` 轮询 + `nvidia-smi` 每 0.4s 采显存/利用率。

- **4K60 纯播放**（`open60.js`）：`hwdec=d3d11va`、`vo=gpu`；mpv.log `Using hardware decoding (d3d11va)` + `VO: [gpu] 3840x2160 d3d11[p010]`；首帧 2237 ms（`playback-restart`，无像素回读）；position 450→14516 ms 持续推进，`dropped=0` 全程；20s 正常到结尾（`[player] 播放到结尾` → `finished playback, success`）。显存峰值 **5019 MiB / 6144**（基线 4031 → +988 MiB，余量 1125 MiB），GPU 利用率 40–48%。
- **4K30 纯播放**（`open30.js`，30s 片）：`d3d11va`、`dropped=0`，显存峰值 **4988 MiB**。
- **4K60 + 本地翻译并发**（`open60d.js`）：播放中 t=4/8/12s 各发 1 批 4 句未命中缓存的 `translation_route`（`backend=local`、`scene=live`）：3 批均 `backend=local-hymt3`（8080 Qwen3），耗时 **1343 / 1041 / 1004 ms**，12 句中文译文均正确；`dropped=0` 全程、`hwdec=d3d11va`；显存峰值 **5014 MiB**，GPU 利用率最高 **89%**。
- **结论**：单模型下 4K 60fps HEVC 10-bit 硬解（含同时本地推理）显存峰值 ~5.0 GiB，距 6.14 GiB 仍有 **1.1 GiB 余量**，不爆显存、不掉帧；反证 §三十四 双模型空载 5334 MiB 再叠 ~1 GiB 硬解会溢出，回单模型是正确取舍。若后续再跑双模型，需把 `FLUXHUB_LLAMA_CTX` / `FLUXHUB_LLAMA_MT_CTX` 调小或放弃并发行解。
- **收尾**：`player_cmd stop` → `WM_CLOSE` 主窗，10s 内 fluxhub / 桌宠 / llama-server 全退（`stopped pid=20016 (host exit)` + `[storage] 关库`），清 CDP env 后 8080/8081/9222 均无监听、显存回落到 409 MiB。验证材料：`.tmp-verify/4k-hwdec/`（`out60b.json`、`out60d.json`、`vram60b.log`、`vram60d.log`、`open60.js`、`open60d.js`、两段 4K 样片）。

## 三十七、播放器控制条按钮重排：左翼按「媒体选择 → 声音 → 传输」由外向内收拢到中间主键（2026-12-27 12:2x 构建/安装，0.6.96 同版本重建）

用户「播放器控制条上面按钮排序，重新排」。原左翼 `上一个 / 后退 10s / 静音 / 音量 / 音轨 / 字幕` 把传输键甩在最外端、音轨/字幕贴着中间主键，和右翼 `快进 10s / 下一个` 紧贴主键不对称；改为按功能分组、由外向内朝主键收拢，传输五键连成一簇：

- **新顺序**（左→右）：左翼 `音轨 → 字幕 → 静音 → 竖向音量 → 上一个 → 后退 10s` ｜ 中键 `播放/暂停` ｜ 右翼 `快进 10s → 下一个 → 画中画 → 倍速 → 流信息 → AI → 全屏`。传输五键（上一个/后退/播放/前进/下一个）居中成簇；左翼外圈=媒体选择（音轨/字幕）+ 声音（静音/音量），右翼外圈=播放与视图工具（画中画/倍速/流信息/AI/全屏）。
- **`PlayerView.svelte`**：只调整 `.side.left` 内 `TrackSelect audio/sub`、静音按钮、`.vol` 与 `{#each leftActions}` 的 DOM 顺序（`justify-content: flex-end` 让靠后的传输键贴紧中间主键），同步更新三区注释；按钮组件、事件、aria、`.ct-btn` 等未动。
- **`scripts/probe-windows-contract.mjs`**：新增断言 `control bar left wing orders tracks -> mute -> volume -> prev/back toward the play key`（截 `.side.left` 标记段校验 `kind="audio" < kind="sub" < aria-label="静音" < class="vol" < {#each leftActions}`）；**probe:win 259 / 0**；`npm run check` 822.67 kB；`probe:pet` 25/0；release 5 步 PASS。
- **真机验收**（安装 12:2x 包，CDP 驱动）：1120×700 播放本地 4K 30fps 样片，`.controls` 1120×68；14 个控件左→右 `音轨 1 / 字幕关 / 静音 / 音量 / 上一个 / 快退 10 秒 / 播放暂停 / 快进 10 秒 / 下一个 / 画中画 / 倍速 1× / 流信息 / AI 字幕与翻译 / 切换全屏`，相邻 overlap 0，主键中心 x=560（视口中线 560）；音轨面板可开（rect 211,582 93×75）；静音点击 `muted false→true`；快退 10s `2966→666ms`。多宽度（1120/1000/900/800/768）均 14 项可见、overlap 0、无溢出、主键严格居中。
- **证据**：`docs/ui-audit-0.6.41/verify-0.6.96/ctrlbar-order/`（`01-ctrlbar-order-1120.png`、`02-ctrlbar-bottom-zoom.png`、`dom-1120.json`、`func.js`、`narrow.mjs`），脚本原稿在 `.tmp-verify/ctrlbar-order/`。
- **产物**（12:2x 构建/安装）：MSI 107,139,072 B `bcd5e6af253ef7f329c6de121eabd3739c0564bddcd46f89aa0c7df52adbc68a`；构建 exe 31,146,616 B `e196976442675abc11c214ba6658a094998b170cd6ac0b5950609a70f922659c`；安装 `fluxhub.exe` `a5f261422d206284fcf1a7db90ba85acbc2d5e8d00173b28352c922f259296b2`；`fluxhub-pet.exe` 25,573,456 B `d46d1af2eaa45a5998df26ff03f2e099ee77077c26bffc15469c7c9686b40250`。收尾：stop + WM_CLOSE → 全退（`[local-translate] stopped pid=28072 (host exit)`）、清 CDP env、8080/9222 无监听、显存 416 MiB。
