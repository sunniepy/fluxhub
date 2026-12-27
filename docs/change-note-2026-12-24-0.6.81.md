# FluxHub 0.6.81 变更说明（2026-12-24）

主题：**听感修复——duck 按目标衰减 dB 反算 + 120 ms 分步淡出/淡入 + 启动空窗隐藏（SAPI 握手）+ 连续播报音量漂移修复**。默认行为不变（无自动播报生产者、不新增后台发声；只改「播放中播报」的压低方式与时机）。

## 背景

0.6.78 扬声器实听验收（`docs/audio-listening-verify-2026-12-24.md`）确认三个听感问题：

1. duck 压得过深：默认 `duckPercent=25` 时基线 80 → 目标 20，实测 440 Hz 伴奏从 −22.09 掉到 −74.97 dBFS（−52.9 dB），听感等于伴奏消失。mpv 音量刻度陡峭非线性，不能按百分比线性乘。
2. 切入/恢复各有静音空窗：duck 后 0.67 s 才起音（PowerShell + SAPI 冷启动），语音收尾后 0.86 s 才恢复伴奏。
3. duck 切入与恢复是约 40 ms 的硬切，持续音乐下可闻顿挫。

本轮按用户要求：**先改成按目标衰减 dB 反算（base 80 的 25% 目标落在 mpv 50 档附近）、加 80–150 ms 淡出/淡入、缩短/隐藏启动空窗，再用同一套 WAV 复验**。

## 代码改动

### `windows-shell/src/tts_queue.rs`
- `MPV_GAIN_TABLE` 用 0.6.81 的连续 WASAPI 回环实测重标（采样点锚定、逐档稳定 0.7 s 后取 1.5 s RMS、两轮均值；80 档绝对电平 −24.5 dBFS）：

  | mpv volume | 25 | 30 | 40 | 50 | 60 | 70 | 80 | 90 | 100 |
  | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
  | 增益（dB 相对 100） | −57.74 | −51.02 | −36.01 | −24.50 | −18.11 | −11.97 | −8.11 | −5.28 | 0.0 |

  旧表（0.6.78）把 50 档估浅约 5 dB（−19.60 vs 实测 −24.50）、25 档估浅约 16 dB（−41.46 vs −57.74），按其反算会偏深，故重标。0.6.78 的旧标定存在采样空窗（采集只覆盖测量段、跳过了 settle 段导致时间轴漂移），本轮改为全程不间断采集 + 样本锚定。
- `duck_target(current, pct)`：`want_db = mpv_gain_db(current) − duck_attenuation_db(pct)`，二分取「增益不超过 want_db」的最高档位（不高于原音量、不低于 `DUCK_FLOOR=5`）。默认 `duck_target(80, 25) = 56`（增益差 12.42 dB，目标 −12.04 dB）；`(100,25)=69`、`(50,25)=39`、`(10,25)=7`、`(100,100)=100`、0% 封顶 40 dB 但绝不静音。
- 单测更新：`duck_target_inverts_mpv_curve_by_db_and_never_mutes`、`four_phases_idle_duck_speaking_restore`（期望 `Duck{from:80,to:56}`、写入 `[56,80]`）。

### `windows-shell/src/volume_controller.rs`
- 新增 `FADE_MS = 120`、`FADE_STEPS = 8`；`fade_steps(from, to, steps)` 按 dB 等分后反查 mpv 档位，单调且端点精确；`ramp_player_volume(from, to, version)` 每步前校验 `version`（外部改音量即 `fadeAborted`），写失败回退 `from` 并记 `volumeWriteFailed`。
- 两段式租约（hold → apply）：
  - `acquire` 支持 `hold: true`：只登记租约与目标，不写播放器（`reason="held"`、`applied=false`）；
  - 新增命令 `volume_apply { owner, volumeVersion? }`（`main.rs` 已注册）与 `VolumeState::apply_lease`/`mark_applied`，由播报执行器在 SAPI 就绪后调用，淡出写入；
  - `release` 对未 apply 的 hold 租约直接释放（`NoLease`，`reason=notApplied`）不写回；`externalVolumeChange` 判定容忍 mpv 10 Hz 快照滞后。
- 修复连续播报音量漂移：`VolumeState` 增 `applied`、`last_written`、`last_written_version`，`effective_volume()` 在版本匹配时优先返回控制器自记的最近写入值，抵消 mpv 快照滞后（0.6.81 首轮实听曾出现 80→75→70→43 漂移，即因下一条 acquire 读到上一条淡出中的快照）。
- 日志：`[volume] acquire … saved=80 target=56 pct=25 outcome=held`、`[volume] duck … from=80 to=56 attenDb=12.42 fadeMs=120 outcome=applied`、`[volume] release … from=56 to=80 attenDb=-12.42 fadeMs=120 outcome=restored`；`status_json` 增 `applied`/`fadeMs`。
- 单测更新并新增：`acquire_uses_shared_duck_target_and_returns_version`（target 56）、`hold_lease_waits_for_apply_then_fades_on_release`、`fade_steps_are_monotonic_bounded_and_hit_endpoints`。

### `windows-shell/src/tts.rs`
- 新增握手脚本 `speak_script_handshake`：先建 SAPI、读文本、设音量，写 `ready` 标记后轮询 `go` 标记（5 ms，8 s 超时退出），收到后才 `Speak`。
- 新增 `arm_speak(args)`（不隐式杀旧进程，`handshake=true`）、`wait_ready(run_id, timeout_ms)`、`go_speak(run_id)`；`speak`/`speak_raw` 保持原行为（`handshake=false`）。返回 JSON 增 `handshake` 字段；临时文件清理兼容 `.ready`/`.go`；新增单测 `handshake_script_waits_for_go_after_ready`。

### `windows-shell/src/announce.rs`
- `PolicyConfig` 增 `duck_playback: bool`（默认 true）、`duck_pct: i32`（默认 `DUCK_PCT`，钳制 10..80）；解析 `duckPlayback`/`duckPercent`；`to_json` 增 `duckPlayback`/`duckPercent`/`duckAttenDb`。
- `make_actions` 的 target 改为 `tts_queue::duck_target(100, self.config.duck_pct)`。
- 执行器：`Action::Duck` 读策略；关闭时 `outcome=skipped reason=duckPlaybackOff`；开启时以 `hold:true` 调 `volume_acquire`，记 `duck_held`。`Action::Speak` 改为 `arm_speak` → `wait_ready(3 s)`（超时/失败即 stop 并记 `failure`）→ 若该请求处于 held 则 `volume_apply`（失败 `applyFailed` 并 stop、记 `duckApplyFailed`）→ `go_speak` → 等退出并记录 outcome；`Action::Restore` 清 `duck_held`。

### 探针 `scripts/probe-windows-contract.mjs`
- `announce uses one dedicated serial action executor` 改断言 `tts::arm_speak`/`tts::wait_ready(run_id, 3_000)`/`tts::go_speak`；`main.rs registers volume commands` 增 `volume_apply`。
- 新增 4 条：`tts handshake hides duck startup gap until SAPI is ready`、`duck target inverts measured mpv dB curve`、`volume controller fades duck in/out and supports hold/apply`、`announce wires hold/apply and settings duckPercent` → **150 passed / 0 failed**。

## 验证

| 项目 | 结果 |
| --- | --- |
| windows-shell GNU 单线程单测 | **318 passed / 0 failed / 11 ignored**（+3：`handshake_script_waits_for_go_after_ready`、`hold_lease_waits_for_apply_then_fades_on_release`、`fade_steps_are_monotonic_bounded_and_hit_endpoints`；并行跑时 `ai_derived`/`asr` 5 条既有时间敏感用例偶发失败，单线程全绿，与本轮改动无关） |
| `probe:win` | **150 passed / 0 failed**（0.6.80 为 146/0，+4） |
| `npm run check` / `probe:playlist` | 通过 / ALL PASS |
| release build 5 gates | 全 PASS（frontend / probe-win 150:0 / probe-playlist / msi-build / msi-stale） |
| MSI | `FluxHub_0.6.81_x64_en-US.msi` SHA-256 `9F271C06C5129D27F94BFD51A15AE1AC24593B1C5B8B5AB51D0EE9ED0432171B`（同版本二次重建：修正增益标定后重打） |
| 安装 | 用户级覆盖安装（`user-install.ps1 -Msi`）全 PASS；安装 exe SHA-256 `A5F4116396A5212F73CD79765E1E2DBD5F60F514EE75863E061821535876573F`，与 MSI payload、`user-install-report.json` 三方一致 |

> 发布过程同前：`release.ps1` 管理员 MSI 卸载步骤在本机非提权环境失败，改用既定 `user-install.ps1 -Msi` 完成覆盖安装与校验；0.6.81 经过「首建（旧表）→ 实听发现增益标定偏差与音量漂移 → 重标+`effective_volume` 修复 → 同版本重建并覆盖安装 → 复验」两轮。

## 真机验证（同套 WAV 复验）

- 环境：FluxHub 0.6.81（Explorer 启动 PID 4316，诊断端口已由用户级环境变量临时注入，测后已清除并正常重启 PID 42116）；系统输出临时 30% 取消静音，测后恢复原状态 **50% + 静音**；测试视频 `duck-test-81.mp4` 已停播，无 mpv/ffmpeg/临时文本残留。
- 证据：`docs/ui-audit-0.6.41/verify-0.6.81/audio/`（`lb-t2-trial-repeat.wav`、`lb-E-queue2.wav`、`lb-D-baseline.wav`、`lb-D-duck.wav`、`calib-b.wav`、`calib-c.wav`），详见 `docs/audio-listening-verify-0.6.81.md`。
- 结论摘要：
  - duck 稳态：baseline 440 Hz −22.1 dBFS → duck 稳态 −36.5 dBFS（−14.4 dB；标称 −12.42 dB，差约 2 dB 属标定/混音波动），0.6.78 为 −53 dB 近似静音；
  - 淡出/淡入：120 ms 分 8 档 dB 渐变，日志 `fadeMs=120`，音频上 3.25→3.35 s 完成过渡，无数字削波；mpv/Windows 端点自身对电平变化有约 2–3 s 的过冲-回落（单次直写与 4 步/8 步淡变均有，非本实现引入）；
  - 启动空窗：duck 起始→语音起音 0.67 s → **0.41 s**；语音结束→恢复起始 0.86 s → **≈0 s**（`tts outcome=completed` 后立即 release）；
  - 连播间隔仍约 1.7 s（每条仍冷启一次 PowerShell/SAPI，属「常驻/预热 SAPI」后续项，本轮未做）；
  - 连续播报后 `volume_status` 收尾 `current=80, ducks=1, restores=1, guarded=0, failures=0, lastReason=restored`，实测尾音电平与基线差 +0.2～0.4 dB，无漂移；
  - 默认试听 6 字：语音 1.27 s、峰值 −18.48 dBFS、0 削波，与 0.6.78 一致；触发→起音 0.88 s（0.6.78 为 0.94–0.95 s 按钮 / 约 0.74 s CDP）。

## 说明与遗留

- 0.6.81 首轮（旧表）录音曾误写入 `docs/ui-audit-0.6.41/verify-0.6.78/audio/` 并覆盖了其中 `lb-t2-trial-repeat.wav`、`lb-E-queue2.wav` 两份旧证据（时间戳 12-24 23:18）；0.6.78 的对应数值仍以 `docs/audio-listening-verify-2026-12-24.md` 表格为准，这两份 WAV 现为 0.6.81 中间构建录音，引用时注意版本。
- 下一步（用户已指定）：接业务事件生产者（`announcement_enqueue` 按 scene + priority 接入语音指令结果/任务完成/播放失败/直播错误等，并消费 P0 `visualRequired` 的 OSD 视觉提示）；「常驻/预热 SAPI」以缩短连播间隔与首次起音延迟属后续 P1 听感优化项。
