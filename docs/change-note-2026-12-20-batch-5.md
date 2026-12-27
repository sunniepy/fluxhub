# 变更说明：批 5 声音翻译 `tts_queue` + ducking（2026-12-20 14:05）

基线：**0.6.56**（批 2.5、OSD-1～8、批 1、C4 `asr_stream` 已编码未发版）。**未升版本、未出包、未发版**。
触发：用户「继续」，按 C4 变更说明的「下批起点」推进。
设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §5 批次表、§7.18 F15 / D5 / D6、§10.5 声音翻译、§10.6 验收口径；`docs/review-live-translation-addendum-2026-12-20.md` P1-5。

## 1. 落地内容

### 1.1 新模块 `windows-shell/src/tts_queue.rs`（D5，声音路唯一出口）

**核心门禁**：只接 `final:true` 段且只接**已译出的定稿译文**——语音一旦播出无法回改，partial / 草稿只走字幕路（§10.5 第 1 条）。草稿、旧代次、重复 seq、空文本、degraded 一律拒收并分别计数。

- **纯策略层（零 IO，常规单测全覆盖）**：`duck_target`（原音量 20–30%、`DUCK_FLOOR=5` 不至于静音）/ `compress_cue`（超 400 字优先在句末标点收口，按字符计数而非字节，字幕路仍显示完整译文）/ `TtsQueue::submit` / `restore` / `stop` / `tick` / `status_json`。
- **ducking 显式四态（D5）**：`idle → duck(记原音量) → speaking → restore`，`Restore` 为可观测过渡态，恢复后立即回 `Idle`。`saved` 记 duck 前原音量，`duck_target_value` 记本次实际设下的值。
- **restore guard**：若 duck 期间用户/其它组件改过音量（当前值 ≠ duck 目标），说明当前值是用户意图，**主动不覆盖**并计 `guarded`；避免把用户手动调的音量冲掉，也规避 `player` 快照 10Hz 回读窗口的旧值问题（F15 点名的口径）。
- **背压**：`QUEUE_CAP=3`（§10.5 建议 2–3），超限丢最旧（说最近的话）；`SEEN_CAP=256` 有界 seq 去重，定稿不回改。
- **异常一律恢复**：`volume.set` 失败 / `speaker.speak` 失败 / 队列被清空 / `stop` / worker 退出，全部经 `restore()` 回 `Idle`；无播放器时 `SkippedDuck`（念译文但不写音量、不留待恢复状态）。
- **两条可注入 seam**：`Speaker`（`speaking` / `speak` / `stop`）与 `VolumeControl`（`current` / `set`）；生产实现 `SapiSpeaker`（`tts::status` 走 `reap_locked` 轮询、`tts::speak`、`tts::stop`）与 `PlayerVolume`（`player::info()["state"]["volume"]` 快照 + `player_cmd {action:volume}`）。
- **不在 `host_command` 同步路径合成**：命令只做门禁与配置；独立 `fluxhub-tts-queue` worker 按 80ms 节拍驱动 `tick()`。worker 每轮校验 `live_state::gen_matches(gen)`，换台即使漏调 `stop` 也会立即清队列并恢复音量。
- **参数表集中一处**：`QUEUE_CAP=3`、`DUCK_PCT=25`、`DUCK_FLOOR=5`、`MAX_CUE_CHARS=400`、`DEFAULT_RATE=1.15`（同传 1.0–1.3×）、`POLL=80ms`。
- **4 条宿主命令**：`tts_queue_start { rate?, duckPct?, voice? }` / `tts_queue_stop` / `tts_queue_status` / `tts_queue_submit { seq, text, final? }`（运维/验收注入）。`start` 门禁：`com.acme.tts` 启用 + 直播双轨已开（D6 唯一编排者先就位）；代次只读 `live_state::current_gen()`，**不自行 bump**（D1）。

### 1.2 接线（D6 唯一编排者收口）

- `live_bilingual.rs` 增 `VoiceSink` seam 与 `LiveEngine::with_voice()`（不改 `new` 签名，既有 10 个单测零改动）；`flush` 里**只有 `pending`（恒为 final 段）且译文成功回填**才 `submit(gen, seq, true, &tr)`，degraded 保留原文、绝不合成。生产实现 `QueueVoice` 调 `tts_queue::submit_final`，声音队列**不自行消费 `SegmentBus`**，避免两个消费者争抢。
- `live_bilingual::stop` 先调 `tts_queue::stop()`（清队列 + 停朗读 + 强制 restore）再 bump 唯一代次；`play_open` 换台经它统一收尾。
- `main.rs`：注册 `mod tts_queue` 与 4 条命令；`tts_stop` 连带 `tts_queue::stop()`；`RunEvent::Exit` 先 `tts_queue::shutdown()` 再 `tts::shutdown()`（先恢复音量，再杀 SAPI 子进程）。
- `tts_queue::submit_final` 的旧代次分支立即 `restore()`，不等 worker 轮询（换台在途提交的兜底）。

### 1.3 `temperature=0` 与前端入口

- `translate_online.rs` 的 `openai_body` / `openai_batch_body` 两处 `temperature` 由 `0.2` → `0`（F5 流式重译一致性：同文多次请求禁止采样抖动），单测加单句/批量两处断言。
- `PlayerView.svelte`：控制条与移动端 `.pi-tracks` 各加「声音翻译」按钮 → `tts_queue_start/stop` + 回读 `tts_queue_status`（`on` / `phase` / `spoken`），失败只在按钮 title 提示；`remote.ts` 的 `FEEDBACK_TEXT` 加 `live_voice`，统一走 `feedback()`（transient / 语义 key）。

## 2. 验证（全绿）

| 项目 | 结果 |
|------|------|
| GNU 工具链 `cargo test --bin fluxhub --offline` | **161 passed / 0 failed / 8 ignored**（基线 147/0/7，新增 14 常规 + 1 ignored），0 编译警告 |
| 真机 ignored（临时 Hy-MT3 @8080 + 本机 SAPI / SenseVoice） | **8/8 PASS**，新增 `sapi_speaker_reports_idle_through_reap_locked`；其余 7 项含 `asr_stream_real_srt_and_tail_confirm`、`live_bilingual_real_dual_track_with_local_llama` 全部复跑通过 |
| `npm run check` | 191 modules 构建通过，0 类型错误 |
| `probe:win` / `probe:playlist` | **102-0** / ALL PASS |
| 新增常规单测覆盖 | duck 目标 20–30% 带 floor、超长译文按句末标点压缩（字符计数）、只接 final 段、旧代次/重复/空文本拒收、cap=3 丢最旧保留最近、四态 `idle→duck→speaking→restore` 与两次音量写入、restore guard 不覆盖用户音量、中途 stop 清队列并强制恢复、无播放器不 duck 仍念、音量失败与合成失败都不停在 duck、status 可观测；`live_bilingual` 侧 2 项：只有 final + 成功译文才提交 VoiceSink（顺序 4/3/2/1、文本为译文）、degraded 与旧代次不达声音路 |
| 环境 | 临时 llama-server 已停，8080 无监听；新增源码/文档乱码与未替换文档占位符 0 命中（仅 3 处合法 Rust 内联格式串 `{e}` / `{gen}` / `{i}`） |

## 3. 取舍与残留

- **声音路输入是译文而非原文**：D5 的「只接 `final:true` 段」在段事件契约层表现为门禁，实际合成的是 `live_bilingual` 回填后的中文定稿；字幕路仍显示完整译文，TTS 文本超长才压缩。
- **ducking 用现有 mpv 音量，不做混音总线**：整轨降到 25% 而非独立音轨混音，符合 §10.5「ducking 原声到 20–30% 或整轨替换」的可选口径，无需新 mpv 命令 / 内核 seam。
- **快照口径**：`PlayerVolume::current()` 来自 10Hz 快照泵；restore guard 保证即使快照滞后或用户中途调音量也不会写错值。
- **未做**：批 3 共用层增强与 D7/D8 编码、`translation_route` 前端入口、缓存落盘、在线真实 Key、F10 残余 `WinHttpCloseHandle`、AI 候选 A–F 编码、mpv/HLS 音频管道采集源、热词/易错词表（O7）、转写缓存（O5）。
- **§5 批次表主线至此全部编码完毕**（批 1 / 2 / 2.5 / 4-C4 / 5）；电影场景仍按用户决定暂缓。

## 4. 下批起点

若继续：① `translation_route` 前端入口（§9.4，避免后端可切而 UI 无法选）；② D7 分桶配额 + D8 `cache_key` 加 `task` 前缀（批 3 前置，修 F16/F17）；③ 缓存落盘 / 转写缓存 O5；④ AI 候选 E（增量摘要）编码。
**如需出包**：升 **0.6.57** 走完整发版验收（`release.ps1` → MSI → `user-install.ps1` → 插件/契约/真机全量复验）；在此之前工作树保持 0.6.56 基线、未升版本、未出包、未发版。
