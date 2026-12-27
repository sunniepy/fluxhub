# FluxHub · 时间轴主页设计稿 v0.2 复评结论

> 复评对象：`design/windows/chrono-home.md` v0.2 修订定稿（384 行 / 34467 B）
> 复评依据：`design/windows/chrono-home-review.md`（194 行 / 18811 B）§9 修订清单、§3 问题清单、§4 硬约束核对、§6 决策、§7 门禁
> 复评日期：2026-12-25　｜　性质：静态设计复评（复评阶段未改源码）
> 方法：逐条比对 v0.2 声称的落点与真实源码（`chronoModel.ts` / `ChronoRail.svelte` / `App.svelte` / 各 store / `probe-windows-contract.mjs` / `chrono_gate.rs`），并复跑 `probe:win`（161/0）

---

## 1. 复评结论

**复评通过。授权进入 P1a（主页壳层），范围严格限于 §10 第一期 + 本结论 §5 的顺序微调。**

- 评审 §9 的 10 条修订清单**全部落稿**，3 个 P0 / 5 个 P1 / 4 个 P2 均已闭环，且修订内容与源码事实一致；
- D1–D6 六条决策**全部写入 §11** 并在 §5.2 / §5.4 / §5.5 / §4.2 有对应落地口径；
- 8 条硬约束复评后 **8 条成立**（v0.1 为 4 成立 / 3 待补 / 1 不成立）；
- 新增 §12 实施清单与门禁、§13 变更记录，§9 验收标准从占位文字变为 8 条具体断言清单 + 真机矩阵。

复评另查出 **5 条口径级问题（R1–R5，均为 P2 表述层，不推翻设计方向）** 与 **1 条实施顺序冲突（R2，P1 级，须在授权时一并调整）**，逐条见 §4；已同步微调设计稿口径（§6）。

---

## 2. 修订清单逐条核验（评审 §9）

| 序 | 动作 | v0.2 落点 | 核验 |
| --- | --- | --- | --- |
| 1 | EPG 字段名 / 频道查表 / `continues_prev/next` | §5.2、§7 | ✅ 与 `epgStore.ts:4-17` 逐字一致：`EpgChannel { id, name }`、`EpgProgramme { channel_id, title, start_ms, stop_ms, continues_prev, continues_next }`；§5.2 写明 `channel_id → epgChannels[id].name` 拼 `频道名 · 节目标题`，`progress: 0`，并定义跨日节目不拆分、对应 `end_ts` 不入 edges |
| 2 | 重写 `ownsKey` + `/`、`Esc` 顺序 + 断言 | §3-2、§5.7、§9 | ✅ 伪代码为「先排除交互控件 → `!el/body` → `.chrono`」，与现有 `:292-297` 的错误顺序相反；`/`、`Esc` 先于 `ownsKey`；键位冲突矩阵、§9 断言齐备 |
| 3 | `cardList` → edges 构造式 / `$effect` 依赖 / 双时钟禁令 | §3-4、§5.3、§5.5、§6-F1 | ✅ edges = `cardList` 的 `start_ts/end_ts` ∪ `$intents` 的 `time_ms−15min` 与 `time_ms`（`time_ms>0`）；依赖 `cardList`/`$intents`/`ppm`；写清「重建同一个 timer」、先 `clearTimeout`、禁 `setInterval`/1Hz/第二时钟；与 `:130-145` 现有 `$effect` 结构、`chronoModel.ts:91-99` `nextWakeMs` 实现吻合（内含 1 像素步长与整分边界，边缘由 edges 传入） |
| 4 | P2 收窄 live/vod，reading/audio 升 P3 | §5.2、§10-P2/P3、§11-D6 | ✅ 明确写出「`src/lib` 无现成会话接口」的盘点结论、逐轨演示兜底 + 可见「演示」角标、P3 须先评审数据源契约；**不承诺可播放** |
| 5 | 桌面/堆叠高度预算表 + 700 高口径 | §4.2、§8、§9、§11-D5 | ✅ 三行预算表（900 高 / 700 高 / 堆叠），316px 定性为预算值、`min-height: 468px` 兜底、详情条默认折叠建议、矩阵含「700 高 + 820 宽组合态」；口径瑕疵见 R1 |
| 6 | 详情条定 A 且可折叠、补高度账 | §4.2、§5.4、§11-D2 | ✅ 不再保留 A/B；独立条接轨区下方、图例上方、可折叠、折叠态不占高度、不改 278px 右栏；§4.2 表给出展开 ≤48px / 折行 ≤64px |
| 7 | `activate` 三态与动作链时序 | §3-3、§5.4、§6-F2、§7 | ✅ 演示不发命令 / 成功等 `player:opened` / 失败 `player:error` 或超时（建议 5s）；走 `bridge.sendCommand` + `bridge.onNativeEvent` 既有订阅链；超时与命令确切名列为真机实测项，未虚构 |
| 8 | 硬约束 5 补禁用 `clamp()` 的 CSS 写法 | §3-5、§8、§9 | ✅ 明确「只用 `calc()` + `min-height`/`max-height`」；`probe-windows-contract.mjs:153` 确实断言 `FluxField.svelte` 与 `ChronoRail.svelte` 不含 `clamp(` |
| 9 | 修 `META.chrono.ops` / §9 断言 / 拆 P1a·P1b / 补排程口径 | §5.7、§9、§10、§2.1 | ✅ ops 四项与真实 `onKey` map（←→↑↓ / Enter / Space / I / T）一致，删 `D` / `＋`；断言清单 8 条具体化；P1a/P1b 拆分；`buildDemo()` 四轨 × `i=-8..15`、每 3h 一场、2.9h 时长、零点对齐口径补齐；§7 已标「P3 例外」 |
| 10 | §11 改「评审决策」、升 v0.2、更新变更记录 | §11、§13、标题 | ✅ D1–D6 全部写入且仅留真机实测项；§13 两行变更记录；新增 §12 |

**净结论：10/10 完成。**

---

## 3. 硬约束与决策复评

| # | 硬约束 | v0.1 结论 | v0.2 复评 |
| --- | --- | --- | --- |
| 1 | 几何契约冻结、`chrono_gate.rs` 全过 | ✅ | ✅ 常量与 `chronoModel.ts:10-26` 一致（`FOCUS_STEP_MS=900_000`、`MIN_WAKE_MS=250`、`VIEW_MIN_MINUTES=240`、`VIRTUAL_PAD_MINUTES=60`、`LABEL_W=90`、`QUEUE_W=278`） |
| 2 | 视图不算几何、候选集合传筛选结果 | ⚠️ | ✅ §3-2 明确 `cardList` 为唯一候选集并点名 `focusVertical` 的 `nextNonemptyTrack` 依赖传入集合 |
| 3 | 不伪造成功 | ⚠️ | ✅ §5.4 三态可测，演示数据永不发命令 |
| 4 | 唤醒语义、禁 1Hz | ❌ | ✅ 已重写为可实施口径，且与 `nextWakeMs` 实现逐行吻合 |
| 5 | 禁用 `clamp()`、语义令牌、BADGE 角标 | ⚠️ | ✅ 连带 CSS 约束已写入 |
| 6 | 单份前端 / 响应式断点 | ⚠️ | ✅ 高度口径补齐；**断点表述需按 R1 精确化**（不影响 P1a） |
| 7 | 默认行为不变 | ✅ | ✅ 仍成立 |
| 8 | 共享队列结构不变 | ✅ | ✅ 与 `intentQueue.ts:11-20,52-65` 一致（`IntentRow` / key / MAX=20 / 插队首） |

**决策核验**：D1 §5.2 降级可见 + §11；D2 §4.2/§5.4 + §11；D3 §5.4/§7 + §11；D4 §5.5 + §11；D5 §4.2/§8 + §11；D6 §5.2/§10 + §11。六条均在正文有落点，非仅表格填空。

---

## 4. 复评新发现（口径级，不推翻设计）

**R1（P2，断点双口径）**：真实存在**三套断点**——`ChronoRail.svelte:39` 的 JS 堆叠判定 `stacked = viewW < 820`；`:664` 的 CSS `@media (max-width: 760px)` 才把 `--rail-h` 固定为 490px；`App.svelte:1579` 手机档是 `@media (max-width: 767px)`。v0.2 §3-6「820px 堆叠」对 JS 成立，但 §4.2「堆叠 820 以下 → 固定 490」与 §9「820 以下堆叠」混用了两套口径。**P1a 不碰断点**；P1b 做高度实测前须统一表述与真机矩阵（建议矩阵写「820 以下 JS 堆叠 / 760 以下 CSS 固定 490」两档）。

**R2（P1，实施顺序冲突，已在授权时调整）**：§10 把「`ownsKey` 修正」放在 P1b，但 P1a 就要在 `.chrono` 容器内新增快捷入口按钮；现有 `ownsKey`（`:292-297`）第二行 `if (el.closest('.chrono')) return true` 会吞掉入口按钮的 Enter / 空格与输入框方向键。若照原分期执行，P1a 交付即带一个已知键盘缺陷。→ **授权 P1a 时把「先排除交互控件、再判 `.chrono`」的最小修正提前到 P1a**；P1b 保留 `/`、`Esc` 顺序、新增键位表与对应静态断言。这不改变评审 P0-2 的修订内容，只调整落地轮次。

**R3（P2，props 类型不一致）**：§5.1 写 `onNavigate?: (view: ViewId) => void`，§7 写 `(view: string) => void`；且 `ViewId` 是 `App.svelte:38` 的内部联合类型、未导出。实施按 §7 的 `string` 口径，App 侧传入时做 `go(v as ViewId)` 适配（与既有 `go(id: ViewId)` 兼容）；设计稿 §5.1 已按 §7 统一。

**R4（P2，函数归属表述）**：`progressPct(c)` 是 `ChronoRail.svelte:161` 的组件内函数，不是 `chronoModel.ts` 导出；§5.2 的「`progress` 恒 0（由 `progressPct` 派生）」应理解为「适配层只写 `RailCard.progress = 0`，进度条由组件内 `progressPct` 渲染」。不影响 `homeFeed.ts` 契约。

**R5（P2，门禁落点表述）**：`MIN_CHECKS = 137` 在 `scripts/probe/playlist-harness.mjs:13`，`scripts/playlist-probe.mjs` 只是入口；§9 的「新增用例需上调 `MIN_CHECKS`」应指向 harness 文件。另 **§5.4 的 `activate` 三态属 P2**，P1b 的详情条动作组在此之前只保留现有 `notice` 路径，不得提前接真实源——属分期衔接提醒，非设计缺陷。

---

## 5. 授权范围与门禁

**授权：进入 P1a，且仅 P1a。**

允许改动（v0.2 §10 第一期 + R2）：
1. `App.svelte`：`NAV[0].group` 改「主页」组并改 hint；`META.chrono.about` 改主页职责、`ops` 换 4 项真实键位；`<ChronoRail />` 接 `onNavigate`（`go` 适配）；
2. `ChronoRail.svelte`：新增可选 `onNavigate` props；页头加 `v-eyebrow`「主页 · HOME」、日期与「正在播 N / 可预约 M」派生；新增快捷入口区 B（真实计数、警示态、仅导航）；图例与帮助面板文案同步；
3. `ChronoRail.svelte` 的 `ownsKey` 做 R2 的最小修正（排除交互控件先于 `.chrono`）；
4. 新增 CSS 只用 `calc()` + `min/max-height`，禁用 `clamp()`；不新增 `setInterval`、不改 `$effect` 时钟结构、不改几何常量、不新增宿主命令或事件 topic。

**明确不在授权内**：搜索/筛选/详情条/统计条/新增键位表（P1b）、`homeFeed.ts` 与三态动作链（P2）、阅读音频真实化与 OSD 提醒（P3）、任何 `chrono_gate.rs` / 几何常量 / 播报默认行为改动。

**门禁**：`npm run check` 通过；`probe:win` 基线 161/0 不回退（P1a 新增主页分组 / `onNavigate` / `ownsKey` 断言后允许上调）；`chrono_gate.rs` 宿主 `cargo test` 全过；每轮留变更说明与截图证据，保持源码 / 安装记录 / MSI 三方一致；真机沿用 Explorer 启动链避开 WebView2 注入白屏。R1 断点矩阵、316px 最终值、700 高详情条折叠、起播命令确切名与超时阈值仍属 P1b / 真机实测项。

---

## 6. 复评签字

| 项 | 状态 |
| --- | --- |
| 复评对象 | v0.2 修订定稿（384 行 / 34467 B） |
| 修订清单 | **10/10 完成** |
| 硬约束 | **8/8 成立** |
| 决策 | **D1–D6 全部落稿** |
| 新增问题 | R1/R3/R4/R5（P2 口径）、R2（P1 实施顺序，已调整） |
| 复评基线 | `probe:win` **161/0**；`ChronoRail.svelte` 677 行、`App.svelte` NAV 仍「观看」组（复评时源码零改动） |
| 复评结论 | **通过** |
| 进入实施 | **授权 P1a**（严格限定 §5 范围） |
