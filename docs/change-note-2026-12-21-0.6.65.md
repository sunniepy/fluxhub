# FluxHub 0.6.65 变更说明（2026-12-21）

主题：遥控语音键 **P0-3 hold/tap 双模 + 能量 VAD 自动收尾** 与 **P0-7 手势参数定参/抓包**。
基线 0.6.64（0.6.63 看门狗+取消，0.6.64 错误码+ducking）。设计依据 `docs/design-voice-key-2026-12-21.md` §4.3。

## 一、P0-3 hold/tap 双模（松手后按手势分流）

### 钩子侧 `windows-shell/src/remote_keys.rs`、`input_common.rs`
- 新增 `VOICE_HOLD_MIN_MS = 150`、`classify_voice_gesture(held_ms)`（≥150ms → `hold`，否则 `tap`）与
  `voice_up_payload(held_ms)`；钩子记 H 按下时刻、H 自动重复次数、LWin down→H down 延迟，`Voice up` 经
  `emit_key_with` 带 `{mode, heldMs}` 下发（`Voice down` 不变；`remote.rs` 的 Voice 键手势映射不变）。
- 每次松手写一行 `[remote-keys] voice_gesture mode=… heldMs=… repeats=… lwinToHMs=…` 到 `boot.log`（P0-7 抓包事实源）。

### 壳侧 `windows-shell/src/asr.rs`
- tap 参数常量：`VOICE_MAX_TAP_MS=10000`（从松手进入自动收尾起算）、`VOICE_TAP_SILENCE_MS=1200`、
  `VOICE_TAP_MIN_SPEECH_MS=200`、`VOICE_TAP_IDLE_MS=3000`、`VOICE_VAD_ABS_RMS=350`、`VOICE_VAD_NOISE_MULT=3`；
  看门狗轮询 `VOICE_WATCH_POLL_MS` 200→100ms。
- 新增纯状态机 `TapVad`（20ms/640B 帧，s16 RMS，阈值 `max(350, 底噪×3)`，底噪只在非人声帧慢跟踪）：
  人声 ≥200ms 且尾静音 ≥1.2s → `SpeechEnd`；一直无有效人声到 3s → `NoSpeech`；连续人声不截断（交 10s 墙钟上限）。
- `VoiceSession` 增字段：`mode / auto_end / auto_started_at / vad / vad_cursor / no_speech`；
  `voice_watch_step` 增 `max_tap` 参数：tap 墙钟超 10s → `Ended{reason:"timeout"}`；`auto_end` 时增量读 PCM 喂 VAD →
  `Ended{reason:"vad"|"no-speech"}`；看门狗推 `voice.ended{id, reason, durationMs}`，日志 `[asr] voice_auto_end`。
- `voice_stop {mode:"tap"}`：活跃会话**不立即停录**，`arm_voice_auto_end` 置 tap/auto_end 并回
  `{pending:true, autoEnd:true, id, mode:"tap", maxMs, silenceMs}`（重复 arm 不重置起点）；无会话/已收尾则按普通 stop 走。
- `voice_stop` 取走 `no_speech` 会话时走 `voice_unrecognized_reply`（`code:"unrecognized"`, reason `未检测到说话`），
  不把纯静音送进识别引擎（防幻觉文本）。

### 前端 `src/lib/stores/remote.ts`
- `remote:key` 的 Voice 解析 `mode`（缺失/非法按 hold 兼容旧钩子，不建第二份阈值表）；`handleVoice(state, mode)`。
- `mode==='tap'` 松手走 `handleVoiceTapUp`：调 `asr_voice_stop {mode:'tap'}`；回 `autoEnd/pending` → `voiceAutoEnd=true`，
  保持 `voiceActive` 与 duck，OSD sticky「正在聆听… / 说完自动结束」，等 `voice.ended` 交既有 `onVoiceEnded` 无参 stop 取结果。
  - 旧壳忽略 `mode` 直接回识别结果时按普通结果收尾；
  - `voice.ended` 抢在 tap 回包前到达（或取消）时，迟到回包不置自动收尾态（防卡死）；
  - 自动收尾中再按语音键：先 `asr_voice_cancel` 旧会话再开新一轮；Esc/菜单/返回取消照旧；duck 持续到真正终态才还原。
- `finishVoice` / `cancelVoice` / `onVoiceEnded` 复位 `voiceAutoEnd`。

## 二、P0-7 手势参数定参 + 抓包核对脚本

- 参数定值（单源与依据见 `docs/g23pro-calibration.md` 新增章「语音键手势参数（P0-7，2026-12-21 定参）」）：
  `VOICE_HOLD_MIN_MS=150ms`（固件瞬时拍 ≈1ms vs 有意按住 ≥300ms 居中）；`WIN_TAP_GRACE_MS=140ms` 未改（实测 LWin→H 1–6ms，
  留待 P0-4 做可配/自愈）；tap VAD 1.2s 尾静音 / 10s 上限 / 3s 无语音收尾 / 0.2s 最短人声 / 20ms 帧 / max(350, 底噪×3)。
- 新增 `scripts/voice-gesture-report.mjs`（`npm run probe:voice-gesture`）：解析 `boot.log` 的 `voice_gesture` 行，
  汇总 hold/tap 次数与 heldMs 分位、H 自动重复占比、LWin→H 延迟，自动给结论（阈值可用 / 建议调至 N ms / 全 tap 属预期 / 警告接近 140ms）。
- 设计稿 §5 落地状态、§4.3 补「落地补充（0.6.65 实际口径）」。

## 三、验证

| 项 | 结果 |
|---|---|
| `windows-shell` 单测 | **236 passed / 0 failed / 11 ignored**（+9：钩子阈值边界与 payload 1；TapVad 尾静音/无语音/最短人声/连续人声 4；看门狗 tap VAD 收尾与 10s 上限 2；tap arm 幂等 1；无语音 unrecognized 回包 1） |
| `s3_remote_gate` | **5/5**（新增手势契约：阈值单源在钩子、`mode/heldMs` 字段、日志行、前端无自建阈值表、壳侧 tap 要素齐全） |
| 前端机检 `voice_verify.mjs` | **58/58 ALL PASS**（原 42 + tap 16：自动收尾/duck 保持/Esc 取消/旧壳兼容/事件抢先/自动收尾中再按与 hold 旧语义） |
| 既有回归 | `npm run check` 194 modules 0 错、`probe:win` 102/0、`probe:playlist` ALL PASS、`osd_verify` 42/0、`channel_verify` ALL PASS、`osd_static_check` 28/0、几何 PASS |
| 抓包脚本自测 | 混合样本（5 tap ≈1–5ms + 5 hold 620–2200ms → 阈值可用 exit 0）、全 tap（→ 属预期 exit 0）、贴太近（180/190ms → 建议 185ms exit 1） |

**真机限制（如实说明）**：键盘钩子按设计放行 `LLKHF_INJECTED` 注入事件，遥控语音键的物理按压无法脚本伪造；
P0-7 的「按住 2s 真实序列」待手边有 G23 Pro 时按 `docs/g23pro-calibration.md` 复核步骤按 10 次并跑 `npm run probe:voice-gesture` 回填；
本次真机只做已装版本的启动/界面核对。tap 路径由 9 条壳单测（合成 PCM 拨帧/拨钟）+ 16 条前端机检覆盖。

## 四、产物与已装核对（2026-12-21 21:22）

- MSI：`windows-shell\target\release\bundle\msi\FluxHub_0.6.65_x64_en-US.msi`，99,663,872 B（95.05 MiB），sha256 `C9C6E2DA2B170286B2BCC18B564E46D053962FECFBE385A4D297598368A05777`。
- 已装 exe：`%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe`，29,729,138 B，file version **0.6.65**，sha256 `7B302F87AA24449C25594008D615618A1C4ECEA72EA5C3A628DD7BC0A449917D`（user-install.ps1 六步全 PASS，MSI 载荷与安装 exe 摘要一致）。
- 真机核对：Explorer 启动 PID **73184**；`boot.log` 该次启动 10 行无 panic，含 `[remote-keys] 键盘钩子已安装`；截图 `docs/ui-audit-0.6.41/verify-0.6.65/boot-0.6.65.png`（左下 v0.6.65）、`settings-0.6.65.png`（切到设置页正常）。核对后已还原窗口置顶、无 mpv/ffmpeg 残留、FluxHub 保持运行。
- 真机未触发语音按压（注入事件被钩子按设计放行），手势/自动收尾由 236 条壳单测（含 9 条新增）+ 58 条前端机检覆盖；真机按 `docs/g23pro-calibration.md` 复核步骤补按后跑 `npm run probe:voice-gesture` 回填即可。
