# ai_derived 接入统一 Router / 熔断（2026-12-23）

## 结论
P1 已完成，质量官独立复验 **ship**。本轮仅源码与文档，未打包、未安装、未升版本。

## 变更
- `backend_router` 新增 AI 专用 aux 固定接口：OpenAI system/user 请求体，复用 `net_transport::post_json_deadline_task(..., TASK_AI_AUX)` 的唯一 SSRF、逐跳云端开关与日账闸，不新增第二套出网。
- aux 路由在线优先、本地兜底，复用既有熔断器：连接失败立即熔断，429/5xx 累计熔断；Busy 不重试、不计推理/失败、不熔断。
- 云端策略拒绝（开关关闭、日上限、用量不可用）直接降级为不显示，不回退本地、不计后端故障。
- `ai_derived` 保留代次校验、解析、D4 单主缓存与只读派生域；缓存按实际成功后端隔离，在线标签 `ai-derived` 保持兼容，本地标签 `ai-derived-local`，本地结果不写在线键。
- 候选 C 语音继续强制 `local_only`：非回环或未允许私网的配置直接 `Unavailable("local-only")`，零外发。
- 修复在线配置快照退化：仅 `ai.cloudEnabled` 真值翻转触发 cfg-only 刷新；只换配置，不复位熔断。主题、音量等无关设置不清熔断，插件换 Key/端点仍走原刷新并显式复位。
- Busy 未发包不再增加 INFERENCES/FAILURES；补在线+本地双失败、缓存不写入、配置同源与熔断保留测试。

## 兼容口径（重要）
- `infer_cached` 仍以 `ready_cfg()` 为放行闸：**云端开关关闭时，EPG 看点与实时摘要不运行本机模型**，返回 `Unavailable("no-config")`，避免默认关状态下偷连本地服务。
- **例外：语音候选 C** 走显式回环配置，不受上述在线就绪闸限制，但仍强制回环、禁止在线兜底。
- 本地 aux 默认指向既有本地模型端点，摘要/EPG 提示词质量与真实回退耗时尚未真机验证。

## 验证
- windows-shell GNU 单线程：**284 passed / 0 failed / 11 ignored**（基线 266，新增 18）。
- 内核 `--no-default-features --lib`：**320 passed / 0 failed**。
- `npm run check` 通过；积木护栏 **95/100，P0 0 / P1 0**，与基线一致。
- 质量官逐条定向复跑 6 条修复测试；确认 Busy 零计数、双失败各调用一次且无缓存写入、cfg-only 刷新不清熔断。

## 待真机确认
- `settingsSync.ts` 异步写库与开关刷新窗口的真实时序。
- 无可用本地服务时，在线→本地失败回落的端到端耗时；EPG 逐条串行可能增加等待。
- 本地模型对摘要/EPG system/user 提示词的实际质量。
