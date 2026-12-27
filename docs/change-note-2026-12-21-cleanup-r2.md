# FluxHub 0.6.61 全栈清理轮（批次 3：去重 —— 壳 `util`/`input_common` + 前端 `format.ts`）

日期：2026-12-21 12:45｜版本：0.6.61（再次同版本重建，`-Bump none`）｜改动面：**25 文件**（Windows 壳 14 改 + 2 新 / 前端 7 改 + 1 新 / 门禁测试 1 改），**+183 / −231 行（净 −48）**，无新命令、无协议/几何变化；仅一处界面文案口径统一（见 §3）

> 背景：承接 `docs/change-note-2026-12-21-cleanup-r1.md`（批次 1 死代码 + 批次 2 clippy）。本轮只做清单里的**批次 3 去重**：`util.rs` 的 `where_exe`/`now_ms`/`CREATE_NO_WINDOW`、`input_common.rs` 的 `own_window_is_foreground`/`emit_key`、`src/lib/format.ts` 的 `readBase64`/`fmtClock`/`fmtBytes`/`stripHostPrefix`。批次 4（`fluxdown.rs` ↔ `gallery_dl.rs` 公共外部任务层）仍未做。
> 原码备份：`.workbuddy/tmp/opt-backup-2026-12-21-b3/`（`windows-shell-src`、`src`）。

## 1. Rust（Windows 壳）：新增 `util.rs` 与 `input_common.rs`

### 1.1 `windows-shell/src/util.rs`（新，40 行）

| 收敛的重复 | 原来几份 | 合并后 |
|---|---|---|
| `CREATE_NO_WINDOW = 0x0800_0000` | 6 处常量定义（`asr` / `asr_stream` / `bilingual` / `fluxdown` / `gallery_dl` / `tts`）+ 3 处魔数字面量（`player.rs` 两处、`relay.rs` 一处 `// CREATE_NO_WINDOW`） | `util::CREATE_NO_WINDOW` 一份，全部改引用 |
| `now_ms()` | 7 份且返回类型不一：`u64` ×5（`ai_derived` `pub`、`download`、`fluxdown`、`gallery_dl`、`relay`）、`i64`（`backend_router`）、`u128`（`tts`） | `util::now_ms() -> u64` 一份；`backend_router` 唯一调用点 `as i64`；`tts::Runtime::started_ms` 改 `u64`（`elapsedMs` 仍是非负毫秒，输出同语义） |
| `where_exe(name)` | 3 份逐行相同（`asr.rs` / `fluxdown.rs` / `gallery_dl.rs`） | `util::where_exe` 一份 |

- `util.rs` 自带 1 个单测 `now_ms_is_a_unix_millisecond_stamp`（守住「毫秒而不是秒/微秒」口径）。
- 各模块同步删掉因此不再使用的导入（`SystemTime`/`UNIX_EPOCH`、`serde_json::json`、`tauri::Emitter`、`GetForegroundWindow`/`GetWindowThreadProcessId` 等），无行为变更。

### 1.2 `windows-shell/src/input_common.rs`（新，32 行）

| 收敛的重复 | 原来几份 | 合并后 |
|---|---|---|
| `own_window_is_foreground()`（只比 PID 的前台判定） | 2 份逐行相同（`raw_mouse.rs` / `remote_keys.rs`） | `input_common::own_window_is_foreground` |
| `emit_key(key, state)`（发 `remote:key` 事件） | 2 份逐行相同（同上） | `input_common::emit_key(app: Option<&AppHandle>, key, state)`——`app` 由调用方传 `APP.get()` |
| `static APP: OnceLock<AppHandle>`（幂等安装守卫） | 两个模块各持有 | **保持各自持有**：两条监听线程（Raw Input 隐藏窗口 / `WH_KEYBOARD_LL` 钩子）的「只装一次」守卫不能共用，否则后装的那条会直接返回 |

调用点：`raw_mouse.rs` 4 处（滚轮上/下、右键 down/up）、`remote_keys.rs` 3 处（Voice down/up、媒体/浏览器键）改为 `emit_key(APP.get(), …)`，其余一字未改。

## 2. 前端：新增 `src/lib/format.ts`（42 行）

| 收敛的重复 | 原来几份 | 合并后 |
|---|---|---|
| `readBase64(file)` | 2 份完全同体（`EpgGrid.svelte`、`PlaylistImport.svelte`）+ 1 份近似体（`MarketView.svelte::fileToBase64`） | `format.readBase64` 一份，3 个组件统一调用 |
| `fmt(ms)` 本地墙钟 `HH:MM` | 2 份完全同体（`EpgGrid.svelte`、`ChronoRail.svelte`） | `format.fmtClock`；组件侧 `import { fmtClock as fmt }`，模板零改动（`PlayerView` 的 `mm:ss`/`h:mm:ss` 与 `SubtitleDemo` 的 `mm:ss` 语义不同，**未合并**） |
| `fmtBytes(n)` | 2 份行为不同（`DownloadPanel.svelte` 带非正/非有限守卫、GB 档；`marketModel.ts` 只到 MB 且 2 位小数） | `format.fmtBytes` 一份，采用 `DownloadPanel` 的完整版；`MarketView.svelte` 改为从 `format` 导入，`marketModel.ts` 删除该导出 |
| `reason(error)` 剥宿主前缀 | 2 份同构不同正则（`EpgGrid` 剥 `epg_(import\|fetch\|clear):`，`sourceModel` 剥 `source_\w+:`） | `format.stripHostPrefix(error, prefix: RegExp)` 一份；两处各自保留自己的正则与公开名字（`EpgGrid` 本地 `const reason`、`sourceModel` 仍 `export function reason`，`sourceStore` 导入不变） |

## 3. 行为差异（如实说明，均为文案/边界口径）

- **`fmtBytes` 统一后 `MarketView` 的包体积文案有 1 处口径变化**：MB 由 2 位小数变 1 位（如 `64.00 MB` → `64.0 MB`），≥1 GB 现在显示 `x.xx GB`（旧版会显示成很大的 MB 数），非正/非有限值显示 `0 B`（旧版会原样拼出 `NaN B` 之类）。`DownloadPanel` 文案不变。仅展示层文字，无数据/判定变化。
- **`readBase64` 统一后 `MarketView` 读文件失败**：拒绝值是 `FileReader.error`（旧为固定 `Error('读取文件失败')`）；`onerror` 兜底仍是 `new Error('读取文件失败')`。`data:` URL 无逗号时回 `''`（旧回原文）——实际不会出现。
- **`stripHostPrefix`**：`error` 为 `undefined/null` 时 `EpgGrid.reason` 现在回 `''`（旧版 `String(undefined)` → `'undefined'`），正常 `Error` / 字符串输入完全一致。
- **`tts::started_ms`**：`u128 → u64`，`elapsedMs` 输出与语义不变。
- 其余均为纯搬移：`CREATE_NO_WINDOW` 数值、`where_exe` 逻辑、`own_window_is_foreground` 判定、`emit_key` 事件形状、`fmtClock` 输出逐字相同。

## 4. 门禁随迁（`src-tauri/tests/host_contract_gate.rs`）

`host_contract_gate` 原先按源码字面量要求 `PlaylistImport.svelte` 里必须出现 `readAsDataURL`（拖拽导入走 base64 而非 readAsText）。去重后 `readAsDataURL` 落在共享 `src/lib/format.ts` 的 `readBase64` 里，于是两处断言改为「组件必须调用 `readBase64(` + `src/lib/format.ts` 必须含 `readAsDataURL`」，门禁意图（拖拽读字节只能走 base64 通路）不变，只是跟随实现位置。

## 5. 全套检查结果（全部通过）

| 项 | 结果 |
|---|---|
| `npm run check`（tsc + vite build） | ✅ **192 modules**（+1 `format.ts`），0 错，`index.html` 600.19 kB / gzip 189.85 kB |
| `npm run probe:win` | ✅ 102 passed / 0 failed |
| `npm run probe:playlist` | ✅ ALL PASS |
| `npm run probe:sync` | ✅ ALL PASS |
| `windows-shell` 单测 | ✅ **216 passed / 0 failed / 11 ignored**（215 + 新增 `util::tests::now_ms_is_a_unix_millisecond_stamp`） |
| `windows-shell` clippy | ✅ 11 条告警（与批次 2 收尾一致，无新增、无 `dead_code`/`unused_imports`） |
| 内核库单测 `-p fluxhub --no-default-features --lib` | ✅ 315 passed / 0 failed |
| 内核门禁（Windows 可运行 26 套） | ✅ chrono 11、flux_field 13、g23pro 9、host_contract **23**、hwdec 10、installer 9、market 14、player 11、s1_core 23、s2e 13、s2f 3、s3_feedback 15、s3_input 15、s3_remote 3、s5 9、s6 6、s7 15、s8 12、s9 26、selftest 4、shell 3、source_probe_dedup 27、state_memory 9、surface 15、surface_plan 12、theme 12 —— 全 0 failed |
| 平台限定门禁（本机不可运行，与基线一致） | `attached/audio/crash/crash_hook/first_frame/render_api/s2d/s2d_player` 需 Linux x11rb 或 `shell::s2d`；`s3_script/s4_gate` quickjs 仅 unix；`perf_gate` Windows 路径分隔符 —— 既有平台差异 |

## 6. 发版与安装（同版本 0.6.61 再重建）

- `release.ps1 -Bump none -SkipInstall` → 前端检查、probe:win、probe:playlist、MSI 构建全部 PASS。
- MSI：`FluxHub_0.6.61_x64_en-US.msi` **99,659,776 B（95.04 MiB）**，sha256 `4997CD57A3AE2083B451B9444E4F6600E9E184BFDDF86A4C87772265FE09708F`。
- `user-install.ps1 -Msi <msi>` → 覆盖安装 PASS；已装 exe **29,653,394 B**，sha256 `A478708D101B4D6F3639EEDC8B00F7E829E7E68B613E8920A26432B2DCAA5A22`，file version 0.6.61。
- Explorer 启动 **PID 70624**，启动截图 `docs/ui-audit-0.6.41/verify-0.6.61/boot-0.6.61-cleanup-r2.png`（时间轴主界面正常，卡片时间 `12:30–13:45` 等由 `format.fmtClock` 渲染，右上「宿主已连接」）。

## 7. 残留

- 批次 4：`fluxdown.rs` ↔ `gallery_dl.rs` 约 135 行逐行相同的任务骨架（`State`/`TaskInner`/`Task`/`Manager`/`manager()`/`task_json`/`taskkill` 取消/列表/移除模板）抽公共外部任务层 —— 待拍板。
- 其余重复未在本批范围：`src-tauri` 内核侧 3 份 `now_ms`（`kernel/event_bus.rs` `pub fn`、`shell/crash_hook.rs`、`shell/host_api.rs` 的 `i64` 版，跨 crate 可走 `fluxhub::kernel::event_bus::now_ms`）；`asr.rs` 与 `tts.rs` 各一份 `powershell(script)` 构造器（差异仅 stdout 重定向）；前端 `src/lib/stores/epgDemo.ts` 的 `pad(getHours())` 是 XMLTV 时间格式（`YYYYMMDDHHMMSS +0800`），不是 HH:MM 展示，未并入。
- 前轮残留不变：真机 long-lived sticky + transient 可控验证（无真机可控事件源）；OSD 可见盒阻塞自身矩形点击等。
