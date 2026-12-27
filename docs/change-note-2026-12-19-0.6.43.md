# FluxHub 0.6.43 变更说明

日期：2026-12-19

## 方向

按 UI/UX 核查清单的**第二批（M 级）**实施，三件事：

- **中继失败原因回传**：宿主 `relay_status` 返回最近一次失败（原因 / 类别 / 源 / 时间），`player:opened` / `player:track` 事件带 `relay_error`，播放页「直连」徽标与说明文案、手机断点、设置页诊断 `title` 都能看到「为什么没走中继」；
- **状态 banner 移到视频区与控制条之间**：错误 / 恢复中 / 控制条动作失败三种提示收进一个常驻网格槽（`.banner-slot`），不再被原生 mpv 子窗口遮住，也不会互相叠放；
- **关闭 / 切集被阻塞的 Rust 根治**：`play_open` 与 `player_cmd load` 不再全程持 `PLAYER` 锁做中继/入口解析，锁只做短占位与短发布；`stop` 在「起播中」与「切集解析中」都能立即生效并收掉中继。

### 附带修复（验证中发现，同属第二轮范围内）

1. **停播取消在途切集**：`stop_locked` 的 `Slot::Active` 分支原未递增 `PLAY_GEN`。若此时 `load_into_current` 正在锁外解析，停播后它仍会继续跑到第二层，甚至再拉起一个没有会话归属的中继 ffmpeg 并空等 12 秒超时。现补上代次递增，切集线程在下一个检查点立即收手。
2. **恢复计数越界文案**：`liveFault` 开启新一轮恢复时未重置 `recoveryAttempt`，一轮以「线路均不可用」收尾后再起一轮会出现「正在重连（2/1）」。现在每轮独立从 1 起算（真机截图见 `04-banner-recovering-slot.png` 的「1/1」）。

## 本版改动

### 1. 中继失败原因回传

- `windows-shell/src/relay.rs`
  - 新增进程级失败记录：`struct RelayFailure { kind, message, source, at_ms }`、`static LAST_FAILURE: Mutex<Option<RelayFailure>>`、`record_failure` / `clear_failure`、`pub fn last_error_kind() -> Option<&'static str>`、`failure_fields(last) -> Value`（`last_error` / `last_error_kind` / `last_source` / `last_at`，无记录时四项为 `null`）。
  - `start()` 返回 `Result<PathBuf, RelayErr>`，`RelayErr { kind, message }` 带稳定类别：`no_ffmpeg`、`dir_failed`、`spawn_failed`、`timeout`、`cancelled`、`failed`；`Display` 仍输出原中文消息供日志与 `last_error`。
  - 落笔点：`relay_url_for` 中各 `start` 失败（`cancelled` 或取消令牌已生效时只停手、不记录）；清空点：`relay::stop()`、`start()` 成功存会话、`!enable || !should_relay(source)`。
  - `status()` 在原 `active/source/playlist/pid/alive/ffmpeg` 基础上插入四项 `last_*`；`relay_ffmpeg` 口径不变。
  - 单测：`status_always_reports_ffmpeg_probe` 增加四个 `last_*` 字段存在性断言；新增 `failure_fields_carry_reason_and_clear_to_null`（Some 带值 / None 全 `null`）。
- `windows-shell/src/player.rs`
  - `relay_event_fields(url, relay_enabled)` 由二元组扩为三元组 `(requested, active, error)`：`requested && !active` 时取 `relay::last_error_kind()`，否则 `None`。
  - `player:opened`（内嵌 / 外置）与 `player:track`（`load_into_current`）载荷增加 `"relay_error"`。
  - 单测 `relay_event_fields_only_request_http_when_enabled` 补非 http 断言（error 为 `None`）。
- 前端
  - `src/lib/stores/playerContext.ts`：`RelayHint` 增加 `error?: string`（失败类别：`no_ffmpeg` / `dir_failed` / `spawn_failed` / `timeout`）。
  - `src/App.svelte`：`player:opened` / `player:track` 读取 `relay_error` 写入 `playerContext.relay.error`（`ffmpeg` 结论仍沿用起播时那次）。
  - `src/lib/components/PlayerView.svelte`：新增 `relayReason`（`no_ffmpeg` → 本机未检测到 FFmpeg；`timeout` → 中继首片超时；`spawn_failed` → FFmpeg 启动失败；`dir_failed` → 无法创建中继目录；其它类别 → 中继启动失败；无 `error` 但 `ffmpeg === false` 时兜底「本机未检测到 FFmpeg」）；桌面「● 直连」pill `title` 与 `.vh` 续句、手机 `.pi-relay-fallback` 文案均拼上原因。
  - `src/lib/components/SettingsView.svelte`：`refreshRelayProbe` 读取 `relay_status` 的 `last_error`，仅写到 `.relay-probe` 的 `title`（`上次中继未生效：<消息>`），不新增行、不改变单槽高度。

### 2. 状态 banner 固定槽（`PlayerView.svelte`）

- 三块条件 banner（`error` / `recovering` / `actionError`）原先各自 `position:absolute; top:64px` 落在 `.stage` 内：会被原生视频子窗口盖住，且两种状态同时为真时同位置叠字。现删除该写法，统一为 `playerBanner = $derived(error ? err : recovering ? warn : actionError ? warn : null)` 单槽三选一（优先级 `error > recovering > actionError`），`role` 随类型取 `alert` / `status`。
- 模板在 `.stage-wrap` 之后、`.controls` 之前放常驻 `<div class="banner-slot">`（空时高度 0，条件只在内部渲染），不改变 grid 子元素数量。
- 网格行固定：桌面 `.player { grid-template-rows: 56px minmax(0, 1fr) auto 68px }`，手机 `44px auto auto 64px minmax(0, 1fr)`。
- 样式：`.banner-slot { min-height: 0; background: var(--bg-base); }`、`.banner-slot .banner { margin: 0 12px 8px; padding: 7px 10px; border-radius: 8px; font-size: var(--fs-11); overflow-wrap: anywhere; }`；手机端 `margin: 8px 10px`。

### 3. 关闭 / 切集阻塞的 Rust 根治（`windows-shell/src/player.rs`）

- 播放器槽位由 `Option<Player>` 改为三态 `enum Slot { Idle, Starting(u64), Active(Player) }`，`static PLAYER: Mutex<Slot>`；新增 `START_TOKEN: AtomicU64` 与凭据 `struct StartClaim { token, armed }`：
  - `StartClaim::claim()` 仅在 `Slot::Idle` 时占位 `Starting(token)`，否则返回 `"player already running"`；
  - `disarm()` 在正式发布 `Active` 后调用；
  - `Drop` 时若槽位仍是自己的 `Starting(token)` 则复位 `Idle`，任何 `?` 提前返回都不漏槽。
- `Player` 增加 `id: u64`（会话身份）；`close_player_resources(Player)` 统一收尾（置停止位 → 关后端/宿主 → `relay::stop()` → 清 `alive_flag`）。
- `play_open`（内嵌）：
  - 开头 `is_open()` 拒绝后 `StartClaim::claim()` + `PlayWatch::begin()`；
  - 锁外完成 `resolve_play_url`、`VideoHost::spawn`、`take_pointer`、`start_mpv`，每个失败点各自收尾（`relay::stop()` / `host.close()`）并带取消检查；
  - 最后短锁复核 `watch.cancelled() || !Slot::Starting(token)`，通过才发布 `Slot::Active(player)` 并 `disarm()`；
  - `resolve_play_url` 不再在持锁状态下运行。
- `stop_locked(app, slot)` 三态处理：
  - `Active`：递增 `PLAY_GEN` 取消在途切集 → 停后端/宿主 → `relay::stop()` → `player:closed`；
  - `Starting(token)`：槽位保持 `Starting` 并递增 `PLAY_GEN`（在途 `play_open` 在下一个检查点中止，随后 Drop 回 `Idle`，不等待 12 秒中继超时），记「已取消在途起播（stop）」；
  - `Idle`：无操作。
- `load_into_current(app, args)`：`player_cmd load` 移出长锁——短锁读 `(session_id, relay_enabled)` → 锁外 `PlayWatch::begin()` + `resolve_play_url` → 短锁复核 `Slot::Active(player)` 且 `player.id == session_id` 才发送 `EngineCommand::Load` 并发 `player:track`（含中继三元组）；解析期间会话被停或换掉则返回取消错误、绝不向新会话 load。
- 其它锁内命令只匹配 `Slot::Active(player)`；`set_area` 非 `Active` 直接返回 `{applied:false}`；`is_open()` 把 `Starting` 计为占用；`info()` / `video_hwnd()` 仅 `Active` 返回真值；`shutdown` 对 `Starting` 先取消再 `wait_until_idle(2s)` 后清中继与外置进程；`start_mpv` 读线程异常退出按 `Slot::Active(p) if p.pid == child_pid` 精确释放槽位。
- 单测新增 `embedded_start_claim_is_exclusive_and_releases_on_drop`（`claim` 独占、二次 `claim` 报错、Drop 释放、连续 token 递增）。

### 4. 契约与探针（`scripts/probe-windows-contract.mjs`）

- 新增 6 条契约（共 **89 条**）：
  - `relay status reports last_error and events carry relay_error`
  - `player relay fallback shows host reason`
  - `player banner sits above controls in fixed slot`（含桌面/手机两组 `grid-template-rows` 新串，且不得再出现 `top: 64px`）
  - `play_open resolves outside player lock`（`enum Slot` / `StartClaim` / `Slot::Starting(token)` / `load_into_current` / `close_player_resources`）
  - `stop cancels in-flight load and recovery counter restarts per episode`

## 验证结果

- `cargo test --offline`（`windows-shell/`，GNU 工具链 `stable-x86_64-pc-windows-gnu`）：**35 passed / 0 failed / 1 ignored**（含 `embedded_start_claim_is_exclusive_and_releases_on_drop`、`failure_fields_carry_reason_and_clear_to_null` 与真实 ffmpeg 中继集成测试）。
- `npm run check`（`tsc --noEmit` + `vite build`）：通过，无警告。
- `node scripts/probe-windows-contract.mjs`：**89 passed / 0 failed**；`node scripts/playlist-probe.mjs`：**ALL PASS**。
- 发布：`release.ps1 -Bump patch -SkipInstall` 升 **0.6.42 → 0.6.43**（7 处版本同步），最终产出 `FluxHub_0.6.43_x64_en-US.msi`（**94.51 MiB**，SHA-256 `909988740B28A188B7B9329088413E6C20244F65567F4322EA83003DF27F9DE7`）。
- `user-install.ps1 -Msi ...`：用户级覆盖安装 0.6.43 → 0.6.43 全 6 步 PASS；通过 Explorer 启动最终构建 **PID 37688**，`boot.log` 正常回灌 EPG 278 频道 / 15951 节目与 `[window] setup ready`。

### 真机 UI 验证（截图归档 `docs/ui-audit-0.6.41/verify-0.6.43/`）

测试源：本地确定性 HTTP 服务（`127.0.0.1:18779`）＋ 实时 HLS（ffmpeg `testsrc`+`sine` 生成，2 秒分片滚动窗口）。新增两条路由：`entry_relaydead.m3u8` → 预解析拿到的 `mid.m3u8` 对 FluxHub/mpv UA 正常、对 ffmpeg（`Lavf`）404；`entry_slow.m3u8` 对 ffmpeg UA 挂起 14 秒。开启「直播中继」与「允许私网地址」后验证（测后已还原）。

1. **中继失败原因回传 · 桌面**（01 / 02 / 09）：起播 `entry_relaydead.m3u8`（第一层与解析后第二层均 `timeout`），`boot.log` 两次 `[relay] 中继不可用（timeout），回退原地址：中继首片超时（源无响应或 FFmpeg 提前退出）`，随后直连出画；播放页页头「● 直连」，悬停原生提示为 **「本次中继未生效，已回退直连：中继首片超时」**（`.vh` 同句）。
2. **中继失败原因回传 · 手机断点**（03）：窗口缩到 440px 宽，播放详情区显示「本次未走中继，已直连（中继首片超时）」，页头 chips 含「● 直连」。
3. **banner 固定槽 · 恢复中**（04）：播放中停掉测试服务器 → `播放到结尾` 触发 `liveFault`，琥珀色条 **「线路中断，正在重连（1/1）…」** 出现在视频区与控制条之间的一整行槽位内（不被 mpv 窗口遮挡），控制条 5 个按钮与进度条完整保留，视频区同步缩短（`视频区 → 1111x643+144,83`）。
4. **banner 固定槽 · 错误终态**（05）：各候选耗尽后进入终态，红色条 **「当前频道的线路均不可用（已重试并尝试同名备用线路）」** 同样位于视频区与控制条之间，页头为「已结束」，舞台内「播放结束 + 地址」。
5. **设置页诊断 `title`**（06）：在「独立窗口」输出下起播同一失败频道（外置播放不关闭会话、`last_error` 得以保留），设置页「直播中继」卡片 FFmpeg 状态悬停显示 **「上次中继未生效：中继首片超时（源无响应或 FFmpeg 提前退出）」**；不新增任何行，单槽高度不变。
6. **切集解析期间关闭（第二轮核心）**（07 / 08）：播放第 1 条时点「下一集」（第 2 条为 `entry_slow.m3u8`），`load` 在锁外对慢入口起中继（观察到第二个 ffmpeg pid）期间：旧台继续播放、界面不冻结（07：队列 1/2、播放中、进度推进）；点「关闭」后 **0.63 秒内**（含窗口激活与 50ms 轮询开销）`boot.log` 依次出现
   `[player] 已停止（引擎=mpv）` → `[relay] 起播已取消，停止启动中继` → `[player] 切集已取消：慢起播验证`，
   界面立即回到播放列表（08）；之后只剩测试源生成器 ffmpeg，无中继 ffmpeg / mpv 残留，也没有 12 秒后的「复活」。
7. **最终构建回归**（09＋`04`）：最终 MSI 覆盖安装后重启（PID 37688）复测失败回退起播与断流恢复，日志与界面一致，「重连（1/1）」验证恢复计数修正。

### 测试后还原

- 设置项还原：`kv.v1` 先以验证前快照 `backups/pre-verify-config-0.6.43.json` 回灌，但重启后 WebView 本地缓存里旧 `rev` 会把设置顶回；最终在设置界面逐项改回（直播中继 **关**、续播 **开**、密度 **单档**、最近导入列表原序），与备份逐项比对仅 `rev` 递增，前端缓存与库一致；`plugin_config` 的 `com.fluxhub.source.iptv.allowPrivate` 关回 `false`。
- 已停止测试 HTTP 服务器与实时 HLS 生成器（ffmpeg 25244）；删除生成的 `e2e/good` 分片目录；恢复 `relay-e2e.m3u` 原内容；无 mpv / python / 中继 ffmpeg 残留。
- 测试期间窗口尺寸改动已还原为 1418×922；应用以还原后的配置经 Explorer 重新启动并保持运行（**PID 37724**），`boot.log` 正常。

## 未完成 / 验证边界（如实）

- 测试源是本地合成源（实时 HLS + 确定性路由），未对真实公网源逐个重放；本轮误点一条公网源时观察到中继一次即就绪并正常出画，但未作为系统性验证。
- 「恢复计数（2/1）」修复由真机断流路径复现并验证为「1/1」；`error` / `recovering` 两种 banner 均在真机触发，`actionError`（控制条动作未加载的回退提示）未单独构造真机场景，三者在同一 `playerBanner` 派生与同一槽位内渲染。
- 手机断点只截图核对了「直连」原因文案与页头 chips，未单独在手机断点下重放断流看 banner 位置；移动端网格行 `44px auto auto 64px minmax(0, 1fr)` 由契约探针锁定。
- 「切集解析期间关闭」已真机实测（0.63 秒生效、日志三行、无孤儿进程）；「起播中（`Slot::Starting`）关闭立即取消」沿用 0.6.42 真机 Esc 取消路径，本轮由 `embedded_start_claim_is_exclusive_and_releases_on_drop` 单测与取消令牌契约覆盖，未再单独真机计时。
- 设置页 `title` 的可见性语义：`last_error` 只在「本次启动后最近一次中继失败且尚未被成功起中继 / 停播清空」时存在；内嵌播放关闭会触发 `relay::stop()` 清空它，因此内嵌流程里通常要在停播前（或外置播放、失败未清时）才能看到该 `title`。本版按核查定稿「只放 `title`、不新增行」，未改变该生命周期。
- 未做（仍属其余 P2，本轮未要求）：最近导入删除 / 导出剥除 `recents`、`color-mix()` 改 CSS 变量、`ⓘ/◐` 换 SVG、进度条轨道变量、「已结束」→「出错」文案、`ui-audit.md §8.5` 规格冲突等。
