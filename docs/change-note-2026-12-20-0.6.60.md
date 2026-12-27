# FluxHub 0.6.60 变更说明（2026-12-20）

> 类型：F10 残余收口 —— deadline watchdog 超时后**跨线程 `WinHttpCloseHandle` 取消在途请求**，阻塞中的同步 WinHTTP 调用立即返回，工作线程随即退出并归还 `ai_aux`/`mt` 在途配额；顺带消除 `cache_store` 捕获/比对代次的并行竞态（`ai_derived` 改显式捕获代次写入）｜patch +1｜基于 0.6.59；无新命令/事件/schema，内核零改动。
> 设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §6 F10 残余、§7.18 D3/F13、§11、§13.5。

## 1. 探针实测（先测后改）

本机 127.0.0.1 慢后端（TcpListener 阻塞不回响应）：

| 阶段 | 取消时机 | `WinHttpCloseHandle` 返回/耗时 | worker 返回耗时 | 错误码 | 对端 |
|------|----------|-------------------------------|-----------------|--------|------|
| 响应头未回（阻塞在同步 Send/Receive） | 请求发出后 500ms | TRUE / **0ms** | 500ms（≈取消时刻，立即） | **12017** `ERROR_WINHTTP_OPERATION_CANCELLED` | RST 10054 |
| 响应头 + 部分正文已到、正文卡住（阻塞在 `WinHttpReadData`） | 500ms | TRUE / **1ms** | 500ms | **6** `ERROR_INVALID_HANDLE` | RST 10054 |
| 随机取消竞态压测 | 0–25ms 随机 | 全部 TRUE | 最大 17ms（debug） | — | **300 轮 0 崩溃 / 0 卡死** |

结论：同步 WinHTTP（`WinHttpSetTimeouts`/`WINHTTP_OPTION_RECEIVE_TIMEOUT` 对 `WinHttpReceiveResponse` 无效，F10）可由另一线程关闭**请求句柄**打断；关闭后阻塞调用当场返回错误，工作线程随即 unwinding 并 `Drop(InflightGuard)` 归还配额。

## 2. 改动总表

| 文件 | 改动 |
|------|------|
| `windows-shell/src/net_transport.rs` | 新增 `CANCELLED_ERR`、`CancelToken`（`Mutex<CancelState>`：`Idle → Armed(usize) → Idle/Cancelled`；`attach`/`detach`/`is_cancelled`/`take_armed`/`cancel`，句柄只关一次、取消粘性）、`RequestGuard`（`stopped()` 在每个 WinHTTP 调用前检查；`Drop` 时 `detach` 告知所有权是否已被取消方接管，已接管则不再二次关闭）。`request_once` 拆为薄封装 + `request_once_cancellable(..., cancel: Option<&CancelToken>)`：`WinHttpOpenRequest` 后 `attach`（失败=已取消→自行关句柄返回），Send/Receive/QueryHeaders/ReadData 前后均检查 `stopped()`；其余调用点（`download_bytes`/`WinHttpTransport::fetch`/`resolve_live_entry*`）保持 `request_once` 不变。`post_json_timed` 拆出 `post_json_timed_cancellable`（每跳顶层与 `request_once_cancellable` 传入 cancel）。`post_json_deadline_task`：每次调用 `Arc<CancelToken>`，worker 持 clone；主线程 `recv_timeout` 超时 → `cancel.cancel()`（登记句柄则跨线程关闭）→ `deadline_error`（F7 loopback bind 判定不变）。`InflightGuard`/`post_json_deadline` 注释同步。新增 3 个单测：`f10_cancel_token_state_machine_hands_off_handle_ownership_once`、`f10_deadline_watchdog_cancels_stalled_request_and_releases_ai_aux_slot`（两阶段：头未回 / 读体卡住；断言 300ms deadline 按期 `Timeout`、对端感知断开、`deadline_inflight_task(TASK_AI_AUX)` 1.5s 内回到基线；测试服务器确认后持 listener 1.2s 防单连接测试误触发 F7 无监听判定）、`f10_cancel_close_race_stress`（默认 30 轮，`F10_STRESS_N` 可调；发版前手动跑 300 轮）。 |
| `windows-shell/src/backend_router.rs` | `cache_store` 改为写入时当前代次直接落库（`cache_insert_meta(..., expect_gen: Option<u64>, ...)` 传 `None`），消除「捕获 current_gen → 拿锁再比对」在并行测试/并发 bump 下偶发 false 的竞态；新增 `pub(crate) fn cache_store_if_gen(key, val, gen)`（`Some(gen)` 锁内比对，换台在途拒写）；`cache_insert_if_gen` 改走 `Some(gen)`，route 写入传 `Some(req.gen)`。新增回归单测 `cache_store_without_captured_gen_never_flakes_on_concurrent_bump`。 |
| `windows-shell/src/ai_derived.rs` | `infer_cached_with_cfg` 写缓存改 `cache_store_if_gen(key, text.clone(), gen)`：用开工时捕获的代次做锁内校验（比原 `cache_store` 语义更严格、无竞态窗口）。 |
| `package.json` / `package-lock.json` / `Cargo.toml` ×3 / `windows-shell/tauri.conf.json` / `src/lib/stores/marketModel.ts` / `Cargo.lock` ×2 | 版本 0.6.59 → 0.6.60（`release.ps1` 7 处同步）。 |
| `docs/bilingual-scenario-design-2026-12-19.md` | 文档头、§6 F10、§7.18 D3、§11、§12 同步 0.6.60。 |

## 3. 验证

| 项目 | 结果 |
|------|------|
| F10 定向测试（`cargo test … f10_`） | **3 passed**（状态机 / 双阶段端到端+配额归还 / 30 轮压测 max_worker_ms=16） |
| F10 竞态压测加量（`F10_STRESS_N=300`） | **300 轮通过**，0 崩溃 / 0 卡死，max_worker_ms=17ms |
| 全量 windows-shell（`cargo test --bin fluxhub --offline`，GNU 工具链） | **204 passed / 0 failed / 10 ignored**（0.6.59 为 200/0/10；+3 F10 +1 cache 回归），连跑 3 次稳定；ignored 真机用例未跑（无本机 8080 模型） |
| 内核 `--no-default-features --offline`（Git Bash 顺序跑） | `--lib` 315 / `host_contract_gate` 23 / `s1_core_gate` 23 / `s3_remote_gate` 3 / `s6_gate` 6 / `s7_gate` 15 / `s8_gate` 12 / `s9_gate` 26 / `selftest_gate` 4 / `shell_gate` 3 / `source_probe_dedup` 27 —— 全部 0 failed |
| 前端 | `npm run check`：191 modules，singlefile `index.html` 597.39 kB（gzip 189.01 kB） |
| 契约探针 | `probe:win` **102 / 0**；`probe:playlist` **ALL PASS** |
| 发布构建 | `release.ps1 -Bump patch -SkipInstall`：7 处同步 0.6.60；`FluxHub_0.6.60_x64_en-US.msi` **95.02 MiB**（99,639,296 字节，sha256 `a49369ac9627d28d5c9f1172bc1d7d368a18d06f57f18fe9a467bcbee1c354d6`） |
| 用户级安装 | `user-install.ps1 -Msi` 全项 PASS；已装 exe sha256 `bb5abe18e2658fd1023be0915fa597ecfb6c3b2b199130c71302c986dbff86cf`（== MSI payload）；exe 文件版本 0.6.60；HKCU `FluxHub 0.6.60` |
| 启动冒烟 | Explorer 启动 PID **36788**；`boot.log`：`[storage] 持久库 …\fluxhub.db · 回灌 EPG 278 频道/15951 节目`、`[cache] 译文缓存落盘已挂载 · 回灌 0 条 · 上限 2048`、`[window] setup ready`；`docs/ui-audit-0.6.41/verify-0.6.60/boot-0.6.60.png` 左下角 `v0.6.60` |

### 排查备注

- 端到端测试里单连接测试服务器在客户端被取消断开后会退出并释放端口，导致紧随其后的 `deadline_error` loopback bind 误判「无监听 → Connect」；已在测试服务器确认断开后持 listener 1.2s 消除该测试假象（F7 生产逻辑不变）。
- 全量并行单测下 `asr::tests::d4_asr_file_hits_the_shared_router_cache_pool` 暴露既有偶发：`cache_store` 先取 `current_gen` 再拿锁比对，期间其它单测调用全局 `bump_live_gen` 会偶发返回 false。本版把 `cache_store` 定义为“写入时当前代次落库”并另设 `cache_store_if_gen`（`ai_derived` 改用显式捕获代次），从语义上消除竞态；连跑 3 次全量稳定。

## 4. 已知限制与未完成

- 取消竞态：`RequestGuard::stopped()` 检查与紧随其后的 WinHTTP 调用之间仍有纳秒级窗口，若 watchdog 恰在此刻关闭句柄，该次 API 调用会收到 `6 INVALID_HANDLE`（不崩溃；300 轮随机时刻压测未出现异常）；这是「不持锁阻塞调用」与「跨线程关闭句柄」并存的固有最小窗口。
- 取消只关闭**请求句柄**；`session`/`connect` 仍由工作线程 unwind 时 Drop 关闭（压测验证无争用）。`WinHttpCloseHandle` 自身的同步 WinHTTP 超时设置仍无效（F10 本体），场景超时依旧由应用层 watchdog 保证。
- 沿袭 0.6.59：真实硅基流动 API Key 端到端未实测（待用户填 Key 后跑 `online_real_siliconflow_end_to_end` 或界面「在线试译」）；转写缓存 O5 未做；候选 D（多 ASR 仲裁）/ F（源质量归因）未编码；`asr_stream` 生产采集源为 FFmpeg dshow/文件窗口；电影/VOD 场景暂缓；图形字幕 PGS/VobSub OCR、断网降级真机构造、EPG 真流量重放未做。
