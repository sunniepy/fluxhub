# 0.6.93 变更说明（2026-12-25）点播 P1：观看记录 / 续播 / 时间轴 vod 轨与详情

## 一、需求

按 `design/windows/vod.md` v0.6 落地 **点播 P1（P1a 数据层 + P1b 播放侧 + P1c 轨与详情）**，并按 §7「P1 合计一轮大改动，升 patch」走一轮 `release.ps1` + 用户级覆盖安装 + 真机验收（协议：矩阵 19 条全过才写文档）。

P1 做完的事：宿主 kv 记「看到哪了」（`watch_history`，不建表不迁移），内嵌播放页是唯一写入方且只在起播方显式声明 `watch: 'vod'` 时写；时间轴点播轨改读观看记录并支持续播、移除记录、清空全部；mpv 起播参数显式禁用 watch-later（D13）并支持 `start_ms` 续播位（D9）。**P2（7 条 `source_vod_*` + `VodHub` 页面）不在本轮，闸门仍按 §7 未开**。

## 二、P1a 数据层（`src-tauri/src/shell/host_api.rs`、`src/lib/bridge/index.ts`）

- 新常量 `WATCH_HISTORY_NS = "watch_history"` / `WATCH_HISTORY_KEY = "recent"` / `WATCH_HISTORY_CAP = 100`；单键 JSON 数组，按 `updatedAt` 丢最旧，**不建表、不改 schema**。
- `watch_key(url, source, episode_id, source_id, series_id)` 归一（§3.2 八行表）：http(s) 去 `#` 保留 query、scheme/host 小写；本地去 `?/#`、`\`→`/`、全小写；`sourceId` 前缀防跨源误合。
- 共享命令 3 条（进 `SHARED_COMMANDS` + `dispatch_shared`，三壳一致）：
  - `watch_progress_save`：唯一实现 `watch_save_at(args, now)`（`now` 可注入）；**无 `kind` 入参**，恒写 `vod`；`ended:false` 复位 `endedAt` 并在旧 `endedAt` 非空时刷新 `lastStartedAt`；`ended:true` 的 `endedAt = max(now, lastStartedAt)`；`plays` 仅在「旧 `endedAt === null` 且本次 `ended` 且 `finished`」+1（新插入即 `ended && finished` 记 1，D12）；`finished = 入参 || position ≥ 90% × duration`（D6′）；position 钳 `0..=i32::MAX`（更新已有旧条且 `durationMs>0` 时再钳到 `≤durationMs`），`durationMs ≤ 0` 保留旧值；title/source/… 非空才覆盖。
  - `watch_history_recent {limit?, kind?}`：过滤 → `updatedAt` 倒序 → limit（默认 20，钳 1..100），`total` = 过滤后总数。
  - `watch_history_remove {id?|all?}`：缺参/空 id/缺 url 均明确报错。
- 单测 8 条（`p1a_watch_*`）：key 归一表、upsert 字段×事件矩阵与 `plays` 语义、90% 阈值、钳位、recent 过滤排序与 `total`、cap 100 丢最旧、remove/clear 与空 url 拒绝、三命令进共享表且 `kind` 恒 `vod`。
- `src/lib/bridge/index.ts`：BrowserBridge 增 `previewWatch` 预览内存实现（`previewWatchSeq/previewWatchKey` 沿用宿主归一规则），预览模式可演示续播/移除/清空。

## 三、P1b 播放侧

**前端**
- `src/lib/stores/playerContext.ts`：`PlayerContext` 增 `startMs?: number`、`watch?: WatchKind`（`'vod' | 'none' | 'unknown'`，X1′），另预留 `source/sourceId/seriesId/episodeId/episodeLabel`（P2 透传）；`clearPlayerContext()` 一并清空。
- 新建 `src/lib/stores/watchStore.ts`：`watchHistory/watchLoaded`、`resumeMs()`（唯一续播口径：`finished`→0、`<5s`→0、`≥90%`→0、距片尾 `<10s`→0，否则 `positionMs`，D6′）、`watchKindForUrl()`（常见视频扩展名→`vod`，其余 `unknown` 不猜）、`loadWatchHistory(limit=30)`、`reportWatchProgress`（写后 fire-and-forget 重读，失败返回 null 不抛）、`removeWatchItem`、`clearWatchHistory`；**无定时器**。
- `src/lib/components/PlayerView.svelte`：普通变量 `watchVod/watchStarted/.../endedSentFor`（不在 10Hz 回调做响应式派发），守卫 `ctx.watch === 'vod'` 才写：
  - #1 挂载首写（带 `startMs`）→ #2 `player:state` 节流（位移 ≥5s 且间隔 ≥5s，或暂停翻转）→ #3 `player:eof`（`finished:true`，时长已知取片长）→ #4 `player:error`（未首写过不建记录）→ #5 `step()` 切集（旧条先 ended；新条按 `watchKindForUrl` 重判并写进行中）→ #6 `close()` 先 `Promise.race([ended 写入, 500ms])` 再 `stop`（P1-2）→ #7 `onDestroy` 仅未发过 ended 时兜底；`endedSentFor` 去重保证一次看完 `plays` 只 +1。
  - `player:track` 非 `step()` 分支（遥控换台等）：旧条 ended、新条按上下文声明重判；直播恢复切源处补 `startMs: 0`。
- 起播点 X1′：`ChronoRail.activate`（按 `target.track === 'vod' ? 'vod' : 'none'` 声明）、`DownloadPanel.playDone` → `'vod'`；`PlaylistImport.play` → 仅 embedded 时按 `watchKindForUrl(item.url)`；`channelSwitch.openItem`（仅 embedded 写上下文）/`loadIntoPlayer` → `'none'`（非内置不写上下文，避免 `embeddedPlayerOpen()` 误判）。

**Rust 壳**
- `windows-shell/src/player.rs`：新增 `mpv_start_arg(start_ms)`（>0 → `--start=<秒，3 位小数>`）；`play_open` 读 `start_ms`（缺省/≤0/非整数 = 从头）；内嵌 `start_mpv` 与外置启动都显式补 `--no-resume-playback`（D13，`--no-config` 之外的双保险），`--start` 放在 `--` 之前。单测 `embedded_mpv_disables_watch_later`（先 `rfind("#[cfg(test)]")` 截断、过滤注释行后数 `.arg("--no-resume-playback")` ≥2）与 `mpv_start_arg_formats_seconds_with_three_decimals`。
- Linux 壳：`webview.rs` 读 `start_ms` → `player_window::open(..., start_ms)` → 既有 `EngineCmd::Load { start_ms }`（loadfile 后 seek 到位；本机 Windows 环境不编译该模块，仅 rustfmt 解析校验）。**Qt6 壳仍不识别 `start_ms`**。

## 四、P1c 时间轴 vod 轨与详情

- `src/lib/stores/homeFeed.ts`：`HomeSource` 增 `startMs?`（仅 `resumeMs>0` 写）与 `watchId?`；重写 `vodCards(items, now, sources)`——只读 `kind === 'vod'` 且 url 非空 → **D11 展示门槛 `resumeMs>0 || finished`**（误触不上轨）→ `updatedAt` 倒序前 20；`id = vod-<id>`、标题 `最近播放 · <title>`、`start_ts = lastStartedAt || startedAt || updatedAt`、`end_ts = min(max(endedAt ?? now+15min, start+15min), start+4h)`（D8 时段窗）；详情文案 `观看记录 · 已看完 · 再点从头播` / `观看记录 · 进行中 · 时段按会话墙钟` / `观看记录 · 已看 42%` / `观看记录 · 已看 12:34`；导出 `fmtWatchDuration`。derived 依赖去掉 `lastPlayed`、加 `watchHistory`；`labels.vod = 有卡 ? '观看记录' : 'DEMO'`。
- `audioCards` 开头 `if ((it.kind ?? '') !== 'audio') return;`（§4.4：vod 归 vod 轨、live 不进时间轴；`audio_session` 仍照旧记录）。
- `src/lib/components/ChronoRail.svelte`：挂载与 `player:opened/eof/closed/error` 边沿 `loadWatchHistory()`（与 `loadAudioSessions` 并列，不新增定时器）；`activate()` 带续播位时 `play_open` 附 `start_ms`；详情 `d-meta` 增「续播 mm:ss」/「已看完 · 再点从头播」；`d-progress` 的 `aria-label` 改「**时段进度**」（D3′）；新增「移除记录」（`watch_history_remove {id}` → `已移除观看记录：…`）与「清空全部」（**K3 二次确认** `confirmClear`：首次只提示「再点一次『确认清空』…」，再点才清；activate / 加入意图 / 回到现在复位）；`.d-actions` 允许换行；帮助文案改「点播轨取观看记录」。
- `scripts/probe-windows-contract.mjs`：更新 derived 依赖串与 import 断言，新增 **5 条 P1 断言**（p1a 共享命令+kv 常量、p1b `PlayerView` 守卫/去重/close race 与 `player.rs` start_ms/`--no-resume-playback`、p1c `homeFeed` D11 与时段窗、p1c `ChronoRail` 续播/移除/清空/aria）→ **201/0**（原 196 + 5）。
- `src/lib/stores/channelSwitch.ts`：注释改 `watch === 'vod'`（避免探针 `!includes("watch: 'vod'")` 误命中注释）。

## 五、门禁与真机验收

- **构建门禁**（`release.ps1 -Bump patch -SkipInstall`，0.6.92 → 0.6.93）：`npm run check` PASS；`probe:win` **201 passed / 0 failed**；`probe:playlist` ALL PASS；`build:pet` 60 KiB；MSI 101.77 MiB。
- **Rust 侧门禁**（P1a/b/c 各轮已跑，代码与本版一致）：`host_contract_gate` **23/0**；`chrono_gate` **11/11**；`src-tauri --lib` P1a 8/8、全量单线程 **333 passed / 0 failed**；windows-shell `cargo test --bin fluxhub mpv` 5/5（含新增 2 条），全量单线程 **336 passed / 1 failed / 11 ignored**（失败项为既有的 `fluxdown::tests::real_hls_download_with_local_ffmpeg_completes` 本机回环偶发超时，单跑过，与本轮无关）。
- **安装版 0.6.93 真机矩阵 20/20 PASS**（19 条矩阵 + 测试列表就绪 S0；脚本 `.workbuddy/tmp/vod-p1-verify/verify.py`，结果 `docs/ui-audit-0.6.41/verify-0.6.93/p1-result.json`，截图 `01…99-*.png`，回归 `regression.log` + `regression/`；报告 `docs/p1-verify-2026-12-25.md`）：
  - 升级首启（18）vod 轨回落演示 + 页头提示，旧 `audio_session` 的 vod/live 会话不再渲染成收听卡；
  - 记录出现（pos 19.1s / dur 45s / 已看 43% / 续播 00:19）、关闭时长 0.105s、窄卡 15min 窗 31px；
  - 短播 2s 落库不上轨（D11）、再播 8s 同 id upsert 上轨、**续播从 7.2s 起播**（2.5s 后 8.4s）、eof 后「已看完」再点从头（1.4s 后 0.2s）、`plays` 0→1 只加一次、再看 6.3s 回「已看 26%」且 `plays` 保持 1（D12）；
  - 时长未知 eof（裸 H.264 `.ts`：`duration_ms=0` → `finished:true`、`plays=1`，再点从头）；
  - 切集（下一集）：旧条 ended/`plays 0`，新条另起、播到 eof `plays 1`；合并：同条两看完 `plays 2`、`lastStartedAt` 刷新、`startedAt` 不变；
  - 列表判型：`.m3u8` 直播条目不入 vod 轨、`.mp4` 入轨；遥控频道号切直播：观看记录条数不变、旧条 ended、vod/音频轨无新卡、`audio_session` 起播会话仍在并在关闭时补 `endedAt`（D8 不变）；
  - 本地 mp3：vod 无记录、`audio_session kind=audio`、音频轨「收听 · P1-30s-mp3」；
  - 外置 mpv：`输出：外置`、页面停播放列表（`player_state.open=false`）、`mpv.exe` 起了又停、观看记录零变化；
  - 移除记录 → 卡消失 + 提示；清空全部二次确认（首次 btns 不含「确认清空」、notice 提示；再点清空 → kv 空、vod 轨回落演示 + 页头提示）；
  - 回归：0.6.92 时间轴主页 24 项重跑 **24/24 PASS**。
- 产物：MSI `FluxHub_0.6.93_x64_en-US.msi` 101.77 MiB（106,713,088 B）SHA-256 `13A9E67E99E333EF89AC47D01AD210B348AE2AE473D2EB0D97CD04CA92FCCAEC`；安装 `fluxhub.exe` 30,234,424 B SHA-256 `8F646D712109B1D72E5C3C27AC64C93D587DAA9CBBDB38CDC93CE20C2D502311`（FileVersion 0.6.93）；`user-install.ps1` 通过。
- 收尾：清 `watch_history`（kv `[]`）、清验收产生的 `P1-*` audio_session 记录、清测试播放列表、无 mpv/ffmpeg 残留；清 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` / `FLUXHUB_FFMPEG`，重启 Explorer 后经 Explorer 正常启动（`fluxhub` PID 42320 / `fluxhub-pet` PID 13084，`setup ready`，9222 无监听）。

## 六、验收过程中修的都是测试脚本（产品代码零改动）

首轮跑出 7 项红，逐条定位全部是验收素材/断言的问题，**未回改产品代码**（详见报告 §4）：

1. 12s 测试片在 D6′「距片尾 >10s 才续播」下，播 7s 后仅剩 4.7s 不可能续播 → 新增 24s 素材 `P1-24s.mp4`（放 m3u 末尾=频道 6，1–5 频道号不变），用例 2–6 改用它；
2. 用例 8 切集后新集（12s 片）只播 6.5s 没到 eof → 改为播到 `播放结束` 再关；
3. 用例 11 写死选「P1-45s」卡：它在用例 12 只播了 4.9s < 5s，已被 D11 正确地挡在轨外 → 改为动态选当前轨上可见的一张观看记录卡；
4. 用例 12 期望「换台 +1 条 `audio_session`」：D8 边沿只在 `play_open`/eof/error/stop（0.6.89 起），`player_cmd load` 换台不产生新会话 → 断言改为「起播会话仍在且关闭时补 `endedAt`」（D8 不变），并把取样挪到关闭后；
5. 用例 16 用 `player_state.open` 判外置：外置不进内嵌 PLAYER 槽 → 改用精确 `mpv.exe` 进程计数 + 页面未切 + 观看记录不变（顺带发现按子串 `mpv` 匹配会把机器上别的进程算进来，已收紧为映像名精确匹配）；
6. 用例 4 续播起点阈值放宽到 +500ms（mpv 启动约 0.7s，2s 后位置 7.2s→8.4s 是正确续播）；
7. 用例 19 回归前 `Page.reload` 归零焦点：回归脚本假设初始焦点在直播轨，而用例 11 点过 vod 卡（箭头键在宽 demo 卡内平移 15min 不换卡 → I1 红）。

## 七、未做 / 说明

- **P2 未启动**：7 条壳侧 `source_vod_*`、`XtreamSource::search` 三类修复、`play_open.headers`、`VodHub.svelte` 均按 §7「P2 开场闸」等 P1 矩阵 + 真实 Xtream/LibreTV 源探活与三类搜索跑通后再授权；本轮只做了 P1 的后端路由断言规格之外的事（不涉 P2 代码）。
- **D8 口径**：`player_cmd load` 换台不产生新 `audio_session` 会话边沿（既有行为，本轮不改）；外置 mpv 播放照旧不写观看记录（页面不挂载，D7）。
- **平台差异**：Windows 壳 `--start=<秒>`、Linux 壳 `loadfile … start=` 已支持 `start_ms`；**Qt6 壳不识别 `start_ms`**（设计 §3.5 已登记）。
- 已知未做（设计 §9 既定）：轨道可见进度列（P3 备选）、P2c 剧集「下一集」（D14）走 P2c。
