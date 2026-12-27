# FluxHub 更新日志 · 0.6.31（2026-12-17）

主题：**从 0.6.25 的两项修复起步，优化左栏「播放列表」的搜索、排序、渲染与滚动性能；0.6.27 修复带属性的 `#EXTM3U` 头误报；0.6.28–0.6.29 补齐节目单 EPG 的地址下载、本地文件导入与全量清空；0.6.30 新增「直播源爬取」（发现 → 采集 → 验效 → 择优 → 发布 → 提醒/回滚）；0.6.31 按 0.6.30 真机验收结果修正源管理的提示条分级与未发布文案。** 本说明合并记录 0.6.25–0.6.31 的全部变更（后一版包含并取代前一版）。

---

## 1. 概要

| 项 | 变更前 | 变更后 | 引入版本 |
| --- | --- | --- | --- |
| mpv 退出后列表 | 切到内置播放页再退出，播放列表回到空态 | 会话快照恢复列表与工作态（分组 / 搜索 / 排序 / 选中） | 0.6.25 |
| 纵向错误条 | `.banner.col` 内 `.msg` 的 `flex-basis:160px` 变成高度，错误条撑到 ~186px 把「最近导入」挤出视口 | `.banner.col .msg { flex: none }`，恢复自然高度 | 0.6.25 |
| 发布脚本环境 | 管理员窗口 PATH 无 node/npm，前端构建直接失败 | `Initialize-BuildEnv` 自动探测内置 node 并前置 PATH | 0.6.25（工具链） |
| 搜索（5000 条 / 8 组） | 每次按键重建每条 `title+group+url` 并 `toLowerCase()` | 小写搜索串按条目 `WeakMap` 缓存，只算一次 | 0.6.26 |
| 视图构建 | 过滤、组内过滤、分组统计各扫一遍全量（有搜索词时 3 遍） | 单遍聚合：跨组命中 + 分组计数 + 当前组结果共用一次扫描 | 0.6.26 |
| 排序 | 每次 `localeCompare(locale)` 新建比较器；已有序也走 `n log n` | 共用缓存的 `Intl.Collator('zh-Hans-CN')`；先 O(n) 判有序，已有序直接返回 | 0.6.26 |
| 高亮 | 每行、每字段单独编译正则 | 每次查询只编译一次 `createHighlighter(terms)`，全屏复用 | 0.6.26 |
| 列表数据 | `$state` 深层代理 5000 条只读载荷 | `$state.raw`，不做深层代理 / 逐字段依赖登记 | 0.6.26 |
| 滚动 | 任意像素滚动都更新 `scrollTop` 触发窗口重算 | 仅当首个可见行号变化时才更新 | 0.6.26 |
| 缺 logo 行 | 图片加载失败留空白方块 | 回退显示首字（`itemInitial`） | 0.6.26 |
| 超大文件导入 | 先整份读成 base64 再判断 | 读取前按 16 MiB 上限直接拒绝 | 0.6.26 |
| 空态「最近导入」 | 单行长路径整体省略 | 两行：文件名加粗主行 + 所在目录等宽次行 | 0.6.26 |
| `#EXTM3U` 头判断 | 整行相等比较，带 `x-tvg-url` / `url-tvg` 属性的合法头被误报「缺少 #EXTM3U 头」 | 只比较起始 token 且其后为行尾 / 空白，带属性头不再误报 | 0.6.27 |
| EPG 导入入口 | 只能粘贴 XMLTV 文本，8.5 MB 的 51zmt 节目单无法手工导入 | 新增「从地址导入」（WinHTTP 下载 gzip、自动跟随重定向）与「选择文件」（.xml / .xml.gz） | 0.6.28 |
| EPG 载荷解码 | 仅 UTF-8 文本 | 按魔数识别 gzip 并解压，UTF-8 失败回退 GB18030，原始 32 MiB / 解压 64 MiB 上限 | 0.6.28 |
| EPG 删除 | 只能再导一份覆盖，无法清空到空态 | 标题栏「清空节目单」+ 二次确认 → `epg_clear` 清库表与内存投影 | 0.6.28 |
| 直播源聚合 | 只能手工导入一份 m3u；多源重复频道、失效线路无法自动择优 | 内核 `source_iptv`：8 类发现源 → 采集 → 探活验效 → 按频道去重择优（v4/v6 配额）→ 叠加人工编辑 → 发布为单列表；失败保留上一版可回滚 | 0.6.30 |
| 源管理页 | 无 | 新左导航「源管理」：发现源增删启停、候选勾选（高可信默认选中）、内联确认刷新、进度条、报告条（失败源展开/重试/回滚）、失效徽标一键确认 | 0.6.30 |
| 失效提醒 | 无 | 后端判 L1（部分失败且有独有频道）/ L2（全失败）→ `source:alert` 一次事件（`notified` 防重复）+ 配置 `health[].notified` 落盘徽标；确认走 `source_alert_ack` | 0.6.30 |
| 启动刷新 | 无 | 默认关的 `refreshOnStart` + TTL 12h + 5 条短路判定（只认 `last_success_t`） | 0.6.30 |
| 壳侧联网 | `epg_fetch` 自带一套 WinHTTP | 抽出 `net_transport` 双入口：EPG 字节入口（保留原 5 处行为/超时/重定向策略）与文本入口（手动逐跳重定向 + SSRF 门禁 + gzip 解压），供 `source_discover` / `source_refresh` 注入 `SourceTransport` | 0.6.30 |
| 源管理结果提示条 | 无论结果都是绿色 `bar ok`，L2 全源失败 / 未发布时仍像成功 | 按结果分三级：发布成功绿（`ok`）、失败源红（`err`）、无可用线路黄（`warn`）；未发布时「最近一次刷新」卡加红边/红底，落实 master §6.5「L2 报告条红色」 | 0.6.31 |
| 未发布文案 | 源都采集成功但验效全不过时显示「失败 0 源」 | 区分「未发布（保留上一版列表；失败 N 源）」与「无可用线路（验效 x/y），未发布（保留上一版）」 | 0.6.31 |

### 实测基准（0.6.26 · 5000 条、8 分组）

| 场景 | 优化前 | 优化后 |
| --- | --- | --- |
| 搜索 `cctv 新闻` + 名称排序 | 8.90 ms/次 | **3.50 ms/次**（≈2.5×） |
| 选中分组 + 搜索 + 分组排序 | 4.75 ms/次 | **0.99 ms/次**（≈4.8×） |
| 无搜索 + 原始顺序 | 0.53 ms/次 | **0.41 ms/次** |

---

## 2. 0.6.25 修复

### 2.1 mpv 播放退出后播放列表消失

- **根因**：`App.svelte` 的内置播放页用 `{#if player}` 整屏替换 shell，`PlaylistImport` 随之卸载，列表存在组件内 `$state` 里一起销毁；mpv 退出（`player:closed`）后重新挂载即回空态。
- **修复**：`src/lib/stores/playlistSession.ts` 新增模块级 `playlistSession` store 与 `rememberPlaylist` / `clearPlaylistSession`，保存导入结果 + 路径 + 分组 / 搜索 / 排序 / 选中项 / 取消选中标记。
- **组件**：`PlaylistImport.svelte` 挂载时 `get(playlistSession)` 恢复各 `$state` 初值，`$effect` 持续回写快照；清空 / 换源 / 导入失败时写 `null`，不留脏会话。
- **测试**：`scripts/playlist-probe.mjs` 新增 6 条快照用例（当轮 84 PASS）；`host_contract_gate::playlist_workbench_splits_model_session_and_view` 追加对 `playlistSession`、`clearPlaylistSession`、`get(playlistSession)`、`rememberPlaylist(` 的源码门禁断言。

### 2.2 纵向错误条撑高

- `PlaylistImport.svelte` 的 `.banner .msg { flex: 1 1 160px }` 在 `.banner.col`（纵向布局）里把 160px 的 flex-basis 变成了高度，解析失败 / 解析器停用错误条被撑到约 186px，把「最近导入」挤出视口。
- 补 `.banner.col .msg { flex: none; }`，恢复内容自然高度。

### 2.3 发布脚本 node 探测

- `windows-shell/release.ps1` 的 `Initialize-BuildEnv`：环境变量里找不到 `npm.cmd` 时，依次探测 `%USERPROFILE%\.workbuddy\binaries\node\versions\current`、`versions\*`（取最新）、`Program Files\nodejs`，找到后前置进 `PATH` 并打印 `node: <目录>`。解决了管理员窗口 PATH 精简导致 `[1/5] 前端构建` 失败的问题。

---

## 3. 0.6.26 模型层 `src/lib/stores/playlistModel.ts`

- **搜索串缓存**：`haystack(item)` 把 `${title} ${group} ${url}` 的小写串存入模块级 `WeakMap`，条目不变就永不重算；`matchesTerms` 改读缓存。
- **单遍视图构建**：`buildPlaylistView` 一次遍历同时得到「跨组命中集合、各组命中计数、当前分组结果」；抽出内部 `assembleGroupHits` 与 `groupHits` 共用，保留原有语义——无搜索词沿用后端组序不重排、有搜索词按命中数稳定降序、0 命中组保留位置并清零、后端遗漏的组补在末尾。
- **排序优化**：模块级 `nameCollator`（`Intl.Collator('zh-Hans-CN')`）只建一次；`sortItems` 先 `isOrdered` 做 O(n) 检查，已有序直接返回，乱序才排序。三种排序仍以 `item.index` 为最终稳定次序，结果与旧实现一致。
- **高亮预编译**：新增 `Highlighter` 类型与 `createHighlighter(terms)`，对同一组搜索词只建一次正则与词集合；旧 `highlightParts(text, terms)` 保留并委托给它，调用方兼容。
- **路径拆分**：新增 `splitPath(path)` → `{ dir, name }`，供空态「最近导入」两行展示；`baseName` 等既有导出不变。

## 4. 0.6.26 组件层 `src/lib/components/PlaylistImport.svelte`

- **`data` 改 `$state.raw`**：导入后整份替换的只读载荷不再做深层响应式代理，也避免筛选时登记每个字段的依赖；其他会变的 UI 状态保持普通 `$state`。
- **复用高亮器**：`const highlight = $derived(createHighlighter(terms))`，行标题、行地址、详情条标题 / 地址全部改用 `highlight(...)`，不再在内联参数里重复传 `terms` 调 `highlightParts`。
- **按首行号更新滚动**：`onRowsScroll` 先比较 `Math.floor(next / step)` 与当前值，行内像素滚动不再触发 `visibleWindow` 重算。
- **缺 logo 回退**：新增 `logoFailed` 记录（导入 / 清空 / 切换时重置）；`<img onerror>` 置位后该行改渲染 `itemInitial(item)`，不再留空白方块。
- **导入前大小拦截**：新增 `MAX_IMPORT_BYTES = 16 * 1024 * 1024`（与 `shell/playlist.rs` 的 `MAX_BYTES` 同值）；拖拽 / 选文件路径在读 base64 之前就按文件大小拒绝，并给出 `文件 x MiB，超过上限 16 MiB` 内联错误。
- **空态展示**：「最近导入」每条改为两行结构（`.rname` 文件名 + `.rdir` 目录），长路径优先保住文件名可读性；空态主文案由「导入一个订阅或选择本地文件」改为「导入本地播放列表或选择文件」，与实际仅支持本地文件一致。

## 5. 测试 `scripts/playlist-probe.mjs`

- 0.6.26 新增 `createHighlighter`（预编译、最长优先、大小写不敏感、空词 / 特殊字符）、`splitPath`（Windows / POSIX / 仅文件名 / 末尾斜杠 / 空串 / 盘符根）、`buildPlaylistView` 与旧三函数组合的等价性及边界用例等共 20 条。
- 结果：`npm run probe:playlist` **104 PASS / 0 FAIL**（0.6.25 的 84 条 + 新增 20 条）。

## 5.1 0.6.27 解析修复 `src-tauri/src/shell/playlist.rs`

- **现象**：导入 `中国直播源_合并版.m3u` 时提示「文件缺少 #EXTM3U 头，已按逐行地址尽力解析」，但文件首行实际是 `#EXTM3U x-tvg-url="…" url-tvg="…"`（UTF-8 无 BOM）。
- **根因**：缺头判断用整行相等 `eq_ignore_ascii_case("#EXTM3U")`，带属性的标准头行匹配不上。
- **修复**：新增 `has_extm3u_header()`，取前 5 行忽略前导空白匹配起始 `#EXTM3U` token（大小写不敏感），要求其后是行尾或空白；`#EXTM3U8` / `#EXTM3UX` 之类前缀相同但非该 token 的文本不算有效头。`from_bytes` 改用它判断，缺头警告仅在确实没有合法头行时给出。
- **测试**：新增 `extm3u_header_with_attributes_is_not_reported_missing`（带属性不告警、大小写与前导空白容忍、前缀近似串不算头）。`cargo test --offline --no-default-features --lib shell::playlist` → **10 passed**。

### 5.2 0.6.28 节目单 EPG 导入增强

- **内核 `src-tauri/src/shell/host_api.rs`**：`epg_import` 入口扩展为 `xml` / `path` / `base64 + fileName`；新增 `epg_import_bytes`，按 gzip 魔数解压（flate2），UTF-8 解码失败回退 GB18030，原始载荷 32 MiB / 解压后 64 MiB 上限；三条入口共用同一导入逻辑，语义仍为全量替换并落持久库。
- **Windows 壳 `windows-shell/src/epg_fetch.rs`（新建）**：`epg_fetch` 用 WinHTTP 下载（走系统代理、跟随 301/302、超时 6/10/10/20 秒、上限 32 MiB），把字节交给 `epg_import_bytes`；`windows-shell/src/main.rs` 注册模块并路由命令，`Cargo.toml` 启用 `Win32_Networking_WinHttp`，未引入 reqwest。
- **前端 `src/lib/stores/epgStore.ts` / `src/lib/components/EpgGrid.svelte`**：新增 `importEpgFromUrl` / `importEpgFileBase64`；导入面板增加地址输入 +「从地址导入」+「选择文件…」，保留粘贴入口，导入中禁用按钮；浏览器预览环境的 bridge mock 对 `epg_fetch` 直接报错，不伪造成功。
- **清空能力**：`epg_clear` 进共享命令表（三壳同一条），内核 `Storage::clear_epg()` 单事务 `DELETE FROM epg` 并返回删除行数，随后把 `epg_lock` 内存投影置 `None`，避免「库清了界面还在」；重复清空返回 0 且幂等。`EpgGrid.svelte` 标题栏加「清空节目单」，第一次点击只展开确认条（显示将删除的频道 / 节目数），第二次点「确认清空」才执行。`epgStore.clearEpg()` 直接置空 store，不再多走一次查询。
- **验证**：windows-shell `cargo test --offline` 12 passed；真实网络 ignored 测试从 `http://epg.51zmt.top:8000/e1.xml.gz` 跳转下载、解压、解析并入库通过（约 1.58 秒）；内核 EPG 单测（`--lib epg`）19 passed（含 base64 / path / GBK 回退 / BOM / 截断 gzip、`clear_epg`、`epg_clear` 清空后频道与节目皆空）；`host_contract_gate` 22 passed（新增清空命令与二次确认门禁）；`npm run check` 通过；`npm run probe:win` 20 PASS。

### 5.3 0.6.30 直播源爬取（按 master/前端稿实现）

**内核 `src-tauri/src/plugins/source_iptv.rs`（新建）**：
- 配置 `SourceConfig`（schema v2，32 KiB 上限，缺字段按默认补并标记 migrated）：`discovery[]` / `sources[]` / `dismissed[]` / `blockHosts[]` / `aliases` / `aliasRegex` / `channelEdits[]` / `health[]` / `normalize` / `probe` / `epgAlign` / `refreshOnStart` + TTL / `limits`。
- 纯函数：`normalize_url` 九条规则（含整条 URL 百分号大写、字节安全不改坏 UTF-8）、`canon_title` / `channel_key`（`tvg:` 优先，`m3u-` 前缀回落 `name:`）、`sniff_content`（前 512 字符：M3u/Xmltv/HtmlError/Placeholder/Unknown）、`latency_tier` 三档、`host_key`（host + 非默认端口）、`is_public_url`（SSRF：只留 http/https、拒 userinfo/localhost/私网/回环/链路本地/CGNAT/内网 IPv6）、`parse_txt_list`（`分组,#genre#` 与 `名称,URL`）、`apply_alias`（正则 → 精确表）、`extract_epg_hints`、`fxhash`（FNV-1a）。
- `discover`：m3u/m3u_gz/txt 直入（high 默认勾选）、`subscribe_json` 展开 `liveSources`、`tvbox` 跳过 Spider、失败记 `errors` 不中断；候选过 `dismissed`（前端二次确认才写）、`blockHosts`、SSRF 与 `maxPerDiscover` 上限。
- `probe_one`：`Range: bytes=0-0`，接受 200/206，嗅探错误页/占位词拒绝（`E_SOURCE_PARSE`），非 2xx 记 `E_SOURCE_NETWORK`；刷新期按 host 缓存探活结果。
- `refresh`：采集 → 验效（per-channel 配额）→ 择优合并（通过 → tier → latency → priority，v4/v6 保留配额）→ 叠加 `channelEdits`（改名/隐藏/分组/置顶）→ 发布 M3U 并交 `playlist::from_bytes` 出列表；全失败不发布（保留上一版）；健康记录更新 `h/s/n/t/last_success_t/notified`，连续失败进冻结（TTL 内跳过网络），L2 全失败 / L1 部分失败且存在独有频道才发 `Alert`，`notified != 0` 不重发。
- 事件：`SourceEvent` 新增 `Progress{stage,done,total}`（`source:progress`）与 `Alert{level,sourceIds}`（`source:alert`），载荷扁平。

**内核命令层 `src-tauri/src/shell/host_api.rs`**：`HostReply` 新增可选 `code`（`err_code`，兼容旧 `{ok,result,error}`）；新增 7 条共享命令进 `SHARED_COMMANDS`：`source_config_get` / `source_config_set`（校验后只写不拉取）/ `source_candidate_dismiss` / `source_rollback`（读好快照 → `playlist::from_bytes`）/ `source_refresh_pause` / `source_refresh_resume` / `source_alert_ack`（清 `health[].notified` 并按需落盘）；配置读、原子快照写（tmp+rename，`%LOCALAPPDATA%\fluxhub\snapshots\source-last-good.m3u`）与暂停标志都收在内核。

**Windows 壳 `windows-shell/src/net_transport.rs`（新建）**：双入口。`download_bytes` 为 EPG 字节入口（保留原 `epg_fetch` 5 处行为、重定向策略与 6/10/10/20 秒超时），`WinHttpTransport` 为文本入口（`REDIRECT_POLICY_NEVER` + 手动逐跳、每跳 SSRF 校验、gzip `1f 8b` 在此解压、`from_utf8_lossy`）；`source_discover` / `source_refresh` 在壳侧路由并注入 transport（后者刷新完存配置 + 写好快照 + 事件回传）；`epg_fetch.rs` 改为调用 `download_bytes`，原有测试保留。

**前端**：`sourceModel.ts`（类型、`trustLabel`、`formatReport`、`badgeFromConfig`、`alertText/alertDetail`、`validateConfigDraft`、8 类 `DISCOVERY_KINDS`）；`sourceStore.ts`（五份 writable：config / candidates / selected / report / runtime，400ms 防抖推送且不抢未推送修改，成功发布后 `rememberPlaylist` 复用播放列表工作台，进度 rAF 合并 + 阶段/5% 去重，`source:alert` 只回源不写 notified）；`SourceManager.svelte`（源管理页）；`App.svelte` 加「源管理」导航项（带 `notified` 派生徽标）、`source:progress` / `source:alert` 分支（浮层走 `showOsd`，徽标由回源配置派生）；`bridge/index.ts` 对 8 条命令做三态 mock（配置读写/发现/确认假数据，`source_refresh` 明确报错，`source_rollback` 返回空列表并提示无快照）。

**测试 `src-tauri/tests/source_probe_dedup.rs`（新建，27 条）**：URL 归一/频道键/嗅探/分档/host 键/SSRF、TXT 与别名、`discover` 过滤与去重及上限、`probe_one` 200/206/错误页/4xx、`refresh` 多源去重择优与 host 级探活缓存、v4/v6 配额、发布与不发布、L2/L1/L0 与 `notified` 防重复、冻结跳过、进度阶段顺序、选中 URL 写源、`channelEdits` 改名/隐藏、`should_refresh_on_start` 五条规则、`clear_notified`/`dismiss_url`、配置校验/上限/往返/v1 迁移、事件 topic 与载荷、7+2 命令的分层归属。期间修掉三处实现缺陷：`clear_notified` 的恒真匹配条件会把全部 `notified` 清空、`parse_txt_list` 未识别 `分组,#genre#` 行、`normalize_url` 的百分号大写未覆盖路径。

### 5.4 0.6.31 真机验收发现的问题与修复

在已安装的 0.6.30 上用本地 M3U 源（`127.0.0.1:8765`，临时 `allowPrivate=true`，测完清场）走通整条链路，验收记录见 `docs/verify-source-crawl-0.6.30.md`。验证通过项：源管理渲染、发现源 400ms 防抖落库、发现候选、内联确认刷新、发布成功写快照（`snapshots/source-last-good.m3u`）与 `sources`/`health`、回滚、全源失败 L2（红徽标 + 导航红点 + OSD 浮层 + `notified=2` + 保留上一版）、重复刷新不重弹、点击徽标确认清零、优雅退出。同时暴露三处界面问题并在 0.6.31 修复：

- **结果提示条恒绿**：`SourceManager.svelte` 提示条只有 `bar ok`。新增 `noticeKind: 'ok' | 'warn' | 'err'` 与 `say(text, kind)` / `clearNotice()`，提示条按级别渲染 `bar {kind}`；CSS 补 `.bar.warn`（`--warning`）。
- **未发布文案**：`doRefresh` 按结果分支——已发布「发布 N 条线路 / M 组」；`failed > 0`「未发布（保留上一版列表；失败 N 源）」红；否则「无可用线路（验效 x/y），未发布（保留上一版）」黄。
- **报告卡无级别**：`$sourceReport.published === false` 时给 `.report` 加 `.bad`（红边 + 淡红底）。

## 6. 验证与产物

| 检查 | 结果 |
| --- | --- |
| `npm run probe:playlist` | 104 PASS / 0 FAIL |
| `npm run check`（`tsc --noEmit` + vite build） | 通过；前端产物 489.76 kB（gzip 152.95 kB） |
| `cargo test --offline --no-default-features --test host_contract_gate playlist` | 3 passed |
| `npx tauri build --no-bundle` 实机检查 | 空态「最近导入」两行、导入 624 条列表、缺 logo 行回退首字均正常 |
| `cargo test --offline --no-default-features --lib shell::playlist` | 10 passed（含带属性头行回归） |
| windows-shell / 内核 EPG / 契约门禁 / 真实网络 / `probe:win` | 12 passed / 19 passed / 22 passed / 通过 / 20 PASS |
| 0.6.28 MSI 构建（`release.ps1 -Bump none -SkipInstall`） | 成功，`FluxHub_0.6.28_x64_en-US.msi`（55.79 MiB，sha256 `238c4302edd05d61…`），同版本重建覆盖 |
| 0.6.29 发布 MSI 构建（`release.ps1 -Bump patch -SkipInstall`） | 成功，`FluxHub_0.6.29_x64_en-US.msi`（55.78 MiB，sha256 `c473014aaae1c4d7…`），旧 0.6.28 MSI 已清理 |
| 0.6.30 内核单测（GNU 工具链 + mingw PATH） | `cargo test --offline --no-default-features --lib` → **305 passed** |
| 0.6.30 契约门禁 | `--test host_contract_gate` → **22 passed** |
| 0.6.30 源爬取测试 | `--test source_probe_dedup` → **27 passed / 0 failed** |
| 0.6.30 Windows 壳测试 | `cargo test --offline` → **14 passed / 1 ignored**（真实外网 EPG，既有忽略项） |
| 0.6.30 前端与契约探针 | `npm run check` 通过（519.49 kB / gzip 162.24 kB）；`npm run probe:win` **20 PASS** |
| 0.6.30 发布 MSI 构建（`release.ps1 -Bump patch -SkipInstall`） | 成功，`FluxHub_0.6.30_x64_en-US.msi`（55.96 MiB，耗时 2.01 分钟），旧 0.6.29 MSI 已清理 |
| 0.6.31 前端与检查 | `npm run check` 通过（519.99 kB / gzip 162.40 kB） |
| 0.6.31 发布 MSI 构建（`release.ps1 -Bump patch -SkipInstall`） | 成功，`FluxHub_0.6.31_x64_en-US.msi`（55.96 MiB，sha256 `4e6385e88cea477a…`），旧 0.6.30 MSI 已清理，耗时 2 分 25 秒 |
| 0.6.31 安装与真机验证 | 用户级覆盖安装 0.6.31（staged/installed exe sha256 `B2A361F954284AAC…` 与 MSI 载荷一致，HKCU 0.6.31）；真机复测全源失败：结果条红「未发布（保留上一版列表；失败 1 源）」、报告卡红边、红徽标 + 导航红点 + OSD 浮层（`docs/verify-source-0.6.31-l2-alert.png`，左下 `v0.6.31`）；`WM_CLOSE` 后写入 `[storage] 关库` |

**版本落点（7 处）**：`package.json`、`package-lock.json`、`Cargo.toml`、`src-tauri/Cargo.toml`、`windows-shell/Cargo.toml`、`windows-shell/tauri.conf.json`、`src/lib/stores/marketModel.ts` 均已是 0.6.31。

**受影响源码**：`src/lib/stores/playlistSession.ts`、`src/lib/stores/playlistModel.ts`、`src/lib/stores/epgStore.ts`、`src/lib/components/PlaylistImport.svelte`、`src/lib/components/EpgGrid.svelte`、`src/lib/bridge/index.ts`、`src-tauri/src/shell/playlist.rs`、`src-tauri/src/shell/host_api.rs`、`src-tauri/tests/host_contract_gate.rs`、`windows-shell/src/epg_fetch.rs`、`windows-shell/src/main.rs`、`windows-shell/Cargo.toml`、`scripts/playlist-probe.mjs`、`windows-shell/release.ps1`；0.6.30 新增/改动：`src-tauri/src/plugins/source_iptv.rs`（新）、`src-tauri/src/plugins/mod.rs`、`src-tauri/src/seam/source.rs`、`src-tauri/src/shell/host_api.rs`、`src-tauri/Cargo.toml`、`src-tauri/tests/source_probe_dedup.rs`（新）、`windows-shell/src/net_transport.rs`（新）、`windows-shell/src/epg_fetch.rs`、`windows-shell/src/main.rs`、`windows-shell/Cargo.toml`、`src/lib/stores/sourceModel.ts`（新）、`src/lib/stores/sourceStore.ts`（新）、`src/lib/stores/remote.ts`、`src/lib/components/SourceManager.svelte`（新）、`src/App.svelte`、`src/lib/bridge/index.ts`；0.6.31 仅改 `src/lib/components/SourceManager.svelte`（结果条分级 + 未发布文案 + 报告卡红边/红底）与本文档、`docs/verify-source-crawl-0.6.30.md`（新）。

## 7. 发布状态与遗留

- **已发布并覆盖安装（0.6.31，当前）**：经 `windows-shell/user-install.ps1 -Msi …FluxHub_0.6.31_x64_en-US.msi` 用户级覆盖安装到 `C:\Users\Guoguo\AppData\Local\Programs\FluxHub`（0.6.30 被覆盖），HKCU 卸载项 0.6.31；staged/installed exe 与 MSI 载荷 sha256 一致（`B2A361F954284AAC…`），桌面/开始菜单快捷方式指向新 exe，用户数据保留。
- **0.6.31 启动与真机验证**：经 `explorer.exe <exe>` 启动 pid=13996，界面正常渲染、左下 `v0.6.31`；复测全源失败场景，结果条红色「刷新完成：未发布（保留上一版列表；失败 1 源）」、报告卡红边 + 淡红底、红徽标 + 导航红点 + OSD 浮层，与 0.6.30 的行为对照一致（新增截图 `docs/verify-source-0.6.31-l2-alert.png`）；`WM_CLOSE` 后写入 `[storage] 关库`。测试用配置行、快照、本地 HTTP 服务与临时目录均已清理，`kv` 与各业务表复查无残留。
- **0.6.30 真机验收（历史记录）**：本地 M3U 源全链路（发现 → 发布 → 快照 → 回滚 → L2 提醒 → ack → 退出）通过，详见 `docs/verify-source-crawl-0.6.30.md`。
- **已发布并覆盖安装（0.6.30，被 0.6.31 取代）**：经 `windows-shell/user-install.ps1 -Msi …FluxHub_0.6.30_x64_en-US.msi` 用户级覆盖安装到 `C:\Users\Guoguo\AppData\Local\Programs\FluxHub`，HKCU 卸载项为 0.6.30；安装 exe 与 MSI 载荷 sha256 一致（`C346F68F9FDC0F26…`），桌面/开始菜单快捷方式指向新 exe，无需管理员权限，用户数据（fluxhub.db / WebView2 配置）保留。
- **启动验证（0.6.30）**：经桌面进程（`explorer.exe <exe>`）启动 pid=23456，`boot.log` 依次出现持久库、`[remote-keys] 媒体键钩子已安装`，主界面正常渲染（非白屏，左导航新增「源管理」，左下角版本 `v0.6.30`，截图 `docs/smoke-0.6.30.png`）；发 `WM_CLOSE` 后进程退出并写入 `[storage] 关库`，无 error/panic。
- **启动验证的已知环境限制**：从 WorkBuddy 命令工具直接拉起 exe（无论 debug 或 release、无论是否替换为极简 HTML）时，WebView2 在创建阶段报 `0x8007139F`（渲染进程无法在该会话内拉起），这不是本次代码路径问题——同一对 `tauri/wry/tao` 依赖与 0.6.29 一致，改用 explorer 桌面会话启动即完全正常。自动化冒烟务必用 explorer 方式启动；另测试期间 WorkBuddy 窗口可能抢占前台，脚本需先激活/置顶目标窗口再点击。
- **未安装机器级**：当前仅用户级 0.6.31，机器上无 HKLM 机器级 FluxHub。`release-report.json` 仍是早期机器级发布报告，不代表当前安装状态。
- **功能范围**：播放列表仍是单列表 + 最近导入 5 条；EPG 支持地址 / 文件 / 粘贴三种导入；0.6.30 新增源管理（直播源爬取）视图，启动刷新默认关、后台定时未做（按设计稿边界）。`source_discover` / `source_refresh` 联网命令由 Windows 壳注入 `net_transport` 实现，Linux/Qt 壳尚未接（共享表里只有 7 条零网络命令）。
