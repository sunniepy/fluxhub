# FluxHub · 时间轴主页 P1a（主页壳层）变更说明

> 日期：2026-12-25　｜　**已升版 0.6.84、用户级覆盖安装、真机验收 21/21 通过**（报告 `docs/p1a-verify-2026-12-25.md`、清单 `docs/p1a-verify-shotlist-2026-12-25.md`）
> 依据：`design/windows/chrono-home.md` v0.2 §10、`design/windows/chrono-home-recheck.md`（复评通过 → 授权 P1a）
> 范围：仅 P1a 主页壳层；P1b（筛选 / 详情条 / 键位表 / edges 改造）、P2（`homeFeed` / 三态动作链）、P3 均未实施

---

## 1. 复评与授权

v0.2 修订稿按评审 §9 的 10 条清单复评：**10/10 完成**，8 条硬约束 **8/8 成立**，D1–D6 全部落稿，`probe:win` 基线 161/0。结论「复评通过，授权 P1a」。复评另查出 5 条口径问题（R1–R5）与 1 条实施顺序冲突（R2）：P1a 会在 `.chrono` 容器内新增快捷入口按钮，而 `ownsKey` 修正原排在 P1b，照原分期会在 P1a 交付即吞掉入口按钮的 Enter / 空格 / 方向键；因此**把「先排除交互控件、再判 `.chrono`」的最小修正提前到 P1a**，P1b 保留 `/`、`Esc` 顺序、新增键位表与断言。设计稿已按复评微调断点口径（JS 820 / CSS 760 / App 767 三套并存）、`onNavigate` 类型统一与分期表，并追加变更记录。

## 2. 改动清单

| 文件 | 改动 |
| --- | --- |
| `src/App.svelte` | `NAV[0]` 从「观看」组改为独立**「主页」组**、hint 改「主页 · 今日内容安排」；`META.chrono.about` 改主页职责描述，`ops` 由误导性的三项（`＋` / `D` 键位不存在）换成四项真实键位（移动焦点 / 打开 / 加入意图队列 / 回到现在）；新增 `goFromRail(view: string)` 把字符串收敛回 `ViewId`；`<ChronoRail />` 接 `onNavigate={goFromRail}` |
| `src/lib/components/ChronoRail.svelte` | 新增可选 props `onNavigate?: (view: string) => void`；新增 `homeEntries` 派生（5 个快捷入口，副文案取自 `playlistSession` / `lastPlayed` / `epgChannels`+`epgProgrammes` / `badgeFromConfig`+`alertText` / `settings.voice.announcements.enabled`，警示态只用描边+文字）；页头加 `v-eyebrow`「主页 · HOME」与 `{todayLabel} · 正在播 N · 可预约 M`（基于**未筛选** `cards` 的 `phaseOf` 派生，不加时钟）；`ownsKey()` 改为先排除交互控件再判 `.chrono`（复评 R2）；帮助面板与图例键位文案同步；新增 `.home-entries` CSS（语义令牌、`calc()`/min-max 写法、760px 横向滚动、`prefers-reduced-motion`） |
| `scripts/probe-windows-contract.mjs` | 新增 `chronoRail` 读取与 4 条 P1a 断言：主页分组与 `onNavigate` 接线、`ownsKey` 排除交互件先于 `.chrono`、`META.chrono.ops` 四项真实键位、快捷入口只派生现有 store + eyebrow + 无 `clamp(` |
| `src-tauri/assets/index.html` | `npm run check` 的 `vite build` 重建产物（642.45 kB / gzip 202.29 kB），随源码同步 |

**未改动**：`chronoModel.ts` 几何常量、`chrono.rs` / `chrono_gate.rs`、`intentQueue.ts`、`$effect` 时钟结构、播报与故障监测链路、任何宿主命令或事件 topic。快捷入口只做导航（`onNavigate?.()`），不传时无副作用、不抛错；不新增 `setInterval`、不新增轮询、不改默认播报行为。

## 3. 门禁结果

| 门禁 | 结果 |
| --- | --- |
| `npm run check`（`tsc --noEmit` + `vite build`） | **通过**，无警告；193 modules、bundle 642.45 kB |
| `npm run probe:win` | **165 passed / 0 failed**（基线 161/0 + 4 条 P1a 断言；第 153 条禁用 `clamp()` 保持） |
| `cargo test --no-default-features --test chrono_gate -- --test-threads=1`（GNU 单线程） | **11 passed / 0 failed**，含 `frontend_mirrors_contract_constants_and_badges` |
| 构建产物 | `src-tauri/assets/index.html` 已重建（07:14） |

> 口径说明：直接 `cargo test --test chrono_gate`（默认 `platform-linux` feature）在 Windows GNU 下会因 `src/shell/s2d/ffi.rs:130` 的 `libc`（仅 `cfg(unix)` 依赖）报编译失败，这是 `.delivery-progress.md`「下一步」第 3 条已记录的既有问题，非本轮回归；按 Windows 壳子集用 `--no-default-features` 即全绿。

## 4. 下一步（不在本轮授权内）

1. **P1a 验收轮（2026-12-25 07:33 已完成）**：升版 0.6.84 打包 + 用户级覆盖安装（5 gates 全 PASS、三方哈希一致），Explorer 启动链真机验收 **21/21**；18 张截图 + `boot-p1a.txt` + `p1a-cdp-state.json` 落在 `docs/ui-audit-0.6.41/verify-p1a/`，含快捷入口真实计数（节目单 71 频道 · 354 节目）、入口按钮真实 Enter 不被吞、两档断点与 700 高组合态。环境已收尾（诊断变量清除、正常重启、9222 关闭、意图队列还原）。详见 `docs/p1a-verify-2026-12-25.md`。
2. **P1b**：搜索 / 轨道 / 阶段筛选、方案 A 可折叠详情条、统计条、新增键位表与 `/`、`Esc` 顺序、唤醒 edges 由 `cardList` + `$intents` 构造；补 R1 两档断点矩阵与 §4.2 高度实测（316px 最终值、堆叠 490px 高度账）。
3. **P2 / P3**：`homeFeed.ts` 仅 live/vod 真实化 + reading/audio 演示兜底角标、`activate()` 三态（成功以 `player:opened` 为准）；阅读/音频会话数据源契约与 `home_feed` 命令仍须单独评审。
