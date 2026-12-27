# 变更说明 · 时间轴主页 P2（真实数据 + 三态动作链 + 意图闭环）

> 日期：2026-12-25　｜　**已升版 0.6.87、已用户级覆盖安装、真机验收 24/24 通过**（最终版 09:28 重建；报告 `docs/p2-verify-2026-12-25.md`）
> 依据：`design/windows/chrono-home.md` v0.2 §3 / §5.2 / §5.4 / §5.5 / §7 / §9 / §10，D1 / D3 / D4 / D6 已定
> 上游：`docs/change-note-2026-12-25-chrono-home-p1b.md`（0.6.86 真机 30/30）

---

## 1. 本轮范围

按设计 §10 的 P2 期：`homeFeed.ts` 真实数据接入与逐轨降级、`activate()` 三态动作链、意图临期 / 已到期 / 忽略 / 去重。约束：**不新增宿主命令、不新增事件 topic、不改 `RailCard` / `IntentRow` 结构、不改 localStorage key、不新增第二个时钟**。

起播命令确切名与超时阈值（§11 仅剩的真机实测项之一）已核：既有 `play_open`（参数 `path / title / embedded / relay`），成功回执为既有 `player:opened`、失败为 `player:error`，超时取设计建议值 5s。

## 2. 源码改动

### 新增 `src/lib/stores/homeFeed.ts`（141 行）
- `derived` 自 `epgChannels / epgProgrammes / epgDayStart / playlistSession / lastPlayed`，导出 `byTrack`、`demoFallback`、`sources`、`labels`、`wakeExcludes`、`demoTrackNames()`；**不发任何命令、不订阅事件、不设定时器**。
- **live 轨**：`EpgProgramme.start_ms → start_ts`、`stop_ms → end_ts`，`channel_id` 经 `epgChannels` 查表后把 `频道名 · 节目标题` 写进 `RailCard.title`（不新增字段），`progress=0`；无效时段跳过。`continues_prev` 不做「可预约」升级（`phaseOf` 仍按 `now` 派生），`continues_next` 的 `end_ts` 收进 `wakeExcludes` 不进唤醒 edges；跨日节目只渲染一次。
- **可起播来源**：EPG 频道名 ↔ `playlistSession.data.items` 归一化匹配（去空白 / 括号注记 / 大小写，精确优先再互包含）；命中才有 `sources[card.id] = { url, title, label }`。`play_open` 只从这里拿 `path`，**前端不猜 URL**。
- **vod 轨**：`lastPlayed` 生成一张「最近播放」卡，15min 焦点格保守窗口以 `Date.now()` 为锚，标「最近播放 · 时段未知」，不凭空造影片时长；无 `lastPlayed` 则回落演示。
- **reading / audio（D6）**：固定逐轨演示兜底，`demoFallback=true`、副标题 `DEMO`；真实化升 P3 且须先评审数据源契约。

### `src/lib/components/ChronoRail.svelte`（980 → 1128 行；真机修复后 **1157 行**）
- `buildDemo()` 退化为 `buildDemoTrack(track)`（只兜底单轨），`cards` 改 `$derived.by`：逐轨 `feed.byTrack[track].length ? 真实卡 : 演示卡`；`cardSource()` / `cardLabel()` 供详情条、搜索与动作链读取。
- **降级可见（D1）**：页头「部分内容为演示数据」、轨标签「演示」角标、详情条来源标签（真实源 `.d-src.real`）；搜索同时匹配标题与来源标签；帮助面板补「真实与演示」条目。
- **唤醒 edges**：保留 `cardList` + `$intents` 构造式与单 `setTimeout`，末尾按 `$homeFeed.wakeExcludes` 过滤跨日节目的 `end_ts`；依赖清单不变，无 `setInterval`、无 `clamp()`。
- **activate 三态（§5.4 / D3）**：`activateState: idle|pending|ok|fail` + `activateMsg`；无 `sources` 的卡（演示兜底或未关联 URL 的真实 EPG 节目）**一条命令都不发**，只回报「未关联播放源」；有源则发既有 `play_open` 并**只等 `player:opened` 宣称成功**，`player:error` / 5s 超时 / 命令抛错进失败态。订阅走 `bridge.onNativeEvent` 既有 topic，`$effect` 只注册一次（回调不读响应式状态、不反复重订阅），用 `pending.seq` 丢弃被顶替的晚到回执。5s 超时是一次性动作超时，不是第二个唤醒时钟。
- **意图闭环（§5.5 / D4）**：`intentPhase()` 派生 `none/todo/soon/due`（`time_ms=0` 不参与、不入 edges）；`handled` 会话内标记 `done/ignored`，`intentView` 仅视图层把已处理行排到队尾，**不改 `intentQueue` 顺序 / 结构 / key / 上限 20**；到期行显示「已到期」角标与「现在执行」「忽略」按钮，图例补「N 条意图已到期 · 只标记，不自动播」；`runIntent()` 先跳焦点再 `await activate()` 复用同一动作链；`addIntent()` 同 `action` + 同 `time_ms` 去重，首次只提示、再按一次 `removeIntent` + `pushIntent` 覆盖，不静默插队首。
- CSS 新增 `.demo-hint / .demo-tag / .d-src.real / .d-state / .i-flag / .i-acts / .i-act-btn / .legend-due` 与 `.intent-row.soon/due/handled`，全部走语义令牌，未引入 `clamp()`。
- **真机验收暴露的两处缺陷（0.6.87 同版本重建修复）**：
  1. **冷启动未加载 EPG**：`epgChannels / epgProgrammes` 仅在访问节目单时由 `loadEpgDay()` 拉取，冷启动直落主页时 `homeFeed` 读到空 store → live 轨全量回落演示、快捷入口误报「未导入 XMLTV」。修复：`onMount(() => { void loadEpgDay(); })`。
  2. **重叠节目点击选错卡**：EPG 多频道同 `start_ts` 重叠，`focusTarget()` / `focusCard` 只按 `cardList` 顺序取第一条含该时刻的卡，点 `FR - Africa 24` 详情条却显示 `Sky News`。修复：新增 `pinnedCardId` 锁定点击卡 id，抽出 `pinnedOrTimeCard()` 供 `focusCard`（`$derived`）与 `focusTarget()` 共用（被筛选 / 刷新移出候选集自动退回时间焦点），清筛选 / 移动焦点 / 意图跳转 / 回到现在 / 翻页 / 点轨区 / 点卡处均维护。

### `scripts/probe-windows-contract.mjs`（874 → 926 行）
新增 4 条 P2 静态断言（homeFeed 字段口径与只读、逐轨回落与可见标记、activate 三态与单唤醒时钟、意图派生态不写回 store）+ 真机修复 2 条（`chrono home loads EPG on mount for cold-start real data`、`clicking a rail card pins its exact id against overlapping EPG programmes`）；旧断言 `cardList is the only focus/visible/detail candidate set` 改读 `pinnedOrTimeCard()` 并加 `const pinned = cardList.find((c) => c.id === pinnedCardId)`。<br>合计 **6 条 → 178 / 0**（P1b 基线 172）。

## 3. 门禁

| 项 | 结果 |
| --- | --- |
| `npm run check`（`tsc --noEmit && vite build`） | 通过（`src-tauri/assets/index.html` 694,615 B；P2 实施时为 659.95 kB / gzip 207.72 kB） |
| `npm run probe:win` | **178 / 0**（P1b 基线 172 + P2 4 条 + 真机修复 2 条） |
| `chrono_gate` `cargo test --no-default-features --test chrono_gate -- --test-threads=1`（GNU） | **11 / 11**（真机修复后复跑） |
| 编码 / 约束 | 三文件 U+FFFD=0、乱码字符=0；`clamp(` 仅注释、`setInterval` 0、`id = setTimeout(` 1 处 |
| 5 gates 打包（最终版 `-Bump none -SkipInstall`） | 全 PASS：frontend、`probe:win` 178/0、`probe:playlist` ALL PASS、MSI 95.18 MiB、stale MSI 0；`failed=0` |
| 用户级安装 | `user-install.ps1 -Msi` **8 / 8** PASS；MSI SHA-256 `32EF2BF81800953E68D3870AF06BF765DECD93E2BC29268D3C9456D5C7D2FA70`、安装 exe `625DC70C…4A104BDD7`；三方一致 0.6.87 |
| 本地无头预览自检 | `.tmp-verify/p2-preview.png`：无 EPG 数据时四轨回落演示，页头提示、轨标签「演示」、详情条「演示数据」、显示 96/96 张均正常 |

## 4. 截图清单

`docs/p2-verify-shotlist-2026-12-25.md`：**6 组 / 20 张 PNG + 2 项非视觉证据**
A 真实数据首屏 5 张｜B 动作链三态 4 张｜C 搜索筛选回归 3 张｜D 意图闭环 5 张｜E 断点与高度账 2 张｜F 回归 1 张 + CDP 状态 / boot 日志。

**已完成**：升版 **0.6.87** 并按清单逐项真机验收 **24 / 24**（4 轮同版本重建，见报告 §3）。验收要点：
- A 组：冷启动首屏 `EPG · 12/25 · 71 频道`、`显示 426 / 426 张`，三处「演示」标记一致；真实卡未导入播放列表时来源「暂无播放源」。
- B 组：演示卡不出现「已打开」且无起播日志；正常源经 `play_open` → `sessionSwitch` → `首帧` 整屏切播放页；缺失本地文件同步拒绝得 `起播命令失败：media not found`。（原 B2 的 `127.0.0.1:9` 被直播入口预解析拒绝后回退原地址仍起播，故 B2 改验 pending、B4 改用缺失文件。）
- C 组：搜 `FR - Africa 24` → `8 / 426` 且页头总览不变；搜 `播放列表` → `76 / 426`；关直播轨剩演示。
- D 组：临期 / 已到期（「只标记，不自动播」）/「现在执行」→ 已执行排队尾 /「忽略」仅会话内标记 / 三次 `I` 去重 `[2,2,2]`。
- E/F 组：740×900 与 820×700 断点无溢出、无 `clamp()`；真实按键 ← / I / T / `/` 回归正常；`boot-p2.txt` 无新命令 / 新 topic。
- 证据：`docs/ui-audit-0.6.41/verify-p2/`（20 张清单 PNG + `p2-after-restart-home.png` + `p2-cdp-state.json` + `boot-p2.txt`）；报告 `docs/p2-verify-2026-12-25.md`。
- 收尾：诊断变量清除、9222 关闭、Explorer 与 FluxHub（PID 28616）正常重启 `setup ready`、意图队列还原验收前 2 条、临时 m3u / mp4 已删、无 mpv/ffmpeg/tts 残留。

## 5. 下一步

P2 已闭环 → 按 `design/windows/chrono-home-p3.md` v0.2（D7–D11 已定案）进入 **P3a / P3b / P3c**：`play/navigate` 拆分（D7）、音频 `audio_session` 落盘（D8）、不新增 `home_feed` 聚合命令（D9）、意图到期独立 `chrono:intent_due` + 桌宠 `intent.due`（D10）、本地白名单 `x.fluxhub.chrono.search`（D11），先补 `book_progress_recent` / `audio_session_recent` 只读查询。
