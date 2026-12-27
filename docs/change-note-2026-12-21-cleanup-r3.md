# FluxHub 0.6.61 全栈清理轮（批次 4 / A1：`fluxdown` ↔ `gallery_dl` 公共外部任务层）

日期：2026-12-21 12:58｜版本：0.6.61（再次同版本重建，`-Bump none`）｜改动面：**4 文件**（Windows 壳 2 改 + 1 新、`main.rs` 加一行 `mod`），修改 3 文件 **+60 / −376**，新增 `external_task.rs` **309 行**（非测试 258 + 单测 51）；合计 1,223 行 vs 合并前 1,231 行，**净 −8 行**。无新命令、无协议/几何/前端/内核改动

> 背景：承接 `docs/change-note-2026-12-21-cleanup-r2.md`（批次 3）；本轮按用户确认的 A1 方案默认值执行：模块名 `external_task.rs`、取消日志统一都打、线程名照抄、`resolve_binary`/`resolve_external` 的「配置→`is_file`→`where_exe`」不并。
> 原码备份：`.workbuddy/tmp/opt-backup-2026-12-21-b4/`（`fluxdown.rs`、`gallery_dl.rs`、`main.rs`）；补丁脚本 `.workbuddy/tmp/batch4_patch.py`。

## 1. 新增 `windows-shell/src/external_task.rs`（309 行；`main.rs` 增 `mod external_task;`）

只下沉两个外部引擎**语义完全一致**的任务生命周期，不碰 `probe` / `start` 的 JSON 形状，不收 worker：

| 公共件 | 说明 |
|---|---|
| `Engine` | 引擎元数据 4 字段：`engine`（`"fluxdown"` / `"gallery-dl"`，管理器锁错误串与日志前缀）、`plugin_id`（指向各模块 `PLUGIN_ID`）、`id_prefix`（`"fx"` / `"gd"`）、`command`（`"fluxdown"` / `"gallerydl"`，`_start`/`_cancel`/`_remove` 错误串前缀） |
| `State` + `as_str()` | `Queued / Running / Done / Failed / Cancelled` 唯一一份 |
| `TaskInner` | 两模块字段的并集：`state, bytes_done, bytes_total, percent, speed_bps, error, tail, created_ms, updated_ms`；fluxdown 写 bytes/speed，gallery-dl 写 tail，未用字段保持零值 |
| `Task` + `Task::new` | 公共任务骨架，路径字段统一名 `save_path`（fluxdown 是文件路径、gallery-dl 是目录，`task_json` 都进 `savePath`）；`new` 初始 `Queued` 且 `created_ms = updated_ms = now_ms()` |
| `Hub { tasks, seq, dir }` | 单引擎任务注册表（**普通结构体**）：`new` / `next_id(eng)`（`{prefix}-{:04}`，只增不回退）/ `insert(task)` / `find` |
| `task_json(t, eng)` | 15 键同形序列化：`engine`/`pluginId` 取自 `Engine`；`speedBps` 仍按 `if state == Running { speed } else { 0 }`；锁污染时回 `Failed` + `任务状态锁已污染` + 时间为 0 |
| `task_id` / `cancel` / `list` / `remove` | `cancel` 保持原锁序：置取消位、置 `Cancelled`+`updated_ms` → 取 pid → **释放管理器锁** → `kill_pid` → 统一打 `[{engine}] cancel id=…` |
| `kill_pid` | Windows `taskkill.exe /PID … /T /F` + `CREATE_NO_WINDOW`；非 Windows `kill -9` |
| `spawn_worker(eng, id, f)` | 线程名照抄 `{prefix}-{id}`（即 `fx-fx-0001`/`gd-gd-0001`，前缀重复一次的历史行为保留）；失败映射 `{command}_start: 启动工作线程失败：{e}` |

单测 2 个（51 行）：`hub_ids_increase_monotonically_and_survive_removal`（序号递增、清空后不回退）、`cancel_and_remove_follow_state_rules`（排队中 remove 拒绝 → cancel 置 `cancelled` 且 JSON 的 `id/state/engine/pluginId` 正确 → remove 成功 → 再 cancel 报不存在；不依赖真实进程）。

## 2. 两模块改动（只留引擎解析、`probe`/`start` 与 worker）

| 模块 | 行数 | 保留内容 | 删除的私有副本 |
|---|---|---|---|
| `fluxdown.rs`（CRLF 保持） | 739 → 579（+25 / −185） | `Cfg`/`load_cfg`、`resolve_external`、`Engines`/`resolve_engines`、`output_name_for_url`、`unique_path`、`parse_duration_us`、`ProgressAcc`/`apply_progress_line`、`set_failed`/`finish_ok`、`run_ffmpeg`、`run_external`、`run_task`、`probe`、`start`、2 个测试 | `State`、`TaskInner`、`Task`、`Manager`、`MGR`/`manager`（改 `Hub`）、`task_json`、`kill_pid`、`task_id`、`find_task`、`cancel`、`list`、`remove` |
| `gallery_dl.rs`（CRLF 保持） | 492 → 335（+34 / −191） | `load_binary_cfg`、`resolve_binary`、`build_command`、`push_tail`、`run_task`（轮询取消改调 `external_task::kill_pid`）、`probe`、`start`、2 个测试 | 同上（`dest_dir` 统一改名 `save_path`） |

两模块各自保留 `static MGR: OnceLock<Mutex<Hub>>` 与 `const ENGINE: Engine`（fluxdown 目录 `default_dir()`，gallery-dl `default_dir().join("gallery")`），`cancel`/`list`/`remove` 各为一行转发；`start` 改为 `mgr.next_id(&ENGINE)` → `Task::new(…, save_path)` → `mgr.insert` → `external_task::spawn_worker` → `task_json(&task, &ENGINE)`。gallery 测试里手写的 `Task` 字面量改为 `Task::new(…)`。

### 2.1 与方案稿的一处实现偏差（如实说明）

方案草图里的 `Hub::create(eng, url, file_name, path)` 落成 **`Hub::next_id` + `Hub::insert`** 两步：fluxdown 的默认文件名要拿分配到的 id 做兜底（`output_name_for_url(url, &id)`），`save_path` 又依赖文件名，先拿 id 再建任务才能保持原顺序。

### 2.2 保持逐字不变的口径

| 项 | fluxdown | gallery-dl | 共用实现 |
|---|---|---|---|
| 管理器锁污染 | `fluxdown: 管理器锁已污染` | `gallery-dl: 管理器锁已污染` | `{engine}: 管理器锁已污染` |
| cancel 错误串 | `fluxdown_cancel: 缺少任务 id / 任务不存在：{id} / 任务状态为 {state}，无法取消` | `gallerydl_cancel: …` | `{command}_cancel: …` |
| remove 错误串 | `fluxdown_remove: 任务不存在：{id} / 任务仍在进行，请先取消` | `gallerydl_remove: …` | `{command}_remove: …` |
| `task_json` | 15 键；bytes/speed 实时，`speedBps` 仅 Running 时非 0 | 15 键；bytes/speed 恒 0，`percent` 实时 | 同形一份（gallery 未写 bytes/speed 仍为 0，输出一致） |
| 返回体 | `list` → `{tasks, dir}`；`remove` → `{removed: id}`；`cancel` → 任务 JSON | 同 | 同 |
| ID/目录/线程名 | `fx-0001…`、`default_dir()`、`fx-fx-0001` | `gd-0001…`、`default_dir()/gallery`、`gd-gd-0001` | 原样 |

### 2.3 唯一可观察差异

- gallery-dl 取消时多一行日志 `[gallery-dl] cancel id=gd-0001`（按用户确认「统一都打」）；fluxdown 原本就有。除此之外 JSON、错误串、状态流转、日志均不变。

## 3. 检查（全套）

| 项 | 结果 |
|---|---|
| `cargo check --manifest-path windows-shell/Cargo.toml` | ✅ 0 错 0 告警 |
| `npm run check` | ✅ 192 modules，0 错，600.19 kB |
| `probe:win` / `probe:playlist` / `probe:sync` | ✅ 102-0 / ALL PASS / ALL PASS |
| `cargo test --manifest-path windows-shell/Cargo.toml` | ✅ **218 passed / 0 failed / 11 ignored**（216 + 2 个 `external_task` 单测）；clippy 11 条已知告警，新文件 0 条 |
| 内核 lib | ✅ 315 passed / 0 failed |
| Windows 可运行门禁 26 套 | ✅ 全 0 failed（chrono 11、host_contract 23、market 14、s5 9 等；`crash_gate` 为 unix-only 既有不可编译项，未计入） |
| 前端/内核源码改动 | 无（仅 `npm run check` 重建 `src-tauri/assets` 产物） |

偶发红记录：本轮首次全量跑 `windows-shell` 单测时 `fluxdown::tests::real_hls_download_with_local_ffmpeg_completes` 失败一次（`assert_eq!(state, "done")`）；随后单跑、连跑 3 次全量、连跑 5 次该单测均通过（0.5–0.6s/次）。worker 逻辑本次未改，判断为并行负载下本机 FFmpeg 启停偶发，非本轮引入。

## 4. 发版与真机

- `release.ps1 -Bump none -SkipInstall` → MSI **99,651,584 B**（95.04 MiB），sha256 `21846A6C1F625B1EA0185BB0238486C57543424485F1926E060285BDF05C91E0`。
- `user-install.ps1 -Msi <绝对路径>` 覆盖安装 → exe **29,654,334 B**，sha256 `91E7EC9C28829E911D534EAFD4D89C9E5A205C454055C230376FC91B881D9F59`。
- 经 Explorer 启动 **PID 64860**，`boot.log` 出现 `[window] setup ready`、钩子与 Raw Input 正常安装；截图 `docs/ui-audit-0.6.41/verify-0.6.61/boot-0.6.61-cleanup-r3.png`（Chrono Rail 主界面正常、`v0.6.61`、宿主已连接）。

## 5. 残留（未做）

- 内核 3 份 `now_ms`（`kernel/event_bus.rs` 已 `pub`，`shell/crash_hook.rs`、`shell/host_api.rs` 未收）。
- `asr.rs` / `tts.rs` 两份 `powershell()` 构造器（仅 stdout 重定向不同）。
- `download.rs`（直链下载，1,029 行）不并入 `external_task`：带 Range 续传/暂停/撤销窗口，语义差异大。
