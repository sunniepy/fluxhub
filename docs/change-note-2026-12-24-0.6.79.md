# FluxHub 0.6.79 变更说明（2026-12-24）

主题：**连续 SAPI 失败熔断真机验收与到期自动恢复修复**（D11：连续失败 3 次熔断 30 秒）。默认行为不变：`voice.announcements.enabled=false`，无新增自动播报。

## 背景

0.6.78 只通过单测 `circuit_trips_after_three_failures_and_completed_resets` 覆盖熔断，未做真机触发。本轮用真机（调试端口 + `host_command`）以 1020 字长文本 + `timeoutMs=10000` 连续触发 3 次 SAPI 朗读超时，实测：

- **触发正常**：`failures` 依次 1→2→3，第 3 次 `lastOutcome=timeout` 后立即写入 `circuitUntilMs = now + 30s`、`available=false`、`unavailableReason="SAPI 连续失败 3 次，熔断 30 秒"`；熔断期内 `tts_speak` 直接报「SAPI 熔断中（剩余 …ms）」，`announcement_enqueue`（P1）与 `announcement_test`（P0）均 `drop / reason=tts_unavailable`，无漏播。
- **发现缺陷（0.6.78）**：30 秒冷却到期后 `circuit.active=false`、`untilMs` 已过，但 `available` 仍为 `false`（`status()` 里 `available = plugin && !circuit && consecutive_failures < 3`，到期未清 `consecutive_failures`），`unavailableReason` 为空字符串；调度器继续以 `tts_unavailable` 拒绝 P0/P1，**熔断到期不会自动恢复**，只能手动点「试听（重置熔断）」或让 `tts_speak` 成功一次才能解锁 —— D11 的 30 秒冷却变成永久静默。

## 代码改动

### Rust 壳
- `windows-shell/src/tts.rs`
  - 新增 `fn expire_circuit_if_due(rt: &mut Runtime, now: u64) -> bool`：`circuit_until_ms != 0 && now >= circuit_until_ms` 时清零 `circuit_until_ms` / `consecutive_failures` / `unavailable_reason`（半开恢复）；未到点不动。
  - `speak_internal` 与 `status` 在 `reap_locked` 之后调用 `expire_circuit_if_due(&mut rt, now_ms())`，到期后自动放行下一次探测。
  - `status()` 的 `available` 改为 `plugin && !circuit`（熔断窗内不可用，到期即恢复可用，不再被历史 `consecutive_failures` 卡死）。
  - 新增单测 `circuit_expires_and_half_open_recovers`：冷却期内不解除 → 到点自动清零/清原因 → 到期后半开（单次 failed/timeout 只计数 1、不熔断，满 3 次才再次熔断）。
- 探针 `scripts/probe-windows-contract.mjs`
  - 第 12 组新增 1 条断言 `tts circuit auto-expires after cooldown (half-open)`（`expire_circuit_if_due` 定义与调用点、`available = plugin && !circuit`、到期单测、清零语句）。

## 验证

| 项目 | 结果 |
| --- | --- |
| windows-shell GNU 单线程单测 | **308 passed / 0 failed / 11 ignored**（+1：`circuit_expires_and_half_open_recovers`） |
| `probe:win` | **140 passed / 0 failed**（0.6.78 为 139/0） |
| `npm run check` | 通过（tsc + vite build） |
| `probe:playlist` | ALL PASS |
| clippy（改动文件 `tts.rs` / `--bin`） | 零告警（`--all-targets` 既有测试代码 type_complexity 告警非本轮引入） |
| 发布 build 5 gates | 全 PASS（frontend / probe-win 140:0 / probe-playlist / msi-build / msi-stale） |
| MSI | `FluxHub_0.6.79_x64_en-US.msi` SHA-256 `7BFBF47C1F3C05DFF8D8407EFF2ABF3C7F6A960C96447E8DED2126AE66FDB0D5`（95.12 MiB） |
| 安装 | 用户级覆盖安装（`user-install.ps1 -Msi`）8 checks 全 PASS，安装 exe 版本 0.6.79、SHA-256 `4E7B0BF7F78178E7F13E2A615B2217990F6BEC9F9620A2116CE4B78B4DC68CE5`，与 MSI payload / `user-install-report.json` 一致 |

> 发布过程说明：`release.ps1` 的 `[3/5]` 管理员 MSI 卸载/安装步骤在本机非提权环境按预期失败（`msiexec /x` 未能移除 user-scope ARP 条目、`/i` 报 Error 1925 权限不足），随后改用既定用户级覆盖安装（`user-install.ps1 -Msi`）完成，安装与校验全部通过；构建 5 gates 已全 PASS。

## 真机验证（0.6.79，Explorer 启动 PID 36640，诊断端口）

脚本 `circuit_phase3.py` 经 WebView2 CDP 调宿主 `host_command`，顺序与结果：

| 步骤 | 实测 |
| --- | --- |
| 初始 | `available=true, consecutiveFailures=0, lastOutcome=idle` |
| 3 次朗读超时（1020 字，`timeoutMs=10000`，runId 911/912/913） | `lastOutcome=timeout`，`failures` 1→2→3；第 3 次后 `circuitUntilMs=1798123900584`（now+30s）、`available=false`、`unavailableReason="SAPI 连续失败 3 次，熔断 30 秒"`；`announcement_status.circuit.active=true` |
| 熔断期内拦截 | `tts_speak` → `tts_speak: SAPI 熔断中（剩余 29998ms）`；`announcement_enqueue` P1 → `accepted=false, decision=drop, reason=tts_unavailable`；`announcement_test`（无 force）→ 同样 `drop / tts_unavailable` |
| 30 秒到期（+1.5s 复查） | `consecutiveFailures=0`、`circuitUntilMs=0`、`available=true`；`announcement_status.circuit.active=false, available=true`（0.6.78 此步为 `available=false` 卡死） |
| 到期自动恢复试听（**不带 force**） | `announcement_test` → `accepted=true, decision=speak, reason=idle`；日志 `Enqueue reason=idle → Duck acquired → [tts] speak chars=8 runId=1 → Speak started → [tts] outcome=completed exitCode=0 failures=0 → Restore guarded`，状态 `completed / available=true` |
| 半开探测 | 到期恢复后再超时 1 次（runId 920）→ `failures=1`、`circuitUntilMs=0`、`available=true`（单次失败不再熔断）；随后无 force 试听 → `accepted / completed exitCode=0, failures=0` |

- 证据：`docs/ui-audit-0.6.41/verify-0.6.79/boot-circuit.txt`（0.6.79 熔断真机日志段）。
- 收尾：清理残留临时文本 `fluxhub-tts-29352-12.txt`（22:31 旧测试遗留，非本轮进程）；移除用户环境变量 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 并正常重启（Explorer 启动 PID 29816），`setup ready`、启动段 `[tts]`/`announce` 行数 0、`fluxhub-tts-*.txt` 0 个、无 mpv/ffmpeg 残留。

## 边界与回退

- 本次未改 `announce.rs` 的熔断消费逻辑（其本来就按 `available` 判定）；修复后 30 秒到期自动恢复，后续失败重新按 3 次阈值计数（半开）。`force=true` 的「试听/重置熔断」仍保留，可随时人工清熔断与计数。
- 真机失败路径以「超时」触发（`lastOutcome=timeout`，与 `failed` 同一熔断记账）；进程非 0 退出的 `failed` 分支仍由单测覆盖。真实按键语音键整链仍未人工验证（注入键被放行）。
- 回退：本版仅影响 TTS 状态合成与到期自动解除，退回 0.6.78 安装包即可。
