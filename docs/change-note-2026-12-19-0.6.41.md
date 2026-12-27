# FluxHub 0.6.41 变更说明

日期：2026-12-19

## 方向

承接 0.6.40「FFmpeg 本地中继」方案，本轮是中继的**链路自洽与可观测性**优化：让轮询池高画质线路也能真正走中继、补齐中继进程在 4 个退出路径上的释放、并把「此刻是否在走中继 / 本机有没有 FFmpeg」如实显示到界面上。

## 本版改动

### 1. 中继链：原地址失败 → 入口预解析 → 落地地址再起中继 → 直连

`windows-shell/src/player.rs` 的 `resolve_play_url` 由两层改为三层（`pre_resolve_entry` 抽出）：

1. **原地址直接起中继**：正常直播源一步到位，零额外请求（行为与 0.6.40 相同）；
2. 原地址中继失败（典型：301/302 轮询池入口单次请求落到坏节点 404）→ **预解析出真实落地地址**，再对落地地址起一次中继；
3. 仍失败 → 把（预解析后或原始的）地址直接交给 mpv，与未开中继时一致；
4. 中继未开启时仍只做入口预解析。

意义：CCTV-6 的线路①（`192.151.150.154` 轮询池 → 1080p 好节点）此前因入口不可靠只能靠预解析后直连；现在若预解析成功，落地地址也能被 ffmpeg 重封装修复并固定切片，高画质线路第一次同时吃到「入口解析 + 中继修复」两层保护。

### 2. 中继生命周期补漏（4 处泄漏 + 1 处竞态）

| 场景 | 0.6.40 行为 | 0.6.41 行为 |
|---|---|---|
| 内嵌 `play_open` 时已有播放器在跑 | 先 `resolve_play_url` 顶掉正在播线路的中继会话，再报 `player already running` | 入口最前面 `if embedded && is_open()` 直接拒绝，不碰任何中继/窗口资源 |
| 外置 mpv 自然播完退出 | 看护线程只清 `EXTERNAL` 槽并发 `player:closed`，ffmpeg 一直挂到下次起播/退应用 | 看护线程 `*slot = None` 后 `crate::relay::stop()` |
| 外置 mpv 启动失败 | `?` 早退，中继遗留 | `map_err` 里先 `relay::stop()` 再返回错误 |
| `player_cmd stop`（外置会话） | `stop_locked` 发现 `PLAYER` 为空提前返回，中继没被收 | 命令分支统一兜底 `crate::relay::stop()`（幂等） |
| 内嵌 mpv 非预期退出（读线程收尾） | 释放槽位/关视频宿主，中继遗留 | 同路径 `crate::relay::stop()` |

同时把中继启动挪到各分支的前置校验之后：外置分支在 `find_mpv()` 通过后、内嵌分支在 `VideoHost::spawn` 成功拿到子窗口后，才 `resolve_play_url`；起播失败路径统一 `relay::stop()`（幂等）。引擎参数非法、无 mpv、无主窗口等失败不再留下孤儿 ffmpeg。

### 3. 可观测性：中继状态与 FFmpeg 可用性进界面

- `windows-shell/src/relay.rs`：
  - 新增 `is_active()`（会话存在且进程存活）；
  - `status()` 增加 `ffmpeg` 字段（`find_ffmpeg()` 查找结果，无会话时也返回，null = 未找到）；`active/alive/source/playlist/pid` 保留。
- `player.rs`：`player:opened`（内嵌 / 外置）与 `player:track` 事件载荷增加 `relay: <bool>`（取 `crate::relay::is_active()` 事实，不靠前端猜）。
- `src/lib/components/PlayerView.svelte`：
  - 页头 pill 新增 **「中继」**（`v-pill ok`，tooltip 为 `FFmpeg 本地中继中：<source>`）；
  - 数据来自宿主 `relay_status`（`refreshRelay`），挂载 / `player:first_frame`（含恢复重连）/ `player:track` 时刷新，`player:closed` 与关闭播放时清零。
- `src/lib/components/SettingsView.svelte`：
  - 挂载时探测 `relay_status.ffmpeg`；
  - 「直播中继」下方：**未检测到 FFmpeg** 时黄字提示「本机未检测到 FFmpeg：中继无法启动，开启后仍会自动回退直连」；已检测到且开关开着时提示会先经本地中继、播放页页头显示「中继」徽标。

## 验证结果

- `npm run check`：通过（tsc + vite build，`src-tauri/assets/index.html` 535.32 kB / gzip 168.43 kB）。
- `npm run probe:win`：**78 passed / 0 failed**（本轮新增 7 条契约锁：解析后重试中继、内嵌提前拒绝、外置/停止/崩溃收中继、`is_active` + `ffmpeg` 探测字段、事件 `relay` 字段、播放页中继徽标、设置页 FFmpeg 提示）。
- `npm run probe:playlist`、`npm run probe:sync`：ALL PASS。
- 壳单测 `cargo test --offline`：**31 passed / 0 failed / 1 ignored**（新增 `relay::tests::status_always_reports_ffmpeg_probe`；真实 ffmpeg 中继集成测试、WinHttp 轮询池解析测试继续通过）。
- 发布：`release.ps1 -Bump patch -SkipInstall` 升 **0.6.41**（7 处版本同步），MSI `FluxHub_0.6.41_x64_en-US.msi`（94.49 MiB，SHA-256 `ab42d9f2f42a8a0e41b3314819f8107e15c3c0f3d8f5639df20296189c57776b`）。
- 用户级覆盖安装 `user-install.ps1 -Msi`：全项 PASS（替换 0.6.40、payload 哈希一致、快捷方式与 HKCU Uninstall 0.6.41）；安装 exe SHA-256 `f3df9d356022b26a9e2f4bf75b02f18e839e151e84ec99021bb33e37a2dde35b`，版本 0.6.41；`tools/ffmpeg/ffmpeg.exe` 110,590,976 B 在位。
- 真机启动：PID 21964，窗口标题 `FluxHub`、Responding；`boot.log` 回灌 EPG **278 频道 / 15951 节目**；截图 `docs/verify-home-0.6.41.png` 显示播放页 `CCTV-13` 正常出画（队列 1/624、硬解 d3d11va），未阻塞；无 ffmpeg 残留进程。
- 二进制核对：安装 exe 含本轮新增日志串「本地中继已启用（入口解析后）」（Rust 侧新链路生效；前端资源由 Tauri 压缩内嵌，不做明文 grep）。

## 未完成的验证（如实）

- 未在真机 UI 里手动把设置页「直播中继」打开后看一次「中继」徽标：默认关闭，徽标数据源（`relay_status.active`）、事件 `relay` 字段、UI 接线由 7 条契约锁与壳单测覆盖；真实 ffmpeg 中继全链路已有集成测试。
- 未对真实第三方轮询池跑一遍「原地址中继失败 → 预解析 → 落地地址中继」整链：池节点随时段变化不可重复；两个组成环节（WinHttp 真实轮询池解析、真实 ffmpeg 中继）分别已有真机测试覆盖，本轮新代码只是确定性顺序编排。

## 产物

- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.41_x64_en-US.msi`（94.49 MiB）。
- 当前用户级安装：`C:\Users\Guoguo\AppData\Local\Programs\FluxHub\fluxhub.exe`，版本 0.6.41。
- 截图：`docs/verify-home-0.6.41.png`。
- 变更说明：`docs/change-note-2026-12-19-0.6.41.md`。

## 数据状态

- EPG 保留：278 频道 / 15951 节目。
- 源配置未改；`allowPrivate` 保持 false；中继默认仍关闭（`playback.relay`，用户需在设置页开启；设置页现会提示本机是否检测到 FFmpeg）。
