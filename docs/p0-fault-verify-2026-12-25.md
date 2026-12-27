# P0 严重故障生产者与视觉提示 真机验证报告（0.6.83）

日期：2026-12-25 06:33–06:52 ｜ 版本：FluxHub 0.6.83（用户级覆盖安装）｜ 方式：WebView2 CDP 调宿主 `host_command`，经 Explorer 拉起并注入 User 级测试覆盖变量

## 结论

P0 严重故障监测（磁盘严重不足 / 关键组件损坏）、边沿触发与迟滞、P0 事件映射、`visualRequired` → `announcement:visual` → OSD critical 的**完整链路已验证通过**：磁盘阶段全绿（含 OSD 截图级 DOM 断言与 `action=Visual` 日志），组件阶段的生产者与检测也通过。

自动脚本 `p0_fault_verify.py` 记 **13/16**，3 项失败集中在组件阶段的 OSD/视觉事件，**根因不是本轮代码缺陷，而是设置来源不同步导致的时序覆盖**；随后独立补测确认组件故障的 P0 视觉链路正常（见 §3）。

## 1. 脚本结果（13/16）

阶段：prepare（持久化开启播报 + 免打扰窗口）→ disk（`FLUXHUB_FAULT_FREE_MB=100`，`POLL_MS=500`）→ component（`FLUXHUB_MPV` 指向损坏文件，`POLL_MS=500`）→ restore（还原原设置、正常启动）。

| 阶段 | 通过项 | 实测 |
| --- | --- | --- |
| prepare | 设置持久化、免打扰生效 | `saved=true`，`announcement_status` 里 `enabled=true`、`quietHours.active=true` |
| disk | 监测启动与覆盖 | `[fault] monitor started pollMs=500`、`[fault] test override freeMb=100` |
| disk | 边沿只触发一次 | `kind=disk_low action=Detect freeMb=100 totalMb=102400 thresholdMb=512`，多次 tick 仅 1 次 |
| disk | P0 映射 | `action=Produce kind=disk_low source=disk eventKey=disk.critical scene=system priority=P0 chars=8` |
| disk | 视觉事件 | `action=Visual requestId=ann-1798152588735-1 source=disk eventKey=disk.critical scene=system priority=P0 reason=idle` |
| disk | OSD | `text=磁盘空间严重不足`、`detail=系统 · 免打扰时段 · 仅视觉提示`、`cls=osd … critical`、`role=alert` |
| component | 组件损坏检测 | `kind=component_fault action=Detect mpv=damaged ffmpeg=ok`，仅 1 次 |
| component | P0 映射 | `action=Produce kind=component_fault source=component eventKey=component.critical scene=system priority=P0 chars=15` |
| component | 健康磁盘无误报 | 无 `kind=disk_low action=Detect` |
| restore | 设置还原 | `saved=true`，config 回到 `enabled=false`、`quietHours.active=false` |
| restore | 正常启动 | `[fault] monitor started pollMs=60000`，无 `action=Detect` |

失败 3 项：`component: OSD critical shows fault`（DOM 无 `.osd`）、`component: OSD detail says system + quiet hours visual`、`component: visual event emitted`。

## 2. 根因：设置来源不同步的时序覆盖

`settings_set` 写的是**宿主持久库**，而前端 `settingsStore` 走 **localStorage**。宿主启动时会 `announce::apply_settings(saved)` 把库里的开启配置灌进调度器（disk 阶段日志 `[announce] action=Config enabled=true … quietActive=true`），但页面首帧又把 localStorage 里的默认设置推给宿主，产生：

```
[announce] action=Config enabled=false preset=important … quietHours=false quietActive=false
```

时序差异决定结果：

- **disk 阶段**：监测在页面覆盖配置之前触发，P0 已入队、`action=Visual` 已发、OSD 已显示，随后配置被覆盖为默认 → 阶段全绿。
- **component 阶段**：首个 500ms tick 落在覆盖之后，`announcement_enqueue` 回包 `reason=announcements_disabled`，因此无 `action=Visual`、无 OSD。检测与 `action=Produce` 本身都正常。

日志证据：`docs/ui-audit-0.6.41/verify-0.6.83/boot-p0-fault.txt`；原始结果 `E:\AI\.workbuddy\tmp\speaker-verify\p0-fault-results.json`。

## 3. 独立补测：组件故障的 P0 视觉链路

在正常启动的实例上先用 `announcement_config_update` 把配置设到「开启 + 免打扰生效」，再直接提交 `announcement_produce {kind:'component_fault'}`：

```
produce: {"accepted": true, "decision": "speak", "quietHours": true,
          "reason": "idle", "requestId": "ann-1798152692980-1", "visualRequired": true}
osd: {"text": "关键组件损坏，请重新安装或修复",
      "detail": "系统 · 免打扰时段 · 仅视觉提示",
      "cls": "osd svelte-65pkl0 critical", "role": "alert"}
日志：[announce] action=Visual requestId=ann-1798152692980-1 source=component eventKey=component.critical scene=system priority=P0 reason=idle
```

即：P0 生产者、视觉事件、前端 OSD 消费三者均正常，3 项失败仅由配置覆盖时序导致。

## 4. 环境阻塞与规避

本机直接 `subprocess.Popen` 启动 FluxHub 会触发既有 **WebView2 白屏**（`boot.log` 停在持久库打开、无 `setup ready`、CDP 页面 `url` 为空），且与 `--remote-debugging-port` 无关。规避方式（与 0.6.82 一致）：User 级设置 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` → 重启 Explorer → 经 `explorer.exe -ArgumentList '"…\fluxhub.exe"'` 拉起。测试覆盖变量（`FLUXHUB_FAULT_*` / `FLUXHUB_MPV`）也必须写 **User 级**，因为最终 fluxhub 进程由 Explorer 创建、不继承脚本进程环境。

脚本 `p0_fault_verify.py` 的 `launch()` 已改为这条链，`wait_cdp()` 也改为要求页面 `url/title` 非空，避免连到白屏目标导致 `Runtime.evaluate` 超时。

## 5. 证据与收尾

- 日志摘录：`docs/ui-audit-0.6.41/verify-0.6.83/boot-p0-fault.txt`（23 行，含磁盘/组件两次 `action=Visual` 与正常启动）。
- 脚本：`E:\AI\.workbuddy\tmp\speaker-verify\p0_fault_verify.py`（16 项断言）、`cdp.py`；原设置备份 `settings-orig-0.6.83.json`。
- 收尾：清 User 级诊断变量与三个覆盖变量，重启 Explorer，正常启动 FluxHub（PID 51280、`setup ready`），9222 关闭，无 mpv/ffmpeg 残留，播报默认关闭设置已还原。

## 6. 待办（不是本轮范围）

1. 统一 `settings_set` 与前端 `settingsStore` 的设置来源，消除「持久化开启但首帧被 localStorage 默认值覆盖」的时序缺口，再复跑本脚本应可达 16/16。
2. 语音键真实按键整链仍未人工回归。
3. 桌宠 P1 MVP 的 `pet-shell` 编译错误（`CreateNamedPipeW` / `CreateMutexW` 模块归属等）仍未修复，见 `design/windows/desktop-pet.md`。
