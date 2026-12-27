# FluxHub 0.6.38 变更说明

日期：2026-12-18（验收 2026-12-19）

## 本版改动

- 直播播放缓冲上调：内置与外部 mpv 统一启用 `--cache=yes`、预读 15 秒、前向/回退缓存各 128 MiB、音频缓冲 0.4 秒、网络超时 15 秒，用于吸收源端短时抖动。
- 播放器新增缓存欠载观测：从 mpv 的 `demuxer-cache-state` 读取 `underrun` 上升沿，向界面发送 `player:buffer` 事件。
- 直播欠载恢复：已出画后 20 秒内连续 3 次缓存欠载，且存在同频道备用线路时，走既有恢复状态机（先重连当前线路，再切同名备用线路）；只有单线路时不反复重启，避免无备用线路时来回闪断。
- 修复切回同一线路时恢复提示计数不递增的问题；恢复超时、手动停止与点播路径保持原有行为。

## 问题定位

- 最近播放的 CCTV-6 线路反复出现 `Audio device underrun`、缓冲从 100% 掉到 0%、`Invalid audio PTS` 与损坏分片，属于源端吞吐不稳和音频时间戳跳变，不是应用主动停止。
- 单独用新参数复测该 CCTV-6 源约 47 秒：仍记录 1 次音频设备欠载、6 次重新进入缓冲、1 次音频 PTS 重置；说明仅靠加大缓冲无法修复源端，需要配合备用线路切换。
- 若频道只有一条可用线路，应用只能缓冲与恢复当前线路，无法凭播放器消除源端卡顿。

## 验证结果

- `npm run check`：通过。
- `npm run probe:playlist`：全部通过，新增欠载统计、20 秒内 3 次欠载触发换线、未达阈值不触发、单线路不因欠载反复重启等规则。
- `npm run probe:win`：59 项通过，0 失败。
- Rust 定向测试：`mpv_network_options_cover_buffer_and_timeout` 通过，校验内置/外部 mpv 路径均带上新缓冲参数。
- 用户级安装校验：8 项通过，MSI payload 与已安装 exe 哈希一致。
- 真机播放：合并直播源列表 624 条，播放 CCTV-13 首条线路正常出画，状态显示硬解 `d3d11va`；实际 mpv 命令行确认包含 `--demuxer-readahead-secs=15 --demuxer-max-bytes=128MiB --audio-buffer=0.4 --network-timeout=15`。
- 真机恢复：该线路约 23 秒播完后触发重连，约 28 秒重新打开当前线路并继续出画，`boot.log` 记录新的切集，未停在前一断点。

## 真机证据

- `docs/verify-buffer-0.6.38-playing.png`：真机起播 CCTV-13，状态「出画」，硬解 `d3d11va`。
- `docs/verify-buffer-0.6.38-after.png`：线路结束并自动重连后继续播放。
- `docs/verify-buffer-0.6.38-home.png`：关闭播放页后应用保持正常。

## 产物

- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.38_x64_en-US.msi`（55.96 MiB），SHA-256 `5a01d82bfb1e1d61018af9b4021fa6054da11b8760004135fe01788dc8c527da`。
- 当前用户级安装：`C:\Users\Guoguo\AppData\Local\Programs\FluxHub\fluxhub.exe`，版本 0.6.38，SHA-256 `6958fd63aaa54fbd735356f21a1b185d95f27abca2fe3f0a52f5ed4ba28c64aa`。
- 安装报告：`user-install-report.json`。

## 数据状态

- EPG 保留：278 频道 / 15951 节目。
- 源管理配置未改：`allowPrivate=false`、无已配置源、启动刷新关闭。
