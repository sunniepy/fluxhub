# FluxHub 更新日志 · 0.6.32（2026-12-18）

主题：**补齐 0.6.30 直播源爬取设计稿 M6「编辑映射」的前端缺口——后端 `channelEdits` 覆盖逻辑早已就绪，本次在源管理页新增频道编辑面板，可按频道 key 做隐藏 / 改名 / 改组 / 置顶，随下次刷新重放生效。** 0.6.25–0.6.31 的历史变更见 `change-note-2026-12-17.md`（本版包含并取代之）。

---

## 1. 概要

| 项 | 变更前 | 变更后 | 引入版本 |
| --- | --- | --- | --- |
| 人工编辑频道 | `SourceConfig.channelEdits` 字段与后端 overlay 重放已实现，但前端无入口，用户无法保留改名 / 隐藏 / 排序 | 源管理页新增「编辑映射」面板：列出已有编辑项、从最近刷新报告的频道下拉选 key 或手工输入，配置隐藏 / 改名 / 改组 / 置顶，按 key 覆盖保存（400ms 落盘），下次刷新发布时重放 | 0.6.32 |

## 2. 实现细节

### 2.1 前端纯模型 `src/lib/stores/sourceModel.ts`
- 抽出 `ChannelEdit` 接口（原为内联类型），字段与宿主 `plugins/source_iptv.rs::ChannelEdit` 逐字对齐：`{ key, renamed?, hidden?, pinned?, group? }`。
- 新增纯函数：
  - `channelEditLabel(e)`：改名优先、否则回退 key；
  - `channelEditTags(e)`：返回「改名 / 隐藏 / 置顶 / 分组」可读标记；
  - `channelOptions(report)`：从最近刷新报告 `playlist.items[].id` 提取可编辑频道（按 id 去重，带 title/group）；
  - `normalizeChannelEdit(raw)`：key 必填、空字段省略，与后端 `serde(default)` 同口径，无效返回 `null`；
  - `upsertChannelEdit(edits, edit)` / `removeChannelEdit(edits, key)`：按 key 覆盖 / 幂等删除。

### 2.2 前端 store `src/lib/stores/sourceStore.ts`
- 新增 `saveChannelEdit(edit)` / `deleteChannelEdit(key)`，复用既有 `updateSourceConfig` → `source_config_set` 400ms 防抖落盘，**未新增任何宿主命令**。

### 2.3 组件 `src/lib/components/SourceManager.svelte`
- 新增第三块「编辑映射」面板：已有项列表（展示名 + 标记 + 改 / 删）、新增 / 编辑表单（key 带最近频道 `datalist`、改名、分组、隐藏、置顶勾选）、保存 / 取消。
- 编辑中 key 只读，避免改 key 变成新建；保存后即时提示「下次刷新发布时生效」。

### 2.4 契约探针 `scripts/probe-windows-contract.mjs`
- 新增 14 条静态断言：宿主 / TS 的 `ChannelEdit` 五个字段一致、overlay 按 key 重放、store 增改走既有 `source_config_set`（无新命令）、UI 面板入口存在、key 从刷新报告派生。

## 3. 验证

| 检查 | 结果 |
| --- | --- |
| `npm run check`（tsc + vite build） | 通过；前端产物 525.52 kB（gzip 164.11 kB） |
| `npm run probe:win` | **34 PASS / 0 FAIL**（新增编辑映射 14 条） |
| `cargo test --offline --no-default-features --test source_probe_dedup` | 27 passed（含 `refresh_honors_channel_edits_rename_hide_pin`） |
| `cargo test --offline --no-default-features --test host_contract_gate` | 22 passed |
| 0.6.32 发布 MSI | `release.ps1 -Bump patch -SkipInstall` 成功，MSI 55.96 MiB，旧 0.6.31 MSI 已清 |
| 0.6.32 安装 | `user-install.ps1 -Msi` 用户级覆盖，8 项检查全 PASS，HKCU 卸载项 0.6.32，exe sha256 `C69C186ADC5EFA09…` 与 MSI 载荷一致 |
| 0.6.32 启动与真机 | `explorer.exe` 启动 pid=5784，文件版本 0.6.32，回灌 EPG 278 频道 / 15951 节目，boot.log 本轮无 error/panic；切到源管理页截图确认「编辑映射」面板正常渲染（`docs/verify-edit-map-0.6.32.png`） |

**版本落点（7 处）**：`package.json`、`package-lock.json`、`Cargo.toml`、`src-tauri/Cargo.toml`、`windows-shell/Cargo.toml`、`windows-shell/tauri.conf.json`、`src/lib/stores/marketModel.ts` 均为 0.6.32。

## 4. 发布状态与边界

- **已发布并覆盖安装（0.6.32，当前）**：用户级 `%LOCALAPPDATA%\Programs\FluxHub`，无 HKLM 机器级安装；用户数据（fluxhub.db / WebView2）保留。`release-report.json` 仍是早期机器级报告，不代表当前安装状态。
- **功能边界沿用 master §15**：无真码率探测、无 JS 渲染爬取、无侧载 `.fxp`、无周期后台定时、无播放端 failover；编辑映射只影响刷新发布出的列表，不改动播放列表页的会话态。
