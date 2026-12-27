# FluxHub 0.6.39 变更说明

日期：2026-12-19

## 本版改动

延续 0.6.38 的直播卡顿/缓冲工作。播放器侧参数已到上限（15s 预读 / 128MiB / 0.4s 音频缓冲 / 15s 超时），源端卡顿无法再靠调缓冲解决；本版处理剩下的两个应用侧缺口。

### 1. 修复欠载边沿标志跨线路不复位

- `windows-shell/src/player.rs` 把 `was_cache_underrun` 抽成 `UnderrunEdge` 上升沿检测器，在 `file-loaded` 与 `playback-restart` 时复位。
- 原先同一 mpv 进程跨 `loadfile`（重连、切备用、切集）共用一次初始化的布尔；上一条线路停在 `underrun=true` 时，新线路首帧的欠载翻转被当成「无新边沿」吞掉，前端 20 秒 3 次的计数少算一次，换线被推迟甚至错过。
- 纯逻辑部分补两条单测：单次上升沿计一次、复位后新线路首个欠载可独立计次。

### 2. 直播入口预解析（轮询池 / 301-302 跳转）

- 针对昨天定位的问题：CCTV-6 高质量线路①的入口是 301/302 轮询池，约 3/4 请求落到坏节点（连接重置 / 404），mpv 单次请求几乎必然拿到坏地址，表现为「画质好但点不开」。
- `windows-shell/src/net_transport.rs` 新增有界重试解析内核 `resolve_live_entry_with`：每次尝试从原始入口重走跳转链，逐跳做 SSRF 校验，只有走到 200 且正文是 HLS 播放列表（`#EXTM3U`）才算成功；4 次尝试、合计 8 秒预算，超时即放弃。
- 新增 `live_resolve` 宿主命令（纯诊断/预解析，不写配置、不碰播放状态）；`play_open` 与 `player_cmd load` 在把地址交给 mpv 前调用它，把轮询池入口换成真实落地地址。解析失败一律回退原 URL，不破坏本来就正常的源。
- 身份保持原样：事件的 `url`、前端 `activeUrl`、队列下标仍用原始地址，只有交给 mpv 的那一串换成解析后的地址，避免恢复候选匹配错位。
- 补 5 条单测：轮询池重试到好节点并返回含端口/token 的绝对落地地址、坏节点 404 后重试成功、200 的 HTML 错误页被拒、私网跳转目标在发请求前被 SSRF 拦下、`#EXTM3U` 识别容忍 BOM。

## 验证结果

- `npm run check`：通过（tsc + vite build）。
- `npm run probe:playlist`：全部通过。
- `npm run probe:win`：59 项通过，0 失败。
- Windows 壳单测（`cargo test --offline`）：25 通过 / 0 失败 / 1 忽略（外网 EPG，预期）。
- 内核 crate 在该 Windows 目标上因 Linux S2D 的 `libc` 依赖无法单独编译（既有约束，与本次改动无关）；壳 crate 以 `default-features=false` 依赖内核，MSI 构建正常。
- 用户级安装校验：全项通过，安装 exe 与 MSI payload 哈希一致（`A16CCBFE050CD1FC...`）。
- 真机启动：PID 21788 存活，版本 0.6.39，`boot.log` 回灌 EPG 278 频道/15951 节目，数据完好。
- 安装二进制含 `live_resolve` 命令字符串。

## 验证补强（2026-12-19 第二轮：真机网络路径）

- 首轮 5 条解析器单测全部是**注入假 fetch 的纯逻辑测试**，从未走真实 WinHttp 网络栈。补一条集成测试 `live_resolve_real_winhttp_local_pool_roundtrip`：本地起 HTTP 服务模拟 301/302 轮询池（入口第一次跳坏节点 404、第二次跳好节点 200 + `#EXTM3U`），注入**生产同款真实 `request_once`** 给 `resolve_live_entry_with`，断言返回好节点的绝对落地地址（含端口）、入口被轮询两次。
- 结果：**一次通过（0.07s）**。证明「轮询池 → 坏节点 → 重试 → 好节点 → 返回绝对落地地址」在真实网络栈下成立，不是只靠假数据。
- 回归：壳单测 26 passed / 0 failed / 1 ignored；`npm run check`、`probe:playlist`、`probe:win`（59/0）全过。
- 本轮只加测试代码（`#[cfg(test)]`，不进生产二进制），产品逻辑零改动，**不重新发版**；当前安装仍是 0.6.39，行为与已发布版一致。

## 未完成的验证

- 未真机重放 CCTV-6 问题源本身：该源是第三方轮询池，命中节点随时段变化，无法提供可重复的验收证据。但其**全链路**（真实 WinHttp + 301/302 轮询 + 重试 + HLS 判定 + 落地地址回传）已由本地确定性服务器 + 生产同款网络栈的集成测试覆盖，纯逻辑分支另由 5 条单测覆盖。

## 产物

- MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.39_x64_en-US.msi`（55.96 MiB），SHA-256 `2bce5933daca4937eb1b1ea047d321e233e295bf4b97199cf750b7ebf57e8c5b`。
- 当前用户级安装：`C:\Users\Guoguo\AppData\Local\Programs\FluxHub\fluxhub.exe`，版本 0.6.39。
- 安装报告：`user-install-report.json`。

## 数据状态

- EPG 保留：278 频道 / 15951 节目。
- 源配置未改；`allowPrivate` 保持 false。
