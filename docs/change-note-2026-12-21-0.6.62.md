# FluxHub 0.6.62 遥控频道号接入播放列表（数字键 / 上一台·下一台）

日期：2026-12-21 20:30｜版本：0.6.61 → **0.6.62**（patch +1，新功能）｜改动面：前端 5 文件（新增 `stores/channelSwitch.ts`）+ 内核 1 个门禁文件｜无新增宿主命令 / 无新 crate / 无协议变化

> 触发：用户「摁遥控器数字键，提示播放列表尚未接入频道号」。这是 P9 遥控接入时明确留下的边界（`remote.ts` 提交频道号后只回显「播放列表尚未接入频道号，仅回显」）。本轮把落点补齐：数字键与媒体上一曲/下一曲键现在真的按播放列表切台。

## 1. 口径与行为

- **频道号 = 播放列表原始序号（1 起，`item.index + 1`）**，不随分组 / 搜索 / 排序变化。当前可见列表的 `#n` 会随过滤漂移，不能当频道号（详情条里的「原始 #n」才是它）。
- **在播**（内置播放页开着，`playerContext.url` 非空）：`player_cmd {action:'load'}` 原地切台（播放页不重挂载），队列换成**整张播放列表**（带 `ch` 频道号），之后的上一/下一沿全表走。
- **未在播**：按设置里的默认播放形态（`settings.playback.mode`）走 `play_open`——内置形态起播并写全表队列；外置形态 `embedded:false`（Windows 壳新起播顶掉旧外置窗），清空队列。中继开关沿用 `settings.playback.relay`，与播放列表点播同一条路径。
- **失败不假装切过**：未导入播放列表 / 越界 / 宿主拒绝（如 `player not running`、播放驱动停用）都返回结构化原因，OSD 照抄；不改队列、不改「上次播放」。
- **上一台 / 下一台**（遥控媒体上一曲/下一曲键 → `x.fluxhub.player.media_prev/media_next`）：在播沿当前队列步进（首尾循环），未在播以 `lastPlayed` 定位沿整表循环；没有在播记录时「下一个」从第一台、「上一个」从最后一台起播。
- **OSD 回显**（key=`channel`，同 key 合并）：输入中「频道 12 / 输入完成后自动提交」→ 提交成功「频道 12 · CH12 新闻频道 / 起播中 · 共 12 个频道」（在播为「切换中」）→ 失败「频道 99 / 超出范围：播放列表共 12 个频道」；未导入「频道 1 / 尚未导入播放列表，请先在「播放列表」页导入」。缺标题条目回落地址文件名。
- 边界不变：宿主 `shell/remote.rs` 仍只累计位与提交（`Outcome::channel`），播放列表只活在前端会话（`playlistSession`），落点只能在前端做；`ch_next`/`ch_prev`/`cc_toggle` 仍未接（`remote::resolve` 不接 `n`/`p` 普通字母键）。

## 2. 改动清单

| 文件 | 改动 |
|---|---|
| `src/lib/stores/channelSwitch.ts`（新增） | 频道号落点唯一入口：`channelItem()` 纯函数（原始序号口径）、`switchToChannel(n)`、`stepChannel(±1)`、`embeddedPlayerOpen()`；在播 `player_cmd load` / 未在播 `play_open` 分派、队列写入、失败结构化返回 |
| `src/lib/stores/playQueue.ts` | `QueueItem` 增可选 `ch?: number`（频道号，OSD 回显与定位用），既有调用不变 |
| `src/lib/stores/remote.ts` | `commitChannel()` 提交后交 `switchToChannel`（删除「仅回显」文案）；`showTuneOutcome()` 统一 OSD 文案；`apply()` 的 `media_prev`/`media_next` 改走 `stepChannel`（删除「尚未接入频道切换」文案） |
| `src/lib/components/PlayerView.svelte` | ① `player:track` 事件：非本页 `step()` 发起的切台（遥控）把本地 `activeUrl` 同步到新台、递增 `loadEpoch`、`resetRecovery()`、`ready=false`，避免直播故障判定/恢复仍按旧台；`switching=true` 时跳过（由 `step()` 自己写）。② `step()` 成功后补 `setLastPlayed`（与遥控切台口径一致，关播后「上一次」定位正确） |
| `src-tauri/src/shell/remote.rs` | 仅模块文档：说明宿主不做落点、由页面 `channelSwitch.ts` 接入（无逻辑改动） |
| `src-tauri/tests/s3_remote_gate.rs` | 门禁补 7 条断言：remote.ts 必须含 `switchToChannel`/`stepChannel` 且不得再出现「尚未接入频道/频道切换」；`channelSwitch.ts` 必须按 `it.index === n - 1` 解析、在播走 `action: 'load'`、未在播走 `'play_open'` |

## 3. 验证

| 项 | 结果 |
|---|---|
| `npm run check`（tsc + vite build） | ✅ 193 modules（+2），0 错，`index.html` 602.87 kB / gzip 190.79 kB |
| `npm run probe:playlist` / `probe:win` | ✅ ALL PASS / 102 passed 0 failed |
| `s3_remote_gate`（Git Bash，GNU 工具链） | ✅ 3 passed / 0 failed（含新增 7 条前端契约断言） |
| `.workbuddy/tmp/osd-check/channel_verify.mjs`（新增） | ✅ **26/26**：真实 `channelSwitch.ts` + `playlistSession` + `playQueue` + `playlistModel` 打包跑，bridge/settings/playerMode 替身；覆盖原始序号口径、未导入/越界/拒绝不发命令不改状态、内置/外置起播、在播 load+整表队列、首尾循环、拒绝后状态不动 |
| `.workbuddy/tmp/osd-check/regen_remote.mjs` + `osd_verify.mjs` | ✅ 从**当前** remote.ts 重新生成 `remote.mjs`（新增替身 `switchToChannel`/`stepChannel`）→ store 机检 **42/0** |
| `osd_static_check.py` / `osd_geo_check.py` | ✅ 28/0 / 几何 PASS |

### 真机（0.6.62 已装 exe，Explorer 启动 PID 70856，内置形态 + 12 频道测试列表 `E:\AI\.workbuddy\tmp\channel-test\test.m3u`，同源本地 `s2e_av.mp4`）

日志证据（`%LOCALAPPDATA%\FluxHub\boot.log`，pid=70856）：`"1"/"2" down → channel_digit` → `频道号提交 12` → 内置视频面建立、首帧 1242ms → `频道号提交 3` → `切集 → CH03 综艺频道` → `频道号提交 99`（无切集）→ `"MediaTrackNext" down → media_next` → `切集 → CH04 体育频道` → `已停止（引擎=mpv）` → `频道号提交 1` → 重新起播、首帧 761ms。

| 用例 | 实测 | 截图（`docs/ui-audit-0.6.41/verify-0.6.62/`） | 结论 |
|---|---|---|---|
| 播放列表页按 `1`、`2`（输入中） | OSD「频道 12 / 输入完成后自动提交」 | `chan-1-pending-12.png` | ✅ |
| 1.5s 自动提交（未在播 → 起播） | 内置播放页打开，标题 `CH12 新闻频道`、队列 12/12、出画；OSD「频道 12 · CH12 新闻频道 / 起播中 · 共 12 个频道」 | `chan-2-playing-ch12.png`、`chan-2b-playing-ch12-settled.png` | ✅ |
| 在播按 `3`（原地切台） | 同一播放页标题变 `CH03 综艺频道`、队列 3/12；OSD「频道 3 · CH03 综艺频道 / 切换中 · 共 12 个频道」；日志 `切集 → CH03 综艺频道` | `chan-3-pending-3.png`、`chan-4-switched-ch03.png` | ✅ |
| 在播按 `9`、`9`（越界） | 不切台、仍在 CH03；OSD「频道 99 / 超出范围：播放列表共 12 个频道」 | `chan-5-pending-99.png`、`chan-6-out-of-range.png` | ✅ |
| 在播按媒体下一曲键（`MediaTrackNext`） | 切到 `CH04 体育频道`、队列 4/12；日志 `切集 → CH04 体育频道` | `chan-7-next-key.png`、`chan-7b-next-key-settled.png` | ✅ |
| `Esc` 关播 → 回播放列表（列表/上次标记保留），再按 `1` | 未在播按默认内置形态起播 `CH01 综合频道`、队列 1/12；OSD「频道 1 · CH01 综合频道 / 起播中 · 共 12 个频道」 | `chan-8-closed-back-list.png`、`chan-9-pending-1.png`、`chan-10-reopen-ch01.png` | ✅ |
| 清场 | 关播、清空测试列表回空态（测试路径在 `.workbuddy` 隐藏目录 → 不进「最近导入」）；无 mpv/ffmpeg 残留 | `chan-11-cleanup-confirm.png`、`chan-12-cleanup-done.png` | ✅ |

> 说明：真机用 12 个条目指向同一段本地 mp4 做切台，所以列表里多行同时出现「上次」标记（按 URL 匹配），属测试数据同源，不是缺陷。

## 4. 产物与安装（0.6.62）

- MSI：`windows-shell\target\release\bundle\msi\FluxHub_0.6.62_x64_en-US.msi` **99,647,488 B（95.03 MiB）**，sha256 `805279CBCDD5AEECAC5A901DF9E7FC2E6E17CDD4DD08C1AD6F49291594279FE7`。
- `user-install.ps1 -Msi` 用户级覆盖安装 PASS；已装 `%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe` **29,635,699 B**，sha256 `9DD9B58AFC3C489537D61B893B9ECE66729CAEA059826E9929A2DCBBBB7260EC`，file version **0.6.62**。
- Explorer 启动 PID 70856；启动截图 `verify-0.6.62/boot-0.6.62.png`（时间轴主界面、左下 v0.6.62、宿主已连接）。

## 5. 已知边界 / 未做

- 在播切台走「整张播放列表」口径：从筛选结果起播的队列，被一次频道号/频道键跳跃后会被换成全表队列（频道号是全表口径，避免两次编号并存）。
- 外置形态切台 = 新 `play_open` 顶掉旧外置窗（Windows 壳既有行为），非原地换源；外置窗无 IPC，无法做 OSD 进度反馈之外的原地切集。
- `ch_next`/`ch_prev`/`cc_toggle` 仍未接；长按/双击差异化反馈未做（沿用 P9 边界）。
- 应用重启后 `playlistSession` 不落盘（会话级），数字键会提示「尚未导入播放列表」，需先在播放列表页导入。
