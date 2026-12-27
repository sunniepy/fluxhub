# FluxHub 0.6.42 变更说明

日期：2026-12-19

## 方向

按 UI/UX 核查清单的**首批（S 级且彼此关联）**实施，主题是「中继可解释性 + 起播可控 + 界面术语收敛」：

- 起播等待（中继轮询/预解析最长约 25–30 秒）不再无反馈、无取消、可并发顶播；
- 中继三态（已生效 / 未生效回退直连）由宿主事件事实驱动，不再每会话轮询 `relay_status`；
- 设置页中继行状态只占一个固定高度槽位，不再因条件渲染上下跳动；
- 页头 / 手机窄屏共用一枚中继徽标，`play_open`、`硬解 d3d11va`、`出画`、模块名等内部标识从界面移除；
- 切视图时共享滚动容器回到顶部。

## 本版改动

### 1. 起播可取消 + 并发准入（Rust）

- `windows-shell/src/player.rs`：
  - 新增起播取消令牌：`static PLAY_GEN: AtomicU64` + `thread_local PLAY_GEN_CTX` + `struct PlayWatch(u64)`（`begin()` 捕获代次，`cancelled()` 比对，Drop 清空上下文）；`pub(crate) fn play_cancelled()` 只在起播线程上下文存在时生效；`pub fn cancel_play()` 只递增代次并返回 `{cancelled:true}`，**不取 `PLAYER` 锁**。
  - `play_open` 在 `find_mpv()` 后、内嵌分支取 `PLAYER` 锁后、`resolve_play_url` 各层前后检查取消；取消时 `relay::stop()` / `host.close()` 并返回「起播已取消」。
  - `resolve_play_url`：非 http(s) 分支**先 `relay::stop()`** 再原样返回（防切集到本地文件时旧中继残留、徽标假阳）；每层之间自查取消；中继成功后若已取消则 `relay::stop()` 并返回原/解析地址。
- `windows-shell/src/net_transport.rs`：`resolve_live_entry_with` 拆出带 `abort` 的 `resolve_live_entry_with_abort`（每次尝试与每跳前检查）；新增 `resolve_live_entry_abortable(url, abort)`，`pre_resolve_entry` 改用它。
- `windows-shell/src/relay.rs`：`wait_ready` 每轮开头 `if play_cancelled() { return false; }`；`start` 失败原因区分「起播已取消」与「中继首片超时（源无响应或 ffmpeg 提前退出）」；`relay_url_for` 启动失败分支遇取消直接停手。
- `windows-shell/src/main.rs`：`host_command` 新增 `"play_cancel" => Ok(player::cancel_play())`。
- 单测新增：`play_cancel_invalidates_active_generation`、`relay_event_fields_only_request_http_when_enabled`。

### 2. 起播慢提示条 + 取消（`src/lib/components/PlaylistImport.svelte`）

- 新增播放并发门：`playing !== null` 时所有播放入口禁用并阻止再次进入 `play()`；`playSeq` 代次守卫，过期请求的成功/失败回包不覆写当前状态，`finally` 仅清理当前代。
- 起播超过 `PLAY_SLOW_MS = 3000` 仍未完成 → 顶部 `role="status"` 提示条：「正在起播：<标题>…」+ 副行（根据本次是否请求中继给出「正在建立本地中继（最长约 30 秒，失败会自动回退直连）」或「正在等待播放器就绪」）+「可点『取消』或按 Esc 停止本次起播」+「取消」按钮；行内播放按钮切为等待态。
- `cancelPlay()`：递增本地代次复位状态并 `sendCommand('play_cancel')`；Esc 在 `playing !== null` 时优先走取消。
- 文案收敛：页头副标题去掉模块名（保留「本地 m3u / m3u8」）；底部提示与空态去掉 `play_open` 命令名与「出画」术语，改为「播放 / 主窗口视频区播放」。

### 3. 中继三态徽标（事件事实驱动）

- 事件载荷（`player.rs`）：`player:opened`（内嵌/外置）与 `player:track` 增加 `relay_requested`（开关开且 http(s) 源才为真）、`relay`（`relay::is_active()` 进程存活事实）、`relay_ffmpeg`（仅 `requested && !active` 时探测 `find_ffmpeg()`，避免每次 opened 都 spawn `where.exe`）。
- 前端：`playerContext` 增加 `interface RelayHint { requested; active; ffmpeg? }`；`App.svelte` 从事件构造并随 `openPlayer/setPlayerContext` 下发；`player:track` 沿用会话已知的 `ffmpeg` 结论。
- `PlayerView.svelte`：删除 `relayOn/relaySource/refreshRelay` 与 3 次 `relay_status` 轮询，改派生 `relayOn = requested && active`、`relayDirect = requested && !active && !recovering && !ended && !error`；新增共用 `{#snippet relayPill()}`：生效时绿色圆点「中继」`role="status"` + `.vh` 完整句，未生效回退时中性描边「直连」+ `.vh` 说明（`ffmpeg === false` 时补「本机未检测到 FFmpeg」）；桌面 `.ppills` 与手机 `.pi-chips` 共用同一枚，按断点互斥显示；手机在地址行下补「本次未走中继，已直连」提示。
- 术语收敛：硬解 chip 只在真实硬解时出现「硬解 开启」（不再显示 `auto/d3d11va` 原值）；「出画」→「播放中」；贡献方 chip 只在非内置时绘制。
- `src/shell.css` 新增全局 `.vh` 视觉隐藏工具类。

### 4. 设置页中继行单槽状态（`SettingsView.svelte`）

- `relayFfmpeg` 状态扩为 `checking | ready | missing | failed | unsupported`；刷新时先回 `checking`，宿主不支持该命令归为 `unsupported`。
- 中继行下方状态改成一个固定高度 `.relay-probe`（`role="status" aria-live="polite"`）单槽：`正在检查 FFmpeg…` / 绿色 `FFmpeg 已就绪` / 黄色 `未检测到 FFmpeg · 开启后仍走直连` +「重新检测」/ `FFmpeg 检测失败` +「重试」/ `此版本不支持中继检测`；`unsupported` 时开关禁用并 `aria-describedby` 关联说明。
- 说明文案统一为「重新起播后生效；仅对网络地址（http/https）生效，本地文件不走；失败自动回退直连。」；行 `title` 说明会话级沿用规则。
- 页头保存时间改为 `HH:MM`（tooltip 保留完整时间）。

### 5. 切视图滚动复位与术语收敛

- `App.svelte`：`<main bind:this={mainEl}>`，`go()` 同步执行 `mainEl.scrollTop = 0`（不 await tick / 不用 smooth，避免与设置页 `scrollIntoView` 抢拍）。
- `PlaylistImport.svelte`：删除无用的 `code {}` 样式与 `<code>` 引用。

### 6. 契约与探针

- `scripts/probe-windows-contract.mjs` 更新/新增 9 条契约（事件中继事实、播放页由事件派生三态徽标且不再调 `relay_status`、`play_cancel` 不取播放器锁、非 http 源清旧中继、设置页 FFmpeg 探测、慢起播提示与取消、切视图复位滚动、页头/列表去掉内部标识），共 **84 条**。

## 验证结果

- `cargo test --offline`（`windows-shell/`，GNU 工具链）：**33 passed / 0 failed / 1 ignored**（含新增 2 条单测与真实 ffmpeg 中继集成测试）。
- `npm run check`：通过（`tsc --noEmit` + `vite build`，无警告）。
- `node scripts/probe-windows-contract.mjs`：**84 passed / 0 failed**。
- `node scripts/playlist-probe.mjs`：ALL PASS。
- 发布：`release.ps1 -Bump patch -SkipInstall` 升 **0.6.42**（7 处版本同步），产出 `FluxHub_0.6.42_x64_en-US.msi`（94.5 MiB，SHA-256 `91f8f8e4e0b3fa98d46e3e838b7cf073816c7e22cd66ef762d18da54700c8bf8`）。
- `user-install.ps1 -Msi ...`：用户级覆盖安装 0.6.41 → 0.6.42 全项 PASS；启动 `fluxhub.exe` PID 22220，`boot.log` 正常回灌 EPG 278 频道 / 15951 节目。

### 真机 UI 验证（截图归档 `docs/ui-audit-0.6.41/verify-0.6.42/`）

1. **设置页中继行**（01）：新说明文案、单槽绿色 chip「FFmpeg 已就绪」，开关切换无跳动。
2. **中继生效**（02/03/04）：本地确定性源（`entry.m3u8` → 预解析 → `good/live.m3u8`，实时 HLS 源由 ffmpeg 生成）起播后播放页页头显示绿色「● 中继」；页头为 `队列 1/1 · 硬解 开启 · ● 中继 · 播放中 · 全屏`，标题区不再出现 `play_open` 等内部标识。
3. **未生效回退**（05/06）：有限测试源（VOD 式 HLS）被 ffmpeg 快速转完后中继进程退出（`relay::is_active() == false`），`player:opened` 如实携带 `relay_requested=true, relay=false`，播放页显示灰色「● 直连」——三态由事件事实驱动的回退分支在真机得到验证。
4. **慢起播提示与取消**（07/08/09）：把本地入口改为对 ffmpeg 探测挂起 14 秒，点「播放」后 3 秒出现提示条「正在起播：中继链路验证… / 源响应较慢：正在建立本地中继（最长约 30 秒，失败会自动回退直连）。可点『取消』或按 Esc 停止本次起播。」+「取消」按钮，行内按钮显示等待态；按 Esc 后立即回到列表（正常「播放」按钮、无提示条），`boot.log` 记录 `[relay] 起播已取消，停止启动中继` 与 `[player] 起播已取消（内置）`，且无 mpv / ffmpeg 残留；再等 5 秒无复活。
5. **切视图滚动复位**（10）：设置页滚到「播放」组后点侧栏「时间轴」，时间轴页头完整置顶（滚动已复位）。
6. **列表页文案**（11）：空态/页头/导入提示为「本地 m3u / m3u8」，无模块名与命令名。

### 测试后还原

- 设置页「直播中继」关回 **关**；源管理「允许私网地址」关回 **关**（还原前为开启）；会话播放列表清空为初始空态、路径输入框清空；测试服务器与实时 HLS 生成器已停止；生成的测试分片目录删除。
- 应用保持运行（PID 22220），无 mpv / ffmpeg / python 测试进程残留。

## 未完成 / 验证边界（如实）

- **「取消」按钮的鼠标点击本身未单独命中**：两次按裁剪坐标点击均落在按钮边框外/时序已过（工具调用间实际耗时较长），最终用同一 `cancelPlay` 处理链的 Esc 入口在单次脚本时序内完成验证（日志两行 + 界面复位 + 进程清理）。按钮的文案、位置与等待态在截图中可见，点击处理器与 Esc 共用同一函数。
- 未真机覆盖「中继已就绪后、mpv 启动前」这一刻取消（代码检查点在 `play_open` 取锁后与 `resolve_play_url` 之后，由单测/契约覆盖）。
- 未在千兆以上真实公网源上重放全程；中继链路本身由真实 ffmpeg 集成测试与本地确定性池验证覆盖。
- 前次核查清单中 `--text-3` 对比度（`ui-audit.md §8` 记「已修 4.55:1」但源码仍为旧色值）当时待确认；**11:15 已按 §8 恢复**，见文末「补充」。
- 第二批（M 级）与其余 P2 未包含在本版：`relay_status` 增 `last_error` 原因回传、banner 锚点到控制条上方与手机断点、关闭/切集阻塞的锁粒度根治、最近导入删除/导出剥除 `recents`、`color-mix()` 改变量、`ⓘ/◐` 换 SVG、进度条轨道变量、失败终态文案等。

## 补充（2026-12-19 11:15）：`--text-3` 对比度按 `ui-audit.md §8` 恢复

**裁定**：`ui-audit.md §8`（2026-12-13）是完整、自洽的 adjudication（三值 + 算法级门禁 + 注释），源码中却完全没有新值与门禁的任何痕迹，判定为后续合并/覆盖时的丢失，按 §8 恢复而非维持现状。独立复算旧值最差对比度：A `3.50`、B `4.43`、C `2.95`（均低于 4.5:1）；§8 新值：A `4.59`、B `4.55`、C `4.55`，与文档一致；`--text-2` 最差 5.92–8.35（文中「5.9–8.4」）。

### 改动

- 三主题 `--text-3`（只动明度，色相/饱和度逐位不变）：
  - A `#6F7B8B` → `#848F9D`
  - B `#8E8272` → `#908475`
  - C `#7A889B` → `#5D697B`
- 同步落点（7 处）：`src/theme.css`（3）、`src-tauri/src/shell/theme.rs` `TOKENS_A/B/C`（3）、`src-tauri/src/plugins/core_theme_a.rs`（A 表 1）；旧色值全仓（源码/产物，除 docs）已清零。
- `src-tauri/src/shell/theme.rs` 新增：常量 `CONTRAST_SMALL=4.5`、`CONTRAST_BODY=7.0`、`TEXT_SURFACES=["--bg-base","--bg-app","--surface-1","--surface-2"]`；纯函数 `hex_to_rgb` / `relative_luminance` / `contrast_ratio` / `min_text_contrast`。
- `src-tauri/tests/theme_gate.rs` 新增两条：
  - `text_layers_meet_7a6_contrast_on_every_surface`：三主题 `--text-3` / `--text-2` 最差 ≥ 4.5、`--text-1` 最差 ≥ 7。
  - `text_layers_stay_ordered_by_luminance`：`text-1..3` 亮度单调（A/B 递减、C 递增），且 text-2 / text-3 亮度比 ≥ 1.25（实测 A 1.58 / B 2.01 / C 1.44）。
- `src/App.svelte` 注释更新：text-3 最差 4.55 刚过线，11px 极小字号仍需更高余量（text-2 实测 5.9–8.4），11px 继续用 text-2（不回退到 text-3）。
- `docs/ui-audit.md` §8 文末补记恢复记录。

### 验证

- `cargo test --offline --no-default-features --test theme_gate`（`src-tauri/`）：**12 passed / 0 failed**（含两条新增）。
- `cargo test --offline --no-default-features --lib shell::theme`：**6 passed**。
- `windows-shell/` `cargo test --offline`：**33 passed / 1 ignored**。
- `npm run check`（tsc + vite build）：通过，无警告；构建产物 `src-tauri/assets/index.html` 含三枚新色值。
- `node scripts/probe-windows-contract.mjs`：**84 passed / 0 failed**；`node scripts/playlist-probe.mjs`：**ALL PASS**。
- 小改动流程（不升版本）：`release.ps1 -Bump none -SkipInstall` 重建 `FluxHub_0.6.42_x64_en-US.msi`（99094528 B = 94.5 MiB，SHA-256 `90EEA3DA6BA1DB6A04CF8BD8D57BFBBEB82E159FA58651B04C314B1A7E95788D`）→ `user-install.ps1 -Msi` 覆盖安装全部 PASS；安装后 `fluxhub.exe` 内嵌资源含 `#848F9D`×2 / `#908475` / `#5D697B`，旧三色 0 命中。
- 真机（通过 Explorer 启动，PID 36764）：`boot.log` 出现 `[storage] 持久库 … 回灌 EPG 278 频道/15951 节目` 与 `[window] setup ready`；界面截图 `docs/ui-audit-0.6.41/verify-0.6.42/13-text3-restored-home.png`（侧栏底部 `v0.6.42 · windows-tauri`、时间轴视图正常）。

### 验证边界 / 过程注记

- 未逐个主题（B/C）在实机切主题截图比对像素；对比度由门禁对实际令牌值用 WCAG 2.1 公式计算覆盖，视觉为第三级灰的明度微调。
- 启动排障记录：本轮曾出现「安装后启动白屏、`boot.log` 只到两条 storage 日志」；定位为从自动化 shell（Git Bash / `cmd start` / PowerShell `Start-Process`）直接拉起时，WebView2 渲染进程沙箱未启动（加 `--no-sandbox` 可启动、用 09:30 旧构建同样复现、Chrome 等不受影响），改用 **Explorer 启动即正常**（`Start-Process explorer.exe -ArgumentList '"…\fluxhub.exe"'`）。与本次改动无关，也非产品缺陷；此前成功的真机验证同样是 Explorer 启动。
