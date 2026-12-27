# FluxHub 0.6.61 全栈清理轮（批次 6：`download.rs` 并入公共外部任务层，与 `gallery_dl` 同形）

日期：2026-12-21 13:18｜版本：0.6.61（再次同版本重建，`-Bump none`）｜改动面：**4 文件，均为 Windows 壳**，**+246 / −265（净 −19 行）**。无新命令、无前端/内核改动、无协议/几何变化

> 背景：用户「下载.rs 也并入公共层，跟画廊_dl 保持一致」。批次 4 曾把直链下载 `download.rs` 以「带 Range 续传/暂停/撤销窗口」为由保留在外；本轮按用户要求把它也收进 `external_task.rs`，与 `gallery_dl` / `fluxdown` 共用同一套 `Task` / `Hub` / `State` / `task_json` / `task_id` / `remove` / `spawn_worker`，直链特有的 WinHTTP 流与暂停/撤销语义留在模块内。
> 原码备份：`.workbuddy/tmp/opt-backup-2026-12-21-b6/`（4 个原文件，可整文件回滚）；补丁脚本 `.workbuddy/tmp/batch6_patch.py`。

## 1. `external_task.rs`（309 → 388，+101 / −22）：结构取三引擎并集

| 扩展项 | 说明 |
|---|---|
| `Engine.json_engine` | 新增字段：`task_json` 的 `engine` 值。直链的日志/锁错误串前缀是 `download`，但前端下载面板的引擎路由名是 `direct`（`DownloadPanel.svelte` 的 `engineOf = t.engine ?? 'direct'`，按钮分支按 `engine === 'direct'` 走 `download_*` 命令），所以把「日志名」与「前端路由名」拆成两个字段。`fluxdown` / `gallery-dl` 两个值不变 |
| `State::Paused` | 新增 `Paused`（`as_str() == "paused"`）；`fluxdown` / `gallery-dl` 从不产生该状态，输出不变 |
| `Task` 新增字段 | `pause: AtomicBool`、`worker: AtomicBool`、`undo_deadline: Mutex<Option<Instant>>`、`sample: Mutex<(Instant, u64)>`——只在 `download` 使用，其它引擎保持零值；`Task::new` 统一初始化 |
| `Task` 新增方法 | `set_state`（置状态并刷新 `updated_ms`）、`state()`（锁污染退回 `Failed`）、`set_error`——即原 `download::Task` 的三个方法，提到共用结构 |
| `Hub` 新增字段/方法 | `graveyard: VecDeque<(String, Instant)>`（仅 `download` 的 5s 撤销窗口使用）；`find()` 由私有改 `pub`（下载的暂停/继续/撤销与测试要按 id 取任务） |
| `task_json` | `engine` 改取 `eng.json_engine`；`undoRemainingMs` 由 `Task::undo_deadline` 现算（`deadline.saturating_duration_since(now)`），`None` 恒 0——`fluxdown` / `gallery-dl` 仍与合并前逐字一致 |
| `remove_in` | 把 `remove` 的「已持锁」逻辑抽出公开；状态判据补上 `Paused`（`Queued / Running / Paused` 均拒删）。`fluxdown` / `gallery-dl` 不会出现 `Paused`，行为不变；`download` 原先就拒删 `Paused`，正好复用 |
| 新增单测 | `paused_task_is_active_and_undo_deadline_is_serialized`：`set_state(Paused)` → JSON `state=="paused"`；无期限 `undoRemainingMs==0`、写 5s 期限后落在 1..=5000；`remove_in` 对 Paused 报「任务仍在进行」 |

## 2. `download.rs`（1029 → 929，+143 / −243）：只留直链独有的东西

| 删除的私有副本 | 替换为 |
|---|---|
| 本地 `State`（含 `Paused`） | `external_task::State` |
| 本地 `Task`（state/error/bytes 原子量/created/updated/sample/speed/worker/cancelled_at）与 `Task::new`/`set_state`/`state`/`set_error`/`sample_speed`/`to_json` | `external_task::Task`；本地只留 `sample_speed(task, done, prev)`、`refresh_metrics(task)`（折算 `percent` 与 Running 时测速）、`to_json(task)`（刷新后调共用 `task_json(&task, &ENGINE)`）、`bytes_done` / `set_bytes_total` / `reset_bytes` / `add_bytes` 四个小存取器 |
| 本地 `Manager { tasks, graveyard, seq, dir }`、`MGR`、`find_task` | `static MGR: OnceLock<Mutex<Hub>>`、`manager()`、`lock_mgr()`（错误串仍 `download: 管理器锁已污染`）、`hub.find(&id).cloned()` |
| 本地 `task_id` | `external_task::task_id(args, "download_*")`（错误串 `download_pause: 缺少任务 id` 等同形） |
| `start` 里手写 `mgr.seq += 1; format!("dl-{:04}")` + 直接 `spawn` 线程（`THREAD_SEQ`） | `mgr.next_id(&ENGINE)`（`dl-0001` 格式不变）+ `Task::new` + `mgr.insert` + `external_task::spawn_worker` |
| `remove` 手写检查/移除 | 先 `reap` 再 `external_task::remove_in(&mut mgr, args, &ENGINE)`（错误串与判据同前） |
| 本地 `list` 里逐任务 `to_json` 后拼 3 键 | 仍保留 `{ tasks, dir, undoWindowMs }` 形状（`undoWindowMs` 是直链面板契约），任务数组改用共用 `task_json` 生成 |

**保留在 `download.rs`**：WinHTTP 流式 GET（`Handle` / `wide` / `win_err` / `query_*` / `parse_content_range` / `stream_download` / `resolve_redirect`）、`run_task` 状态收尾、`wait_worker`、`file_name_from_url` / `percent_decode` / `sanitize_name` / `resolve_save_path`、`default_dir()`（`pub(crate)`，`fluxdown`/`gallery_dl` 仍在用）、`pause` / `resume` / `cancel`（5s 撤销窗口）/ `undo` / `list` / `remove` 六个命令入口与 `reap` 撤销过期清理。

新增 `const ENGINE`：`engine: "download"`、`json_engine: "direct"`、`plugin_id: PLUGIN_ID`、`id_prefix: "dl"`、`command: "download"`。`fluxdown.rs` / `gallery_dl.rs` 各加一行 `json_engine`（值不变，保证共用结构字面量完整）。

## 3. 可观察差异（如实列全）与保持不变项

**差异（均不影响功能与前端显示）**
1. `download_list` / `download_start` 等返回的任务 JSON 从 13 键变为与另两引擎相同的 **15 键**：新增 `"engine": "direct"` 与 `"pluginId": "com.acme.download-direct"`。前端 `DlTask` 本就把这两个字段设为可选且默认值恰好就是 `direct` / 对应插件 id，`DownloadPanel` 行为不变。
2. `percent` 字段由 `f64` 变为共享 `TaskInner` 的 `f32` 序列化（如 `33.333332` 而非 `33.333333333333336`）；前端只用 `toFixed(0)` / `Math.round` 展示，显示结果一致。
3. 下载线程名由 `dl-<自增序号>`（`dl-1`、`dl-2`…）改为共用的 `{prefix}-{id}` 约定（`dl-dl-0001`，与 `fx-fx-0001` / `gd-gd-0001` 同形）；仅调试器/线程转储可见。
4. 建任务时 `createdMs` 与初始 `updatedMs` 取同一次 `now_ms()`（原为两次独立调用，可能差 1ms）。

**逐字不变**
- 错误串：`download: 管理器锁已污染`、`download_start: …`（未启用/缺少 url/只支持 http(s)/URL 校验）、`download_pause/resume/cancel/undo/remove: …` 全部原样；`remove` 对 `Running/Queued/Paused` 仍报「任务仍在进行，请先取消」。
- 日志：`[download] start …`、`done …`、`paused …`、`cancelled …`、`failed …`、`cancel id=…（5s 内可撤销）`、`undo id=… → paused（N 字节已保留）`、`撤销窗口已过，清理任务 … 与半截文件` 全部原样。
- 语义：Range 续传与 200 截断重下、暂停保留半截文件、5s 撤销窗口与 `undoRemainingMs`、`reap` 过期删文件、`list` 的 `{tasks, dir, undoWindowMs: 5000}`、`resume` 等旧 worker 退出（≤5s）、`pause`/`undo` 的状态流转，均未改。
- 原 `download.rs` 的 5 个单测（文件名、Content-Range、savePath 解析、重定向、本机 HTTP 真跑完整/暂停续传/取消撤销/短响应）全部保留并通过。

## 4. 检查

| 项 | 结果 |
|---|---|
| `cargo check` 壳 | ✅ 0 错 0 告警 |
| `cargo test --manifest-path windows-shell/Cargo.toml --offline` | ✅ **220 passed / 0 failed / 11 ignored**（219 + 1 个 `external_task` 新单测）；`download::tests::real_download_resume_and_undo_against_local_server` 真跑通过 |
| clippy（壳） | ✅ 仍 11 条既有告警，`download.rs` / `external_task.rs` 0 条 |
| `npm run check` / `probe:win` / `probe:playlist` / `probe:sync` | ✅ 192 modules、102-0、ALL PASS、ALL PASS（经 `release.ps1`） |
| 内核 lib 单测 | ✅ 315 passed / 0 failed（内核未改，复跑确认） |
| Windows 可运行门禁 26 套 | ✅ 全 0 failed（含唯一读壳源码的 `host_contract_gate` 23/0） |

偶发红记录：本轮首次全量跑壳单测时 `net_transport::tests::live_resolve_real_winhttp_local_pool_roundtrip` 与 `fluxdown::tests::real_hls_download_with_local_ffmpeg_completes` 各失败一次；下一次全量 `ai_summary::tests::stale_generation_never_enters_summary_window` 失败一次；三个都是此前记录过的并发/计时类偶发项，单独复跑均通过，随后完整一轮 **220/0** 通过；`download::tests::real_download…` 各轮均通过。

## 5. 发版与真机

- `release.ps1 -Bump none -SkipInstall` → MSI **99,647,488 B**（95.03 MiB），sha256 `E601F5FD65533E0087A4D59B33C0B7E639C1DD45C07D7530EE9A87F261B3ABAE`。
- `user-install.ps1 -Msi <绝对路径>` 覆盖安装 → exe **29,635,109 B**，sha256 `66C84A4BB2FFC80652CEE72B12DD602ACDE2C30052176FE94F941D3F9C5E8987`。
- 经 Explorer 启动 **PID 74204**；`boot.log` 有 `[window] setup ready`、钩子与 Raw Input 安装；截图 `docs/ui-audit-0.6.41/verify-0.6.61/boot-0.6.61-cleanup-r5.png`（Chrono Rail 主界面正常、`v0.6.61`、宿主已连接）。

## 6. 清理轮状态

- 批次 1+2（r1）、3（r2）、4/A1（r3）、5（r4）、6（本文件）全部完成；三个下载引擎共用一份任务生命周期层，无遗留拆分项。
