# FluxHub 0.6.83 变更说明（2026-12-25）

主题：**P0 严重故障生产者（磁盘严重不足 / 关键组件损坏）+ 独立故障监测 + P0 视觉提示常态保留**。默认行为不变：`voice.announcements.enabled=false` 时所有生产者请求仍按 `announcements_disabled` 丢弃，不发声、不弹 OSD；默认不产生任何播报。

MSI：`windows-shell/target/release/bundle/msi/FluxHub_0.6.83_x64_en-US.msi`（SHA-256 `8B36782A…4A1844`），`user-install.ps1 -Msi` 用户级覆盖安装，安装 exe SHA-256 `7B820EBB…0091`，与 `user-install-report.json` 一致。版本已同步到 `package.json` / `windows-shell/tauri.conf.json` / `windows-shell/Cargo.toml`。

## 背景

0.6.82 已把四类 P1/P2 业务事件接入生产者，并让 P0 `visualRequired` 的 `announcement:visual` 事件接到前端 OSD。但当时 P0 只有**请求侧**（`announcement_enqueue`/`announcement_produce` 可手工构造），**没有真实的严重故障生产者**；且 `visualRequired` 只在免打扰时段放行的 P0 上置位。本轮补齐监测与两个 P0 事件，并把「严重提醒必须保留视觉」改成不依赖免打扰的常态规则。

## 代码改动

### 新增 `windows-shell/src/fault_monitor.rs`
- 独立后台线程 `fluxhub-fault-monitor`，`install()` 幂等；默认轮询 60s（组件检查每若干 tick 一次，避免 `where.exe` 频繁派生）。
- **磁盘**：`GetDiskFreeSpaceExW` 采样（经 `windows-sys` 新增 `Win32_Storage_FileSystem` feature）；进入阈值 512 MiB、恢复阈值更高（迟滞），`EdgeLatch` 只在「正常→故障」边沿提交一次 P0，恢复时记 `action=Recover`，不刷屏。
- **关键组件**：复用 `engine::find_mpv()` / `relay::find_ffmpeg()`，按「缺失 / 小于最小体积 / PE 头非 MZ」判 `Missing` / `Damaged` / `Ok`，任一异常即边沿触发 `component_fault`。
- **页面就绪闸门**：等 `PAGE_READY`（`native_event_probe` 由前端在监听注册后调用 → `note_page_ready()`）最多 `PAGE_READY_WAIT_MS`，再延 150ms 做首检，避免 `announcement:visual` 早于前端监听而丢失。
- 测试专用覆盖（不改默认行为）：`FLUXHUB_FAULT_FREE_MB`、`FLUXHUB_FAULT_POLL_MS`、`FLUXHUB_MPV`；周期与覆盖值解析有上下限钳制。
- 结构化日志：`[fault] monitor started pollMs=…`、`[fault] test override freeMb=…`、`[fault] kind=disk_low|component_fault action=Detect|Recover …`。
- 单测 6 条：迟滞阈值、边沿锁存与复位、文件健康分类、报告与描述、轮询钳制、覆盖解析。

### `windows-shell/src/announce_producer.rs`
- `EventKind` 新增 `DiskLow`、`ComponentFault`，均为 `scene=system`、`priority=P0`：
  - `disk_low` → `source=disk` / `eventKey=disk.critical` / 默认「磁盘空间严重不足」（8 字）
  - `component_fault` → `source=component` / `eventKey=component.critical` / 默认「关键组件损坏，请重新安装或修复」（15 字）
- 新增 `disk_low(text)` / `component_fault(text)` 便捷入口；`parse`、映射表单测同步扩展。

### `windows-shell/src/announce.rs`
- P0 视觉提示改为**常态保留**（§5.2.3）：`visual_required` 不再仅由免打扰决定，`quietHours` 只影响 OSD 副文案口径。
- `enqueue` 回包新增 `quietHours` 字段；`visual_event_payload` 仅 `visualRequired=true` 时产出，`engine::emit(app, "announcement:visual", …)` 并记 `action=Visual`。
- 视觉事件载荷补 `text`、`decision`、`reason`，保证 TTS 不可用被丢弃时 OSD 仍有完整文案。

### `windows-shell/src/main.rs` / `Cargo.toml`
- `mod fault_monitor;`；`setup` 内 `fault_monitor::install()`；`native_event_probe` 成功路径调 `notify_page_ready()` → `fault_monitor::note_page_ready()`。
- `windows-sys` features 增加 `Win32_Storage_FileSystem`。

### 前端 `src/lib/stores/remote.ts`
- `AnnouncementKind` 扩到 6 类；`consumeAnnouncementVisual` 按宿主回包 `quietHours` 选副文案：`true` →「免打扰时段 · 仅视觉提示」，`false` →「严重故障提醒」；旧壳无该字段时按免打扰口径兜底，保持旧文案。

### 静态探针
- `scripts/probe-windows-contract.mjs` 新增一组断言（生产者模块、P0 映射、`fault_monitor` 接线、P0 视觉条件、回包 `quietHours`、前端消费口径），`probe:win` **161/0**。

## 验证

- `npm run check` 通过；`probe:win` 161/0；`probe:playlist` ALL PASS；宿主 `cargo test --bin fluxhub -- --test-threads=1`（GNU 工具链、`--test-threads=1`）全通过。
- 真机（WebView2 CDP）：`p0_fault_verify.py` **13/16**，失败 3 项均为 component 阶段的 OSD/视觉事件；另有独立补测确认 `component_fault` 的 P0 视觉链路正常。详见 `docs/p0-fault-verify-2026-12-25.md`。

## 已知问题（本轮不改代码）

`settings_set` 写宿主持久库，而前端 `settingsStore` 走 localStorage：页面首帧会用 localStorage 里的旧设置覆盖宿主启动时 `apply_settings` 读到的持久化配置（`[announce] action=Config enabled=false`）。因此「设置页开启播报后，下次启动早期触发的 P0」可能被按 `announcements_disabled` 丢弃。表现与规避方式见验证报告 §3，建议后续统一设置来源后再复验。

## 收尾

- 用户级 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 与三个故障覆盖变量已清除；Explorer 与 FluxHub 正常重启（`setup ready`，PID 51280），9222 关闭，无 mpv/ffmpeg 残留，原设置已还原为默认关闭。
