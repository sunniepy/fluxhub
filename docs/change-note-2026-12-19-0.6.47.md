# FluxHub 0.6.47 变更说明：真实公网源重放发现并修复「Windows 中继播放列表冻结」循环

日期：2026-12-19 ｜ 版本：0.6.47

## 背景

0.6.42 / 0.6.43 变更说明的「未做」里写着：中继链路只由本地确定性测试源 + 真实 ffmpeg 集成测试覆盖，
**没有在真实公网源上重放全程**。上一轮（0.6.46）收尾 UI 后，本轮在已安装真机上开启「直播中继」，
直接对 `中国直播源_合并版.m3u`（624 条 / 479 个频道名）里的真实公网直播源做重放。

重放立刻暴露了一个 0.6.46 的真实缺陷：

- 开启中继播「苏州4K」（`https://tylive.kan0512.com/norecord/csztv4k_4k.m3u8`）：
  `[relay] 起中继 → 中继就绪 → 本地中继已启用 → 首帧 1058ms` 一路正常，
  但约 **15 秒后** `[player] 切集 → 苏州4K` 重连一轮，每轮再起新中继/换源；
  页头看门狗每 ~10 秒判一次「直播画面长时间无进度」。
- 直连播放同一源正常，说明问题只在中继链路。

## 根因

诊断（`.tmp-verify` 临时原型 + 观察临时目录）：

1. 修复前 ffmpeg 直接写 `live.m3u8`，HLS muxer 每次更新是 `live.m3u8.tmp → live.m3u8` 原子改名；
2. mpv 打开 `live.m3u8` 后**持有句柄**（CRT `_wopen`，不带 `FILE_SHARE_DELETE`）；
3. Windows 上已有句柄时改名持续失败，而 FFmpeg 的 HLS muxer **不检查改名返回值**，
   `-loglevel error` 下没有任何日志；
4. 结果：`live.m3u8` 永远停在首窗口（`#EXT-X-MEDIA-SEQUENCE:0`，新内容都堆在 `.tmp`），
   首窗口 6×4=24 秒播完后 mpv 没新分片可拉而停住 → 看门狗 10s → 重连/换线 → 循环。

30 秒的 PoC 正好没越过首窗口，所以此前没暴露。

## 改动（`windows-shell/src/relay.rs`）

1. **ffmpeg 只写没人打开的 `src.m3u8`**（`src.m3u8.tmp → src.m3u8` 改名畅通），
   新增播放列表同步线程 `spawn_playlist_publisher`：
   - 每 200ms 读 `src.m3u8`，非空、以 `#EXTM3U` 开头且内容有变化时才写；
   - 写入 mpv 读的 `live.m3u8` 采用**原地覆写** `write_playlist_in_place`：
     打开写 + seek 0 + write_all + 必要时 `set_len` 截尾 + flush，**不经过改名**，
     mpv 持有的读句柄不阻挡；
   - 内容不变不写，避免无意义地扰动 mpv 的重载。
2. `RelaySession` 增加 `stop_pub: Arc<AtomicBool>` 与 `publisher: Option<JoinHandle<()>>`；
   `start()` 的失败/取消路径与 `drop_session()` 都先置停止位并 join 线程，再 kill ffmpeg、删临时目录
   （否则 Windows 上目录删不掉）。
3. `wait_ready()`：ffmpeg 提前退出（有限测试源 / 源立刻断开）时给同步线程最多 1 秒
   `EXIT_SYNC_GRACE` 把最后一份列表落到 `live.m3u8` 再判失败，避免「ffmpeg 刚好写完就退出」误判超时。
4. 新增单测 `playlist_rewrite_in_place_handles_grow_shrink_and_create`（创建 / 变长 / 变短截尾 / 不存在时创建）。
5. 修既有真机集成测试 `relay_real_ffmpeg_produces_local_hls`：其 ffmpeg 造源命令漏了
   `-hls_segment_filename`（`seg%d.ts` 被当成第二个输出），并因 ffmpeg 写完即退出与同步线程存在竞态而失败；
   补上参数（时长 12s）并由上面的 1 秒宽限消除竞态。

模块头注释补充了 Windows 滚动窗口修正的来龙去脉。

## 验证记录

- `npm run check`（`tsc --noEmit` + `vite build`）：通过。
- `node scripts/probe-windows-contract.mjs`：**101 passed / 0 failed**。
- `node scripts/playlist-probe.mjs`：**ALL PASS**。
- `cargo test --manifest-path windows-shell/Cargo.toml --bin fluxhub`（`stable-x86_64-pc-windows-gnu`）：
  **36 passed / 0 failed / 1 ignored**，含新增原地覆写单测与真机 ffmpeg 中继集成测试。
- 发布：`release.ps1 -Bump patch -SkipInstall` → 0.6.47，MSI `FluxHub_0.6.47_x64_en-US.msi`
  （94.51 MiB，SHA-256 `599FD5B35CEC9ED2B84746B5BEA809C031171765B97F1B5CAB3E03B5D125AFCE`）。
- 安装：`user-install.ps1` 用户级覆盖安装全项 PASS；Explorer 启动 PID 18636，界面底部显示 **v0.6.47**。

### 真实公网源重放（截图归档 `docs/ui-audit-0.6.41/verify-0.6.47/` 01–09）

1. **中继开启 · 苏州4K**（`https://tylive.kan0512.com/norecord/csztv4k_4k.m3u8`）
   - 设置 → 播放显示「直播中继 开 · 已改 1 项 · FFmpeg 已就绪」（01）。
   - `[relay] 起中继 → 中继就绪 pid=19156 → 本地中继已启用 → 首帧 1400ms`；
   - 监控 62 秒：`live.m3u8` 的 `#EXT-X-MEDIA-SEQUENCE` 从 **0 → 17** 持续推进、固定 6 片滚动
     （列表内容在变、磁盘 6 片 + 正在写 1 片，10s/60s 截图 02/03 均在播）；
   - 全程 `boot.log` 在 `首帧` 之后**没有任何 `切集` / 恢复 / 重连记录**，之前的 ~15 秒循环消失。
2. **中继开启 · 云南卫视**（`http://192.151.150.154/live/ynwshd.m3u8`）
   - 中继就绪、`首帧 898ms`，监控 46 秒无 `切集`，画面持续播放。
3. **中继开启 · CCTV-5+ 体育赛事**（首选源 `http://223.78.65.165:9901/tsfile/live/0006_1.m3u8?...` 慢/超时）
   - `[relay] 起中继 → 12.7s 后 中继不可用（timeout），回退原地址：中继首片超时`，改直连后 `首帧 6576ms`、
     画面可播（06 为恢复中提示、07 为直连播放，页头 pill 相应显示「中继 / 直连 / 恢复中」）；
   - 这个源本身响应 2–6s、入口预解析也会触到 8s 预算，导致恢复看门狗反复触发：
     `线路中断，正在重连 (1/3)…`，每轮重试又会先白等 12s 中继超时再回退直连；
   - 退出播放时在途/排队的动作被干净取消：日志 `起播已取消，停止启动中继`、`切集已取消`，
     已排到的备用地址 `223.112.114.228…` 中继启动也被取消，无孤儿 ffmpeg / mpv 进程。
4. **中继关闭 · 苏州4K 对照**
   - 设置 → 播放切回「直播中继 关 · 已改 0 项」（08）；
   - 点击同一源直连：日志无 `起中继`、无 ffmpeg 进程，`首帧 1750ms`，监控 36 秒无切换，页头 pill 显示「直连」（05）。
5. **现场还原**
   - 停播返回播放列表，清空导入的 624 条频道，回到「还没有内容源…」空态 + 最近导入记录（09）；
   - 持久库 `kv app.settings` 确认 `playback.relay: false`（默认关已还原），`playlist.recents` 仅保留
     原 `E:\AI\iptv_pack\中国直播源_合并版.m3u`；
   - 仅剩 `fluxhub.exe` 进程，无 mpv/ffmpeg、无 `fluxhub-relay-*` 临时目录；清掉了 4 个测试遗留
     `fluxhub-relay-fixture-*` 目录与 `.tmp-verify` 本轮临时诊断脚本/截图。

## 已知限制 / 后续

- 本次只抽样重放了 3 个真实公网源（1 个稳定中继、1 个更快中继、1 个慢源回退直连），
  并非 624 条全量重放；「首选死、备用活」的同名换线只在退出时观察到排队取消与既有单测/UI 覆盖，
  没有等到完整的「换到备用线路并稳定播放」实例（当前候选源首选大多恢复可用）。
- 慢源每轮恢复都会重新尝试中继并付 12s 超时成本；后续可考虑同一次恢复轮内记住「本频道中继已超时」，
  或对已判定慢的源缩短中继首片等待，避免恢复提示与中继重试互相拖慢。
  （未在本轮改：超时 12s 是既有契约，改动会影响失败判定与探针。）
- `relay_real_ffmpeg_produces_local_hls` 仍依赖 PATH 中有 ffmpeg，无 ffmpeg 的机器自动跳过。
