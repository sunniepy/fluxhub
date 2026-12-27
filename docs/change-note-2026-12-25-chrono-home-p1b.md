# 变更说明 · 时间轴主页 P1b 全量（筛选 + 详情条 + 统计条 + 全键位）

> 日期：2026-12-25　｜　**0.6.86 已发布并用户级覆盖安装，真机验收 30/30 通过**（详见 §6）
> 依据：`design/windows/chrono-home.md` v0.2 §3-2 / §3-4 / §5.3 / §5.4 / §8 / §9 / §10；`design/windows/chrono-home-recheck.md`；用户 D2（方案 A）、D6 决策
> 上游：`docs/change-note-2026-12-25-chrono-home-p1a.md`（P1a 已升版 0.6.84 真机验收 21/21）

---

## 1. 本轮范围

按用户「P1b 先做筛选和详情条」→「P1b 后半也做完，一起验收」：完成 **§5.3 搜索 / 筛选 / 空态**、**§5.4 焦点详情条（D2 方案 A）**、**§5.6 全局统计条**、**§5.7 全键位表与冲突矩阵**，并为满足硬约束 §3-2 / §3-4 连带改了 `cardList` 唯一候选集合与唤醒 edges。P2（`homeFeed.ts`、`activate()` 三态成功/失败）**不在本轮**。

## 2. 源码改动

### `src/lib/components/ChronoRail.svelte`（746 → 938 行）

**筛选（§5.3）**
- 新增 `query` / `trackOn: Record<Track, boolean>` / `phaseFilter: '' | Phase>` / `PHASE_FILTERS`，以及**唯一筛选后集合** `cardList`：按轨道开关、阶段（`phaseOf(c, now)`）、标题小写去空格匹配过滤。搜索只匹配标题——`RailCard` 当前无「频道 / 来源」字段，来源标签属 P2 的 `homeFeed`（D6）。
- `filterActive` 派生；`toggleTrack()` 保证至少一轨开启（全关时恢复焦点所在轨并给 notice）；`clearFilters()` 恢复四轨全开 / 阶段全部 / 空搜索并把焦点移回当前 15min 格，视口锚点不跳。
- 页内新增 `.chrono-filters` 筛选条：搜索框（`bind:value` + `bind:this`）、四轨 chip 与四阶段 chip 均用 `aria-pressed`、条件显示的「清除筛选」、`显示 N / M 张`。
- 空态：`.rail-empty` 叠在轨区上，**不卸载 `.rail`**——`.tracks` 的 `bind:clientWidth` 是几何来源，卸载会让 `trackW` 归零。图例补 `显示 N / M 张` 与 `/ 搜索 · Esc 清除`。
- `moveFocus()` 在无候选时给「没有匹配的卡片，试试清除筛选」提示，不卡死。

**详情条（§5.4 / D2 方案 A）**
- 轨区下方、图例上方独立 `.detail-bar`，可折叠；`detailOpen` 在矮窗口（`innerHeight < 760`）默认折叠，折叠态只留一行开关 + `d-mini` 摘要，不占内容高度。
- 展开态：标题、`轨道 · 起–止`、`BADGE[phase]` 文字角标、`演示数据` 标记、正在播时的进度条（`progressPct` + `aria-valuenow`）；动作组「打开 / 加入意图队列 / 定位到此刻 / 清除筛选」统一走 `activate()` / `addIntent()` / `goNow()` / `clearFilters()`。
- 演示态仍**不发起命令、不伪造播放成功**（`activate()` 只回报「演示数据未关联播放源」）；三态成功/失败（`player:opened` / `player:error` / 超时）属 P2，起播命令名与超时阈值仍留实施时核。

**连带硬约束改造（§3-2 / §3-4 / P0-3）**
- `visibleCards` / `focusCard` / `focusTarget()` / `moveFocus()` 的 `focusHorizontal` 与 `focusVertical` 全部改传 `cardList`——`focusVertical` 的 `nextNonemptyTrack` 依赖传入集合跳过被关闭的轨。
- `$effect` 时钟仍**全组件仅一个 `setTimeout`**：edges 改由 `cardList.flatMap(c => [start_ts, end_ts])` ∪ `$intents` 的 `time_ms − 15min` / `time_ms`（`time_ms > 0`）；显式依赖 `cardList` / `$intents` / `ppm`，变化时重启并重建同一个 timer（cleanup 先 `clearTimeout`）。无 `setInterval`、无第二个时钟。

**键位（§5.7 的 `/`、`Esc` 部分）**
- `onKey()` 中 `/`、`Esc` **先于 `ownsKey()`**：`/` 聚焦并全选搜索框（输入态不抢，允许正常输入 `/`）；Esc 优先级为关闭说明 → 搜索焦点下清搜索/失焦 → 清除筛选 → 放行壳体。其余键位表留 P1b 后半。
- 帮助面板补「筛选卡片」「焦点详情」条目；CSS 全走 `calc()` / min-max，未引入 `clamp()`。

**统计条（§5.6，后半）**
- 新增 `pastCount` / `trackOnCount` 派生（与已有 `playingCount` / `futureCount` / `filterActive` 同源，全部基于**未筛选** `cards`）。
- `.chrono-status` 扩为五项「现在 / 焦点 / 意图 K / 正在播 N / 可预约 M」；筛选激活时追加「筛选中 · N/4 轨 · 已播 X」，总览数字不随筛选变。源健康徽标沿用快捷入口「源管理」副文案，不挤状态条。
- 筛选计数、统计项与 `notice` 补 `aria-live="polite"`；`.st-filter` 走 `var(--accent)` 且不单独靠色相表意。

**全键位表（§5.7，后半）**
- `onKey` map 扩 `Home`→首段、`End`→末段、`PgUp/PgDn`→前后一屏；新增 `jumpViewEdge()`，夹取口径与 `shiftView` 完全一致（上界当日 24:00、允许跨零点视口、焦点平移同样 delta）。PgUp/PgDn 直接复用 `shiftView(-1/+1)`，不新开平行逻辑。
- 冲突矩阵：`/`、`Esc` 先于 `ownsKey`；交互控件（含搜索框）聚焦时由 `ownsKey` 排除，Home/End/PgUp/PgDn 与方向键都归目标控件。帮助面板补「翻页键位」「键位优先级」，图例键位补齐；`META.chrono.ops` 仍四项真实键位（P1a 既定口径不变）。

### `scripts/probe-windows-contract.mjs`（813 → 863 行）
新增 **7 条**静态断言（§9 清单）：前半 4 条（`cardList` 唯一候选集合、edges 由 `cardList` + `$intents` 构造且单 timer、`/` 与 `Esc` 先于闸门、筛选条与可折叠详情条结构且无 `clamp()`），后半 3 条（统计条基于未筛选 `cards`、全键位 map 与 `jumpViewEdge` 夹取、帮助/图例/`META.chrono.ops` 文案同步）。

### `src-tauri/assets/index.html`
`npm run check` 重建，651.37 kB / gzip 204.68 kB（P1a 为 642.45 kB / 202.29 kB）。

## 3. 门禁

| 项 | 结果 |
| --- | --- |
| `npm run check`（`tsc --noEmit && vite build`） | 通过，无警告；bundle 652.73 kB / gzip 205.17 kB |
| `npm run probe:win` | **172 / 0**（P1a 基线 165 + 7） |
| `chrono_gate` `cargo test --no-default-features --test chrono_gate -- --test-threads=1`（GNU） | **11 / 11** |
| 组件编码 | U+FFFD=0、乱码字符=0；`clamp(` 仅出现在 2 处注释（探针已剥注释） |
| 单时钟 | `id = setTimeout(` 1 处、`setInterval` 0 处 |
| 本地无头浏览器预览自检 | 筛选条 / 详情条 / 状态条五项 / 图例键位均正常渲染，无溢出（`.tmp-verify/p1b-full-preview.png`） |

注：默认 features 直接跑 `chrono_gate` 会因既有 `libc` / `platform-linux` 问题编译失败（交付档案已记录），沿用 Windows 壳子集 `--no-default-features` 口径，非本轮回归。

## 4. 截图清单

`docs/p1b-verify-shotlist-2026-12-25.md`：**7 组 / 28 张 PNG + 2 项非视觉证据**
A 首屏基线宽度矩阵 4 张｜B 搜索与 `/` `Esc` 4 张｜C 轨道/阶段 chip 与空态 5 张｜D 详情条方案 A 5 张｜E 断点与高度账 3 张｜F 回归与 boot/CDP 状态 1 张｜G 统计条与全键位 6 张。

前置条件：装机 **0.6.84**（P1a 验收版）不含本轮改动，真机取证按既有 5 gates 升版 **0.6.85** 并用户级覆盖安装；取证沿用 Explorer 启动链 + 原生窗口 `ImageGrab` + `keybd_event` 真实按键（P1a 实测口径）。

## 5. 下一步

1. P1b 真机验收：按截图清单升版 0.6.85 后拍 A–G 组，重点验 B3/G5（不吞键）、C2（至少一轨）、C4（不卸载 `.rail`）、D4（不伪造成功）、D5/E3（700 高折叠与 316px 高度账）、G2（总览不随筛选变）、G3/G4（翻页夹取口径）。
2. P2：`homeFeed.ts`（live/vod 真实化，reading/audio 逐轨演示兜底 + 可见「演示」角标）、`activate()` 三态、意图临期/到期/忽略/去重。

## 6. 验收记录（2026-12-25）

- 打包安装：`release.ps1` 5 gates 全 PASS → 0.6.85 首建真机 24/29，发现 `detailOpen` 阈值在高 DPI 下误判（详见报告 §4），改 `window.innerHeight >= 600` + 探针断言，同口径重建默认 bump patch → **0.6.86**；`user-install.ps1` 6/6 PASS，三方一致。MSI SHA-256 `6D0CDAAA…6C601AAAF2908A27`，安装 exe `D0C44327…`。
- 真机：Explorer 启动链 + CDP 9222，`docs/p1b-verify-2026-12-25.md` **30/30 通过、28 张 PNG**，证据在 `docs/ui-audit-0.6.41/verify-p1b/`（含 `p1b-cdp-state.json`、`boot-p1b.txt`）。
- 高度账（§4.2 / D5）：CSS 683 高窗口下 `.tracks` 468（min 兜底）、展开详情条 70、图例 35、需滚动；316px 预算值不改、未用 `clamp()`。
- 收尾：诊断变量清除、9222 关闭、Explorer/FluxHub 正常重启 `setup ready`、意图队列还原原有 1 条、无 mpv/ffmpeg 残留。
