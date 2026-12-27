# FluxHub 0.6.57 变更说明（2026-12-20）

> 类型：直播翻译主线收口 + AI 能力扩展（功能新增，patch +1）｜基于 0.6.56；无接口破坏，既有播放/字幕/EPG 路径保持兼容。
> 合并批次：批 2.5 架构缝收口（D1–D4）、OSD-1～8、批 1 `live_bilingual.rs`（D6）、批 4 / C4 `asr_stream` 路线 A + mask-k、批 5 `tts_queue` + ducking（D5）、批 3-pre（D7 分桶 + D8 命名空间 + `ai_status` + 翻译后端设置）、候选 A（EPG 语义看点）、候选 E（实时增量摘要）。
> 设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §5/§6/§7.8/§7.17/§7.18/§9.4/§10.5/§13；`docs/design-osd-2026-12-20.md` §9；`docs/review-live-translation-2026-12-20.md` 及其补充意见。

## 1. 改动总表

| 文件 | 改动 |
|------|------|
| `windows-shell/src/live_state.rs`（新增） | 唯一 `LIVE_GEN`（`live_gen/current_gen/bump_live_gen/gen_matches`）；内部段通道 `SegmentBus`（`sync_channel(64)`，草稿满丢最旧、final 必达，len/dropped 可观测）；`LIVE_TOPICS` 白名单与 `INTERNAL_TOPICS` 守卫；5 个单测。 |
| `windows-shell/src/backend_router.rs` | **D1**：`Router` 注入唯一代次源（`with_gen_source`），`prod()` 绑定 `live_state::live_gen()`，外部 `gen` 参数忽略。**D3**：`FailKind::Busy` 不重试、不计熔断。**D4**：统一 `cache_lookup/cache_store/cache_len` 单主池。**D8**：`cache_key_task` 加 task 命名空间（非 `mt` 加前缀并进 hash，`mt` 键逐字兼容旧公式）；`cacheByTask` / `inflightByTask` / `inflightMaxByTask`；`ai_status()` 汇聚视图。 |
| `windows-shell/src/net_transport.rs` | **D7**：固定两桶配额 `mt=8` / `ai_aux=2`；`post_json_deadline_task(..., task)`；`acquire` CAS + `InflightGuard`（线程结束才归还）；`HttpError::Busy` 带 `task=`、`busy_task()`；`deadline_inflight_task` 等观测。默认 7 参签名语义不变。 |
| `windows-shell/src/live_bilingual.rs`（新增，批 1 / D6） | 直播双轨唯一编排者：原文轨恒真（段到即 upsert → 原子写 ASS → `sub-reload`）；译文轨 4 句 / 800ms 双触发攒批（当前句优先），三 seam（`Translator`/`Sink`/`StateSink`），`RouterTranslator` 走 `route_batch`，degraded 不伪造译文；代次在两处写盘/重载前二次校验；`with_voice`/`with_summary` 注入；`stop()` 统一收尾并 bump 代次。 |
| `windows-shell/src/asr_stream.rs`（新增，C4 路线 A） | 壳层连续 PCM 批窗口 `--srt --keep-tags` 粗筛 → mask-k（k=5/3）冻结前缀草稿 → 段尾 ≤3 个帧精确确认窗 LSA-2 定稿；末窗 `VAD end_ms + 456ms`，切点整数帧无左 padding，静音 ≥400ms 叠两窗确认；`WindowSource`/`SrtRecognizer`/`PrefixRecognizer`/sink 可注入；只写 `SegmentBus` 与白名单状态事件，旧代次丢弃；`PcmTailSource`（FFmpeg dshow）+ 文件窗口源；无孤儿 FFmpeg（`Drop` + `shutdown()`）。 |
| `windows-shell/src/tts_queue.rs`（新增，批 5 / D5） | 声音路唯一出口：只接 `final:true` 且已译出的定稿；`QUEUE_CAP=3` 丢最旧、`SEEN_CAP=256` 去重；`duck_target` 20–30% + `DUCK_FLOOR=5`；四态 `idle→duck→speaking→restore`，restore guard 不覆盖用户中途调的音量；超 400 字按句末标点压缩；任何失败/停止/换台都强制 `restore()`；80ms worker + 代次校验；`Speaker`/`VolumeControl` seam。 |
| `windows-shell/src/ai_derived.rs`（新增） | 候选 A/E 共用的 AI 派生域底座：进程内 `HashMap` 域存储（每域 512 条 LRU 淘汰）、写入前代次校验、走 `ai_aux` 桶与 D8 缓存、统计 hits/inferences/failures/evictions/stale/sourceWrites（`sourceWrites` 恒 0）。 |
| `windows-shell/src/ai_epg.rs`（新增，候选 A） | EPG 语义整理：只读 `epg_channels`/`epg_query` 投影（源表写入口零出现），默认当天前 24 条，逐节目走 D8 命名空间缓存；输出单行 ≤60 字清洗；无 Key/超时/解析失败仅计数、不影响原 EPG 面板。 |
| `windows-shell/src/ai_summary.rs`（新增，候选 E） | 增量摘要：只收 `live_bilingual` 定稿译文句，每 4 句走 `task=summary` 的 `ai_aux` 桶异步生成一句 ≤120 字摘要；窗口 12 句；只写 `summary` 派生域，不碰 ASS、不触发字幕重载；换台旧代次不落域；`stop` 时 reset。 |
| `windows-shell/src/main.rs` | 注册 `mod live_state / live_bilingual / asr_stream / tts_queue / ai_derived / ai_epg / ai_summary`；新增 19 条宿主命令：`live_gen_bump`、`live_state_status`、`live_bilingual_start/stop/status/segment`、`asr_stream_start/stop/status`、`tts_queue_start/stop/status/submit`、`ai_status`、`ai_epg_enrich/status`、`ai_summary_submit/status/reset`；`play_open` 换台先停 `asr_stream` 与 `live_bilingual`；`ai_status` 追加 `derived/epg/summary` 视图；`tts_stop` 连带清声音队列；`RunEvent::Exit` 收尾全部 worker/FFmpeg/语音。 |
| `windows-shell/src/engine.rs` | `emit_live_state` 接入（OSD-4 完成），`emit` 信封带 `gen` 且拒绝内部 topic。 |
| `windows-shell/src/translate_online.rs` | `temperature` 0.2 → 0（单句 / 批量两处，流式重译一致性 F5），单测断言同步。 |
| `windows-shell/src/bilingual.rs` / `asr.rs` | `ASS_HEADER/ass_time/ass_escape/send_ipc`、`AsrSeg` 及帧切片工具改 `pub(crate)` 供复用；淘汰 `TR_CACHE`（D4 单主池）；既有文件/电影状态机与既有命令语义不动。 |
| `src/lib/stores/remote.ts`、`RemoteOsd.svelte`、`PlayerView.svelte`、`App.svelte` | OSD 分级队列（critical/sticky/transient、cap=8、同 key 合并、模态静默、`feedback()` 统一遥控与控制条回显、z=19 不压模态）；`PlayerView` 控制条 + 移动端新增四个入口按钮：「直播双轨」「语音识别流」「声音翻译」；`contenteditable` 键位让位。 |
| `src/lib/stores/epgStore.ts`、`EpgGrid.svelte` | 新增「AI 看点」按钮与选中详情「看点」行；派生看点按 `channel_id:start_ms` 回挂，不写回源表；未配置/失败仅提示、原始节目单照常显示。 |
| `src/lib/stores/settingsStore.ts`、`SettingsView.svelte` | 新增「翻译与 AI」设置卡片：后端三档（自动/仅本地/仅在线）→ `translation_route` 试译、缓存清理、熔断复位；`ai_status` 只读视图（代次、分桶在途、缓存、段通道、声音相位、派生域条数与源写入）。 |
| `src/lib/stores/marketModel.ts` | `KERNEL_VERSION` 同步 0.6.57。 |
| `src-tauri/tests/host_contract_gate.rs` | 契约断言适配 `play_open` 展开块（分支名 + `player::play_open` 落点）。 |
| `docs/bilingual-scenario-design-2026-12-19.md`、`docs/design-osd-2026-12-20.md` | 状态/批次表/落地注记同步至 0.6.57 已发版。 |

## 2. 新增/变化的宿主命令速查

```
直播双轨：live_bilingual_start { backend?, ... } / live_bilingual_stop / live_bilingual_status / live_bilingual_segment
语音识别流：asr_stream_start { path?, windowMs?, maskK?, tailWindows?, lang? } / asr_stream_stop / asr_stream_status
声音翻译：tts_queue_start { rate?, duckPct?, voice? } / tts_queue_stop / tts_queue_status / tts_queue_submit { seq, text, final? }
代次与状态：live_gen_bump / live_state_status / ai_status
AI 看点：ai_epg_enrich { limit? } / ai_epg_status { limit? }
增量摘要：ai_summary_submit / ai_summary_status / ai_summary_reset
调度层（0.6.56 已有，现接入前端）：translation_route / translation_status / translation_cache_clear / translation_breaker_reset
```

## 3. 验证

| 项目 | 结果 |
|------|------|
| GNU 工具链 `cargo test --manifest-path windows-shell/Cargo.toml --bin fluxhub --offline` | **184 passed / 0 failed / 8 ignored**（0.6.56 为 109/0/5；批 2.5 +12、批 1 +10 常规 +1 ignored、C4 +16 常规 +1 ignored、批 5 +14 常规 +1 ignored、3-pre +6、候选 A/E 与底座 +17） |
| 内核 gate（`--no-default-features`） | `s3_remote_gate` 23、`host_contract_gate` 3、`s6_gate` 6、`s7_gate` 15、`s8_gate` 12 —— 全部 0 failed |
| 真机 ignored（临时 Hy-MT3 @8080 + 本机 SenseVoice / SAPI） | 8/8 PASS（双通道调度、直播双轨、SRT 段尾确认、SAPI 状态等） |
| 前端 | `npm run check`：tsc 0 错误，191 modules，singlefile `index.html` 592.54 kB（gzip 187.14 kB） |
| 契约探针 | `probe:win` **102/0**；`probe:playlist` **ALL PASS** |
| 发布构建 | `release.ps1 -Bump patch -SkipInstall`：7 处版本同步 0.6.57，`FluxHub_0.6.57_x64_en-US.msi` **94.96 MiB / 99,577,856 B** |
| 用户级安装验收 | `user-install.ps1 -Msi` 全项 PASS；卸载注册表 `DisplayVersion 0.6.57`；安装版 `fluxhub.exe` 29,472,849 B，文件版本 0.6.57 |
| 启动冒烟 | Explorer 启动 PID 52440，`boot.log` 持久库回灌 EPG 278 频道 / 15951 节目、`window setup ready`；截图 `docs/ui-audit-0.6.41/verify-0.6.57/boot-0.6.57.png`，界面左下角显示 `v0.6.57` |

## 4. 已知限制与未完成

- 译文缓存仍为进程内 LRU（无落盘）；转写缓存（O5 音频 hash）未做。
- 在线免费模型（`tencent/Hunyuan-MT-7B` @ 硅基流动）真实公网 Key 端到端未实测，仅本地 mock 覆盖真实 WinHTTP 栈。
- `asr_stream` 生产采集源目前为 FFmpeg dshow 裸 PCM 或文件窗口源，mpv/HLS 音频管道接入留后续。
- F10 残余（超时 watchdog 后 `WinHttpCloseHandle` 等待）未处理；`temperature=0` 已在本版落地。
- 电影 / VOD 场景按既定决策暂缓；AI 候选 C（语音意图语义兜底）、D（多 ASR 仲裁）、F（源质量归因）未编码；热词/易错词表（O7）与批 3 共用层增强（真批量 prompt、术语表）未做。
- 真机 `getBoundingClientRect()` 三档 OSD 几何与真实 HLS 闭字幕源原文上屏延迟留后续真机复核。
