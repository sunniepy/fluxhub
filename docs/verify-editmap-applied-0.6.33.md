# 0.6.33「编辑映射」真机刷新并发布生效验证 · 2026-12-18

对已安装的 FluxHub 0.6.33（用户级 `%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe`）做一次端到端验证：在源管理页配置人工编辑项（`channelEdits`），真实执行「刷新并发布」，核对发布快照 `source-last-good.m3u` 中改名 / 分组 / 隐藏 / 置顶四项是否全部生效。验证后完整还原了用户环境。

## 1. 环境与前情

- 版本：**0.6.33**（用户级安装，唯一版本；MSI 55.96 MiB，8 项安装检查全 PASS）。
- 验证前本机状态：`channelEdits=0`、`sources=0`、`discovery=1`、`allowPrivate=false`、`refreshOnStart=false`；从没做过真机源刷新，因此无 `source-last-good.m3u` 快照、无 pending 标记。EPG 数据 278 频道 / 15951 节目。

## 2. 难点与方案

1. **没有可用源**：刷新需要有内容的数据源。用内核测试桩数据不够「真机」，改用本地确定性源。
2. **SSRF 门禁**：`is_public_url` 拒绝内网/回环地址。配置项 `allowPrivate=true` 可放行（源下载与频道探活共用同一开关）。验证后还原为 `false`。
3. **发布有副作用**：刷新发布会经前端 `rememberPlaylist` 覆盖当前播放列表视图。因此验证前先备份整库和源配置，结束后从备份恢复并清理快照/标记。
4. **UI 真机操作**：用 `explorer.exe` 启动（命令行直启会卡 WebView2），Win32 消息注入点击；设 DPI 感知（`SetProcessDpiAwareness(1)`）后截图定位，`PIL.ImageGrab` 截屏。

## 3. 验证步骤

### 3.1 起本地确定性源
本地 `python -m http.server 18765 --bind 127.0.0.1` 提供：
- `verify.m3u`：3 个频道，`tvg-id` 分别为 `cctv1`、`hide1`、`pin1`，线路指向同服务的 `ch1.m3u8` / `ch2.m3u8` / `ch3.m3u8`；
- `ch*.m3u8`：合法 HLS 头（`#EXTM3U` / `#EXT-X-VERSION:3`），保证探活（验效）能通过。

### 3.2 备份并注入验证配置
- 原源配置备份到 `backups/pre-verify-config.json`（另有一份删除演示项前的整库备份 `backups/fluxhub-db-before-editmap-cleanup-20261218-071418.db` + `.source-config.json`）。
- 关闭应用后直接更新 `plugin_config` 表（`plugin_id='com.fluxhub.source.iptv'`）：
  - `allowPrivate = true`
  - `discovery = [{ id:'d-verify', kind:'m3u', url:'http://127.0.0.1:18765/verify.m3u', enabled:true }]`
  - `sources = [{ id:'s-verify', url:'http://127.0.0.1:18765/verify.m3u', enabled:true, name:'验证源', trust:'high' }]`
  - `channelEdits`：
    | key | 字段 | 预期 |
    | --- | --- | --- |
    | `tvg:cctv1` | `renamed:'验证改名CCTV1'`, `group:'验证分组'` | 改名 + 改组生效 |
    | `tvg:hide1` | `hidden:true` | 从发布列表移除 |
    | `tvg:pin1` | `pinned:true` | 排到第一条 |

### 3.3 真机操作
1. `explorer.exe` 启动 0.6.33，进入源管理页（界面显示发现源 / 已确认源为本地地址，编辑映射 (3)）。
2. 点「刷新并发布…」→ 出现内联确认条「将覆盖当前播放列表（1 个已确认源）。确认刷新 / 取消」→ 点「确认刷新」。
3. 等待完成，界面提示「发布 2 条线路 / 2 组」。

## 4. 验证结果（全部生效）

**刷新报告（界面报告条）**：采集 1/1 源 · 节目 2 · 分组 2 · **验效 3/3** · 内容拒收 0 · 冻结 0 · 跳过 0 · 单源频道 3 · **耗时 39ms** · 已发布。报告条同时显示「回滚 / 重试」按钮。

**发布快照核对**（`%LOCALAPPDATA%\fluxhub\snapshots\source-last-good.m3u`，按 UTF-8 读取；PowerShell 控制台直接显示中文会因编码乱码，需用 Python 校验）：

| 编辑项 | 结果 |
| --- | --- |
| 改名 `tvg:cctv1` → 验证改名CCTV1 | ✅ 快照含「验证改名CCTV1」 |
| 改组 `tvg:cctv1` → 验证分组 | ✅ 快照含 `group-title="验证分组"` |
| 隐藏 `tvg:hide1` | ✅ 「购物频道」/`hide1` 已从发布内容移除（3 频道 → 发布 2 频道 / 2 组） |
| 置顶 `tvg:pin1` | ✅ 第一条 `#EXTINF` 为 `pin1`，排在新改名频道之前 |
| 原标识保留 | ✅ `tvg-id="cctv1"` 仍在 |

**内核测试**：既有 `refresh_honors_channel_edits_rename_hide_pin`（`src-tauri/tests/source_probe_dedup.rs`）通过，与真机结果一致。

**证据截图**：`docs/verify-editmap-applied-0.6.33.png`——同屏包含「编辑映射 (3)」（三条编辑项）与「最近一次刷新」报告条。

## 5. 验证后还原

1. 关闭 FluxHub 进程；停止本地 HTTP 服务（关闭端口 18765），删除临时目录 `/tmp/fluxhub-verify`。
2. 用 `backups/pre-verify-config.json` 回写 `plugin_config`，恢复原配置。
3. 删除验证产生的 `snapshots/source-last-good.m3u` 与 `source-refresh.pending`（本次未产生 pending 残留）。
4. `explorer.exe` 重启，核对：pid 新进程响应正常，exe 文件版本 **0.6.33**；`boot.log` 本轮启动段无 `[error]`/panic，回灌 EPG 278 频道 / 15951 节目。
5. 复核实库：`allowPrivate=false`、`sources=0`、`discovery=1`、`channelEdits=0`、`refreshOnStart=false`；`epg=15951`；无 pending 标记；`snapshots` 目录为空。
6. 清理过程截图（`docs/_scratch_*.png`），保留正式截图与备份。

## 6. 留下的备份文件（`E:\AI\FluxHub\backups\`）

| 文件 | 说明 |
| --- | --- |
| `pre-verify-config.json` | 本次验证前的源配置纯 JSON 备份（还原用） |
| `fluxhub-db-before-editmap-cleanup-20261218-071418.db` | 删除演示编辑项前的整库备份（9,048,064 字节） |
| `fluxhub-db-before-editmap-cleanup-20261218-071418.source-config.json` | 上述整库备份中导出的源配置（可读） |

> 注：`.db` 旁伴生的 `-shm/-wal` 是 sqlite 以只读 URI 打开 WAL 备份时产生的附属文件，`.db` 本体完整。

## 7. 可复现要点 / 注意事项

- 本地源必须同时提供频道线路文件（`ch*.m3u8`），否则探活失败会导致 `验效 0/3`、不发布。
- 探活结果按 `host:port` 缓存，同 host 复用首次结果（设计行为）；需要区分结果时使用不同端口。
- 编辑项只在「刷新并发布」重放 overlay 时才作用到发布列表；只保存不刷新不会改变当前播放列表。
- 真实操作会覆盖播放列表视图，验证前务必先备份 `fluxhub.db` 与源配置，验证后按上述清单还原并复核数据库字段。
- 本机此轮之后仍为 **0.6.33**、用户级安装，无残留测试数据。
