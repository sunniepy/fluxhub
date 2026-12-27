# 0.6.68 发布说明 — AI P0 安全底线与 P2 补强装机

日期：2026-12-23｜构建方式：PowerShell 5.1 + GNU 工具链（stable-x86_64-pc-windows-gnu）｜安装方式：用户级覆盖安装

## 版本与产物
- 版本：0.6.67 → **0.6.68**（patch 升版）；`release-report.json` mode=build-only、failed=0、5 项 checks 全 PASS：frontend（tsc --noEmit + vite build）、probe-win 102/0、probe-playlist ALL PASS、msi-build、msi-stale（kept 1 / removed 1）。
- MSI：`E:\AI\FluxHub\windows-shell\target\release\bundle\msi\FluxHub_0.6.68_x64_en-US.msi`（99,684,352 字节 / 95.07 MiB），SHA-256 `3CF968CCDF6D4C5930D3F3E8EA369F3E809DB5A16E5E6768B465441EED30095B`。
- 安装目录：`C:\Users\Guoguo\AppData\Local\Programs\FluxHub`；`user-install-report.json` failed=0、8 项 checks 全 PASS、machineLeftover 为空。
- 安装 exe SHA-256：`087F85364A1908DA33E37D38589A83DD19E6B7ACC96DE9E0B80F8269EAD7E6DC`（29,751,389 字节），与 MSI payload 一致。
- Explorer 启动：PID **93572**，StartTime 18:58:44，Responding=True，FileVersion/ProductVersion=0.6.68，全机仅此 1 个 fluxhub 进程。

## 本版包含（相对已安装 0.6.67）
1. **PCM 落盘修复**：语音键与直播 ASR 共用 `pcm_out_args`，FFmpeg 输出启用 `-flush_packets 1`（0.6.66 源码补丁，本次装机）。
2. **语音 P0-A**：独立 `VOICE_EPOCH`，换台/换片/停播先取消；旧 stop/cancel/intent 守卫；前端 `finalizeVoice` 统一收尾；钩子上限对齐 20s（0.6.66 源码补丁，本次装机）。
3. **钩子周期重装竞态修复**：0.6.67 移除 60s 周期卸载重装，保留安装失败重试与状态自愈（0.6.67 已安装版已含）。
4. **`ai_summary` 测试全局状态污染修复**：仅 `#[cfg(test)]` 区新增串行锁与 `reset_state()`，生产零改动。
5. **AI P0-1 云端 AI 独立开关（默认关）**：`ai_guard.rs` + `net_transport` 双闸 + `ai_status`/设置页开关与用量区；开关覆盖全部非回环外发，本地模型与回环不受影响。
6. **AI P0-3 最小成本账与日上限**：`host_api` 的 `ai_usage_get/ai_usage_consume`，kv ns=ai_usage，默认 100 次/日，写库失败 fail-closed；缓存命中/拒绝/解析失败不计数。
7. **AI P2 补强**：逐跳重查云开关、`charged` 保证同请求只扣一次账、首跳回环→公网跳补扣、AI 入口跨 host 302 剥离 Bearer；`ns_consume` 用 rusqlite RAII `BEGIN IMMEDIATE` 事务替代进程内日账缓存，COMMIT 失败自动回滚；设置页补不支持态与用量联动刷新；新增 3 条 302 门禁单测与 2 条事务单测。

详见：
- `docs/change-note-2026-12-22-0.6.66-pcm-flush.md`
- `docs/change-note-2026-12-22-0.6.66-voice-p0a.md`
- `docs/change-note-2026-12-22-0.6.67-hook-rereg.md`
- `docs/change-note-2026-12-23-0.6.67-ai-p0-guard.md`
- `docs/change-note-2026-12-23-0.6.67-ai-p2-guard.md`

## 装后独立核对（质量官，启动级 ship）
- 进程/版本/哈希与两份报告三方一致；boot.log 本次新增 726B，含 start pid=93572、[window] setup ready、[remote-keys] `winTapGraceMs=140 holdMs=500 healPollMs=100`、[raw-mouse] 已安装、[storage] 持久库挂载；新段 ERROR/panic=0，无重启循环。
- 只读查询 `fluxhub.db` 的 `kv(ns=app.settings,key=v1)`：**`ai.cloudEnabled` 存在且为 `false`**，未输出任何配置全文或密钥。
- 备份 `backups/fluxhub-db-before-dpapi-20261223-1852.db` 存在、9,048,064 字节、SHA-256 `A2F597F5CA23BFC8CE15831F6E9E894864A9F367589FBDD67C25F19552E281A3`、`integrity_check=ok`，11 表与现库一致，安装未触及。
- 安装防呆：HKLM（含 WOW6432Node）无 FluxHub 条目、Program Files/ProgramData 无目录、Public Desktop 无快捷方式；HKCU ARP=0.6.68 指向用户目录。
- 积木护栏 `arch_guard.mjs src scripts` = **91/100**（45 文件 8052 行，P0 1 / P1 0 / P2 20），与 18:48 基线报告逐字节一致，零新增架构回归。

## 未验证与遗留
- 本轮只做装机+启动级验证：播放、Win+H/按住说话、飞鼠滚轮音量等真实交互未逐项回归；probe-win 102/0 与 probe-playlist 由构建脚本实跑、质量官未独立重跑；长时稳定性未验证；未构建 MSVC 产物。
- **既有 P0 挂账**：`scripts/playlist-probe.mjs`（447 行/51 定义，上帝文件）早于本轮、不在发布产物运行路径，按团队红线需下一轮清零。
- **既有 P1 密钥旁路**：`plugin_config_get` / `plugin_config_export` 原样回全量 config（`host_api.rs:1991-2008,2270-2295`，`SettingsView.svelte:122,150` 可调），已配 `com.acme.translate` 密钥时原文可进前端回包并随 `fluxhub-config.json` 导出，绕过 `backend_public` 脱敏（`docs/design-ai-p0-2026-12-23.md:27` 已记录）。建议纳入 P0-2 DPAPI 迁移一并处理。
- P2：`.tmp-verify` 临时产物建议在用户确认清理生成物时一并清出；直接扫项目根得 83/100 是 `.tmp-verify` 误入计数，非源码问题，不作基线。
- 语音键真机排查仍在用户暂停状态；P0-2 DPAPI 密钥迁移未实施（用户选择仅保留备份，Key 未轮换）。
