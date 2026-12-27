# 0.6.67 源码变更说明 — AI P0 安全底线（一阶段）+ 测试污染修复

日期：2026-12-23｜性质：**仅源码改动，未打包、未安装、未升版本、未做真机操作**
依据：`.delivery-progress.md` 下一步第 2/3 项；方案见 `docs/design-ai-p0-2026-12-23.md`。

## 用户已确认的取舍
- 实施范围：P0-1（云端 AI 独立开关）+ P0-3（最小成本账与日上限），P0-2 DPAPI 密钥迁移单独一轮。
- 开关覆盖**全部非回环外发**（含在线翻译/试译、EPG 看点、实时摘要、语音、双语字幕）；本地模型与回环不受影响。
- 默认日上限 **100 次/日**（本地自然日实际非回环外发请求次数，缓存命中/拒绝/解析失败不计）。

## 一、修复 ai_summary 测试全局状态污染
仅改 `windows-shell/src/ai_summary.rs` 的 `#[cfg(test)]` 区，生产代码零改动：新增测试串行锁 `STATE_TEST_LOCK` 与 `reset_state()`（置 `*s = Inner::default()`，不动生产 `reset()`），三个状态用例入口持锁并首尾清理。根因是全局 `STATE: OnceLock<Mutex<Inner>>`(:33) 被 3 个用例共用，生产 `reset()`(:153) 不清 `pushed/submitted` 且不隔离用例。

## 二、AI P0-1 云端 AI 独立开关（默认 false）
- 新增 `windows-shell/src/ai_guard.rs`：`cloud_enabled()` 经 `host_api::settings_get` 读 `/settings/ai/cloudEnabled`，缺失/DB 错/非 bool 一律 false（fail-closed）；`outbound_allowed` 仅放行回环 + `allow_private`；`status_view` 供 `ai_status`。
- 双闸：`translate_online.rs:110-114,440` 的 `load_cfg/ready_cfg` 与 `backend_router.rs:140-146` 的 `HttpBackend::translate` 为第一道；`net_transport.rs:987-1000` 的 `post_json_deadline(_task)` 入口为第二道，兜住 `online_fallback_cfg` 漏网点。仅作用于 AI 请求入口，EPG/直播源/下载/插件市场联网不受影响。
- `ai_derived.rs:305-316` 把门禁/超限映射为 `Unavailable("daily-cap")`，不熔断不重试；`main.rs:16,285` 的 `ai_status` 增加 `cloudAiEnabled`、`cloudAiMode`、`usage` 只读视图。
- 前端 `settingsStore.ts:78,97,247` 增 `ai.cloudEnabled` 默认 false；`SettingsView.svelte` 增加「云端 AI」开关（常驻状态槽、宿主不支持时 disabled）与「今日云端 AI 用量（只读）」区，全走既有令牌，不自增计数。

## 三、AI P0-3 最小成本账与日上限
- `src-tauri/src/shell/host_api.rs:131-133,1753-1953,3443-3444` 新增 `ai_usage_get` / `ai_usage_consume` 并进 `SHARED_COMMANDS`，写 `fluxhub.db` 的 `kv(ns="ai_usage", key="YYYY-MM-DD")`，含 `requests/blocked/cap/byTask/byHost`，进程内缓存、跨日切键、写库失败 fail-closed；`cap=100` 边界由 `host_api.rs:1823` 与单测保证。
- 扣账时机（质量官首轮 no-ship 后的 P1 修复；2026-12-23 18:17 P2 补强后已升级为逐跳门禁）：额度消费在 `net_transport.rs:773-791` 的 `hop_preflight` 内，位于 SSRF、`parse_http_url` 之后、真正发出 HTTP 动作之前；每跳重查云端开关，`charged` 标志保证同一次请求最多扣一次账（首跳回环未扣账时，302 到公网且开关开会在该公网跳补扣一次），跨 host 302 剥离 `Authorization`。入口只留开关判定。`post_json_timed` 传 `usage_task=None`，`post_json` 全项目零调用，无绕过双闸的出网口。
- 设置页统计（第二个 P1 修复）：`SettingsView.svelte:623-645` 改 `diffLeaves` 递归数叶子、`diffCount` 按 `GROUP_DEFAULTS[g]` 分支统计，translation 组现含 `translation.backend` 与 `ai.cloudEnabled`；`resetGroup`(:263) 走同一份默认值，可把开关还原 false。

## 四、验证（实证）
- windows-shell：GNU 工具链 `cargo test --offline -- --test-threads=1` = **263 passed / 11 ignored**（基线 253，+10 条新测）；默认并发 10 轮全绿 0 失败；`cargo clippy --offline --all-targets` 告警数与基线持平（12+21）。
- 内核：`cargo test --offline --lib --no-default-features` = 318 passed；`selftest_gate` 4/4；`host_contract_gate` 22/23（`host_contract_gate.rs:439` 缺 `fh_show_staged`，既有）。
- 前端：`npm run check`（tsc + Vite build）通过。
- 积木护栏：`arch_guard.mjs src scripts` = **91/100**（P0 1 条为既有 `scripts/playlist-probe.mjs`，与基线持平）。**注：`arch_guard.mjs windows-shell/src` 的 100/100 是 0 文件空扫（脚本只扫 js/ts/py），不作证据**，此处如实标注以免误记为基线。
- 质量官独立验证：首轮 no-ship（2 个本轮引入 P1），修复后复验 **ship**，两个 P1 均关闭；回归确认六路径零外发单测、回环放行、非 AI 联网无误拦、fail-closed 与双闸未削弱。

## 五、未做与遗留
- 本轮**未**做：P0-2 DPAPI 密钥迁移/密钥轮换、P1 `ai_derived` 接 Router、语音键/钩子、打包安装、升版本、真机操作。
- 质量官列出的 P2 已于本日后续补强中全部关闭：回环首跳被 302 到公网时第二跳绕过门禁、跨进程多开日账缓存互相覆盖、宿主不支持态永久显示「正在读取用量…」且用量仅 onMount 拉一次、重定向后续跳无专门单测；详见 `docs/change-note-2026-12-23-0.6.67-ai-p2-guard.md`。
- 既有偶发：默认并发 `asr.rs:4458`、`live_resolve_real_winhttp_local_pool_roundtrip`、fluxdown/ffmpeg/translate_batch 本地 mock 类；根默认 features 编译失败 `libc`（`src-tauri/Cargo.toml:26-27` 与 `s2d/ffi.rs:130`），均与本次改动无关。
- 待真机或用户环境确认：`settingsSync.ts:80` 异步写库后开关热生效时序、daily-cap 下播放/EPG 面板无报错。
