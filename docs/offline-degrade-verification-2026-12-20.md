# 断网降级 真机验证报告（2026-12-20）

> 类型：真机验证（未改源码、未升版本、未发版）｜ 版本：FluxHub 0.6.61（已装 exe）｜ 验证人：WorkBuddy
> 关联设计：`docs/bilingual-scenario-design-2026-12-19.md` §7.16（双通道调度原型 14/14 PASS）、§7.8 降级动作表、§9.2 双通道
> 截图目录：`docs/ui-audit-0.6.41/verify-0.6.61/`

## 1. 结论

断网/故障降级链路在已安装的 0.6.61 真机 exe 上**逐态验证通过**（真实 WinHTTP + 真实路由 + 真实 UI 结果行）：

| # | 场景 | 实测结果（UI 原文） | 结论 |
|---|---|---|---|
| 1 | 双通道不可达（本地+在线同指 8080，无监听） | `Hello world. · degraded · 3451ms · 降级保留原文` | ✅ degraded 保留原文 |
| 2 | 本地挂 + 在线通（mock 8090） | `【在线mock】Good morning. · online-openai · 2100ms` | ✅ 回落在线成功 |
| 3a | 本地通（llama-server Hy-MT3 @8080） | `晚上好。 · local-hymt3 · 276ms` | ✅ auto 命中本地 |
| 3b | 强制在线 + 在线挂（死端口 65530） | `Connect:online-openai:翻译请求超过 1400ms 未完成（应用层 deadline）；目标端口无监听（立即熔断）、degraded:1）…请检查 Key、端点与联网` | ✅ 立即熔断 + degraded |
| 4a | 在线 endpoint 恢复（改回 mock 8090 保存） | `【在线mock】Good evening. · online-openai · 8ms` | ✅ 恢复回通道 |
| 附 | 同句二次在线试译 | `【在线mock】Good evening. · cache · 0ms · 缓存命中` | ✅ 缓存命中零网络 |

配置验证后**已完整还原**（`com.acme.translate` → `endpoint=http://127.0.0.1:8080/v1/chat/completions`，其余字段原样），8080/8090 已无监听、无 llama-server 残留，FluxHub 0.6.61 仍在运行。

## 2. 验证环境与构造方法

- **初始配置**（只读核实 `fluxhub.db` / `plugin_config(com.acme.translate)`）：
  `{"provider":"openai","endpoint":"http://127.0.0.1:8080/v1/chat/completions","api_key":"local","model":"Qwen3-4B-Instruct-2507","allow_private":true}`
- **双后端语义**（0.6.58/0.6.56 落地）：
  - 本地后端固定 `default_local_cfg()` → `127.0.0.1:8080`，model `Hy-MT3-1.8B-StreamRevise`
  - 在线后端 = `ready_cfg()` 读 `plugin_config(com.acme.translate)`（同一份配置 → 当前也指 8080）
- **初始态**：8080 无监听（llama-server 未运行）→ 天然「双失败」。
- **构造手段（不碰源码、可反复恢复）**：
  - 在线端替换：设置 →「翻译与 AI」→ 在线模型配置（「保存在线配置」→ `translation_backend_set` → `refresh_online()` 热刷新，且复位在线熔断）。
  - mock 在线：`.workbuddy/tmp/mock_online.py` 监听 `127.0.0.1:8090`，OpenAI 兼容 `POST /v1/chat/completions`（兼容单句与 JSON 数组批量），返回 `【在线mock】+原文`；`GET` 返回 200。
  - 本地启动：`D:\llama.cpp\bin\llama-server.exe -m D:\llama.cpp\models\Hy-MT3-1.8B-StreamRevise-Q4_K_M.gguf --host 127.0.0.1 --port 8080 -c 2048 -ngl 99 --no-webui --temp 0`（`/health` 1s 内 ok）。
  - 死端口：在线 endpoint 改 `http://127.0.0.1:65530/v1/chat/completions`（`allow_private=true` 允许私网）。

## 3. 逐场景证据

| 场景 | 构造 | 操作 | 实测 | 截图 |
|---|---|---|---|---|
| 1 双失败 | 8080 无监听 | 「试译」输入 `Hello world.` → 试译 | `Hello world. · degraded · 3451ms · 降级保留原文` | `g8-try-fulldown.png` |
| 2 本地挂+在线通 | 起 mock 8090；endpoint 改 `http://127.0.0.1:8090/v1/chat/completions` → 保存在线配置（提示「已保存在线配置 · 密钥已配置 · 在线通道就绪」，状态行端点 8090） | 试译 `Good morning.` | `【在线mock】Good morning. · online-openai · 2100ms` | `g9-online-mock.png`、`g10-auto-online.png` |
| 3a 本地通 | 启 llama-server Hy-MT3 @8080（在线配置仍 8090） | 试译 `Good evening.`（auto） | `晚上好。 · local-hymt3 · 276ms` | `g11-auto-local.png` |
| 3b 强制在线挂 | endpoint 改 `http://127.0.0.1:65530/...` 保存（状态行端点 65530） | 点「在线试译（用上方文本）」 | 失败提示（略去前缀）：`在线试译未成功（Connect:online-openai:翻译请求超过 1400ms 未完成（应用层 deadline）；目标端口无监听（立即熔断）、degraded:1）…请检查 Key、端点与联网` | `g12-online-dead.png`、`g13-forced-online-dead.png` |
| 4a 恢复 | endpoint 改回 `http://127.0.0.1:8090/...` 保存 | 在线试译（Good evening.） | `【在线mock】Good evening. · online-openai · 8ms` | `g15-online-recover.png` |
| 附 缓存命中 | 同上，再点一次在线试译 | 在线试译 | `【在线mock】Good evening. · cache · 0ms · 缓存命中` | `g16-online-down.png`（mock 已停，仍命中缓存） |
| 还原 | endpoint 改回 `http://127.0.0.1:8080/...` 保存 | — | 状态行：`端点 http://127.0.0.1:8080/v1/chat/completions · 模型 Qwen3-4B-Instruct-2507 · 允许本机/内网端点`；提示「已保存在线配置 · 密钥已配置 · 在线通道就绪」 | `g21-restore-endpoint.png` |

## 4. 关键观察

1. **双失败耗时 3451ms**：与 §7.16 T8 mock 的 3542ms 同量级（本机连接被拒约 2s + 在线通道 1400ms deadline）。
2. **在线 deadline 1400ms 生效**：场景 3b 的提示原文写明 `翻译请求超过 1400ms 未完成（应用层 deadline）`；与 `scene_timeouts` 的 `Scene::Live online-openai=1400ms` 一致。
3. **连接层「立即熔断」真实生效**：3b 提示 `目标端口无监听（立即熔断）`；同句后续请求不再代理重连。
4. **缓存键隔离 & 命中**：同句二发走 `cache · 0ms`；backend 命中显示（`online-openai` / `local-hymt3` / `degraded`），未串译文。
5. **UI 三态可读**：成功（译文 · backend · 耗时）/ 缓存 / degraded（保留原文 + 原因）都能在设置页结果行读到。

## 5. 未做 / 局限

- **未测「熔断冷却 15s 到期后自动回通道」**（`CONNECT_COOLDOWN`）：需在线先失败熔断（open），等 >15s 冷却到期自动重试成功。本轮的自动回通道由 **4a「保存配置即刷新+复位熔断 → 8ms 成功」** 覆盖；纯冷却自动恢复未做（验证过程中自动化与被测机器上的浏览器操作抢前台，为不干扰用户操作主动中止）。
- **在线通道用 mock，非真实硅基流动 Key**：真实在线 API 的 401/429/5xx 语义仍待用户填 Key 后跑 `online_real_siliconflow_end_to_end`。
- 场景 3b 用「强制在线」按钮触发；auto 在本地通时直接命中本地（276ms），未等在线（符合设计「直播本地优先」）。
- 本地后端为 Hy-MT3（与 `default_local_cfg` 的 model 名一致）；在线草稿 model 仍是 `Qwen3-4B-Instruct-2507`（mock 忽略 model 字段）。
- 验证期间 Chrome 前台被用户占用，自动化偶发把按键/粘贴送到 Chrome（例：Chrome 页面内查找弹出 `How are you today?`；按 Esc 可关闭）；FluxHub 本体未受影响。

## 6. 复现

- UI 自动化脚本：`.workbuddy/tmp/grad_probe.py <pid> <cmd>`（`ctrlk` 用 Ctrl+K 聚焦设置搜索框；`settext` 改试译框；`try` 点试译；`forceonline` 点在线试译；`setendpoint` 改在线端点并保存；`activate` 用 ALT 键技巧抢前台并被前台校验兜底）。
- mock 在线：`.workbuddy/tmp/mock_online.py`（8090）。
- 清理核对：`Get-NetTCPConnection -LocalPort 8080/8090` 无监听；无 `llama-server`；`plugin_config(com.acme.translate)` endpoint=8080。
