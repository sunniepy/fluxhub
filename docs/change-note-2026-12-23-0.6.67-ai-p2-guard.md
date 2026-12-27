# 0.6.67 源码变更说明 — AI P0 安全底线 P2 补强

日期：2026-12-23｜性质：**仅源码改动，未打包、未安装、未升版本、未做真机操作**
依据：`.delivery-progress.md` 下一步第 3 项；方案评审见本轮架构与质量官记录；上一轮方案见 `docs/design-ai-p0-2026-12-23.md`。

## 一、逐跳云端 AI 门禁与重定向扣账（安全 P1）
- `windows-shell/src/net_transport.rs:763` 新增 `hop_preflight`，在 `post_json_timed_cancellable` 的每跳循环中依次执行 SSRF 校验、`parse_http_url`、云端开关检查 `outbound_allowed(&current, allow_private)`、仅在 `!charged` 时扣账；`usage_task=None` 的非 AI 入口只走 SSRF，不查云开关也不扣账，EPG/直播源/下载/插件市场无误拦。
- 堵住原绕过：首跳回环 + `allow_private=true` + 云开关关 → 302 到公网时第二跳现在被拒（fail-closed，零外发）；首跳回环未扣账而 302 到公网且开关开时，在该公网跳补扣一次；同一次请求最多扣一次账。
- `windows-shell/src/net_transport.rs:810,833` 记录首跳 host，AI 入口跨 host 302 剥离 `Authorization: Bearer`，防止密钥随跳转外泄（非 AI 重定向语义不变）。
- `windows-shell/src/ai_guard.rs:56,138,160` 扣账返回「是否真正扣过」，支撑上述首跳回环与测试注入 `TEST_CONSUME` 两种口径；所有调用方与测试钩子同步。

## 二、跨进程原子日账（正确性 P2）
- `src-tauri/src/kernel/storage.rs:261-281` 新增通用 `ns_consume`，使用 `rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)` + `tx.commit()`，闭包只处理 `Option<&str> -> Result<String, KernelError>`，内核层不依赖业务类型；rusqlite 0.31 的 `Transaction::Drop` 默认回滚，闭包失败与 COMMIT 失败均自动回滚且保留原始错误。
- `src-tauri/src/shell/host_api.rs:1901,1912,1921` 删除进程内 `AI_USAGE_CACHE`，`ai_usage_get` 直读 DB，`ai_usage_consume` 走 `ns_consume`；写库失败仍 fail-closed（回 `ok:false`），`cap=100` 不变。
- 单测：`src-tauri/src/kernel/storage.rs:1633` 两 `Storage` 实例交替消费 120 次仅允许 100、blocked=20、失败回滚；`:1688` 延迟外键令 INSERT 成功而 COMMIT 失败，断言返回 commit 错误、原值不变、同连接可继续 `BEGIN IMMEDIATE` 与 `ns_consume`。

## 三、设置页不支持态与用量刷新（体验 P3）
- `src/lib/components/SettingsView.svelte:1180-1188` 补 `aiUsageUnsupported` 分支（提示当前宿主不支持云端 AI 用量统计、按关闭处理并禁用开关），消除永久「正在读取用量…」；`:379-381,1065-1068` 切开关与 `refreshAiStatus` 后联动 `refreshAiUsage()`，busy 闸防循环刷新；颜色走令牌、无裸 hex、未改 theme.css 锁定项。

## 四、重定向单测
- `windows-shell/src/net_transport.rs:2365,2382,2411` 新增 3 条 302 mock server 单测：关态首跳回环→公网跳零外发零扣账、两跳仅扣一次且首跳 Bearer 保留/跨 host 剥离、私网跳被 SSRF 拒。127.0.0.2/3 按 `ai_guard.rs:101-115` 口径属非回环且 WinHTTP 可达本机，未连真实公网。

## 五、验证（实证）
- 质量官独立复验裁决 **ship**（首轮 no-ship 的 `ns_consume` COMMIT 失败未回滚 P1 已修复并关闭）。
- windows-shell GNU 单线程 `cargo test --offline -- --test-threads=1` = **266 passed / 0 failed / 11 ignored**（较 263 增 3 条，0 warning）。
- 内核 `cargo test --offline --lib --no-default-features` = **320 passed / 0 failed**（较 318 增 2 条）。
- `npm run check`（tsc --noEmit + vite build）通过。
- 积木护栏 `arch_guard.mjs src scripts` = **91/100**，P0 1（既有 `scripts/playlist-probe.mjs`）、P1 0、P2 20，与改动前基线 `.tmp-verify/arch-guard-yan2.txt` 逐项一致，无新增/未降分。
- 机检日志：`.tmp-verify/yan-{windows,npm,kernel}-final.txt`、`.tmp-verify/arch-guard-yan-final.txt`。

## 六、未做与遗留
- 本轮**未**做：P0-2 DPAPI 密钥迁移/密钥轮换、P1 `ai_derived` 接 Router、语音键/钩子、打包安装、升版本、真机操作、Git 初始化。
- 待真机/用户环境确认：多进程同时并发抢账压测（现为双连接交替串行模拟）、磁盘满/锁异常下 COMMIT 失败恢复、旧宿主设置页禁用态、`settingsSync.ts:80` 异步写库后开关热生效时序、daily-cap 下播放/EPG 面板无报错。
- 既有基线项未触碰：`scripts/playlist-probe.mjs`（护栏 P0 既有）、既有偶发测试、根默认 features 的 `libc` 编译失败；语音键真机排查仍在用户暂停状态。
