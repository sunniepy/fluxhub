# 批 2.5 架构缝收口（D1–D4）落地说明

日期：2026-12-20 12:05 ｜ 版本基线：**0.6.56**（源码已改，**未升版本、未构建 MSI、未发版**）
依据：`docs/bilingual-scenario-design-2026-12-19.md` §7.18 / §6（F11–F15）、`docs/review-live-translation-addendum-2026-12-20.md`（P0-3 / P0-4 / P1-3 / P1-4）

## 一、本批范围

只收口四处架构缝，不实现 `asr_stream` / `live_bilingual` / `tts_queue` 的业务，不动内核 seam 与 manifest。D5（声音翻译状态机）、D6（编排归位）留给批 5 / 批 1。

| 决策 | 落地内容 | 关键理由 |
|------|----------|----------|
| D1 单一代次源 | 新增 `live_state.rs` 的 `LIVE_GEN: Arc<AtomicU64>`；`Router` 增加可注入 `gen` 字段（`with_gen_source`），生产 `prod()` 注入全局源，删除 `Inner.gen`；`RouteRequest::from_args` 忽略外部 `gen` 只读全局源；`bilingual.rs` 删除自建 `GEN`，`enable`/`stop_job` 走 `bump_live_gen()`；`translation_route` 的 `bumpGen` 也走唯一源 | 三源不同步会让换台在途响应写缓存 / `sub-reload`；单测仍可注入独立源，不污染全局 |
| D2 内部通道与事件契约 | `SegmentBus`（`sync_channel(64)`，草稿满丢最旧、final 必达、`len`/`dropped` 可观测）；`LIVE_TOPICS` 白名单与 `INTERNAL_TOPICS` 守卫；`engine::emit` envelope 带 `gen` 且拒绝内部 topic，新增 `emit_live_state`；`main.rs::source_refresh` 的 emit 也带 gen；前端 `tauri.ts` 按非递减 gen 丢弃，`NativeEvent` 加 `gen?` | 段事件若直接 emit 会与 source/player/subtitle 混流，原型 234 次 emit（5.87/s） |
| D3 `Busy` 变体 | `HttpError::Busy`；`post_json_deadline` 在途上限分支返回 `Busy`；`FailKind::Busy` 不重试、不计 `failures`、不开熔断，直接换通道 / degraded；`deadline_inflight()` / `deadline_max_inflight()`；`translation_status` 暴露 `inflight`/`inflightMax` | 在途饱和是本地资源状态，不是后端故障；原归类为 Timeout 会造成 movie 无效重试与误熔断 |
| D4 缓存单主 | `Router` 暴露 `cache_lookup` / `cache_store` / `cache_len` / `local_name`；`asr.rs` 淘汰 `TR_CACHE` / `tr_cache()` / `TR_CACHE_MAX` / `tr_cache_key`，译文读写统一走 `prod()`，键统一为 `backend_router::cache_key(text, from, to, local_name, cfg)` | 两条链路命中同一 LRU 池，落盘 / 淘汰策略只在一处演进 |

新增宿主命令：`live_gen_bump`（运维 bump，返回新 gen）、`live_state_status`（gen、通道水位、丢弃数、topic 契约）。

## 二、改动文件

| 文件 | 变更 |
|------|------|
| `windows-shell/src/live_state.rs` | **新增**（约 200 行）：唯一代次源、`SegmentBus`、topic 契约、`status()`、5 个单测 |
| `windows-shell/src/backend_router.rs` | 注入式 gen 源、删除 `Inner.gen`、`FailKind::Busy`、`record_failure` 早退、`status` 加 inflight、`cache_*` 公开口、`prod()` 接全局源、6 个新增单测 |
| `windows-shell/src/net_transport.rs` | `HttpError::Busy`、`Display` 分支、`post_json_deadline` 上限返回 Busy、`deadline_inflight()` / `deadline_max_inflight()` |
| `windows-shell/src/engine.rs` | `emit` 带 gen + 内部 topic 守卫；`emit_live_state` 白名单出口（批 1 用） |
| `windows-shell/src/main.rs` | `mod live_state`、2 条新命令、`source_refresh` emit 带 gen |
| `windows-shell/src/bilingual.rs` | 删 `GEN`；`enable` / `stop_job` 改 `bump_live_gen()` |
| `windows-shell/src/asr.rs` | 淘汰 `TR_CACHE` 体系；`translate_segments_core` 走 router 缓存；缓存键单测迁移 + 1 个新单测 |
| `src/lib/bridge/tauri.ts` / `types.ts` | 非递减 gen 丢弃；`NativeEvent.gen?: number` |
| `docs/bilingual-scenario-design-2026-12-19.md` | 文档头、§5 批次表与注记、§6 F11–F14 状态、§11 落地状态与修订记录（1007 行） |
| `.workbuddy/memory/2026-12-20.md` | 记忆同步 |

## 三、验证用例与实测（阶段 4 自测）

| 用例 | 前置 / 步骤 | 预期 | 实测 |
|------|-------------|------|------|
| 单测全量 | `cargo +stable-x86_64-pc-windows-gnu test --bin fluxhub --offline` | 全过、无警告 | **121 passed / 0 failed / 5 ignored**；0 编译警告（0.6.56 为 109/0/5，新增 12 个） |
| 真机 ignored | 临时 `llama-server`（Hy-MT3，8080）+ 本地 mock | 5/5 PASS | **5 passed / 0 failed**，含 `backend_router_real_dual_channel` 与 `translate_file_core_live_zh_to_en` |
| 前端类型与构建 | `npm run check`（`tsc --noEmit && vite build`） | 通过 | 190 modules，产物 575.78 kB |
| Windows 契约探针 | `npm run probe:win` | 全 PASS | **102 passed / 0 failed** |
| 播放列表探针 | `npm run probe:playlist` | ALL PASS | ALL PASS |
| D1 同源 | `d1_prod_shares_the_single_live_gen_source` / `d1_from_args_ignores_foreign_gen` | prod 与 live_state 同 gen；外部 gen 被忽略 | PASS |
| D2 背压 | `draft_full_drops_oldest` / `final_event_is_never_dropped_even_when_full` / `topic_contract_*` | 容量恒定、丢最旧、final 必达、白名单生效 | PASS |
| D3 Busy | `d3_busy_switches_channel_without_retry_or_breaker` / `d3_busy_does_not_trigger_movie_retry` / `d3_status_exposes_inflight` | 1 次调用、0 重试、0 failures、0 熔断 | PASS |
| D4 单主 | `d4_cache_lookup_and_store_share_one_pool` / `d4_asr_file_hits_the_shared_router_cache_pool` / 键归一化单测 | 1 池、旧代次不写、文件链路命中 router 池 | PASS |

环境问题与修复：首轮编译报 `asr.rs` 调用 `HttpBackend::name()` 时 trait 不在作用域，改为在 `Router` 上提供 `local_name()` 薄封装；`d4_cache_lookup_and_store_share_one_pool` 初版断言把「旧代次」误用为 `cache_store`（它总取当前 gen），改为直接测 `cache_insert_if_gen(old_gen)` 后全绿。

## 四、环境与收尾

- 临时 `llama-server` 按任务 ID 停止，8080/8090 无监听、无 `llama-server`/`fluxhub` 残留进程，显存 362 MiB。
- 全量乱码扫描（10 个改动/文档文件）0 命中；设计文档 1007 行，无模板占位符残留。
- **未发版**：版本号仍 0.6.56（两处 `version` 未动），未执行 `release.ps1` / `user-install.ps1`。按项目约定，出包时需 patch +1 到 0.6.57 并走完整产物验收。

## 五、下一批起点

批 1 `live_bilingual.rs` 直接接管 `live_state::live_gen()` 与 `segment_bus()`（唯一编排者，D6），状态事件只走 `emit_live_state`；随后 C4 `asr_stream`（段事件契约已钉死）、批 5 `tts_queue`（D5）。仍未处理：F10 残余项 `WinHttpCloseHandle` 跨线程取消、`translation_route` 前端入口、缓存落盘、`temperature=0`、在线实名 Key 实测。
