# FluxHub · 时间轴主页（Chrono Home）功能设计 v0.2 · 修订定稿

> **状态：v0.2 复评通过，授权进入 P1a（主页壳层）。** 本稿自身仅设计不含代码；授权范围与门禁见 `design/windows/chrono-home-recheck.md` §5（复评结论）。复评基线：`ChronoRail.svelte` 677 行 / `App.svelte` 还原态、`npm run check` 通过、`probe:win` 161/0 全绿。
> 日期：2026-12-25　｜　形态：Windows 桌面壳（Tauri 2 + WebView2，与 Linux / 平板共用同一份 Svelte bundle）
> 上游依据：`FluxHub_开发规格说明书.md` §7B.1、`docs/chrono-rail-delivery.md`、`docs/change-note-2026-12-24-chrono-timeline-v2.md`、`design/windows/README.md`、`design/windows/chrono-home-review.md`（评审意见）
>
> **v0.2 修订依据**：按评审意见修完 3 个 P0、5 个 P1、4 个 P2；D1–D6 六条决策已由用户逐条拍板确认并写入 §11；新增 §12 实施清单与门禁。**复评结论：通过，授权 P1a**（10/10 修订完成、8/8 硬约束成立，另按复评 R1–R5 微调口径、R2 调整实施顺序）；**本稿不含任何代码改动**。

---

## 0. 关联文件（实施时的落点，均已逐一核对存在）

| 层 | 文件 | 角色与核对结论 |
| --- | --- | --- |
| 契约内核 | `src-tauri/src/shell/chrono.rs`（20956 B） | 几何 / 焦点 / 蓝线 / 队列的纯函数，唯一权威 |
| 门禁 | `src-tauri/tests/chrono_gate.rs`（12216 B） | 10+ 条不变量；`frontend_mirrors_contract_constants_and_badges` 校验 `BADGE[` / `TRACK_ORDER` / `App.svelte` 含 `chrono` |
| 前端同构 | `src/lib/stores/chronoModel.ts` | 常量与纯函数镜像；`focusVertical` 依赖 `nextNonemptyTrack(cards,…)` 决定换轨 |
| 主视图 | `src/lib/components/ChronoRail.svelte`（677 行） | 四轨、刻度、蓝线、卡片、意图队列、键盘；`:496` 桌面 `--rail-h: calc(100vh - 240px)` / min 468 / max 560，`:665` 堆叠态固定 490，`:130-145` 时钟 `$effect`，`:292-297` `ownsKey()`，`:207-211` `activate()` |
| 壳体 | `src/App.svelte` | `NAV` 12 项 / 4 组、`PHONE_TABS` 4 项、`META` 说明、`go()`（`:384`）、顶栏 `.brand` 回主页 |
| 共享队列 | `src/lib/stores/intentQueue.ts` | `intents` / `pushIntent` / `removeIntent`；key `fluxhub.intent.queue`、`MAX=20`、插队首、`IntentRow { id, time_ms, action, condition }` |
| 数据源 | `epgStore.ts`、`playlistSession.ts`、`sourceStore.ts` / `sourceModel.ts`、`settingsStore.ts` | 真实业务数据（**仅 live/vod 有可用来源，见 §5.2**） |
| 静态探针 | `scripts/probe-windows-contract.mjs`（51846 B） | `:153` 断言 `FluxField.svelte` 与 `ChronoRail.svelte` 均不含 `clamp(`；当前 `probe:win` **161/0** |

---

## 1. 定位与目标

**一句话**：把时间轴从「观看组里的一个视图」升为**全局主页**——开机第一屏即「现在及接下来几小时的全域安排」，并成为检索、筛选、起播、预约、跨模块跳转的统一入口。

目标拆成三条可验收的：

1. **找得到**：启动即落在主页；从任何视图一键回主页；主页上能直达各模块，且入口带真实状态/计数而不是装饰链接。
2. **看得全**：同一时间坐标上并列直播 / 点播 / 阅读 / 音频四轨，附全局统计（正在播 N、可预约 M、意图 K 条、源健康），卡片可按标题、轨道、阶段检索与筛选。
3. **做得动**：焦点卡片有详情与明确动作（打开 / 加入意图 / 定位），键盘、遥控、语音、桌宠最终落到同一条动作链路；任何操作不阻塞业务、不伪造播放成功。

**非目标**（评审确认保留）：
- 不替代 `EpgGrid` 的频道密集网格视图（按频道看节目表仍是节目单视图）；
- 不改成播放历史 / 观看记录页；
- 不在主页内嵌完整播放器、完整设置面板或完整阅读器；
- 不新增第二份前端、不改几何契约常量、不改播报/桌宠的默认行为。

---

## 2. 现状盘点与差距

### 2.1 已有能力（不动即保留）

| 能力 | 现状（v0.2 精确口径） |
| --- | --- |
| 四轨与几何 | `TRACK_ORDER` 四轨、`LABEL_W=90`、`QUEUE_W=278`、`TICK_H=26`、`TRACK_H=104`、`AUDIO_TRACK_H=82`、`TRACK_GAP=12`、`INTENT_ROW_H=56`，几何全部来自 `chronoModel` |
| 时钟 | `nextWakeMs` 算出下一个真实变化点再唤醒，非 1Hz 轮询；`MIN_WAKE_MS=250`；现有 `$effect` 的 `edges = cards.flatMap(c => [c.start_ts, c.end_ts])`，`schedule()` 自递归 `setTimeout` |
| 视口 | 4 小时（≥240min）、默认锚在「现在前 2h」、±1h 虚拟化、跨零点环绕、`shiftView` 整屏翻页、`goNow` 回现在 |
| 焦点 | 15min 格对齐（`FOCUS_STEP_MS=900_000`）、四向移动、空轨跳过（`focusVertical` 按传入 `cards` 集合判定）、重叠 z 序 `PHASE_Z` |
| 意图队列 | 右侧 278px 常驻、插队首（原行 0 位移）、`jumpToIntent`、`intentMarkerX` 虚线锚点、落 localStorage |
| 键盘闸门 | `ownsKey()`：现有实现是 `!el / body → true`、`el.closest('.chrono') → true`、否则排除 `button, a, input, select, textarea, nav, [tabindex]`；组件为 `<svelte:window onkeydown>` 全局监听（**该实现需按 §3-2 / §5.7 修正**） |
| 数据现状 | `buildDemo()` 四轨 × `i=-8..15`、每 3h 一场、时长 2.9h（留 6min 间隙演示「落间隙取下一卡」）、按本地零点对齐并向前后各铺一天，保证任何时刻打开都有「已播 / 正在播 / 可预约」三态；`activate()` 只写 `notice`「演示数据未关联播放源」，不伪造成功 |

### 2.2 差距清单

| # | 差距 | 影响 | v0.2 处理 |
| --- | --- | --- | --- |
| G1 | `NAV` 中时间轴与播放列表、内容场并列在「观看」组，无独立「主页」语义 | 用户不知道这是总览/中枢 | §5.1 |
| G2 | 卡片是演示数据，未接 `epgProgrammes` / `playlistSession` | 主页好看但不可执行 | §5.2（**收窄到 live/vod**，见 D6） |
| G3 | 无搜索、无轨道开关、无阶段筛选、无空态 | 卡片一多找不到目标 | §5.3 |
| G4 | 无焦点详情面板，选中卡只有 `notice` 一行提示 | 选中之后没有下一步 | §5.4（**方案 A 定案**，见 D2） |
| G5 | 快捷入口缺失，跨模块要回左导航 | 主页不能当调度台 | §5.1 |
| G6 | 统计只有「现在 / 焦点 / 意图」三项 | 缺少一屏总览 | §5.6 |
| G7 | 意图队列只存取与删除，无到期提醒、触发态、过期态、去重 | 「安排未来」闭环没做完 | §5.5 |
| G8 | 键盘只有 ←→↑↓ / Enter / Space / I / T，无 `/`、`Esc`、`Home/End`、`PgUp/PgDn` | 全键盘操作不完整 | §5.7 |
| G9 | `META.chrono.ops` 三项全不符：实际 `[['移动播放头','← →'],['插入一条意图','＋'],['切换轨道密度','D']]`，`D` / `＋` 键位不存在 | 平板右栏说明误导 | §5.7 |

---

## 3. 硬约束（不可破，实施前逐条核对）

1. **几何契约冻结**：`LABEL_W / QUEUE_W / TRACK_H / FOCUS_STEP_MS / MIN_PX_PER_MIN / VIEW_MIN_MINUTES / VIRTUAL_PAD_MINUTES` 等常量、`pxPerMin` / `cardGeometry` / `nowLineX` / `focusHorizontal` / `focusVertical` / `virtualWindow` / `nextWakeMs` 语义不改；`chrono_gate.rs` 全部通过，含源码同构扫描。
2. **视图不算几何，且候选集合必须传筛选结果**（v0.2 补强）：搜索/筛选/统计/详情只做派生显示，不重写时间计算；`cardList = cards.filter(...)` 是**唯一候选集合**，`focusHorizontal` / `focusVertical` / `focusTarget` / `focusCard` / `visibleCards` / 图例计数 / 详情面板全部基于它。特别地 `focusVertical` 的 `nextNonemptyTrack(cards,…)` 依赖传入集合——**只有传 `cardList` 才能跳过被 `trackOn` 关闭的轨**；不得把 `cards` 传进去再靠视图层补过滤。
3. **不伪造成功（三态可测，v0.2 重写）**：`activate()` 从「只写 notice」升级为动作链，但必须按 §5.4 的三态执行——演示数据**永不发起命令**；真实源须拿到 `player:opened` 才进成功态，`player:error` / 超时进失败态；与既有播报生产者「不得误报完成」同口径。
4. **唤醒语义（v0.2 重写，原稿缺可实施口径）**：现有 `$effect` 是单条自递归 `setTimeout`，**全组件只允许一个时钟**。改造后：
   ```
   edges = cardList.flatMap(c => [c.start_ts, c.end_ts])
          ∪ $intents.flatMap(i => [i.time_ms - 15min, i.time_ms])   // 临期/到期，仅 time_ms > 0
   ```
   `nextWakeMs` 已内含「1 像素步长 / 整分」两类边界，无需额外入 edges；`FOCUS_STEP_MS=900_000` 正好 15min，临期阈值与焦点格对齐。`$effect` 显式依赖：`cardList`、`$intents`、`ppm`（`now` 由 `schedule()` 内 `Date.now()` 读取，不作为依赖）。`query` / `trackOn` / `phaseFilter` 变化会让 `$effect` 重启**并重建同一个 timer**（不是新增第二个 timer）；重启必须先 `clearTimeout` 旧 `id`，沿用现有 `alive` + cleanup 写法。**禁止新增 `setInterval`、禁止 1Hz 轮询、禁止为统计/倒计时/到期检查另起时钟**。
5. **样式与门禁（v0.2 补强）**：`ChronoRail.svelte` 禁用 `clamp()`（`probe:win` 第 153 条）；**新增高度与响应式 CSS 只能用 `calc()` + `min-height` / `max-height` 组合**，不得用 `clamp()` 实现「按实测微调」；轨区与卡片色沿用 §7B.1 逐字值，页头/按钮/提示走 `shell.css` 的 `v-*` 类与语义令牌；颜色不单独承载状态，一律配 `BADGE` 文字角标。
6. **单份前端**：仍是 `src-tauri/assets` 一份 bundle；Windows / Linux / 平板共用 `ChronoRail.svelte`，**断点三套并存、均不改动**：JS 堆叠判定 `stacked = viewW < 820`（`ChronoRail.svelte:39`）、CSS 固定 490px 断点 `@media (max-width: 760px)`（`:664`）、`App.svelte` 手机档 `@media (max-width: 767px)`（`:1579`）；1120/1280 不横向溢出；堆叠态高度口径见 §4.2 / §8。P1b 高度实测前真机矩阵须按「820 以下 JS 堆叠 / 760 以下 CSS 固定 490」两档分别记录（复评 R1）。
7. **默认行为不变**：`voice.announcements.enabled=false` 时不新增发声；主页不新增自动播放、不新增开机自启、不新增轮询宿主命令；与 0.6.82 / 0.6.83 播报与故障监测链路无冲突。
8. **共享队列语义**：意图上限 20、插队首、`IntentRow` 结构与 localStorage key `fluxhub.intent.queue` 不变；内容场「加入队列」仍写同一份；§5.5 的到期/忽略状态**只在会话内内存态**，不写回 store。

---

## 4. 信息架构

### 4.1 导航

```
NAV
├─ 主页   → 时间轴（hint「主页 · 今日内容安排」，icon timeline）
├─ 观看   → 播放列表 / 内容场
├─ 管理   → 插件市场 / 节目单 / 源管理 / 双语字幕 / 阅读器
└─ 系统   → 状态记忆 / 主题 / 设置 / 调试壳
```

- `view` 初值仍是 `'chrono'`，`go('chrono')` 与顶栏 `.brand` 保持「回到主页」语义，只把分组与文案改掉，不改 `ViewId` 联合类型。
- `PHONE_TABS` 首项仍是时间轴；`META.chrono.ops` 改为真实键位（见 §5.7）。
- 平板右栏 `META.chrono.about` 改成主页职责描述；桌面浮层沿用同一份文案。

### 4.2 页内分区（自上而下）

| 区 | 内容 | 高度口径 |
| --- | --- | --- |
| A 页头 | `主页 · HOME` eyebrow、标题「时间轴」、日期 + 正在播/可预约统计、说明按钮 | 现有 `.vhead` |
| B 快捷入口 | 4–6 个模块入口卡，带真实计数/状态 | 新增，桌面约 56–64px；堆叠态折行或横向滚动 |
| C 筛选条 | 搜索框 + 四轨开关 + 阶段 chip + 清除/计数 | 新增，桌面约 36–40px；堆叠态折行 |
| D 工具栏 | 前 4h / 回到现在 / 后 4h / 加入意图队列 / 状态条 | 现有 `.v-toolbar` |
| E 通知条 | `notice`（含筛选空态、动作回执） | 现有 `.v-banner` |
| F 轨区 + 右栏 | 四轨 + 278px 意图队列 | 桌面 `--rail-h: calc(100vh - 316px)`（**预算值**），`--rail-min: 468px`、`--rail-max: 560px`；堆叠态维持固定 490px |
| G 焦点详情 | 选中卡的时段/进度/来源/动作组 | **方案 A：接在轨区下方、图例上方的独立详情条，且可折叠**；不改 278px 右栏职责 |
| H 图例 | 每格 15min、一屏 4h、显示 N/M 张、键位提示 | 现有 `.legend`，补筛选计数与新增键位 |

**高度预算表（评审 P1-2 / P1-3 要求，实施时按实测微调）**

| 窗口 | 现有扣除项 | B+C | 轨区 | 详情条 | 图例 | 合计口径 |
| --- | --- | --- | --- | --- | --- | --- |
| 桌面 900 高 | 约 240px | 约 76px | 468–560 | 折叠 0 / 展开 ≤48 | ≤28 | `100vh - 316px` 起算，展开时用 `min-height` 兜底、不允许溢出 |
| 桌面 700 高 | 同上 | 约 76px | 468（min） | **建议默认折叠** | ≤28 | 700 − 316 = 384 < 468，靠 `min-height: 468px` 保证轨区；详情条展开时允许页面滚动，不压缩轨区 |
| 堆叠（JS <820 / CSS <760 才固定 490） | — | 折行约 110–140px | 固定 490 | 折行 ≤64 | ≤28 | 490 固定值下须实测 B/C 折行后图例仍可见，否则把详情条默认折叠；两档断点分别取证（R1） |

> **316px 定性为设计预算值，不是实现常量（D5）**：实施时按 B/C 实测值代入 `calc()`（禁用 `clamp()`），并在变更记录中记最终值；真机矩阵须含「700 高 + 820 宽」组合态。

---

## 5. 功能设计

### 5.1 主页壳层与快捷入口（对应 G1/G5）

- 页头：`v-eyebrow` 标 `主页 · HOME`；副标题显示 `今天 · 12月25日`、`正在播 N`、`可预约 M`（数据来自 §5.6 全局派生，不受筛选影响）。
- 快捷入口卡（`onNavigate?: (view: string) => void` 由 `App.svelte` 传入并对 `go(id: ViewId)` 做适配，不传时按钮无副作用、不抛错；类型与 §7 统一，见复评 R3）：

| 入口 | 目标视图 | 副文案（真实数据） | 警示态 |
| --- | --- | --- | --- |
| 播放列表 | `playlist` | `$playlistSession` 的频道计数 / 「导入 m3u / m3u8」 | 无播放列表时提示「未导入」 |
| 节目单 | `epg` | `$epgChannels.length 频道 · $epgProgrammes.length 节目` | 空数据时提示「未导入 XMLTV」 |
| 源管理 | `source` | `badgeFromConfig($sourceConfig).count` 与 `alertText(level)` | `level > 0` 时高亮 |
| 阅读器 | `reader` | 「继续上次阅读」或「暂无阅读记录」（**D6：无会话接口时固定用后者，不得伪造进度**） | — |
| 设置 | `settings` | 播报开关状态（`settingsStore`） | 关闭时中性文案，不诱导开启 |
| 调试壳 | `debug` | 仅开发态可见（沿用现有视图可见性规则） | — |

- 入口只做导航，不重复实现各模块功能；计数取自现有 store，不做宿主轮询。

### 5.2 真实数据接入与降级（对应 G2；按 P0-1 / P1-1 / D1 / D6 修订）

新增**前端适配层** `src/lib/stores/homeFeed.ts`（设计层面，不在本轮创建），把现有 store 映射成 `RailCard[]`：

**live 轨（可完整真实化）**
- 来源字段（`epgStore.ts:4-17`，**v0.1 写成 `start/end` 是错的，本稿修正**）：
  ```
  EpgChannel   { id, name }
  EpgProgramme { channel_id, title, start_ms, stop_ms, continues_prev, continues_next }
  ```
- 映射：`start_ms → start_ts`、`stop_ms → end_ts`；`title` 用 `epgChannels` 查 `channel_id → name` 后拼成 `频道名 · 节目标题`（写入 `RailCard.title`，不新增结构字段）；`progress` 恒 0（适配层只写 0，进度条由组件内 `progressPct(c)`（`ChronoRail.svelte:161`）渲染，非 `chronoModel` 导出，见复评 R4）。
- 日界：`epgDayStart` 与 `dayStartOf(t, baseDayStart)` 对齐；`start_ms` / `stop_ms` 为 epoch 毫秒，不做时区换算。
- **`continues_prev` / `continues_next` 取舍**：`continues_prev=true` 时卡片起点不做「可预约」升级，角标沿用 `phaseOf`；`continues_next=true` 时不在 `end_ts` 处生成「已播」提示边界，且该 `end_ts` **不进入唤醒 edges**（避免跨日节目制造虚假刷新）。跨日节目只按 `start_ms/stop_ms` 几何渲染一次，不拆分、不重复。
- 缺失时：逐轨回落演示卡并在该轨标签加「演示」角标。

**vod 轨**
- 来源：`playlistSession.ts` 的 `lastPlayed` / `playlistSession`（`PlaylistWorkState`）、`setLastPlayed` / `rememberPlaylist`，以及下载完成事件（复用既有 topic，不新增）。
- 映射：频道或最近播放按可用时段铺卡；`LastPlayed` 优先落「正在播」；无时段信息时给一个以 `now` 为锚的保守窗口并标 `progress=0`，不得凭空造时长。
- 缺失时：同上逐轨回落。

**reading / audio 轨（D6 定案）**
- 盘点结论：`src/lib` 全量 store 与组件中**无** `readerSession` / `audioSession` / `lastRead` / `readingProgress` 等接口；`reader` 属演示页（ReaderDemo），`audio` 仅是 `TRACK_ORDER` 里的概念轨。
- **P2 不做真实化**：两轨固定为「逐轨演示兜底 + 可见『演示』角标」，且不承诺可播放、不显示「继续阅读」类伪造进度。
- 真实化升 **P3**，须先单独评审会话数据源契约与是否新增宿主命令（见 §10）。

**降级可见（D1）**：任何一轨回落到演示数据时，在该轨标签加「演示」角标，页头显示「部分内容为演示数据」；详情条同步显示「演示」标记。`buildDemo()` 退化为「无真实数据时的兜底生成器」，不再默认铺满四轨。
**不新增宿主命令**：P1a / P1b / P2 只复用现有 `epg_*` / `playlist_*` / `download_*` / `source_*` 命令与事件；`home_feed` 跨模块聚合命令属 P3 且须另评审（§7 的「不新增命令」仅对 P1/P2 生效）。
**刷新时机**：沿用 store 自身加载与 `nextWakeMs` 边缘，不新增定时器；卡片 `RailCard` 结构保持不变。

### 5.3 搜索 / 筛选 / 空态（对应 G3；按 P0-3 补派生口径）

- 状态：`query`（标题/频道/来源，去空格小写匹配）、`trackOn: Record<Track, boolean>`（四轨开关）、`phaseFilter: '' | Phase`（全部 / 正在播 / 可预约 / 已播）。
- `cardList = cards.filter(...)` 作为**唯一筛选后集合**，按 §3-2 传给 `focusHorizontal` / `focusVertical` 及所有派生显示；几何与 `chronoModel` 不受影响。
- 轨道开关至少保留一轨开启（全关时自动恢复当前焦点所在轨，并给 `notice` 说明）。
- 阶段筛选按 `phaseOf(c, now)` 计算；由于 `now` 只在 `nextWakeMs` 唤醒时更新，且卡片 `start_ts` / `end_ts` 已在 edges 中，相位升级/过期随唤醒自然发生，**不需额外定时器**。
- 空态：轨区显示「没有匹配的卡片」+「清除筛选」按钮，图例显示 `显示 0 / M 张`；焦点移动在无候选时提示而不卡死。
- 清除筛选：恢复四轨全开、阶段「全部」、空搜索，并把焦点移回当前 15min 格；筛选变化按 §3-4 重建同一个 timer。

### 5.4 焦点详情面板与动作组（对应 G4；D2 定为方案 A）

**版式（定案）**：方案 A —— 接在轨区下方、图例上方的**独立详情条**，桌面单行、堆叠态折行，**且可折叠**（折叠态不占额外高度）；不改 278px 右栏职责，不挤占意图队列可见行数。高度账见 §4.2。

内容：`标题`、`轨道 · 时段（起–止）`、`BADGE[phase]` 文字角标、进度条（正在播时按 `progressPct`）、`来源/频道`、`演示数据` 标记、动作组。

**`activate()` 动作链三态（评审 P1-4 修订，D3 定为 `player:opened`）**

| 态 | 判定 | 行为 |
| --- | --- | --- |
| 演示 | `homeFeed` 的 `demoFallback` 标记为真 | **不发起任何命令**，`notice` 明确「演示数据未关联播放源」 |
| 成功 | 发出既有播放命令后收到 `player:opened` | 详情条 / `notice` 回报「已打开 …」 |
| 失败 | `player:error` 或超时（建议 5s，实施时沿用现有超时口径） | 回报失败原因，不宣称成功 |

- 命令经 `bridge.sendCommand` 复用现有播放命令（实施前再核一次确切命令名），回执走既有 `bridge.onNativeEvent` 的 `player:opened` / `player:error` 订阅链；**不新增命令、不新增事件 topic**。
- 动作组统一走同一条 `activate` 链路：

| 动作 | 行为 | 前置条件 |
| --- | --- | --- |
| 打开 | 按上表三态执行 | 有焦点卡 |
| 加入意图队列 | `addIntent()`（等价于 I / 长按 OK） | 任意焦点 |
| 定位到此刻 | `goNow()` + 焦点回当前格 | 任意 |
| 清除筛选 | `clearFilters()` | 筛选激活时显示 |

### 5.5 意图队列增强（对应 G7；按 P0-3 补 edges 公式）

在现有 `intentQueue.ts` 语义不破的前提下，主页侧增加**派生状态**（不改 `IntentRow`、不改 localStorage key、不改上限 20）：

| 状态 | 判定 | 表现 |
| --- | --- | --- |
| 待办 | `time_ms > now` | 常规行 + 虚线锚点 |
| 临期 | `0 < time_ms - now ≤ 15min` | 行高亮 + 图例提示；边缘 `time_ms - 15min` 入 `nextWakeMs` edges |
| 已到期 | `time_ms ≤ now` 且未处理 | 行标「已到期」，可一键「现在执行」或「忽略」；边缘 `time_ms` 入 edges；**只标记、不自动播、不自动删（D4）** |
| 已忽略 / 已执行 | 仅本次会话内的 UI 标记（内存态） | 行置灰、排到队尾；不写回 store |

- `time_ms = 0`（暂无具体时刻）不参与临期/到期判定，也不入 edges。
- 去重：同 `action` + 同 `time_ms` 的新意图先提示「已有相同安排」并可覆盖，不静默插队首。
- 「现在执行」复用 `activate()` 的同一动作链路；「忽略」只改会话内标记，不动 `intents`。
- OSD / 桌宠提醒留 P3，且须接 `announcement:visual` 既有链路、不改默认播报行为（D4）。

### 5.6 全局统计与状态条（对应 G6）

- 派生量（基于**未筛选**的 `cards`，避免筛选把「总览」变成「局部」）：`playingCount`、`futureCount`、`pastCount`、`trackOnCount`、`filterActive`、`intents.length`、源健康 `badgeFromConfig`。
- 工具栏状态条扩为：`现在 HH:MM` · `焦点 轨道 时刻` · `意图 K 条` · `正在播 N` · `可预约 M`；源健康徽标放页头或快捷入口，不挤占状态条。
- 统计随 `now` 唤醒边缘更新，不新增定时器。

### 5.7 键盘 / 遥控 / 语音 / 桌宠一致链路（对应 G8/G9；按 P0-2 / P2-1 重写）

**`ownsKey()` 修正口径（v0.2 新增，原稿「保留既有闸门」是错的）**：现有 `el.closest('.chrono') → true` 会让位于 `.chrono` 内的搜索框、快捷入口、chip、详情按钮全部被时间轴吞键。改为**先排除交互控件、再判 `.chrono`，其余一律不接管**：

```
function ownsKey(event: KeyboardEvent): boolean {
  const el = event.target as HTMLElement | null;
  if (el && el.closest('button, a, input, select, textarea, nav, [tabindex], [role="textbox"]')) return false;
  if (!el || el === document.body) return true;
  return !!el.closest('.chrono');
}
```

- `/`、`Esc` 必须在 `onKey()` 里**先于 `ownsKey()`** 处理，否则搜索框聚焦时 `/` 打不进字符、Esc 无法退出筛选。
- `nextWakeMs` 与键盘无关，不得借键盘事件刷新时钟。

| 键 | 行为 | 冲突处理 |
| --- | --- | --- |
| ← → ↑ ↓ | 四向移动焦点（候选 = `cardList`） | 交互控件聚焦时归目标控件；沿用 `focusHorizontal` / `focusVertical` |
| Enter / Space | 打开焦点卡（三态动作链） | 同上，`ownsKey()` 返回 false 时不拦 |
| I | 加入意图队列 | 长按 OK / 语音命中等价入口 |
| T | 回到现在 | |
| `/` | 聚焦搜索框并全选 | 输入框已聚焦时不抢，允许正常输入 `/` |
| Esc | 关闭说明 → 退出搜索焦点/清除搜索 → 退出筛选 | 优先级依次；先于 `ownsKey()` |
| Home / End | 视口跳到当日首段 / 末段 | 沿用 `shiftView` 夹取口径；输入态不拦 |
| PgUp / PgDn | 前/后一屏 | 同 `shiftView(∓1)` |

- 遥控 `remote:key` / 语音 `voice.intent` / 桌宠点击最终都映射到 `App` 的 `go()` 或 `ChronoRail` 的动作函数，**不新开一条平行逻辑**。
- **`META.chrono.ops` 精确替换值**（删除不存在的 `D` / `＋`）：
  ```
  [['移动焦点','← → ↑ ↓'], ['打开','Enter / Space'], ['加入意图队列','I'], ['回到现在','T']]
  ```
- 图例键位提示同步补齐；`aria-live` 用于筛选计数与 `notice`；`prefers-reduced-motion` 下禁用新增动画。

### 5.8 说明 / 帮助与响应式

- 帮助面板文案更新为主页职责：四轨查看、搜索筛选、焦点详情、快捷入口、意图队列、键位表；保留 `Esc` / 关闭按钮 / 「知道了」。
- 820px 以下：四轨 + 队列上下叠（现有 `.chrono.stacked`），快捷入口横向滚动或折行，筛选条折行，详情条折行；1120 / 1280 窗宽不横向溢出；高度按 §4.2 预算表核对。
- 卡片颜色仍只区分轨道，状态一律以 `BADGE` 文字 + 角标表达（无障碍约束，已被门禁源码扫描覆盖）。

---

## 6. 关键流程

**F1 进入主页**：启动 → `view='chrono'` → `homeFeed` 按现有 store 产出 `cards`（live/vod 真实、reading/audio 演示兜底并标记）→ `now` / `viewStart` / `focus` 初始化 → 按 §3-4 由 `cardList` + `$intents` 构造 edges 并注册**唯一** `nextWakeMs` 唤醒 → 渲染页头统计、快捷入口、筛选条、四轨、队列、详情条。

**F2 检索并打开**：输入 `/` → 搜索框聚焦 → `query` 更新 → `cardList` 派生 → 方向键在候选内移动 → 详情条显示时段/来源/进度 → Enter → 按 §5.4 三态执行（演示不发命令；真实源发既有命令并等 `player:opened`，`player:error` / 超时为失败）→ `notice` 反馈，不阻塞其它业务。

**F3 安排未来**：移动到目标时刻或选中卡 → I / 「加入意图队列」→ `pushIntent`（插队首、`markerT` 虚线）→ 队列行与图例计数更新 → `time_ms - 15min` 边缘唤醒标「临期」→ `time_ms` 边缘唤醒标「已到期」→ 用户选择「现在执行」（走 F2 动作链路）或「忽略」（仅会话内标记）；不自动播、不自动删。

**F4 跨模块跳转**：点击快捷入口 → `onNavigate(view)` → `App.go(view)` → 目标视图加载 → 顶栏 `.brand` 或导航「主页」回到 F1；筛选/焦点/队列状态按会话内保留，刷新后队列从 localStorage 恢复。

---

## 7. 接口契约（实施前冻结）

| 项 | 契约 |
| --- | --- |
| 组件 props | `ChronoRail` 新增可选 `onNavigate?: (view: string) => void`；不传时快捷入口为无副作用按钮 |
| 新增前端模块 | `src/lib/stores/homeFeed.ts`：`cards` 派生、`demoFallback` 逐轨标记、来源标签；只依赖现有 store |
| EPG 字段 | `EpgProgramme { channel_id, title, start_ms, stop_ms, continues_prev, continues_next }`、`EpgChannel { id, name }`；映射口径见 §5.2 |
| 复用 store | `epgStore`（`epgChannels` / `epgProgrammes` / `epgDayStart` / `epgError` / `epgLoading`）、`playlistSession` / `lastPlayed`、`sourceStore` / `sourceModel.badgeFromConfig`、`intentQueue`、`settingsStore` |
| 复用宿主命令 | `epg_*`、`playlist_*`、`download_*`、`source_*`、`settings_*`、`player_*` 现有集合，**P1a/P1b/P2 不新增命令**（实施前再核一次起播命令确切名） |
| 复用事件 | `player:opened` / `player:state` / `player:error`、`announcement:visual`（P0 视觉提示，仅 P3 意图提醒才用）等既有 topic，不新增 topic |
| 动作链 | `activate()` 三态见 §5.4；演示数据不发命令，成功以 `player:opened` 为准（D3） |
| 不变结构 | `RailCard` / `Focus` / `Phase` / `IntentRow` / `TRACK_*` / `BADGE` / localStorage key / `NAV` 的 `ViewId` 联合 |
| P3 例外 | 跨模块聚合的宿主 `home_feed` 命令、阅读/音频会话数据源契约，均须**单独评审**后方可引入，不适用上表「不新增命令」 |

---

## 8. 布局与视觉规格

| 项 | 规格 |
| --- | --- |
| 轨区高度 | 桌面 `calc(100vh - 316px)`（**预算值 D5**，按实测微调），min 468px / max 560px；堆叠态固定 490px 不变 |
| 高度写法 | 只用 `calc()` + `min-height` / `max-height`；**禁用 `clamp()`**（`probe:win` 153 条） |
| 右栏 | 278px 不变（堆叠态改上下叠、横向铺满） |
| 快捷入口 | 单行 4–6 枚，圆角卡、hover 抬升、警示态仅用描边+文字（不靠色相单独表意） |
| 筛选条 | 搜索框 + 四轨 chip + 阶段 chip + 「清除」+ `显示 N / M 张`；chip 选中态用 `aria-pressed` |
| 详情条 | 方案 A、可折叠；与 `.v-banner` 同族中性底，进度条用现有强调色，动作按钮用 `.v-btn sm` |
| 动效 | 沿用现有过渡；`prefers-reduced-motion: reduce` 下全部关闭 |
| 令牌 | 页头/按钮/提示走 `shell.css` 的 `v-*` / `--text-*` / `--card-*`；轨区与卡片色沿用 §7B.1 逐字值 |

---

## 9. 验收标准

| 层 | 条件 |
| --- | --- |
| 门禁 | `src-tauri/tests/chrono_gate.rs` 全通过；`FOCUS_STEP_MS`、几何常量、前端同构扫描断言不破 |
| 单测 / 静态 | `npm run check`、`node scripts/probe-windows-contract.mjs`（基线 **161/0**，第 153 条保持）、`node scripts/playlist-probe.mjs`（新增用例需上调 `scripts/probe/playlist-harness.mjs:13` 的 `MIN_CHECKS`，当前 137）、宿主 `cargo test`（GNU 单线程口径）无回归 |
| 新增静态断言 | 主页分组与 `onNavigate` 接线；`cardList` 作为 `focusHorizontal` / `focusVertical` 实参；edges 由 `cardList` + `$intents` 构造且无 `setInterval`；`ownsKey` 排除交互件先于 `.chrono`；`/`、`Esc` 先于 `ownsKey`；`META.chrono.ops` 四项真实键位；新增 CSS 无 `clamp(`；`homeFeed` 演示兜底标记与 `activate` 三态可测 |
| 真机矩阵 | 1120 / 1280 / 1440 窗宽、820 以下堆叠、700 高窗口、**700 高 + 820 宽组合态**；点击进入主页 / 搜索筛选 / 详情动作 / 快捷入口跳转 / 意图临期与到期 / 演示数据不误报成功 / **搜索框内方向键与 Enter 不被吞** / 详情条折叠展开后图例仍可见 |
| 性能 | 全组件仅一个 `setTimeout` 时钟、唤醒仍由 `nextWakeMs` 驱动；筛选/搜索不触发宿主命令；切换视图无 mpv/ffmpeg 残留 |
| 回归 | 播报默认关闭行为、桌宠事件、OSD、语音键链路不受影响 |
| 流程 | 按既有 5 gates 执行；P1a / P1b 分轮出变更说明与截图证据，保持源码 / 安装记录 / MSI 三方一致；真机沿用 Explorer 启动链避开 WebView2 注入白屏 |

---

## 10. 分期建议（评审 P2-3 拆分，不在本轮实施）

| 期 | 范围 | 依赖 |
| --- | --- | --- |
| P1a · 主页壳层 | 导航「主页」组、页头 eyebrow、快捷入口（真实计数）、`onNavigate` 接线、`META` / 图例 / 帮助文案同步，**并提前做 `ownsKey` 最小修正**（先排除交互控件、再判 `.chrono`，复评 R2） | 无新宿主命令，纯前端；改动集中在 `App.svelte` 与 `ChronoRail.svelte` 的页头/入口区。入口按钮位于 `.chrono` 内，闸门修正必须与按钮同轮交付 |
| P1b · 交互增强 | 搜索 / 轨道 / 阶段筛选、焦点详情条（方案 A、可折叠）、统计条、新增键位表与 `/`、`Esc` 顺序、唤醒 edges 改造、新增静态断言 | 依赖 P1a；仍不新增命令；补 R1 两档断点矩阵与 §4.2 高度实测；`activate` 三态仍留 P2 |
| P2 · 真实数据与意图闭环 | `homeFeed.ts` **live/vod 两轨**映射 + reading/audio 演示兜底可见标记、`activate()` 接真实源按三态执行、意图临期/到期/忽略/去重 | D1 / D3 / D6 已定；不新增宿主命令 |
| P3 · 可选增强 | 阅读/音频会话数据源契约评审、跨模块聚合的宿主 `home_feed` 命令、意图到期 OSD / 桌宠提醒（接 `announcement:visual`）、语音直接检索时间轴 | 须单独评审命令与事件契约，且不得改默认播报行为；**评审稿见 [`chrono-home-p3.md`](chrono-home-p3.md)（2026-12-25 v0.2，D7–D11 已按推荐项拍板）** |

---

## 11. 评审决策（D1–D6 已全部确认，2026-12-25 用户逐条拍板）

| 决策 | 结论 | 落地口径 |
| --- | --- | --- |
| D1 | 逐轨回落 + 可见「演示」角标 | live/vod 接真实源，reading/audio 固定演示并标「演示」；页头「部分内容为演示数据」（§5.2） |
| D2 | 方案 A（轨区下方独立详情条） | 不再保留 A/B 二选一；可折叠、折叠态不占高度；补 §4.2 高度预算表（§5.4） |
| D3 | `player:opened` 为准 | 不得仅凭 `player:state` 首帧宣称成功；`player:error` / 超时进失败态；演示数据永不发命令（§5.4 / §7） |
| D4 | 只标记、不自动播、不自动删 | OSD / 桌宠提醒留 P3 接 `announcement:visual`，不改 `voice.announcements.enabled=false`（§5.5） |
| D5 | 316px 为设计预算值 | 按 B/C 实测微调、补堆叠态 490px 与 700 高矩阵、CSS 禁用 `clamp()`（§4.2 / §8） |
| D6 | 采纳评审建议（无现成接口） | P2 收窄到 live/vod，reading/audio 逐轨演示兜底 + 可见标记；真实化升 P3 且先评审数据源契约（§5.2 / §10） |

**仅剩真机实测项**（不再属开放式决策）：700 高窗口下详情条展开是否挤压图例、堆叠态 B/C 折行后的 490px 高度账、316px 的最终实测值、起播命令确切名与超时阈值。

---

## 12. 实施清单与门禁（按评审 §9 顺序，供复评后执行）

| 序 | 动作 | 对应评审问题 |
| --- | --- | --- |
| 1 | 改 EPG 字段名、`channel_id` 查表、`continues_prev/next` 取舍 | P0-1 |
| 2 | 重写 `ownsKey` + `/`、`Esc` 顺序 + 键位冲突矩阵 + 断言 | P0-2 |
| 3 | 补 `cardList` → edges 构造式、`$effect` 依赖清单、双时钟禁令 | P0-3 |
| 4 | P2 收窄到 live/vod，reading/audio 升 P3（D6 已定） | P1-1 |
| 5 | 补桌面 / 堆叠高度预算表与 700 高窗口口径（D5 已定） | P1-2 |
| 6 | 详情条定方案 A 且可折叠、补高度账（D2 已定） | P1-3 |
| 7 | 补 `activate` 三态与动作链时序（D3 已定） | P1-4 |
| 8 | 硬约束 5 补禁用 `clamp()` 的 CSS 写法 | P1-5 |
| 9 | 修 `META.chrono.ops`、§9 断言清单、拆 P1a/P1b、补排程口径 | P2-1~4 |
| 10 | §11 改为「评审决策 D1–D6」、标题升 v0.2、更新变更记录 | 评审 §6 |

**实施前门禁**：`chrono_gate.rs` 全过；`probe:win` 161/0 不回退并新增 §9 所列断言；`npm run check` 与宿主 `cargo test` 按 5 gates 执行；新增 `probe:playlist` 用例才需上调 `MIN_CHECKS`。**复评通过前不授权任何源码改动。**

---

## 13. 变更记录

| 日期 | 版本 | 内容 |
| --- | --- | --- |
| 2026-12-25 | v0.1 | 首版评审稿：定位、现状差距、硬约束、信息架构、8 组功能设计、流程、接口、视觉、验收、分期、风险。**仅设计，未实施。** |
| 2026-12-25 | v0.2 | 按 `chrono-home-review.md` 评审意见修订：修 3 个 P0（EPG 字段 / `ownsKey` 闸门 / 唤醒 edges）、5 个 P1（数据源盘点 / 高度预算 / 详情条 / 动作链 / `clamp` 约束）、4 个 P2（键位文案 / 断言清单 / 分期拆分 / 排程口径）；D1–D6 六条决策全部写入 §11；新增 §12 实施清单。**仍仅设计，未实施、未改源码。** |
| 2026-12-25 | v0.2 复评后口径微调 | 据 `chrono-home-recheck.md`：§3-6 / §4.2 精确化 JS 820 / CSS 760 / App 767 三套断点（R1）；§5.1 与 §7 统一 `onNavigate` 为 `(view: string) => void`（R3）；§10 把 `ownsKey` 最小修正提前到 P1a、P1b 保留键位表与断言（R2）；§5.2 `progressPct` 归属、§9 `MIN_CHECKS` 落点按 R4/R5 理解。**复评通过，授权 P1a；本行仍仅改文档口径。** |
| 2026-12-25 | v0.3 | 主页重新设计为「单屏工作台」（0.6.92，见 `docs/change-note-2026-12-25-0.6.92.md`）：直播轨改单频道视图 + 频道下拉（记忆 localStorage，无节目频道留空提示不回落演示）；页头/控制条各一行，快捷入口与说明收进页头浮层；轨道名即显隐开关；焦点详情并入 278px 右栏（可折叠）与意图队列上下共处；到期意图只留红线 + 角标；卡片 min-width 3px 按几何宽度绘制；`main.flush` 满幅单屏；几何契约 `chronoModel.ts` 零改动。**已发布 0.6.92、安装版真机 24/24。** |
| 2026-12-25 | v0.4 | **减线（0.6.95，见 `docs/change-note-2026-12-25-0.6.95.md`）**：只改 `ChronoRail.svelte` 模板/样式与探针——删整点格线、半小时短刻度、轴底分隔线；轨道长竖线只留「现在」蓝线（意图虚线仅加入后出现）；删卡片左侧色条与全周描边（已播实线/可预约虚线/正在播 accent 边），改三档纯底色（已播 `surface-1`+弱字、可预约 `surface-1`、正在播 `surface-2`+accent 角标+进度只留已播段）；焦点只画单圈 2px accent outline（offset 1px）；焦点落空格改 `--accent-soft` 圆角块；删标签列右竖线与右栏左竖线；`chronoModel.ts` 几何契约与全部交互/键位零改动；`probe:win` **208/0**。**已发布 0.6.95、安装版真机核对通过。** |
