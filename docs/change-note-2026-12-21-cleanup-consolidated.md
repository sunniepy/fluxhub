# FluxHub 0.6.61 全栈清理轮 变更说明（汇总）

日期：2026-12-21｜版本：**0.6.61**（同版本重建 5 次，`-Bump none`）｜范围：Windows 壳（`windows-shell`）、内核库（`src-tauri`）、前端（`src`）、门禁测试（`src-tauri/tests`）
结论：**清理轮 5 个批次全部完成，无新命令、无数据/协议/几何变化；仅 5 处展示层文案与边界口径变化（见 §4），其余逐字不变。**

> 本文件是清理轮的总说明，逐批细节分别见：
> `docs/change-note-2026-12-21-cleanup-r1.md`（批次 1+2）、`-r2.md`（批次 3）、`-r3.md`（批次 4）、`-r4.md`（批次 5）、`-r5.md`（批次 6）。

---

## 1. 总览

| 批次 | 变更说明 | 内容 | 文件 | 行数 | 可观察差异 |
|---|---|---|---|---|---|
| 1+2 | `cleanup-r1.md` | 死代码/未引用导出删除 + clippy 机械修复 | 39 | +77 / −221（净 −144） | 无 |
| 3 | `cleanup-r2.md` | 去重：壳 `util.rs`、`input_common.rs` + 前端 `format.ts` | 25（22 改 + 3 新） | +183 / −231（净 −48） | `MarketView` 包体积文案等 3 处边界口径 |
| 4 / A1 | `cleanup-r3.md` | `fluxdown` ↔ `gallery_dl` 抽公共外部任务层 `external_task.rs` | 4（3 改 + 1 新） | 修改 +60 / −376，新增 309 行（净 −8） | gallery-dl 取消多 1 行日志 |
| 5 | `cleanup-r4.md` | 内核 3 份 `now_ms` 收口 + 壳 2 份 `powershell()` 构造器收口 | 7 | +91 / −95（净 −4） | 无 |
| 6 | `cleanup-r5.md` | `download.rs` 并入 `external_task.rs`，与 `gallery_dl` 同形 | 4 | +246 / −265（净 −19） | 直链任务 JSON 13→15 键等 4 处 |
| **合计** | — | — | **79 文件次**（含跨批重叠） | **约 +966 / −1,188，净 −222 行** | 见 §4 |

各批具体时间线：批次 1+2（12:20）→ 批次 3（12:45）→ 批次 4（12:58）→ 批次 5（13:11）→ 批次 6（13:18）。

---

## 2. 按主题的改动内容

### 2.1 死代码与未引用导出（批次 1）

- **Rust**：删除全仓零调用的 `backend_router::disk_attached()`；为 7 个模块中 21 处「仅单测使用」的构造器/观测口加 `#[cfg_attr(not(test), allow(dead_code))]`（`ai_derived`、`ai_voice`、`asr_stream`、`live_bilingual`、`live_state`、`net_transport`、`backend_router`），不删、不改成 `#[cfg(test)]`（跨模块单测仍要用）。
- **前端**：删除 11 个文件中的 16 个未引用导出（`slotRegistry`、`chronoModel`、`fluxFieldModel`、`intentQueue`、`playQueue`、`playerMode`、`slotStore`、`stateMemoryModel`、`themeStore`、`types/slots`、`marketModel`）及由此产生的孤儿符号，共 −115 行。
- **保留**：`verifyPackage`（`market_gate` 按源码字符串检查）、`clearLineHealth`（playlist 探针）、`__resetSettingsSync`（settings-sync 探针）、`osdStatus`（OSD 诊断口）。

### 2.2 clippy 机械修复（批次 1+2）

- `cargo clippy --fix` 自动修复 + 逐文件 diff 审查；4 处人工整理（去无用别名、合并 `#[derive(Default)]`、删除空 `if` 块等）。
- **clippy 告警**：壳 48 → **11** 条，内核库 30 → **13** 条；剩余均为参数个数、类型复杂度、文档格式等设计取舍类，后续批次无新增。
- 两处 `suspicious_open_options` 加 `#[allow]` + 原因注释（`download.rs` 非续传分支紧跟 `set_len(0)`；`relay.rs` 不能先 truncate 再写，否则 mpv 重载会读到空文件）。
- 未触碰「不建议动」项：主题 32 令牌双份（`theme_gate` 互校）、`bridge/index.ts` 预览桩、超大文件拆分。

### 2.3 壳公共层（批次 3 / 4 / 5 / 6）

| 新文件 | 收敛的重复 | 批次 |
|---|---|---|
| `windows-shell/src/util.rs`（103 行） | `CREATE_NO_WINDOW`（6 份常量 + 3 处魔数）、`now_ms() -> u64`（7 份且返回类型不一）、`where_exe`（3 份）、`powershell(script)` 构造器（2 份，仅 stdout 一行不同）、`utf16le` / `base64` | 3、5 |
| `windows-shell/src/input_common.rs`（32 行） | `own_window_is_foreground()`、`emit_key(app, key, state)`（`raw_mouse` ↔ `remote_keys` 各 2 份逐行相同）；两模块各自的 `static APP` 安装幂等守卫保持独立（两条监听线程不能共用） | 3 |
| `windows-shell/src/external_task.rs`（388 行：非测试 319 + 单测 69） | 三个下载引擎共用的任务生命周期：`Engine`（含 `json_engine`）、`State`（含 `Paused`）、`TaskInner`/`Task`、`Hub`（`next_id`/`insert`/`find`/`graveyard`）、`task_json`（15 键一份实现）、`task_id` / `cancel` / `list` / `remove` / `remove_in`、`kill_pid`、`spawn_worker` | 4、6 |

三引擎接入方式一致：各自保留 `static MGR: OnceLock<Mutex<Hub>>` + `const ENGINE`（目录、序号、日志前缀天然隔离，无跨引擎共享全局单例），`cancel`/`list`/`remove` 一行转发；引擎特有的探测、启动 JSON、worker 与直链的 WinHTTP 流/暂停续传/5 秒撤销窗口留在模块内。

| 模块 | 行数变化 | 保留内容 |
|---|---|---|
| `fluxdown.rs` | 739 → 580 | FFmpeg/外部引擎解析、进度解析、`probe`/`start`、worker |
| `gallery_dl.rs` | 492 → 336 | `build_command`、`push_tail`、`probe`/`start`、worker（`dest_dir` 统一改名 `save_path`） |
| `download.rs` | 1,029 → 929 | WinHTTP 流式 GET/Range 续传、`refresh_metrics`、`pause`/`resume`/`cancel`/`undo`/`reap`、文件名/路径工具、`default_dir` |

### 2.4 前端公共工具（批次 3）

新增 `src/lib/format.ts`（42 行）：

| 函数 | 来源 | 说明 |
|---|---|---|
| `readBase64(file)` | `EpgGrid`、`PlaylistImport` 完全同体 + `MarketView::fileToBase64` 近似体 | 统一一份 |
| `fmtClock(ms)` | `EpgGrid`、`ChronoRail` 的 HH:MM | 组件侧 `import { fmtClock as fmt }`，模板零改动；`PlayerView`/`SubtitleDemo` 的 mm:ss 语义不同，未合并 |
| `fmtBytes(n)` | `DownloadPanel`、`marketModel` | 采用 `DownloadPanel` 完整版（含非正/非有限守卫与 GB 档） |
| `stripHostPrefix(error, prefix)` | `EpgGrid` 与 `sourceModel` 的 `reason` | 共用核心逻辑，各自保留正则与导出名 |

门禁随迁：`host_contract_gate` 的 `readAsDataURL` 断言改为「`PlaylistImport` 调用 `readBase64(` + `format.ts` 含 `readAsDataURL`」，门禁意图不变。

### 2.5 内核 `now_ms` 收口（批次 5）

- `src-tauri/src/kernel/mod.rs` 新增唯一的 `pub fn now_ms() -> u64`；`kernel/event_bus.rs` 改为 `pub use super::now_ms;`（保留旧路径给既有调用方）；`shell/crash_hook.rs` 与 `shell/host_api.rs` 删除本地副本并引用内核版；`host_api.rs` 中 4 处需要 `i64` 落库/备份语义的位置显式 `as i64`。
- `remote_now_ms()`（`Instant` 单调时基）语义不同，保持原样。

---

## 3. 保持不变的关键口径

- 10 个外部任务命令（`fluxdown_*`、`gallerydl_*`）与 6 个直链命令（`download_*`）的签名、分发、错误串、日志前缀、返回体形状全部原样。
- `task_json` 的 15 个键同形；`list` 返回 `{tasks, dir}`（直链另带 `undoWindowMs: 5000`）；`remove` 返回 `{removed: id}`。
- 取消锁序：置取消位 → 置状态 → 取 pid → **释放管理器锁** → `kill_pid` → 返回任务 JSON。
- 直链下载的 Range 续传、暂停保留半截文件、5 秒撤销窗口与过期清理逻辑未改。
- 前端无新增/删除组件，无交互与布局变化。
- 清理轮未触碰 OSD、播放器、插件、主题等业务逻辑。

---

## 4. 可观察差异汇总（如实列全）

| # | 批次 | 差异 | 影响 |
|---|---|---|---|
| 1 | 3 | `fmtBytes` 统一后 `MarketView` 包体积文案：MB 由 2 位小数变 1 位（`64.00 MB` → `64.0 MB`）；≥1 GB 显示 `x.xx GB`（旧为很大的 MB 数）；非正值显示 `0 B` | 仅展示层；`DownloadPanel` 不变 |
| 2 | 3 | `readBase64` 统一后 `MarketView` 读文件失败的拒绝值为 `FileReader.error`（旧为固定文案 `Error('读取文件失败')`）；`onerror` 兜底文案仍在 | 仅异常路径文案 |
| 3 | 3 | `stripHostPrefix` 对 `undefined/null` 错误，`EpgGrid.reason` 回 `''`（旧为 `'undefined'`） | 仅异常路径文案；正常 `Error`/字符串输入一致 |
| 4 | 4 | gallery-dl 取消时多一行 `[gallery-dl] cancel id=gd-…` 日志（按确认统一都打）；fluxdown 原本就有 | 仅日志 |
| 5 | 6 | 直链任务 JSON 由 13 键变 15 键，新增 `"engine":"direct"` 与 `"pluginId":"com.acme.download-direct"`；`percent` 由 `f64` 变共享 `f32`（如 `33.333332`）；线程名 `dl-1` → `dl-dl-0001`；`createdMs` 与初始 `updatedMs` 取同一次时间戳 | 面板行为与显示不变（`DlTask` 这两字段本就可选且默认值相同，`percent` 只做 `toFixed(0)`/`Math.round`） |

另：批次 5 的 `tts::Runtime::started_ms` 由 `u128` 改 `u64`，`elapsedMs` 输出与语义不变；`crash_hook.rs` 仅 Unix 编译，Windows 上只做了同签名 import 替换，未实编。

---

## 5. 验证结果（最终状态）

| 检查项 | 结果 |
|---|---|
| `npm run check`（tsc + vite build） | ✅ 192 modules，0 错，`index.html` 约 600 kB |
| `npm run probe:win` | ✅ 102 passed / 0 failed |
| `npm run probe:playlist` / `probe:sync` | ✅ ALL PASS / ALL PASS |
| `windows-shell` 单测 | ✅ **220 passed / 0 failed / 11 ignored**（清理轮前 215，新增 5 个：`util` 2、`external_task` 3） |
| `windows-shell` clippy | ✅ 11 条既有告警，无 `dead_code`/`unused_imports`/新告警 |
| 内核 lib 单测 | ✅ 315 passed / 0 failed |
| 内核 lib clippy | ✅ 13 条既有告警，无新增 |
| Windows 可运行门禁 26 套 | ✅ 全 0 failed（`host_contract_gate` 23/0） |

**平台限定项（与基线一致，非本轮回归）**：`attached/audio/crash/crash_hook/first_frame/render_api/s2d/s2d_player` 需 Linux x11rb 或 `shell::s2d`；`s3_script`/`s4_gate` 的 quickjs 脚本宿主仅 Unix；`perf_gate` 的路径断言在 Windows 因 `\` 分隔符失败。

**已记录的偶发红（均与改动无关，单独复跑/重跑即过）**：`ai_summary` 全局态并发类 2 项、`net_transport::live_resolve_real_winhttp_local_pool_roundtrip`、`fluxdown::real_hls_download_with_local_ffmpeg_completes`。直链真跑单测 `download::real_download_resume_and_undo_against_local_server` 各轮均通过。

---

## 6. 同版本重建记录（均为 0.6.61）

| 轮次 | 变更说明 | MSI 大小 / sha256 | 安装后 exe / sha256 | 启动 PID / 截图（`docs/ui-audit-0.6.41/verify-0.6.61/`） |
|---|---|---|---|---|
| 批次 1+2 | `cleanup-r1.md` | 99,672,064 B / `D0933D56…24B0` | 29,708,682 B / `BFF45138…3C53` | 62300 / `boot-0.6.61-cleanup-r1.png` |
| 批次 3 | `cleanup-r2.md` | 99,659,776 B / `4997CD57…708F` | 29,653,394 B / `A478708D…5A22` | 70624 / `boot-0.6.61-cleanup-r2.png` |
| 批次 4 | `cleanup-r3.md` | 99,651,584 B / `21846A6C…91E0` | 29,654,334 B / `91E7EC9C…D9F59` | 64860 / `boot-0.6.61-cleanup-r3.png` |
| 批次 5 | `cleanup-r4.md` | 99,647,488 B / `9D41FB35…6AAA` | 29,666,942 B / `65474235…30DA` | 73772 / `boot-0.6.61-cleanup-r4.png` |
| 批次 6（最终） | `cleanup-r5.md` | 99,647,488 B / `E601F5FD…ABAE` | 29,635,109 B / `66C84A4B…8987` | 74204 / `boot-0.6.61-cleanup-r5.png` |

> 每次发版路径：`windows-shell/release.ps1 -Bump none -SkipInstall` → `windows-shell/user-install.ps1 -Msi <完整路径>` 覆盖安装 → 经 Explorer 启动验证（`boot.log` 有 `[window] setup ready`、钩子与 Raw Input 安装，主界面截图正常、宿主已连接）。
> 完整哈希见各批变更说明。

---

## 7. 文件级改动索引

### 新增（4）

- `windows-shell/src/util.rs`（103 行）
- `windows-shell/src/input_common.rs`（32 行）
- `windows-shell/src/external_task.rs`（388 行）
- `src/lib/format.ts`（42 行）

### 修改（按区域）

- **Windows 壳**：`main.rs`（仅 `mod util; mod input_common; mod external_task;`）、`fluxdown.rs`、`gallery_dl.rs`、`download.rs`、`asr.rs`、`tts.rs`、`ai_derived.rs`、`asr_stream.rs`、`backend_router.rs`、`bilingual.rs`、`player.rs`、`raw_mouse.rs`、`relay.rs`、`remote_keys.rs`、`translate_online.rs`、`ai_voice.rs`、`live_bilingual.rs`、`live_state.rs`、`net_transport.rs`
- **内核**：`kernel/mod.rs`、`kernel/event_bus.rs`、`shell/crash_hook.rs`、`shell/host_api.rs`，以及批次 2 clippy 涉及的内核文件（`kernel/storage.rs`、`kernel/installer.rs`、`plugins`、`seam`、`shell` 等处）
- **前端**：`components/EpgGrid.svelte`、`ChronoRail.svelte`、`PlaylistImport.svelte`、`DownloadPanel.svelte`、`MarketView.svelte`；`stores/marketModel.ts`、`sourceModel.ts`、`chronoModel.ts`、`fluxFieldModel.ts`、`intentQueue.ts`、`playQueue.ts`、`playerMode.ts`、`slotStore.ts`、`stateMemoryModel.ts`、`themeStore.ts`；`slotRegistry.ts`、`types/slots.ts`
- **测试**：`src-tauri/tests/host_contract_gate.rs`（仅 `readAsDataURL` 两处断言随迁）

### 回滚与备份

- 批次 3–6 原码备份：`.workbuddy/tmp/opt-backup-2026-12-21-b{3,4,5,6}/`（批次 1+2 的起始备份目录后续已不在工作区，回滚以各变更说明 + 源码为准）。
- 补丁脚本：`.workbuddy/tmp/batch{3,4,5,6}_patch.py`；文档同步脚本 `.workbuddy/tmp/doc_sync_b{3,4,5,6}.py`。

---

## 8. 遗留与未做项

- 清理候选清单中的全部批次（1+2、3、4/A1、5、6）均已完成，**无遗留拆分项**。
- 刻意不动：主题 32 令牌双份（`theme_gate` 互校）、`src/lib/bridge/index.ts` 预览桩、超大文件拆分、`remote_now_ms()`（单调时基，与 `now_ms` 语义不同）。
- 非本轮范围的前序残留：OSD 真机 long-lived sticky + transient 可控验证（无真机可控事件源）；OSD 可见盒阻塞其自身矩形点击；sticky 悬停只触发 `title` 不暂停。另：电影解禁前置、提示工程复测方案等仍按前序结论暂缓。
