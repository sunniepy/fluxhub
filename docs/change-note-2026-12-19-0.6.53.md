# FluxHub 0.6.53 变更说明：ASR 真时间轴 + 语种标签 + ASR→MT 串联（`asr_translate_file`）

日期：2026-12-20 ｜ 版本：0.6.53（相对 0.6.52 升 patch）

## 背景

0.6.51 接入本机 FunASR（SenseVoice 主 / Fun-ASR-Nano 托底）后，`asr_recognize_file` 仍有三处半成品：`segments` 硬编码 `startMs:0,endMs:1000`、语种标签被 `clean_funasr_text` 一律剥掉（无法自动判源语言）、识别后没有任何翻译串联。设计文档 `docs/bilingual-scenario-design-2026-12-19.md` §7.6 的最小改造清单 C1–C6 中，本轮落地 **C1/C2/C3/C5/C6**（C4 流式切窗未做），并顺带修掉 **F1**（Hy-MT3 批量 n=1 退回裸译文，白丢一次请求且每次多走一次兜底）。

## 改动

### 1. `windows-shell/src/asr.rs`：SRT 真时间轴 + 语种标签（C1/C2/C3）

- 新增 `AsrSeg { seq, start_ms, end_ms, text, lang }`。
- `split_funasr_tags(raw) -> (Option<String>, String)`：取首个**小写 2–3 字母**标签作语种（`<|zh|>`→`zh`、`<|en|>`→`en`；`<|BGM|>`/`<|HAPPY|>`/`<|NEUTRAL|>` 等大写标签不算），其余 `<|...|>` 全部清掉并合并空白行；`clean_funasr_text` 复用它的文本部分，旧行为不变。
- `parse_srt_ms` / `parse_srt`：解析 `--srt --keep-tags` 标准 SRT（多块、CRLF、`,` 或 `.` 毫秒分隔），`seq` 取块序号（缺省顺序号），空文本块丢弃，返回「首个语种 + 段列表」。
- `run_sensevoice_raw(...extra)` 抽出公共调用；`run_sensevoice` 保留给语音键/旧路径；新增 `run_sensevoice_srt`（`--srt --keep-tags`），无有效段返回 Err 由调用方退回。
- `wav_duration_ms`：读 RIFF `fmt ` 的 byteRate 与 `data` 块实际大小算时长；`recognize_file_track` 把 SenseVoice 切到 SRT 真时间轴（文本 = 各段以空格拼接、语种 = 标签语种，否则回退请求语种/配置）；`--srt` 不可用或无段时退回纯文本单段，`endMs` 用真实时长（不再硬编码 1000ms）；其它引擎（Nano/whisper/SAPI）仍是单段 `0→时长`。
- `asr_recognize_file` 返回：`language` 改为实际检测语种（无标签时仍为请求语种），`segments[].language` 取段标签语种回退整体语种，条数/时间轴真实；无有效识别仍返回空数组。

### 2. `windows-shell/src/asr.rs` + `main.rs`：新增 `asr_translate_file`（C5）

- 命令入参 `{ path, language?, to? }`（`to` 缺省 `zh`），主流程：SenseVoice `--srt` 出段 → 各段文本分批送 MT → 返回
  `{ pluginId, engine, language(源), to, text, confidence, recognized, degraded, degradedReason, segments:[{seq,startMs,endMs,text,language,final,translated,cached}] }`。
- MT 分批：首批 4 句、之后每批 12 句（与 `bilingual.rs` 的 `CHUNK_FIRST/CHUNK` 一致），走新入口 `translate_batch_auto`。
- **译文缓存（O5）**：键 `sha256(norm(text) ‖ from ‖ to ‖ provider ‖ model)`（`norm`：全角 ASCII→半角、表意空格→空格、空白折叠 + trim），进程内 `HashMap`，满 4096 条清空（未落盘/LRU 淘汰留待后续）；命中即 `cached:true`、零 MT 推理。
- 降级语义：`from == to` 同语种直通不调模型；`com.acme.translate` 未启用/未配置 → `degraded:true`、`translated` 保留原文；批量失败 → 逐句 `translate_remote` 兜底，第一句也失败则本批剩余保持原文并 `degraded:true`（不伪造译文、不把 12 句 × 6s 拖死）；空文本段不送译。
- `translate_file` 为薄外壳（插件启用检查 + `ready_cfg()`），核心 `translate_file_core(args, mt_cfg)` 可注入配置，便于单测/真机自检。
- `main.rs` 派发 `"asr_translate_file" => asr::translate_file(&args)`。

### 3. `windows-shell/src/translate_online.rs` + `bilingual.rs`：F1 修正

- 新增 `translate_batch_auto`：0 句返回空；**1 句直走 `translate_remote`**（Hy-MT3 收到长度 1 的 JSON 数组只回裸译文，走批量必解析失败再兜底）；≥2 句走 `translate_batch_remote`。
- `bilingual.rs` 在线精修批次改用 `translate_batch_auto`，首批/尾批只剩 1 句时不再白丢一次请求。
- `Cargo.toml` 增加 `sha2 = "0.10"`（已在原依赖树/离线缓存中）。

## 验证

- `windows-shell` GNU 工具链 `cargo test --bin fluxhub --offline`：**87 passed / 0 failed / 4 ignored**（0.6.52 为 77/0/2；新增 9 个常规单测 + 2 个 `#[ignore]` 真机测试）：
  - `split_funasr_tags_extracts_first_lang_and_strips_all_tags`、`parse_srt_ms_reads_comma_or_dot_and_rejects_junk`、`parse_srt_handles_multi_blocks_tags_and_crlf`、`wav_duration_reads_byte_rate_and_data_size`、`mt_chunk_ranges_are_first_4_then_12`、`translation_cache_key_normalizes_and_isolates_backend`、`translate_segments_degrade_and_same_lang_passthrough`、`translate_batch_auto_single_vs_array_body`（真实 WinHTTP 回环 mock：单句 body 为纯文本、两句为 JSON 数组）；
  - **C6 夹具** `sensevoice_fixture_zh_text_timeline_and_language`（`D:\FunASR\sample-zh.wav`）：纯文本 == `欢迎大家来体验达摩院推出的语音识别模型。`，SRT 1 段 `610→5530ms`、`lang=zh`、文本无 `<|...|>` 残留；无 FunASR/夹具环境自动跳过；
  - **C5 降级口径** `translate_file_core_degrades_but_keeps_timeline`：真实夹具 + 未配置 MT → `segments` 带真时间轴/语种，`translated`==原文，`degraded:true`；
  - 真机 `#[ignore]`（临时起本机 Hy-MT3 `llama-server 127.0.0.1:8080`）：
    - `asr_translate_segments_live_local_llama`：2 句走真实批量 + 第二次全部 `cached:true`，译文均含中文，PASS；
    - `translate_file_core_live_zh_to_en`：中文夹具 zh→en，`degraded:false`、`online hit 85 chars / 216ms`、译文英文、时间轴 `startMs=610`，PASS。
- 前端 `npm run check`（tsc + vite build）PASS；`probe:win` **102 passed / 0 failed**；`probe:playlist` ALL PASS（`release.ps1` 内记录）。
- 发布：`release.ps1 -Bump patch -SkipInstall` 产出 `FluxHub_0.6.53_x64_en-US.msi`（94.82 MiB / 99,426,304 B，SHA-256 `699A53E325F50E7B50AEC2B238E465E6FF41F1F632EBFF8231130DD722E75BA5`）；`user-install.ps1 -Msi` 用户级覆盖 0.6.52 → 0.6.53 全项 PASS（exe SHA-256 `8759D77968CEC28CF38BD8CE5F64B61974DEC50C49E9F09595BE75E6F49A673A`）。
- 真机启动：Explorer 拉起 `0.6.53`（PID 17784），`boot.log` 显示持久库 `fluxhub.db` 加载 EPG 278 频道/15951 节目、窗口与键钩子就绪。

## 待完善 / 已知边界

- 新命令 `asr_translate_file` 本批只开放宿主命令，**前端暂无按钮入口**（设计为后续直播双轨/语音翻译共用底层）；真机验证以「生产函数 + 真 SenseVoice + 真 Hy-MT3」的 `#[ignore]` 测试完成，未在界面点击触发。
- C4 滚动切窗（`listen` 改静音切点 + LocalAgreement-2）、`live_bilingual.rs` 直播双轨、`backend_router.rs` 双通道调度、声音翻译仍未编码。
- 译文缓存仅进程内（重启清空，满 4096 清空），无落盘/LRU；转写缓存（音频 hash）未做，每次调用仍重跑 SenseVoice。
- 在线翻译公网 Key 未实测（真机走本机 Hy-MT3）；`fluxhub.db` 中 `com.acme.translate` 的配置未改动（若要换 Hy-MT3 需在插件配置里把 `model` 改成 `Hy-MT3-1.8B-StreamRevise`）；0.6.52 遗留的运行库 `playback.relay=true` 仍建议按需手动关。
