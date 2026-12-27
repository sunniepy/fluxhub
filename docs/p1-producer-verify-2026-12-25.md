# 业务事件生产者与 P0 视觉提示 真机验证报告（0.6.82）

日期：2026-12-25 00:18–00:22 ｜ 版本：FluxHub 0.6.82 ｜ 方式：WebView2 CDP 调宿主 `host_command`（Explorer 启动，PID 38420；测后清变量正常重启 PID 46584）

## 结论

生产者映射（scene + priority + source + 默认文案）、任务完成 1.2s 合并、去重、免打扰门禁、P0 `visualRequired` → `announcement:visual` → OSD critical 消费、播放失败/直播错误真实故障出口全部通过（26/26 + 2/2），未发现产品缺陷。默认关闭行为不变。

## 1. 生产者与视觉提示（`p1_producer_verify.py`，26/26）

| # | 输入 | 期望 | 实测 |
| --- | --- | --- | --- |
| 1 | `announcement_produce {kind:'nope'}` | 报错 unknown kind | 拒绝 |
| 2–5 | 默认关闭，四类 kind 各一次 | drop `announcements_disabled`、`visualRequired=false` | 全部一致 |
| 6 | 关 scenes.playback，`playback_failed` | drop `scene_disabled` | 一致（scene=playback） |
| 7 | 关 scenes.live，`live_error` | drop `scene_disabled` | 一致（scene=live） |
| 8 | 关 scenes.system，`voice_result` | drop `scene_disabled` | 一致（scene=system） |
| 9 | preset=important，`task_done` | drop `preset_filtered`、`visualRequired=false` | 一致（P2） |
| 10 | 关 scenes.task，`task_done` | drop `scene_disabled` | 一致（scene=task） |
| 11 | 两个 4 KiB 本地 HTTP 下载并发完成，preset=all | 1.2s 内合并为 1 条 task_done | 仅 1 条 `Produce kind=task_done … P2 chars=8`（「2 个任务已完成」）+ Enqueue accepted |
| 12 | `voice_result` | accepted speak、默认文案 5 字 | `source=voice eventKey=voice.result scene=system priority=P1 chars=5` |
| 13 | 立即重复 `voice_result` | drop `dedup` | 一致（3s 窗口） |
| 14 | 关 scenes.live，带显式文案 `live_error` | drop `scene_disabled` + 生产日志映射 | `source=live eventKey=live.error scene=live priority=P1` |
| 15 | 免打扰 22:00–07:00（本机 00:2x） | `quietHours.active=true` | 一致 |
| 16–19 | 免打扰下四类 kind | 全部 drop `quiet_hours`、`visualRequired=false` | 全部一致 |
| 20 | 免打扰下 `announcement_enqueue` P0（requestId `p0-visual-082`） | accepted speak、`visualRequired=true` | 一致 |
| 21–22 | DOM `.osd` | `critical` + `role=alert` + 主文案 + 「免打扰时段 · 仅视觉提示」 | `text=磁盘空间严重不足, detail=系统 · 免打扰时段 · 仅视觉提示, cls=osd … critical` |
| 23 | 宿主日志 | `action=Visual requestId=p0-visual-082 … eventKey=disk.critical` | 一致 |
| 24 | 还原设置后 | 与初始 config 一致 | disabled/important/场景全开/免打扰关 |

首轮与次轮重跑时因 1 分钟内已有 3 条 accepted 命中限流（`rate_limited`，设计如此），等待 60s 窗口后复跑 26/26 全绿。

## 2. 故障出口（`p1_failure_produce_verify.py`，2/2）

| # | 输入 | 期望 | 实测日志 |
| --- | --- | --- | --- |
| 1 | `play_open` 本地坏媒体（external） | `playback_failed` / playback / P1 / source=player | `[announce] action=Produce kind=playback_failed source=player eventKey=playback.failed scene=playback priority=P1 chars=11` |
| 2 | `play_open` 不可达 `http://127.0.0.1:9/live.m3u8` | 按 `is_live_source` 路由 `live_error` / live / P1 / source=live | `[announce] action=Produce kind=live_error source=live eventKey=live.error scene=live priority=P1 chars=13` |

## 3. 证据

- 日志摘录：`docs/ui-audit-0.6.41/verify-0.6.82/boot-producer.txt`（含 `action=Produce` / `action=Enqueue` / `action=Visual` / `action=Config` / `[download] done`）。
- 截图：`docs/ui-audit-0.6.41/verify-0.6.82/082-visual-osd.png`（右下 OSD critical：主文案 + 「系统 · 免打扰时段 · 仅视觉提示」）。
- 脚本：`E:\AI\.workbuddy\tmp\speaker-verify\p1_producer_verify.py`、`p1_failure_produce_verify.py`、`p1_visual_shot.py`。

## 4. 备注

- 免打扰时段 P0 放行但 `visualRequired=true` 的视觉提示已由前端消费；当前四类业务生产者均为 P1/P2，P0 严重故障（磁盘严重不足/关键组件损坏）生产者尚未接入，`announcement:visual` 链路已就绪待其调用。
- 测试中 3 次允许发声的短句均 `tts_stop` 收尾；默认配置全程关闭，未污染用户设置（脚本快照还原并复核 config 一致）。
- 收尾：关闭应用与 Explorer 诊断环境变量，正常重启 FluxHub（PID 46584，`setup ready`，9222 关闭），无 mpv/ffmpeg/tts 临时文本残留。
