# 变更说明：批 3-pre（D7 分桶配额 + D8 task 命名空间 + 候选 B `ai_status` + 翻译后端前端入口）（2026-12-20 14:20）

基线：**0.6.56**（批 2.5、OSD-1～8、批 1、C4、批 5 已编码未发版）。**未升版本、未出包、未发版**。
触发：用户「继续」，按批 5 变更说明的「下批建议」推进。
设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §6 F16/F17、§9.4 配置与切换、§13.2（D7/D8）、§13.3 候选 B、§13.5 落地顺序与验收；`docs/review-live-translation-addendum-2026-12-20.md` D6 末句。

## 1. 落地内容

### 1.1 D7 分桶配额（修 F16，`windows-shell/src/net_transport.rs`）

- 固定两桶：`mt=8` / `ai_aux=2`；`post_json_deadline` 保持 7 参签名并默认走 `mt` 桶，新增 `post_json_deadline_task(..., task)` 供任意 AI 辅助能力显式声明归属；未知 task 归一到 `mt`，旧调用语义零改动。
- `acquire(task)` 用 CAS 递增 + `InflightGuard`（`Drop` 归还），纯策略可机检、不发网络请求；生产把 guard move 进工作线程，**线程真正结束**才归还（与 F10 watchdog 残留线程口径一致）。
- `HttpError::Busy` 消息带 `task=`，新增 `busy_task()` 解析归属；D3 语义不变（Busy 不重试、不计熔断）。
- 观测：`deadline_inflight_task` / `deadline_max_inflight_task` / `deadline_inflight_snapshot()` / `deadline_max_snapshot()`；原 `deadline_inflight()` / `deadline_max_inflight()` 保留兼容 `translation_status`。

### 1.2 D8 task 命名空间与 `ai_status`（修 F17 + 候选 B，`windows-shell/src/backend_router.rs`）

- `cache_key_task(task, ...)`：非 `mt` 任务把 task 加进 sha256 输入并在输出加 `{task}:` 前缀；**`mt` 的 hash 输入与输出与 0.6.56 逐字一致**（新增 `legacy_key` 复现旧公式做硬机检，不破坏既有缓存与 D4 单主池）。`cache_key` 保持 5 参签名 = `cache_key_task("mt", ...)`。
- `task_of_key` 从键反推分区；`Inner.cache_tasks: BTreeMap` 在插入 / LRU 淘汰 / `clear_cache` 时维护分区计数，`status()` 新增 `cacheByTask` / `inflightByTask` / `inflightMaxByTask` / `tasks`。**池仍只有一处**，不重现 F14 双池分叉。
- 新增 `ai_status()` 汇聚视图 + 宿主命令 `ai_status`：一次回包给出 `gen`、`translation`（含分桶在途、缓存分区、熔断）、`live`（SegmentBus 水位与 topic 契约）、`voice`（声音路四态与计数），对应 §13.3 候选 B 的「后续所有 AI 能力的验收入口」。

### 1.3 §9.4 翻译后端设置与 `translation_route` 前端入口

- `settingsStore.ts`：新增 `translation: { backend: 'auto'|'local'|'online' }`（默认 auto），`AppSettings` 形状、`SETTINGS_DEFAULTS`、`sanitize` 的枚举校验同步；设置组从四组扩为五组。
- `SettingsView.svelte`：新增「翻译与 AI」卡片——后端 radiogroup（自动 / 仅本地 / 仅在线，与宿主 `Choice::parse` 三档一致）、**试译入口**（`translation_route { text, backend, scene:'live' }`，如实显示译文 / 后端 / 耗时 / 降级 / 缓存命中）、**AI 状态只读视图**（`ai_status` 一次拉取，刷新 / 清缓存 / 复位熔断按钮）；沿用既有 `.field` / `.seg` / `.ghost` / `.search-box` 样式，只加一个 `.probe-row` 布局类。
- `live_bilingual.rs`：`RouterTranslator` 带 `choice: Choice`，`start` 读 `args.backend`，`status` 暴露 `backend`；`PlayerView.svelte` 的 `toggleLiveDual()` 传 `get(settings).translation.backend`。至此「后端可切而 UI 无法选」闭环，force 模式在直播双轨生效。
- `main.rs`：注册 `ai_status`。

### 1.4 顺带加固（并发稳定性）

新增 6 个常规单测改变了默认测试并行时序，暴露两个既有测试对全局 `LIVE_GEN` 的竞态依赖：`asr_stream` 的窗口偏移测试与 `ai_status` 的 gen 断言。修法不改生产语义——`asr_stream.rs` 拆出 `run_stream_checked(..., gen_ok)` 可注入代次校验，`run_stream` 薄封装绑定 `live_state::gen_matches(gen)`；`publish` 同步改注入式。连续 3 次全量复跑均稳定。

## 2. 验证（全绿）

| 项目 | 结果 |
|------|------|
| GNU 工具链 `cargo test --bin fluxhub --offline`（连续 3 次） | **167 passed / 0 failed / 8 ignored**（基线 161/0/8，新增 6 常规），0 编译警告 |
| 真机 ignored（临时 Hy-MT3 @8080 + 本机 SAPI / SenseVoice） | **8/8 PASS**（含 `asr_stream_real_srt_and_tail_confirm`、`live_bilingual_real_dual_track_with_local_llama`） |
| `npm run check` | 191 modules 构建通过，0 类型错误 |
| `probe:win` / `probe:playlist` | **102-0** / ALL PASS |
| 新增常规单测覆盖 | D7：两桶隔离（ai_aux 2 路饱和时 mt 仍可取配额）、Busy 带 `task=ai_aux` 且不可重试、Drop 归还、未知 task 归一、各桶快照；D8：mt 键逐字等于 0.6.56 旧公式、task 进 hash 输入且前缀可反查、含冒号 task 归一、`cacheByTask` 插入/淘汰/清空的分区计数；`ai_status` 汇聚翻译/通道/声音三视图 |
| 环境 | 临时 llama-server 已停，8080 无监听；新增源码/文档乱码与未替换文档占位符扫描 0 命中 |

**§13.5「3-pre」验收口径逐项对照**：8 路 `ai_aux` 饱和时 `mt` 仍能正常出译文（两桶隔离机检通过）且 `Busy` 带 `task=ai_aux`（`busy_task()` 断言）；`status` 可读各桶 inflight 与缓存分区（`inflightByTask` / `cacheByTask`）；`cache_key("mt",...)` 与现有键逐字一致（`legacy_key` 硬机检）。

## 3. 取舍与残留

- **固定两桶而非 HashMap<String, AtomicUsize>**：设计允许两种形态；固定两桶（mt / ai_aux）与 `Choice` 三档一样是封闭集合，避免任意字符串把配额打散，也让 `status` 回包形状稳定。新增任务只需归入 `ai_aux` 桶。
- **`mt` 键不加前缀**：为兼容已落地的进程内缓存与 D4 单主池验收；非 mt 用 `{task}:{hex}` 可反查分区，落盘 / LRU 仍只演进一次。
- **设置后端只作用于直播双轨与试译入口**：`bilingual.rs` 的文件/电影状态机按 D6 保持不动。
- **未做**：批 3 共用层增强（部分成功、多语种、prompt、术语表）、AI 候选 A/C/D/E/F 编码、缓存落盘与转写缓存 O5、在线真实 Key、F10 残余 `WinHttpCloseHandle`、`translation_route` 之外的独立设置界面（已并入设置卡片）。

## 4. 下批起点

若继续：① **候选 E 增量摘要**（前置批 1/C4 已就位：只消费 `final:true` 段、摘要请求走 `ai_aux` 桶、不触发 ASS `sub-reload`、换台旧 gen 不落派生域，正好用上本批 D7/D8 与 `ai_status`）；② 候选 A（EPG 语义整理，派生域与源表物理隔离）；③ 缓存落盘 / O5；④ 在线真实 Key 实测。
**如需出包**：升 **0.6.57** 走完整发版验收；在此之前工作树保持 0.6.56 基线、未升版本、未出包、未发版。
