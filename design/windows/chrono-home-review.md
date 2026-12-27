# FluxHub · 时间轴主页设计稿（chrono-home.md v0.1）评审意见

> 评审对象：`design/windows/chrono-home.md` v0.1 评审稿（300 行 / 23032 B，SHA-256 `75F89B58F4AAFC97B1A223A7840C7F65A8DCBD523CD1DA47DAB3316726495045`）
> 评审日期：2026-12-25　｜　评审性质：静态设计评审（**未实施、未改源码**）
> 评审方法：逐文件核对设计稿声称的落点与真实源码、契约内核、门禁、静态探针、交付档案；重跑 `probe:win` 确认基线。

---

## 1. 评审结论

**设计方向：通过（ship for 方向）。　进入实施：不通过（no-ship for 实施）。**

定位（时间轴升为全局主页 / 全局总览与调度台）、四条非目标边界、八条硬约束、G1–G9 差距清单与 §5 八组功能的对应关系成立，且与 `chrono_gate.rs` 的几何契约、`intentQueue.ts` 的共享队列语义、0.6.82/0.6.83 的播报与故障监测默认行为均不冲突。

但设计稿含 **3 条 P0（事实错误 / 自相矛盾，照此实施必然破坏既有契约）、5 条 P1（会导致返工或范围不可执行）、4 条 P2（表述与可执行性）**，且 §11 六条未决问题尚未收敛为决策。要求：先出 v0.2 修订稿修完 3 个 P0、5 个 P1，把 D1–D6 写入设计稿，再进入 P1 实施；**本评审不授权任何代码改动**。
>
> 2026-12-25 用户已逐条拍板 **D1–D6 全部六条决策**（D2 = 方案 A、D6 = 采纳评审建议，D1 / D3 / D4 / D5 均采纳评审建议值），详见 §6。

---

## 2. 评审范围与基线

| 核对项 | 结论 |
| --- | --- |
| 被评审稿未被本轮改动 | 已还原至 300 行 / 23032 B，与改动前一致 |
| 源码仍为还原态 | `ChronoRail.svelte` 677 行；`App.svelte` `NAV[0].group='观看'`、`META.chrono.ops` 未改 |
| 契约内核与门禁 | `src-tauri/src/shell/chrono.rs`、`src-tauri/tests/chrono_gate.rs` 均在；`frontend_mirrors_contract_constants_and_badges` 校验 `BADGE[` / `TRACK_ORDER` / `App.svelte` 含 `chrono` |
| 静态探针 | `node scripts/probe-windows-contract.mjs` → **161 passed / 0 failed** |
| 事件与命令 | `player:opened` / `player:state` / `player:error` 确实存在（`PlayerView.svelte:97`、`channelSwitch.ts:50`、`playerContext.ts`、`player.rs`），非虚构 topic |
| 交付口径 | `.delivery-progress.md`：`probe:win` 逐条静态枚举、无 `MIN_CHECKS`；新增 `probe:playlist` 用例需同步上调 `MIN_CHECKS`（当前 137） |

---

## 3. 问题清单

### P0 · 必须先修（照此实施会破契约或写不出代码）

**P0-1　§5.2 / §7：EPG 映射字段名写错**
- 设计写「`start/end` → `start_ts/end_ts`，频道名 + 节目标题 → `title`」。
- 真实 `src/lib/stores/epgStore.ts:9-17`：`EpgProgramme { channel_id, title, start_ms, stop_ms, continues_prev, continues_next }`；`EpgChannel { id, name }`。**没有 `start` / `end` 字段**，频道名须由 `channel_id` 经 `epgChannels` 查表得到。
- 影响：`homeFeed.ts` 的 live 轨适配层按稿子写会编译不过或全空；`epgDayStart` 与 `dayStartOf` 的对齐口径虽成立，但缺 `continues_prev/next` 的处理约定（跨日节目会被截断或重复）。
- 修订要求：把字段名改为 `start_ms` / `stop_ms`，写明 `channel_id → epgChannels[id].name`，并定义 `continues_prev/next` 在卡片边界上的取舍。

**P0-2　§3-2 / §5.7 / §9：`ownsKey()` 闸门要求「保留」，但保留即失效**
- 真实 `ChronoRail.svelte:292-297`：
  ```
  if (!el || el === document.body) return true;
  if (el.closest('.chrono')) return true;
  return !el.closest('button, a, input, select, textarea, nav, [tabindex]');
  ```
  组件是 `<svelte:window onkeydown>` 全局监听。设计新增的搜索框、快捷入口、四轨 chip、阶段 chip、详情按钮**全部位于 `.chrono` 容器内**，会被第二行直接判定为「时间轴接管」，吞掉输入框的方向键 / Enter / 空格，以及按钮的 Enter。
- 影响：§5.7 `/` 聚焦搜索框、`Esc` 退出筛选、`ownsKey()` 保证不吞键三条同时失效；`chrono_gate.rs` 不管键盘，探针也暂无该断言，故障会一路流到真机。
- 修订要求：**先排除交互控件、再判 `.chrono`**，并明确 `/`、`Esc` 在 `ownsKey()` 之前的处理顺序；新增至少 1 条 `probe:win` 静态断言锁定该顺序，1 条真机用例覆盖「搜索框内按方向键/Enter 不被时间轴吃掉」。

**P0-3　§3-4 / §5.3 / §5.5 / §6-F1：筛选派生与 `nextWakeMs` 边缘缺可实施口径**
- 真实 `ChronoRail.svelte:130-145` 的 `$effect` 取 `const edges = cards.flatMap(c => [c.start_ts, c.end_ts])` 后交给 `nextWakeMs(Date.now(), edges, ppm)`，`schedule()` 自递归 `setTimeout`。
- 设计引入 `cardList = cards.filter(...)` 作为唯一候选集，又要求「统计/倒计时/到期检查合并进 `nextWakeMs` 边缘」「禁止新增 1Hz」，但**没有说明**：edges 改用 `cardList` 后 `$effect` 会追踪 `$derived` 而在每次搜索按键时重建定时器；「临期（≤15min）/ 已到期」应以**绝对时间戳** `time_ms - 15min` 与 `time_ms` 入 edges（`FOCUS_STEP_MS=900_000` 正好 15min）；`query` / `trackOn` / `phaseFilter` 变化时 edges 集合需重算。
- 影响：实施者要么把 edges 留在 `cards`（意图到期不刷新），要么新加 `setInterval`（破硬约束 4）。
- 修订要求：给出 edges 的构造式与 `$effect` 依赖清单，写明「一次筛选变化只允许重建一个 timer，不得出现第二个时钟」。

### P1 · 会导致返工或范围不可执行

**P1-1　§5.2 / §10-P2：阅读与音频轨的真实数据源不存在**
- 盘点 `src/lib` 全量 store 与组件：无 `readerSession` / `audioSession` / `lastRead` / `readingProgress` 等导出；`reader` 属演示页（ReaderDemo），`audio` 仅是 `TRACK_ORDER` 里的概念轨。设计写「阅读器会话 / 音频播放会话（现有接口盘点后接）」并把它放进 P2，属于把不存在的接口写成待办。
- 影响：P2 的「`homeFeed.ts` 四轨映射」不可执行，实施到一半会停在数据盘点。
- 修订要求：P2 收窄为 live/vod 两轨真实化；reading/audio 明确为「演示兜底 + 逐轨可见『演示』角标」，真实化升 P3 且**须先评审会话数据源契约**（含是否新增宿主命令）。

**P1-2　§4.2 / §8 / §9：轨区高度只有桌面态口径，堆叠态口径缺失**
- 真实 CSS：`ChronoRail.svelte:496` 桌面 `.chrono { --rail-h: calc(100vh - 240px); --rail-min: 468px; --rail-max: 560px }`；`:665` 堆叠态（<820px）**固定 `--rail-h: 490px` / min / max 均 490**。
- 设计只给「`calc(100vh - 316px)`（B+C 约 76px）」，且 §9 真机矩阵要求「820 以下堆叠、700 高窗口」。B/C 在堆叠态折行会吃掉更多纵向空间，固定 490 时图例/详情条极易被挤出。
- 修订要求：补桌面态与堆叠态两套高度预算表，写明 316 是**设计预算值**、实施按实测微调；真机矩阵要含「700 高 + 820 宽」组合态。

**P1-3　§5.4 / §11-2：详情条 A/B 二选一缺高度账，评审无法裁决**
- 方案 A（轨区下方独立条）与 §4.2 的 316px 扣除叠加：现有桌面已扣 240px、轨区 min 468px，再加详情条 + 图例，700 高窗口没有余量。方案 B 挤占 278px 右栏的意图行数（现有 `INTENT_ROW_H=56`、轨区 468 → 约 8 行）。
- 修订要求：先给两方案在 700 / 900 高窗口的行数/像素预算，再定 A 或 B；本评审倾向 A（不改右栏职责），但要求把详情条做成**可折叠**，折叠态不占额外高度。

**P1-4　§3-3 / §5.4 / §7 / §10-P2：`activate()` 的动作链与回执归属未定义**
- 真实 `activate()`（`ChronoRail.svelte:207-211`）只写 `notice`，不发任何宿主命令。设计说「接入后必须拿到 `player:opened` / `player:state` 等真实回执才回报成功」，但没写：由谁发命令（`bridge.sendCommand` 的哪一条现有命令）、谁订阅 `player:opened`（现有订阅在 `PlayerView.svelte` / `channelSwitch.ts` / `playerContext.ts`）、回执如何回传到详情条、`player:error` 时如何降级为失败提示。
- 影响：事件名属实（非虚构），但「不伪造成功」这条硬约束不可测、不可验收。
- 修订要求：补一条 `activate` 动作链时序（发命令 → 等 `player:opened` → 成功态；`player:error` / 超时 → 失败态；演示数据 → 永不发命令），并给出对应的验收用例。

**P1-5　§3-5 / §4.2 / §5.8：禁用 `clamp()` 的连带影响没写进硬约束**
- `scripts/probe-windows-contract.mjs:153` 断言 `FluxField.svelte` 与 `ChronoRail.svelte` 都不含 `clamp(`。设计要求「轨区高度按实测微调」+「响应式断点」，实施者第一反应就是用 `clamp()`，会直接踩断 `probe:win`。
- 修订要求：硬约束 5 补一句「新增高度/响应式 CSS 只能用 `calc()` + `min-height` / `max-height` 组合，禁止 `clamp()`」，`probe:win` 153 条保持全绿。

### P2 · 表述与可执行性

| # | 位置 | 问题 | 建议 |
| --- | --- | --- | --- |
| P2-1 | §2.2-G9 / §5.7 | 实际 `META.chrono.ops` 三项全不符：`[['移动播放头','← →'],['插入一条意图','＋'],['切换轨道密度','D']]`，而真实 `onKey` map 是 ←→↑↓ / Enter / Space / I / T；设计建议的三项也漏了 Enter / Space | 改成 4 项含 `Enter / Space`，删掉不存在的 D / ＋ |
| P2-2 | §9 | 「新增断言（实施时补）」是占位文字，没给断言名与数量，与既有 `probe:win` 161/0 流程不衔接 | 列出待增断言清单（主页分组、`onNavigate` 接线、`ownsKey` 顺序、禁用 `clamp`、唤醒边缘无 `setInterval`） |
| P2-3 | §10-P1 | P1 一屏塞进导航分组 + 页头 + 快捷入口 + 搜索筛选 + 详情条 + 统计 + 键位 + 三处文案同步，且同改 677 行 `ChronoRail.svelte` 与 `App.svelte`，与项目「逐轮清单、单轮小改动 + 5 gates」节奏不符 | 拆 P1a（壳层/导航/快捷入口）与 P1b（筛选/详情/键位），各自独立出新版与真机截图 |
| P2-4 | §2.1 / §5.3 / §7 | `buildDemo()` 实际是四轨 × `i=-8..15`、每 3h 一场、时长 2.9h、按本地零点对齐；稿子只写「围绕现在铺陈三态」，无法支撑 §5.3「阶段筛选随 now 自然过期」的推导；§7「不新增命令」与 §10-P3「`home_feed` 命令」需显式标注「P3 另评审」 | 补精确排程口径与一句例外说明，避免被读成自相矛盾 |

---

## 4. 硬约束逐条核对（§3）

| # | 约束 | 核对结论 |
| --- | --- | --- |
| 1 | 几何契约冻结、`chrono_gate.rs` 全过 | ✅ 与 `chrono.rs` / `chronoModel.ts` 常量、`frontend_mirrors_*` 断言一致 |
| 2 | 视图不算几何、筛选后仍调用 `focusHorizontal/focusVertical` | ⚠️ 方向正确，但 `focusVertical` 的 `nextNonemptyTrack(cards,…)` 依赖传入集合；传 `cardList` 才能跳过关闭轨，需在稿中写明（并入 P0-3） |
| 3 | 不伪造成功 | ⚠️ 口径正确但不可测（P1-4） |
| 4 | 唤醒语义、禁 1Hz | ❌ 缺可实施口径（P0-3） |
| 5 | 禁用 `clamp()`、语义令牌、BADGE 角标 | ⚠️ 断言属实（探针 153 行），但缺连带约束（P1-5） |
| 6 | 单份前端 / 响应式断点 | ⚠️ 方向正确，堆叠态高度口径缺（P1-2） |
| 7 | 默认行为不变（`voice.announcements.enabled=false`、不自动播放/自启/轮询） | ✅ 与 0.6.82/0.6.83 落地链路无冲突 |
| 8 | 共享队列结构不变 | ✅ 与 `intentQueue.ts` 实况一致：key `fluxhub.intent.queue`、`MAX=20`、`pushIntent` 插队首、`IntentRow` 四字段 |

**净结论**：8 条中 4 条完全成立，3 条需补口径，1 条（硬约束 4）不成立需重写。

---

## 5. 需求覆盖矩阵

| 差距 | §5 对应 | 覆盖 | 备注 |
| --- | --- | --- | --- |
| G1 无主页语义 | §5.1 | ✅ | `NAV` 改组 + 页头 eyebrow，不改 `ViewId` 联合，正确 |
| G2 演示数据未接真实源 | §5.2 | ⚠️ | live/vod 可做；reading/audio 不可做（P0-1 / P1-1） |
| G3 无搜索/筛选/空态 | §5.3 | ⚠️ | 状态定义清楚，派生与唤醒口径缺（P0-3） |
| G4 无焦点详情 | §5.4 | ⚠️ | 内容完整，版式待裁决（P1-3） |
| G5 无快捷入口 | §5.1 | ✅ | `onNavigate?` 可选 props、不传时无副作用，设计稳妥 |
| G6 统计不全 | §5.6 | ✅ | 明确基于**未筛选** `cards`，避免「总览变局部」，是好决策 |
| G7 意图队列无到期态 | §5.5 | ⚠️ | 派生状态不写回 store 的口径正确；唤醒边缘缺公式（P0-3） |
| G8 键位不全 | §5.7 | ❌ | 闸门会失效（P0-2） |
| G9 `META.chrono.ops` 误导 | §5.7 | ⚠️ | 建议值漏真实键位（P2-1） |

---

## 6. §11 六条未决问题 · 评审决策建议（D1–D6）

| 决策 | 结论 | 依据 / 附加条件 |
| --- | --- | --- |
| **D1** 演示数据替换比例 | **用户已定（2026-12-25）：逐轨回落 + 可见「演示」角标** | 按 P1-1 收窄：live/vod 可真实，reading/audio 固定演示兜底并标「演示」；页头「部分内容为演示数据」提示保留；与 D6 一致 |
| **D2** 详情条版式 | **用户已定（2026-12-25）：方案 A（轨区下方独立条）** | 定案后不再保留 A/B 二选一；详情条须可折叠，折叠态不占额外高度；仍须补 P1-3 高度预算表（桌面 700 / 900 高、堆叠 490px），并按实测微调 316px 口径，结果写入 v0.2 变更记录 |
| **D3** 起播回执口径 | **用户已定（2026-12-25）：`player:opened` 为准** | 不得仅凭 `player:state` 首帧宣称成功；topic 名已核实存在；按 P1-4 补完整动作链与超时失败态；演示数据永不发起命令 |
| **D4** 意图「已到期」是否自动提醒 | **用户已定（2026-12-25）：只标记、不自动播、不自动删** | OSD / 桌宠提醒留 P3，且必须接 `announcement:visual` 既有链路、不改 `voice.announcements.enabled=false` 默认行为 |
| **D5** 轨区高度 316px 口径 | **用户已定（2026-12-25）：设计预算值，非实现常量** | 实施按 B/C 实测微调；同时补堆叠态 490px 与 700 高窗口矩阵（P1-2）；CSS 禁用 `clamp()` |
| **D6** 阅读/音频数据源盘点 | **用户已定（2026-12-25）：采纳评审建议** | `src/lib` 无 `readerSession` / `audioSession` / `lastRead` 等接口；P2 只做 live/vod 真实化，reading/audio 固定「逐轨演示兜底 + 可见『演示』角标」，且不承诺可播放；真实化升 P3，须先单独评审会话数据源契约与是否新增宿主命令 |

> 决策写入 v0.2 后，§11 应改名为「评审决策」，仅保留真机实测项，不再留开放式问题。
>
> **决策状态（2026-12-25 用户拍板）：D1–D6 全部确认。** 首轮定的 D2 = 方案 A、D6 = 采纳评审建议；本轮补齐 D1 / D3 / D4 / D5，四条均采纳评审建议值。v0.2 可直接落稿，不再保留任何开放式决策。

---

## 7. 实施前必须补齐的门禁与断言

1. `src-tauri/tests/chrono_gate.rs` 保持全过；几何常量、`BADGE[`、`TRACK_ORDER`、`App.svelte` 含 `chrono` 三条源码同构扫描不破。
2. `scripts/probe-windows-contract.mjs` 基线 **161/0** 不回退；新增断言至少覆盖：主页分组与 `onNavigate` 接线、`ownsKey` 排除交互件先于 `.chrono`、新增 CSS 无 `clamp(`、唤醒 edges 由 `cardList` 构造且无第二个 `setInterval`。
3. `npm run check`、`node scripts/probe-windows-contract.mjs`、宿主 `cargo test`（GNU 单线程口径）三件套按既有 5 gates 流程执行；新增 `probe:playlist` 用例才需上调 `MIN_CHECKS`（当前 137）。
4. 真机矩阵补齐 1120 / 1280 / 1440 宽、820 以下堆叠、700 高窗口，以及「搜索框内方向键 / Enter 不被吞」「演示数据不误报成功」「筛选后焦点导航」「意图临期与到期」四条交互用例；沿用 Explorer 启动链避开 WebView2 注入白屏。
5. 若 P1 拆分实施，每轮都要留变更说明与截图证据，保持「源码 / 安装记录 / MSI」三方一致口径。

---

## 8. 值得保留的设计决策（不因评审意见推翻）

- **四条非目标边界**（不替代 `EpgGrid`、不做播放历史、不内嵌完整播放器/设置/阅读器、不新增第二份前端）有效防止主页膨胀，应原样保留。
- **「演示数据可见标记」+「不伪造成功」** 与 0.6.82 播报生产者「不得误报完成」同口径，是关键的正确约束。
- **统计基于未筛选 `cards`**、**意图派生状态只在会话内不写回 store**、**快捷入口用可选 `onNavigate?` 且不传时无副作用**——三处都避开了污染共享状态，设计成熟。
- **不新增宿主命令 / 不新增事件 topic**（P1/P2 只复用现有命令与事件），与 `probe:win` 的命令契约体系一致；P3 的 `home_feed` 明确标为「另评审」即可。
- §6 四条流程（进入主页 / 检索并打开 / 安排未来 / 跨模块跳转）覆盖主链路，可作为验收用例的骨架。

---

## 9. v0.2 修订清单（按优先级）

| 序 | 动作 | 对应问题 |
| --- | --- | --- |
| 1 | 改 EPG 字段名与频道查表口径，补 `continues_prev/next` 取舍 | P0-1 |
| 2 | 重写 `ownsKey` 修订要求 + `/`、`Esc` 顺序 + 断言要求 | P0-2 |
| 3 | 补 `cardList` → edges 构造式、`$effect` 依赖清单、双时钟禁令 | P0-3 |
| 4 | 收窄 P2 到 live/vod，reading/audio 升 P3 | P1-1 |
| 5 | 补桌面/堆叠高度预算表与 700 高窗口口径 | P1-2 |
| 6 | 补详情条 A/B 高度账，定 A 且可折叠 | P1-3 |
| 7 | 补 `activate` 动作链时序与成功/失败/演示三态 | P1-4 |
| 8 | 硬约束 5 补禁用 `clamp()` 的 CSS 写法 | P1-5 |
| 9 | 修 `META.chrono.ops`、§9 断言清单、拆 P1a/P1b、补排程口径 | P2-1~4 |
| 10 | §11 改为「评审决策 D1–D6」，标题升 v0.2 并更新变更记录 | §6 |

> 第 4 项（收窄 P2 到 live/vod）与第 6 项（详情条高度账、定 A 且可折叠）**决策已定**，v0.2 按上述结论直接落稿，不再留 A/B 或数据源盘点作为开放问题。

---

## 10. 评审签字

| 项 | 状态 |
| --- | --- |
| 评审负责人 | 待用户指定（沿用既有设计评审稿惯例） |
| 设计方向 | **通过** |
| 决策状态 | **D1–D6 全部确认**（2026-12-25 用户逐条拍板）：D2 = 方案 A、D6 = 采纳评审建议，D1 / D3 / D4 / D5 均采纳评审建议值 |
| 进入实施 | **不通过**，待 v0.2 修订稿完成后再评审一次 |
| 本轮代码改动 | **无**（设计稿已还原，仅新增本评审意见文件并固化两条决策） |
