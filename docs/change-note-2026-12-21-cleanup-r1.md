# FluxHub 0.6.61 全栈清理轮（批次 1+2：死代码删除 + clippy 机械修复）

日期：2026-12-21 12:20｜版本：0.6.61（再次同版本重建，`-Bump none`）｜改动面：39 文件（前端 11 / Windows 壳 15 / 内核 13），**无行为变更**、无新命令、无协议/几何变化｜净删 **-144 行**（+77 / -221）

> 背景：用户要求「全栈扫描软件，进行优化代码，冗余代码等核查和优化」→ 先出清单（`.workbuddy/memory/2026-12-21.md` 12:05 条）→ 用户拍板「做 1+2，先跑全套检查」。本轮只做清单里的**批次 1（死代码/未引用导出）**与**批次 2（clippy 机械修复）**；批次 3（去重：util/input_common/format）与批次 4（fluxdown/gallery_dl 抽公共任务层）未做。
> 原码备份：`.workbuddy/tmp/opt-backup-2026-12-21/`（`src`、`windows-shell-src`、`src-tauri-src`）。

## 1. 批次 1：死代码 / 未引用导出

### 1.1 Rust（壳 + 内核）

| 文件 | 改动 | 依据 |
|---|---|---|
| `windows-shell/src/backend_router.rs:421` | **删除** `pub fn disk_attached()` | 全仓零调用（含单测）；clippy `dead_code` |
| `ai_derived.rs` / `ai_voice.rs` / `asr_stream.rs` / `live_bilingual.rs` / `live_state.rs` / `net_transport.rs` / `backend_router.rs` 共 21 处 | 加 `#[cfg_attr(not(test), allow(dead_code))]` | 均为**仅单测使用**的构造器/观测口（`ai_derived::{has,clear,source_writes,inferences}`、`ai_voice::reset`、`asr_stream::{agreed,is_final,shown,coarse}`+字段 `coarse`、`backend_router::{new,bump_gen,cache_len,cache_insert_if_gen}`、`live_bilingual::{context,context_window}`（批 3 预留）、`live_state::{draft,final_,try_recv}`、`net_transport::{is_retryable,status,busy_task,deadline_max_inflight_task}`）——只在 `cfg(test)` 构建中被用，生产构建下 clippy 报 dead_code。不删、不改成 `#[cfg(test)]`（跨模块单测仍要用），仅消噪 |
| `download.rs:602`、`relay.rs:286` | 加 `#[allow(clippy::suspicious_open_options)]`（附一行注释说明为何不 truncate） | clippy 误报：`download.rs` 非续传分支紧跟 `set_len(0)`；`relay.rs:280` 注释写明「不能先 truncate 再写（mpv 重载会读到空文件）」 |

### 1.2 前端未引用导出（11 文件，-115 行）

删除前核对：`src/` 内无引用、`scripts/*.mjs` 三套探针无引用、`src-tauri/tests/*.rs` 门禁无字符串要求（`market_gate` 只锁 `MARKET_SIDEBAR_W/CARD_COLS/ICON/DANGER_BAR/MAX_PACKAGE_BYTES` 与 `decide/browse/verifyPackage/permissionInfo/trustInfo/dependencyStates/conflictStates`；`flux_field_gate` 只锁 `SECTOR_COUNT/SECTOR_DEG/FORCE_ITERS/MAX_NODES_PER_PAGE/FOLD_RADIUS/DETAIL_W/T_BUDGET_MIN/NODE_H/NODE_GAP/PLACE_*/SPAN_*/ANGLE_STEP_DEG` 与 `layoutFit/pageCapacity/contentExtent/fitScale`）。

| 文件 | 删除的符号 |
|---|---|
| `src/lib/slotRegistry.ts` | `registeredComponentIds` |
| `src/lib/stores/chronoModel.ts` | `panViewForFocus`、`interface Intent` |
| `src/lib/stores/fluxFieldModel.ts` | `NODE_W_MAX`、`LINK_W`、`LINK_ALPHA`、`focusAngle`、`focusRadius` |
| `src/lib/stores/intentQueue.ts` | `clearIntents` |
| `src/lib/stores/playQueue.ts` | `peekQueueStep` |
| `src/lib/stores/playerMode.ts` | `getPlayerMode`（同时去掉因此不再使用的 `getSettings` 导入） |
| `src/lib/stores/slotStore.ts` | `invalidateSlots` |
| `src/lib/stores/stateMemoryModel.ts` | `RESTORE_CLASSES` + 仅被它使用的 `RestoreClass` |
| `src/lib/stores/themeStore.ts` | `DENSITY_NAMES`（`Density` 类型仍被 `setDensity` 与再导出使用） |
| `src/lib/types/slots.ts` | `CONTROL_ACTION_VISIBLE`（内核 `slots.rs` 同值常量仍在使用） |
| `src/lib/stores/marketModel.ts` | `validateIndex` 及其专属孤儿 `isValidPluginId`、`isSha256Hex`、`TRUST_LEVELS`、`MARKET_SCHEMA`（共 5 个，均不在门禁锁名单内） |

> 保留：`verifyPackage`（`market_gate.rs:349` 按源码字符串检查）、`clearLineHealth`（`playlist-probe.mjs`）、`__resetSettingsSync`（`settings-sync-probe.mjs`）、`osdStatus`（`.workbuddy/tmp/osd-check` 诊断口）。

## 2. 批次 2：clippy 机械修复（语义等价）

方法：先备份源码，再 `cargo clippy --fix --allow-no-vcs --allow-dirty --offline`（无 git 仓库），逐文件 diff 审查；对手工再整理 4 处（下表「人工整理」）。

- **windows-shell**：48 → **11** 条告警（剩余为 `too_many_arguments` 3、`type_complexity` 1、doc 续行缩进 6、`while let` 1）。自动修复含：`map_or(true/false)` → `is_none_or` / `is_some_and`（`asr.rs`、`net_transport.rs`）、`matches!(status, 301|302|303)` → `301..=303`、`.into_iter()` 冗余（`bilingual.rs`、`translate_online.rs`）、`(b + 2) / 3 * 4` → `div_ceil(3)`（`tts.rs`）、`tick % 13 == 0` → `is_multiple_of(13)`、`thread_local` 初始化 `const { … }`、`player.rs` 晚初始化改写与 `match ty { … other => other }` → `let kind = ty`（人工：去掉无意义别名 `let kind = ty`，直接用 `ty`）、`backend_router.rs` `FailKind::Busy => return` → `()`、`download.rs` 单元素 `for` → 块内 `let`、`remote_keys.rs` / `live_bilingual.rs` 可折叠 `if`。
- **fluxhub 内核库**：30 → **13** 条告警（剩余为 `sort_by_key` 4、doc 空行/缩进 4、`manual_checked_div` 1、`too_many_arguments` 1、`type_complexity` 1、`identical if blocks` 1（`s4_sources.rs:408` 的 page/pg 兜底，语义就是两个分支都回 `"pg"`，保留可读性）、`needless_range_loop` 1）。自动修复含：`is_multiple_of`（`installer.rs`、`playlist.rs`）、`contains`（`installer.rs`）、`strip_prefix`（`core_m3u.rs`）、可省略生命周期 2 处、`split('@').last()` → `next_back()`（`seam/download.rs`）、`chunks_exact(4)` → `as_chunks::<4>().0`（`shell/pixels.rs`）、`map_or` → `is_none_or` / `is_some_and`、`stored.err()`（`host_api.rs`）、`return false; true` → `!(…)`（`source_iptv.rs`）、`RefreshReport` / `ScanMode` / `RenderPolicy` 手写 `Default` → `#[derive(Default)]` + `#[default]`；**人工整理**：三处 `#[derive(Default)]` 合并进既有 derive 行；`surface.rs` 去掉 `return;` 后留下的空 `if v.len() >= MAX_VIOLATIONS { }` 整块删除。
- 工具链：`rustc 1.100.1`（`is_multiple_of` / `is_none_or` / `as_chunks` / `const {}` thread_local 均为稳定特性，未抬高 MSRV 风险）。
- 「不建议动」未触碰：主题 32 令牌双份（`theme_gate` 互校）、`bridge/index.ts` 预览桩、大文件拆分。

## 3. 全套检查结果（全部通过）

| 项 | 结果 |
|---|---|
| `npm run check`（tsc + vite build） | ✅ 191 modules，0 错，`index.html` 600.94 kB / gzip 190.16 kB |
| `npm run probe:win` | ✅ 102 passed / 0 failed |
| `npm run probe:playlist` | ✅ ALL PASS |
| `npm run probe:sync` | ✅ ALL PASS |
| `windows-shell` 单测 | ✅ **215 passed / 0 failed / 11 ignored**（首跑 213 passed / 2 failed：`ai_summary::tests::only_final_ordered_segments_are_buffered` 与 `net_transport::tests::live_resolve_real_winhttp_local_pool_roundtrip`，单跑与整轮重跑均过——前者是已记录的 ai_summary 全局态并发偶发，后者为 0.07s 本机回环测试并发计时偶发，均与本次改动无关） |
| 内核库单测 `-p fluxhub --no-default-features --lib` | ✅ 315 passed / 0 failed（首跑出现 1 例未留名的偶发失败，随后连续 4 次 315/0） |
| 内核门禁（Windows 可运行 26 套） | ✅ chrono 11、flux_field 13、g23pro 9、host_contract 23、hwdec 10、installer 9、market 14、player 11、s1_core 23、s2e 13、s2f 3、s3_feedback 15、s3_input 15、s3_remote 3、s5 9、s6 6、s7 15、s8 12、s9 26、selftest 4、shell 3、source_probe_dedup 27、state_memory 9、surface 15、surface_plan 12、theme 12 —— 全 0 failed |
| 平台限定门禁（本机不可运行，与基线一致） | `attached/audio/crash/crash_hook/first_frame/render_api/s2d/s2d_player` 需 x11rb 或 `shell::s2d`（Linux）；`s3_script/s4_gate` 的 quickjs 脚本宿主仅 unix（报 `quickjs script host is unix-only`）；`perf_gate::debug_and_release_baselines_never_share_a_file` 在 Windows 因路径分隔符 `\` 而失败（测试自身 `ends_with("docs/perf-baseline.json")`，Linux 才过）——均为既有平台差异，非本轮回归 |
| clippy | 壳 48→11、内核库 30→13（剩余见 §2，均非自动可修） |

## 4. 发版与安装（同版本 0.6.61 再重建）

- `release.ps1 -Bump none -SkipInstall` → 前端检查、probe:win、probe:playlist、MSI 构建全部 PASS。
- MSI：`FluxHub_0.6.61_x64_en-US.msi` **99,672,064 B（95.05 MiB）**，sha256 `D0933D566550C90FC91F41A1D58B68ADC892B402BA3EBDEA35E384B60AC124B0`。
- `user-install.ps1 -Msi` → 覆盖安装 PASS；已装 exe **29,708,682 B**，sha256 `BFF4513865A2A0C66B94F9D3AC35C95BCBC4A0E0063787585690A5457E5F3C53`，file version 0.6.61。
- Explorer 启动 **PID 62300**，启动截图 `docs/ui-audit-0.6.41/verify-0.6.61/boot-0.6.61-cleanup-r1.png`（时间轴主界面正常渲染，宿主已连接）。

## 5. 残留

- 批次 3（去重：`util.rs` 的 `where_exe`/`now_ms`/`CREATE_NO_WINDOW`、`input_common` 的 `own_window_is_foreground`/`emit_key`、`src/lib/format.ts` 的 `readBase64`/`fmt`/`fmtBytes`/`reason`）与批次 4（`fluxdown.rs` ↔ `gallery_dl.rs` 抽公共外部任务层）待用户另行拍板。
- 剩余 clippy 告警 24 条（11 + 13）为设计取舍/文档格式/参数个数类，未处理；`s4_sources.rs:408` 的相同分支 `if page / pg / else pg` 可读性差但语义正确，留待批次 3 一并判。
