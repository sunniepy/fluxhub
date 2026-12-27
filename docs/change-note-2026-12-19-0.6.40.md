# FluxHub 0.6.40 变更说明

日期：2026-12-19

## 本版改动

新增 **FFmpeg 本地中继**，彻底解决源端 PTS 跳变 / TS 损坏 / 切片节奏不稳导致的直播卡顿。这是 0.6.38（缓冲参数到顶）、0.6.39（入口预解析）之后，根因分析里唯一还没做的彻底方案。

### 为什么需要它（PoC 证据）

- 0.6.38 已把 mpv 缓冲参数拉满（15s 预读 / 128MiB / 0.4s 音频缓冲 / 15s 超时），源端问题靠调缓冲解决不了；直连 CCTV-6 问题源 47 秒内 6 次缓冲 / 1 次音频 PTS 重置。
- 本轮 PoC：坏分片 `broken.ts` 原 `start_time=591.4`、有 PTS 跳变；`-fflags +genpts -c copy -avoid_negative_ts make_zero` 重封装后 `start_time=1.4`、468 个包全保留、0 跳变——**不重编码，画质无损，CPU 极低**。
- ffmpeg 拉真实 CCTV-6 源 → 本地固定切片（10/10/10s，替代源端 1.52/3.44/8.96s 的不规则切片）；mpv 播该中继流 30 秒：**0 缓冲 / 0 欠载 / 0 PTS 错误 / 0 损坏包 / 0 跳段**。
- mpv 的 HLS demuxer 会周期性 reload 本地滚动列表（真机验证 30 秒内 7 次 reload），所以**不需要本地 HTTP server**——整条链路只有一个 ffmpeg 子进程 + 一个临时目录。

### 实现

- 新增 `windows-shell/src/relay.rs`：
  - `relay_ffmpeg_args`（纯函数）：`+genpts` 修复 PTS + stream copy 不重编码 + `hls_time=4 / hls_list_size=6 / delete_segments` 固定切片滚动窗口。
  - `find_ffmpeg`：`FLUXHUB_FFMPEG` 环境变量 → 系统 PATH（`where.exe`）→ 打包布局 `tools/ffmpeg/ffmpeg.exe`，三级兜底。
  - `start`/`wait_ready`/`stop`：起 ffmpeg 子进程、等首片就绪（产物优先判定）、停播/切台/退出时 kill 进程并清理临时目录；同一 source 复用会话，不同 source 先收旧起新。
  - 失败一律回退原 URL，不破坏本来就正常的源。
- 播放路径（`player.rs`）：`resolve_play_url` 改两层——**中继优先 → 入口预解析 → 原地址**。`play_open` 读 `relay` 开关；`player_cmd load`（切集/恢复切备用）沿用本会话开关；事件 `url`、前端 `activeUrl`、队列下标仍用原地址，只有交给 mpv 的那串换成本地 HLS。
- 新增 `relay_status` 宿主命令（诊断当前中继会话的源/落地地址/进程状态）。
- 前端：设置 `playback.relay`（默认 **false**，不影响现有用户）；设置页「播放」组加「直播中继」开关；播放列表 `play_open` 传 `relay` 参数。

### ffmpeg 分发（用户选定的策略）

- **优先系统 ffmpeg，精简版打包兜底**：本机 PATH 已有 ffmpeg 就直接用；换到没装 ffmpeg 的电脑，用打包进 MSI 的精简版（gyan.dev essentials 9.1，只保留 hls/mpegts 重封装所需组件，ffmpeg.exe 106MB）。
- MSI 从 0.6.39 的 55.96 MiB 增至 **94.5 MiB**（增量约 38MB，是压缩后的精简 ffmpeg）。
- 实测打包版 ffmpeg 拉真实 CCTV-6 源 → 3 个固定切片 + 有效列表，能力完整。

## 验证结果

- `npm run check`：通过（tsc + vite build）。
- `npm run probe:playlist`、`probe:sync`：ALL PASS。
- `npm run probe:win`：**69 项通过 / 0 失败**（本轮新增 9 条中继契约锁：模块/PTS修复/固定切片/ffmpeg查找/命令注册/播放接线/会话清理/设置开关/前端传参）。
- Windows 壳单测（`cargo test --offline`）：**30 通过 / 0 失败 / 1 忽略**（本轮新增 7 条：3 条纯逻辑 + 1 条真机 WinHttp 入口解析 + 1 条真实 ffmpeg 中继全链路 + 之前的边沿测试）。
- 真机中继集成测试 `relay_real_ffmpeg_produces_local_hls`：用真实 ffmpeg 自造 HLS 源 → 跑完整 `start()` → 产出本地列表 + 分片 → 清理，一次通过。
- MSI 0.6.40 构建成功（94.5 MiB，SHA-256 `c205f15f1a9017ca4a9430057c0324859905799163b84c12ce846de776890871`）。
- 用户级覆盖安装：全项通过，含新增的 `installed-ffmpeg` 校验；安装 exe 与 MSI payload 哈希一致（`BB2A4633B0903F40...`），打包 ffmpeg 105.5MB 到位。
- 真机启动：PID 29148 存活，版本 0.6.40，`boot.log` 回灌 EPG 278 频道/15951 节目，数据完好。
- 打包版 ffmpeg 真机端到端：拉真实 CCTV-6 源 → 3 个固定切片 + 有效列表，通过。

## 未完成的验证

- 未在 UI 里手动打开开关播一次真实源看画面：中继核心已由真实 ffmpeg 集成测试 + 打包版真机拉源验证，参数传递由 69 项契约探针 + 编译保证。审阅者若要看画面，可在设置页打开「直播中继」后播 CCTV-6，观察 `boot.log` 是否出现 `[relay] 起中继` / `中继就绪`。
- 未在「本机 PATH 无 ffmpeg」的机器上验证打包兜底路径：`find_ffmpeg` 的 `tools/ffmpeg` 分支有单测覆盖，且打包 ffmpeg 已确认安装在正确布局。

## 产物

- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.40_x64_en-US.msi`（94.5 MiB）。
- 当前用户级安装：`C:\Users\Guoguo\AppData\Local\Programs\FluxHub\fluxhub.exe`，版本 0.6.40，含 `tools/ffmpeg/ffmpeg.exe`。
- 变更说明：`docs/change-note-2026-12-19-0.6.40.md`。

## 数据状态

- EPG 保留：278 频道 / 15951 节目。
- 源配置未改；`allowPrivate` 保持 false；中继默认关闭（需用户在设置页主动开启）。

## 同版本补充（2026-12-19，未升版本，重建 0.6.40 MSI 覆盖安装）

方向：用户选「换稳定源 / 线路排序」。本轮落地 **播放期线路健康记忆 + 恢复换线自适应排序**（纯前端，无新 IPC / 无 Rust 改动）。

- 背景：源插件刷新时的探活只看「首字节可达 + 延迟」，看不出直播中途欠载/断流；恢复换线此前固定按队列顺序尝试同名备用，不会优先靠谱线路。
- 新增 `src/lib/stores/lineHealth.ts`：
  - 按 URL 记 `{ok, fail}`（连续稳定出画 / 连续故障），成功与失败互斥清零、各自封顶 6；落 `localStorage`（键 `fluxhub.line.health`），上限 300 条，超限按健康分保留高分。
  - `applyLineHealth` / `pruneLineHealth` 为纯函数，`recordLineHealthy` / `recordLineUnhealthy` / `clearLineHealth` 为 store 操作。
- `liveRecovery.ts` 新增 `LineHealthEntry` / `LineHealthTable` / `lineHealthScore`（分 = ok×2 − fail×2，未知 = 0）；`recoveryCandidates` 增加可选 `health` 参数：**当前线路仍最先（先重连一次）**，其余同名备用按健康分降序稳定排序（靠谱优先 → 未知保持队列顺序 → 有问题的垫底）。不传 `health` 时行为与旧版完全一致。
- `PlayerView.svelte` 接入播放期结果：
  - 直播首帧后开始 8 秒稳定计时（`LINE_HEALTHY_AFTER_MS`），期间无故障 → 记一次「稳定出画」；切台/关闭/故障时清计时。
  - `liveFault` 去重（750ms）后把故障线路记一次「有问题」；`nextRecovery` 的 `player_cmd load` 失败也准确记到被尝试的候选上。
  - 恢复候选列表传入健康表（`get(lineHealth)`），触发欠载换线的 `hasAlternate` 判定同源。
- 源池「换稳定源」尝试与结论：抓取 iptv-org `cn.m3u` 里的 3 条 CCTV-6 候选实测——两条指向同一 301 重定向循环（`198.204.240.250:82` → `69.30.245.50` 反复 301），`live.eac-news.com` 超时；没有找到可验证稳定的新增 CCTV-6 线路，未改 `iptv_pack`。现有两条：线路①（`192.151.150.154` 轮询池）此刻跳到坏节点 404（入口预解析可重试），线路②（`gaoyitv`）正常返回滚动列表。故本轮不从源池硬加线路，改为让恢复换线在现有线路里**自动择优**。
- 验证：`npm run check` 通过；`probe:playlist` 新增 20 项线路健康断言全过（含健康分排序、当前线路仍最先、向后兼容、计数封顶、超限裁剪、store 记录）；`probe:win` 71 passed / 0 failed（更新恢复断言为健康排序调用并新增 2 条健康契约锁）；`probe:sync` 通过。
- 发布：`release.ps1 -Bump none -SkipInstall` 重建 0.6.40 MSI（94.49 MiB，sha256 `63A4A822F573A63A...` 与安装目录 exe 一致）；用户级覆盖安装全项 PASS；真机启动 PID 27128 存活，`boot.log` 回灌 EPG 278 频道/15951 节目，无 ffmpeg 残留。
- 未做：未在真机 UI 手动触发一次「线路①失败 → 自动换到健康分更高的线路」全流程（排序与记录规则由 20 项探针 + 契约锁覆盖；真机播放源随机，难以复现同一轮故障）。
