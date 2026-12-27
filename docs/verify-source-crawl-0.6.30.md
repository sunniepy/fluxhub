# 0.6.30 源管理（直播源爬取）真机验收记录 · 2026-12-17

对已安装的 0.6.30（用户级 `%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe`）做端到端走查，用真实壳侧 `net_transport` + 内核 `source_iptv` 跑通一次完整链路。

## 1. 环境与方法

- **启动方式**：`explorer.exe <exe>`（桌面会话；命令行/工具直接拉起会卡在 WebView2 创建，见 change-note §7 记录）。操作靠 Win32 鼠标/键盘消息注入，截图用 `PIL.ImageGrab`。
- **测试源（本地）**：`python -m http.server 8765 --bind 127.0.0.1` 提供
  - `good.m3u`：3 条频道（`ok1.m3u8` / `ok2.m3u8` 返回 `#EXTM3U`，`bad.m3u8` 返回 HTML）；
  - `missing.m3u`：404（用于全源失败）。
- **SSRF 说明**：内网地址被 `is_public_url` 拒绝，测试期间把 `plugin_config` 里 `allowPrivate` 临时改为 `true`，测完删除该配置行（回到默认 `false`）。
- **真实公网验证**：另用 `https://iptv-org.github.io/iptv/subdivisions/us-wy.m3u`（3 条境外流全部连不上）验证「采集成功但验效全未通过」分支。

## 2. 已通过项

| 步骤 | 现象 / 证据 |
| --- | --- |
| 左导航「源管理」进入 | 视图完整渲染：发现源（8 类输入格式下拉）、已确认源、发现候选、报告卡、`无失效提醒` 胶囊、`已配置 N 源 · 候选 N`（截图 `verify-source-0.6.30-discovered.png`） |
| 添加发现源 | 400ms 防抖自动保存 → `plugin_config` 表 `com.fluxhub.source.iptv` 出现 `discovery[{id,kind:"m3u",url,enabled:true}]` |
| 发现候选 | `source_discover` 走真实 HTTPS 下载 → 候选列表出现、高可信默认勾选；日志 `[source] discover … candidates=1 errors=0` |
| 刷新并发布 | 内联确认条（明确提示将覆盖当前播放列表）→ `source_refresh` → 进度条（采集阶段）→ 报告：`已采集 1/1 源 · 条目 3 · 分组 1 · 验效 3/3 · 已发布`；`boot.log` 有 `[source] refresh start/done … published=true`（截图 `verify-source-0.6.30-published.png`） |
| 发布产物落盘 | 配置 `sources[{id:"src-…",url,kind:"m3u"}]` 写入；快照 `%LOCALAPPDATA%\fluxhub\snapshots\source-last-good.m3u`（317 字节，含 3 个频道）；`health[].last_success_t` 推进 |
| 回滚 | 「回滚」→ 内联确认「将用上次好快照覆盖当前列表」→「确认回滚」→ 提示「已回滚到上次好列表：3 条」 |
| 全源失败 → L2 | `missing.m3u` 404：报告 `已采集 0/1 源 · 失败 1 · 未发布（保留上一版）`；右上红色徽标「全部源失效 · 1 源（点击确认）」+ 左导航红点 `1` + 右下 OSD 浮层「全部源失效 / 已保留上一版列表，请检查源后在源管理页确认」（截图 `verify-source-0.6.30-l2-alert.png`）；`health.notified=2` 落盘；快照保持上一版未动 |
| 防重复提醒 | 再次「重试」：报告刷新，但不弹 OSD 浮层（`notified=2` 生效） |
| 失效确认（ack） | 点击红色徽标 → 徽标回到绿色「无失效提醒」、导航红点消失、提示「已确认失效提醒」；`health.notified` 清零（截图 `verify-source-0.6.30-acked.png`） |
| 采集成功但验效全不过（公网 us-wy） | `已采集 1/1 源 · 条目 0 · 验效 0/3 · 未发布`；正确归类为「无源失败（failed=0）」而非 L2，不弹提醒 |
| 优雅退出 | `WM_CLOSE` 后进程退出，日志写入 `[storage] 关库` |

## 3. 发现的问题与处理

1. **结果提示条恒为绿色**：`SourceManager.svelte` 的提示条只有 `bar ok`，L2 全源失败/未发布时仍显示绿色「刷新完成」，与 master §6.5「L2 强提醒 → 报告条红色」不一致。
2. **未发布且无失败源的文案**：「失败 0 源」对「源采集成功但验效全不过」的场景不准确，且同样是绿色。
3. **报告卡无级别区分**：「最近一次刷新」卡在未发布时与成功时外观相同。

处理（0.6.31）：提示条增加 `ok / warn / err` 三级（发布成功绿、失败源红、无可用线路黄），未发布时报告卡加红色边框/底色；文案按「失败源 / 无可用线路（验效 x/y）」区分。

## 4. 设计内行为备注（非缺陷）

- **host 级探活缓存**：同一 host:port 只探一次（master §5「Host 缓存」），因此本地测试把 `ok1/ok2/bad` 放在同一 `127.0.0.1:8765` 时，`bad` 复用了 `ok1` 的通过结果；同 host 异内容需用不同端口/主机才会分别嗅探。
- **SSRF 拒绝静默**：`m3u/txt` 类发现源若命中内网地址会被过滤，候选为空且不进 `errors`（符合「过滤静默」语义）。

## 5. 测试后清场

- 关闭应用；删除测试写入的 `plugin_config` 行（`com.fluxhub.source.iptv`），恢复 `allowPrivate` 默认值；
- 删除测试产生的 `snapshots\source-last-good.m3u` 与目录；
- 停止本地 HTTP 服务，删除临时目录 `%TEMP%\fh-src-test`；
- `kv` 表、`source` / `source_item` / `favorite` / `history` / `epg` 等表复查无测试残留；
- 保留 4 张截图：`docs\verify-source-0.6.30-{discovered,published,l2-alert,acked}.png`。
