# FluxHub · 点播设计稿 v0.2 复评结论

> 复评对象：`design/windows/vod.md` v0.2 修订定稿（385 行 / 40287 B，SHA-256 `50651DE04F625668E6B256A48450A25A1CC69EFF9DE3B9108DC49922B7909EDE`）
> 复评依据：`design/windows/vod-review.md` §3 问题清单（3 P0 / 5 P1 / 5 P2）、§4 硬约束、§6 D1–D10 决策、§7 门禁、§9 修订清单
> 复评日期：2026-12-25　｜　性质：静态设计复评（**未改源码、未升版、未构建**；`probe:win` 基线沿用 0.6.92 的 196/0）
> **状态更新（2026-12-25 晚）**：用户要求先出 D1–D3 专项复评（`vod-recheck-d1-d3.md`），**P1a 授权暂停待重签**；随后用户指示 D10 路由断言改落 `windows-shell/src/main.rs` 单测，`vod.md` 已升 v0.3（仅此一处修订，正文其余与 v0.2 相同）；同日再升 **v0.4**（D1′/D2′/D3′ 落稿，见 `vod-recheck-d1-d3.md` 与 `vod.md` §10）。本复评结论对应 v0.2 正文；P1a 范围以 **v0.6 §7** 为准（v0.5 加固 D10 路由断言规格，`vod-recheck-d10.md`；v0.6 按行业对照落 D6′/D11–D14，`vod-benchmark.md`），开工待用户下达。
> 方法：逐条比对 v0.2 落点与 0.6.92 真实源码（`homeFeed.ts` / `ChronoRail.svelte` / `PlayerView.svelte` / `playerContext.ts` / `App.svelte` / `player.rs` / `host_api.rs` / `s4_sources.rs` / `probe-windows-contract.mjs` / `host_contract_gate.rs`），并回读 `docs/design-vod-source-crawl-2026-12-17.md` 文首 supersede 注。

---

## 1. 复评结论

**复评通过。授权进入 P1a（观看记录数据层），范围严格限于 vod.md §7 的 P1a；P1b / P1c / P2a–P2c 各自完成后再按门禁与真机矩阵验收推进。**

- 评审 §9 的 10 条修订清单**全部落稿**，3 个 P0 / 5 个 P1 / 5 个 P2 均已闭环，修订内容与源码事实一致；
- D1–D10 十条决策**全部写入 §10「评审决策」**，并在 §3–§5 正文有对应落地口径（非仅表格填空）；
- 9 条硬约束复评后 **9 条成立**（v0.1 为 6 成立 / 3 待补）；
- 旧稿文首已加 supersede 注（§5 命令落点作废，其余章节仍有效），实施者不会在两份文档间打架。

复评另查出 **5 条口径级提醒（R1–R5，均为 P2/实施注意层，不推翻设计方向）**，逐条见 §4；其中 R1（`probe:win:876` 断言字符串）与 R3（`endedSentFor` 复位）须在实施时照办，已同步写入 vod.md §8 / §3.4 的对应位置。

---

## 2. 修订清单逐条核验（评审 §9）

| 序 | 动作 | v0.2 落点 | 核验 |
| --- | --- | --- | --- |
| 1 | 首写改 `PlayerView` 挂载边沿 | §3.4 表 #1、§0 | ✅ 核实 `PlayerView.svelte:762-770` onMount 才订阅、分支无 `opened`；`App.svelte:498-540` 在挂载前已处理 `player:opened`；改用挂载 + `ctx.url/ctx.title` + 新增 `ctx.startMs`；验收补「短播即退 <5s 仍有记录」 |
| 2 | upsert 字段 × 事件矩阵、`plays` 幂等、`endedAt` 复位、`finished?` | §3.3 矩阵、§3.4 | ✅ 12 字段 × 3 列齐全：`ended:false` 强制 `endedAt=null`；`plays+1` 仅旧 `endedAt===null`；`lastStartedAt` 仅新一次观看开始；`finished = 入参 \|\| (duration>0 && ≥95%)`；eof 传 `finished:true` 覆盖时长未知场景（P1-3） |
| 3 | 旧稿 supersede 注 + 壳侧路由断言 | §5.2 R1、§8、旧稿文首 | ✅ 旧稿文首已加 5 条 supersede 条目；§8「`probe:win` 断言变更清单」增列：7 条 `source_vod_*` 均在 `windows-shell/src/main.rs` 路由；与 `main.rs:241-251` 直播源先例一致 |
| 4 | `end_ts` 定参（15min 保底 / 4h 上限 / 进行中 `now+15min`） | §4.1 | ✅ 公式 `min(max(endedAt ?? now+15min, start+15min), start+4h)`；断言锁构造式；真机「窄卡 40s」用例；与 `audioCards` 进行中口径同源 |
| 5 | `close()` 500ms 上限 + `endedSentFor` 去重 | §3.4 表 #6/#7 | ✅ `Promise.race([save, 500ms])` 再 `stop`；`endedSentFor` 三处共用；真机「关闭 ≤1s」「`plays` 只 +1」 |
| 6 | `finished?` 入参 + `resumeMs` 分支 | §3.3、§3.5 | ✅ `resumeMs` 五条顺序判定，首条即 `finished===true → 0`；宿主不做二次判断 |
| 7 | 音频轨断言盘点与措辞 | §1 非目标、§4.4、§0 | ✅ 已逐条核对 `probe:win:876-877`、`:988-1052`、`:1049-1050`：过滤只需函数体内加 `kind === 'audio'`，`AUDIO_KIND_LABEL` / `'收听 · ${title}'` / `labels.audio='播放记录'` 全部保留；非目标改「不改写入结构与命令契约，只改消费口径」 |
| 8 | vodhub 配置边界 | §5.5、§8 | ✅ 明示独立于 `sourceStore` / `source_config_*` / `SourceManager`，只复用 `plugin_config_get/set`；断言「`VodHub.svelte/vodStore.ts` 不引用 `sourceStore` 与 `source_config_`」 |
| 9 | `total` 语义、key 单测表、详情续播位、`resolve` 入参、真机补条 | §3.3、§3.2、§4.3、§5.2 R4、§8 | ✅ 过滤→排序→截断、`total`=过滤后总数；key 六行用例表；详情 `d-meta`「续播 12:34 / 已看完」；`resolve` 固定 `target.type: 'item' \| 'episode'` 单形状；真机矩阵 14 条（补短播即退、时长未知 eof、一次播放计数、关闭时长、升级首启） |
| 10 | §10 改「评审决策」、升 v0.2、更新变更记录 | §10、§11、标题 | ✅ D1–D10 全部写入并标落点；§11 两行；标题升 v0.2 修订定稿；仅留真机实测项 |

**净结论：10/10 完成。**

---

## 3. 硬约束与决策复评

| # | 硬约束 | v0.1 | v0.2 复评 |
| --- | --- | --- | --- |
| 1 | 几何/BADGE 冻结、`chrono_gate` 全过 | ⚠️ | ✅ 不改常量/`BADGE`/`RailCard`；`end_ts` 公式仅在 `homeFeed` 适配层 |
| 2 | 不新增第二个时钟 | ✅ | ✅ 无 `setInterval`；500ms 为一次性 `Promise.race`，不是周期时钟 |
| 3 | 不伪造成功 | ⚠️ | ✅ 挂载首写只认页面真实挂载；外置不写；`durationMs` 未知写 0；`finished` 有 eof 入参；预览命令报错不造假 |
| 4 | 禁 `clamp()`、令牌、`--fs-*` | ✅ | ✅ |
| 5 | 单份前端 / 断点 | ✅ | ✅ |
| 6 | 默认行为不变 | ✅ | ✅ |
| 7 | 命令契约唯一来源 | ⚠️ | ✅ `watch_*` 进共享表；`source_vod_*` 壳侧 + `probe:win` 路由断言；无第二份命令表 |
| 8 | 不新增表、不加迁移 | ✅ | ✅ kv `watch_history`；`audio_session` 写入结构一字节不动（`probe:win:1036-1052` 保持） |
| 9 | `plugin_config` ≤ 32 KiB | ✅ | ✅ |

**决策核验**：D1 §1/§7；D2 §3.1/§3.2/§4.4；D3 §4.3；D4 §4.4；D5 §4.1/§4.3；D6 §3.3/§3.5；D7 §3.4；D8 §4.1；D9 §3.5；D10 §5.2。十条均在正文有落点。

---

## 4. 复评新发现（口径级 / 实施注意，不推翻设计）

**R1（P2，断言改法已定）**：`probe:win:876` 是整串字面比对 `homeFeed` 的 derived 依赖；P1c 把 `watchHistory` 追加到 derived 数组时，必须同步把断言字符串改成 `epgChannels, epgProgrammes, epgDayStart, playlistSession, lastPlayed, bookProgressRecent, audioSessions, homeLiveChannel, watchHistory`（vod.md §8 已列「改」）；P1a 不动 `homeFeed`，不要提前改这条断言。

**R2（P2，`endedSentFor` 复位时机）**：vod.md §3.4 只说「记录已为哪个 `activeUrl` 发过 `ended`」，未写复位点——实施时须在**挂载首写**与 **`player:track` 切集新条首写**两处把 `endedSentFor` 复位为空（新会话/新集尚未发过 `ended`），否则第二集自然结束时 `onDestroy` 兜底会被误判成已发。

**R3（P2，`close()` 的实际函数位置）**：vod.md 写的「`close()` 先保存再 `stop`」对应 `PlayerView.svelte:886` 附近的 stop 路径（注释「停播前先取消在听的语音……再发 stop」）；实施时在**同一处**插入 `Promise.race([save, 500ms])` 即可，不要另起第二个 close 出口，也不要改 `cancelVoiceForPlayback` 的既有顺序。

**R4（P2，P1b 跨壳范围）**：`start_ms` 在 Linux 壳（`src-tauri/src/shell/player_window.rs`）同轮补 `--start` 属跨 crate 改动，P1b 门禁须同时跑 `windows-shell` 与 `src-tauri` 相关单测；若同轮来不及，按 D9 附加条件只在变更说明写明「续播仅 Windows 壳生效」，不得口头宣称三壳一致。

**R5（P2，P1a 不越界提醒）**：P1a 只做 `host_api.rs` 的常量/命令/`watch_key`/更新矩阵/单测 + `bridge/index.ts` mock；**不得**在 P1a 顺手改 `homeFeed.ts`、`ChronoRail.svelte`、`PlayerView.svelte`、`player.rs`（这些属 P1b/P1c），避免单轮跨四层无法定位回归。

---

## 5. 授权范围与门禁（P1a）

| 项 | 内容 |
| --- | --- |
| 授权对象 | `design/windows/vod.md` v0.2 §7 的 **P1a 数据层** |
| 允许改动 | `src-tauri/src/shell/host_api.rs`（`WATCH_HISTORY_NS/KEY/CAP`、`watch_progress_save`、`watch_history_recent`、`watch_history_remove`、`watch_key`、`SHARED_COMMANDS` 增 3 条、`dispatch_shared` 3 个分支、单测）；`src/lib/bridge/index.ts`（3 条 mock）；`src-tauri/tests/host_contract_gate.rs`（如需断言 3 条）；`scripts/probe-windows-contract.mjs`（如需断言）；`windows-shell/src/main.rs` 无需改（共享命令经 `dispatch_shared` 自动生效） |
| 禁止改动 | `windows-shell/src/audio_session.rs`（写入结构/命令不动）；`chronoModel.ts` / `chrono.rs`（几何与 `BADGE`）；任何建表/迁移；`homeFeed.ts` / `ChronoRail.svelte` / `PlayerView.svelte` / `player.rs`（P1b/P1c）；`sourceStore` / `source_config_*` |
| 退出条件 | `cargo test --offline --no-default-features --test host_contract_gate` 全过；`--lib` 新增单测全绿（key 六用例、矩阵全部字段、`plays` 幂等、`endedAt` 复位、`finished`、cap 截断、remove/clear、duration 钳制）；`chrono_gate` 11/11；`s3_remote_gate` 6/6；`npm run check`；`probe:win` 196/0 不回退；变更说明登记（升 patch 与否按发布流程） |
| 下一期 | P1b 完成后跑续播/计数真机；P1c 完成后跑 §8 真机矩阵 14 条并出报告；P2a 起另立轮次 |

---

## 6. 签字

| 项 | 状态 |
| --- | --- |
| 复评负责人 | 待用户指定（沿用既有设计复评惯例） |
| 评审 §9 修订清单 | **10/10 完成** |
| 硬约束 | **9/9 成立** |
| 决策 D1–D10 | **全部写入并落地** |
| 进入实施 | ~~通过，授权 P1a~~ → **暂停**（2026-12-25 晚：D1–D3 专项复评中，待 `vod.md` 定稿后重签） |
| 本轮改动 | **无**（本复评仅新增 `design/windows/vod-recheck.md`；之前仅文档变更：`vod.md` v0.2、`vod-review.md` 决策状态、旧稿文首 supersede 注） |
