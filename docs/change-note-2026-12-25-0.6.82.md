# FluxHub 0.6.82 变更说明（2026-12-25）

主题：**自动播报生产者接入（语音指令结果 / 任务完成 / 播放失败 / 直播错误）+ P0 `visualRequired` 的 OSD 视觉提示消费**。默认行为不变：`voice.announcements.enabled=false` 时所有生产者请求由调度器按 `announcements_disabled` 丢弃，不发声、不弹 OSD。

## 背景

0.6.80 已落地 P1 策略层（总开关 / 预设 / 四场景 / 夜间免打扰），但没有任何业务事件真正提交播报请求，`visualRequired=true` 的 P0 视觉提示也只有回包/日志标记、没有前端消费方。本轮按用户指示补齐**业务事件生产者**并把 `announcement:visual` 接到既有 OSD（critical 级）。

## 代码改动

### 新增 `windows-shell/src/announce_producer.rs`
- `EventKind` + 映射（scene 与设置页四场景开关同口径）：

  | kind | source | eventKey / dedupKey | scene | priority | 默认文案 |
  | --- | --- | --- | --- | --- | --- |
  | `voice_result` | `voice` | `voice.result` | `system` | P1 | 指令已执行 |
  | `task_done` | `task` | `task.done` | `task` | P2 | 下载完成 / `N 个任务已完成` |
  | `playback_failed` | `player` | `playback.failed` | `playback` | P1 | 播放失败，请检查播放源 |
  | `live_error` | `live` | `live.error` | `live` | P1 | 直播出现错误，请检查直播源 |

- `build_args`（纯函数，空文本回退默认文案）→ `produce`（记 `[announce] action=Produce kind=… source=… eventKey=… scene=… priority=… chars=N`，只返回结构化回包，调度器异常转 `{accepted:false,decision:"drop",reason,visualRequired:false}`，不 panic、不阻塞业务）。
- `announcement_produce { kind, text? }` 命令入口（未知 kind 报错）。
- `is_live_source(url)` 与前端 `isLiveUrl` 同口径（http/https/rtsp/rtmp/udp/rtp）；`playback_failure_spec(live)`：直播源走 `live` 场景、本地/点播走 `playback` 场景；`playback_failed(live)` 供 player 故障出口复用。
- 任务完成合并：`TASK_BATCH_MS = 1_200`，首个完成起 `fluxhub-announce-batch` 线程延时结算，窗口内多次完成合并为一句「N 个任务已完成」（单条仍「下载完成」），不阻塞任务收尾。
- 单测 6 条：映射表、空文案回退、播放失败场景路由、直播源前缀判定、连续完成合并、未知 kind 拒绝。

### `windows-shell/src/announce.rs`
- 新增 `APP: OnceLock<AppHandle>` 与幂等 `bind_app`（`main.rs` 的 `host_command` 入口与 `.setup` 调用）。
- `enqueue` 回包新增 `requestId`；新增纯函数 `visual_event_payload(req, res)`（仅 `visualRequired=true` 时产出 `{requestId, source, scene, priority, eventKey, text, decision, reason}`），在 `enqueue` 内 `engine::emit(app, "announcement:visual", payload)` 并记 `[announce] action=Visual …`（即使 TTS 不可用被丢弃也保留视觉）。
- 单测 `visual_required_p0_builds_osd_event_payload`。

### 调用点接线
- **任务完成**：`download.rs::run_task` 完成落点、`fluxdown.rs::finish_ok`（锁外）、`gallery_dl.rs` 子进程成功落点（锁外）各调 `announce_producer::task_completed()`。
- **播放失败 / 直播错误**：`player.rs` 两处 `player:error` 出口（`end-file` reason=error、IPC 非预期断开）与外置窗口看护线程非零退出，均按 `Player.source_url` 的 `is_live_source` 调 `playback_failed(live)`（`source_url` 随 `load_into_current` 切集同步更新）；`asr_stream.rs` 采集源失败 `live.error` 处调 `live_error("")`（默认文案）。
- **语音指令结果**：`src/lib/stores/remote.ts::finishVoice`（`actionId` 且非 `voice_trigger`）与 `consumeVoiceIntent`（语义兜底）在 `apply()` 真正执行成功后调 `produceAnnouncement('voice_result')`（默认「指令已执行」，不复述识别原文）。
  - `apply` 改为返回 `Promise<boolean>`（是否确已执行成功：音量/静音/播放/切频道按宿主命令结果，`menu/home` 本地 OSD 为 true，未知动作 false 且不播报）；顺带把 AI 语义动作别名 `x.fluxhub.player.play_pause` → `toggle`、`x.fluxhub.player.fullscreen` → 读 `player_state` 取反后 `fullscreen`（此前落 default「尚未在宿主界面层落地」）。
- **直播线路耗尽**：`PlayerView.svelte::nextRecovery` 无候选时调 `produceAnnouncement('live_error', '当前频道的线路均不可用，请检查直播源')`（单条线路失败由宿主 `player.rs` 已提交，同 dedupKey 由调度器 3s 去重）。

### 前端消费视觉提示（`src/lib/stores/remote.ts`）
- 新增 `produceAnnouncement(kind, text?)`：不等待回包、浏览器预览/旧壳无命令时静默忽略。
- `installRemote` 的 `onNativeEvent` 新增 `announcement:visual` → `consumeAnnouncementVisual`：`showOsdLevel(text, '场景 · 免打扰时段 · 仅视觉提示', 'critical', 'announce:'+eventKey)`（critical 抢占并冻结 transient，≥4s，`role=alert`）。

### 探针 `scripts/probe-windows-contract.mjs`
- 新增第 17 组 7 条断言（生产者映射/合并、三处任务完成、player/asr 故障出口、命令注册与 `bind_app`/`announcement:visual`、前端生产与视觉消费、单测锁定）→ **157 passed / 0 failed**（0.6.81 为 150/0）。

## 验证

| 项目 | 结果 |
| --- | --- |
| windows-shell GNU 单线程单测 | **325 passed / 0 failed / 11 ignored**（+7：生产者 6 条 + `visual_required_p0_builds_osd_event_payload`） |
| `probe:win` / `probe:playlist` | **157 passed / 0 failed** / ALL PASS |
| `npm run check` | 通过（`src-tauri/assets/index.html` 639.60 kB / gzip 201.04 kB） |
| release build | frontend / probe-win / probe-playlist / MSI build / stale MSI 全 PASS；`previous version removed` + `msiexec /i`（perMachine 需提权）按既有流程改用 `user-install.ps1 -Msi` 覆盖安装 |
| MSI | `FluxHub_0.6.82_x64_en-US.msi` SHA-256 `FB719D19DA362A504EC08ABF67AA57F7588ACED640CEEC71797A8A7B489925B5` |
| 安装 | `user-install.ps1 -Msi` 6 步全 PASS；安装 exe SHA-256 `5A8BEA6E29675CA35F9218EDA7A527C966309B24C9FADA2202432DB824AD8E70`（与 MSI payload、`user-install-report.json` 三方一致） |
| 真机验收（WebView2 CDP） | `p1_producer_verify.py` **26/26**、`p1_failure_produce_verify.py` **2/2**，详见 `docs/p1-producer-verify-2026-12-25.md` |

真机要点（Explorer 启动 PID 38420，诊断端口；测后清变量并正常重启 PID 46584，`setup ready`、9222 关闭、无 mpv/ffmpeg/临时文本残留）：
- 默认关闭：四类 `announcement_produce` 全 `announcements_disabled`、`visualRequired=false`；未知 kind 拒绝。
- 映射反证：关 playback/live/system/task 场景分别命中 `scene_disabled`；`preset=important` 下 `task_done` 命中 `preset_filtered`（P2）。
- 两个 4 KiB 本地 HTTP 下载并发完成 → 日志仅 1 条 `action=Produce kind=task_done … priority=P2 chars=8`（「2 个任务已完成」）→ `action=Enqueue` accepted。
- `voice_result` 默认文案 `chars=5`（指令已执行）、`source=voice scene=system priority=P1`；3s 内重复命中 `dedup`。
- 免打扰（22:00–07:00，本机 00:2x）：四类全 `quiet_hours` 丢弃；P0 `announcement_enqueue` 回包 `accepted:true, visualRequired:true` → 日志 `action=Visual requestId=p0-visual-082 source=disk eventKey=disk.critical` → 页面 DOM `aside.osd.critical[role=alert]` 主文案「磁盘空间严重不足」、detail「系统 · 免打扰时段 · 仅视觉提示」，截图 `docs/ui-audit-0.6.41/verify-0.6.82/082-visual-osd.png`。
- 故障出口：本地坏媒体起播失败 → `Produce kind=playback_failed source=player … scene=playback priority=P1 chars=11`；不可达直播地址 → `Produce kind=live_error source=live … scene=live priority=P1 chars=13`。
