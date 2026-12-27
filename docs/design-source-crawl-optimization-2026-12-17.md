# FluxHub 网络直播源爬取优化设计 · 2026-12-17

> 状态：**设计稿，未编码、未构建、未安装**。本轮只写文档，不改任何代码。
>
> 聚焦：**爬取网络上的各种直播源**——从"给几个 URL 拉 M3U"升级为"发现 → 采集 → 验效 → 择优 → 发布"的完整爬取链路。
>
> 配套文档：`docs/design-source-plugin-2026-12-17.md`（插件形态与内置 builtin 的论证）。本文在其基础上优化爬取部分，不推翻其硬约束结论。

---

## 0. 本文定位与现状缺口

### 0.1 与现有设计稿的关系

| 文档 | 解决什么 | 状态 |
| --- | --- | --- |
| `design-source-plugin-2026-12-17.md` | 插件做成 builtin `source_provider`、3 条命令、配置放 `plugin_config`、Windows 不能侧载执行代码 | 设计稿，未编码 |
| **本文** | 爬取层怎么设计才接近成熟软件：多形态源发现、验效择优、失效回归、可观测、合规边界 | 设计稿，未编码 |

本文沿用前稿的硬约束（§4），只把"爬取"这一段做深。

### 0.2 现状的三个缺口

1. **网络出口没有真实实现**。`seam/source.rs` 定义 `SourceTransport::fetch`，但全仓库只有测试桩（`s4_tvbox.rs::BoxBridge` 是 JS 脚本桥接桩、`s7_asr.rs::FakeTransport` 与 `seam/download.rs::NoopTransport` 是单测/空实现桩），Windows 壳没有"真正联网"的实现。真正能下载网络资源的是 `windows-shell/src/epg_fetch.rs`（WinHTTP，带重定向、`WinHttpSetTimeouts(6000,10000,10000,20000)`、`MAX_DOWNLOAD = 32 MiB`）。
2. **只认 M3U 文本，不认识"网络上的各种源"**。当前 `m3u_import` 只吃 `path` / `base64`（磁盘文件 / 拖拽），`epg_fetch` 只吃一个固定 XMLTV URL。订阅 JSON、GitHub 仓库、TVBox 配置、聚合页链接、`x-tvg-url`、`epg.xml.gz` 这些"网络源形态"一个都不认识。
3. **没有验效和择优**。拉到什么就用什么，失效线路、无信号占位源、重复频道都原样进入播放列表。成熟软件的核心竞争力恰恰在"采集后筛选"这一段。

---

## 1. 成熟软件调研：设计标杆

调研对象覆盖三类角色——**播放器**（TiviMate / Perfect Player）、**编辑器/聚合平台**（m3u4u / IPTV Editor / M3U Editor）、**开源数据管道**（iptv-org/iptv / Guovin/iptv-api / live-source-manager），另有**浏览器嗅探**（猫抓）与**自托管聚合**（LibreTV / LunaTV）补充。

### 1.1 能力对照表

| 能力 | iptv-org/iptv | M3U Editor (M3U Suite) | Guovin/iptv-api | live-source-manager | LibreTV / LunaTV | TiviMate / Perfect Player |
| --- | --- | --- | --- | --- | --- | --- |
| 角色 | 公共频道数据库 + 发布管道 | 云端/自托管编辑器 | 自动更新引擎 | 直播源管理工具 | 空壳聚合站（用户自配源） | 终端播放器 |
| 源形态 | `streams/*.m3u` 单一真相源 | M3U URL / 本地 / Xtream | 本地源 + 订阅源（UA、自动停用失效） | 在线 URL / GitHub raw·api·proxy·mirror / 本地目录 | 订阅 JSON（LibreTV-SourceList v2）/ TVBox 配置 | M3U / Xtream / Stalker |
| 发现机制 | 社区 PR/Issue → `approved` 标签 → 每日 `update.yml` | 手动添加 + 同步计划 | 订阅源 + 频道模板 | 多源采集器 + 规则分类（种子 SQL + Web 可编辑） | 订阅地址一键导入、按 url 去重、24h 静默刷新 | 用户手填 URL |
| 规范化 | 频道 ID/元数据来自独立 `database`，URL 唯一性校验 | Find & Replace、Auto Sort、分组权重 | 2769 频道 / 7254 别名（含 48 条正则）自动归一 | 频道名映射 + 负向关键词过滤 | 按 url 去重、手动删过的源不再自动加回 | 显示层改名/隐藏/收藏 |
| 验效/测速 | `playlist:test` + StreamTester + mediainfo.js，结构化 `status/width/height/bitrate` | Stream Probing（可开关，警告会触发限流） | 延迟/速率/分辨率/帧率，广告占位源识别 | ffprobe/aiohttp 双引擎、并发测速、冻结退避、Host 级共享 | 换源测速保留进度、直连失败走代理重试 | 无服务端验效，靠缓冲/解码调参 |
| 择优/回退 | 失效流下次 update 移除 | Auto-Merge：master + failover 链、优先级评分、smart failover、按 HTTP 码熔断 playlist | 速率/分辨率/黑白名单/归属地运营商过滤、白名单强制保留 | 候选池择优 + 白名单保留 | 多源搜一遍合并成一张卡 | 备用播放列表手动切换 |
| 状态/回归 | Actions 日志 + `PLAYLISTS.md` + API 状态字段 | Jobs Monitor（队列统计/批次进度/失败堆栈/手动重试）、坏下载保留上次好数据 | 冻结过滤/解冻回归、未匹配频道分类、日志四分类 | 失效自动停用、定时 cron 发布 | 加源后探活显示频道数 | 无信号频道暂排除、恢复后回归 |
| EPG | `guides.json` 关联 channel↔site | 多级匹配 + 置信度复核 + Overwrite/Recurring | `open_subscribe_epg` 从 `url-tvg/x-tvg-url` 自动提取 | 预置 7 源 + 订阅提取，生成 `epg.xml.gz` | XMLTV 显示"现在/接下来" | tvg-id↔XMLTV，多 EPG 谁匹配用谁 |

### 1.2 各家的关键设计（可直接借鉴的细节）

**iptv-org/iptv —— 发布管道与门禁**
- `streams/*.m3u` 是唯一真相源，所有产物由脚本生成，人只改源、不改产物。
- 三层 CI：`check.yml` 跑 `playlist:validate` + `playlist:lint` 守 PR 门禁；`format.yml` 规范化；`update.yml` 每日 00:00 UTC 生成播放列表 + API + README 并部署。
- 校验硬规则：每个流必须引用数据库中存在的 channel ID、URL 唯一且合法、DMCA/NSFW 频道拉黑。
- **软删除**：删除先标记 `removed=true`，保存阶段才过滤，保留可追溯性。→ 用于 FluxHub 的"失效源标记而非直接删"。

**M3U Editor / M3U Suite —— 声明式流水线与可观测（细节最丰富）**
- 每份 playlist 有独立同步计划、失败退避（1→2→3 分钟至最大次数）、`Reset status` 解卡并停掉正在跑的同步。
- Processing 流水线可声明式重放：`Preprocess（正则分组过滤）→ URL Find & Replace → Stream Probing → Auto-Enable → Auto-Merge → Find & Replace → Auto Sort → Output`。**配置一次，每次同步自动重放**——这是"爬取规则即配置"的范本。
- Auto-Merge：按 stream ID（或规范化名称/别名组）匹配跨源重复频道，一个作 master，其余按序 failover；优先级评分为 playlist 优先级 → 分组权重 → 回看支持 → 分辨率 → 编码 → 关键词。**明确警告：按分辨率选主会打开每个流，可能触发限流，因此是可选开关**。
- Smart failover + fail conditions：HTTP 403/404/502/503 把整条 playlist 临时移出轮换（默认 5 分钟）后自动恢复；连接数已满的源跳过。
- Jobs Monitor：队列统计（pending/processing/completed/failed）、批次进度百分比、单任务时长/进度/日志/失败堆栈、手动重试。
- EPG 映射多级回退：① `tvg-id` 大小写不敏感精确匹配 → ② `tvg-id`+title 的 Levenshtein → ③ Cosine 相似度 → ④ `Preferred Locale` 加权；匹配前清洗 `US:`/`[UK]` 前缀与 HD/FHD/4K 标记；数字冲突硬校验（`TSN+ 42` 不配 `TSN+ 12`）；未达标者进 Review Candidates 带置信度待人工复核；`Overwrite` 默认关、`Recurring` 给新频道补映射；**坏下载（返回 HTML 错误页/半截文件）不覆盖旧 EPG，保留上次好数据**。

**Guovin/iptv-api —— 别名、验效、冻结回归**
- 内置 2769 频道 / 7254 别名（含 48 条正则）做名称归一，提升跨源匹配准确率。
- 多源聚合：本地源 + 订阅源，支持自定义 UA，识别无效地址并自动停用。
- 测速验效拿延迟、速率、分辨率、帧率，过滤无效接口；广告过滤识别无信号/循环占位源。
- 结果管理：分类存储、未匹配频道记录、统计分析、**冻结过滤/解冻回归**、数据缓存。
- `open_subscribe_epg`：从订阅 M3U 头的 `url-tvg` / `x-tvg-url` 自动提取 EPG 地址并入 EPG 源，`epg.txt` 优先、订阅源仅补充未覆盖频道。
- GUI 更新过程可暂停并从当前进度继续。

**live-source-manager —— 多协议采集与共享测速**
- 采集：在线 URL 列表、GitHub 仓库（raw/api/proxy/mirror 多种下载方式）、本地目录；IPv4/IPv6、SOCKS5/HTTP 代理。
- 规则分类：可扩展分类规则（种子 SQL + Web 可编辑）、频道名映射、负向关键词过滤。
- 并发测速：ffprobe/aiohttp 双引擎、冻结退避、失效自动停用、**Host 级测速共享**（同一 host 的多个流复用测速结果）。
- 质量筛选：分辨率/码率/延迟/速度分层过滤、候选池择优、白名单强制保留。

**LibreTV / LunaTV —— 订阅格式与用户覆盖优先**
- "空壳 + 用户自配源"：不内置任何源，只提供解析与播放能力（合规姿态值得借鉴）。
- 订阅 JSON（`LibreTV-SourceList`，`version: 2`）把点播 `sources` 与直播 `liveSources{name,url,epg}` 装在一起，按 url 去重，直播源上限 50；订阅首次导入后 **24h 静默刷新**，但**用户手动删掉的源不会自动加回**（用户覆盖优先）。
- 兼容 TVBox 配置：能识别格式、挑可用接口；`type:3` Spider 站点（jar/js）跳过并如实提示。
- SSRF 防护：默认拒绝内网/保留地址，自部署者需显式开 `LIVE_ALLOW_PRIVATE=1`。

**猫抓（cat-catch）—— 浏览器侧嗅探规则**
- 自动识别页面中的 m3u8/mpd/mp4 等媒体链接；支持**正则自定义抓取/拦截规则**、白名单模式、隐私模式（全本地处理）。→ 适合作为"用户从浏览器抓到链接，导入 FluxHub"的入口参考。

### 1.3 提炼：10 条可复用架构模式

| # | 模式 | 出处 | FluxHub 是否采纳 |
| --- | --- | --- | --- |
| P1 | 原始源与用户视图分离（Overlay），同步只做 merge/diff，不覆盖人工修改 | IPTV Editor、LibreTV | 采纳（配置层多源，产出单列表覆盖） |
| P2 | 统一频道 ID + 别名表（含正则）作为归一底座 | iptv-org、iptv-api | 采纳（精简别名表 + 用户可扩充） |
| P3 | 声明式处理流水线，配置一次、每次重放 | M3U Editor | 采纳（规则进 `plugin_config`） |
| P4 | 验效结果结构化并回流为排序/择优依据 | iptv-org、iptv-api、live-source-manager | **降级采纳**（Windows 无 ffprobe，只做轻量验效，见 §6.4） |
| P5 | 失效软删除/标记停用 + 冻结/解冻回归，不物理删除 | iptv-org、iptv-api | 采纳 |
| P6 | 多级 EPG 匹配 + 置信度 + 人工复核 + Overwrite 默认关 | M3U Editor | 部分采纳（复用现有 EPG 导入链路，见 §6.6） |
| P7 | 坏下载不覆盖旧数据、保留上次可用快照 | M3U Editor | 采纳（与现有 `epg_import` 去重事务同一原则） |
| P8 | 任务队列化 + 进度/失败可观测 + 可重试/解卡 | M3U Editor | 采纳（事件总线 `source:progress`） |
| P9 | 源类型插件化 + 订阅格式兼容（JSON / TVBox） | live-source-manager、LibreTV | 采纳（发现层，见 §6.1） |
| P10 | 发布门禁 + 合规默认（空壳、SSRF 防护、不内置源） | iptv-org、LibreTV、猫抓 | 采纳（见 §14） |

---

## 2. FluxHub 硬约束（决定落地形态）

### 2.1 Windows 运行时事实（沿用前稿）

| 事实 | 位置 | 后果 |
| --- | --- | --- |
| QuickJS 宿主仅 unix | `kernel/script.rs` 的 `#[cfg(not(unix))]` 返回 `E_SCRIPT_RUNTIME` | 不能用 JS 写爬取规则 |
| 无 process 运行时适配器 | 全仓库无 `ProcessAdapter`，`installer.rs:292`（`builtin_plugin()` 内）只放行 `runtime=builtin` | 不能起外部 Python 爬虫 / ffprobe |
| `SourceTransport` 是唯一网络缝 | `seam/source.rs`：`fetch(&mut self, &HttpRequest) -> Result<HttpResponse, TransportError>` | 网络必须经壳体，插件内不能自带 socket |

**推论**：爬取逻辑必须是 **builtin 插件里的 Rust 纯函数 + 壳体注入的网络出口**；"规则"是配置数据（正则、关键词、优先级），不是可执行脚本。

### 2.2 网络出口的现实选择

`HttpResponse`（`seam/source.rs:68`）只有 `status: u16` 与 `body: String`——**没有响应头**，所以 gzip 识别只能靠魔数（与 `epg_import_bytes` 一致）。注意 `body` 是 `String`：gzip 字节流必须先在壳体解压成 UTF-8/GB18030 文本再装进 `HttpResponse`，或另辟字节通道——这是 `net_transport` 抽象时必须先定的接口点（见 §13 核对记录 F）。Windows 壳里唯一经过实战验证的下载器是 `epg_fetch.rs` 的 WinHTTP 实现（自动代理、跟随 301/302、`WinHttpSetTimeouts` 6/10/10/20 秒、`MAX_DOWNLOAD = 32 MiB`）。

**优化建议**：把 `epg_fetch.rs` 里的 WinHTTP 下载逻辑抽成共享模块 `windows-shell/src/net_transport.rs`，共享 WinHTTP 句柄/超时/重定向/代理基础设施，避免两套 WinHTTP 代码各自维护。这是本次优化相对前稿（§8 "如需新建 http_transport"）的收敛点。

**但必须是「双入口」，不能只做成一个 `SourceTransport`**（2026-12-17 追加核对，见 §13-Q）：

| 入口 | 签名 | 服务对象 | 载荷形态 |
| --- | --- | --- | --- |
| ① 字节下载 | `fn download_bytes(url: &Url, limits: &Limits) -> Result<Vec<u8>, String>` | **EPG 地址导入**（`epg_fetch`） | 原始字节，gzip 交给内核 `epg_import_bytes` 按魔数解压 |
| ② `SourceTransport` | `fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError>` | 直播源爬取（发现/采集/探活） | 文本，`body:String`（Range 首字节按 `from_utf8_lossy` 填，见规格稿 §2.3） |

**为什么必须分家**：`SourceTransport::fetch` 的 `HttpResponse.body` 是 `String`。若把 EPG 的 gzip 字节塞进 `String`，UTF-8 转换会损坏 `1f 8b` 魔数与压缩流，内核 `epg_import_bytes` 的魔数判断 + flate2 解压直接失败——51zmt 那条链会必然断。所以 EPG 只能走入口①拿 `Vec<u8>`，爬取走入口②拿文本。

**51zmt 链路在抽取时必须逐字保留的 5 处行为**（`epg_fetch.rs` 实测，缺一即可能断链）：

1. `WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS`（`:160-170`）——跟随 `http://epg.51zmt.top:8000` 到 `https://dl.51zmt.top` 的 301；
2. `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`（`:128`）——本机走系统代理才能出网；
3. `download() -> Vec<u8>` 返回**原始字节**（`:120,196-211`）——gzip 解压在内核，壳体不碰内容；
4. `WinHttpSetTimeouts(6000,10000,10000,20000)`（`:137`）——接收 20s，勿改成爬取配置的 15s；
5. 最终 `status == 200` 才放行（`:192-194`）。

UA 也保持 `FluxHub/1.0`（`:121`），不要与爬取配置的 `FluxHub/0.6` 混用。

**回归门禁**：抽完后 `epg_fetch.rs` 只把 `download(&target)` 换成 `net_transport::download_bytes(...)`，`parse_url` / `fetch_and_import` 不动；必须重跑 ignored 测试 `fetch_real_epg_is_gzip`（`:276-289`，一条覆盖 301 + 系统代理 + gzip 魔数 + 内核解压入库），通过才算没打断 51zmt。

### 2.3 双链路问题（必须讲清）

FluxHub 存在两条与"源"有关的链路，不能混为一谈：

| 链路 | 走什么 | 产出 | 本文管辖 |
| --- | --- | --- | --- |
| 直播源播放列表 | `m3u_import` → `PlaylistImport.svelte` → `playlistModel`（单列表 + 最近导入 5 条） | `shell::playlist::Playlist`（前端 `PlaylistImportResult` / `ImportResult`） | **是**（爬取器产出同结构，覆盖当前播放列表） |
| 点播源插件 | `SourceProvider` 六方法 → `source_item` 表 | `SourcePage` | 否（留给未来，见 §5.2） |

爬取器的最终交付物必须是**播放列表 payload**，不是 `SourcePage`——否则接不进现有播放体验。

---

## 3. 优化后的爬取架构

### 3.1 七段流水线

```
[1 发现 Discovery]
  订阅 JSON / TVBox 配置 / GitHub 仓库 / 聚合页链接 / m3u 头 x-tvg-url / 浏览器嗅探导入
        │  产出：候选源清单（URL + 类型 + 来源标签），不直接覆盖播放列表
        ▼
[2 采集 Fetch]  SourceTransport::fetch（WinHTTP，共享 net_transport）
        │  产出：原始字节（gzip 魔数解压，UTF-8→GB18030 回退，原始 32 / 解压 64 MiB 上限）
        ▼
[3 解析 Parse]  复用 shell::playlist::from_bytes（不新写 M3U 解析器）
        │  产出：Channel{name, group, tvgId, logo, urls[]}
        ▼
[4 归一 Normalize]  别名表（含正则）→ 频道名归一、分组、dropGroups、质量标记清洗
        ▼
[5 验效 Probe]  轻量探活（连接 + HTTP 状态 + 首字节），Host 级结果缓存；可关闭
        │  产出：每条线路的 status / latencyMs / 失败码
        ▼
[6 择优 Merge]  priority → 验效通过 → V4 优先 V6 兜底 → 每频道 keepMaxV4/V6 →
                主线路 + failover 链；白名单强制保留；广告/占位源过滤
        ▼
[7 发布 Publish]  对齐 EPG（tvg-id）与台标 → 生成 shell::playlist::Playlist →
                  全部失败则保留旧列表；部分成功则覆盖并写入最近导入
```

**关键顺序**：验效在归一之后、择优之前——只有归一后才知道"哪些 URL 属于同一频道"，才不会把同一频道的 5 条线路都探一遍（Host 级缓存进一步去重）。

### 3.2 源类型矩阵（"网络各种源"的落点）

| 类型 `kind` | 识别方式 | 处理方式 | 借鉴 |
| --- | --- | --- | --- |
| `m3u` | URL 或内容以 `#EXTM3U` 起始 | `from_bytes` 直接解析 | 现有能力 |
| `m3u_gz` | URL 后缀 `.m3u.gz` 或 gzip 魔数 | 解压后解析 | iptv-api / epg_fetch |
| `txt` | `频道名,URL` 逗号分隔（含 `组名,#genre#` 分组行） | 按行拆 `name,url` 构造 Channel， `#genre#` 行定分组 | iptv_pack 的 `iptv_cn.txt`（§13-P） |
| `subscribe_json` | JSON 含 `version` + `sources`/`liveSources` | 展开为多条子源；`epg` 字段注册为 EPG 源（补充未覆盖频道） | LibreTV / LunaTV |
| `tvbox` | JSON 含 `sites` / `urls` | 挑可直接播放的接口，`type:3` Spider 跳过并计数提示 | LibreTV |
| `github` | URL 指向 GitHub 仓库/目录 | 按 raw/api/proxy/mirror 策略取 `.m3u` | live-source-manager |
| `page` | HTML 聚合页 | 声明式正则提取 m3u/m3u8 链接，逐个 fetch | 猫抓、前稿 |
| `epg_hint` | M3U 头 `x-tvg-url` / `url-tvg` | **新增解析**：从头行属性提取 URL 并注册为 EPG 源（用户显式开启）；现状 `has_extm3u_header` 只容忍该属性、不提取其值 | iptv-api / live-source-manager |

**边界**：`page` 与 `github` 都是"受限发现"——只提取静态文本里的链接，不执行 JS、不起外部进程；动态渲染页面抓不到（见 §14）。

---

## 4. 关键机制详细设计

### 4.1 发现层：把"网络各种源"收进候选清单

发现层是本次优化的重点。设计成**声明式发现器**，输出候选清单供用户勾选，绝不自动覆盖播放列表（尊重用户覆盖优先，P1/P10）。

**发现流程**

```
源配置里的 discovery[] 项（用户可编辑）
  ├─ subscribe_json：GET 订阅 URL → 按 version 解析 → 展开 liveSources[]（name,url,epg）
  ├─ tvbox：GET 配置 URL → 解析 sites/urls → 过滤 type:3 → 得到可播接口
  ├─ github：GET 仓库 API/raw 目录 → 筛 .m3u/.txt → 按 mirror 策略拼接下载 URL
  ├─ page：GET HTML → extract_rules 正则提取 → 去重 → 得到子 URL
  └─ local_file：读取用户本地 .m3u/.txt（保留现有导入能力）
        │
        ▼
候选清单 SourceCandidate{ id, url, kind, label, sourceTag, epgHint, enabled }
        │  前端展示：来源标签 / URL / 类型 / 探活按钮 / 勾选框
        ▼
用户勾选 → source_refresh 只拉 enabled 的候选
```

**去重与用户覆盖**：候选按 `url` 归一化去重；用户手动删除过的候选记入 `config.dismissed[]`，后续发现命中即跳过——直接借鉴 LibreTV"手动删过的源不会自动加回"。

### 4.2 采集层：gzip / 编码 / 上限

**两条不同的解码路径，不要混用**（§13 核对记录 D）：

| 内容 | 现有入口 | 上限 | 编码 | gzip |
| --- | --- | --- | --- | --- |
| XMLTV/EPG | `host_api::epg_import_bytes` | 原始 32 MiB / 解压 64 MiB | `decode_epg_text`：UTF-8(BOM) 优先，回退 `encoding_rs::GB18030` | 魔数 `1f 8b` + flate2 |
| M3U/TXT | `playlist::from_bytes` | `MAX_BYTES = 16 MiB` | `playlist::decode`（GBK 检测，返回 `encoding`/`gbk_detected`/`warning`） | **不解压**，需先在壳体解压成文本再喂入 |

爬取器拉的是 M3U/TXT，应走 `playlist::from_bytes`（16 MiB 上限），gzip 需要先在壳体按魔数解压——**不能直接复用 `epg_import_bytes` 的 32/64 MiB 口径**。每次请求注入可配置 UA（默认 FluxHub 标识），超时与重试次数进 `config.limits`。错误沿用 `seam/source.rs::SourceError` 的 code 体系（`code()` 返回 `E_SOURCE_NETWORK` / `E_SOURCE_TIMEOUT` / `E_SOURCE_PARSE` / `E_SOURCE_UNSUPPORTED` 等），便于前端统一展示。

### 4.3 规范化：频道身份与别名表

- **身份键**：优先 `tvg-id`；无 id 时用归一后频道名；两者都无则入"未匹配"分类，不参与合并但不丢弃（借鉴 iptv-api 的 `open_unmatch_category`）。
- **别名归一**：内置一份精简别名表（`aliases`: 精确映射 + `aliasRegex`: 正则），用户可在配置里扩充。移植 `build.py` 的 `canon`（繁体→简体、后缀清洗、台名规范化）。
- **清洗**：去 `US:` / `[UK]` 等前缀，去 HD/FHD/4K 质量标记后参与匹配（质量标记保留在显示名，不用于身份）。
- **分组**：`group` 覆盖、`dropGroups` 过滤、`groupOrder` 排序沿用前稿。

### 4.4 验效：分级 + 缓存 + 防限流（相对成熟软件的明确降级）

**为什么降级**：Windows 壳没有 ffprobe / aiohttp 双引擎，也没有进程运行时（§2.1），做不了分辨率/码率/帧率深度探测。强行做只会引入外部依赖，违背 builtin 约束。

**落地方案**

| 级别 | 做什么 | 默认 | 借鉴 |
| --- | --- | --- | --- |
| L0 不验效 | 只按 priority + V4/V6 规则择优 | 关（默认关闭验效，避免限流） | M3U Editor"按分辨率选主"警告 |
| L1 轻量探活 | HTTP HEAD 或 Range 首字节：状态 2xx + 有响应体即通过；记 latencyMs | **默认开**（每频道最多探 N 条候选） | iptv-org StreamTester 的 HTTP 层 |
| L2 深度探测 | ffprobe 分辨率/码率/帧率 | **不做**（无运行时） | 明确列为已知限制 |

**防限流三件套**：① Host 级结果缓存（同一 host 的多个流复用，借鉴 live-source-manager）；② 探活只对"将被选中的候选"做，不遍历全量（借鉴 M3U Editor 警告）；③ 并发上限 + 请求间隔进 `config.limits`，用户可调。

验效结果结构化：`{ url, status, latencyMs, errorCode, checkedAt }`，回流为择优评分与前端结果条。

### 4.5 择优与 failover 链

- **主线路选择**：`priority`（源权重）→ 验效通过 → V4 优先 V6 兜底 → 最低延迟。用户可开启 `preferCatchup`（有回看优先，借鉴 M3U Editor）。
- **failover 链**：同频道的其余线路按评分排序，作为备用链，供未来播放器切换使用（当前播放器不消费 failover，先落数据，见 §14）。
- **白名单强制保留**：`config.whitelist[]` 匹配的频道跳过验效与体积上限，直接进入结果（借鉴 iptv-api / live-source-manager）。
- **广告/占位过滤**：`config.dropPatterns[]` 正则过滤无信号/循环占位/广告源（借鉴 iptv-api 广告过滤）。

### 4.6 EPG 对齐：复用现有链路，不做第二套映射器

FluxHub 已有 `epg_import` / `epg_channels` 与地址导入（0.6.28+）。爬取器**不重写映射算法**，只做两步：

1. **新增**头行属性解析：从发现的订阅源里提取 `epg`（订阅 JSON 的字段）与 `x-tvg-url` / `url-tvg`（M3U 头属性）——后者当前 `playlist.rs` 不解析，需新写；提取到的 URL 交给现有 `epg_fetch` 地址导入（用户显式开启，避免自动覆盖已导入的节目单）；
2. 合并结果里按 `tvg-id` 与 `epg_channels`（返回 `{id,name}`）对齐已有 EPG 频道，补 `logo`（fanmingming 模板）与 `matchedEpg` 计数。注意 `SourceItem` / 前端 `PlaylistItem` 都没有独立的 `tvg-id` 字段——频道身份在 `SourceItem.id` 里，对齐是按名称/id 查表后回填 logo，不新增数据字段。

**优先级**：用户已导入的 EPG 数据不变；订阅提示只补充未覆盖频道（借鉴 iptv-api `epg.txt` 优先、M3U Editor `Overwrite` 默认关）。多级模糊匹配 + 置信度复核属于独立项目，不纳入本次（见 §14）。

### 4.7 采信状态机：软删除 + 冻结/解冻回归

| 状态 | 触发 | 处理 | 借鉴 |
| --- | --- | --- | --- |
| `active` | 新发现 / 验效通过 | 正常参与合并 | — |
| `suspect` | 单次验效失败或 HTTP 403/404/502/503 | 标记，本轮不参与主线路，保留在结果里 | M3U Editor fail conditions |
| `frozen` | 连续 N 次失败（N 可配） | 冻结，不拉取不验效，但**不删除**；`checkedAt` 到期后自动解冻重试 | iptv-api 冻结过滤/解冻回归 |
| `dismissed` | 用户手动删除 | 后续发现命中即跳过，不自动加回 | LibreTV |
| `removed` | 源从上游彻底消失 | 软删除标记，保留一个周期后清理 | iptv-org 软删除 |

**全部失败保护**：本轮所有源失败 → 保留当前播放列表不动（沿用前稿全有或全无，P7）。

### 4.8 可观测：任务化 + 事件 + 结果条

- 每次 `source_refresh` 作为一次任务，走事件总线发 `source:progress` / `source:loaded` / `source:error`（复用 `SourceEvent`，新增 progress 变体）。
- 返回结构化报告（前稿已有雏形，补充验效与状态字段）：

```json
{
  "discovered": 12, "fetched": 9, "failed": 3,
  "items": 624, "groups": 8, "matchedEpg": 271,
  "probed": 187, "probePassed": 164,
  "frozen": 2, "dismissed": 5,
  "sources": [
    { "url": "…", "kind": "m3u", "ok": true, "count": 312, "latencyMs": 820 },
    { "url": "…", "kind": "page", "ok": false, "error": "E_SOURCE_TIMEOUT" }
  ],
  "elapsedMs": 1850
}
```

- 前端结果条：成功/失败/冻结/跳过计数 + 每条失败原因 + 可展开的候选清单；失败任务可手动重试，`Reset` 解卡（借鉴 Jobs Monitor）。
- 暂停/继续：长任务支持 `source_refresh_pause` / `source_refresh_resume`，从当前源索引继续（借鉴 iptv-api GUI）。

---

## 5. 命令与事件契约（在前稿 3 条基础上优化）

| 命令 | 入参 | 返回 | 语义 |
| --- | --- | --- | --- |
| `source_config_get` | `{pluginId}` | `{config, found}` | 读 `plugin_config`；无配置返回内置默认（示例源 + 空 dismissed） |
| `source_config_set` | `{pluginId, config}` | `{saved, bytes}` | 只写配置，不触发拉取 |
| `source_discover`（新） | `{pluginId}` | `{candidates[], dismissed[]}` | **只发现不发布**：展开订阅/TVBox/GitHub/页面/EPG 提示，产出候选清单供勾选 |
| `source_refresh` | `{pluginId, selectedUrls?}` | §4.8 报告 | 拉取选中源（默认全部 enabled）→ 七段流水线 → 写播放列表 |
| `source_refresh_pause` / `resume`（新） | `{pluginId}` | `{paused}` | 长任务暂停/继续 |
| `source_candidate_dismiss`（新） | `{pluginId, url}` | `{dismissed: true}` | 用户删除候选，写入 dismissed，后续发现跳过 |

全部进 `SHARED_COMMANDS` 与 `dispatch_shared`，三壳语义一致。事件：`source:progress` / `source:loaded` / `source:error`（载荷扁平，沿用 `SourceEvent::payload` 风格）。

---

## 6. 配置 Schema（增强 `SourceConfig`）

```jsonc
{
  "discovery": [                       // 新增：发现器列表
    { "id": "sub1", "kind": "subscribe_json", "url": "https://…/sources.json", "enabled": true },
    { "id": "gh1",  "kind": "github", "url": "https://github.com/…", "mirror": "raw", "enabled": true },
    { "id": "pg1",  "kind": "page", "url": "https://…/list.html",
      "extractRules": ["https?://[^\\s\"']+\\.m3u8?"], "enabled": false }
  ],
  "sources": [                         // 沿用前稿：手动源
    { "id": "zbds", "url": "https://…/zbds.m3u", "kind": "m3u",
      "group": "", "priority": 0, "enabled": true, "whitelist": false }
  ],
  "dismissed": ["https://…/old.m3u"],  // 新增：用户删除过的源，发现时跳过
  "aliases": { "CCTV文化精品": "央视文化精品" },
  "aliasRegex": [ ["^CCTV(\\d+)高清$", "CCTV$1"] ],  // 新增：正则别名
  "normalize": {
    "keepMaxV4": 3, "keepMaxV6": 2,
    "dropGroups": ["电影频道", "春晚频道", "更新时间"],
    "dropPatterns": ["无信号", "广告", "测试"],        // 新增：占位源过滤
    "groupOrder": ["央视频道", "卫视频道", "地方台"]
  },
  "probe": {                           // 新增：验效开关与防限流
    "enabled": true, "level": "L1", "perChannelMax": 5,
    "hostCacheTtlMs": 300000, "concurrency": 4, "intervalMs": 200,
    "failCodes": [403, 404, 502, 503], "frozenAfter": 3
  },
  "epgAlign": {
    "enabled": true, "useSubscriptionHint": false,       // 新增：是否采纳发现的 epg 提示
    "logoTemplate": "https://live.fanmingming.cn/tv/{}.png"
  },
  "limits": { "maxBytesPerSource": 33554432, "timeoutMs": 15000, "userAgent": "FluxHub/0.6" }
}
```

**校验**：正则字段编译失败即整份拒收；`priority` 0..100；`keepMaxV4/V6` 1..10；`perChannelMax` 1..20；`concurrency` 1..16；序列化后不超 `PLUGIN_CONFIG_MAX_BYTES`（`host_api.rs:1560` = **32 KiB**，不是 32 MiB——别名表与规则集要控制体积，§13-M）。配置读写复用现有 `plugin_config_get/set`，返回还带 `updatedAt`/`storage`/`path`。

---

## 7. 界面状态机（源管理 + 爬取任务）

| 状态 | 显示 | 可操作 |
| --- | --- | --- |
| 空配置 | 默认示例发现器 + 说明 | 编辑配置 / 发现源 |
| 发现中 | 进度提示 + 已发现数 | 等待（可暂停） |
| 候选清单 | 每行：来源标签 / URL / 类型 / 探活 / 勾选 | 勾选、删除（dismiss）、探活 |
| 就绪 | 已选源 + 「更新直播源」+ 上次报告 | 更新、编辑 |
| 更新中 | 按钮禁用 + `source:progress` 进度 + 暂停 | 等待（可暂停/继续） |
| 部分成功 | 报告条：成功/失败/冻结/跳过 + 失败原因 | 编辑失败源 / 重试 |
| 全失败 | 错误条 + "当前播放列表未改动"提示 | 编辑配置 / 重试 |

**防误触**：删除候选、`source_refresh` 覆盖当前播放列表均需二次确认（沿用 EPG 清空的确认条模式）。

---

## 8. 持久化边界

| 数据 | 存储 | 说明 |
| --- | --- | --- |
| discovery / sources / dismissed / 规则 / 验效开关 | `plugin_config` 表 | 随插件卸载清除，与用户设置隔离 |
| 验效缓存 | 内存（`host → {status, latencyMs, checkedAt}`），进程内有效 | 不落盘，重启重探 |
| 播放列表内容 / 分组 / 选中 | 现有 `playlistSession` + store | 不变，单列表 + 最近导入 5 条 |
| EPG | `epg` 表 | 只读消费，订阅提示需用户开启才触发 `epg_fetch` |

**不新增数据库表**；验效结果不持久化（避免陈旧数据误导）。

---

## 9. 改动清单（文件级，供排期，本轮不执行）

### 宿主 / 内核
| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/plugins/source_iptv.rs`（新建） | 发现器、七段流水线纯函数、别名表、状态机、`SourceProvider::list()` |
| `src-tauri/src/plugins/mod.rs` | 注册 builtin 插件 |
| `src-tauri/src/shell/host_api.rs` | 6 条命令进 `SHARED_COMMANDS` + `dispatch_shared`；复用 `m3u_admission()` |
| `src-tauri/src/seam/source.rs` | `SourceEvent` 加 `Progress` 变体；不改 `SourceTransport` 契约 |
| `src-tauri/tests/host_contract_gate.rs` | 命令存在、插件注册、覆盖需二次确认的门禁 |

### Windows 壳
| 文件 | 改动 |
| --- | --- |
| `windows-shell/src/net_transport.rs`（新建） | 共享 WinHTTP 基础设施，提供**双入口**：① `download_bytes(url,limits)->Vec<u8>` 给 EPG（原始 gzip 字节）；② `impl SourceTransport::fetch` 给爬取（文本 body）。详见 §2.2「双入口」约束 |
| `windows-shell/src/main.rs` | 路由新命令 |
| `windows-shell/src/epg_fetch.rs` | 仅把 `download(&target)` 换成 `net_transport::download_bytes(...)`；`parse_url` / `fetch_and_import` 不动；保留 §2.2 的 5 处行为，不得为了复用而让 gzip 字节经过 `body:String`（会断 51zmt）；抽完重跑 ignored 测试 `fetch_real_epg_is_gzip` |

### 前端
| 文件 | 改动 |
| --- | --- |
| `src/lib/stores/sourceStore.ts`（新建） | 配置/发现/候选/刷新/暂停的状态与命令封装 |
| `src/lib/components/SourceManager.svelte`（新建） | 发现器配置、候选清单、探活、覆盖确认、报告条 |
| `src/App.svelte` / 左侧导航 | 挂载「源管理」入口（与播放列表、节目单并列） |
| `src/lib/bridge/index.ts` | mock 6 条命令；预览环境 `source_refresh` 明确报错，不伪造成功 |
| `src/lib/stores/playlistSession.ts` | 复用 `rememberPlaylist` 写入刷新结果 |

### 工具 / 文档
| 文件 | 改动 |
| --- | --- |
| `scripts/probe-windows-contract.mjs` | 命令名一致性静态断言 |
| `docs/change-note-2026-12-17.md` | 大改动 → 按发布流程升版本后更新 |

---

## 10. 测试计划（用例表）

| 用例 | 前置 | 步骤 | 预期 |
| --- | --- | --- | --- |
| 订阅 JSON 发现 | 配 `subscribe_json` | 发现 | 展开 liveSources，带 epg 提示与来源标签 |
| TVBox 兼容 | 配含 `type:3` 的配置 | 发现 | 可播接口导入，Spider 跳过并计数提示 |
| GitHub 多策略 | 配 raw/api/proxy | 发现 | 三种方式均能取到 .m3u |
| 聚合页提取 | `kind=page` + 正则 | 发现 | 提取子 URL 去重 |
| gzip + GBK 源 | 拉 `.m3u.gz` / GBK 文本 | 更新 | 正常解析，编码正确 |
| 别名归一 | `CCTV文化精品` + 正则别名 | 更新 | 归一为统一频道名 |
| 验效择优 | 同频道 3 条线路，1 条超时 | 更新 | 超时线路不入主线路，延迟最低者胜出 |
| Host 缓存 | 同 host 5 条线路 | 更新 | 只探 1 次，其余复用 |
| 冻结/解冻 | 某源连续 3 次失败 | 更新×3 | 进入 frozen，不删除；TTL 到期自动重试 |
| 用户覆盖优先 | dismiss 某候选后重新发现 | 发现 | 该源不再出现 |
| 坏下载保护 | 上游返回 HTML 错误页 | 更新 | 本轮失败，当前播放列表不变 |
| 全失败保护 | 2 个坏 URL | 更新 | 错误提示 + 列表不变 |
| 暂停继续 | 多源长任务 | 更新→暂停→继续 | 从当前源索引继续，不重复拉取 |
| 幂等 | 连点更新 2 次 | 更新×2 | 列表不重复、报告稳定 |
| 非法正则 | `extractRules` 写 `[` | 保存配置 | 整份拒收，不落库 |

**验证命令**（将来编码后）：`cargo test --offline --no-default-features --lib`、`cargo test --offline --test host_contract_gate`、`npm run check`、`npm run probe:win`；发布前按大改动流程出 MSI + 覆盖安装 + `explorer.exe` 启动验证。

---

## 11. 路线图（供排期，非承诺）

| 阶段 | 内容 | 产物 |
| --- | --- | --- |
| M1 | 共享 `net_transport`（抽 WinHTTP）+ 单源拉取冒烟 | EPG 与源共用下载器，能拉一条 M3U |
| M2 | 发现层（订阅 JSON / TVBox / GitHub / page / epg_hint） | `source_discover` 产出候选清单 |
| M3 | 归一 + 验效 + 择优 + 状态机纯函数 + 单测 | 内核单测全绿 |
| M4 | 6 条命令 + 契约门禁 + `source:progress` | host_contract_gate 通过 |
| M5 | 前端源管理面板 + 候选勾选 + 报告条 + 覆盖确认 | UI 走通手动更新 |
| M6 | 用例表全跑 + 按大改动发布 | 新版本 MSI + 覆盖安装 + 启动验证 |

---

## 12. 风险、合规与已知限制

1. **验效是轻量降级**：Windows 无 ffprobe / 进程运行时，做不了分辨率/码率/帧率深度探测（P4 降级）。这是架构事实，不是遗漏。
2. **发现是受限爬取**：正则提取静态链接，不执行 JS、不渲染页面；动态加载聚合页抓不到。真爬虫需先补 Windows 运行时，属另一个项目。
3. **failover 数据先落、播放端后接**：当前播放器不消费 failover 链，第一阶段只存数据；播放端无感切换需代理/转码，超出本设计范围。
4. **多级 EPG 模糊匹配未纳入**：复用现有 tvg-id 精确对齐即可；置信度复核、Levenshtein/Cosine 属独立项目。
5. **失败可观测依赖事件总线**：`source:progress` 需在三壳语义一致，契约门禁要覆盖。
6. **合规底线**：不内置任何盗版/侵权源；只处理用户显式配置的公开源；默认拒绝内网/保留地址（SSRF 防护，借鉴 LibreTV）；不提供通用网页爬虫能力。
7. **规则即配置**：复杂发现规则要懂正则；前端做基础校验，高级模式可直接编辑 JSON。
8. **不自动定时**：沿用用户此前"手动更新"选择；采集引擎与触发解耦，后续可加调度，但本设计不含 cron/Timer。

---

## 13. 源码核对记录（2026-12-17 逐条核验）

对本文所有接口签名与源码事实跑了只读核对，结论如下。**已据此修正正文中的 6 处偏差**；下表保留原始声明与修正对照，便于复查。

| # | 文档声明 | 核对结果 | 处理 |
| --- | --- | --- | --- |
| A | `SourceTransport::fetch(&mut self, &HttpRequest) -> Result<HttpResponse, TransportError>` | ✅ 属实（`seam/source.rs:88-90`）；`HttpRequest` 含 `get/post/with_header`，`HttpResponse{status:u16, body:String}` | 保留 |
| A | `HttpResponse` 无响应头，gzip 靠魔数 | ✅ 属实（`source.rs:68-72`）；`epg_import_bytes` 用 `starts_with(&[0x1f,0x8b])` | 补注 `body:String` 对 gzip 的接口影响（§2.2） |
| B | Windows 壳只有测试桩 | ⚠️ 部分属实：`BoxBridge` 是 JS 桥接桩，`FakeTransport`/`NoopTransport` 是单测/空实现；"测试桩"措辞不准 | 已改为逐个点名（§0.2） |
| C | QuickJS 仅 unix、非 unix 返回 `E_SCRIPT_RUNTIME` | ✅ 属实（`kernel/script.rs` 的 `#[cfg(not(unix))] impl ScriptHost`）；`s4_tvbox.rs` 的 `#[cfg(not(unix))] call()` 同步返回 `Incompatible` | 保留 |
| D | M3U 解析复用 `epg_import_bytes` 的 32/64 MiB + GB18030 | ❌ **错误**：M3U 走 `playlist::from_bytes`（`MAX_BYTES=16 MiB`、`playlist::decode` 做 GBK 检测、**不解压 gzip**）；`epg_import_bytes` 的 32/64 MiB + `decode_epg_text` 只服务 XMLTV | 已拆成两条路径表（§4.2、§3.1 图） |
| E | 类型名 `PlaylistPayload` | ❌ **不存在**：实际是 `shell::playlist::Playlist`（`playlist.rs:29`），`to_json()` 给前端；前端类型 `PlaylistImportResult` / `ImportResult` | 已全部改为真实类型名（§2.3、§3.1、§4.2） |
| F | `x-tvg-url` 自动提取为 EPG 源 | ⚠️ **现状不支持**：`playlist.rs::has_extm3u_header` 只"容忍"头行属性并放行合法头，不提取属性值；`parse_m3u` 也不解析该属性 | 已标注为"新增解析"（§3.2、§4.6） |
| G | `installer.rs:289` 只放行 builtin | ⚠️ 行号不准：实际在 `installer.rs:292`（`builtin_plugin()` 内，`runtime != Runtime::Builtin` → `InstallStep::CommitDisabled`） | 已改为 292（§2.1） |
| H | `SourceError` code 体系 | ✅ 属实（`source.rs:178-191`：`E_SOURCE_AUTH/NETWORK/PARSE/NOT_FOUND/INCOMPATIBLE/NO_RESULT/TIMEOUT/MISSING_ENTRY/UNSUPPORTED`）；`From<TransportError>` 把 `Http(u16)` 映射为 `Network("HTTP …")` | 保留，§4.2 补上 `code()` 出处 |
| I | `e1.xml.gz` 上限 32 MiB、超时 6/10/10/20s | ✅ 属实：`epg_fetch.rs:26` `MAX_DOWNLOAD = 32*1024*1024`；`:137` `WinHttpSetTimeouts(6000,10000,10000,20000)`；入参 `{url}` | 保留，补精确引用 |
| J | `SourceItem` 有独立 `tvg-id` 字段 | ❌ **不存在**：`seam/mod.rs:48-57` 字段仅 `id/kind/title/url/group/logo/need_resolve`；前端 `PlaylistItem` 为 `index/id/title/url/group/logo` | 已改为"按 id/名称查 `epg_channels` 回填 logo"（§4.6） |
| K | `epg_channels` 返回频道 id→name | ✅ 属实（`host_api.rs:2116-2122`：返回 `[{id,name}]`，按 id 排序） | 保留 |
| L | `SHARED_COMMANDS` + `dispatch_shared`、三壳一致 | ✅ 属实（`host_api.rs:62` 命令表、`:2411` 分发；`m3u_admission`/`epg_clear`/`epg_channels` 均在表内） | 保留 |
| M | `plugin_config` 上限 | ✅ 属实：`host_api.rs:1560` `PLUGIN_CONFIG_MAX_BYTES = 32*1024`（**32 KiB**，比 EPG 的 32 MiB 小三个数量级），`plugin_config_set` 按 `config.to_string()` 长度校验 | §6 补注具体值 |
| N | `rememberPlaylist` 可复用 | ✅ 属实（`playlistSession.ts:59`，`PlaylistImport.svelte:36,156` 引用） | 保留 |
| O | bridge mock 已有 EPG/config 命令 | ✅ 属实（`bridge/index.ts:264-319` 有 `epg_import`/`epg_clear`/`epg_fetch`/`plugin_config_*`） | 保留，新增命令仍需补 mock |
| P | `iptv_cn.txt` 是"每行一个 URL 的纯文本" | ⚠️ 需澄清：实际是 `频道名,URL` 逗号分隔（`央视频道,#genre#` 分组行 + `CCTV-13 新闻,http://…`），不是裸 URL 每行 | §3.2 的 `txt` 行补注解析格式 |
| Q | `net_transport` 只做成一个 `SourceTransport` 即可服务 EPG | ❌ **错误**：`HttpResponse.body:String`（`source.rs:68-72`）无法无损承载 gzip 二进制，塞进去会破坏 `1f 8b` 魔数 → 内核解压失败 → 51zmt 断链 | §2.2 改为**双入口**：入口① `download_bytes()->Vec<u8>` 供 EPG、入口② `SourceTransport::fetch` 供爬取；列 5 处必留行为 + ignored 测试回归门禁 |

**未改动源码**：以上全部为只读核对，仅修订本文档；`docs/design-source-plugin-2026-12-17.md` 中的同类措辞（如 `PlaylistPayload`、`installer.rs:289`）以本文为准。

---

## 14. 结论

把"爬取网络各种源"做成成熟软件那种"采集 → 验效 → 择优 → 回归"的链路，在 FluxHub 当前架构下**可以做，但要接受两个降级**：验效只到轻量 HTTP 层（无 ffprobe）、发现只到静态链接提取（无 JS 渲染）。接口签名与源码事实已逐条核对并修正（§13），可直接作为下一步编码的依据。

**本轮仅设计与核对，未改代码、未构建、未安装。**
