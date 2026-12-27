# FluxHub 更新日志 · 0.6.33（2026-12-18）

主题：**补上 master 直播源设计稿里两处「正文承诺、测试计划列了，但落地清单漏接」的最后一公里——① 启动刷新（可选、默认关）的开关 UI 与启动触发；② 崩溃恢复的「上次更新未完成，是否回滚」启动提示。全程复用既有命令，不新增 IPC。**

---

## 1. 概要

| 项 | 变更前 | 变更后 | 引入版本 |
| --- | --- | --- | --- |
| 启动刷新 | `should_refresh_on_start()` 五条规则函数与单测齐全，但**全仓无调用点**；前端也无开关，用户无法打开 | 源管理页新增「启动刷新（可选，默认关）」开关 + TTL 小时输入；`source_config_get` 回包带后端判定 `shouldRefreshOnStart`，App 级 `onMount` 消费一次即走既有 `source_refresh`；进程级一次性闸 + 前端 startupFlags 双保险，默认关不打扰 | 0.6.33 |
| 崩溃恢复提示 | 刷新 start/done 日志、好快照、手动回滚按钮都在，但**没有启动时的未完成检测与提示** | 刷新开始写 `source-refresh.pending` 标记、正常结束清除；进程崩溃留下标记，下次启动 `source_config_get` 回包 `pendingRefresh=true` → 浮层 + 源管理页确认条「回滚到上次好列表 / 忽略」，复用 `source_rollback` 与 `source_alert_ack{ackPending:true}` | 0.6.33 |

## 2. 实现细节

### 2.1 后端 `src-tauri/src/shell/host_api.rs`
- 新增 `source_pending_path/mark/clear/exists`：标记落在 `data_dir/snapshots/source-refresh.pending`，与好快照同目录、不新造状态目录；纯文件 I/O，失败只记日志不影响刷新主流程。
- `source_config_get` 回包新增两个字段：
  - `shouldRefreshOnStart`：调 `source_iptv::should_refresh_on_start(cfg, now)`，经 `START_REFRESH_FIRED: AtomicBool` 的 `swap(true, SeqCst)` 做进程级一次性放行——同一进程内只有第一次拉配置可能返回 true，杜绝 App 级与源管理页双挂载重复刷新。
  - `pendingRefresh`：`source_pending_exists()`。
- `source_alert_ack` 扩展可选 `ackPending`：为 true 时清 pending 标记，回包加 `pendingCleared`。

### 2.2 壳侧 `windows-shell/src/net_transport.rs`
- `source_refresh` 在写 start 日志后 `source_pending_mark()`，在写 done 日志后 `source_pending_clear()`；异常退出（崩溃）时进程直接终止，标记保留供下次启动检测。

### 2.3 前端 store `src/lib/stores/sourceStore.ts`
- `startupFlags` 内部 writable 收集回包两个标志；`sourcePendingNotice` writable 供源管理页展示确认条。
- 新增 `consumeStartupRefresh()`（拉配置→消费标志→走既有 `refreshSources`）、`consumePendingRefresh()`、`ackStartupFlags()`、`dismissPendingNotice()`。
- 不动 pending 标记与启动刷新的耦合：两者是独立一次性事件，刷新流程自身 mark→clear，用户确认崩溃提示时才 ack。

### 2.4 前端 `src/App.svelte` / `src/lib/components/SourceManager.svelte`
- App `onMount` 在 `initSourceStore()` 之后调一次 `consumeStartupRefresh()`；若返回触发记录日志，若 `consumePendingRefresh()` 为真则置 `sourcePendingNotice=true` 并弹 OSD「上次更新未完成」。
- 源管理页发现配置区新增「启动刷新」区块（复选框 + TTL 数字输入，走既有 `updateSourceConfig`→`source_config_set` 400ms 落盘）；顶部新增 pending 确认条「回滚到上次好列表 / 忽略」，回滚后无论成败都清标记。

### 2.5 契约探针 `scripts/probe-windows-contract.mjs`
- 新增 11 条静态断言：后端判定函数存在、进程级一次性闸、`config_get` 回包两字段、pending 辅助函数、壳侧 mark/clear、`ackPending` 支持、前端消费启动刷新与展示 pending、走既有命令无新增、UI 开关存在。

## 3. 验证

| 检查 | 结果 |
| --- | --- |
| `npm run check`（tsc + vite build） | 通过 |
| `npm run probe:win` | **45 PASS / 0 FAIL**（本版新增 11 条） |
| `cargo test --test source_probe_dedup` | 27 passed（含 `should_refresh_on_start` 五条规则） |
| `cargo test --test host_contract_gate` | 22 passed |
| 0.6.33 发布 MSI | `release.ps1 -Bump patch -SkipInstall` 成功，MSI 55.96 MiB，旧 0.6.32 MSI 已清 |
| 0.6.33 安装 | `user-install.ps1 -Msi` 用户级覆盖，8 项检查全 PASS，HKCU 卸载项 0.6.33，exe sha256 `CA9C636F8C5F8C09…` 与 MSI 载荷一致 |
| 0.6.33 启动与真机 | `explorer.exe` 启动 pid=21000，文件版本 0.6.33，回灌 EPG 278 频道 / 15951 节目，boot.log 本轮无 error/panic；无残留 pending 标记；切到源管理页截图确认「启动刷新」开关正常渲染（`docs/verify-startup-0.6.33.png`） |

**版本落点（7 处）**：`package.json`、`package-lock.json`、`Cargo.toml`、`src-tauri/Cargo.toml`、`windows-shell/Cargo.toml`、`windows-shell/tauri.conf.json`、`src/lib/stores/marketModel.ts` 均为 0.6.33。

## 4. 发布状态与边界

- **已发布并覆盖安装（0.6.33，当前）**：用户级 `%LOCALAPPDATA%\Programs\FluxHub`，无 HKLM 机器级安装；用户数据（fluxhub.db / WebView2）保留。
- 两处均为启动期一次性事件：启动刷新默认关；崩溃提示只在检测到 pending 标记时出现，确认/忽略后不再重报。
- 未新增任何宿主命令 / IPC 权限 / Tauri command；master §15 的诚实边界仍不适用本版（无真码率、无 JS 渲染、无侧载 .fxp、无周期后台定时）。
- 本机尚未开启过启动刷新（默认关）与真机源刷新，故两功能以契约探针 + 内核单测 + UI 渲染为准；真机端到端触发需用户显式开启 `refreshOnStart` 后重启验证。
