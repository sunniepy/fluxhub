# 连续 SAPI 失败熔断真机验收（2026-12-24）

目标：验证 D11「连续失败 3 次熔断 30 秒」在真机上会被触发、熔断期内正确拦截、到期后自动恢复。

## 方法

- 通过 WebView2 调试端口（`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222 --remote-allow-origins=*`，测后已清除并重启）在页面上下文调 `window.__TAURI_INTERNALS__.invoke('host_command', ...)`。
- 失败制造：`tts_speak` 传 1020 字中文长文本 + `timeoutMs=10000`，SAPI 无法在 10 秒内读完 → 被壳侧超时 kill → `lastOutcome=timeout`，计入连续失败（与 `failed` 同一记账分支）。
- 判定字段：`tts_status` / `announcement_status` 的 `consecutiveFailures`、`circuitUntilMs`、`available`、`unavailableReason`、`circuit.active`，以及 `announcement_enqueue/test` 的 `decision/reason`。

## 0.6.78 真机首跑（暴露缺陷）

| 步骤 | 结果 |
| --- | --- |
| 3 次超时（runId 901/902/903） | `failures` 1→2→3；第 3 次 `circuitUntilMs=1798123388884`（+30s）、`available=false`、`unavailableReason="SAPI 连续失败 3 次，熔断 30 秒"` ✅ |
| 熔断期 | `tts_speak` → `SAPI 熔断中（剩余 20781ms）`；`announcement_enqueue` P1 / `announcement_test` P0 → `drop / tts_unavailable` ✅ |
| 30 秒到期 +1.5s | `consecutiveFailures=3`、`available=false`、`unavailableReason=""`；`announcement_status.circuit.active=false` 但 `available=false`；P1 enqueue 与 P0 test 仍 `tts_unavailable` ❌ 熔断到期不自动恢复（死锁，除非手动 force 重置或直接调 `tts_speak` 成功） |
| `announcement_test {force:true}` | 重置成功：`accepted / speak`，`completed exitCode=0 failures=0 available=true` |

## 0.6.79 修复后真机复验（PID 36640）

| 时间点/步骤 | 实测 |
| --- | --- |
| 3 次超时（runId 911/912/913） | `failures` 1→2→3；第 3 次 `circuitUntilMs=1798123900584`、`available=false`、原因同上 ✅ |
| 熔断期拦截 | `tts_speak` → 剩余 29998ms；P1 enqueue / P0 test 均 `drop / tts_unavailable` ✅ |
| 到期 +1.5s | `failures=0`、`circuitUntilMs=0`、`available=true`；`announcement_status.circuit.active=false, available=true` ✅ 自动恢复 |
| 无 force `announcement_test` | `accepted / speak / reason=idle` → `[tts] speak runId=1` → `completed exitCode=0 failures=0` ✅ |
| 半开：再超时 1 次（runId 920） | `failures=1`、`circuitUntilMs=0`、`available=true`（不立即熔断）✅ |
| 随后无 force `announcement_test` | `accepted / completed exitCode=0 failures=0` ✅ |

日志证据：`docs/ui-audit-0.6.41/verify-0.6.79/boot-circuit.txt`。
