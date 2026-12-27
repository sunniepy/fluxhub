# 变更说明：批 4 / C4 `asr_stream` 路线 A + mask-k（2026-12-20 13:35）

基线：**0.6.56**（批 2.5、OSD-1～8、批 1 已编码未发版）。**未升版本、未出包、未发版**。
触发：用户「继续」，按批 1 变更说明的「下批起点」推进。
设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §5 批次表、§7.2 O1–O7、§7.6 C4、§7.8 事件协议、§7.17（F9 / VAD 切点 / mask-k + 尾部确认窗）、§7.18 D1/D2/D6、§10.3 流式策略；`docs/review-live-translation-2026-12-20.md` P0-2 路线 A 与 P1-1。

## 1. 落地内容

### 1.1 新模块 `windows-shell/src/asr_stream.rs`（C4 路线 A，段事件内部生产者）

**路线 A 的内核零改动**：`AsrCommand::StartCapture{slice_s}` 的 2–4s 契约钉死在 5 处（F9），因此流式切窗完全在壳层做——连续 PCM 按批窗口累积 → 一次 `--srt --keep-tags` 粗筛 → mask-k 冻结前缀出草稿 → 只在段尾开 2–3 个帧精确前缀窗做 LSA-2 确认 → 末窗强制定稿。内核 seam / manifest / 内核单测零改动。

- **纯策略层（零 IO，常规单测全覆盖）**：`tokenize`（英文按空白、CJK 逐字、CJK 后标点跟随，保留字节范围）/ `prefix_text` 原样子串 / `lcp_tokens` / `mask_k_for`（n≥10 用 k=5、6–9 降到 3、≤3 不 mask）/ `mask_prefix` / `Lsa2`（`agreed=max(agreed,LCP(prev,cur))` 单调不回退，7.13 实测 0→15）/ `StreamSlicer::ingest_srt` / `tail_bounds` / `confirm_window`。
- **三条实测约束固化**：F2（粗文本尾词永不直接上屏/送译 → mask-k + 段尾确认窗）、F5（窗口尾假句号须叠加 VAD ≥400ms 静音与连续两窗确认）、F6（切点严格 `(ms*16000+500)/1000` 整数帧、无左 padding；末窗取 `VAD end_ms + 456ms`）。
- **参数表集中一处**：`BATCH_WINDOW_MS=30s`（O1 30–60s）、`MASK_K=5`、`TAIL_WINDOWS=3`、`TAIL_STEP_MS=500`、`SILENCE_GAP_MS=400`、`CONFIRM_PAD_MS=456`、`TAIL_START_MS=6500`、`MIN_PREFIX_MS=2000`、200ms 轮询节拍。
- **四条 seam 可注入**（单测不联网、不起 FFmpeg、不碰全局 `SegmentBus`）：`WindowSource`（`FileWindowSource` / `PcmTailSource` / `Box<dyn WindowSource>`）、`SrtRecognizer`（`SenseVoiceSrt`）、`PrefixRecognizer`（`SenseVoicePrefix`）、段事件 `sink` 闭包 + `report` 统计回调。`run_stream` 生产循环同时被单测与真机复用。
- **D1/D2/D6 收口**：只读 `live_state::current_gen()`（不自行 bump），每步 `gen_matches` 校验，换台由 `live_bilingual::stop` 统一 bump 后生产者自然退出；段事件**只 push `SegmentBus`**，状态/错误才走 `engine::emit_live_state`（`asr.state` / `live.error` 白名单）。`publish` 代次不符计 `discarded`，不写通道。
- **§7.8 时间轴**：段事件 `startMs/endMs` 相对采集起点，`run_stream` 按窗口真实帧数累加 `window_offset_ms`，多窗口不重复从 0 起（ASS 不串轨）；`tail_bounds` 换算回窗口相对毫秒再交给 `stream_prefix`。
- **作业与命令**：`asr_stream_start { path?, windowMs?, maskK?, tailWindows?, lang? }` / `asr_stream_stop` / `asr_stream_status`；`path` 给定时走文件（WAV / 裸 PCM）窗口源用于真机复验与运维，不给时 FFmpeg dshow 连续录裸 PCM（`PcmTailSource`，与 `voice_start` 同款写法，200ms 节拍轮询，Drop 时 kill + 删临时文件）；`status` 暴露窗口/段/草稿/定稿/ASR 调用数/mask 词数/丢帧/假句号拦截/丢弃/错误与通道水位。
- **前置门禁**：`start` 校验 `com.acme.asr` 已启用、且 `live_bilingual` 双轨已开（D6 唯一编排者先就位，否则段事件无人消费会积压到 64 上限）。

### 1.2 `asr.rs` 复用接口（壳内，不改既有命令语义）

- `AsrSeg` 及字段改 `pub(crate)`，供 C4 直接消费 0.6.53 的 C1/C2 成果。
- 新增 `pub(crate)`：`stream_srt`（一次 `--srt --keep-tags` 粗筛，SenseVoice 不可用时降级单段纯文本，`endMs` 用实际时长，O6 原文轨不断）、`ms_to_frames` / `wav_layout` / `wav_frames` / `wav_window` / `pcm_window`（帧精确切片与 44 字节 WAV 头重写，严格 16k/mono/s16le）、`stream_prefix`（帧精确前缀 + 同一条引擎降级链）、`dshow_device` / `ffmpeg_path`。
- 既有 `asr_probe` / `asr_listen` / `asr_recognize_file` / `asr_translate_file` / 语音键语义零改动。

### 1.3 接线与前端入口

- `main.rs`：注册 3 条 `asr_stream_*` 命令；`play_open` 换台先 `asr_stream::stop()` 再 `live_bilingual::stop()`（后者 bump 唯一代次）；`RunEvent::Exit` 加 `asr_stream::shutdown()`，不留孤儿 FFmpeg。
- `PlayerView.svelte`：控制条与移动端 `.pi-tracks` 各加「语音识别流」按钮 → `asr_stream_start/stop` + 回读 `status`，失败只在按钮 title 提示；`remote.ts` 的 `FEEDBACK_TEXT` 加 `live_asr`，统一走 D13 `feedback()`（transient / 语义 key）。

## 2. 验证（全绿）

| 项目 | 结果 |
|------|------|
| GNU 工具链 `cargo test --bin fluxhub --offline` | **147 passed / 0 failed / 7 ignored**（基线 131/0/6，新增 16 常规 + 1 ignored），0 编译警告 |
| 真机 ignored（临时 Hy-MT3 @8080 + 本机 SenseVoice） | **7/7 PASS**，新增 `asr_stream_real_srt_and_tail_confirm`（`FLUXHUB_ASR_FIXTURE=D:\FunASR\sample-zh.wav`：真实批 SRT 粗筛 → mask-k 草稿 → 段尾确认窗 → final 事件，1.75s） |
| `npm run check` | 191 modules 构建通过，0 类型错误 |
| `probe:win` / `probe:playlist` | **102-0** / ALL PASS |
| 新增常规单测覆盖 | 词元字节范围与原文前缀、15 词口径与 mask-k 短句降档、LSA-2 单调无回退 15/15、粗筛只出草稿绝不定稿、尾部确认窗 ≤3 且帧精确末窗、3 窗同 seq 定稿与调用上限、VAD 静音确认挡假句号、单调前缀拒绝乱序帧、seq 单调与 `<\|xx\|>` 语种回退、**多窗口时间轴偏移不重叠 / `run_stream` 累加窗口偏移**、注入式编排只写内部 sink 不 emit、stop 立即退出、旧代次丢弃、帧换算无左 padding |
| 环境 | 临时 llama-server 已停，8080 无监听；新增源码/文档乱码与模板占位符扫描 0 命中 |

## 3. 取舍与残留

- **每句 ASR 调用 12 → ≤3**：批 `--srt` 粗筛算 1 次，尾部确认窗按 `tail_bounds` 实际长度（本夹具 1–2 窗）执行；`tail_windows` 上限 3，与 7.17 C 的「3 窗/句、省 75%」一致，终版滞后不变。
- **采集源可插拔**：生产 `PcmTailSource` 用 FFmpeg dshow 连续录裸 PCM；mpv 音频流 / 直播 HLS 音频管道尚未接入（需新增 `WindowSource` 实现，编排者零改动）。文件源 `path` 供真机复验与运维。
- **降级链**：`stream_srt` / `stream_prefix` 复用 `pick_engine` 的 SenseVoice → Nano → Whisper → SAPI（O6）；非 SenseVoice 时无 `--srt` 时间轴，退化为单段纯文本 + 实际时长。
- **未做**：`temperature=0`（F5 的流式重译一致性，留批 3）、转写缓存（O5）、热词/易错词表（O7）、manifest `engine`/`hotwords` 字段、D7 分桶配额与 D8 `task` 前缀、缓存落盘、在线真实 Key、F10 残余 `WinHttpCloseHandle`。
- **下一批**：批 5 `tts_queue`（D5，只接 `final:true` 段 + ducking 四态）；AI 候选 E（增量摘要）排在批 1/C4 之后。

## 4. 下批起点

批 5 声音翻译：新增 `tts_queue.rs`，只消费 `final:true` 段、单句合成队列（复用 `tts.rs::reap_locked` 轮询）、ducking 显式四态（`idle → duck(记原音量) → speaking → restore`），异常 / 换台 / `tts_stop` 一律 `restore()`；`temperature=0` 与「定稿才 TTS」一起落。如需出包，升 **0.6.57** 走完整发版验收。
