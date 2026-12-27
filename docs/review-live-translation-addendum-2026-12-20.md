# FluxHub 实时字幕翻译（ASR→MT）设计评审补充意见

评审日期：2026-12-20 ｜ 版本基线：0.6.56 ｜ 评审范围：0.6.55 / 0.6.56 落地后，剩余批次（批 1 直播双轨、C4 `asr_stream`、批 5 声音翻译）的壳内编排缝（电影场景仍暂缓，不在本次范围）
依据：`docs/bilingual-scenario-design-2026-12-19.md`（§5 / §6 / §7.8 / §7.18 / §9.2）、`docs/change-note-2026-12-20-0.6.55.md`、`docs/change-note-2026-12-20-0.6.56.md`、`.workbuddy/tmp/asr-e2e/round9_arch.py` 与 `round9_arch.json`
编号接上一份《设计评审意见》（P0-1 / P0-2 / P1-1 / P1-2 / P2），本份为补充，不重复已闭环项。

## 一、补充评审结论

**同意 0.6.55 与 0.6.56 的落地结果，但须在批 1 / C4 / 批 5 之前插入「批 2.5 架构缝收口」。**

上一份评审的两项阻塞已解除：批 1.5（`post_json_timed` / `post_json_deadline` / `TranslateError` / `scene_timeouts`，含 F10 应用层 watchdog 与 `asr_translate_file` 前端入口）与批 2（`backend_router.rs` 双通道调度）均已发版；C4 采纳壳层路线 A，内核 seam / manifest 零改动。

本轮逐行复核 0.6.56 代码并做纯离线模拟，结论是：剩余批次的风险已从「传输层能不能表达」转到**壳内编排缝怎么收口**。共发现 5 条架构性约束（F11–F15），分布在代次、事件通道、错误分类、缓存、TTS 状态五处：

- **F11 / F12 为阻塞级**：若不先收口，批 1、C4、批 5 会各写各的 gen、各自建缓存、各自把段事件 emit 到宿主单频道；
- **F13 / F14 为策略级**：造成误重试、误熔断与双倍推理/驻留；
- **F15 为批 5 前置设计缺口**，无运行原型，须在编码前把状态机钉死。

建议以 D1–D6 在小改动批次一次收口，**不阻塞整体方案通过，但阻塞后续三批开工**。

基线状态：0.6.56 单测 **109 passed / 0 failed / 5 ignored**，真机 ignored 自检 5/5 全过，`npm run check`、`probe:win 102/0`、`probe:playlist` 全 PASS；`FluxHub_0.6.56_x64_en-US.msi` 已用户级覆盖安装。第九轮仅原型与文档优化，**未改 FluxHub 源码、未发版**。

## 二、补充评审发现

### P0-3（阻塞批 1 / C4）代次三源不同步 —— F11

`bilingual.rs:47/432`（`GEN` + `stop`）、`backend_router.rs` 的 `Inner.gen` / `RouteRequest.gen` / `bump_gen`、未来 `live_bilingual.gen` 是三个独立代次源；`bilingual` 的 `stop` 与 router 无联动，`cache_insert_if_gen` 与 ASS `sub-reload` 各自判 gen。后果：换台只由其中一处 bump，另两处不感知，在途响应被当作当前代次放行。

原型（7.15 的 5 句连续流，25.0s 处换台、在途 2 句）：旧译文写缓存 **2** 次、旧 `sub-reload` **2** 次、旧 MT 事件 **2** 个，合计 **6 次陈旧副作用**；单源后 **0 陈旧 / 2 次 discarded**。

**建议（D1）**：`live_bilingual.rs` 持有唯一 `Arc<AtomicU64> LIVE_GEN`，换台/停播统一 bump；`RouteRequest.gen` 从它取，`bilingual.rs` 的 `GEN`/`stop` 改为读同一源；ASS `sub-reload` 下发前在 worker 内做 `gen == LIVE_GEN` 校验。`backend_router::bump_gen` 降为运维复位命令，不进正式路径。§9.2 规则 4 的「复用现有 gen/stop 原子机制」据此修正为单源。

### P0-4（阻塞批 1 / C4）宿主事件单频道、无背压 / 代次 / topic 白名单 —— F12

`engine.rs:22/24`（`NATIVE_EVENT` / `emit`）、`main.rs:43/64/97`（单频道 `{topic,payload}` 同步序列化到 WebView2；`host_command(async)` 只保证命令跑在工作线程）、`player.rs:1192`（`bilingual_ctx()` 的 `Arc<Mutex<File>>` IPC）。后果：段事件若直接 emit，会与 `source` / `player` / `subtitle` 事件混流，且 `emit` 为同步序列化，高频分片心跳会拖住宿主线程。

原型（39.88s 连续流）：200ms 分片心跳 **199** + 段事件 **20** + MT **10** + 状态 **5** = **234 次 emit（5.87/s）**；改走内部通道后只 **5** 次（**−97.86%**）。

**建议（D2）**：段 / MT / 分片事件走 `asr_stream` → `live_bilingual` 的 `mpsc::sync_channel(64)`（草稿 `try_send` 满则丢最旧，**final 必达**），一律不 emit；ASS 注入复用 `player::bilingual_ctx()` 的 IPC 写端（与 `bilingual.rs` 同款，不新增 mpv 命令）；只有状态 / 错误 / 三态按钮 emit，envelope 增加 `gen` 字段并加 topic 白名单（`asr.state` / `mt.state` / `live.error`），前端按 gen 丢弃。§7.8 事件协议据此收窄。

### P1-3 在途上限错误被当成真超时 —— F13

`net_transport.rs::post_json_deadline` 的 `DEADLINE_INFLIGHT >= 8` 分支返回 `HttpError::Timeout("在途翻译请求已达 8 路上限")`；`backend_router.rs::fail_kind` 据此归为 `FailKind::Timeout`，触发 movie 重试并 `failures+1`。但它既不是网络超时，也不该计入熔断；且 F10 的超时工作线程在 watchdog 返回后仍占名额（WinHTTP 同步 receive 不可取消），会持续制造假超时。

原型（8 路饱和 + 10 句）：movie **20** 次尝试 / **20** 个假超时 / **10** 次无效重试 / **10** 次误计 breaker；live **10** 次 / **10** 次误计；归为 Busy 后 **10** 次尝试、**0** 重试、**0** 误计。

**建议（D3）**：`HttpError` 增 `Busy(String)`；在途上限改回 `Busy`，`fail_kind` 归为不可重试、不计 `failures`、不开熔断，直接换通道 / degraded；`translation_status` 暴露 `inflight` 计数供前端观测。F10 残余项另列（见第五节）。

### P1-4 两份译文缓存互不感知 —— F14

`asr.rs::TR_CACHE`（`OnceLock<Mutex<HashMap>>`，无 LRU、无落盘）与 `backend_router.rs::Inner.cache`（LRU 2048）命中不同池，且键公式已分叉（router 多一个 backend 名）。后果：`asr_translate_file` 与 `translation_route` 同文两次推理、双份驻留，后续落盘 / LRU 淘汰策略会出现两套。

原型（20 句、15 句不同）：独立池 **30** 次推理 / **2** 池 / **30** 条驻留；统一后 **15** 次 / **1** 池 / **15** 条。

**建议（D4）**：`asr::tr_cache` 改为 `backend_router::prod()` 的薄封装，`asr_translate_file` 的译文读写统一走 router（或 `route_batch`），淘汰 `TR_CACHE`；键统一到 `backend_router::cache_key`。落盘 / LRU 只做一处。

### P1-5 声音翻译缺队列与 ducking 恢复态 —— F15

`tts.rs` 的 `Runtime{child,text_file,voice,rate,chars,started_ms}` / `reap_locked` 轮询 / `speak_script` 同步 `Speak()` 在 PowerShell 子进程；`player.rs` 的 `EngineCommand::Volume` + 10Hz 快照泵。现状没有「只接 final」「单句合成队列」「原音量→降→播→升」状态机，异常 / 换台 / `tts_stop` 无强制恢复，可能永久低音量；同步合成也不应放在 `host_command` 路径上。

该项为**设计缺口，无运行原型**，批 5 编码前必须显式收口。

**建议（D5）**：批 5 新增 `tts_queue.rs`，只接 `final:true` 段、单句合成队列（复用 `reap_locked` 轮询）、ducking 显式四态（`idle → duck(记原音量) → speaking → restore`）；异常 / 换台 / `tts_stop` 一律 `restore()`。与 `temperature=0`、`定稿才 TTS` 一起落地。

### 补充：编排归位（D6）

`live_bilingual.rs` 作为**唯一编排者**，接 `asr_stream`（段事件）、`backend_router`（译文）、`player::bilingual_ctx`（ASS IPC）、`tts_queue`（声音）；`bilingual.rs` 保持文件 / 电影状态机不动。§9.4 的 `app.settings.translation_backend` 与 `translation_route` 前端入口一并补齐，避免后端可切而 UI 无法选。

## 三、落地顺序调整建议（接上一份第三节）

| 批次 | 内容 | 前置 | 调整理由 |
|---|---|---|---|
| 1.5 / 2 | 传输层前置 + `backend_router.rs` | — | **已发版（0.6.55 / 0.6.56）**，上一份 P0-1 闭环 |
| **2.5（新增）** | D1 单一代次源 + D2 内部通道 / 事件契约 + D3 `Busy` + D4 缓存单主 | 2 | 四处均为小改动，但若不先收口，批 1 / C4 / 批 5 会各写各的 gen、各建一份缓存、各自 emit |
| 1 | `live_bilingual.rs` 双轨（接 D1 / D2 / D6） | 2.5 | 双轨是编排者，必须先有统一 gen 与事件通道 |
| 3 | 共用层增强（部分成功、多语种、prompt、术语表） | 2 | 不变，可与 2.5 / 1 并行 |
| 4 | C4 `asr_stream` 路线 A + mask-k | 2.5、1 | 段事件契约由批 2.5 钉死；沿用上一份 P0-2 / P1-1 / P1-2 |
| 5 | 声音翻译 `tts_queue` + ducking（D5） | 1、4 | 只接 final 段 |

每批沿用项目约定：GNU 工具链 `cargo test --bin fluxhub --offline` 全过、前端 `npm run check`、真机双路径闭环、升版本（patch +1）、重建 MSI、用户级安装、写 change-note。

## 四、验收口径（可机检，接上一份第四节）

5. 批 2.5 / D1：模拟换台在途 2 句，旧译文写缓存 / 旧 `sub-reload` / 旧 MT 事件均为 **0**，两次响应判 `discarded` 且不写缓存。
6. 批 2.5 / D2：39.88s 连续流宿主 `emit` ≤ **5** 次（仅状态类），段 / MT / 分片事件全部走 `sync_channel`；final 必达、草稿可丢；envelope 带 `gen` 且 topic 在白名单内；ASS 注入复用 `bilingual_ctx()` IPC，无新增 mpv 命令。
7. 批 2.5 / D3：8 路在途饱和 + 10 句，`Busy` 不计 `failures`、不触发 movie 重试、不开熔断；`translation_status` 可读 `inflight`。
8. 批 2.5 / D4：20 句（15 不同）推理 **15** 次、缓存池 **1** 份、驻留 **15** 条；键统一到 `backend_router::cache_key`，`TR_CACHE` 已移除。
9. 批 5 / D5：只 `final:true` 入队；异常 / 换台 / `tts_stop` 后原音量恢复；ducking 四态可观测，合成不在 `host_command` 同步路径。

## 五、风险与前提

- 第九轮为**纯离线模拟**（`round9_arch.py` / `round9_arch.json`），沿用 7.15 的 5 句连续流夹具（39.88s、每句 7.176s + 1s 静音）；F15 无运行原型，属设计项。落地时仍需在真机流式路径复验。
- **F10 残余项**：WinHTTP 同步 receive 不可取消，watchdog 返回后工作线程仍占在途名额；D3 的 `Busy` 只避免误判与误熔断，根治需 `WinHttpCloseHandle` 跨线程取消，建议作为 2.5 之后的可选项评估。
- 在线免费模型仍未申请实名 Key；7.16 在线通道为 mock，只验调度不验质量与真实 RTT。
- 上一份评审的 P0-1（批 1.5）与 P0-2（C4 路线 A）已闭环，P1-1 / P1-2 的 mask-k 与 VAD 切点边界结论继续有效，本份不重复。
- 原型脚本与结果存于 `.workbuddy/tmp/asr-e2e/`，不入库；F11–F15 与 D1–D6 结论已同步设计文档 §6、§7.8、§7.18、§5、§9.2、§11、§12。
