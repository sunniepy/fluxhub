# FluxHub 0.6.80 变更说明（2026-12-24）

主题：**P1 自动播报第一步——免打扰与场景策略落地**（总开关 / 预设 / 四场景开关 / 夜间免打扰时段，宿主动态生效）。默认行为不变：`voice.announcements.enabled=false`，无自动播报生产者，不新增任何后台发声。

## 背景

技术详设 v1.0 §5.3 / §6.4 / §7.1 要求：自动播报进入调度器前先过策略门禁（总开关、预设、场景、免打扰），夜间免打扰期间仅允许 P0 严重提醒且仍需视觉提示。0.6.78 仅把 `voice.announcements` 持久化并可试听，宿主调度器尚未消费这些字段；本版补齐策略层与设置页入口。

## 代码改动

### Rust 壳 `windows-shell/src/announce.rs`
- 新增纯策略类型：
  - `Preset`（`severe` 仅 P0 / `important` P0+P1 默认 / `all` 全放行）；
  - `SceneSwitches`（`task` / `playback` / `live` / `system`，缺省全开；`normalize_scene` 将未知/空场景归 `system`，`playback/player/play` 归 `playback`，`test` 为试听旁路）；
  - `QuietHours`（本地时间 `HH:MM` → 当日分钟；支持跨零点 `start > end`；`start == end` 视为未启用，避免误设全天静音）；
  - `PolicyConfig::from_announcements(&Value)`：坏字段回默认，与前端 `sanitizeVoiceAnnouncements` 同口径。
- 新增 `policy_gate(config, req, minutes)`（纯函数）与 `PolicyResult.visual_required`：
  - `scene=test`（设置页试听）旁路全部自动播报策略；
  - 总开关关闭 → 所有自动播报 `drop / announcements_disabled`；
  - P1/P2 依次过：预设 `preset_filtered` → 场景 `scene_disabled` → 免打扰 `quiet_hours`；
  - P0 不受预设/场景开关限制；免打扰时段放行但 `visualRequired=true`（§5.3）；
  - 策略门禁先于 `tts_unavailable` 判断：被策略拦截的请求不拉起 SAPI、不污染熔断计数。
- `Scheduler` 增加 `config: PolicyConfig`（默认关闭，保持既有行为），新增 `set_config` 与 `prune_disallowed`：配置更新时剔除队列里不再放行的通知（正在发声的当前条不打断）；`drain_next` 出队时按当前时间复核策略并记 `recentErrors`。
- 宿主同步入口：
  - `apply_settings(&Value)` 读取 `voice.announcements`，配置未变化时 `changed=false` 不重复记日志；变化时写 `[announce] action=Config enabled=… preset=… scenes=task:… quietHours=… quietWindow=… quietActive=… pruned=…`；
  - `announcement_config_update` 命令（接受整份 settings / `{settings}` / `{voice}` / 直接 announcements 对象）供热更新与诊断；
  - `announcement_status` 新增 `config`（含 `quietHours.active` 实时判定）；
  - `announcement_enqueue` 回包新增 `visualRequired`，Enqueue 日志改为携带真实 requestId/source/scene/priority。

### Rust 壳 `windows-shell/src/main.rs`
- `settings_set` 成功回包前自动调用 `announce::apply_settings(settings)`，设置页保存即生效，无需前端额外命令；
- 启动时在 `storage_init()` 后读取持久库 `settings_get` 并应用一次，保证重启后策略与设置一致；
- 注册 `announcement_config_update`。

### 前端 `src/lib/components/SettingsView.svelte`
- 语音播报卡片新增「播报场景」四开关（任务 / 播放 / 直播 / 系统）与「夜间免打扰」（开关 + 起止 `time` 输入 + 实时状态 pill「当前处于免打扰时段 / 当前不在免打扰时段」）；
- `refreshVoiceProbe` 解析 `announcement_status.config`；`setVoiceScene`、`setQuietHours` 均只经 `setSettings` 写入并延时刷新状态；
- 时间控件显式 `color-scheme`，C 主题回浅色。

### 探针 `scripts/probe-windows-contract.mjs`
- 第 13 组新增 6 条断言 → **146/0**（策略类型与四类丢弃原因、热更新与队列剔除、`settings_set` + 启动同步 + 命令注册、设置页场景/免打扰 UI、设置存储默认值与校验、策略单测覆盖）。

## 验证

| 项目 | 结果 |
| --- | --- |
| windows-shell GNU 单线程单测 | **315 passed / 0 failed / 11 ignored**（+7：免打扰跨零点边界、总开关与试听旁路、预设过滤、场景开关、免打扰 P0 视觉标记、队列剔除与出队复核、配置解析容错） |
| `probe:win` | **146 passed / 0 failed**（0.6.79 为 140/0） |
| `npm run check` | 通过（tsc + vite build） |
| `probe:playlist` | ALL PASS |
| clippy（`--bin fluxhub`） | 改动文件零告警 |
| 发布 build 5 gates | 全 PASS（frontend / probe-win 146:0 / probe-playlist / msi-build / msi-stale） |
| MSI | `FluxHub_0.6.80_x64_en-US.msi` SHA-256 `C7A9A921DCBD99DA3E8CEF8C93F7B92299E32A2D423BBAB2C6738130E86C4D46` |
| 安装 | 用户级覆盖安装（`user-install.ps1 -Msi`）全 PASS，安装 exe 版本 0.6.80、SHA-256 `E59B5E974FB388FE6AAFB756AE5B3C3B5CF3461C91115AAE0EBA1EF77647D23E`，与 MSI payload、`user-install-report.json` 一致 |

> 发布过程同前：`release.ps1` 的 `[3/5]` 管理员 MSI 卸载步骤在本机非提权环境失败，改用既定 `user-install.ps1 -Msi` 完成覆盖安装与校验。

## 真机验证（0.6.80，Explorer 启动 PID 34336 / 启动加载复测 PID 34504，诊断端口）

脚本 `p1_policy_verify.py` 经 WebView2 CDP 调宿主命令，**17 passed / 0 failed**：

| 场景 | 实测 |
| --- | --- |
| 总开关关闭（与默认同配置重复下发） | `changed=false, pruned=0` 幂等；P1/P0 均 `drop / announcements_disabled`；`announcement_test` 仍 `accepted / speak`（试听旁路） |
| 开启 + 预设「重要」 | P2 → `preset_filtered`；P1 → `accepted / speak`（未触发 `visualRequired`） |
| 预设「全部」+ 关闭 task 场景 | P1 task、P2 task 均 `drop / scene_disabled` |
| 免打扰 22:00–07:00（本机 23:xx，跨零点窗口） | `config.quietHours.active=true`；P1/P2 → `drop / quiet_hours`；P0 → `accepted / speak / visualRequired=true` |
| 仅走 `settings_set` 保存（enabled=true, preset=severe, task/system=false, quiet=enabled） | 无需额外命令，`announcement_status.config` 自动变为 `enabled=true, preset=severe, task=false, system=false, quietHours.enabled=true, active=true`；随后 P1 live → `preset_filtered` |
| 还原原始设置 | `settings_set` 原始快照后 `config` 与初始完全一致（disabled/important/四场景开/免打扰关） |
| 启动加载持久策略 | 以高 rev 写入测试配置后重启（PID 34504）：启动即打印 `[announce] action=Config enabled=true preset=all scenes=task:false… quietActive=true`；不调用任何设置命令，`announcement_status.config` 即为该策略；入队 P1 task → `scene_disabled` |

- UI 真机：设置页截图显示四场景开关与免打扰时段（`docs/ui-audit-0.6.41/verify-0.6.80/080-scene-quiet.png`）；点击免打扰开关后 `aria-checked=true`，状态 pill 实测显示「当前处于免打扰时段」（`080-quiet-active.png`），宿主 `config.quietHours.enabled=true, active=true`；再点回关闭并还原。
- 证据：`docs/ui-audit-0.6.41/verify-0.6.80/boot-policy.txt`、两张截图；脚本位于 `E:\AI\.workbuddy\tmp\speaker-verify\p1_policy_verify.py`（辅助，非项目源码）。
- 收尾：移除 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 并正常重启（PID **24684**，`setup ready`、启动无播报、`fluxhub-tts-*.txt` 0 个）。

## 口径与边界

- **自动播报生产者尚未接入**：本版只落策略层与设置入口；`announcement_enqueue` 已可按 `scene` + `priority` 生产并接受策略过滤，下一步接入业务事件（语音指令结果、任务完成、播放失败、直播错误等）时即可受本策略约束。
- `scene=test`（设置页试听）旁路全部策略（含总开关与免打扰），仍受语音门禁、音量租约与熔断约束。
- 免打扰判定用本地墙上时间（Win32 `GetLocalTime`），运行中跨入/跨出免打扰时段时：入队实时判定，已排队条目在 `drain_next` 出队时复核剔除。
- 场景开关对 P0 无效（严重提醒不被场景静音）；P0 在总开关关闭时仍被拦截（总开关是全局停止自动播报）。
- 预设当前按优先级映射：`severe`→P0、`important`→P0/P1、`all`→P0/P1/P2；按事件类型的更细预设映射待生产者落地后校准。
- 回退：本版仅影响调度器策略与设置页新增控件，退回 0.6.79 安装包即可。
