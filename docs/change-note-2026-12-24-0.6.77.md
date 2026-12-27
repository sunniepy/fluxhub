# FluxHub 0.6.77

- 版本：0.6.76 → 0.6.77（patch）。
- 主题：通用语音播报 P0-B 第一步——唯一 Volume Controller 与 `volumeVersion`，三处音量写入收敛。
- 状态：已发布、用户级覆盖安装、真机复核通过。

## 背景

技术详设 v1.0 §5.2 指出三处各自写 `player_cmd volume`（`remote.ts` 语音键、`tts_queue.rs` 声音翻译、`main.rs` 手动音量）且各自缓存 `original`，外部改音量后旧恢复会覆盖用户新值。本轮按「先接 Volume Controller，再删各自保存的 original」的顺序落地唯一所有权与版本令牌。

## 代码改动

### 1. `windows-shell/src/volume_controller.rs`（新增）

- 单一 `VolumeState { current, saved, ducked, owner, version }` 为唯一真值，`static STATE: OnceLock<Mutex<VolumeState>>`；纯策略层零 IO 可单测。
- `acquire(owner, pct)`：`player::info()["state"]["volume"]` 回读当前音量，复用 `tts_queue::duck_target` 计算压低目标（25% 且不低于 `DUCK_FLOOR=5`），下发一次 `player_cmd volume`，返回本轮 `volumeVersion` 令牌；同 owner 幂等、异 owner 记 `ownerConflict` 拒绝、无播放器/音量 0 不写音量。
- `release(owner, volumeVersion)`：仅当 owner 与 version 同时匹配、且压低期间无外部音量变化才恢复 `saved`；否则记 `guarded` 放弃恢复，绝不覆盖用户最新操作；令牌过期或归属不符同样放弃。
- `external_write(reason)` / `session_switch()`：递增 `volumeVersion`、清租约、同步 `announce::sync_volume_version`；手动音量/静音与换台/换片都使在途恢复自动失效。
- 新增宿主命令 `volume_acquire` / `volume_release` / `volume_status`；`shutdown` 在退出时按 `saved` 恢复，避免音量残留。

### 2. `windows-shell/src/announce.rs`（改造）

- `Action::Duck` 真正调用 `volume_controller::acquire`，成功后把 `volumeVersion` 回写调度器并进入 `ducking`；失败记 `duckFailed`、写入 `duck_failed` 集合，紧随其后的 `Speak` 被 `stale()` 以 `duckFailed` 跳过，不绕开用户音量发声。
- `Action::Restore` 真正调用 `volume_controller::release`，日志记录 `restored`/`guarded` 与原因；`stale()` 对 `Restore` 豁免 `cancelled`，即使请求被取消也归还音量租约，避免音量残留。
- `bump_volume_version` 改为 `sync_volume_version(version)`，由唯一控制器推送版本，调度器不再自行递增。

### 3. `windows-shell/src/tts_queue.rs`（改造）

- `PlayerVolume` 去掉自持 `AppHandle` 写入，实现改为委托 `volume_controller` 租约：`set()` 下降时 `acquire("translation")`、恢复时 `release("translation")`；`TtsQueue` 内 `saved`/`duck_target_value` 仅用于纯策略与外部改动判定。
- `tts_queue_status` 新增 `volumeVersion`、`volumeOwner`、`contentSessionId` 字段（`contentSessionId` 暂为 `null`，待内容会话接线）。

### 4. `windows-shell/src/main.rs`（接线）

- `host_command` 入口幂等注入 `volume_controller::init(&app)`；注册 `volume_acquire` / `volume_release` / `volume_status`。
- `player_cmd` 在 `action` 为 `volume`/`mute` 时先 `volume_controller::external_write(action)` 再执行播放器命令。
- `play_open` 起播前 `volume_controller::session_switch()`。
- `RunEvent::Exit` 顺序：`announce::shutdown → volume_controller::shutdown → tts_queue::shutdown → tts::shutdown → player::shutdown_from_app`。

### 5. `src/lib/stores/remote.ts`（联动）

- `duckStart(round)` 改为 `volume_acquire { owner: "voice-round-N", pct: 25 }`，只保存本轮 owner 与令牌，不再缓存 `original/ducked`；`duckRestore(round)` 改为 `volume_release` 并按回包同步 `state.volume`。
- `duckYieldToUser()` / `yieldVoiceDuck()` 改为释放当前租约；`bumpVolume` 先 `await duckRestore()` 再以宿主真实音量为基准叠加。
- 删除本地 `DUCK_ECHO_GRACE_MS` 回声判定，播放器快照直接写入 `state.volume`（外部改动保护在宿主控制器）。

### 6. `scripts/probe-windows-contract.mjs`

- 第 10 组最后一条改为「captureDrain 保留且 announce 不直接出现 player_cmd」；新增第 11 组 9 条 P0-B 契约断言（唯一状态、owner+version 守卫、外部写入/会话切换递增、Duck/Restore 委托、`sync_volume_version`、命令注册与退出顺序、tts_queue 委托、remote.ts 租约化）。
- `probe:win` **125/0 → 134/0**。

## 验证与发布

- windows-shell GNU 单线程：**303 passed / 0 failed / 11 ignored**（新增 8 条纯策略单测：目标口径、幂等、异 owner 拒绝、owner+version 释放、过期令牌/异 owner 守卫、用户改音量不覆盖、无播放器/音量 0 不写、会话切换清租约）。
- 内核 lib `--no-default-features`：**320 passed / 0 failed**。
- `npm run check`（tsc + vite build）通过；`probe:playlist` ALL PASS；改动文件 clippy 零告警。
- 发布门禁 5/5 PASS；MSI SHA-256 `4D12EE186FF35B61459F5ADC0E9940F8D558DAB5A0E5BB4579BEE973C571E397`；安装 exe SHA-256 `10CBAB50A4B9991F7C1DD3FD14F42AAF9DB47AD0FD3D5231C7AF2AAC234EC812`；8 checks 全 PASS，三方一致。
- Explorer 启动 PID **33856**，`boot.log` `[window] setup ready`，版本 v0.6.77，无 ERROR/panic。

## 真机复核结论：通过 ✅

证据：`docs/ui-audit-0.6.41/verify-0.6.77/077-volume-up-osd.png`。

| 场景 | 结果 |
| --- | --- |
| 导入测试 m3u（30s 本地 MP4）并起播 | 起播成功，`[player] 首帧 1085ms`；`[volume] external reason=sessionSwitch version=2` |
| 遥控音量加 ×2 / 减 ×1 | 日志依次 `[volume] external reason=volume version=3/4/5`；OSD 显示「音量 110」正常 |
| 静音后音量加 | `reason=mute version=6`、`reason=volume version=7`；播放正常至结尾 `[player] 播放到结尾` |
| 收尾 | 清空测试列表、删 `.tmp-verify/p0b-test.m3u`、无 mpv/ffmpeg 残留、PID 33856 保留运行 |

## 边界与下一步

- 本轮完成 P0-B 的「唯一 Volume Controller + volumeVersion + tts_queue/remote.ts 接入」；P0-B 剩余：`voice_session_update` 与 `recording/processing/captureDrain(300ms)/cooldown(150ms)` 语音门禁、前端语音状态上报、排空期 TTS 启动 0 的验收。
- 未做真机扬声器试听与语音键 duck 整链手测（语音键由 `LLKHF_INJECTED` 放行，注入键无法触发，需用户实地按 Win+H / 遥控器；归 P0-C 验收）。
