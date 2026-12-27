# FluxHub · 点播（VOD）观看记录与点播源设计 v0.6 · 定稿（行业对照优化 B1–B5；D6′/D11–D14 已定）

> **状态：v0.6 定稿。** 在 v0.5 基础上按同类软件对照优化（依据 `design/windows/vod-benchmark.md`：Jellyfin / Plex / Kodi / Trakt / mpv 手册 + 本机捆绑 `mpv v0.42.0` 实测）：**D6′** 完成阈值 95%→90%、**D11** 轨道只画「可续播 / 已看完」（误触不上轨）、**D12** `plays` = 已看完次数（修 v0.2 矩阵「单次看完计数成 2」的歧义）、**D13** mpv watch-later 隔离与切集 `start` 规约、**D14** P2c 剧集「下一集」；对照后**不采纳的 5 条**（片长<300s 不记、5%/180s 续播门槛、Trakt 80%、看完移出继续观看、固定间隔上报）连同理由登记在 §10.1，避免以后重新讨论。其余正文与 v0.5 相同，**本稿仅设计、未改源码**。v0.5 状态原文：v0.5 只改 D10 路由断言的实现规格（§5.2 R1、§8 #5）：2026-12-25 晚已用「7 条桩臂 + 断言」在 `windows-shell/src/main.rs` 实跑一轮（正向绿、反向与稳健性 4 例符合预期，报告 `design/windows/vod-recheck-d10.md`），据此修掉两处缺陷（自引用锚点、字面量计数）并改正测试目标名（包只有 bin 目标 `fluxhub`）；**实测桩臂已还原，仓库仍为 0.6.92 基线、无任何 `source_vod_*` 代码**；余下正文与 v0.4 相同。v0.4 状态原文：D1–D3 经用户 2026-12-25 二轮拍板「按最稳妥的来」= **全部采纳 `design/windows/vod-recheck-d1-d3.md` 的乙案**（**D1′ / D2′ / D3′**，见 §10）；D4–D10 维持 v0.2 原样；v0.3 的 D10 断言落点修订（7 条 `source_vod_*` 路由断言落 `windows-shell/src/main.rs` 单测，不用 `probe:win`）保留。**本稿自身仅设计，不含代码改动；未升版、未构建、未安装；实施开工须另行下达。**
> 日期：2026-12-25　｜　形态：Windows 桌面壳（Tauri 2 + WebView2，与 Linux / Qt6 共用同一份 Svelte bundle）
> 基线版本：**0.6.92**（`probe:win` 196/0、`chrono_gate` 11/11、`npm run check` 通过）
> 上游依据：`docs/design-vod-source-crawl-2026-12-17.md`（点播源设计稿，未实施；其 §5「全部进共享命令表」已被本稿 §5.2 R1 取代，旧稿文首已加注）、`design/windows/chrono-home.md` v0.2（§5.2 vod 轨口径、D1–D6）、`design/windows/chrono-home-p3.md`（D7–D11 / D8 会话落盘）、`FluxHub_开发规格说明书.md` §源插件（Xtream / LibreTV / TVBox）。
>
> **v0.2 修订依据**：评审 P0-1（首写边沿改 `PlayerView` 挂载即写）、P0-2（upsert 字段 × 事件矩阵 + `plays` 幂等 + `endedAt` 复位）、P0-3（旧稿 supersede 注 + 壳侧路由静态断言）、P1-1（卡片时间窗 15min 保底 / 4h 上限）、P1-2（`close()` 500ms 上限 + `ended` 去重）、P1-3（`finished?` 入参与 eof 口径）、P1-4（音频轨断言盘点与措辞）、P1-5（vodhub 配置边界）、P2-1~P2-5；D1–D10 写入 §10。
>
> **v0.4 修订依据（D1′–D3′，专项复评乙案）**：D1′ P1 立即做 / P2 过闸再授权 / X1′ 起播入口显式声明 `watch`；D2′ K1 http key 保留 query、K2 `watch_history` P1 只存 `vod`（音频不写）、K3 P1c 补「清空记录」入口；D3′ `d-progress` aria 改「时段进度」、`finished` 窗内文案、轨道可见进度列 P3 备选。

---

## 0. 关联文件（0.6.92 基线，本次只读核对）

| 层 | 文件 | 角色与核对结论 |
| --- | --- | --- |
| 轨映射 | `src/lib/stores/homeFeed.ts`（291 行） | `HomeSource {url,title,label}`（`:27-33`）；`vodCards()`（`:170-177`，只用 `lastPlayed` 生成 1 张卡）；`AUDIO_KIND_LABEL`（`:210`）；`audioCards()`（`:217-239`，不按 kind 过滤，三种会话全画成「收听」）；`homeFeed` derived（`:241-291`），`vodCards($played, now, sources)` 在 `:263` |
| 主视图 | `src/lib/components/ChronoRail.svelte`（1244 行） | `activate()`（`:442-471`）；事件订阅 `$effect`（`:407-422`）；`progressPct()`（`:336-340`）；右栏详情（`:902-940`，按钮「打开 / 加入意图 / 回到现在」） |
| 几何契约 | `src/lib/stores/chronoModel.ts` | `TRACK_ORDER`（`:29`）；`TRACK_LABEL.vod = '点播'`（`:30-32`）；`BADGE`（`:40-42`）；`FOCUS_STEP_MS = 900_000`（`:23`）；`RailCard {id,title,track,start_ts,end_ts,progress}` |
| 播放页 | `src/lib/components/PlayerView.svelte` | `onMount` 才订阅 `bridge.onNativeEvent`（`:762-770`），分支只有 `player:state / fullscreen / bilingual / first_frame / track / eof / error`，**无 `player:opened`**；`activeUrl = urlProp ?? ctx.url`（`:763`）；`notePlayerProgress()`（`:547-552`）只写本地变量；`player:track` 清 position（`:787-803`）；切源处 `setPlayerContext({ url })`（`:406`、`:496`） |
| 播放上下文 | `src/lib/stores/playerContext.ts` | `PlayerContext {title,url,onClose,relay}`；`setPlayerContext` 浅合并（`:36-38`）；`clearPlayerContext` 复位（`:40-42`）。**无起播位置字段** |
| 壳体 | `src/App.svelte` | `player:opened` 分支（`:498-540`，`embedded !== false` 才切播放页，`setPlayerContext({title,url,relay})` 在 `:540`）；`NAV` 12 项（`:43-57`）；`WIDE_VIEWS`（`:238-244`）；`PHONE_TABS`（`:121-125`） |
| 会话落盘 | `windows-shell/src/audio_session.rs`（77 行） | `kind_of()`（`:14-28`）；`begin()`（`:32-51`）；`end()`（`:54-62`）；只有开始/结束边沿，无进度 |
| 播放命令 | `windows-shell/src/player.rs` | `play_open`（`:1414`；读 `relay/embedded/title` 在 `:1440-1448`，无 `start_ms`、无 `headers`）；内嵌 `player:opened`（`:1727-1739`）；外置 `player:opened`（`:1533-1545`）；`load_into_current`（`:1793`）切集 emit `player:track {title,url,…}`（`:1842-1850`），不 begin/end 会话 |
| 共享命令 | `src-tauri/src/shell/host_api.rs` | `SHARED_COMMANDS`（`:64-138`，含 `audio_session_recent` `:122`；**无任何 `source_*` 联网命令**）；`AUDIO_SESSION_CAP = 50`（`:3186`）；`audio_session_begin/end/close_stale/list/recent`（`:3186-3319`）；`plugin_config_get` 返回 `{pluginId, config|null, updatedAt, storage, path, problem}`（`:2003-2011`）；`dispatch_shared` 分支表（`:3695-3726`） |
| 命令门禁 | `src-tauri/tests/host_contract_gate.rs` | `SHARED_COMMANDS` 每条须同时出现在 `host_api.rs` 与 `dispatch_shared`；`windows_shell_exposes_exactly_the_tauri_commands`（`:157-172`）；`shell_sources_do_not_hardcode_a_second_command_list`（`:400-416`） |
| 静态探针 | `scripts/probe-windows-contract.mjs` | `:876` 断言 `homeFeed` derived 依赖字符串逐字等于现有 8 项（加 `watchHistory` 须同步改断言）；`:1049-1050` 断言 `homeFeed.ts` 含 `AUDIO_KIND_LABEL` 与 `'收听 · ${title}'` 字面（过滤时保留）；`:877` 断言含 `function readingCards(` 与 `function audioCards(` |
| 点播源底座 | `src-tauri/src/seam/source.rs`、`src-tauri/src/plugins/s4_sources.rs` | `SourceProvider` 六方法齐备；`XtreamSource::list`（`:338-368`）按 category 前缀分流；**`XtreamSource::search`（`:370-397`）调 `list(category:None)` → `_ => Live`（`:344-347`），只搜直播**；`LibreTvSource::search`（`:668-686`）只搜当前页 |
| 网络注入 | `windows-shell/src/net_transport.rs`、`windows-shell/src/main.rs` | `WinHttpTransport`（`net_transport.rs:1119-1220`）已 `impl SourceTransport`；`source_discover/source_refresh` 在 `main.rs:241-251` 路由（注释：「共享层没有 HTTP 客户端，网络由本壳注入」） |
| 库表 | `src-tauri/src/kernel/storage.rs` | `history/favorite` 仅 DDL（`:62-67`）无 API；`:1350/1504/1534` 断言阅读进度不写 `history`；`MIGRATIONS` 只有 `V1`（`:71`） |
| 既有稿 | `docs/design-vod-source-crawl-2026-12-17.md` | 272 行；文首已加 supersede 注（见 §5.2 R1）；源码中 `source_vod_*` / `vodhub` 均不存在 |

---

## 1. 定位与范围

「点播」是两件彼此独立、上下游关系的事，分两期落地：

| 层 | 内容 | 解决什么 | 期 |
| --- | --- | --- | --- |
| **L1 观看记录与续播** | 观看历史落盘（独立 kv 域）+ 播放页进度上报 + 时间轴 vod 轨真实化 + 从历史位置续播 | 点播轨现在只有 1 张不落盘的「最近播放」卡、无进度、无续播；关掉就找不回 | **P1** |
| **L2 点播源与片库** | `com.acme.vodhub` 配置驱动：发现 → 探活 → 入库 → 浏览 → 播放；新增「点播」页与导航 | 没有入口浏览点播源，只能从 m3u 列表逐条找 | **P2**（采纳 2026-12-17 稿并修订） |

**为什么 L1 先行**：① L1 只依赖已落盘的播放能力，命令面小（3 条共享命令 + `play_open` 1 个可选参数 + 1 个前端 store），但要动 `PlayerView` 生命周期与 5 个起播点的声明（§3.4 X1′），是一轮完整的「起播 → 记录 → 续播」闭环；② L2 播过的片必须落进 L1 才能在时间轴出现、才能续播，顺序反了要做两遍；③ L2 有两个事实性前置问题（联网命令只能落壳侧、Xtream `search` 只搜 live），评审成本更高，单独立项更稳。

**分期闸门（D1′）**：**P1 立即做**（P1a → P1b → P1c 一轮发布）；**P2 不预支授权**，过闸条件 =「P1 真机矩阵（§8，19 条）全过 + 至少一个真实 Xtream/LibreTV 源跑通探活与三类搜索（`get_series` 体量实测）」；未过闸只允许做 P2a 前置，不写页面、不动 `VodHub`。

**非目标**：
- 不启用 `history` / `favorite` 表，不做追剧订阅、更新提醒、收藏（`favorite` 继续空置）；
- 不整合离线下载（`offline_media` 仍独立）；
- 不内置任何点播源，不做通用网页爬虫；TVBox 等脚本源在 Windows 明确 `E_SOURCE_INCOMPATIBLE`（无 JS 运行时，架构事实）；
- **不改 `audio_session` 的写入结构与命令契约**（`host_api::audio_session_begin/end/close_stale/list/recent` 与 kv 条目字段一字节不动），只改前端「哪些 kind 渲染到哪条轨」的**消费口径**（§4.4）；
- 不改时间轴几何契约（`chronoModel` 常量、`BADGE`、`TRACK_H`）、不新增第二个时钟、不改 `RailCard` 结构；
- 旧 `audio_session` 中 `vod/live` 会话**不迁移**到 `watch_history`（升级后 vod 轨从新记录起算，变化写入变更说明）；
- 电影模式 / 聚合搜索仍暂缓（用户既定）；
- **不记直播、不记音频、不记外置播放**：`watch_history` P1 只存 `vod` 一种（D2′/K2），直播与未判型条目一律不写（D1′/X1′），外置 mpv 不写（D7）；
- 时段填充条只表时段（D3′）；轨道卡片的观看进度以 P3「轨道可见进度列」独立落地（2026-12-26 v0.13，复用闲置 `RailCard.progress`，卡片顶边 2px 细线，见 §4.3）。

---

## 2. 现状盘点与差距

| # | 差距 | 事实（核对位置） | 影响 | 处理（v0.4） |
| --- | --- | --- | --- | --- |
| G1 | 点播轨只有 1 张会话级卡 | `vodCards()` 只吃 `lastPlayed`（`playlistSession.ts`，不落盘）；`start=now`、`end=now+15min`、`progress=0`、`label='最近播放 · 时段未知'`（`homeFeed.ts:170-177`） | 重启后回落演示；同片反复看不合并没有多条 | §3 + §4 |
| G2 | 观看位置没有落盘 | `player:state`（10Hz）带 `position_ms/duration_ms`，`notePlayerProgress` 只更新本地变量（`PlayerView.svelte:547-552`） | 无进度、无续播 | §3.3 / §3.4 |
| G3 | 没有「续播」起播参数 | `play_open` 只读 `path/title/embedded/relay/engine`（`player.rs:1414-1448`） | 有进度也只能从头播 | §3.5 |
| G4 | 会话落盘被音频轨独占且口径混杂 | `audio_session` 记录全部 `play_open`（`kind` 三值）；`audioCards()` 把 live/audio/vod 全画成「收听」（`homeFeed.ts:210-239`） | 本地视频挂在音频轨标「收听 · …（点播）」；直播会话也在音频轨；vod 轨拿不到 | §4.4 |
| G5 | 切集不分段 | `load_into_current` 只换源 + emit `player:track`（`player.rs:1793-1852`） | 多集在会话里是一整段 | §3.4：切集前旧条 `ended`、新条另起 |
| G6 | `history` 表不可直接用 | `item_id INTEGER` 指向 `source_item`、`progress REAL` 无 duration/position、需迁移步；`storage.rs:1350` 已断言阅读进度不得写 `history` | 复用要改表 + 让既有断言含混 | §3.1 选型 B |
| G7 | 点播源没有命令入口 | `host_api.rs` 无 `source_vod_*`；`SHARED_COMMANDS` 止于 `ai_usage_*` | 六方法实现了但前端调不到 | §5 |
| G8 | 点播源搜索搜不到点播 | `XtreamSource::search` → `list(category:None)` → `get_live_streams`（`s4_sources.rs:344-347, 370-383`） | 旧稿搜索用例对 Xtream 必挂 | §5.2 R2（P2 阻断项） |
| G9 | `PlayTarget.headers` 无处传 | `play_open` 不接收 headers；mpv 参数无 `--http-header-fields`；中继 ffmpeg 亦无 | 带 UA/token 校验的源 403，被误报成源坏 | §5.2 R3 |
| G10 | 没有点播页面与导航 | `NAV` 12 项 4 组（`App.svelte:43-57`）无点播；`ViewId` 无 `vod` | 片库浏览没有落点 | §5.5 |
| G11 | 起播入口不区分直播/点播/音频 | 4 个内嵌起播点均不带类型：`ChronoRail.svelte:466`、`PlaylistImport.svelte:670`（m3u 直播/点播混在同一列表）、`DownloadPanel.svelte:208`、`channelSwitch.ts:99`（直播换台）；`PlayerView` 写入无任何「是不是点播」判定 | 不分类会把直播与本地音频写进 vod 轨，并挤满 cap 100 把真记录顶掉 | §3.4 **X1′**：`PlayerContext.watch` 由发起方显式声明，直播/未判型/音频不写 |

---

## 3. L1 数据契约：观看记录（P1）

### 3.1 存储选型：新 kv 域 `watch_history`（key = `recent`）

| 方案 | 评价 | 结论 |
| --- | --- | --- |
| A. 复用 `audio_session`（加 filter 参数与 `positionMs` 字段） | cap 50 被直播/音频共享，过滤发生在截断之后会丢历史；语义是「播放会话」不是「观看记录」；改结构会波及已验收的 D8（`probe:win:1036-1052` 逐字断言其实现） | ✗ |
| B. 新 kv 域 `watch_history` / key `recent` | 与 D8 同构（kv + JSON 数组 + cap + `with_db` + `ns_consume` 原子读写），不建表、不加迁移、`audio_session` 不动 | **✓（D2′）** |
| C. 启用 `history` 表 | 字段不匹配（G6），需迁移步 + 新存储 API，且与「阅读进度不写 history」断言口径纠缠 | ✗ |

> **D2′ 边界**：本域在 P1 **只存 `vod`**（`kind` 字段恒 `"vod"` 保留，见 §3.2/§3.3）；音频与直播会话仍只由 `audio_session` 表达，**两域不交叉写入**（K2）。写入成本实测口径：100 条 ≈ 40–60 KB/次、5s 节流 ≈ 720 次/h（30–43 MB/h 写放大），`with_db` 串行——若 P1b 实测与 EPG 批量写相遇时卡顿，把节流从 5s 放到 10s（不改存储）。

### 3.2 记录结构（JSON 数组元素，camelCase，与 `audio_session` 一致）

```jsonc
{
  "id": "w-1735000000000-3",        // 稳定 id：w-<createdAt>-<seq>
  "key": "e:/video/movie.mp4",      // 归一 key：同一媒体只有一条
  "title": "流浪地球",
  "url": "E:\\video\\movie.mp4",
  "kind": "vod",                    // P1 恒 "vod"（只存点播；字段保留以免将来扩展要迁移）
  "source": "local",                // "local" | "playlist" | "vodhub" | "unknown"
  "sourceId": null, "seriesId": null, "episodeId": null, "episodeLabel": "",
  "startedAt": 1735000000000,       // 首次观看
  "lastStartedAt": 1735003600000,   // 最近一次开始观看
  "endedAt": null,                  // 最近一次结束；null = 进行中
  "updatedAt": 1735003600000,       // 最近一次更新（排序键）
  "positionMs": 0,
  "durationMs": 0,                  // 0 = 未知（不得编造）
  "plays": 0,                        // 已看完次数（D12）：0 起算；eof / ≥90% 结束一次 +1
  "finished": false
}
```

**`key` 归一规则**（宿主单一纯函数 `watch_key(url, source, episodeId, sourceId, seriesId)` + 单测）：

| 序 | 输入 | 输出 |
| --- | --- | --- |
| 1 | `source="vodhub"` 且 `episodeId` 非空 | `vodhub::{sourceId}::{episodeId}` |
| 2 | `source="vodhub"`、有 `seriesId`、`episodeId` 空 | `vodhub::{sourceId}::{seriesId}` |
| 3 | http/https | trim → 去 `#` 片段之后 → **保留 `?` 及其后 query 原样** → scheme/host 小写、路径保留大小写（**D2′/K1**） |
| 4 | 本地路径（含 `\` / 大小写混写） | trim → 去 `?`/`#` 之后 → `\`→`/` → 全小写 |
| 5 | 同一本地文件两次归一（`E:\Video\A.mp4` 与 `e:/video/a.mp4?t=1`） | 相同 key（合并为一条） |
| 6 | 不同 `sourceId`、相同 `mediaId` | 不同 key（`sourceId` 前缀防跨源误合，沿用旧稿 §6.2） |
| 7 | `http://H/play.php?id=101` vs `http://h/play.php?id=102`（K1 单测） | **不同 key**（id 型点播 URL 不得因去 query 被误合） |
| 8 | `http://h/a.mp4#t=10` vs `http://h/a.mp4`（K1 单测） | **相同 key**（片段不入 key） |

**容量**：`WATCH_HISTORY_CAP = 100`，超出丢 `updatedAt` 最旧。

### 3.3 命令契约（新增 3 条共享命令；进 `SHARED_COMMANDS` + `dispatch_shared`，三壳自动生效）

| 命令 | 入参 | 返回 | 语义 |
| --- | --- | --- | --- |
| `watch_progress_save` | `{url, title, positionMs, durationMs?, ended?, finished?, source?, sourceId?, seriesId?, episodeId?, episodeLabel?}` | `{saved: bool, item, total}` | 按 §3.2 `key` upsert（矩阵见下）；`url` 空 → 报错 `url required`；**无 `kind` 入参**（D2′/K2）：写入条目 `kind` 恒 `"vod"`（传了 `kind` 也忽略，不因它改写记录类别） |
| `watch_history_recent` | `{limit?, kind?}` | `{ns: "watch_history", items, total}` | 只读；**先按 `kind` 过滤 → `updatedAt` 倒序 → 截断 `limit`（默认 20、钳 1..100）**；`total` = 过滤后总条数；`kind` 过滤保留给将来，P1 只有 `"vod"` 一种值（传 `audio` 返回空列表，不报错） |
| `watch_history_remove` | `{id?, all?}` | `{removed: n, total}` | `id` 删单条；`all:true` 清空；两者皆缺 → 报错 `id or all required` |

**字段 × 事件更新矩阵（`watch_progress_save` 的唯一实现口径）**

| 字段 | 新插入 | `ended:false`（进行中） | `ended:true`（结束） |
| --- | --- | --- | --- |
| `id` | `w-<now>-<seq>` | 不变 | 不变 |
| `startedAt` | `now` | 不变 | 不变 |
| `lastStartedAt` | `now` | **仅当旧 `endedAt !== null`（= 新一次观看开始）时写 `now`** | 不变 |
| `endedAt` | `null` | **强制复位为 `null`** | `max(now, lastStartedAt)` |
| `updatedAt` | `now` | `now` | `now` |
| `plays` | **`0`**（该次调用即 `ended:true` 且 `finished` 为真时 `1`） | 不变 | **仅当旧 `endedAt === null` 且本次 `finished` 为真（入参 `finished:true` 或按 90% 判定）时 `+1`**（D12：= 已看完次数；只在「进行中→结束」唯一边沿计数，重复 `ended` 不重复计、中途退出不计、重看不回落） |
| `positionMs` | 入参，钳 `0..=i32::MAX` | 同左；旧 `durationMs>0` 时钳到 `≤ durationMs` | 同左 |
| `durationMs` | 入参 `>0` 才写，否则 `0` | 入参 `>0` 覆盖；`≤0` 保留旧值 | 同左（**不猜、不编造**） |
| `finished` | `入参 === true \|\| (durationMs>0 && positionMs ≥ 90% durationMs)`（D6′） | 同左（一般 false） | 同左；eof 由前端传 `finished:true` |
| `title` / `url` | 入参（`url` 必填） | 入参非空才覆盖 | 同左 |
| `key` | 按 §3.2 计算，不可变 | 不可变 | 不可变 |
| `source` / `sourceId` / `seriesId` / `episodeId` / `episodeLabel` | 入参，缺省 `unknown` / null / `""` | 入参非空才覆盖 | 同左 |

> **D12 · `plays` 语义（借鉴 Kodi playcount / Trakt history / Jellyfin PlayCount）**：`plays` 记「看完次数」而不是「打开次数」——v0.2 矩阵「新插入 `1` + 结束 `+1`」会让一次看完记成 `2`，本版一并修正。`finished` 是**当前进度态**（重看时回落 `false`），`plays` 是**历史累计**（不回落）：二者并存即 Kodi 的「既可续播、又曾看完」双态；`plays ≥ 1` 表示看过，`resumeMs()` 仍只看 `finished`。

约束：命名空间常量 `WATCH_HISTORY_NS = "watch_history"`、`WATCH_HISTORY_KEY = "recent"`、`WATCH_HISTORY_CAP = 100` 与 `AUDIO_SESSION_CAP` 并列放在 `host_api.rs`；读写全部 `with_db` + `ns_consume`/`ns_get`；错误文本不带 URL 凭据。

### 3.4 写入方与时序：唯一写入方 `PlayerView.svelte`（内嵌播放）

> **P0-1 修正**：`player:opened` 在 `PlayerView` 挂载**之前**已由壳发出（`player.rs:1727-1739` → `App.svelte:498-540` 切页 → `PlayerView.onMount` 才订阅，`:762-770`，且其分支里没有 `opened`），所以**首次写入改为挂载即写**，不依赖 `player:opened`。

**X1′（P0，D1′）：起播入口显式声明 `watch`，直播 / 音频 / 未判型一律不写。**

`PlayerContext` 增 `watch?: 'vod' | 'none' | 'unknown'`（含义：本次播放是否应进观看记录）。发起方在 `play_open` 之前写入；**`PlayerView` 仅当 `ctx.watch === 'vod'`** 才执行下表任何一次写入（`'none'` / `'unknown'` / 缺省一律不写——**未知不猜**）。缺省不是 `vod`：漏声明的后果是「直播混进点播轨并挤满 cap 100」，远比「少记一条」严重。

| 起播点 | 位置 | `watch` 声明 | 说明 |
| --- | --- | --- | --- |
| 时间轴 vod 卡 | `ChronoRail.svelte:466` | `'vod'` | 观看记录卡（带 `startMs`） |
| 下载完成直接播 | `DownloadPanel.svelte:208` | `'vod'` | 本地视频 |
| 点播页（P2） | `VodHub.svelte` | `'vod'` | 带 `source:'vodhub'` 与 `sourceId/seriesId/episodeId/episodeLabel` |
| 播放列表条目 | `PlaylistImport.svelte:670` | 判型：扩展名属视频（`.mp4/.mkv/.avi/.mov/.flv/.wmv/.webm/.ts`）→ `'vod'`；其余 → `'unknown'` | m3u 直播/点播混排，判不出**不猜**（启发式漏记，写进变更说明） |
| 直播频道切换 | `channelSwitch.ts:99` | `'none'` | `audio_session` 照旧记录，`watch_history` 不写 |
| 预览 / 演示起播 | `App.svelte:375`（`path: ''`） | 不声明 | `url` 为空原本就不写 |

`App.svelte:540` 的 `setPlayerContext({title,url,relay})` 是浅合并，**保留**发起方写入的 `watch` 与 `startMs`；切源/切集处（下表 #5）按新条目**重写** `watch` 并复位 `startMs: 0`；`clearPlayerContext()` 复位时一并清空 `watch` / `startMs`。

| # | 触发 | 调用 | 参数要点 |
| --- | --- | --- | --- |
| 0 | **前置守卫** | — | `ctx.watch !== 'vod'` → 下表 #1–#7 全部跳过（不写、不重读、不发 `watch_*` 命令） |
| 1 | **`PlayerView` 挂载（首写）** | `watch_progress_save` | 取 `activeUrl = urlProp ?? ctx.url`（`:763`）、`title = ctx.title`、`startMs = ctx.startMs ?? 0`：`ended:false, positionMs:startMs, durationMs:0`。`url` 为空（预览/演示）不发命令 |
| 2 | `player:state`（10Hz 节流） | `watch_progress_save` | 仅当 position 相对 `lastSavedPos` 变化 `≥ 5000ms` 且距上次写入 `≥ 5000ms`，或暂停态翻转时写一次（`ended:false` + 当前 `position_ms/duration_ms`）；节流变量用普通 `let`（非 `$state`），不在 100ms 回调里做响应式派发 |
| 3 | `player:eof` | `watch_progress_save` | `ended:true, finished:true, positionMs = durationMs>0 ? durationMs : 当前 position` |
| 4 | `player:error` | `watch_progress_save` | `ended:true`、保持当前 position；**从未挂载成功/从未首写过不建记录** |
| 5 | `player_cmd load`（切集） | 切集前先对旧条 `ended:true`（旧 `activeUrl`/title），`player:track` 后对新 `url/title` 写 `ended:false, positionMs:0, durationMs:0`，并把 `playerContext.startMs` 复位 0（`:406`/`:496` 的 `setPlayerContext({url})` 同步加 `startMs: 0`） | 新条 `source/sourceId/seriesId/episodeId/episodeLabel` 由发起方经上下文带入（P2）；`watch` 按新条目重新判型 |
| 6 | `close()` | 先 `Promise.race([save(ended:true), 500ms 超时])` 再发 `player_cmd stop`；超时只 `console.warn` | 不阻塞关闭（P1-2） |
| 7 | `onDestroy` | 仅当 `endedSentFor !== activeUrl` 时 fire-and-forget 兜底 `ended:true` | 正常成对 |

- **去重（P1-2）**：组件内 `endedSentFor: string`（普通变量）记录已为哪个 `activeUrl` 发过 `ended`；`eof`、`close()`、`onDestroy` 三处共用，避免一次播放 `plays` 被加两次。
- **上下文起播位置（P0-1）**：`playerContext.ts` 的 `PlayerContext` 增可选 `startMs?: number` 与 `watch?: 'vod' | 'none' | 'unknown'`；发起起播的一方（`ChronoRail.activate`、`DownloadPanel`、`PlaylistImport`、`VodHub`、`channelSwitch`）在 `play_open` 前 `setPlayerContext({ title, url, startMs, watch })`（各入口取值见 X1′ 表）；`App.svelte:540` 浅合并保留 `startMs`/`watch`；切源/切集处重写 `watch` 并写 `startMs: 0`；`clearPlayerContext()` 复位时一并清空两者。
- 外置 mpv（`embedded:false`）**不写**观看记录（页面不切播放页，拿不到进度）；`audio_session` 仍照旧记录。已知限制，不伪造（D7）。
- 写入失败只 `notice`/`console.warn`，不影响播放、不重试。

### 3.5 续播：`play_open` 新增可选参数 `start_ms`

- 契约：`play_open { path, title, embedded, relay, engine?, start_ms? }`；`start_ms` 整数毫秒，缺省/≤0 视为从头；不改其余字段语义（`play_open` 不属于 `SHARED_COMMANDS`，`host_contract_gate:116-123` 不受影响）。
- Windows 壳：采用时在 mpv 启动参数（`--` 之前）追加 `--start=<秒，3 位小数>`；不起 `player_cmd seek`（避免与载入抢时序）；`--start` 与 `relay` 互不干扰（中继地址交给 mpv 用同一参数）。
- **引擎侧隔离（D13，行业核对）**：mpv `--resume-playback` 默认 yes（读 `watch_later` 的 `start` 恢复位置）、`--save-position-on-quit` 默认 no（本机 `tools/mpv/mpv.exe --list-options` 实测 v0.42.0）；mpv 手册写明 **`--no-config` 会一并阻止加载 resume playback 文件**，内嵌/外置启动已带 `--no-config`（`player.rs:904`、`:1500`）→ 现网无 watch_later 干扰；`--start` 命令行优先于 watch later（mpv#17406 维护者确认）。P1b 在这两处**显式补 `--no-resume-playback`**（幂等双保险，防日后去掉 `--no-config`），并在 `player.rs` 增 `include_str!` 单测锁两参数（§8 #6）。**切集带续播位（P2 备用）**：`EngineCommand::Load`（`player.rs:758`）现为 `["loadfile", url, "replace"]`；要按续播位加载新集须扩为 `["loadfile", url, "replace", "-1", "start=<秒>"]`（mpv ≥0.38 第三参为 index；捆绑 mpv 实测 v0.42.0，见 mpv#13656）；P1 切集 `startMs` 恒 0，不传 options，不阻塞 P1。
- **采用窗口（前端单一纯函数 `resumeMs(item)`，宿主不再判断）**：
  1. `item.finished === true` → `0`（含 eof 且时长未知的情形，P1-3）；
  2. `positionMs < 5000` → `0`；
  3. `durationMs > 0 && positionMs ≥ 0.90 * durationMs` → `0`（D6′：90%，原 95%）；
  4. `durationMs > 0 && positionMs > durationMs - 10_000` → `0`（片尾 10s 内不续播，避免起播即 eof）；
  5. 否则 → `positionMs`。
- 三壳（D9）：Windows 壳与 Linux 壳（`src-tauri/src/shell/player_window.rs` 同轮补同一参数）识别 `start_ms`；Qt6 壳不识别（忽略、从头播），须在变更说明写明「续播仅 Windows/Linux 壳生效，真机验收以 Windows 为准」。

### 3.6 前端 store：`src/lib/stores/watchStore.ts`（新建）

- `watchHistory = writable<WatchItem[]>([])`、`watchLoaded = writable(false)`；
- `loadWatchHistory(limit = 30)`：调 `watch_history_recent`；失败保留旧值并置 `watchLoaded=true`（不伪造成功）；
- `reportWatchProgress(p)`：封装 `watch_progress_save`（返回 `Promise<WatchItem | null>`，失败 `null`，不抛）；
- `removeWatchItem(id)` / `clearWatchHistory()`：封装 `watch_history_remove`，成功后重读；
- `resumeMs(item)`：§3.5 纯函数（导出，供单测/探针核对）；
- 刷新时机：`ChronoRail` 挂载时 + 现有 `$effect`（`:407-422`）已订阅的 `player:opened/eof/closed/error` 里追加 `loadWatchHistory()`（与 `loadAudioSessions()` 并列）；`PlayerView` 每次写入后 fire-and-forget 重读。**不新增定时器**。

---

## 4. 时间轴 vod 轨（P1）

### 4.1 映射（重写 `homeFeed.vodCards`）

输入改为 `$watchHistory` 中 `kind === 'vod'` 的条目，按 `updatedAt` 倒序取前 20 条（`WATCH_TIMELINE_MAX = 20`）：
- **展示门槛（D11，借鉴 Jellyfin `MinResumePct` / Kodi `ignoresecondsatstart` 的「误触不产生继续观看」意图）**：只映射 `resumeMs(item) > 0 || item.finished === true` 的记录（可续播 或 已看完）；点开几秒就退（`<5s` 且未看完）的记录仍落库（P0-1 挂载首写不回退），但**不上轨**；数值门槛沿用 D6 的 5s，不采用 Jellyfin 的 5% / 300s 与 Kodi 的 180s（对本地播放器过严，见 `vod-benchmark.md` §2.2）；
- `id = 'vod-' + item.id`；`title = '最近播放 · ' + item.title`（D5）；
- `start_ts = item.lastStartedAt`；
- **`end_ts`（D8 / P1-1 定参）**：
  `raw = item.endedAt ?? (now + FOCUS_STEP_MS)`；
  `end_ts = min(max(raw, start_ts + FOCUS_STEP_MS), start_ts + 4 * 3600_000)`；
  即：**最小 15min 保底**（与 chrono-home §5.2 保守窗口、`audioCards` 进行中口径同源）、**上限 4h 截顶**（防暂停挂着把卡拉成半屏）、进行中锚在 `now + 15min`；
- `progress: 0`（只写 0，不写观看进度，D3）；
- `HomeSource` 增可选 `startMs?: number`（`resumeMs(item)`，仅 `>0` 时写）与 `watchId?: string`（= `item.id`）；`label`：进行中 → `观看记录 · 进行中 · 时段按会话墙钟`；有 `durationMs` → `观看记录 · 已看 42%`；无 `durationMs` → `观看记录 · 已看 12:34`；看完 → `观看记录 · 已看完 · 再点从头播`（D3′）；
- 无 `vod` 条目 → `byTrack.vod = []`、`demoFallback.vod = true`（演示兜底与页头提示不变）；`labels.vod = 有卡 ? '观看记录' : 'DEMO'`；
- `homeFeed` derived 依赖追加 `watchHistory`（**同步更新 `probe:win:876` 的依赖字符串断言**，见 §8）。

### 4.2 起播（`ChronoRail.activate`）

- 分支不变：`nav` 卡走 `navigateTo`；无 `src` 不发命令；有 `src` 时
  `setPlayerContext({ title: src.title, url: src.url, startMs: src.startMs ?? 0 })` → `bridge.sendCommand('play_open', { path: src.url, title: src.title, embedded: true, relay: false, ...(src.startMs ? { start_ms: src.startMs } : {}) })`；
- 成功只认 `player:opened`、失败认 `player:error` / 5s 超时（既有三态动作链，不改）；
- `PlaylistImport.svelte` 起播同样在 `play_open` 前把 `startMs: 0` 写进上下文（新起播不续播）。

### 4.3 卡片与详情

- **填充条只表时段（D3′）**：轨道底部条与 `progressPct()` 只表达「卡片在时间坐标中的位置」，卡片上**不画观看进度**。核对 0.6.92 渲染面：15min 保底卡宽仅 30–47px（`c-body` 可用宽 8–25px），标题被裁成省略号、`c-time` 必被裁，`▶继续观看` 角标窄卡上基本不出现；`label` 也**不在卡片上**渲染（只在右栏 `d-src`，`ChronoRail.svelte:921`）。所以「进度在 `label`/详情」实际 = **选中卡片后看右栏**；
- **观看进度只以文字出现（D3′）**：右栏 `d-src`（`cardLabel` = `观看记录 · 已看 42%` / `已看 12:34` / `已看完 · 再点从头播` / `进行中 · 时段按会话墙钟`）+ `d-meta` 续播位「续播 12:34」/「已看完 · 再点从头播」（仅 `cardSource` 带 `watchId` 时显示）；
- **无障碍正名（D3′）**：`d-progress` 的 `aria-label` 由「播放进度」改为「**时段进度**」（`ChronoRail.svelte:924`，其值实为 `progressPct()` 时段百分比，不是观看进度）；
- **移除与清空（D2′/K3）**：观看记录卡详情给「移除记录」`removeWatchItem(watchId)` 与「清空全部」`clearWatchHistory()`（二次确认）→ 重读 → `notice = '已移除观看记录：…'` / `'已清空观看记录'`；**P1c 至少落一处清空入口**（详情「清空全部」或设置页「观看记录」卡：条数 + 清空，实施时任选其一，推荐前者）；移除/清空最后一条后 vod 轨回落演示兜底并标「演示」，不弹错误；
- **`finished` 且处于 15min 窗内的已知不一致（D3′）**：`▶继续观看` 角标仍由 `phaseOf(card, now)` 决定（`BADGE` 冻结不改），这类卡会同时出现该角标与接近满格的时间条，但点下去按 `resumeMs()` 从头播——以详情文案「已看完 · 再点从头播」为准，登记入 §9，不硬改 `BADGE`；详情主按钮文案保持「打开」；
- **轨道内可见的观看进度列（P3 备选，已于 2026-12-26 v0.13 落地）**：复用一直闲置的 `RailCard.progress` 字段（0–100），不改 `RailCard` 结构——`vodCards` 写入：已看完 100 / 有 `durationMs` 按 `positionMs ÷ durationMs × 100`（夹 0–100，保留 1 位小数）/ 时长未知保持 0 不画（不伪造进度）；`ChronoRail` 在卡片**顶边**画 2px 暖黄（`--warning`）细线 `.c-watch`，与底部 3px 时段进度 `c-progress` 分开展示；卡片 `title` 追加「· 已看 N%」供悬停/读屏；其它轨道（live/reading/audio）`progress` 恒 0 不画。

### 4.4 音频轨口径修正（去重；P1-4）

`audioCards()` 只消费 `kind === 'audio'` 的会话；**保留** `AUDIO_KIND_LABEL`、`'收听 · ${title}'` 字面与 `labels.audio='播放记录'`（`probe:win:1049-1050` 逐字断言，不改文案、不动断言）。

| 会话 kind | 现状落点 | v0.4 落点 |
| --- | --- | --- |
| `audio` | 音频轨「收听 · …」 | 音频轨（不变） |
| `vod` | 音频轨「收听 · …（点播）」 | **vod 轨**（来自 `watch_history`） |
| `live` | 音频轨「收听 · …（直播）」 | 不进时间轴（直播由 live 轨 EPG 表达）；`audio_session` 仍记录 |

连带处置（已盘点）：`probe:win` 涉及音频会话的断言为 `:876-877`（依赖字符串与 `function audioCards(`）、`:988-1052`（D8 落盘实现 `audio_session` 逐字断言）——**均不要求 live/vod 出现在音频轨**，过滤只需在函数体内加 kind 判断即可全部保持；0.6.89 验收脚本中「音频轨含会话卡」类用例的实施前须再 grep 一次（列入 P1c 门禁）。升级后 `audio_session` 旧条目中 `vod/live` 不再渲染、vod 轨暂空回落演示 → 写入变更说明。

**K2 落点（D2′）**：`watch_history` P1 只写 `vod`，本地音频一律不写（`watch` 判型非视频 → `'unknown'`，§3.4 X1′）；音频仍只由 `audio_session` 表达 → **同一段音频不会有两份记录**。

---

## 5. L2 点播源（P2，采纳 `docs/design-vod-source-crawl-2026-12-17.md` 并修订）

### 5.1 原样采纳

内置 builtin `com.acme.vodhub`；配置存 `plugin_config`（≤32 KiB）；**片库为进程内投影不建表**；`series_key = {sourceId}::{mediaId}`、`episode_key = {series_key}::S{season}E{number}`；探活复用 `list()` 首屏（无 HEAD）；9 个 `E_SOURCE_*` 错误码；TVBox 脚本源 `E_SOURCE_INCOMPATIBLE`；合规底线（不内置源、只处理用户显式配置的公开源、默认拒绝内网/保留地址）。

### 5.2 五点修订（均已只读核实）

**R1 命令落点：联网命令落壳侧，不进 `SHARED_COMMANDS`（D10；P0-3）**
- 共享层没有 HTTP 客户端（`windows-shell/src/main.rs:241-251` 注释与 `source_discover/source_refresh` 路由为证），7 条 `source_vod_*` 都要 HTTP → 内核 `src-tauri/src/plugins/vodhub.rs` 只放**纯逻辑**（函数签名带 `&mut dyn SourceTransport`：配置校验、发现器、探活、片库投影、去重键、分集适配），Windows 壳 `net_transport.rs` 注入 `WinHttpTransport` 并在 `main.rs` 路由，与直播源同款；`SHARED_COMMANDS` 一条不加；Linux/Qt6 壳走既有「本壳未实现」文案（`dispatch_or_unsupported` 语义），不返回空列表冒充成功；前端 mock 对 7 条明确报错「预览环境无点播源」。
- **旧稿 §5 的「全部进共享命令表与三壳分发」一句作废**，由本节取代；已在旧稿文首加 supersede 注（本稿 §11 登记）。
- **门禁缺口（D10 断言落点，2026-12-25 用户指示修订；同日晚实测加固 → v0.5）**：`host_contract_gate` 只校验 `SHARED_COMMANDS` 与三个 Tauri 命令名；壳侧 `source_vod_*` 是运行时字符串，拼错或漏路由编译期也发现不了，现无任何静态断言。**断言不放 JS 探针，放进 `windows-shell/src/main.rs` 的 `#[cfg(test)] mod tests`**（与 `asr.rs:3392`、`:4476` 用 `include_str!("main.rs")` 锁路由同一先例；`main.rs:821` 已有 `#[cfg(test)] mod tests`），P2b 增单测 `source_vod_commands_are_routed`（**规格已在 0.6.92 实跑验证**：7 条桩臂 + 断言绿；删臂 / 多臂 / 重复臂三组反向均红且失败信息指向该断言；参考补丁 `.workbuddy/tmp/vod-d10/d10-probe.patch`，报告 `design/windows/vod-recheck-d10.md`）：
  1. 取正文与路由区：`let src = include_str!("main.rs");` → **先在测试模块之前截断**：`let body = &src[..src.rfind("#[cfg(test)]").expect("cfg(test) module not found")];`（实测踩坑：断言源码自身含锚点字符串，直接对全文 `rfind("match name.as_str() {")` 会命中测试自己 → `unknown-command arm not found` 假红）→ 起点 `body.rfind("match name.as_str() {")`（`settings_need_online_cfg_refresh` 里也有同名 match，取最后一个）→ 终点 `tail.find("_ => Err(format!(\"unknown command: {name}\"))")`，路由区 = 起点到终点之间；
  2. 锚点唯一性：路由区内 `match name.as_str()` **恰 1 次**（起点没落错 match）；正文内 `"unknown command:` **恰 1 次**（终点唯一）；
  3. 按行取臂名（**不要数 `"source_vod_` 字面量出现次数**：臂体里的字符串字面量会误报，稳健性用例 POS-2 已证旧写法会假红）：路由区逐行 `trim()`，行首以 `"source_vod_` 开头的行即一条臂，该行必须含 `=>`，命令名取第 1 对引号之间的文本；收集后排序，与 7 条常量名单 `["source_vod_discover","source_vod_probe","source_vod_commit","source_vod_list","source_vod_search","source_vod_detail","source_vod_resolve"]` 的排序结果**逐项相等**（`assert_eq!(got, want)`）→ 漏写、拼错、重复臂、多出第 8 条未登记命令，四类全红（实测 NEG-1/NEG-2/NEG-3）；
  4. 7 条**均不在 `host_api::SHARED_COMMANDS`** 内（防日后「顺手」挪进共享表；测试模块 `use super::host_api;`，`main.rs:49` 已 `use fluxhub::shell::host_api::{self, …}`）；
  5. 断言只锁「命令名 → 分支」这条接线；路由进去后真调 `net_transport` 的行为由 P2b 命令级单测与真机用例覆盖。`probe:win` **不加**这条断言（避免两处同断言各自漂移，`probe:win` 计数保持 196 基线）；
  6. 运行方式：`windows-shell` 包**只有 bin 目标 `fluxhub`（`Cargo.toml:37-39`），没有 lib 目标** → `cargo test --offline --bin fluxhub source_vod_commands_are_routed`（v0.3/v0.4 写的 `cargo test --lib …` 会报 `no library targets found in package fluxhub-windows`，作废）；GNU 工具链用 `RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu` + `PATH` 加 `/c/msys64/mingw64/bin`。

**R2 `XtreamSource::search` 只搜直播（P2 阻断项，须先修）**
`search` → `list(category:None)` → `get_live_streams`（`s4_sources.rs:344-347, 370-383`）。修订：依次查 live（`category=None`）、vod（`Some("vod")`）、series（`Some("series")`）三类，按 `id` 去重后按 `title.to_lowercase().contains(kw.to_lowercase())` 过滤，`total = matched.len()`、`has_more = false`；任一类别返回 `Err` 则整体返回该 `Err`（不静默降级为「搜不到」）；单测用桩 transport 覆盖三类命中、去重、失败传播。`LibreTvSource::search` 维持现状（只搜当前页，文档写明）。

**R3 `PlayTarget.headers` 透传到 `play_open`**
- 契约：`play_open` 新增可选 `headers: [[name, value], …]`（≤16 条；`name` 仅 `[A-Za-z0-9-]`；`value` 禁 `\r`/`\n`/`,`/NUL；任一不合法 → 整次拒绝并返回错误文本，不截断不忽略）；
- Windows 壳：mpv 参数追加单个 `--http-header-fields=<"K: V,K: V">`（`--` 之前、独立 argv，不过 shell）；覆盖默认 UA；
- 中继路径（`relay:true`，ffmpeg 拉流）同轮透传 `-headers "K: V\r\n…"`；
- **无法透传时必须拒绝起播并报错**（不得静默丢 headers 用裸 UA 起播把 403 说成源坏）；
- headers 值不进 `elog` / 事件 payload / 错误文本（只记条数与字段名）。

**R4 剧集 → 播放适配（P2-4 定参）**
`source_vod_resolve` 入参统一为 `{pluginId, sourceId, target}`：`target.type === 'episode'` → 命令层 `episode_to_item(ep, series_id, title) -> SourceItem {id: ep.id, url: ep.url, need_resolve: ep.need_resolve, kind: Vod, …}` 再 `resolve_play`；`target.type === 'item'` → 直接把 `target.item` 当 `SourceItem`。判别字段固定为 `target.type`，不接受两种形状混传。

**R5 与 L1 打通**
vodhub 起播后由 `PlayerView` 照 §3.4 写 `watch_history`（`VodHub` 在起播前声明 `watch:'vod'` 与 `source:'vodhub'` 上下文），带 `source:'vodhub'`、`sourceId/seriesId/episodeId/episodeLabel`，`key = vodhub::{sourceId}::{episodeId}`；vod 轨自动出现并可续播（`resumeMs` 只按当前 `episodeId` 的进度，不串集）。`ChronoRail` 不直接消费 vodhub 数据。

### 5.3 命令表（7 条，全部壳侧；仅 Windows 壳实现）

| 命令 | 入参 | 返回 |
| --- | --- | --- |
| `source_vod_discover` | `{pluginId}` | `{candidates[], dismissed[]}` |
| `source_vod_probe` | `{pluginId, selectedIds?}` | `{probes[], elapsedMs}` |
| `source_vod_commit` | `{pluginId, selectedIds}` | `{committed, libraries}` |
| `source_vod_list` | `{pluginId, sourceId?, category?, page}` | `SourcePage` |
| `source_vod_search` | `{pluginId, kw, page}` | `SourcePage`（跨源带 `sourceId`） |
| `source_vod_detail` | `{pluginId, sourceId, id}` | `{meta, episodes[]}` |
| `source_vod_resolve` | `{pluginId, sourceId, target}`（`target.type: 'item' \| 'episode'`） | `PlayTarget {url, headers}` |

配置读写复用现有 `plugin_config_get/set`（pluginId `com.acme.vodhub`，`config === null` 按内置默认）；旧稿 `source_vod_config_get → {config, found}` 与真实 `plugin_config_get` 返回形状不符，**以真实形状为准**。

### 5.4 配置 Schema

沿用旧稿 §7 `{sources[], discovery[], dismissed[], probe{}, dedup{}, limits{}}`；校验纯函数：`brand ∈ {xtream, libretv}`（`tvbox` 仅展示不支持）、正则非法整份拒收、`priority 0..100`、`concurrency 1..16`、`sampleSize 1..100`、序列化 ≤ 32 KiB。

### 5.5 前端点播页与导航（P1-5 边界）

- **边界（P1-5）**：vodhub 配置完全独立于直播源爬取的 `sourceStore` / `source_config_get/set` / `source_candidate_dismiss/rollback/refresh_pause/resume` / `SourceManager.svelte`，不复用其健康、回滚、刷新控制；只复用 `plugin_config_get/set`。`VodHub.svelte` / `vodStore.ts` **不得 import `sourceStore` 或调用 `source_config_*`**（§8 断言）。
- `App.svelte`：`ViewId` 加 `'vod'`；`NAV`「观看」组插 `{id:'vod', label:'点播', hint:'点播源与片库', icon:'…', group:'观看'}`；`WIDE_VIEWS` 加 `'vod'`；`PHONE_TABS` 不动。
- `VodHub.svelte` + `vodStore.ts`：顶栏（源状态、搜索框、分类 chips）｜海报卡网格 → 详情抽屉（简介、年份、分集）｜配置抽屉（源列表表单 + 探活按钮 + 高级 JSON 文本域 ≤32 KiB 校验）｜「观看记录」分段（读 `watch_history_recent`，续播/移除/清空，清空二次确认，P2-5）；空态（未配置源、探活全失败保留旧片库 + 错误码文案、TVBox 不支持提示）；起播 `source_vod_resolve` → `setPlayerContext({title,url,watch:'vod',startMs})` → `play_open {path:url, title, embedded:true, relay:false, headers, start_ms?}` → 等 `player:opened`。
- **下一集（D14，借鉴 Jellyfin「Next Up」/ Plex「Continue Watching 接下一集」，仅 P2c）**：剧集详情里当前集 `finished === true` 且有分集列表 → 主按钮变「下一集：{episodeLabel}」；点击以新 `episodeId`、`startMs: 0`、`watch: 'vod'` 起播（写新记录、不串集，R5）；P1 轨道不做 Next Up（`ChronoRail` 不消费 vodhub 数据，沿用 R5）。
- bridge mock：7 条 `source_vod_*` 在预览环境返回明确错误；3 条 `watch_*` 用内存数组 mock。

---

## 6. 硬约束核对（v0.2 逐条）

| # | 约束 | 落实 |
| --- | --- | --- |
| 1 | 几何/BADGE 冻结、`chrono_gate` 全过 | 不改常量/`BADGE`/`RailCard`；vod 卡 `end_ts` 用 §4.1 公式（15min 保底、4h 上限），断言锁构造式 |
| 2 | 不新增第二个时钟 | `player:state` 既有 10Hz + 普通变量节流；`watchStore` 无定时器；`close()` 的 500ms 只是 `Promise.race` 超时，不是周期时钟；时间轴仍单 `setTimeout` |
| 3 | 不伪造成功 | 起播成功只认 `player:opened`；外置不写记录；`durationMs` 未知写 0；`finished` 只由 eof 或 ≥90% 判定（D6′）；预览命令报错不返回假数据；`progress` 恒 0 |
| 4 | 禁 `clamp()`、令牌、`--fs-*` | 新增样式走既有令牌；`probe:win` 禁 `clamp(` 断言保持 |
| 5 | 单份前端 / 断点 | `VodHub.svelte` 同 bundle；桌面双栏 / <820 堆叠两套口径实施时实测 |
| 6 | 默认行为不变 | 不自动播、不轮询源、不后台刷新；`voice.announcements.enabled=false` 不动 |
| 7 | 命令契约唯一来源 | `watch_*` 3 条进共享表；`source_vod_*` 7 条壳侧匹配，无第二份命令表，且有 `windows-shell/src/main.rs` 单测 `source_vod_commands_are_routed` 断言 7 条命令名落在路由分支（§5.2 R1） |
| 8 | 不新增表、不加迁移 | kv `watch_history`；`history/favorite/offline_media` 继续空置；`audio_session` 写入结构不变 |
| 9 | `plugin_config` ≤ 32 KiB | vodhub 配置校验拒收超限 |
| 10 | 记录只记真实点播（D1′/X1′） | `PlayerView` 仅在 `ctx.watch === 'vod'` 时写；直播（`channelSwitch` → `'none'`）、未判型、外置一律不写；P1 只存 `vod`；断言 `channelSwitch` 起播上下文不含 `watch: 'vod'`、`PlayerView` 写入处有 `ctx.watch === 'vod'` 守卫 |
| 11 | 计数不重复（D12） | `plays` 只在 `ended:true` 且本次 `finished` 为真、旧 `endedAt === null` 时 `+1`；单测：eof 后 `plays=1`、重复 ended 仍 1、中途退出 0、重看中 `finished` 回落而 `plays` 保留 |
| 12 | 误触不上轨（D11） | `vodCards` 只映射 `resumeMs(item) > 0 \|\| item.finished === true`；P0-1 首写照旧落库；真机「短播即退」预期为记录有、卡无 |
| 13 | mpv 续播单一真源（D13） | `player.rs` 启动参数保留 `--no-config` 并显式加 `--no-resume-playback`（`include_str!` 单测锁，§8 #6）；`--start` 命令行优先于 watch later（手册 / mpv#17406） |

---

## 7. 分期路线图

| 期 | 内容 | 退出条件 |
| --- | --- | --- |
| **P1a 数据层** | `host_api.rs`：`WATCH_HISTORY_*` 常量 + 3 条命令 + `watch_key` + 更新矩阵 + 单测（§3.2 **八行** key 用例、矩阵全部字段、`plays` 幂等、`endedAt` 复位、`finished` 判定、cap 100 截断、remove/clear、duration 钳制；`watch_progress_save` **无 `kind` 入参**、恒写 `vod`）、`plays` 完成次数（D12）；`bridge/index.ts` mock | `host_contract_gate` 全过；单测全绿 |
| **P1b 播放侧** | `playerContext.ts` 加 `startMs?` 与 **`watch?`（X1′）**；5 个起播点显式声明与列表判型（`ChronoRail`/`DownloadPanel` → `vod`，`channelSwitch` → `none`，`PlaylistImport` 判型，`VodHub` 留 P2）；`PlayerView` 仅 `ctx.watch === 'vod'` 时写 + 挂载首写 + 节流 + eof/error/切集/close 边沿 + `endedSentFor`；`watchStore.ts`；`play_open` `start_ms`（Windows + Linux 壳 `--start`）；`player.rs` 两处启动参数显式补 `--no-resume-playback`（D13） | 真机：挂载 <5s 退出落库有记录（轨上不显示，D11）；播 20s 停止 → 再点从 20s 续播；播到 ≥90%/eof 再开从头；时长未知 eof 再开从头；`plays` 只 +1；关闭 ≤1s；**切直播 30s 后 vod 轨无新卡、音频轨无新卡** |
| **P1c 轨与详情** | `homeFeed.vodCards` 重写（含 D11 展示门槛 `resumeMs>0 || finished`）+ `homeFeed` 依赖加 `watchHistory`；`audioCards` kind 过滤；`ChronoRail` 详情续播位 / 「移除记录」/ **「清空全部」（K3）** / `d-progress` aria 改「时段进度」（D3′）；`labels.vod` | `probe:win` 新断言全绿（196 不回退）；真机矩阵 §8（19 条） |
| **P2a 前置** | `XtreamSource::search` 三类 + 单测；`play_open` `headers`（mpv + 中继 + 校验 + 脱敏） | 单测：三类命中/去重/失败传播；headers 非法拒绝、合法时 mpv argv 含 `--http-header-fields` |
| **P2b vodhub 内核 + 壳侧命令** | `plugins/vodhub.rs`、`net_transport.rs` 7 条、`main.rs` 路由、`plugin_config` 校验 | 旧稿 §9 用例表可执行；mock 明确报错；`cargo test --offline --bin fluxhub source_vod_commands_are_routed` 绿（`windows-shell` 只有 bin 目标，不能用 `--lib`） |
| **P2c 点播页** | `VodHub.svelte`、`vodStore.ts`、`NAV`/`ViewId`/`WIDE_VIEWS`、观看记录管理分段、与 L1 打通 | 真机：配置→探活→浏览→点播→vod 轨出现→续播→清空二次确认；已看完剧集出现「下一集」（D14）并以新 `episodeId` 起播 |
| 发布 | 每期独立变更说明；P1 合计一轮大改动（升 patch）走 `release.ps1` + 覆盖安装 + Explorer 启动验证 | 变更说明 + 截图证据 + MSI 哈希 |

**P2 开场闸（D1′）**：P1 真机矩阵（§8，19 条）全过 + 至少一个真实 Xtream/LibreTV 源跑通探活与三类搜索（`get_series` 体量实测）；未过闸只允许做 P2a 前置，不写页面、不动 `VodHub`。

---

## 8. 门禁与验收

**静态 / 单测**
1. `cargo test --offline --no-default-features --test host_contract_gate`：3 条 `watch_*` 声明与 `dispatch_shared` 一致；既有断言不破；
2. `cargo test --offline --no-default-features --test chrono_gate` 11/11；`s3_remote_gate` 6/6；`--lib`：§3.2 八行 key 表 + §3.3 矩阵 + `plays` 幂等 + `endedAt` 复位 + `finished` + cap + remove/clear + `watch_progress_save` 无 `kind` 入参（传了忽略、恒写 `vod`）；`plays`/`finished` 按 D6′/D12 边界（89.9% 未完成、90.0% 完成；eof 后 `plays=1`、重复 ended 不再加、中途退出 0、重看不回落）；
3. `npm run check`；`node scripts/probe-windows-contract.mjs`（**196/0 不回退**）；`npm run probe:playlist`；
4. **`probe:win` 断言变更清单**：
   - 改：`:876` derived 依赖字符串加入 `watchHistory`（`epgChannels, …, audioSessions, homeLiveChannel, watchHistory`）；
   - 保：`:1049-1050`（`AUDIO_KIND_LABEL`、`'收听 · ${title}'`）、`:877`（`function readingCards(` / `function audioCards(`）、`:153` 无 `clamp(`、`:1036-1052` D8 落盘逐字；
   - 增：`WATCH_HISTORY_NS/KEY/CAP` 常量存在；`watch_progress_save/watch_history_recent/watch_history_remove` 进 `SHARED_COMMANDS` 与 `dispatch_shared` 且出现在 bridge mock；`watchStore.ts` 导出 `resumeMs` 含 `finished` 分支；`ChronoRail` 的 `play_open` 含 `start_ms` 分支；vod 卡 `end_ts` 构造式含 `FOCUS_STEP_MS` 与 `4 * 3600_000`；`audioCards` 含 `kind === 'audio'`；新增代码无 `setInterval`；**`PlayerView` 的 `watch_progress_save` 调用处带 `ctx.watch === 'vod'` 守卫**；**`channelSwitch` 起播上下文不含 `watch: 'vod'`**；`d-progress` 的 `aria-label` 为「时段进度」；`ChronoRail` 含「清空全部」/ `clearWatchHistory`；P2 阶段：`VodHub.svelte/vodStore.ts` 不引用 `sourceStore` 与 `source_config_`。再增：`vodCards` 含 `resumeMs(` 过滤式（D11）；`player.rs` 含 `--no-resume-playback`（D13）。
   - **不加**：7 条 `source_vod_*` 的路由断言不进 `probe:win`（D10 修订），改由 `windows-shell` 单测承担，见下一条。
5. **P2b 闸门（D10 路由断言，Rust 侧）**：`windows-shell/src/main.rs` 的 `#[cfg(test)] mod tests` 新增 `source_vod_commands_are_routed`（规格见 §5.2 R1：先在 `#[cfg(test)]` 处截断正文 → 取路由区 → 锚点唯一性 → 按行取臂名排序比对 → 不在 `SHARED_COMMANDS`），**跑 `cargo test --offline --bin fluxhub source_vod_commands_are_routed`**（包无 lib 目标，`--lib` 不可用）；该断言与 7 条真实分支**同一提交**落地（先写断言后写臂 = 断言红；0.6.92 上已用桩臂预演通过，实测见 `design/windows/vod-recheck-d10.md`）。
6. **P1b 闸门（D13 mpv 隔离，Rust 侧）**：`windows-shell/src/player.rs` 的测试模块增单测 `embedded_mpv_disables_watch_later`：`include_str!("player.rs")` 含 `--no-config` 且含 `--no-resume-playback`（与 D10 同款 `include_str!` 先例 `asr.rs:3392`），跑 `cargo test --offline --bin fluxhub embedded_mpv_disables_watch_later`。

**真机矩阵（P1）**

| 用例 | 步骤 | 预期 |
| --- | --- | --- |
| 记录出现 | 播本地 mp4 约 20s → 停止 → 回时间轴 | vod 轨「最近播放 · 片名」+ 进度文案 |
| 短播即退（P0-1 + D11） | 起播后 <5s 关闭播放页 | 记录落库（kv 有一条、`positionMs<5000`），但 **vod 轨不出现卡**（展示门槛 D11） |
| 误触后正常观看（D11） | 同一文件再播 20s → 停止 → 回时间轴 | 该卡出现（同 key upsert，不新增第二条；`plays` 不因误触增加） |
| 续播 | 点该卡 | 从 ≈20s 处起播 |
| 看完重播 | 播到 ≥90% 或 eof → 再点 | 从头播 |
| 看完后再看回进行中（D12） | eof 看完 → 再点从头播 30s 退出 | 卡文案回「进行中 / 已看 …」、可续播；`plays` 保持 1 不回退 |
| 时长未知 eof（P1-3） | 流式源看到 eof → 再点 | 从头播（`finished:true`） |
| 切集 | 播放列表队列切下一集 | 旧条 `ended`、新条另起；`plays` 不重复加 |
| 合并 | 同一文件看两次 | 仍一条，`start_ts` 更新；两次都看完 `plays` 递增（中途退出不计数） |
| 一次播放计数（P1-2/D12） | eof 自然结束 | `plays` 由 0 到 1（只 `+1`，重复 ended 不再加） |
| 关闭时长（P1-2） | 点关闭 | ≤1s 返回，无卡死 |
| 移除 / 清空 | 详情「移除记录」；详情或设置页「清空全部」二次确认（P1c，K3） | 卡消失；清空后 vod 轨回落演示并标「演示」+ 页头提示；`watch_history_remove {all:true}` 落库 |
| 直播不记（X1′） | 切直播频道播 30s → 回时间轴 | vod 轨无新卡、音频轨无新卡；`audio_session` 仍有该会话（D8 不变） |
| 音频不记（K2） | 播放本地 mp3 30s | vod 轨无卡；音频轨照旧「收听 · …」 |
| 列表判型（X1′） | 播放列表点 m3u 直播条目 / `.mp4` 条目 | 直播条目不入 vod 轨；`.mp4` 条目入 vod 轨 |
| 隔离 | 外置 mpv 播放 | 不产生观看记录 |
| 窄卡（P1-1） | 40s 试看会话 | 卡宽 ≥15min 窗（可读可点） |
| 升级首启（P1-4） | 0.6.92 升到新版首次打开 | vod 轨回落演示 + 页头提示；音频轨不再含 vod/live 卡 |
| 回归 | 0.6.92 的 24 项验收抽查 | 不回退 |

（共 19 条。）

---

## 9. 风险与已知限制

1. **进度丢失上限**：仅内嵌写，最多丢 5 秒；正常关闭 `close()` 先保存（500ms 上限）把丢失降到 0；崩溃时丢最近一次未落盘；
2. **kv 读改写**：每次读改写整份 JSON（≤100 条约 40–60 KB），`with_db` 串行；5 秒一次无压力，禁止在 10Hz 回调无条件写；
3. **旧数据不迁移**：升级后 vod 轨从空起（演示兜底），旧 `audio_session` 中 vod/live 不再渲染在音频轨，属口径修正，写入变更说明；
4. **Xtream 搜索改造**：三类各一次 HTTP，最坏 3× 延迟；`get_series` 体量大时 P2 观察限流；
5. **headers 与中继**：ffmpeg `-headers` 与服务端行为需实测；任何不能透传的路径一律拒绝起播；
6. **片库不持久化**（沿用旧稿）：重启从配置重建并重新探活；
7. **未做追剧/更新提醒/收藏**：明确在非目标内；
8. **判型启发式（X1′）**：`PlaylistImport` 按扩展名判视频，`.m3u8` 与无扩展名直链判不出 → `'unknown'` **不记**（漏记不误记）；用户从列表看扩展名不标准的点播片不会产生记录，写进变更说明；
9. **已看完且窗内的角标（D3′）**：`finished=true` 且会话结束在 15min 窗内时仍显示 `▶继续观看`（`BADGE` 冻结），详情文案「已看完 · 再点从头播」为准，登记为已知不一致；
10. **轨道上观看进度的可见性（D3′ → v0.13 已缓解）**：15min 保底卡仅 30–47px、`label` 只在右栏，进度仍在右栏 `d-src`；P3「轨道可见进度列」落地后卡片顶边 2px 细线直接示出观看进度（时长未知不画，避免伪造）；窄卡细线仍可辨，精确百分比以右栏/卡片 title 为准。
11. **90% 完成阈值与片尾字幕（D6′）**：长片尾字幕的片在字幕段退出即判「已看完」，再点从头播（Jellyfin 论坛同类抱怨；Plex 版主称 90% 是折中）——与 Jellyfin `MaxResumePct`、Plex、Kodi 默认一致，不再调；
12. **`plays` 口径（D12）**：只在「看完」时 +1，中途退出不计；P1 界面不展示 `plays`（仅数据与后续扩展），改口径不影响界面；

---

## 10. 评审决策（D1–D10 + v0.6 行业对照修订：D6′ / D11–D14；D1′–D3′ 为二轮专项复评乙案）

| 编号 | 决策 | 落点 |
| --- | --- | --- |
| **D1′** | **两期都做、P1 先行且立即做**；**P2 过闸再授权**（P1 真机矩阵 19 条全过 + 至少一个真实 Xtream/LibreTV 源跑通探活与三类搜索，未过闸只做 P2a 前置）；P1b 补 **X1′**：起播入口显式声明 `watch`，直播 / 音频 / 未判型 / 外置不写记录 | §1、§3.4、§7 |
| **D2′** | kv `watch_history`（cap 100）不迁移；**K1** http(s) `key` 保留 query（仅去 `#`）；**K2** P1 只存 `vod`、本地音频不写（无 `kind` 入参）；**K3** P1c 补「清空记录」入口 | §3.1–§3.3、§4.3、§4.4 |
| **D3′** | 填充条只表时段；观看进度只以文字出现在右栏（`d-src` + `d-meta` 续播位）；`d-progress` aria 改「时段进度」；`finished` 窗内文案「已看完 · 再点从头播」，角标沿用 `BADGE` 记已知不一致；轨道可见进度列 P3 备选 | §4.3、§9 |
| D4 | 音频轨只留 `kind==='audio'`，标签保持「播放记录」 | §4.4 |
| D5 | 卡标题保持「最近播放 · X」，轨标签改「观看记录」，详情 `d-meta` 补续播位 | §4.1、§4.3 |
| **D6′** | 续播 ≥5s 且（时长未知或 position ≤ duration−10s）；**≥90%**（D6′：原 95%，对齐 Jellyfin `MaxResumePct=90` / Plex >90% watched / Kodi `playcountminimumpercent=90` 三家默认）或 `finished` 从头 | §3.3、§3.5、`vod-benchmark.md` |
| D7 | 仅 `PlayerView`（内嵌）写；挂载即首写；`close()` 500ms 上限；外置不记录 | §3.4 |
| D8 | 卡片时间窗：15min（`FOCUS_STEP_MS`）保底、4h 上限、进行中 `now+15min`、label 注「时段按会话墙钟」 | §4.1 |
| D9 | `play_open.start_ms` Windows + Linux 同轮，Qt6 壳文档标明未支持 | §3.5 |
| D10 | 7 条 `source_vod_*` 壳侧、不进 `SHARED_COMMANDS`；Xtream `search` 三类 + `play_open.headers` 为 P2 阻断项；**路由断言落 `windows-shell/src/main.rs` 单测 `source_vod_commands_are_routed`（不进 `probe:win`）** | §5.2 R1、§8 |
| **D11** | 轨道展示门槛：只画 `resumeMs(item) > 0 \|\| item.finished === true`；误触（<5s 且未看完）照旧落库但不上轨 | §4.1、§6 #12 |
| **D12** | `plays` = 已看完次数（0 起算；进行中→结束且 `finished` 为真时 +1）；重看 `finished` 回落、`plays` 保留 | §3.3、§6 #11 |
| **D13** | mpv 启动显式 `--no-resume-playback`（`--no-config` 已阻断 watch_later，双保险）；切集带续播位用 `loadfile … -1 start=<秒>`（P2 备用）；`player.rs` 单测锁参数 | §3.5、§8 #6 |
| **D14** | P2c 剧集详情「下一集」按钮（Jellyfin Next Up 借鉴）：新 `episodeId`、`startMs: 0` 起播 | §5.5、§7 P2c |

### 10.1 v0.6 行业对照后**不采纳**的条目（附理由；依据 `design/windows/vod-benchmark.md` §2.2）

| 做法 | 来源 | 不采纳理由 | 落点 |
| --- | --- | --- | --- |
| 片长 < 300s 不记播放态 | Jellyfin `MinResumeDurationSeconds=300` | 那是媒体库防预告片/片花污染 Home；我们是本地播放器 + 「观看记录」轨，短视频也该留痕，且会破坏既有真机用例（20s 短片试看也要出卡） | 维持 D6（只要求 ≥5s 可续播，不设片长下限） |
| 续播门槛 5% / 开头 180s 内不建续播点 | Jellyfin `MinResumePct=5`；Kodi `ignoresecondsatstart=180` | 对本地播放器过严：看 20s 长片就想续播（P1b 真机用例）会被误伤；只取其「误触不上轨」的意图（B2/D11），数值仍用 D6 的 5s | D6 / D11 不变（§3.5、§4.1） |
| 80% 即算看完 | Trakt scrobble | 面向远程账号的 scrobble 口径，比播放器激进；90% 是 Jellyfin/Plex/Kodi 三家默认且容忍片尾字幕约 10% | 维持 D6′ 的 90%（§3.5、§3.3 `finished`） |
| 看完即从「继续观看」移除 / 自动清记录 | Jellyfin Continue Watching、Plex | 我们的 vod 轨是「观看记录」，已看完要可回访（D3′ 文案「已看完 · 再点从头播」），且徽标 `▶继续观看` 由冻结的 `BADGE` 决定，不为此动 `chronoModel` | 不变（§4.1 / §4.3，已知不一致记 §9 #9） |
| 播放中固定间隔上报 | Jellyfin 客户端「每几秒上报」 | 已有 5s 节流 + 暂停翻转 + 四条边沿，同量级；再加定时器违反「不新增定时器」约束 | 维持 §3.4 写入表（不新增 `setInterval`） |

仅留真机实测项：§8 真机矩阵（19 条）、Xtream 搜索三类真实源延迟与 `get_series` 体量（P2 观察）。

---

## 11. 变更记录

| 版本 | 日期 | 内容 |
| --- | --- | --- |
| v0.1 | 2026-12-25 | 评审初稿：L1 观看记录/续播契约、vod 轨映射、音频轨去重、L2 点播源五处修订、分期、门禁与 D1–D10。仅设计。 |
| v0.2 | 2026-12-25 | 按评审修完 3 P0 / 5 P1 / 5 P2：首写改 `PlayerView` 挂载边沿 + `playerContext.startMs`；upsert 字段 × 事件矩阵与 `plays` 幂等、`endedAt` 复位、`finished?`；`close()` 500ms 上限 + `endedSentFor`；vod 卡时间窗 15min 保底 / 4h 上限；音频轨断言盘点与「不改写入结构只改消费口径」措辞；vodhub 配置边界；`total` 语义、key 单测表、详情续播位、`resolve` 入参定参、真机补 3 条；D1–D10 写入 §10。旧稿 `docs/design-vod-source-crawl-2026-12-17.md` 文首加 supersede 注（§5 命令落点由本稿 §5.2 R1 取代）。仅文档，未改源码。 |
| v0.3 | 2026-12-25 | 用户指示：**D10 的 7 条 `source_vod_*` 路由断言改落 `windows-shell/src/main.rs` `#[cfg(test)] mod tests` 单测 `source_vod_commands_are_routed`**（`include_str!("main.rs")` 取路由区、逐名恰好 1 臂、总数 === 7、均不在 `SHARED_COMMANDS`），`probe:win` 不加该断言；§5.2 R1、§6 #7、§7 P2b、§8、§10 D10 同步。D1–D3 专项复评待定（`vod-recheck-d1-d3.md`），P1a 授权暂停。仅文档，未改源码。 |
| v0.4 | 2026-12-25 | 用户「D1–D3 按最稳妥的来」→ 三项均采 `vod-recheck-d1-d3.md` 乙案：**D1′** P1 立即做 / P2 过闸再授权 / **X1′** 起播入口显式声明 `watch`（`PlayerContext.watch`，`PlayerView` 仅 `vod` 才写，直播/音频/未判型/外置不写，5 个起播点对照表）；**D2′** **K1** http key 保留 query（+2 行单测）、**K2** `watch_history` 只存 `vod` 且 `watch_progress_save` 去掉 `kind` 入参、**K3** P1c 补「清空全部」入口；**D3′** `d-progress` aria 改「时段进度」、`finished` 窗内文案「已看完 · 再点从头播」并记已知不一致、轨道可见进度列 P3 备选；§1/§2(G11)/§3.1–§3.4/§4.1/§4.3/§4.4/§5.2 R5/§5.5/§6(#10)/§7/§8(17 条真机)/§9(#8–#10)/§10 同步；D4–D10 与 v0.3 的 D10 路由断言修订保留。仅文档，未改源码。 |
| v0.5 | 2026-12-25 | 用户「D10 那 7 条命令先跑一遍，看断言通不通」→ 临时加 7 条桩臂 + 断言实跑，暴露两处规格缺陷并加固：**① 自引用锚点**（断言源码含 `match name.as_str() {`，全文 `rfind` 命中测试自身 → 改为先在 `rfind(\"#[cfg(test)]\")` 处截断正文）；**② 字面量计数误报**（改为按行取 `"source_vod_` 开头的臂名、排序后与 7 条常量逐项相等，并加锚点唯一性两条断言）；**③ 测试目标名**（包只有 bin `fluxhub`，`--lib` 报 `no library targets found` → 全部改 `cargo test --offline --bin fluxhub …`）。实测：正向绿；删臂/多臂/重复臂三组红且失败指向断言；臂体带 `"source_vod_` 字面量旧写法会假红、新写法仍绿；桩臂验证后已还原（`main.rs` SHA 未变 `7A76B676…045FB`）。§5.2 R1、§7 P2b、§8 #5 同步；新增 `design/windows/vod-recheck-d10.md`。仅文档 + 已验证还原的临时探针，仓库仍 0.6.92 基线。 |
| v0.6 | 2026-12-25 | 用户「借鉴网络上其他类似软件设计好的…对点播进一步优化」→ 新增 `design/windows/vod-benchmark.md`（Jellyfin / Plex / Kodi / Trakt / mpv 对照与来源）并落 5 条：**D6′** 完成阈值 95%→90%；**D11** 轨道只画可续播/已看完（误触不上轨）；**D12** `plays`=已看完次数（修「单次看完 plays=2」歧义）；**D13** mpv watch-later 核对（`--no-config` 已阻断）+ 显式 `--no-resume-playback` + 切集 `loadfile -1 start=` 规约；**D14** P2c「下一集」；§3.2/§3.3/§3.5/§4.1/§5.5/§6(#11–#13)/§7/§8(19 条真机 + `player.rs` 单测)/§9(#11–#12)/§10 同步；**§10.1 登记不采纳 5 条及理由**（片长<300s 不记、5%/180s 续播门槛、Trakt 80%、看完移出继续观看、固定间隔上报），头部状态行同步点名。仅文档，未改源码。 |
| v0.7 | 2026-12-25 | **落地记录（不改设计正文）**：P1a/P1b/P1c 按 v0.6 实施并随 **0.6.93** 用户级覆盖安装；真机矩阵 §8 **19 条全过**（连同测试列表就绪共 **20/20 PASS**，脚本 `.workbuddy/tmp/vod-p1-verify/verify.py`、证据 `docs/ui-audit-0.6.41/verify-0.6.93/`、报告 `docs/p1-verify-2026-12-25.md`、说明 `docs/change-note-2026-12-25-0.6.93.md`）；静态门禁 `probe:win` 201/0、`host_contract_gate` 23、`chrono_gate` 11、windows-shell `mpv` 5/5。两处实施口径留档：**D8 换台（`player_cmd load`）不产生新 `audio_session` 会话边沿**（0.6.89 既有行为，本轮未改；起播会话仍在、关闭时补 `endedAt`）；**Qt6 壳不识别 `start_ms`**（Windows `--start` / Linux 壳 `loadfile … start=` 已支持）。**P2 未启动**（仍按 §7 闸门，待真实 Xtream/LibreTV 源探活与三类搜索跑通）。 |
| v0.8 | 2026-12-25 | **P2 开场闸门进展（不改设计正文）**：LibreTV 侧已用公开真实源实测通过（`api.ffzyapi.com`：探活 40 条 / total 99835 / ~2.5–3.1s，`search 开心` 命中 2 条）。Xtream 侧无真实账号（公开 mock 端点超时，不采用泄露凭据），用户选「方案 2」：自建 Xtream 兼容本地服务（`.workbuddy/tmp/xtream-mock/server.py`，副本 `verify-0.6.93/p2-xtream-mock-server.py`）跑协议与体量——live 10000 / vod 12000 / series 5000，`get_series` 2,325,573 B（2.22 MiB）、解析 99 ms，三类 `search` 各 675 命中 / 0.66–0.70 s·次（每次拉三份全量共 ~8.46 MiB），`get_episodes`（16 集）/ 剧集 `resolve_play` / `get_meta` 全通；仅闸门测试加 `VOD_GATE_ALLOW_PRIVATE=1` 放行回环（产品 `allow_private=false` 未改）+ 协议链三步，**产品代码零改动**。报告 `docs/p2-gate-xtream-mock-2026-12-25.md`。**缺口**：真实 Xtream 服务端差异（字段漂移/超时限流/压缩/真实体量）未验；P2 能否开工待用户拍板。 |
| v0.9 | 2026-12-25 | **P2 改进点先落地（仅 `s4_sources.rs` + `s4_gate.rs`；mock 未动，vodhub/命令表/前端未动）**：① `get_series` 体量守卫 `XTREAM_SERIES_MAX_BYTES = 8 MiB`（解析前比字节，超限 `SourceError::Parse`→`E_SOURCE_PARSE`，不静默截断/不降级空片单/不写缓存）；② `XtreamSource` 三类列表短缓存 `XTREAM_LIST_CACHE_TTL = 60 s`（`list_cache` 存 `items/total/rejected`，`pub list_cache_ttl` 可禁用/单测改写），`search` 三类扫描/翻页/`get_stream` 命中即 0 HTTP。单测 `xtream_get_series_oversize_is_rejected_not_silently_truncated`、`xtream_list_cache_serves_search_within_ttl_and_refetches_after_expiry`，`s4_gate xtream` **9/9 绿**；同一 mock 复跑闸门（`verify-0.6.93/p2-gate-xtream-mock-after.log`）：`search` × 3 660–698 ms → **47 ms**（0 次 HTTP），闸门整体 2.84 s → **0.93 s**，其余读数一致；报告 `docs/p2-gate-xtream-mock-2026-12-25.md` 增「改进落地」节。**P2 仍未正式开工**。 |
| v0.10 | 2026-12-25 | **P2a 前置落地（R2 + R3；未动 vodhub / 7 条 source_vod_* / 前端）**：R2 三类搜索与两处改进点见 v0.9。**R3 `play_open.headers`**——Windows `player.rs`：`parse_play_headers`（≤16 条、name 仅 `[A-Za-z0-9-]` 且非空、value 禁 CR/LF/逗号/NUL、缺省/null 为空；**任一非法整次拒绝**、错误只点 `headers[i].name/value` 不回显值、`elog` 只记条数+字段名）→ `mpv_header_args`（UA 大小写不敏感 → `--user-agent=` 覆盖默认 UA，其余合并单个独立 argv `--http-header-fields=K: V,K2: V2`，位于 `--` 之前；空不追加）→ 内嵌 `start_mpv` 与外置两条启动路径 + `Player.headers` 供 `player_cmd load` 沿用；中继 `relay.rs`：`relay_header_args`（UA→`-user_agent`，其余单个 `-headers` CRLF 结尾）+ `relay_ffmpeg_args_with_headers`（插在 `-i` 前）+ `relay_url_for_with_headers`（会话复用加 headers 相等条件）+ `resolve_play_url(.., headers)` 两层；**Linux 壳** `webview.rs` `play_open` 对非空 `headers` 直接拒绝（「当前壳不支持播放请求头」）。口径说明：mpv 把 UA 放进 `--http-header-fields` 会与默认 UA 并存 → UA 走 `--user-agent`（真实 mpv v0.42.0/ffmpeg 回显探针证实单条 UA + 自定义头，证据 `verify-0.6.93/p2a-header-probe.log`、报告 `docs/p2a-2026-12-25.md`）。门禁：`player::` 20/20（+3）、`relay::` 10/10（+1）、全量 windows-shell 340 passed/1 既有偶发（单跑过）/12 ignored、`s4_gate xtream` 9/9。P2b/P2c 未动。 |
| v0.11 | 2026-12-25 | **P2b 落地记录（vodhub 内核 + 壳侧 7 条命令；未动 VodHub 页面 / 导航）**：新增 `src-tauri/src/plugins/vodhub.rs`（配置 schema `VodHubConfig{sources,discovery,dismissed,probe,dedup,limits}` + `parse_config/validate_config` 整份拒收（品牌/范围/正则编译/≤32 KiB）；去重键 `source_key/series_key/episode_key`；`discover`（subscribe_json 去重+dismissed+幂等 / cms_home 默认或自定义正则 / 失败进 errors）；`probe_one`（复用 `list()` 首屏，空列表 `E_SOURCE_NO_RESULT`，tvbox `E_SOURCE_INCOMPATIBLE`）；`VodHub{commit（坏源保护、全失败片库不变、幂等、改址失效）/list（Xtream 省略 category 取 vod）/search（跨源带 sourceId、不合并、单源失败进 errors 全失败 Err）/detail（Xtream 剧集 `get_series_info` meta + 分集排序；电影无分集；LibreTV 列表兜底）/resolve（R4 `target.type=item|episode`，`episode_to_item`）}`）；`s4_sources.rs` `get_meta` 对 `xtream-series-*` 改走 `get_series_info`（+1 单测，xtream 10/10）；壳侧 `windows-shell/src/net_transport.rs` 7 条 `source_vod_*`（读 `plugin_config(com.acme.vodhub)` 校验、`Mutex<VodHub>` 进程内片库投影、`WinHttpTransport(allow_private=false)` 固定拒绝内网、探活按 `concurrency` 分片 scoped 线程每源独立 transport、`elog` 不记凭据）；`main.rs` 7 条单行路由臂 + 单测 `source_vod_commands_are_routed`（§5.2 R1 规格；均不在 `SHARED_COMMANDS`）；`src/lib/bridge/index.ts` 预览 mock 对 `source_vod_*` 明确报错；`scripts/probe-windows-contract.mjs` 同步 P2a `relay_url_for_with_headers(&resolved,true,headers)` 断言。门禁：`vodhub_gate` 14/14、`s4_gate xtream` 10/10、`source_vod_commands_are_routed` 1/1、windows-shell 全量 342 passed/0/12 ignored（另加 1 条 `#[ignore]` 实测 → 341 passed/1 既有偶发 `fluxdown::real_hls_*` 同轮交替/13 ignored）、`npm run check`、`probe:win` 201/0、`probe:playlist` ALL PASS、`host_contract_gate` 23、`chrono_gate` 11；本地 Xtream mock 实测 1 passed（probe 默认策略拒绝回环 E_SOURCE_NETWORK；放行后 ok 10000 条 246ms；commit；list vod 12000；search 675（250/300/125）；detail 剧集 16 集有序；episode resolve series 直链+UA；电影详情 year 2024；全链 1087ms），日志 `docs/ui-audit-0.6.41/verify-0.6.93/p2b-flow-local-mock.log`、报告 `docs/p2b-2026-12-25.md`。**P2c 未动**。 |
| v0.12 | 2026-12-25 | **P2c 落地记录（点播页；不改设计正文）**：新增 `src/lib/stores/vodStore.ts`（7 条 `source_vod_*` + `plugin_config_get/set` 封装、配置默认/归一/校验镜像 `vodhub::validate_config`、≤32 KiB、纯函数 `vodNextEpisode`/`vodWatchForEpisode`/`vodWatchForMovie`/`vodWatchProgressText`；不引用 `sourceStore`/`source_config_*`）、`src/lib/components/VodHub.svelte`（页头/HUD/分段「片库·观看记录」/海报网格/四类空态；配置抽屉：源列表/发现源/探活入库/高级 JSON；详情抽屉：电影与分集、主按钮 `继续播放/从头重播/播放/下一集`（D14 新 `episodeId`、`startMs 0`）；起播链 R5 `resolveVodTarget→setPlayerContext(watch:vod,source:vodhub,…)→play_open{embedded:true,relay:false,headers?,start_ms?}`；观看记录分段 续播/从头重播/移除/清空二次确认）；`src/App.svelte` 导航接线（`ViewId 'vod'`、`NAV` 观看组「点播」`film`、`META.vod`、`WIDE_VIEWS` 含/`PHONE_TABS` 不含、主区 `<VodHub />`）；`scripts/probe-windows-contract.mjs` +6 条断言 → **207/0**；Rust 侧零改动。验收中发现并修：① 探活错误码重复前缀（`errText` 归一：壳侧 message 已带 `E_SOURCE_*: ` 前缀不再重拼）；② 入库成功自动收起配置抽屉（否则主页 notice 不显示且挡住片库）。**真机 26/26 PASS**（安装版 0.6.94；脚本 `.workbuddy/tmp/vod-p2c-verify/verify.py`、结果 `docs/ui-audit-0.6.41/verify-0.6.94/p2c-result.json`、日志 `p2c-run.log`、截图 `01…24/99/pv01…05`；报告 `docs/p2c-2026-12-25.md`、说明 `docs/change-note-2026-12-25-0.6.94.md`）：方法 = 探活先走真壳（本地 8781 mock 按固定 `allow_private=false` 返回 `E_SOURCE_NETWORK`，UI 如实显示、片库不变；验证路由臂端到端与错误路径）+ 其余 `source_vod_*` 在 `window.chrome.webview.postMessage` 页面层回放 P2b 同形回包（`play_open` 只观测转发，真 mpv 播本地 mp4、观看记录/配置真落 SQLite）；覆盖 配置校验/保存落库→探活→入库→浏览(电影/剧集)→搜索→详情→起播(play_open headers/无 start_ms)→时间轴 vod 轨→续播(start_ms=记录位)→D14 下一集(新 ep1→ep2 记录不串集)→第 2 集续播→观看记录列表/续播/从头重播/移除/清空二次确认→JSON 超限；预览冒烟 13/13。产物 MSI `EF405F83…C60ADE`（101.89 MiB）、exe `76C7424A…F6179DC9`（30,601,501 B、FileVersion 0.6.94）；收尾清 `watch_history`/`plugin_config(com.acme.vodhub)`/User 调试变量，Explorer 正常重启（PID 34352，`setup ready`，9222 关闭）。 |
| v0.13 | 2026-12-26 | **P3 备选「轨道可见进度列」落地（D3′）**：`homeFeed.ts` `vodCards` 按观看记录写 `RailCard.progress`（已看完 100 / 有 durationMs 按 positionMs÷durationMs / 时长未知 0 不画），`ChronoRail.svelte` 卡片顶边 2px `--warning` 细线 `.c-watch` + `watchProgressPct()` + title 追加「已看 N%」；不改 `RailCard` 结构与 `c-progress` 时段条；`probe:win` 新增 1 条断言（227/0）。 |
