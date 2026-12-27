# FluxHub 0.6.61 全栈清理轮（批次 5：内核 `now_ms` 收口 + 壳 `powershell()` 构造器收口）

日期：2026-12-21 13:11｜版本：0.6.61（再次同版本重建，`-Bump none`）｜改动面：**7 文件**（Windows 壳 3、内核 4），**+91 / −95（净 −4 行）**。无新命令、无前端改动、无协议/几何变化

> 背景：承接 `docs/change-note-2026-12-21-cleanup-r3.md`（批次 4）；用户「把 `now_ms` 和那两个构造器也加上」，收掉清理轮最后两项可选残留。仅收敛实现位置，行为逐字不变。
> 原码备份：`.workbuddy/tmp/opt-backup-2026-12-21-b5/`（7 个原文件，可整文件回滚）；补丁脚本 `.workbuddy/tmp/batch5_patch.py`。

## 1. 壳侧：两份 `powershell()` 构造器收到 `util.rs`

`asr.rs` 与 `tts.rs` 原本各有一份 `powershell(script) -> Command`，逐行相同、**仅 `stdout` 一行不同**（ASR 要读 `-EncodedCommand` 的返回走管道；TTS 用临时文件取结果、stdout 置空）。现统一到 `windows-shell/src/util.rs`：

| 变化 | 说明 |
|---|---|
| `util.rs`（40 → 103 行，+65 / −2） | 新增 `utf16le` / `base64`（原在 `tts.rs` 的 `pub fn`，整体迁来）、私有 `encoded_command`、`pub fn powershell(script: &str) -> Command`（`-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand`；stdin 静默、**stdout 管道**、stderr 静默、`CREATE_NO_WINDOW`）；补 `Stdio` 与 `#[cfg(windows)] CommandExt` 导入；文件头注释加一条 [`powershell`]。新增单测 `powershell_builder_encodes_script_into_args`（只构造命令、`get_args()` 校验五个参数与末位 base64，不拉起进程） |
| `asr.rs`（2328 → 2308，+1 / −21） | 删本地 `encoded_command`（原为 `crate::tts::base64(&crate::tts::utf16le(..))` 的转发）与 `powershell`；导入改 `use crate::util::{powershell, where_exe, CREATE_NO_WINDOW}`；4 处调用点不变（原来就是 stdout 管道） |
| `tts.rs`（429 → 386，+6 / −49） | 删本地 `utf16le` / `base64` / `encoded_command` / `powershell`；3 处调用链上 `.stdout(Stdio::null())`（`tts_speak` 的 `.spawn()`、`tts_voices` 的 `.output()`、自检用 `.output()`），保持原 stdout 置空语义；测试里的 base64 向量改 `use crate::util::base64`；移除不再使用的 `Command` / `CREATE_NO_WINDOW` / `CommandExt` 导入 |

既有单测 `base64_matches_known_vectors` 继续通过（现在测的是 `util::base64`，内容与实现逐字一致）。

## 2. 内核侧：三份 `now_ms` 收到 `kernel::now_ms`

| 文件 | 行数 | 变化 |
|---|---|---|
| `src-tauri/src/kernel/mod.rs` | 28 → 38（+10） | 新增 **`pub fn now_ms() -> u64`**：内核侧唯一实现（`SystemTime::now().duration_since(UNIX_EPOCH)` 毫秒，取不到回 0） |
| `src-tauri/src/kernel/event_bus.rs` | 297 → 296（+3 / −4） | 删本地同名定义，改 `pub use super::now_ms;`——**保留 `crate::kernel::event_bus::now_ms` 路径**给 `plugins::download_direct` 等既有调用方；`std::time` 导入收为只剩 `Duration` |
| `src-tauri/src/shell/crash_hook.rs` | 387 → 380（+1 / −8） | 删本地 `pub fn now_ms() -> u64` 与 `std::time::{SystemTime, UNIX_EPOCH}` 导入，改 `use crate::kernel::now_ms;`（4 处调用为同类型 `u64`，签名不变） |
| `src-tauri/src/shell/host_api.rs`（CRLF 保持） | 4749 → 4743（+5 / −11） | 删本地 `fn now_ms() -> i64`，改 `use crate::kernel::now_ms;`；4 处需要 `i64` 落库/备份语义的位置显式 `as i64`：`plugin_config_set` 的 `updated_at`、备份导入的 `updatedAt` 缺省值 `unwrap_or_else(\|\| now_ms() as i64)`、`source_config_set` 及其旁的源配置 `plugin_config_save`；其余（`"exportedAt"` JSON、临时目录名、测试时间戳）直接吃 `u64`，数值不变 |

口径说明：`now_ms` 统一返回 **u64**；墙钟取不到时都回 0，与原三份实现一致。`remote_now_ms()`（`Instant` 单调时基）不在收敛范围，原样保留。

## 3. 检查

| 项 | 结果 |
|---|---|
| `cargo check` 壳 + 内核库 | ✅ 0 错 |
| `npm run check` / `probe:win` / `probe:playlist` / `probe:sync` | ✅ 192 modules（经 `release.ps1` 重建）、102-0、ALL PASS、ALL PASS |
| `cargo test --manifest-path windows-shell/Cargo.toml --offline` | ✅ **219 passed / 0 failed / 11 ignored**（218 + 1 个 `util::powershell_builder_encodes_script_into_args`） |
| clippy | ✅ 壳 11 条、内核 lib 13 条，均为既有告警，无新增 |
| 内核 lib 单测 | ✅ 315 passed / 0 failed |
| Windows 可运行门禁 26 套 | ✅ 全 0 failed（chrono 11、flux_field 13、g23pro 9、host_contract 23、hwdec 10、installer 9、market 14、player 11、s1_core 23、s2e 13、s2f 3、s3_feedback 15、s3_input 15、s3_remote 3、s5 9、s6 6、s7 15、s8 12、s9 26、selftest 4、shell 3、source_probe_dedup 27、state_memory 9、surface 15、surface_plan 12、theme 12） |

说明：`shell/mod.rs` 里 `crash_hook` 是 `#[cfg(unix)]`，Windows 构建不编译该文件，`crash_hook_gate` 在本机因找不到模块编译失败（既有平台差异，与 `crash_gate` 同族）。该文件本轮只做了 import 替换（`pub fn now_ms() -> u64` → `crate::kernel::now_ms`，同签名同类型），未在 Windows 上实编。

## 4. 发版与真机

- `release.ps1 -Bump none -SkipInstall` → MSI **99,647,488 B**（95.03 MiB），sha256 `9D41FB351867EC9F95B6BFBDA5781062793AA4DCBCD4C2F3059BEE4BB0686AAA`。
- `user-install.ps1 -Msi <绝对路径>` 覆盖安装 → exe **29,666,942 B**，sha256 `654742358064C0F3BEF3020E2DFD3023711F7EBFAEA19BAA208BF7EDA44030DA`。
- 经 Explorer 启动 **PID 73772**；`boot.log` 有 `[window] setup ready`、媒体键钩子、`remote-keys` 键盘钩子、Raw Input 安装；截图 `docs/ui-audit-0.6.41/verify-0.6.61/boot-0.6.61-cleanup-r4.png`（Chrono Rail 主界面正常、`v0.6.61`、宿主已连接）。

## 5. 清理轮收尾

- 批次 1+2（r1）、批次 3（r2）、批次 4/A1（r3）、批次 5（本文件）均已完成；用户确认的清理候选全部落地。
- 唯一刻意保留项：`download.rs`（直链下载，含 Range 续传/暂停/撤销窗口）不并入 `external_task` 公共层。
