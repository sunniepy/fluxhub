# FluxHub · 点播设计稿（`design/windows/vod.md` v0.1）评审意见

> 评审对象：`design/windows/vod.md` v0.1 评审稿（350 行 / 35632 B，SHA-256 `3BB0C2E979A936C20B4883B00C6A8D36E8A869E1B132EBBF564C15517F408222`）
> 评审日期：2026-12-25　｜　评审性质：静态设计评审（**未实施、未改源码、未升版、未构建**）
> 评审方法：逐条核对设计稿声称的落点与 0.6.92 真实源码、门禁断言、`audio_session` / `player.rs` / `homeFeed.ts` / `ChronoRail.svelte` / `s4_sources.rs` 实况；重算设计稿哈希确认评审对象未被改动。
> **后续状态（2026-12-25 晚）**：D1–D3 经二轮专项复评（`vod-recheck-d1-d3.md`）后由用户拍板为 **D1′/D2′/D3′**，已写入 `vod.md` v0.4 §10（D4–D10 维持）；§6 决策表保留 v0.1 原文备查。

---

## 1. 评审结论

**设计方向：通过（ship for 方向）。　进入实施：不通过（no-ship for 实施）。**

定位（L1 观看记录与续播先行、L2 点播源随后并修订 2026-12-17 稿）、八条差距（G1–G10）与源码实况逐条对得上、`watch_history` 选型（kv 而非 `history` 表）理由成立、L2 对旧稿的五点修订（联网命令落壳侧、Xtream `search` 只搜 live、headers 透传、分集适配、与 L1 打通）均为核实过的真问题。

但 v0.1 有 **3 条 P0（照此实施必然丢数据或写不出正确代码）、5 条 P1（导致返工或口径不可验收）、5 条 P2**，且 §10 的 D1–D10 尚未拍板。要求先出 v0.2 修完 P0/P1、把 D1–D10 写成定稿，再复评；**本评审不授权任何代码改动**。
>
> **2026-12-25 用户已拍板：D1–D10 全部十条均采纳评审建议值**（见 §6）；v0.2 修订定稿见 `design/windows/vod.md`（385 行 / 40287 B / SHA-256 `50651DE0…9EDE`），复评结论见 `design/windows/vod-recheck.md`（通过，授权 P1a）。

---

## 2. 评审范围与基线核对

| 核对项 | 结论 |
| --- | --- |
| 被评审稿 | `design/windows/vod.md` 350 行 / 35632 B / SHA-256 `3BB0C2E9…08222`，评审期间未改动 |
| 源码基线 | 0.6.92 还原态：`homeFeed.ts` 291 行、`ChronoRail.svelte` 1244 行、`audio_session.rs` 77 行 |
| `vodCards` 现状 | `homeFeed.ts:170-177` 仅 1 张卡、`start=now`、`end=now+FOCUS_STEP_MS`、`progress: 0`、label「最近播放 · 时段未知」；与 G1 一致 |
| `audioCards` 现状 | `homeFeed.ts:210-239`：`AUDIO_KIND_LABEL` 含 `live: 直播 / audio: 音频 / vod: 点播`，`audioCards` 不按 kind 过滤；与 G4 一致 |
| 会话落盘 | `audio_session.rs:14-28` `kind_of` 三值；`host_api.rs:3186` `AUDIO_SESSION_CAP = 50`；`:3312-3319` `audio_session_recent` 默认 10 钳 1..50；与 §3.1 / §4.4 一致 |
| `play_open` 参数 | `player.rs:1440-1448` 只读 `relay/embedded/title`（`path/engine` 在前）；无 `start_ms`、无 `headers`；与 G3 / G9 一致 |
| `player:track` | `player.rs:1842-1850` 载荷含 `title/url/relay*`；与 R5 / §3.4 切集规则衔接成立 |
| Xtream search | `s4_sources.rs:370-397` → `list(category: None)` → `:344-347` `_ => (Live, "get_live_streams")`；**只搜直播，R2 属实** |
| 网络命令落点 | `windows-shell/src/main.rs:241-251` 仅壳侧路由 `source_discover/source_refresh`；`SHARED_COMMANDS`（`host_api.rs:64-138`）无 `source_*` 联网命令；R1 属实 |
| 库表 | `storage.rs:62-67` `favorite/history` 仅 DDL；`:71` `MIGRATIONS` 仅 V1；`:1350/1504/1534` 断言阅读进度不写 `history`；与 §3.1 一致 |
| 共享命令门禁 | `host_contract_gate.rs:157-172` 只校验 Tauri 三个命令名 + Windows 壳经 `dispatch_shared`；`:400-416` 禁第二份命令表；新 `watch_*` 走共享表可被既有门禁覆盖。**但壳侧 `source_vod_*` 不在任何既有断言射程内**（见 P0-1） |

---

## 3. 问题清单

### P0 · 必须先修（照此实施会丢数据或写错代码）

**P0-1　§3.4：首次打开的「写入边沿 = `player:opened`」在 `PlayerView` 里收不到**
- 真实时序：`play_open` 成功后壳 emit `player:opened`（`player.rs:1727-1739`）→ `App.svelte` 收到后切到播放页并挂载 `PlayerView` → `PlayerView.onMount` 才订阅 `bridge.onNativeEvent`（`PlayerView.svelte:762-770`）。`player:opened` 在 `PlayerView` 挂载**之前**就已发出，该组件根本收不到这条事件（现有 `PlayerView` 的订阅分支只有 `player:state / fullscreen / bilingual / first_frame / track / eof / error`，没有 `opened`；首屏靠 `playerContext` 的 `ctx.url / urlProp`）。
- 影响：照稿子写，第一条观看记录永远不建立，直到 5 秒节流写或挂载后的 `player:state` 才创建——`startedAt` 偏移、暂停在 0 秒的起播也可能一条都没有；`startMs` 续播时初始 position 写入更会丢。
- 修订要求：把 §3.4 首条边沿改为「**`PlayerView` 挂载即写**」：用 `ctx.title / ctx.url`（`activeUrl`）与 `playerContext` 里的本次起播位置（`startMs ?? 0`）立刻 `watch_progress_save(ended:false)`；`player:opened` 仅保留给 `ChronoRail`（非播放页）与 `App` 用。并在验收里加「起播后立即退出（<5s）」仍有一条记录的用例。

**P0-2　§3.3 / §3.4：upsert 字段更新矩阵缺失，`plays` 会重复计数、`endedAt` 不会复位**
- v0.1 §3.3 写「`ended:true` 时写 `endedAt = now` 并把 `plays+1`」。真实调用链里 `player:eof` 之后还有 `close()/onDestroy` 的 `ended:true`（§3.4 两条边沿都会走到），一次播放会 `plays+1` 两次；续播再打开时 `ended:false` 若不把旧 `endedAt` 复位为 `null`，时间轴会把「进行中」当「已结束」、卡窗停在旧时段。
- 修订要求：§3.3 补一张**字段 × 事件更新矩阵**，至少明确：`ended:true` 仅当旧 `endedAt === null` 时 `plays+1`（幂等）；`ended:false` 必须清 `endedAt = null`；`endedAt = now` 只在 `ended:true` 时写；`startedAt` 只在新插入时写，`lastStartedAt` 在 `ended:false` 且旧 `endedAt !== null`（新一次观看开始）时写；`title/url` 仅非空覆盖；`durationMs` 未知保留旧值、`positionMs` 钳制。单测逐项锁。

**P0-3　§5.2 R1 与旧稿冲突未显式作废；壳侧 7 条命令无任何门禁覆盖**
- 旧稿 `docs/design-vod-source-crawl-2026-12-17.md` §5 写「全部进共享命令表与三壳分发」（第 105 行）。v0.1 §5.2 R1 改成壳侧命令，但只在文中一句「旧稿 §5 该句作废」——旧稿正文没改，实施者按旧稿注册会与 R1 打架；同时 `host_contract_gate` 只校验 `SHARED_COMMANDS` 与三个 Tauri 命令名（`host_contract_gate.rs:157-172, 400-416`），壳侧 `source_vod_*` 拼错/漏路由**没有任何静态断言能发现**，只会在真机报「命令不存在」。
- 修订要求：① 在旧稿文首加一行 supersede 注（指向 `design/windows/vod.md` §5.2）并在 v0.2 变更记录登记；② §8 补一条 `probe:win` 断言：`VodHub.svelte`/`vodStore.ts` 调用到的 `source_vod_*` 命令名逐一出现在 `windows-shell/src/main.rs` 的 `match name.as_str()` 分支中（与 `epg_fetch`/`source_discover` 的现况对齐），至少 7 条全列。

### P1 · 会导致返工或口径不可验收

**P1-1　§4.1 / D8：短会话卡片宽度无保底，既看不见也点不中**
- v0.1 §4.1 暂定 `start_ts = lastStartedAt, end_ts = endedAt`。4h 视口下 40 秒试看会话的卡宽 = `40s / 240min × 轨宽`，约 2–4px；0.6.89 验收已实测 15min 保守窗口只有约 31.75px 宽、文字已不渲染。观看记录里「点开看两眼就关」是高频形态。
- 修订要求：`end_ts` 统一为 `max(endedAt ?? now + FOCUS_STEP_MS, lastStartedAt + FOCUS_STEP_MS)`，再以 `lastStartedAt + 4h` 截顶（防止暂停挂着 3 小时把卡拉成半屏）；进行中 = `lastStartedAt .. now + FOCUS_STEP_MS`（与 `audioCards` 既有口径一致）；`label` 注「时段按会话墙钟」；`probe:win` 加 1 条断言锁「vod 卡 `end_ts − start_ts ≥ FOCUS_STEP_MS`」的构造式，真机加 1 条 40s 用例。

**P1-2　§3.4：`close()` 里 `await watch_progress_save` 无上限，可能卡住关闭；`onDestroy` 兜底会二次 `ended`**
- 若宿主 `with_db` 正被其它写入占用或命令失败挂起，`close()` 先 `await` 再 `stop` 会把「关闭播放页」拖住；`onDestroy` 再补一次 fire-and-forget 的 `ended:true`，与 P0-2 的 `plays` 幂等直接相关。
- 修订要求：`close()` 用 `Promise.race([save, 500ms 超时])` 再 `stop`，超时只记日志；前端维护 `endedSentFor: url` 标记，同一次会话的 `ended` 只发一次；`onDestroy` 仅在未发送过时兜底。验收加「关闭播放页 ≤1s 返回」与「一次播放 `plays` 只 +1」。

**P1-3　§3.5 / D6：时长未知（`durationMs = 0`）时「看完」无法判定，eof 场景会立刻再 eof**
- v0.1 把 `finished` 只定义为「`durationMs>0` 且 position ≥95%」。直播/某些流式 mp4 拿不到时长时，用户看到 eof 后 `ended:true` 写入 `position = durationMs || position`（时长仍 0、position 停在片尾），下次点开 `resumeMs` 判 `positionMs ≥ 5000` → 从片尾续播 → 起播即 eof。
- 修订要求：`watch_progress_save` 可接受 `finished?: boolean`（前端在 `player:eof` 边沿传 `true`，其余传缺省）；宿主存 `finished = 入参 || (durationMs>0 && position ≥ 95%)`，且**不**编造 `durationMs`；`resumeMs` 规则加一条「`finished === true` → 0」。

**P1-4　§4.4：音频轨过滤的连带影响未核对，且「不改 audio_session 结构」与「改消费口径」表述混用**
- 过滤后 `audioCards` 只看到 `kind==='audio'`：`labels.audio` 现在叫「播放记录」、卡标题「收听 · …」——标签是否顺手改「收听记录」未定；更要紧的是 `probe:win` 现有断言与 0.6.92 验收脚本里是否有依赖「audio 轨出现 vod/live 会话卡」的条目，v0.1 没盘点。另 §1 非目标写「不改 `audio_session` 既有结构」，实际要改的是**读取口径**（哪些 kind 渲染到哪条轨），措辞需拆开。
- 修订要求：v0.2 前 grep `scripts/probe-windows-contract.mjs` 与验收脚本中 `audioCards / AUDIO_KIND_LABEL / 收听` 相关断言并列出处置（保留/改写/上调 `MIN_CHECKS`）；非目标改写为「不改 `audio_session` 写入结构与命令契约，只改消费口径」；把「升级后 vod 轨暂空、音频轨不再显示 vod/live 卡」写入变更说明。

**P1-5　§5.5：点播页配置与直播源管理（`sourceStore / source_config_*`）的边界未写**
- 直播源爬取已有一套 `source_config_get/set`、`source_candidate_dismiss/rollback/refresh_pause/resume`、`SourceManager.svelte`、健康与回滚模型。v0.1 §5.5 只说「源列表表单」，实施者很可能去复用 `sourceStore`，把两套配置写串（`source_config_*` 是直播源爬取配置，vodhub 用 `plugin_config` 的 `com.acme.vodhub`）。
- 修订要求：§5.5 明确「vodhub 配置完全独立于 `sourceStore/source_config_*`，不复用其健康、回滚、刷新控制；只复用 `plugin_config_get/set`」；`probe:win` 加 1 条断言：`VodHub.svelte/vodStore.ts` 不引用 `source_config_` 与 `sourceStore`。

### P2 · 表述与可执行性

| # | 位置 | 问题 | 建议 |
| --- | --- | --- | --- |
| P2-1 | §3.3 | `watch_history_recent` 返回 `total` 未定义是过滤后条数还是全量；`kind` 过滤后 `limit` 截断顺序未写 | 写明：先按 `kind` 过滤再 `updatedAt` 倒序、`limit` 截断，`total` = 过滤后总条数 |
| P2-2 | §3.2 key 归一 | 只给了规则文字，没给单测用例表 | 列 6 条用例：Windows 反斜杠/大小写、带 `?token`/`#t=10` 的 URL、`vodhub::{sourceId}::{episodeId}`、空 `episodeId` 回落 `seriesId`、同一文件两次归一相同、不同源同 id 不合并 |
| P2-3 | §4.3 | 详情对 vod 卡没有写「续播位置」展示位（只有 `label`）；`▶继续观看` 冻结不动的前提要写清 | 详情 `d-meta` 行追加「续播 12:34 / 已看完」，不改 `BADGE` |
| P2-4 | §5.3 | `source_vod_resolve` 入参写 `item|episode` 两种形状，没给判别字段 | 定死：`{pluginId, sourceId, target:{kind:'item'|'episode', …}}` 或统一 `item` 由前端适配；v0.2 二选一 |
| P2-5 | §8 真机矩阵 | 缺「升级后首次启动 vod 轨回落演示 + 页头提示」与「P2 清空观看记录二次确认」两条用例 | 补进矩阵 |

---

## 4. 硬约束逐条核对（v0.1 §6）

| # | 约束 | 核对结论 |
| --- | --- | --- |
| 1 | 几何/BADGE 冻结、`chrono_gate` 全过 | ✅ 只改映射不改常量；但 §4.1 `end_ts` 暂定值使卡片可能不可交互（并入 P1-1） |
| 2 | 不新增第二个时钟 | ✅ `player:state` 既有 10Hz + 普通变量节流；`watchStore` 无 `setInterval`；需断言之 |
| 3 | 不伪造成功 | ⚠️ 口径正确；`finished` 缺 eof 入参（P1-3）；`player:opened` 首写收不到（P0-1） |
| 4 | 禁 `clamp()`、令牌、`--fs-*` | ✅ 方向正确，实施时按现有 `probe:win:153` 断言执行 |
| 5 | 单份前端 / 断点 | ✅ 同 bundle；点播页两套断点口径待实施实测 |
| 6 | 默认行为不变 | ✅ 不自动播、不轮询；`voice.announcements.enabled=false` 不动 |
| 7 | 命令契约唯一来源 | ⚠️ `watch_*` 3 条进共享表成立；壳侧 `source_vod_*` 缺静态断言（P0-3） |
| 8 | 不新增表、不加迁移 | ✅ kv `watch_history`；`history/favorite/offline_media` 继续空置 |
| 9 | `plugin_config` ≤ 32 KiB | ✅ 校验拒收超限 |

**净结论**：9 条中 6 条成立，3 条需补口径（#1/#3/#7），无一条方向性错误。

---

## 5. 需求覆盖

| 差距 | v0.1 对应 | 覆盖 | 备注 |
| --- | --- | --- | --- |
| G1 点播轨单卡 | §3 + §4 | ✅ | 多条记录、合并、移除；几何保底待 P1-1 |
| G2 进度不落盘 | §3.3 + §3.4 | ⚠️ | 写入边沿首条错（P0-1）、`plays`/`endedAt` 矩阵缺（P0-2） |
| G3 无续播参数 | §3.5 | ⚠️ | 阈值与 eof/未知时长待 P1-3 |
| G4 音频轨混杂 | §4.4 | ⚠️ | 方向对；连带断言未盘点、措辞混用（P1-4） |
| G5 切集不分段 | §3.4 | ✅ | 切集前旧条 `ended`、新条另起 |
| G6 `history` 不可用 | §3.1 | ✅ | 选型 B 理由充分 |
| G7 点播源无命令入口 | §5.2–§5.3 | ✅ | R1 落壳侧成立，但需作废旧稿 + 断言（P0-3） |
| G8 Xtream 搜索只搜直播 | §5.2 R2 | ✅ | 真实、P2 阻断 |
| G9 headers 无处传 | §5.2 R3 | ✅ | 校验/脱敏/中继/拒绝起播写全 |
| G10 无点播页/导航 | §5.5 | ⚠️ | 配置边界未写（P1-5） |

---

## 6. D1–D10 评审建议（待用户拍板）

> 决策状态（2026-12-25 用户拍板）：**D1–D10 全部十条确认，均采纳下表「评审建议」值**；v0.2 已将其写入 §10「评审决策」，不再保留开放式决策。附加条件全部并入 v0.2 正文与 §8 门禁。

| 决策 | 评审建议 | 附加条件 |
| --- | --- | --- |
| **D1** 范围与顺序 | **两期都做，P1 先行** | P1 先出独立版本与真机证据，再授权 P2 |
| **D2** 存储选型 | **kv `watch_history`**（`WATCH_HISTORY_CAP = 100`） | 不动 `audio_session` 写入结构；不迁移旧数据并写入变更说明 |
| **D3** 填充条语义 | **保持时间位置；观看进度只在 label/详情** | 不写 `RailCard.progress` 假值；不改 `progressPct()` |
| **D4** 音频轨过滤 | **只留 `kind==='audio'`** | 先盘点 `probe:win`/验收脚本相关断言；标签「播放记录」是否改「收听记录」在 v0.2 定 |
| **D5** 文案 | **卡标题保持「最近播放 · X」，轨标签改「观看记录」** | 详情 `d-meta` 补「续播 12:34 / 已看完」（P2-3） |
| **D6** 续播阈值 | **≥5s 且（时长未知 或 position ≤ duration−10s）；≥95% 或 `finished` 从头** | `watch_progress_save` 增 `finished?` 入参（P1-3） |
| **D7** 写入方 | **仅 `PlayerView`（内嵌）** | 首写改挂载边沿（P0-1）；`close()` 500ms 上限（P1-2）；外置不记录并写入变更说明 |
| **D8** 卡片时间窗 | **最小 `FOCUS_STEP_MS`(15min) 保底、上限 4h、进行中 `now+15min`** | `label` 注「时段按会话墙钟」；`probe:win` 锁构造式（P1-1） |
| **D9** `play_open.start_ms` 三壳 | **Windows + Linux 同轮，Qt6 壳文档标明未支持** | 续播真机验收以 Windows 为准；变更说明写明范围 |
| **D10** P2 壳侧命令 + 前置修复 | **接受：7 条壳侧、不进 `SHARED_COMMANDS`；Xtream `search` 三类 + `play_open.headers` 为阻断项** | 旧稿文首加 supersede 注；`probe:win` 加壳侧路由断言（P0-3） |

---

## 7. 实施前必须补齐的门禁与断言

1. `host_contract_gate`：`watch_progress_save / watch_history_recent / watch_history_remove` 在 `SHARED_COMMANDS` 与 `dispatch_shared` 同步；`shell_sources_do_not_hardcode_a_second_command_list` 不破；`chrono_gate` 保持 11/11；`s3_remote_gate` 6/6。
2. `host_api` 单测：upsert 合并矩阵（P0-2 全部字段）、`plays` 幂等、`endedAt` 复位、`finished` 判定（含 eof 入参）、cap 100 截断、remove/clear、`key` 归一 6 用例（P2-2）。
3. `probe:win`（基线 196/0 不回退）：3 条命令出现在 bridge mock；`ChronoRail` 的 `play_open` 含 `start_ms` 分支；vod 卡 `end_ts ≥ start_ts + FOCUS_STEP_MS` 且 ≤ `start+4h` 的构造式；`audioCards` 含 `kind === 'audio'` 过滤；无新增 `setInterval`、无 `clamp(`；P2 阶段：7 条 `source_vod_*` 均在 Windows 壳 `main.rs` 路由、`VodHub/vodStore` 不引用 `sourceStore/source_config_`。
4. 真机矩阵：v0.1 §8 全表 + P0-1「起播 <5s 即退出仍有记录」+ P1-2「关闭 ≤1s、`plays` 只 +1」+ P1-3「时长未知看到 eof 再开从头」+ P1-4「升级后 vod 轨演示兜底」+ P2「清空二次确认」；沿用 Explorer 启动链与既有截图目录口径。
5. P1 合计按大改动发布（升 patch）：`release.ps1` → 覆盖安装 → Explorer 启动核对 PID/`boot.log` → 变更说明。

---

## 8. 值得保留的设计决策（不因意见推翻）

- **L1 先行、L2 跟上**的分期与「为什么不反过来」的三条理由，避免两遍返工。
- **kv `watch_history` 而非启用 `history` 表**：避开 `item_id INTEGER`、迁移步、以及「阅读进度不写 history」断言的纠缠，与 D8 同构。
- **填充条只表达时间位置**：不让一根条同时承载「时间相位」与「观看进度」两个语义（D3）。
- **外置播放不写记录、`durationMs` 未知写 0**：与全项目「不伪造成功/不造时长」同口径。
- **L2 的五点修订**（R1–R5）全部是只读核实过的真问题，应原样带入 v0.2。
- **`watch_history_remove` 清空后轨回落演示并保留「演示」角标**：复用既有 D1 降级语义而不是造新空态。

---

## 9. v0.2 修订清单（按优先级）

| 序 | 动作 | 对应 |
| --- | --- | --- |
| 1 | 首次写入改为 `PlayerView` 挂载边沿（用 `ctx`/`playerContext`），补「<5s 退出」用例 | P0-1 |
| 2 | 补 upsert 字段 × 事件矩阵与幂等规则，`plays` 只 +1、`endedAt` 复位 | P0-2 |
| 3 | 旧稿文首加 supersede 注；`probe:win` 加壳侧 7 条路由断言 | P0-3 |
| 4 | §4.1 `end_ts` 定参：15min 保底 / 4h 上限 / 进行中 `now+15min`；加断言与 40s 真机用例 | P1-1 |
| 5 | `close()` 500ms 上限 + `endedSentFor` 去重 | P1-2 |
| 6 | `watch_progress_save` 增 `finished?`；`resumeMs` 加 `finished` 分支 | P1-3 |
| 7 | 盘点音频轨相关断言/验收条目；改写非目标措辞；变更说明登记升级变化 | P1-4 |
| 8 | 写明 vodhub 配置与 `sourceStore/source_config_*` 的边界 | P1-5 |
| 9 | 修 `total` 语义、key 单测表、详情续播位、`resolve` 入参判别、真机补两条 | P2-1~5 |
| 10 | §10 改名「评审决策」，写入 D1–D10 拍板结果；标题升 v0.2 并更新变更记录 | §6 |

---

## 10. 评审签字

| 项 | 状态 |
| --- | --- |
| 评审负责人 | 待用户指定（沿用既有设计评审稿惯例） |
| 设计方向 | **通过** |
| 决策状态 | **D1–D10 全部确认**（2026-12-25 用户拍板，全部采纳评审建议值） |
| 进入实施 | **不通过**，待 v0.2 修订稿完成后再评审一次 → 已复评：见 `design/windows/vod-recheck.md`（通过，授权 P1a） |
| 本轮代码改动 | **无**（仅新增 `design/windows/vod.md` 与本评审意见） |
