# FluxHub 0.6.78 变更说明（2026-12-24）

主题：通用语音播报 **P0-B 收尾（语音会话门禁）+ P0-C（设置迁移、试听与熔断）**。默认行为不变：`voice.announcements.enabled=false`，不新增任何自动播报。

## 背景

0.6.76 完成 P0-A（TTS Adapter + 单线程 Action Executor），0.6.77 完成 P0-B 第一步（唯一 Volume Controller + `volumeVersion`）。本轮补齐技术详设 v1.0 §3.3 / §4.1 / §5.4 / §7 中 P0-B 剩余项与 P0-C 全部项：

- 语音会话状态机：`idle → recording → processing → captureDrain(300ms) → cooldown(150ms) → idle`；
- 门禁期普通通知丢弃、P0 延迟（不丢、不抢占）；
- 语音结束排空完成前 TTS 启动 0 次；
- `voice.announcements` 设置分支迁移（深合并默认值，不新增库表、不 bump `v`）；
- 设置页「语音播报」卡片：开关/预设/播报音量/压低播放 + 试听（重置熔断并探测）与熔断状态；
- 真机验证：默认无播报、试听整链、录音门禁/延迟补播/去重。

## 代码改动

### Rust 壳
- `windows-shell/src/announce.rs`
  - 新增纯策略 `advance_voice` / `voice_update` / `voice_gate`：`recording`/`processing` 立即关门；上报 `idle` 从 `recording`/`processing` 进入 `captureDrain`（默认 300ms，入参 `captureDrainMs` 钳制 50–2000ms），时间推进到点转 `cooldown`（150ms）再 `idle`；旧 `round` 上报按轮次忽略（`staleIgnored`）。
  - `evaluate` 增加语音门禁：`recording/processing/captureDrain/cooldown` 下普通通知（P1/P2）直接 `drop`（原因 `voice_recording` / `voice_processing` / `capture_drain` / `voice_cooldown`）；P0 进入延迟槽（`decision=defer`、`reason=voice_gate_deferred`、`waitMs` 为预计剩余门禁时长），不直接发声。
  - Action Executor 接线：`Speak` 等待条件改为「当前无发声且语音门禁放行」（超时仍按 `wait_timeout` 过期）；新增 `gate_open` 与 `drain_ready`，执行器改为 `recv_timeout(50ms)`，动作结束后/空闲时推进门禁并 `drain_next` 补播延迟队列；`Speak` 被 `staleAction` 丢弃时释放 `current` 占位，避免队列永久卡住。
  - 新增宿命令 `voice_session_update { state, round?, epoch?, captureDrainMs? }` → `{ accepted, staleIgnored, voicePhase }`，记结构化日志 `[announce] action=VoiceSession ...`（不含原文）。
  - `scheduler()` 的 `volumeVersion` 改为从 `volume_controller::current_version()` 起步（修复 0.6.78 首次真机试听暴露的缺陷：调度器从 0 起步而控制器从 1 起，`Speak`/`Restore` 被误判 `staleAction`）；Duck/Restore 同步版本改为单调取大。
- `windows-shell/src/volume_controller.rs`
  - `acquire` 的 `NoPlayer`（未起播或音量为 0）改为「无需 duck 的放行」（`acquired=true, reason=noPlayer`）：此前按「压低失败」跳过 `Speak`，会导致设置页试听与无播放场景的 P0 通知完全不发声。其它失败（异 owner 冲突、写音量失败）保持跳过发声。
- `windows-shell/src/tts.rs`
  - 新增单测 `circuit_trips_after_three_failures_and_completed_resets`：连续 3 次 failed/timeout 进入 30 秒熔断、`external_stop` 不计数不重置、`completed` 清零恢复。
- `windows-shell/src/main.rs`
  - 注册 `voice_session_update => announce::voice_session_update`。

### 前端
- `src/lib/stores/remote.ts`
  - 新增 `reportVoiceSession(recording|processing|idle)`，带 `round` / `epoch` / `captureDrainMs`（读自 `voice.announcements.captureDrainMs`，旧壳静默忽略）；在按语音键（recording）、进入识别/语义等待（processing）、`finalizeVoice` 与语义消费收尾（idle）处上报。
- `src/lib/stores/settingsStore.ts`
  - `AppSettings` 新增 `voice.announcements`：`enabled=false`、`preset=important`（`severe|important|all`）、`scenes{task,playback,live,system}`、`voice=default`、`rate=1`、`volume=80`（SAPI 实例音量，与 `duckPercent` 分开）、`duckPlayback=true`、`duckPercent=25`、`captureDrainMs=300`、`maxFailuresBeforeCircuit=3`、`circuitCooldownSec=30`、`quietHours{enabled=false,start=22:00,end=07:00}`。
  - `sanitizeVoiceAnnouncements` 逐字段校验（坏值回默认、保留未知键）；旧设置无 `voice` 分支时由深合并补默认值，无需 bump `v`。
- `src/lib/components/SettingsView.svelte`
  - 新增「语音播报」卡片（`grp-voice`）：启用播报开关、播报预设、播报音量、播报时压低播放、压低比例、试听与熔断（`announcement_status` 状态 pill：TTS 可用/熔断中/不可用 + 最近结果；「刷新」；「试听（重置熔断并探测）」调 `announcement_test { force: true }`）。
  - `Group`、`GROUP_DEFAULTS`、`diffCount`/`changedTotal`、`resetAll` 纳入 `voice`；`isChangedKey` 支持任意深度 `data-key`（如 `voice.announcements.volume`）。

### 探针
- `scripts/probe-windows-contract.mjs` 第 12 组新增 5 条断言（语音门禁状态机、`voice_session_update` + 执行器门禁/排空 + volumeVersion 与控制器同源、remote.ts 阶段上报、设置迁移默认值、设置页试听与熔断）。另修正：探针内复用既有 `settingsStore`/`settingsView` 变量。

## 验证

| 项目 | 结果 |
| --- | --- |
| windows-shell GNU 单线程单测 | **307 passed / 0 failed / 11 ignored**（+4：3 条语音门禁纯策略测试 + 1 条熔断测试） |
| 内核 lib `--no-default-features` | **320 passed / 0 failed** |
| `npm run check` | 通过（tsc + vite build） |
| `probe:win` | **139 passed / 0 failed**（0.6.77 为 134/0） |
| `probe:playlist` | ALL PASS |
| clippy（改动文件） | 零告警 |
| 发布 5 gates | 全 PASS（frontend / probe-win / probe-playlist / msi-build / msi-stale） |
| MSI | `FluxHub_0.6.78_x64_en-US.msi` SHA-256 `F6522CEA28949AE5D7196B33CE78A7A014228C442E90A53445955F89BBE94D66`（95.12 MiB） |
| 安装 | 用户级覆盖安装 8 checks 全 PASS，安装 exe SHA-256 `ECB7A28C7DDD61628155304876B34B4FF6FDB9F8CEEF7E67CE6B00F12844FE1A`（源码/安装记录/MSI 三方一致） |

> 本轮发布过程：首次构建（0.6.78）真机试听发现 `staleAction` 缺陷 → 修复 `scheduler()` 的 `volumeVersion` 初值并重建同版本 MSI（最终哈希如上）。首次安装的中间版 MSI 已被覆盖替换。

### 真机验证（Explorer 启动，PID 39304）

- **A01 默认启动**：`boot.log` `[window] setup ready`，启动段无任何 `[announce] action=Speak` / `[tts] speak`，无残留 `fluxhub-tts-*.txt`、无 mpv/ffmpeg，日志 ERROR/panic = 0。
- **设置迁移**：旧设置（无 `voice` 分支）渲染「语音播报」卡片，显示「已改 0 项」，状态 pill「TTS 可用」（`announcement_status` 返回 `available=true`），证据 `docs/ui-audit-0.6.41/verify-0.6.78/078-voice-settings.png`、`078-voice-card.png`。
- **试听整链**（点击「试听（重置熔断并探测）」）：
  - `[announce] action=Enqueue ... outcome=accepted reason=idle` → `[volume] acquire owner=settings version=1 outcome=noPlayer` → `action=Duck outcome=acquired` → `[tts] speak chars=6 rate=1.00 sapiRate=0 volume=80 runId=1 voice=default` → `action=Speak ... outcome=started` → `[tts] outcome=completed exitCode=0 runId=1 failures=0` → `action=Speak ... outcome=completed exitCode=0 reason=done` → `action=Restore ... outcome=guarded reason=noLease`；无临时文本与进程残留。
- **语音门禁 / 延迟补播 / 去重**（调试壳命令台真发 `voice_session_update` / `announcement_enqueue`）：
  1. `recording`：P1 普通通知 `reason=voice_recording` 丢弃（未发声）；P0 `decision=defer reason=voice_gate_deferred waitMs=3000` 入延迟槽；
  2. 上报 `idle` → `voicePhase=captureDrain`；排空 300ms + 冷却 150ms 后延迟的 P0 自动补播（`Duck → tts speak runId=2 → completed → Restore`）；
  3. P0 播报中再发 P1 → `reason=content_sentence_wait` 排队，P0 结束后自动补播（`runId=3`）；
  4. 3 秒内同 `eventKey` 重复 → `reason=dedup` 丢弃。

## 边界与未做

- **未人工验证**：逐条扬声器听感（试听仅核对宿主 `completed exitCode=0` 与无残留，未做主观听感）、语音键真实按键（注入键被放行，自动化无法触发整链 duck/门禁上报，仅验证前端上报代码与宿主门禁）、连续 SAPI 失败熔断的真机触发（由单测 `circuit_trips...` + 日志 `failures=` 覆盖，真机未见失败）。
- `voice.announcements` 中 `preset` / `scenes` / `duckPlayback` / `duckPercent` / `maxFailuresBeforeCircuit` / `circuitCooldownSec` / `quietHours` 目前仅持久化与校验（`captureDrainMs` 已由前端传给 `voice_session_update`）；自动播报生产者、免打扰时段与预设过滤属 P1，本轮无任何自动播报。
- 内容会话（章节朗读/译文）注册表与句级检查点/抢占恢复属 P1，未做。

## 回退

- 设置项 `voice.announcements.enabled=false` 立即关闭所有新增播报；本轮无自动播报生产者，回退只需退回 0.6.77 安装包。
- `volume_controller` 的 `noPlayer` 放行仅影响无播放器场景的 Duck 判定，不改写任何播放器音量。
