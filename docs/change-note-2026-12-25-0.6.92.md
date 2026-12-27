# 变更说明 · 0.6.92 时间轴主页重新设计（单屏工作台）

> 日期：2026-12-25　｜　**已升版 0.6.92、已用户级覆盖安装、安装版真机验收 24/24 通过**（同日同版本重建两次：先修「无节目频道」空轨，再去卡片最小宽度重叠）
> 触发：用户「时间轴界面重新设计。太乱」
> 设计依据：`design/windows/chrono-home.md`（§3 信息架构 / §5.1–5.7 / §10 视觉与高度预算）；硬约束不变：几何契约 `chronoModel.ts` 零改动、单时钟、`cardList` 唯一候选集、`ownsKey` 顺序、activate 三态、意图只标记、不新增宿主命令 / topic、CSS 禁 `clamp()`、不写裸 hex。

---

## 1. 乱在哪（用 0.6.91 安装版截图定位）

对照 `docs/ui-audit-0.6.41/verify-0.6.92/before.png`：

1. **首因：71 个 EPG 频道的节目在同一时刻全部叠画在直播单轨**——一排被截断成「SE - Nati…」的卡片互相覆盖，看不出哪个是哪个频道。
2. **纵向七行**：页头 3 行 + 快捷入口一排 5 张卡 + 筛选条 + 工具栏 + 常驻 notice 横幅 + 轨区 + 图例，在真机 1120×700 视口里阅读 / 音频两轨被挤到折叠线以下，需要滚动。
3. **意图队列「已到期」整块铺红**，视觉噪声压过内容；卡片标题拼「频道名 · 节目名」双双被截断；4 枚轨道 chip 与控制条重复。

## 2. 新布局：单屏工作台

```
┌ 页头一行  ：主页 · HOME｜时间轴｜今日统计｜示例提示｜行内 notice        快捷入口▾ 说明 ┐
├ 控制条一行：‹ ●现在 › ｜ 直播频道[下拉] ｜ 搜索(/ ) ｜ 全部/正在播/可预约/已播 ｜清除 ｜＋加入意图 ┤
├ 轨区（四轨，左 90 轨道名 = 显隐开关）               ┃ 右栏 278px                      ┤
│  ● 直播  FR - Africa 24                            ┃ 焦点卡（可折叠成单行摘要）       │
│  ● 点播  VOD 演示                                   ┃  打开 / 加入意图 / 回到现在      │
│  ● 阅读  DEMO 演示                                  ┃ 意图队列（条数 / 临期 / 到期）   │
│  ● 音频  DEMO 演示                                  ┃  现在执行 / 忽略 / ×             │
└ 图例一行  ：每格 15 分钟 · 一屏 4 小时｜显示 x / y 张｜到期只标记｜键位提示              ┘
```

- **直播轨单频道**：一次只画所选频道；卡片标题只留节目名，频道名交给轨标签副标题与控制条下拉；**选择记在本机** `localStorage['fluxhub.chrono.live-channel']`，默认优先「正在播且播放列表能播」的频道 → 正在播的频道 → 第一个。
- **轨名即显隐开关**：去掉四枚 chip，直接点左轨名（`aria-pressed`，隐藏后轨内写「轨道已隐藏」并进页头 notice）；至少保留一轨的约束仍生效。
- **快捷入口收进页头弹层**：5 个入口（播放列表 / 节目单 / 源管理 / 阅读器 / 设置）只在点「快捷入口▾」时以浮层出现，Esc 或点遮罩关闭；「说明」同样改为浮层，超过视口高度内部滚动。
- **焦点详情并入右栏**：与意图队列上下共用 278px 右栏，详情可折叠成单行摘要；右栏内滚动，不再挤压轨道。
- **到期降噪**：`intent-row.due` 改为左侧 2px 红线 + 文字角标，不再整块红底。
- **卡片最小宽度 24px → 3px**：真实 EPG 里 5 分钟短节目（如 Discovery Kids 的《Peppa Pig》）按几何宽度只有 ~12px，旧 min-width 会把相邻卡片挤叠在一起；改为按真实时段宽度绘制，窄卡只保留色条与焦点描边，不再互相覆盖。

## 3. 源码改动

### `src/lib/stores/homeFeed.ts`

- 新增 `homeLiveChannel`（writable，初值读 localStorage）、`setHomeLiveChannel(id)`（空串清除记忆）、`pickLiveChannel(channels, programmes, items, want)`。
- `HomeFeed` 增 `liveChannelId` / `liveChannelName`；`liveCards()` 只映射 `channel_id === channelId` 的节目，卡片 `title` 直接用节目名；`sources[id].title` 仍写 `频道名 · 节目名`（供起播标题）、筛选用 `cardLabel` 仍带频道名。
- `homeFeed` 的 `derived` 输入追加 `homeLiveChannel`；`labels.live` = 当前频道名。
- `demoFallback.live = live.cards.length === 0 && $channels.length === 0`：**只有完全没有 EPG 频道表时才回落演示**；有频道表但所选频道本时段无节目 → 留空并提示（见下）。

### `src/lib/components/ChronoRail.svelte`

- script：引入 `setHomeLiveChannel`；`quickOpen` / `toggleQuick` / `toggleHelp`（两个浮层互斥）；`onLiveChannel` 切换频道并写 `notice = 直播频道 → …`；`cardList` 搜索纳入 `$homeFeed.liveChannelName`；卡片点击只设焦点不写 notice（`moveFocus` / `onLaneClick` 同样去掉「焦点 → …」噪声，`onLaneClick` 对隐藏轨直接返回）；`Escape` 顺序补 `quickOpen` 分支。
- `cards`：`if (track === 'live' && $epgChannels.length > 0) return []`，不让无节目频道退回演示（否则会误标「演示」且下拉被条件隐藏、用户无法切回——真机验收发现）。
- 模板按 §2 重写：`.chrono-head`（`ch-id` / `ch-stats` / `demo-hint` / `ch-notice` / `ch-actions` / `quick-panel` / 帮助面板保留 `chrono-help` 文案与键位表）；`.chrono-filters`（`nav-group` / `ch-field`+`ch-select` / `filter-search` / `filter-phases` 的 `seg` / `clear-f` / `add-intent`），删除旧 `.v-toolbar`、`.chrono-status`、`.v-banner.notice`；轨标签改 `<button class="lbl">` + `.sub`，直播轨空态提示「该频道本时段暂无节目」；右栏 `<aside class="side">` 内 `.detail-bar`（`collapsed`）/ `.intent-head` / `.intent-list` / `.intent-foot`；图例压缩为一行。
- 样式全部重写为令牌化（`--card-bg/--card-border/--chip-bg/--row-hover/--accent-soft/--err-fg/--err-soft/--warn-fg/--warn-soft/--fs-*` 等），关键高度：`.chrono { height:100%; min-height:552px }`、`.rail-wrap { min-height:468px; max-height:480px }`、`.rail { grid-template-columns: minmax(420px,1fr) var(--queue-w)`、`.side { height:100% }`；保留 `.chrono.stacked`（<820px 上下叠）与 `@media (max-width:760px)`；无 `clamp()`。

### `src/App.svelte`

- `<main class:flush={view === 'chrono'}>` + `main.flush { padding: 0; }`：时间轴主页满幅，`.chrono` 以 flex 吃满 main 高度。

### `scripts/probe-windows-contract.mjs`

- `homeFeed` 输入列表断言加 `homeLiveChannel`；轨道 `aria-pressed` 断言跟随轨名按钮（`trackOn[track]`）。
- 新增 4 条断言：单频道直播 + 频道下拉（`homeLiveChannel`/`setHomeLiveChannel`/`pickLiveChannel`/`p.channel_id !== channelId`/`aria-label="直播频道"`/`onchange={onLiveChannel}`/不再拼 `channelName · title`）、页头控制条各一行 + 入口弹层（`chrono-head`/`ch-stats`/`quick-panel`/`filter-phases`/无旧工具栏状态条横幅）、轨名显隐 + 右栏详情（`class:off`/`lane-off`/`aside.side`/`detail-bar collapsed`/`main.flush`/无 `clamp(`）、空频道留空不回落演示（`demoFallback.live = … && $channels.length === 0`、`该频道本时段暂无节目`、下拉不再依赖 `!demoFallback.live`）。
- 旧逐轨回落断言由「三元 `buildDemoTrack(track)`」改为新分支写法，其余文案/三态/意图断言原样通过。

## 4. 门禁

- `npm run check`（tsc --noEmit + vite singlefile）通过；`probe:win` **196 passed / 0 failed**；`probe:playlist` ALL PASS。
- `chrono_gate`（GNU 离线 `cargo test --offline --no-default-features --test chrono_gate`）**11 passed / 0 failed**——几何契约常量与前端同构未被破坏；本轮未改 Rust，故未重跑 `windows-shell` 其余单测。
- 无头 Edge 预览辅助验证（`*.workbuddy/tmp/timeline-redesign/hl*.py`）：1134×700 / 1440×900 / 1024×640 / 800×700 / 390×844 五档布局测量；1440×900 曾出现轨道拉高留空 → `.rail-wrap max-height:480px` 修正；帮助面板超高 → `.chrono-help-panel max-height: calc(100vh - 104px); overflow-y:auto` 修正。

## 5. 安装版 0.6.92 真机验收（24/24 PASS）

脚本 `.workbuddy/tmp/timeline-redesign/verify.py`（Explorer 启动 + WebView2 CDP 9222），结果 `docs/ui-audit-0.6.41/verify-0.6.92/timeline-redesign-result.json`，截图同目录；真机视口 **1120×700 CSS / DPR 1.25**：

| 组 | 结果 |
| --- | --- |
| A 单屏 | `main` 无纵/横向滚动（scroll 568 = client 568）；四轨 y `[165,269] / [281,385] / [397,501] / [513,595]`，图例 `[603,618]` 全在视口内；右栏 `[825,127,1103,598]` 宽 278；无旧工具栏 / 状态条 / notice 横幅 |
| B 直播单频道 | 下拉 71 项，默认 `FR - Africa 24`（正在播）只画 2 张节目卡不重叠；切 `MX - Discovery Kids` → 29 张卡（虚拟窗口内）无重叠、notice「直播频道 → MX - Discovery Kids」、localStorage 同步、截图 `after-channel.png`；切无节目的 `CCTV-1 综合` → 0 卡 + 轨内「该频道本时段暂无节目」、下拉仍在（71 项）、不标演示、图例 72/72、截图 `after-empty-channel.png`；切回恢复 29 卡 |
| C 阶段筛选 | 「正在播」→ 显示 4 / 163（4 张全为 playing），出现「清除」；清除恢复 163/163，截图 `after-filter.png` |
| D 轨名显隐 | 点「阅读」→ `aria-pressed=false`、「轨道已隐藏」、notice「阅读：已隐藏」、163→139，截图 `after-hide-track.png`；再点恢复 |
| E 搜索 | 输入「新闻」→ 0/163；焦点在输入框时按 Esc → 清空、恢复 163/163、notice「已清除搜索」 |
| F 快捷入口 | 弹层 5 项（播放列表 / 节目单 71 频道·354 节目 / 源管理 / 阅读器 / 设置），rect `[674,94,1104,283]` 在视口内，截图 `after-quick.png`；Esc 关闭 |
| G 说明 | 面板 rect `[694,94,1094,690]`，内容 764 / 可视 594 内部滚动，截图 `after-help.png` |
| H 详情折叠 | `.detail-bar.collapsed` + 摘要「Topo Gigio」，截图 `after-collapsed.png`；再点恢复标题与时段 |
| I 键盘 | → 键焦点 12:25–12:37 → 12:37–12:49，详情同步 |
| J 意图 | 「＋ 加入意图」2 → 3 条队首插入、notice「已加入意图队列：12:45 Topo Gigio（直播）」；点该行 × 恢复原 2 条 |
| K 重启记忆 | `taskkill fluxhub` 后经 Explorer 重启：localStorage 仍 `DiscoveryKids.mx`、下拉回显 `MX - Discovery Kids`、29 卡不重叠、无滚动，截图 `after-restart.png` |
| L 收尾 | 清 `fluxhub.chrono.live-channel` 并重载 → 回到默认 `FR - Africa 24` |

真机验收期间发现并修复的两处（均已合入最终安装包）：① 选到本时段无 EPG 的频道会回落演示且下拉被隐藏，用户无法切回 → 有频道表时直播轨不回落演示 + 下拉只依赖频道表 + 空轨提示；② `.card min-width:24px` 使短节目卡片互相挤叠（6 处）→ 改 `3px`，改为按几何宽度绘制后重叠为 0。

## 6. 产物与收尾

- MSI `FluxHub_0.6.92_x64_en-US.msi` 101.74 MiB SHA-256 `96D6FA0EDF8666CEEFD0DD2330984CDD88EC065A6F7801FCD81F271B5F0C5F7B`；安装 `fluxhub.exe` 0.6.92 SHA-256 `1D90B7102A62FC92E0E7432171CF2619D070E61C4B124FB3401250A45DCCDE0F`；`fluxhub-pet.exe` SHA-256 `77F1CFBD309B2E757D9648D62391FB7D5AC9AC3023D38D2EBB9D08CF69685614`；`user-install.ps1` 8 项检查全部 PASS、HKCU 卸载项 0.6.92。
- 收尾：清 User 级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` / `FLUXHUB_FFMPEG`，重启 Explorer 后经 Explorer 正常启动（`fluxhub` PID 19508 / `fluxhub-pet` PID 19904），`boot.log` 启动段 `setup ready` + `[pet] spawned`、ERROR 0，9222 已关闭；测试写入的 `fluxhub.chrono.live-channel` 已清除、意图队列恢复验收前 2 条。

## 7. 说明 / 未做

- 直播频道列表来自本机 EPG 频道表（`epg_channels` 按 id 排序）；无节目频道只给空轨提示，不做「无节目频道隐藏 / 置灰」。
- 意图队列里 **临期 / 到期** 的排序与阈值逻辑未改；只改了到期行的视觉（红线 + 角标）。
- 语音检索 R5 的绑定 `$chronoSearchRequest → query → cardList` 链路未改（仍写主页 query、复用同一 `cardList` 计命中、OSD 不变），本轮未重跑整套 R5 注入脚本（该脚本依赖旧版全量 426 张卡与虚拟麦克风夹具）。
- 其余快捷键（Home/End/PgUp/PgDn）与堆叠态行为照旧；`design/windows/chrono-home.md` 记 v0.3 重新设计一行。
