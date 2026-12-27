# FluxHub 0.6.55 变更说明（2026-12-20）

> 类型：评审意见 P0 落地 + 前端链路补齐（patch）｜基于 0.6.54；无接口破坏，`post_json` 默认行为不变。
> 对应评审意见：`docs/review-live-translation-2026-12-20.md` 的「批 1.5」与「P2 前端入口」。

## 改动

| 文件 | 改动 |
|------|------|
| `windows-shell/src/net_transport.rs` | ① 新增 `DEFAULT_JSON_TIMEOUTS`、`HttpError { Connect, Timeout, Http{status,body}, Other }`（含 `is_retryable/status` 与 `Display`）、`classify_http_error`（按 WinHTTP 错误码 12002 / 12007 / 12029 / 12030 / 12004 归类）；② 新增 `post_json_timed(..., timeouts)` 可配超时版本，`post_json` 变为薄封装（默认四元组逐字不变，标 `#[allow(dead_code)]` 保留兼容入口）；③ `request_once` 在 request handle 上再设一遍超时（`WinHttpSetTimeouts` + 4 个 `WINHTTP_OPTION_*_TIMEOUT`）；④ `scene_timeouts(receive_ms)` 场景超时换算；⑤ **`post_json_deadline`（F10 应用层 watchdog）**：工作线程执行请求、主线程 `recv_timeout(receive_ms)`，超时返回 `HttpError::Timeout`；`deadline_error` 用 loopback bind 判断「端口无监听」→ 判 `Connect` 立即熔断（F7）；在途上限 8 防线程堆积。 |
| `windows-shell/src/translate_online.rs` | 新增 `pub type TranslateError = net_transport::HttpError`；`translate_remote_timed` / `translate_batch_remote_timed`（`receive_ms=0` 沿用默认）走 `post_json_deadline` 并返回结构化错误；原 `translate_remote` / `translate_batch_remote` 为薄封装，调用方（含 `bilingual.rs`、`asr.rs`、`translate_batch_auto`）行为不变。新增 3 个真实 WinHTTP 回环单测（慢响应 → Timeout、HTTP 500 → `Http{500}`、无监听端口 → Connect 且不可重试）+ 2 个纯函数单测。 |
| `src/lib/components/PlayerView.svelte` | 新增「音频转译」入口：控制条与移动端轨道行各 1 个按钮 → 复用 `vsheet` 弹层，输入音频绝对路径与目标语种（留空自动反向），调用 `bridge.sendCommand('asr_translate_file', {path, to?})`；展示引擎/语种/段数、每段真时间轴、`text` 与 `translated`、缓存标记与 `degraded` 降级原因；不改 `HostBridge` 契约。 |
| `docs/bilingual-scenario-design-2026-12-19.md` | §6 新增 F10、§5 批 1.5 标已落地、§9.3 前置约束更新、§11/§12/目录同步。 |

## 新发现 F10

WinHTTP **同步模式**下，`WinHttpSetTimeouts`（session 与 request handle 均试过）与 `WINHTTP_OPTION_RECEIVE_TIMEOUT`（`WinHttpSetOption` 返回成功）都拦不住 `WinHttpReceiveResponse`：2.5s 慢后端在 receive=1000ms 时仍等满 2527ms 才返回。→ 场景超时必须由**应用层 deadline watchdog** 保证，不能只靠传输层参数；这是评审意见 P0-1 落地时补上的一层。另：deadline 超时后用 loopback bind 探「端口有无监听」，让 F7 的「连接被拒约 2.0s 才失败」在 1.2s deadline 下仍被正确归为 `Connect`（立即熔断），不误判成可重试的 `Timeout`。

## 验证

- `cargo test --bin fluxhub --offline`：**92 passed / 0 failed / 4 ignored**（0.6.54 为 87/0/4，新增 5 个单测）。
- 真机 `#[ignore]`（临时启动本机 Hy-MT3 `llama-server 127.0.0.1:8080`）：`translate_remote_live_local_llama`、`asr_translate_segments_live_local_llama`、`translate_file_core_live_zh_to_en` 全部 PASS（默认翻译路径与 ASR→MT 串联未破）。
- `npm run check`（tsc + vite build）通过；`probe:win` **102/0**；`probe:playlist` ALL PASS。
- 发布：`release.ps1 -Bump patch -SkipInstall` → `FluxHub_0.6.55_x64_en-US.msi`（94.81 MiB / 99,418,112 B，SHA-256 `CEA051B6…8EB`）；`user-install.ps1 -Msi` 覆盖 0.6.54 → 0.6.55 全项 PASS（exe SHA `7C8F80C1…`）；经 Explorer 启动 PID 35160，版本 0.6.55，`boot.log` 窗口与钩子就绪。
- 环境：临时 llama-server 已关、8080 释放、显存 300 MiB。

## 未完成

C4 流式切窗（`asr_stream`，路线 A）、批 2 `backend_router.rs`、批 1 `live_bilingual.rs`、批 5 声音翻译；译文缓存落盘/LRU 与转写缓存、manifest `engine`/`hotwords`、流式重译 `temperature=0`、在线免费模型真实 Key 实测。watchdog 超时后工作线程仍在后台跑到 WinHTTP 自身超时结束（上限 8 路），后续可用 `WinHttpCloseHandle` 跨线程取消进一步优化。
