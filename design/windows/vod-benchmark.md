# 点播 · 同类软件对照与优化依据（v0.6 依据）

> 触发：用户 2026-12-25「借鉴网络上其他类似软件设计好的，证明是可行优秀的设计，进行对点播进一步优化」。
> 方法：查同类主流媒体库/播放器的**续播、看完判定、观看记录/继续观看**公开规则，逐条对照 `design/windows/vod.md` v0.5，只采纳「多家默认一致、且不破坏我们既有冻结契约」的做法；不采纳的写明理由。
> 取证时间：2026-12-25；源码核对基于本机 0.6.92（只读）。本文件**只做依据**，改动落点是 `vod.md` v0.6（D6′/D11–D14）。

## 1. 对照对象与来源

| 对象 | 规则摘要 | 来源 |
| --- | --- | --- |
| **Jellyfin**（服务端默认值，源码） | `MinResumePct = 5`（播放不足 5% 不更新播放态）、`MaxResumePct = 90`（**跨过 90% 即标已看并把进度重置回开头**）、`MinResumeDurationSeconds = 300`（片长 < 5 分钟不记播放态）；音频另有 `MinAudioResumePct = 10` / `MaxAudioResumePct = 90` | `ServerConfiguration.cs`（master）https://raw.githubusercontent.com/jellyfin/jellyfin/master/MediaBrowser.Model/Configuration/ServerConfiguration.cs |
| **Jellyfin**（行为说明） | 官方论坛版主：「默认看到 90% 即记为已完成，不喜欢可调高」；「Continue Watching 只放进行中，Next Up 放下一集」 | https://forum.jellyfin.org/t-strange-behavior?pid=22073 ；https://forum.jellyfin.org/t-does-next-up-behaviour-not-bother-anyone-else-or-am-i-missing-something?pid=4575 |
| **Plex** | 官方论坛版主：看过 90% 以上即算「watched」，**之后不再出现在 Continue Watching**（90% 是考虑片尾字幕的折中值）；Next Up 会接「最近看过的剧的下一集」 | https://forums.plex.tv/t/cannot-resume-a-movie-i-had-been-watching-for-over-90-minutes/817236/2 、/6 ；https://forums.plex.tv/t/does-next-up-behaviour-not-bother-anyone-else-or-am-i-missing-something?pid=4575 |
| **Kodi**（`advancedsettings.xml` 文档） | `playcountminimumpercent` 默认 **90**（≥90% 记已看；101 = 永不自动标已看）；`ignorepercentatend` 默认 **8**（最后 8% 内停止不建续播点）；`ignoresecondsatstart` 默认 **180**（开头 180s 内不建续播点）；并说明**同一片可同时「已看」与「进行中」**（重看时皮肤优先显示续播标记） | https://wiki.kodi.tv/index.php?diff=258789&oldid=253890&title=Advancedsettings.xml ；https://kodi.wiki/index.php?title=HOW-TO:Modify_automatic_watch_and_resume_points&diff=75388&oldid=75387 |
| **Trakt**（scrobble 规范） | `stop` 时进度 **> 80%** 记一次观看（scrobble）、**< 80%** 当暂停并保存续播位置；`start` 会清掉已有 playback progress（重新开始） | https://traktpy.readthedocs.io/en/latest/sourcecode/trakt/trakt.interfaces.scrobble.html （转述 Trakt API 规范）；Emby 社区转引 Trakt 80%：https://emby.media/community/topic/59731-trakt-at-what-does-the-plugin-mark-as-watched/ |
| **mpv**（手册 + 本机实测） | `--resume-playback` **默认 yes**（读 `watch_later` 的 `start` 恢复位置）；`--save-position-on-quit` 默认 no；**`--no-config` 会一并阻止加载 resume playback 文件**；`--start` 命令行优先于 watch later；`loadfile` 自 **0.38.0** 起为 `loadfile <url> [<flags> [<index> [<options>]]]`（带选项时第三参须 `-1`） | https://mpv.io/manual/stable （Watch Later / RESUMING PLAYBACK / `--no-config` / `--start`）；https://gitmemories.com/mpv-player/mpv/issues/17406 ；https://github.com/mpv-player/mpv/issues/13656 ；本机 `tools/mpv/mpv.exe --version` = **v0.42.0**、`--list-options` 实测 `--resume-playback Flag (default: yes)` / `--save-position-on-quit Flag (default: no)` |

## 2. 对照结论（采纳 5 条，不采纳 5 条）

### 2.1 采纳并落入 `vod.md` v0.6

| 编号 | 行业做法（来源） | 我们现状（v0.5） | v0.6 决定 |
| --- | --- | --- | --- |
| **B1** | 看完阈值 **90%**：Jellyfin `MaxResumePct=90`（跨过即标已看、进度回开头）、Plex >90% watched 且移出 Continue Watching、Kodi `playcountminimumpercent=90` 三家默认一致 | 我们取 95%（D6），比三家都严 | **D6′：95% → 90%**；`resumeMs` 的 ≥`0.95×duration` 同步改 `0.90`（片尾 10s 规则保留，短片仍由它兜底）；§9 记「长片尾字幕片会在字幕段判已看完」的已知点（Jellyfin 论坛同款抱怨） |
| **B2** | 「误触不产生继续观看」：Jellyfin `MinResumePct=5`（不足不更新播放态）、Kodi `ignoresecondsatstart`（开头若干秒不建续播点） | 任何记录都上轨：点开 3 秒误触也占一张卡（P0-1 首写） | **D11：轨道展示门槛** `resumeMs(item) > 0 \|\| finished === true`；误触仍落库（首写不回退），但**不上轨**。数值门槛沿用我们 D6 的 5s，不搬 Jellyfin 的 5%/300s 与 Kodi 的 180s（见 2.2） |
| **B3** | 「次数」只记看完：Kodi `playcount`、Trakt 每次 scrobble 一条历史、Jellyfin `PlayCount` 都按「看完」计；重看时 Kodi 允许**既 watched 又 in-progress**（`finished` 当进度、观看历史另存） | v0.2 矩阵：新插入 `plays=1`、`ended:true` 再 `+1` → **一次看完会变 2**；重看不回落也没有「看过」的历史量 | **D12：`plays` = 已看完次数**：新插入 `0`；仅当旧 `endedAt === null` 且本次 `finished` 为真时 `+1`（重复 `ended` 不加、中途退出不加）；重看中 `finished` 回落、`plays` 保留 |
| **B4** | mpv：`--resume-playback` 默认 yes；**`--no-config` 同时阻止 resume playback 文件**；`--start` 命令行优先；`loadfile` 带 options 需 `-1` 占位 | 内嵌/外置已带 `--no-config`（`player.rs:904`、`:1500`）→ 现网其实**已无** watch_later 干扰（此行是核对结论，不是新风险；原设想「watch_later 会打架」经手册核对不成立）；但无静态断言锁这两条，且切集 `EngineCommand::Load` 只能是 `["loadfile", url, "replace"]` | **D13**：两处启动参数**显式补 `--no-resume-playback`**（幂等双保险，防日后去掉 `--no-config`）+ `player.rs` 增 `include_str!` 单测锁 `--no-config`/`--no-resume-playback`；**切集带续播位**（P2 备用）规约 `["loadfile", url, "replace", "-1", "start=<秒>"]`（捆绑 mpv v0.42.0 已满足 ≥0.38 语法）；P1 切集 `startMs` 恒 0 不受影响 |
| **B5** | Jellyfin 把「进行中（Continue Watching）」与「下一集（Next Up）」分两套；Plex Continue Watching 会接最近看过的剧的下一集 | P2c 有剧集列表但无「下一集」概念 | **D14（仅 P2c）**：剧集详情当前集 `finished` 时主按钮变「下一集：{episodeLabel}」，以新 `episodeId`、`startMs: 0` 起播（不串集，R5）；P1 轨道不做 Next Up（`ChronoRail` 不消费 vodhub 数据） |

### 2.2 不采纳（附理由，避免以后又来一轮）

| 做法 | 来源 | 不采纳理由 |
| --- | --- | --- |
| 片长 < 300s 不记播放态 | Jellyfin `MinResumeDurationSeconds=300` | 那是媒体库防预告片/片花污染 Home；我们是本地播放器 + 「观看记录」轨，短视频也该留痕；且会破坏既有真机用例（20s 短片试看也要出现卡） |
| 续播门槛 5% / 开头 180s 不建续播点 | Jellyfin `MinResumePct=5`；Kodi `ignoresecondsatstart=180` | 对本地播放器过严：看 20s 长片就想续播（P1b 真机用例）会被误伤；只取其意图（B2），数值保留 D6 的 5s |
| 80% 即算看完 | Trakt scrobble | 面向远程账号的 scrobble 口径，比播放器激进；90% 是三家播放器默认且容忍片尾字幕 10% |
| 看完即从「继续观看」移除 / 自动清记录 | Jellyfin Continue Watching、Plex | 我们的 vod 轨是「观看记录」，已看完可回访（D3′ 文案「已看完 · 再点从头播」）；且徽标 `▶继续观看` 由冻结的 `BADGE` 决定，不为此动 `chronoModel` |
| 播放中固定间隔上报 | Jellyfin 客户端「每几秒上报」 | 我们已有 5s 节流 + 暂停翻转 + 四条边沿，同量级，不改（§9 风险 #2 已记） |

## 3. 落点索引（v0.6 改了哪几节）

- §3.2 样例 `plays: 0`；§3.3 `finished` 90%、`plays` 行重写 + D12 说明；
- §3.5 `resumeMs` 第 3 条 0.95→0.90、增 D13 引擎隔离/切集条目；
- §4.1 增「展示门槛（D11）」；§5.5 增「下一集（D14）」；
- §6 新增 #11（D12）/#12（D11）/#13（D13）；#3 文案 95%→90%；
- §7 P1a/P1b/P1c/P2c 行同步；§8 静态/单测/真机矩阵（17 → 19 条）+ 新增 `player.rs` 单测闸门；
- §9 新增 #11/#12；§10 决策表 D6→D6′、新增 D11–D14；§11 变更记录 v0.6。

## 4. 边界

- 本文件与 v0.6 均**只改设计文档**：未改任何源码、未升版、未构建；P1a 仍待用户下达。
- 外部来源为公开文档/论坛帖/源码；论坛版主说法标注为「论坛」而非官方规范，取它是因为与另两家的硬默认值一致（三方互证），不单凭一帖。
- mpv 行为已在**本机捆绑的 v0.42.0** 上以 `--list-options` 实测默认值，版本差异风险（0.38 前后 `loadfile` 语法）已在 D13 写明。
