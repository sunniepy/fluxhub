# FluxHub 网络直播源爬取 · 全面优化设计（集大成）· 2026-12-17

> 状态：**设计稿，未编码、未构建、未安装**。本轮只写文档，不改任何代码。
>
> 定位：本文是直播源爬取设计的**唯一权威版本（master）**，整合此前三份并补齐此前未系统覆盖的工程维度。三份前稿保留作推演记录，与本文冲突时以本文为准。
>
> | 前稿 | 贡献 | 本文处理 |
> | --- | --- | --- |
> | `design-source-plugin` | builtin 形态、Windows 不能侧载执行代码的硬约束 | 沿用（§2） |
> | `design-source-crawl-optimization` | 七段流水线、8 类源、命令契约、配置 schema、源码核对 A–Q | 吸收（§3–§6） |
> | `spec-probe-and-dedup` | 验效/去重函数级规格、核对 R–W | 吸收（§5） |
> | `design-source-crawl-v2` | 软质量评分、可信度分级、Overlay、健康持久化、并集、快照、核对 X–AD | 吸收（§4–§8） |
>
> 本文新增覆盖：**可靠性（原子发布/崩溃恢复）、安全（SSRF/正则/体积）、性能（线程与并发模型）、兼容性（配置版本化/三壳一致）、可观测（日志/报告分级 + 失效提醒分级）、UX 全流程**。

---

## 1. 目标、非目标与验收

### 1.1 目标

把"爬取网络各种源"做成成熟软件那种 **发现 → 采集 → 验效 → 择优 → 发布 → 可回滚** 的完整链路，且长期稳定、安全、可控。

### 1.2 非目标（明确不做，避免范围蔓延）

- 真·码率/分辨率/帧率探测（无 ffprobe、无进程运行时、`HttpResponse` 无响应头）——用软质量评分替代，不假装 L2。
- JS 渲染页 / 通用网页爬虫（Windows 无 QuickJS、无 ProcessAdapter）。
- 侧载 `.fxp` 可执行爬取代码（安装器 `installer.rs:292` 只放行 builtin）。
- 周期后台定时刷新（不设周期定时器；保留手动为主 + 启动刷新可选且默认关，见 §4.6；健康 TTL 只是跳过探活，不是调度器）。
- 多条源列表管理（用户已明确不做；Overlay 是单列表上的编辑层，不翻案）。
- 多级 EPG 模糊匹配（复用现有 `tvg-id` 精确对齐；置信度复核属独立项目）。
- 系统级通知（不申请 `core:notification`、不用 OS toast；失效提醒只在应用内，见 §6.5）。

### 1.3 验收判据

功能：8 类源可发现，勾选后一键产出可用播放列表；质量：坏源/错误页/占位源不进主线路；可靠：坏下载不覆盖旧列表、可一键回滚；安全：内网地址与 ReDoS 被挡；性能：更新时不卡 UI；兼容：三壳命令/事件语义一致；可观测：每一步有进度与报告。

---

## 2. 形态与硬约束（沿用前稿，逐条核对）

| 事实 | 位置 | 设计结论 |
| --- | --- | --- |
| QuickJS 仅 unix，非 unix 返回 `E_SCRIPT_RUNTIME` | `kernel/script.rs` `#[cfg(not(unix))]` | 爬取规则是**配置数据**（正则/关键词/优先级），不是脚本 |
| 无 `ProcessAdapter`，安装器只放行 `runtime=builtin` | `installer.rs:292` | 内置 builtin 插件，代码编进二进制 |
| `SourceTransport::fetch(&mut self,&HttpRequest)->Result<HttpResponse,TransportError>` 是唯一网络缝 | `seam/source.rs:88-90` | 插件内无 socket，网络由壳体注入 |
| `HttpResponse{status:u16, body:String}` 无响应头 | `source.rs:68-72` | 无码率/Content-Length；gzip 必须走字节入口，不能塞 `body:String` |
| `PLUGIN_CONFIG_MAX_BYTES = 32 KiB` | `host_api.rs:1560`，`:1628` 按 `text.len()` 拒收 | 大列表/大别名表不进配置（§11 体积治理） |
| `host_command` 是 `#[tauri::command(async)]` | `windows-shell/src/main.rs:53` | 长任务在线程池，不阻塞 UI——更新链路可放心做重活 |
| storage 有 `PRAGMA user_version` 迁移 | `storage.rs:7,70,155-170` | 配置 schema 可版本化演进（§7.1） |
| `elog!` 写 `<state_dir>/boot.log`，1 MiB 轮转 | `lib.rs:33,48` | 爬取链路复用同一日志通道（§9.3） |

**关键推论**：爬取 = builtin Rust 纯函数 + 壳体注入网络出口；`net_transport` 必须**双入口**（§3.2）。

---

## 3. 总体架构

### 3.1 七段流水线（唯一权威版）

```
[1 发现 Discovery] 8 类源 → 候选清单（不发布），按可信度分级（§4.2）
[2 采集 Fetch]     net_transport::fetch（文本）/ download_bytes（字节，仅 EPG）
[3 解析 Parse]     playlist::from_bytes（16 MiB，不解压 gzip）
[4 归一 Normalize] channel_key（别名表+正则）→ 分组/清洗/质量标记剥离
[5 验效 Probe]     软质量评分：内容嗅探 + 延迟分档 + Host 缓存（§5）
[6 择优 Merge]     频道并集 + 每频道 content_ok→tier→latency→priority 择优（§4.5）
[7 发布 Publish]   Overlay 重放（§4.3）→ 原子写播放列表（§6.1）→ 好快照（§6.4）
```
验效在归一后、择优前——归一后才知道哪些 URL 属于同一频道，避免重复探。

### 3.2 网络出口：net_transport 双入口（不可合并）

| 入口 | 签名 | 服务 | 载荷 |
| --- | --- | --- | --- |
| ① 字节下载 | `download_bytes(url,limits)->Result<Vec<u8>,String>` | EPG 地址导入 | 原始 gzip 字节交内核按魔数解压 |
| ② `SourceTransport` | `fetch(&HttpRequest)->Result<HttpResponse,TransportError>` | 爬取/发现/探活 | 文本 `body:String`（Range 首字节 `from_utf8_lossy`） |

**为何分家**：gzip 字节经 `body:String` 的 UTF-8 转换会破坏 `1f 8b` 魔数 → 内核 `epg_import_bytes` 解压失败 → **51zmt 断链**。

**epg_fetch 抽取时必留的 5 处行为**（`epg_fetch.rs` 实测）：`REDIRECT_POLICY_ALWAYS` 跟随 301（:160-170）、`AUTOMATIC_PROXY`（:128）、返回 `Vec<u8>`（:120,196-211）、`WinHttpSetTimeouts(6000,10000,10000,20000)`（:137）、`status==200` 才放行（:192-194）；UA `FluxHub/1.0`（:121）。抽完重跑 ignored 测试 `fetch_real_epg_is_gzip`（:276-289）作唯一回归门禁。

**双入口硬约束（落地不可违背，违反即 51zmt 断链或爬取失真）**：

1. **入口不可互换**：`download_bytes` 只服务 EPG 导入，`fetch` 只服务爬取/发现/探活。禁止用 `fetch` 下 EPG（gzip 字节会过 `body:String` 被 UTF-8 转换破坏 `1f 8b` 魔数）；禁止用 `download_bytes` 做爬取（爬取需要 `HttpRequest` 的 method/range/结构，字节入口不提供）。两入口是不同函数、不同载荷，不是同一函数的两个参数档。
2. **`body:String` 永不承载压缩字节**：`fetch` 侧只产 UTF-8 文本；首字节嗅探用 `from_utf8_lossy` 且仅取首字节（§5.2），不做整份字节往返。任何 gzip 响应必须在壳体按魔数识别、走字节入口，绝不经过 `body:String`。
3. **共用底座、不共用载荷**：两入口共用同一套 WinHTTP 底座（redirect / proxy / timeout / UA）；但 EPG 入口的 5 处行为（见上）是硬约束，重构 `epg_fetch` 换用 `download_bytes` 时原样保留，不得为复用而改写其中任何一处。
4. **体积 / 解压上限各归各**：EPG 字节受 `EPG_MAX_RAW_BYTES=32 MiB` + `GzDecoder.take(MAX+1)` 约束（§8.2）；爬取文本受 `playlist::from_bytes` 16 MiB 约束且**不解压 gzip**（`fetch` 已转文本，魔数已不在）。两入口上限不可串用，`.take()` 不可省。
5. **SSRF 门禁同源**：两入口都在请求前过同一套 SSRF 校验（§8.1）；入口不同不改变门禁口径（只留 http/https、拒私网/回环等）。
6. **唯一验收点**：以本段末的 ignored 测试 `fetch_real_epg_is_gzip`（:276-289）为"两入口未被合并"的唯一回归门禁——重构后必须重跑，确认 gzip 魔数与 51zmt 真链未断。

### 3.3 双链路边界

| 链路 | 走什么 | 产出 | 本文管辖 |
| --- | --- | --- | --- |
| 直播源播放列表 | `m3u_import` → `PlaylistImport.svelte` → `playlistModel` | `shell::playlist::Playlist`（前端 `PlaylistImportResult`） | **是**（爬取产出同结构） |
| 点播源插件 | `SourceProvider` 六方法 → `source_item` 表 | `SourcePage` | 否（另见 `design-vod-source-crawl`） |

发布入口复用 `m3u_admission` → `m3u_import` → `playlist::from_bytes`（`host_api.rs:1899-1939`），不另造解析。

---

## 4. 功能广度（8 类源 + 可信度 + 编辑 + 并集）

### 4.1 源类型矩阵

**边界先行：输入 8 类 ≠ 输出 8 份。** 下表 8 种 `kind` 是**发现层的输入格式**（同一份列表可从其中任意几类源抓取），不是 8 种产物。无论输入来自几类源、几个地址，最终产物永远只有**一份**聚合后的播放列表（§4.5/§4.6）——多源只是这份列表的频道/线路来源，不构成"多条源列表"（后者用户已明确不做，§1.2）。`kind` 字段仅用于选择解析/提取策略，解析后统一归一为 `SourceItem` 进入同一条流水线（§3.1）。

| kind | 识别 | 处理 | 可信度 |
| --- | --- | --- | --- |
| `m3u` | `#EXTM3U` 起始 | `from_bytes` 直解 | High |
| `m3u_gz` | `.m3u.gz` 或魔数 | 壳体解压成文本再解 | High |
| `txt` | `频道名,URL` + `#genre#` 分组行 | 按行构造 Channel | High |
| `subscribe_json` | JSON 含 `version`+`liveSources` | 展开子源，epg 字段注册 EPG 源 | High |
| `tvbox` | JSON 含 `sites`/`urls` | 挑可播接口，`type:3` Spider 跳过 | Medium |
| `github` | GitHub 仓库/目录 URL | raw/api/proxy/mirror 取 `.m3u` | High |
| `page` | HTML 聚合页 | 声明式正则提取 m3u/m3u8 链接 | Low |
| `epg_hint` | 头行 `x-tvg-url`/`url-tvg` | 新增解析提 URL 注册 EPG（需用户开启） | Low |

现状事实：`has_extm3u_header` 只"容忍"头属性、不提取其值——`epg_hint` 是新增解析。`iptv_cn.txt` 是逗号分隔非裸 URL（核对 P）。

### 4.2 来源可信度分级（发现层）

`SourceTrust{High,Medium,Low}` 写进 `SourceCandidate`；High 默认勾选、Medium/Low 默认不勾选，前端显示来源标签与徽标。反垃圾：候选过 `normalize_url` 去重、`blockHosts[]` 过滤、只留 http/https（拒 `file:`/`javascript:`）、单发现器提取上限 `maxPerDiscover`（默认 100）。

### 4.3 人工编辑 Overlay

事实：`playlistSession.ts:1-8` 注释"会话级、不落盘"，`settingsStore` 仅 `playlist.recents`（:67-68）——无人工编辑落点。

```rust
struct ChannelEdit { key: String, renamed: Option<String>, hidden: bool, pinned: bool, group: Option<String> }
```
存 `SourceConfig.channelEdits`，按 `channel_key` 匹配（线路/源换了、频道身份不变则编辑仍在）。刷新产出后重放：hidden 移除、renamed 覆盖标题、group 覆盖、pinned 置顶。删除频道的编辑项保留一个周期后清理（软删除）。复用 `plugin_config_set` 写入，不扩命令。

### 4.4 采信状态机

`active → suspect（单次失败/failCode）→ frozen（连续 N 次，TTL 到期自动解冻）`；`dismissed`（用户删，永不自动加回，以 `config.dismissed[]` 为准）；`removed`（上游消失，软删除保留一周期）。白名单跳过验效直接 active。**全部源失败才**保留旧列表（P7）。

### 4.5 频道并集语义（消除歧义）

发布产物 = **所有源频道并集 + 每频道保留 keepMaxV4/V6 条线路**，不是"选一个源为准"。每频道评分序：`content_ok → latency_tier → latency_ms → priority`；其余线路进 failover 链（数据先落，播放器后接）。单源失败只影响它独有的频道。报告加 `perSourceOnly`（依赖单一源的频道数，提示脆弱性）。

**8 类源 ≠ 8 份产物**：8 类是**输入格式**（发现层识别的源形态，§4.1），产物永远只有**一份**聚合后的播放列表。多源只是这份列表的频道/线路输入，不是"多条源列表"——后者用户已明确不做（§1.2）。

### 4.6 产物形态与刷新触发（定案）

**单列表 + 多源聚合 = 最佳取舍（本文定案）**。曾权衡"单列表 / 多列表"两案：多列表会带来切表、去重跨表、EPG 对齐多份、UI 复杂度陡增，而用户诉求本质是"从不同源凑出一份能看的列表"——单列表 + 多源聚合正好命中，且复用现有 `Playlist` 结构与导入链路（§3.3），零新增数据模型。Overlay（§4.3）是这份单列表上的编辑层，不翻案成多列表。

**刷新触发 = 手动为主 + 启动刷新可选（默认关）+ 12h TTL，无后台定时器（本文定案）**：

| 维度 | 定案 | 说明 |
| --- | --- | --- |
| 触发方式 | 手动 `source_refresh` 为主；**启动刷新做成可选项、默认关**（`refreshOnStart: false`） | 用户如需开机自动刷一次，在配置里显式打开；与 §1.2"不做后台定时刷新"不冲突：启动刷新是一次性事件、且默认不启用，不是周期循环 |
| 启动 TTL | `refreshOnStartTtlMs = 43200000`（12h） | 仅在 `refreshOnStart=true` 时生效：距上次成功刷新 <12h 则启动时不重复刷新（读 `health[].last_success_t`，失败不推进），避免每次开机都拉全量 |
| 后台定时 | **不做** | 无 timer、无 `core:notification`；健康 TTL 只跳过探活，不是调度器 |
| 失败处理 | 保留上一版好列表（§6.1/P7） | 刷新失败不覆盖、不清空，报告条呈现原因 |

配置 Schema 加 `refreshOnStart: false`（默认关）与 `refreshOnStartTtlMs: 43200000`（见 §11），5 条启动刷新判定规则见 §11 校验说明。启动刷新走 `source_refresh` 同一条链路，不另造命令。

---

## 5. 结果质量（验效 + 去重，函数级）

### 5.1 验效锚点（逐字对齐，不改契约）

`HttpMethod` 只有 `Get`/`Post`（无 HEAD）→ 探活用 `GET + Range: bytes=0-0`。`probe_one(transport,&url,&cfg,now)` 经 `HttpRequest::get(url).with_header("Range","bytes=0-0").with_header("User-Agent",...)`；壳体把首块 `from_utf8_lossy` 填 body，内核只看 `status`+长度。错误码用 `SourceError::code()` 9 个 code（Timeout→`E_SOURCE_TIMEOUT`，Network/Http→`E_SOURCE_NETWORK`）。

### 5.2 软质量评分（在二元通断之上）

```rust
enum ContentHint { M3u, Xmltv, HtmlError, Placeholder, Unknown }
fn sniff_content(body:&str, drop_patterns:&[String])->ContentHint  // 前 512 字符
enum LatencyTier { Fast, Normal, Slow }  // <500ms / <2000ms / 其余
fn latency_tier(ms:u64)->LatencyTier
```
`HtmlError`/`Xmltv`/`Placeholder` → `passed()=false`（即使 200）；`M3u`/`Unknown` → 维持 status+body 判定（**Unknown 不误杀**：Range 首字节可能落二进制/BOM）。阈值进 `config.probe.tiers`。

### 5.3 四层去重（各键不同、互不替代）

| 层 | 键 | 落点 |
| --- | --- | --- |
| ① 发现 | `normalize_url(candidate.url)` | candidates 去重 |
| ② 用户覆盖 | `normalize_url` 对照 `dismissed[]` | 跳过删过的源 |
| ③ 验效 | `host_key(url)`（host+非默认端口） | 内存缓存，避免重复探 |
| ④ 发布 | `channel_key(item)` + 线路择优 | Playlist.items |

`normalize_url` 9 条规则：trim、scheme/host 小写、去默认端口、去 fragment、query 排序、去跟踪参数（utm_*/fbclid/gclid）、百分号大写、不去尾斜杠、不 DNS。`channel_key`：`id` 非空且非 `m3u-` 前缀 → `tvg:`+id；否则 `name:`+`canon(title)`——因 `tvg-id` 与 fallback 哈希都在 `SourceItem.id`（`core_m3u.rs:102,107-109`）。幂等横贯四层。

### 5.4 防限流三件套

Host 级缓存（复用一次探活）、只探将被选中的候选（≤`perChannelMax`）、并发上限+请求间隔进 `config.probe`。

---

## 6. 可靠性（新增系统覆盖）

### 6.1 原子发布

播放列表写入采用**临时文件 + rename** 的原子替换（与 `plugin_config_save` 的 upsert 事务同一原则），杜绝"写一半崩溃 → 半截列表"。发布顺序：先在内存构好完整 `Playlist` → Overlay 重放 → 序列化 → 原子写会话/快照 → 最后更新前端 store。任一步失败保留上一版。

### 6.2 崩溃恢复

- 每次 `source_refresh` 开始写一条 `boot.log`（`elog!`）：任务 id、源数、阶段；
- 好快照（§6.4）是恢复锚点：进程启动时若检测到上次任务未正常结束（日志有 start 无 done），UI 提示"上次更新未完成，是否回滚到上次好列表"；
- 验效/去重纯函数无副作用，崩溃后重跑安全。

### 6.3 健康状态持久化与防抖

```rust
struct HealthEntry {
  h: u64,            // fxhash(normalize_url)
  s: u8,             // 0=active 1=suspect 2=frozen 3=dismissed
  n: u8,             // 连续失败次数（饱和 255）
  t: u64,            // 最后检查/探活时间（epoch 秒）——服务 frozen 判定（§6.3）
  last_success_t: u64, // 最后成功刷新时间（epoch 秒）——服务启动刷新 TTL 判定（§11 规则 3）
  notified: u8,      // 失效提醒等级 0=未提醒 1=L1 已提醒 2=L2 已提醒（§6.5）
}
```
`s/n/t` 三字段沿用 v2 §4.2（fxhash 内核已自实现 `core_m3u.rs:122`，无新依赖）。

两个新增字段各有单一职责、不可混用（修复早期两处逻辑漏洞，见 §11 规则 3/4）：

- `notified`（u8）：失效提醒的"只提醒一次"真值，**级别与确认态合并进这一个 u8**（0 未提醒 / 1 L1 / 2 L2），不再单加 `ack`/`level`；
- `last_success_t`（u64）：只在刷新**成功**时推进，`t` 在每次检查/探活时推进。分开的原因是——若失败也推进 `t`，启动刷新会把失败尝试误判成"刚刷过"而跳过、坏列表一直不重试（漏洞 B）；启动 TTL 只读 `last_success_t`（规则 3），frozen 只读 `t`（规则 4），两个阈值（12h/24h）不再共用同一时间戳（漏洞 A）。

约 33 B/条，600 条≈20 KiB，仍在 32 KiB 内。⚠️ schema 因此升至 `version: 2`；旧配置缺 `last_success_t`/`notified` 时按默认补齐（`last_success_t=0` → 视为从未成功 → 允许刷新，`notified=0`），见 §7.1。

存 `SourceConfig.health`。启动载入内存；`frozen` 且 `now-t < freezeTtlMs`（默认 24h）→ 跳过拉取/探活，重启不抖；TTL 到期解冻重试；`dismissed` 永久跳过但以 `config.dismissed[]` 为准（避免双真值）。**`notified` 的写入只在后端判定失效时发生，清理由用户确认动作（`source_alert_ack`）完成**，见 §6.5。

### 6.4 好数据文件快照

32 KiB 装不下列表 → 写 `%LOCALAPPDATA%\fluxhub\snapshots\source-last-good.m3u`（原子写）。`source_rollback{pluginId}`（内核层，第 7 条命令）：读快照 → `playlist::from_bytes` → 发布。只留最后一份，不堆叠。

### 6.5 失效提醒：分级 + 浮层/徽标双路径

**分级（按损害程度，默认静默优先）**

| 级别 | 触发条件 | 提醒行为 | 列表处理 |
| --- | --- | --- | --- |
| L0 | 失效源有备用线路覆盖其全部频道 | **静默**：不弹浮层、不亮徽标，仅写 `health.s` | 正常发布（并集已吸收） |
| L1 | 手动确认的源整源失效，且含 `perSourceOnly` 独有频道 | **OSD 浮层一次 + 源管理页徽标常驻** | 保留该源旧线路（failover 链） |
| L2 | `failed == sources.length`（全源失败） | **强提醒**：浮层置顶 + 徽标升级 + 报告条红色 | 保留上一版好列表（§6.1/P7） |

L0 静默是关键——大多数源失效都被并集里的备用线路吸收，不该打扰用户。L1 才升级为可见提醒，L2 才强提醒。判定在后端完成（`source_iptv.rs` 刷新末尾），依据报告中 `perSourceOnly` 与 `failed/sources` 计数（§9.2），前端不做判定、只消费。

**双路径：浮层是瞬时通知，徽标是持久真值（不可混为一谈）**

现有 `osd` store（`remote.ts:26`）是**内存态 toast**：`RemoteOsd.svelte` 用 `$effect` 跟随，2.2s 后 `visible=false`（`:25-28`），不落盘、页面读不到。若把提醒状态挂在浮层上，"弹完即消失"会让用户切到源管理页时看不到任何痕迹。因此：

| 消费端 | 数据来源 | 寿命 | 职责 |
| --- | --- | --- | --- |
| OSD 浮层 | `source:alert` 事件 → `osd.show()` | 瞬时（随组件 $effect 2.2s，App 级挂载 `App.svelte:948`） | 当下响一次 |
| 页面徽标 | `SourceConfig.health[].notified` 派生 | 持久（落盘，跨页面开关/重启） | 之后一直可查 |

**三条刷新路径（覆盖"浮层弹时页面没开"）——这是"浮层弹完页面怎么刷新"的完整答案：**

1. **真值落盘**：后端判定 L1/L2 时写 `health[].notified = 1|2` 并持久化（`source_config_set` 同一事务），再发 `source:alert{level, sourceIds}` 事件。
2. **页面 mount 重建**：`SourceManager.svelte` 在 `onMount` 调 `source_config_get`，从 `health[].notified` 派生徽标——覆盖"刷新发生时用户在播放页、源管理页没打开、事件错过"的情形。
3. **页面开着时旁路更新**：`source:alert` 进入 App 级 `onNativeEvent` 分支（`remote.ts:171` / `App.svelte:437` 那类挂载点，不在页面组件内），做两件事——① `osd.show()` 弹浮层（一次）；② **回源** `source_config_get` 重新拉配置 → `sourceConfig.set()` → 徽标由 `$derived` 重算。**不直接写 store 里的 notified**，避免与后端真值形成两处真值（沿用 settingsSync"不建真值"边界，frontend-backend §2.1）。

**"一次"语义与清理**：
- `notified != 0` 时后端不再发 `source:alert` 事件 → 浮层只弹一次，符合此前定案"OSD + 徽标一次"；
- 徽标常驻直到用户确认：确认动作走第 8 条命令 `source_alert_ack{pluginId, sourceId?}`（入参见 §10），后端把对应 `health[].notified` 清零并落盘 → 徽标消失；
- App 重启后从配置重建徽标；若源已恢复（`health.s=0`）也应清 `notified`，避免陈旧徽标。

**明确不做**：不引入系统级通知（不申请 `core:notification` 权限、不用 OS toast）；提醒只在应用内（浮层 + 页面徽标 + 报告条）。三条路径都不新增前端依赖、不新增事件通道（复用 `NativeEvent{topic,payload}` 统一通道，frontend-backend §2.3）。

---

## 7. 兼容性（新增系统覆盖）

### 7.1 配置 schema 版本化

`SourceConfig` 带 `version: u32`（当前 **2**；v1→v2 因 `health[]` 新增 `last_success_t`/`notified`，§6.3/§11）。`source_config_get` 读到旧版或缺字段时，按默认值补齐并标 `migrated:true`，**不破坏已有配置**（已是 `true`/非空的值原样保留，不会被默认值覆盖——故旧配置里即便残留 `refreshOnStart:true` 也不会被默认关抹掉）。复用 storage 的 `user_version` 迁移思路（`storage.rs:155-170`），但配置内部版本在命令层做（不改 DB schema，避免动 `user_version`）。字段增删一律"加可选字段 + 默认"，不重命名/删字段。v1→v2 补默认：`last_success_t=0`（视为从未成功刷新，启动 TTL 不跳过）、`notified=0`（未提醒）、`refreshOnStart=false`（默认关，缺字段时）；`t/s/n/h` 等旧字段原值保留。

### 7.2 三壳语义一致（命令按"是否联网"分层，见 §10）

- **内核层**（进 `SHARED_COMMANDS` + `dispatch_shared`）：`source_config_get/set`、`source_candidate_dismiss`、`source_rollback`、`source_refresh_pause/resume`、`source_alert_ack`——纯配置/快照/标志/确认，零网络 I/O，三壳共用同一份实现，`host_contract_gate` 门禁逐字段核对一致。
- **壳侧层**（各壳 `host_command` 的 match 分支，与 `epg_fetch` 同构）：`source_discover`、`source_refresh`——必须联网，网络由壳体注入的 `SourceTransport`（`seam/source.rs:88`）提供。`dispatch_shared` 签名只带 `HostShell` 枚举（`host_api.rs:2411`），不带 transport，联网命令不进共享层。
- 事件 `source:progress/loaded/error/alert` 全进统一 `NativeEvent` 通道（frontend-backend §2.3），`stage` 覆盖 `discover/fetch/sniff/probe/merge/overlay/publish`。前端 bridge mock 对 `source_refresh` 明确报错，不伪造成功。

**为何不把 8 条全塞进内核**：共享层无 HTTP 客户端，`epg_fetch` 因"下载能力属于平台"留在壳侧（`main.rs:66-68`）已是先例；强行给 `dispatch_shared` 加 transport 参数会波及三壳调用点与门禁测试。分层后纯逻辑仍受门禁覆盖，联网能力各壳自给。此决策为本文定案。

### 7.3 与既有数据的边界

不新增数据库表；配置进 `plugin_config`、健康/编辑进配置、快照是文件、验效明细在内存。播放列表仍是单列表+最近导入 5 条（`rememberPlaylist` 复用，`playlistSession.ts:59`）。EPG 只读消费，订阅提示需用户开启才触发 `epg_fetch`，不覆盖已导入节目单。

---

## 8. 安全（新增系统覆盖）

### 8.1 SSRF 防护（默认拒绝内网）

发现/采集/探活的所有 URL 经统一 `is_public_url(url)` 门禁：

```
scheme ∈ {http,https}；host 非 localhost/127.0.0.0/8/10.0.0.0/8/172.16-31/192.168/169.254/::1/fc00::/fe80::
拒绝 userinfo（user:pass@host）；拒绝非默认端口指向内网
重定向每一跳都重新校验（防 301 到内网）
默认拒绝；自部署用户可在配置里显式开 allowPrivate（借鉴 LibreTV `LIVE_ALLOW_PRIVATE`）
```
入口：`net_transport` 在发请求前校验，`SourceCandidate` 在发现时预校验一次（双保险）。

### 8.2 体积与解压炸弹

沿用 EPG 的 `EPG_MAX_RAW_BYTES=32 MiB` / `EPG_MAX_XML_BYTES=64 MiB` + `flate2 ... .take(MAX+1)` 防炸弹模式（`host_api.rs:1946-2018`）；爬取侧 M3U 走 `playlist::from_bytes` 的 `MAX_BYTES=16 MiB`（`playlist.rs:90,130`）。gzip 解压必须限输出上限，不能无限读。

### 8.3 正则 ReDoS / 配置拒收

`extractRules`/`aliasRegex`/`blockHosts` 中的正则在 `source_config_set` 保存时**先编译校验**，失败整份拒收（不落库）；限制单条正则长度与总条数，防回溯爆炸。UA 用固定 `FluxHub/0.6`（EPG 保持 `FluxHub/1.0`，不混用）。

### 8.4 合规底线

不内置任何盗版/侵权源；只处理用户显式配置的公开源；不提供通用网页爬虫；隐私模式（爬取在本地完成，不外传）。

---

## 9. 性能与可观测（新增系统覆盖）

### 9.1 线程与并发模型

`host_command` 已是 `#[tauri::command(async)]`（`main.rs:53`）→ `source_discover`/`source_refresh` 跑在 Tauri 异步运行时线程池，**不阻塞 UI 线程**，更新时界面可继续操作。探活用 `concurrency`（1..16）信号量 + `intervalMs` 同 host 节流；禁用并发时退化为串行便于单测。长任务支持 `source_refresh_pause/resume`，暂停状态存 `RefreshRuntime`，从当前源索引继续（借鉴 iptv-api GUI）。

### 9.2 结构化报告

```
discovered/fetched/failed, items/groups, matchedEpg,
probed/probePassed/contentRejected, frozen/dismissed/hiddenByEdits,
perSourceOnly, sources[{url,kind,ok,count,latencyMs,error}], elapsedMs
```
前端结果条：成功/失败/冻结/跳过计数 + 每条失败原因 + 可展开候选清单 + 一键回滚/重试/Reset 解卡。

### 9.3 日志分级

复用 `elog!` → `boot.log`（1 MiB 轮转，`lib.rs:33`）。爬取链路按级别记：任务 start/done（info）、单源失败与错误码（warn）、配置拒收/权限拒绝（error）。`source:progress` 事件给前端实时进度，日志给事后诊断，二者互补。

---

## 10. 命令与事件契约（8 条命令，唯一权威版）

| 命令 | 层级 | 入参 | 返回 | 语义 |
| --- | --- | --- | --- | --- |
| `source_config_get` | 内核 | `{pluginId}` | `{config, found, migrated}` | 读配置，旧版补齐默认值 |
| `source_config_set` | 内核 | `{pluginId, config}` | `{saved, bytes}` | 校验（正则/上限）后只写，不拉取 |
| `source_discover` | 壳侧 | `{pluginId}` | `{candidates[], dismissed[]}` | 只发现不发布，候选带 trust/来源标签 |
| `source_refresh` | 壳侧 | `{pluginId, selectedUrls?}` | §9.2 报告 | 七段流水线 → Overlay → 原子发布 → 快照 |
| `source_refresh_pause` / `resume` | 内核 | `{pluginId}` | `{paused}` | 长任务暂停/继续（读内核共享的 RefreshRuntime 单例） |
| `source_candidate_dismiss` | 内核 | `{pluginId, url}` | `{dismissed:true}` | 写 dismissed，发现时跳过（二次确认） |
| `source_rollback` | 内核 | `{pluginId}` | `Playlist` | 从好快照回滚（二次确认） |
| `source_alert_ack` | 内核 | `{pluginId, sourceId?}` | `{notified:0}` | 确认失效提醒：清 `health[].notified` 并落盘（§6.5） |

"层级"列：内核 = 进 `SHARED_COMMANDS`/`dispatch_shared`（三壳门禁覆盖）；壳侧 = 各壳 `host_command` match 分支、注入 transport（`epg_fetch` 同构）。共 8 条（内核 6 + 壳侧 2）；`source_alert_ack` 不联网，故在内核。

事件：`source:progress{plugin,stage,done,total}` / `source:loaded` / `source:error` / `source:alert{level, sourceIds}`（`SourceEvent` 新增 `Progress`、`Alert` 两个变体，`source.rs:284-287` 现仅 2 变体）。全部进统一 `NativeEvent` 通道 + 三壳门禁。

---

## 11. 配置 Schema（唯一权威版）

```jsonc
{
  "version": 2,
  "discovery": [
    { "id":"sub1","kind":"subscribe_json","url":"https://…","enabled":true },
    { "id":"pg1","kind":"page","url":"https://…","extractRules":["https?://[^\\s\"']+\\.m3u8?"],"enabled":false }
  ],
  "sources": [ { "id":"zbds","url":"https://…","kind":"m3u","priority":0,"enabled":true,"whitelist":false } ],
  "dismissed": [], "blockHosts": [], "allowPrivate": false,
  "aliases": {}, "aliasRegex": [],
  "channelEdits": [],
  "health": [ { "h":18446744073,"s":0,"n":0,"t":1765953600,"last_success_t":1765953600,"notified":0 } ],
  "normalize": { "keepMaxV4":3,"keepMaxV6":2,"dropGroups":[],"dropPatterns":["无信号","广告"],"groupOrder":[] },
  "probe": { "enabled":true,"level":"L1","contentSniff":true,"tiers":[500,2000],
             "perChannelMax":5,"hostCacheTtlMs":300000,"concurrency":4,"intervalMs":200,
             "failCodes":[403,404,502,503],"frozenAfter":3,"freezeTtlMs":86400000 },
  "epgAlign": { "enabled":true,"useSubscriptionHint":false,"logoTemplate":"https://live.fanmingming.cn/tv/{}.png" },
  "refreshOnStart": false, "refreshOnStartTtlMs": 43200000,
  "limits": { "maxBytesPerSource":33554432,"timeoutMs":15000,"userAgent":"FluxHub/0.6",
              "maxPerDiscover":100 }
}
```
校验：正则编译失败整份拒收；priority 0..100、keepMaxV4/V6 1..10、perChannelMax 1..20、concurrency 1..16、failCodes 100..599、refreshOnStartTtlMs 60000..604800000（1 分钟..7 天，默认 43200000=12h）；序列化 ≤32 KiB（`host_api.rs:1628`）。体积治理：大别名表走"内置基线+配置增量"，大列表走文件快照，验效明细在内存（§7.3、§6.4）。`refreshOnStart`/`refreshOnStartTtlMs` 为 §4.6 启动刷新定案的落点，缺字段时按默认补齐（§7.1）。`health[]` 新增 `last_success_t`（成功才推进）与 `notified`（提醒等级），schema 升至 `version: 2`；旧配置升级按 §7.1 补默认——`last_success_t=0` 视为从未成功（允许刷新）、`notified=0` 视为未提醒，不覆盖已有字段。

**启动刷新 5 条判定规则（`refreshOnStart` 相关，按序短路，全部落在 `source_refresh` 同一链路）**：

1. **开关判定**：`refreshOnStart == false`（默认）→ 本次启动**不触发**，整段跳过；仅显式配置为 `true` 才进入后续判定。
2. **来源判定**：无 `enabled=true` 的源 / 发现器 → 跳过（没有可刷的输入）。
3. **TTL 判定**：距上次**成功**刷新 < `refreshOnStartTtlMs`（默认 12h）→ 跳过。读 `health[].last_success_t`（**不是** `t`）——失败不推进它，故不会把失败尝试误判成"刚刷过"而卡住不重试（修复漏洞 B）。旧配置缺此字段 = `0` → 视为从未成功 → **不跳过**（允许刷新）。
4. **健康冻结判定**：常规探活中源处于 `frozen` 且 `now-t < freezeTtlMs`（§6.3）→ 跳过该源探活。**启动刷新这一次豁免 frozen**——它是一次性轻量刷新，不该被 24h 冻结挡住；这样规则 3（12h）与规则 4（24h）不再共用 `t`、无矛盾窗口（修复漏洞 A）。
5. **失败保留判定**：任一环节失败 → 不覆盖、不清空，保留上一版好列表（§6.1/P7），报告条呈现原因；`health.t` 记本次检查、`health.n/s` 记失败，但 **`last_success_t` 不推进**，供下次启动继续重试。

5 条均不引入定时器与系统通知（§1.2）。时间戳分工：`t` 服务 frozen（规则 4）、`last_success_t` 服务启动 TTL（规则 3），互不串用（§6.3）。

---

## 12. 改动清单（文件级，本轮不执行）

| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/plugins/source_iptv.rs`（新建） | 发现器、七段流水线纯函数、可信度、软评分、去重、Overlay、状态机、健康、并集、`SourceProvider::list()` |
| `src-tauri/src/plugins/mod.rs` | 注册 builtin 插件 |
| `src-tauri/src/seam/source.rs` | `SourceEvent` 加 `Progress`、`Alert`；不改 `SourceTransport` |
| `src-tauri/src/shell/host_api.rs` | 内核 6 命令（含 `source_alert_ack`）进 `SHARED_COMMANDS`+`dispatch_shared`；两条联网命令留壳侧；`HostReply.code` 可选字段；RefreshRuntime 单例；复用 `m3u_admission`；快照文件读写；配置版本兼容（v1→v2 补 `last_success_t`/`notified` 默认）；`health[].notified` 写入/清理、`health[].t` 每次检查推进、`last_success_t` 仅成功推进、启动刷新豁免 frozen |
| `windows-shell/src/main.rs` | 路由新命令（沿用 async），壳侧 2 命令（`source_discover`/`source_refresh`）进 match 分支、注入 transport；与现有 emit 通道合流 |
| `src-tauri/src/kernel/storage.rs` | 不改表结构（配置版本在命令层做） |
| `src-tauri/tests/host_contract_gate.rs` | 命令/事件/覆盖二次确认门禁 |
| `src-tauri/tests/source_probe_dedup.rs`（新建） | §5+§6 单测（验效 21、去重 14、可靠/安全 12） |
| `windows-shell/src/net_transport.rs`（新建） | 双入口共享 WinHTTP；SSRF 门禁；体积/解压上限 |
| `windows-shell/src/epg_fetch.rs` | 仅换 `download_bytes`，保留 5 处行为，重跑 ignored 测试 |
| `src/lib/stores/sourceStore.ts`（新建） | 配置/发现/候选/刷新/暂停/编辑/回滚状态封装 + 失效徽标（`health[].notified` 派生、`onMount` 重建、`source:alert` 回源拉取） |
| `src/lib/stores/sourceModel.ts`（新建） | trust 徽标、报告格式化、`reason()`、提醒级别→文案/色映射等纯函数 |
| `src/lib/components/SourceManager.svelte`（新建） | 发现配置、候选勾选+可信度徽标、探活、编辑映射、报告条、回滚 + 失效徽标展示与确认（`source_alert_ack`） |
| `src/lib/stores/remote.ts` / `src/App.svelte` | `onNativeEvent` 加 `source:alert` 分支：`osd.show()` 浮层 + 回源刷新配置；浮层 App 级挂载已就位（`App.svelte:948`） |
| `src/App.svelte` + 左侧导航 | 挂载「源管理」入口 |
| `src/lib/bridge/index.ts` | mock 8 命令（含 `source_alert_ack`）；预览环境 `source_refresh` 报错 |
| `scripts/probe-windows-contract.mjs` | 命令名一致性静态断言 |
| `docs/change-note-2026-12-17.md` | 大改动 → 发布时升版本更新 |

### 12.1 构建配置改动清单（定案，逐文件核对源码）

**Cargo.toml × 3**

| 文件 | 结论 | 依据 |
| --- | --- | --- |
| `/Cargo.toml`（workspace 根） | **不改** | 只声明 workspace（`members=["src-tauri"]`、`exclude=["windows-shell"]`）+ release profile；新功能无 workspace 级依赖 |
| `src-tauri/Cargo.toml`（内核 `fluxhub`） | **不改** | 爬取是纯函数 + 配置数据；`fxhash` 内核已自实现（`core_m3u.rs:122`）、`flate2`/`sha2`/`encoding_rs`/`serde` 均在；正则编译校验放配置保存时，用 std 即可（见下） |
| `windows-shell/Cargo.toml`（壳） | **不改** | WinHTTP 已由 `windows-sys 0.61` 的 `Win32_Networking_WinHttp` feature 提供（`:26`）；`net_transport` 无需新依赖 |

**不新增依赖的核对**：本地 cargo 缓存已有 `regex 1.13.2` / `tokio 1.54.2`（离线可解析，不构成阻碍），但本设计仍**不新增**——正则校验/提取若要正则引擎再加 `regex`（届时加在 `src-tauri`，本地缓存可用）；并发限流用 std 信号量或现有运行时能力，不引 tokio 直依赖。属实现期可选项，非本定案必改。

**capabilities / 权限 × 2 + tauri.conf.json（全部不改）**

| 文件 | 结论 | 依据 |
| --- | --- | --- |
| `windows-shell/capabilities/main.json` | **不改** | 8 条 `source_*` 都不是独立 `#[tauri::command]`，全部走 `host_command` 单入口（`main.rs:54`），权限 `host-commands` 已覆盖；事件走 `core:event:default`（`core:default` 已含） |
| `windows-shell/permissions/fluxhub.toml` | **不改** | allow 列表只需等于 4 个真实 `#[tauri::command]`（`host_info`/`host_command`/`set_hit_regions`/`native_event_probe`），新功能不新增 Tauri command |
| `windows-shell/tauri.conf.json` | **不改** | CSP 不管 Rust 侧 WinHTTP 请求，前端不直接 fetch 外源；`img-src` 已含 http/https |

**版本同步（仅发布时）**：4 处 `0.6.29` → 新版本：`/Cargo.toml:9`、`src-tauri/Cargo.toml:3`、`windows-shell/Cargo.toml:17`、`tauri.conf.json:4`。属发布流程，非本功能依赖改动。

---

## 13. 测试计划（节选高频用例，完整用例随实现补齐）

| 类别 | 用例 | 预期 |
| --- | --- | --- |
| 发现 | 订阅 JSON / TVBox type:3 / GitHub 三策略 / 聚合页提取 | 展开/跳过/取到/去重 |
| 可信度 | High+Low 同批候选 | High 默认勾选，Low 不勾选 |
| 安全 | URL 指向 `127.0.0.1` / 重定向进内网 / `javascript:` | 全部拒绝（SSRF） |
| 安全 | Config 正则写 `[` | 整份拒收，不落库 |
| 质量 | HTML 错误页 200 / `<tv>` / 占位词 / BOM 首字节 | 前三个不通过，BOM 不误杀 |
| 质量 | 80/800/3000ms | Fast/Normal/Slow |
| 去重 | 大小写端口归一化 / query 重排 / 跟踪参数 | 规范串正确 |
| 去重 | fallback id 归名 / 幂等连点两次 | 同名合并、结果稳定 |
| 可靠 | 坏下载 HTML 错误页 / 全源失败 | 列表不变 |
| 可靠 | 原子写中途失败 / 崩溃后再启动 | 保留上一版 + 回滚提示 |
| 健康 | frozen 后重建 runtime / TTL 到期 | 跳过探活 / 解冻重试 |
| 启动刷新 | `refreshOnStart=false`（默认）开机 | 不触发，列表原样加载 |
| 启动刷新 | 开 `true` + 上次成功 <12h | 读 `last_success_t` → 跳过 |
| 启动刷新 | 上次失败（只推进 `t`）后开机 | `last_success_t` 未推进 → 仍允许刷新，不卡住 |
| 启动刷新 | 源 `frozen` 时开机 | 豁免 frozen，照常轻量刷新 |
| 兼容 | v1 旧 config 缺 `last_success_t`/`notified` | 补 0 → 视为从未成功→允许刷新 / 未提醒；已有值不覆盖 |
| 可控 | Overlay 改名/隐藏 / dismiss 后重新发现 | 编辑保留 / 源不再出现 |
| 回滚 | 好快照 → 改坏 → rollback | 恢复上次好列表 |
| 兼容 | 旧版 config 缺字段 | 补默认值，migrated=true |
| 性能 | 16 条待探 concurrency=4 | 在途 ≤4，UI 不卡 |
| 幂等 | 连点更新 2 次 | 列表不重复、报告稳定 |
| 提醒 | 失效源有备用线路（L0） | 静默，无浮层无徽标 |
| 提醒 | 手动确认源失效且含独有频道（L1） | 浮层一次 + 徽标常驻 |
| 提醒 | 全源失败（L2） | 强提醒 + 保留旧列表 |
| 提醒 | L1 已 `notified` 后再刷新 | 不再发 `source:alert`，浮层不重弹 |
| 提醒 | 浮层弹时源管理页未开，之后切过去 | mount 拉 config，徽标仍显示 |
| 提醒 | 用户点确认 / 源恢复 | `notified` 清零落盘，徽标消失 |
| 提醒 | App 重启后失效仍在 | 徽标重建、浮层不重弹 |

验证命令：`cargo test --offline --no-default-features --lib`、`--test host_contract_gate`、`npm run check`、`npm run probe:win`；发布前大改动流程出 MSI + 覆盖安装 + `explorer.exe` 启动验证，并重跑真实 51zmt 回归。

---

## 14. 路线图（供排期，非承诺）

| 阶段 | 内容 | 产物 |
| --- | --- | --- |
| M1 | `net_transport` 双入口 + SSRF + volume 防护 + EPG 5 行为回归 | 51zmt 不断，能拉一条 M3U |
| M2 | 发现层（8 类源 + 可信度 + 反垃圾） | `source_discover` 候选清单 |
| M3 | 归一 + 软评分 + 四层去重 + 状态机 + 并集纯函数 | 内核单测全绿 |
| M4 | 8 命令（按联网与否分层）+ 事件 + 三壳门禁 + 配置版本化 | host_contract_gate 通过 |
| M5 | 可靠层：健康持久化 + 原子发布 + 好快照 + 回滚 | 崩溃/坏源可恢复 |
| M6 | 前端源管理面板 + 编辑映射 + 报告条 + 二次确认 | UI 全流程走通 |
| M7 | 全量用例 + 按大改动发布 | 新版本 MSI + 覆盖安装 + 启动验证 |

---

## 15. 仍然做不到的（诚实边界）

1. 真码率/分辨率探测（无 ffprobe、无进程运行时、无响应头）——软评分只是排除坏内容+延迟分档。
2. JS 动态渲染页 / 通用爬虫（无 QuickJS、无进程运行时）。
3. 侧载 `.fxp` 可执行代码（安装器只放行 builtin）。
4. 周期后台定时刷新（沿用手动为主 + 启动刷新可选且默认关，§4.6；健康 TTL 非定时器）。
5. 播放器消费 failover 链（数据先落，播放端切换需代理/转码，超范围）。
6. 大别名表无限扩张（32 KiB 上限，内置基线+配置增量）。

---

## 16. 源码核对记录（整合 A–AD，本文新增 AE–AS）

前四份 A–AD（共 30 条）全部保留有效，冲突处以本文为准。本文新增核对：

| # | 本文声明 | 核对结果 | 依据 |
| --- | --- | --- | --- |
| AE | `host_command` 是 async，不阻塞 UI | ✅ `windows-shell/src/main.rs:53` `#[tauri::command(async)]`（注释说明同步会致播放超时） | §9.1 更新链路可跑线程池 |
| AF | boot.log 有 1 MiB 轮转 | ✅ `lib.rs:33,48` `elog!` 文件端、超限转 `boot.log.1` | §9.3 日志分级复用 |
| AG | storage 有 user_version 迁移 | ✅ `storage.rs:7,70,155-170` `PRAGMA user_version` 递增、禁破坏性改列 | §7.1 配置版本化参照 |
| AH | gzip 有 `.take()` 防炸弹 | ✅ `host_api.rs:2014` `GzDecoder::new(bytes).take(MAX+1)` | §8.2 爬取侧沿用 |
| AI | plugin_config 上限 32 KiB | ✅ `host_api.rs:1560` 定义、`:1628` 按 `text.len()` 拒收 | §11 体积治理 |
| AJ | `m3u_import` 两条入参通路（path/base64） | ✅ `host_api.rs:1911-1939`，发布入口 `m3u_admission` :1899 | §3.3 发布复用 |
| AK | `osd` 是内存态、2.2s 自动消失、不落盘 | ✅ `remote.ts:26,29-32`、`RemoteOsd.svelte:18-29`（`$effect` + `setTimeout 2200ms`） | §6.5 浮层不能当提醒真值 |
| AL | `onNativeEvent` 挂在 App 级、事件走统一通道 | ✅ `App.svelte:437,484`、`remote.ts:171`、`bridge/types.ts:29-32` | §6.5 浮层弹时页面未开也能收到 |
| AM | `dispatch_shared` 签名只带 `HostShell`，无网络缝 | ✅ `host_api.rs:2411` `fn(HostShell,&str,&Value)->Option<HostReply>`；`epg_fetch` 因"共享层无 HTTP 客户端"留壳侧 `main.rs:66-68` | §7.2 命令按联网与否分层 |
| AN | fxhash 内核已自实现，无 regex/新 hash 依赖 | ✅ `core_m3u.rs:107,122 fn fxhash`；本地 cargo 缓存有 `regex 1.13.2`/`tokio 1.54.2`（离线可解析，但本设计不新增） | §6.3 HealthEntry 不引新依赖 |
| AO | workspace 根只声明成员，Windows 壳是独立 crate | ✅ `/Cargo.toml:1-6` `members=["src-tauri"]`、`exclude=["windows-shell"]`；两壳各有独立 Cargo.lock | §12.1 Cargo.toml 不改 |
| AP | WinHTTP 已由 windows-sys feature 提供 | ✅ `windows-shell/Cargo.toml:26` features 含 `Win32_Networking_WinHttp` | §12.1 net_transport 无新依赖 |
| AQ | capabilities 权限只覆盖真实 `#[tauri::command]`；事件走 core:default | ✅ `permissions/fluxhub.toml:4-9` allow 4 命令；`capabilities/main.json:7-8` `core:default`+`host-commands` | §12.1 capabilities 不改 |
| AR | 双入口不可合并：EPG 走字节保 `1f 8b` 魔数、爬取走 `body:String` 文本 | ✅ `epg_fetch.rs:120,196-211 download()->Vec<u8>` + gzip 魔数解压；`source.rs:68-72` `HttpResponse{body:String}` 无字节载荷；ignored 测试 `fetch_real_epg_is_gzip` :276-289 | §3.2 双入口硬约束 |
| AS | 本次核对在 `src-tauri/src` 范围内未检索到 `source_*` 命令 / `HealthEntry` / `sourceConfig` / `last_success_t` 的定义，均为本设计规划新建；`SourceEvent`（`source.rs`）现仅 `Loaded`/`Error` 两变体 | ✅ 限定范围 grep `struct HealthEntry`/`health`/`source_config_get`/`refreshOnStart` 于 `src-tauri/src` 零命中（不等于绝对不存在，可能有别名/宏生成/其他壳侧实现）；`SourceEvent` 现仅 2 变体（行号随代码变动，故不写死） | §6.3/§10/§11 新增结构均为**设计稿规划、尚未编码**，不得视为已实现；核对记录只核对既有源码事实 |

**未改动源码**：本轮全部为只读核对 + 写本文档；未改代码、未构建、未安装。本文为直播源爬取的**唯一权威设计稿**，此前四份保留作推演记录。

---

## 17. 结论

全面优化把直播源爬取从"能用"升级为"完整、稳定、安全、可控"：

- **功能**（§4）：8 类源 + 可信度分级 + Overlay 编辑 + 频道并集；
- **质量**（§5）：软质量评分 + 四层去重 + 防限流；
- **可靠**（§6）：原子发布 + 崩溃恢复 + 健康持久化 + 好快照；
- **兼容/安全/性能/可观测**（§7–§9）：配置版本化、三壳一致（命令按联网与否分层）、SSRF、防炸弹、async 不卡 UI、进度与报告；
- **失效提醒**（§6.5）：L0 静默 / L1 一次 / L2 强提醒，OSD 浮层（瞬时）与页面徽标（持久落盘）双路径分离，`health[].notified` 防重复、确认即清，不引入系统通知。
- **取舍定案**（§4.5/§4.6）：单列表 + 多源聚合（8 类源是输入格式、产物一份列表）；手动为主 + 启动刷新可选且默认关 + 12h TTL（5 条判定规则见 §11）、无后台定时、失败保留旧列表。
- **启动刷新健壮性**（§6.3/§11）：`health` 时间戳分工（`t` 服务 frozen、`last_success_t` 服务启动 TTL，失败不推进后者），启动刷新豁免 frozen、旧配置缺字段视为从未成功即允许刷新——修复"失败卡住不重试"与"12h/24h 共用 t 矛盾"两处漏洞；schema 升至 v2，旧配置补默认不覆盖已有值。
- **构建配置**（§12.1）：3 个 Cargo.toml + 2 个权限文件 + tauri.conf.json 均不改；命令按联网与否分层；发布时 4 处版本号同步。

所有接口签名与源码逐字核对（§16，A–AS 共 45 条；其中 AS 明确标注新增结构均为待实现）。按用户规则这属于大改动，进入编码时走发布流程升版本。

**本轮仅设计与核对，未改代码、未构建、未安装。**
