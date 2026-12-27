# 点播源发现与爬取 · 设计稿（2026-12-17）

> 状态：**设计稿，未编码**。本轮只写文档，未改代码、未构建、未安装。
> 上游：`docs/design-source-crawl-optimization-2026-12-17.md`（直播源爬取）、`docs/spec-probe-and-dedup-2026-12-17.md`（验效/去重实现规格）。
> 形态已定：**内置 builtin 插件 + 配置驱动**，不做侧载 `.fxp`（Windows 执行链断裂，见 §2）。
>
> **【已被取代 / supersede】本稿的命令落点与播放链路以 `design/windows/vod.md` v0.2（2026-12-25）§5 为准**：
> - §5 的「7 条 `source_vod_*` 全部进 `SHARED_COMMANDS` + `dispatch_shared` / 三壳分发」**作废**——共享层无 HTTP 客户端，改为壳侧联网命令、仅 Windows 壳实现（vod.md §5.2 R1）；
> - `XtreamSource::search` 只搜 live，须改为 live/vod/series 三类（vod.md §5.2 R2）；
> - `PlayTarget.headers` 经 `play_open.headers` 透传（vod.md §5.2 R3）；分集经 `source_vod_resolve {target:{type:'episode'}}` 适配（R4）；
> - 本稿 §11-2「不做断点续播/观看历史」由 vod.md L1 观看记录/续播（P1）取代（R5）；
> - §5 的 `source_vod_config_get → {config, found}` 返回形状与真实 `plugin_config_get` 不符，以真实形状为准（vod.md §5.3）。
> 其余章节（§1–§4、§6、§7、§9、§10、§11 的架构与用例）仍有效。

---

## 0. 一句话结论

点播源的**解析底座已经现成**（`SourceProvider` 六方法 + Xtream/LibreTV 两个 builtin 插件），缺的是**三件东西**：命令入口、前端浏览页、配置驱动的源发现。本设计在不改 `SourceTransport` 契约、不引入外部运行时的前提下补齐这三件，验效与去重复用直播源规格的方法论但按剧集结构重写键规则。

---

## 1. 与直播源爬取的本质差异（为什么要单独设计）

| 维度 | 直播源爬取（已有设计） | 点播源爬取（本文） |
| --- | --- | --- |
| 数据形态 | 扁平频道列表 `m3u`/`txt` | **树形**：源 → 分类 → 剧集/影片 → 季 → 集 |
| 核心结构 | `SourceItem{id,title,url,group}` | `SourceMeta` + `Episode{season,number,url}` + `PlayTarget` |
| 身份键 | `channel_key`（tvg-id / 频道名） | **`series_key`**（源 ID + 媒体 ID）+ `episode_key`（季+集） |
| 验效对象 | 一条频道线路 | 一集的播放地址（且可能是时效 token，须现取） |
| 去重粒度 | 同频道多条线路择优 | 同剧集跨源合并、同集多线路择优 |
| 播放链路 | 直接 `play_open(url)` | 可能需 `resolve_play` 二次解析（token 刷新、取真实地址） |
| 爬取产物 | 覆盖播放列表 | 写入点播"片库"（新增内存投影，不进 m3u 播放列表） |

**关键**：点播不能复用直播的 `channel_key`/`normalize_url`/Range 探活规格（`spec-probe-and-dedup`），必须另立规则（§5、§6）。

---

## 2. 形态决策：内置 builtin，不侧载（源码事实）

| 事实 | 位置 | 结论 |
| --- | --- | --- |
| 现有点播插件就是内置的 | `plugins/mod.rs:81-85` `load_s4_sources()` 直接 `new` 注册 | 随软件发行，编译进二进制 |
| 安装器只放行 builtin | `kernel/installer.rs:292` `runtime != Runtime::Builtin` → `CommitDisabled` | `.fxp` 侧载进不了执行链 |
| QuickJS 宿主仅 unix | `plugins/s4_tvbox.rs:239-249` `#[cfg(not(unix))] call()` → `Incompatible("quickjs script host is unix-only")` | 侧载脚本插件在 Windows 不可用 |
| 无 process 运行时适配器 | 全仓库无 `ProcessAdapter` | `runtime=process` 无人认领 |
| `SourceTransport` 是唯一网络缝 | `seam/source.rs:87-90` | 网络走壳体，插件不自带 socket |
| `plugins/acme.xtream`、`acme.libretv` 清单 | 存在 `flux.plugin.json` | 只是元数据 / 市场展示，执行码是内置的 |

因此：**点播源爬取 = 内置 builtin 插件 + 可编辑配置**（存 `plugin_config`，32 KiB 上限，`host_api.rs:1560`）。侧载最多换配置/规则，换不了爬取代码。

---

## 3. 源码事实核对（本轮逐条只读核对，签名逐字对齐）

| # | 本文声明 | 核对结果 |
| --- | --- | --- |
| A | `SourceProvider` 六方法：`id/brand/list/search/get_stream/get_episodes/get_meta/resolve_play`，后五项默认 `Unsupported` / `resolve_play` 默认直连 | ✅ `seam/source.rs:315-336` |
| B | `SourceBrand{M3u,Xtream,TvBox,LibreTv,Local}`；`SourceKind{Live,Vod,Book,File}` | ✅ `source.rs:14-21`、`seam/mod.rs:29-34` |
| C | `SourceMeta{id,title,plot,year,poster,group,episode_count}`；`Episode{id,series_id,title,season,number,url,need_resolve}`；`PlayTarget{url,headers}` | ✅ `source.rs:139-160` |
| D | Xtream 已实现六方法，`list` 按分类前缀 `vod*`/`series*` 产出 `SourceKind::Vod`；`get_episodes` 走 `get_series_info` + `resolve_series` 按季分桶；`get_meta` 走 `get_vod_info` + `parse_meta`；`resolve_play` 对 `need_resolve` 取第一集真实地址 | ✅ `plugins/s4_sources.rs:285-336,224-272` |
| E | LibreTV 已实现 `list/search/resolve_play`；`resolve_play` 对时效 token 带 `Cache-Control:no-store` 现取并读 `url`/`play_url` | ✅ `s4_sources.rs:481-501` |
| F | `host_api` 的 `SHARED_COMMANDS` **无任何 `source_*` 命令**；六方法契约未被命令层暴露 | ✅ `host_api.rs:62-116`、`host_api.rs` 仅 2239/2303 处用 `BookSourceProvider`（book_open） |
| G | 前端组件无点播浏览页；`ChronoRail` 的「点播」只是四轨演示标签（`chronoModel.ts` `TRACK_ORDER`） | ✅ `src/lib/components/`、`src/lib/stores/chronoModel.ts` |
| H | `s4_tvbox` 在非 unix 上 `call()` 返回 `Incompatible`；QuickJS 宿主 `#[cfg(not(unix))]` 返回 `E_SCRIPT_RUNTIME` | ✅ `s4_tvbox.rs:239-249`、`kernel/script.rs` |
| I | 网络出口唯一 `SourceTransport::fetch(&mut self,&HttpRequest)->Result<HttpResponse,TransportError>`；`HttpResponse{status,body:String}` 无响应头 | ✅ `source.rs:87-90,68-72` |
| J | `HttpRequest::get/post/with_header`；`HttpMethod` 只有 `Get/Post`，**无 HEAD** | ✅ `source.rs:40-65` |
| K | `PLUGIN_CONFIG_MAX_BYTES = 32*1024`（32 KiB） | ✅ `host_api.rs:1560` |
| L | bridge mock 已有 `plugin_config_*` / `epg_*`，**无 `source_*`** | ✅ `bridge/index.ts:264-320` |
| M | WinHTTP 下载 `MAX_DOWNLOAD=32MiB`、超时 `6000/10000/10000/20000` | ✅ `epg_fetch.rs:26,137` |

---

## 4. 总体架构：配置驱动的"发现 → 入库 → 浏览 → 播放"

```
[配置] plugin_config(pluginId="com.acme.vodhub")
  └─ sources[]  源定义：{id, brand, baseUrl, key?, enabled, priority}
       ├─ brand=xtream  → XtreamSource（复用现有）
       └─ brand=libretv → LibreTvSource（复用现有）
  └─ discovery[] 发现器：给定 URL，展开出候选源（订阅 JSON / CMS 配置页）

[1 发现 source_vod_discover]  展开发现器 → 候选源清单（只发现不入库）
        ▼
[2 采集 source_vod_probe]  对每个候选源调 list() 取分类 + 首屏条目
        → 产出 SourceProbe{ id, brand, ok, categories, sampleCount, latencyMs }
        ▼
[3 入库 source_vod_commit]  用户勾选后写入片库内存投影（不落新表）
        ▼
[4 浏览 source_vod_list / search / detail / episodes]  复用六方法
        ▼
[5 播放 source_vod_resolve]  调 resolve_play() → PlayTarget → play_open
```

**不新建数据库表**：片库是进程内投影（`HashMap<pluginId, VodLibrary>`），配置存 `plugin_config`，播放列表/EPG 链路完全不动（沿用直播源设计的持久化边界）。

---

## 5. 命令契约（新增 7 条，全部进 SHARED_COMMANDS + dispatch_shared）

| 命令 | 入参 | 返回 | 语义 |
| --- | --- | --- | --- |
| `source_vod_config_get` | `{pluginId}` | `{config, found}` | 读 `plugin_config`；无配置返回内置默认 |
| `source_vod_config_set` | `{pluginId, config}` | `{saved, bytes}` | 只写配置，不触发发现；≤32 KiB |
| `source_vod_discover`（新） | `{pluginId}` | `{candidates[], dismissed[]}` | 展开 discovery → 候选源，只发现不入库；按 url 归一化去重、dismissed 跳过 |
| `source_vod_probe`（新） | `{pluginId, selectedIds?}` | `{probes[], elapsedMs}` | 对选中源调 `list()` 探活，产出分类数/样本数/延迟 |
| `source_vod_commit`（新） | `{pluginId, selectedIds}` | `{committed, libraries}` | 选中源写入内存片库投影；失败源不影响成功源 |
| `source_vod_list` | `{pluginId, sourceId?, category?, page}` | `SourcePage` JSON | 复用 `SourceProvider::list`，分类导航 |
| `source_vod_search` | `{pluginId, kw, page}` | `SourcePage` JSON | 复用 `search` |
| `source_vod_detail` | `{pluginId, sourceId, id}` | `{meta, episodes}` | 复用 `get_meta` + `get_episodes` |
| `source_vod_resolve` | `{pluginId, sourceId, item}` | `PlayTarget` JSON | 复用 `resolve_play`，供 `play_open` |

> 表中 `source_vod_config_*` 2 条 + discover/probe/commit 3 条 + list/search/detail/resolve 4 条 = 9 条；其中配置 2 条可复用现有 `plugin_config_get/set`（通过固定 pluginId），故**净新增 7 条**（discover/probe/commit/list/search/detail/resolve）。全部进共享命令表与三壳分发。

**错误语义**：沿用 `SourceError::code()` 9 个 code（`E_SOURCE_AUTH/NETWORK/PARSE/NOT_FOUND/INCOMPATIBLE/NO_RESULT/TIMEOUT/MISSING_ENTRY/UNSUPPORTED`，`source.rs:178-191`）；TVBox 类脚本源在 Windows 返回 `E_SOURCE_INCOMPATIBLE`，前端明确提示「此源需脚本运行时，Windows 暂不支持」。

---

## 6. 点播专属的验效与去重（不能套直播规格）

### 6.1 验效（`source_vod_probe`，复用六方法而非 Range 探活）

直播源用 Range 首字节探活（`spec-probe-and-dedup §2.3`）；点播源**改调 `list()` 取首屏**：

```
probe_source(provider, transport, cfg):
  t0 = now()
  page = provider.list(transport, &ListRequest{ page:1, page_size: cfg.sampleSize })
  latency = now()-t0
  ok   = !page.items.is_empty()
  分类 = page.items.map(|i| i.group) 去重
  return SourceProbe{ id, brand, ok, categories, sampleCount: page.items.len(), latencyMs }
```

- 不用 Range GET：`HttpMethod` 无 HEAD、无响应头；`list()` 是源自己的语义，结果更可信。
- 失败判定：`Err(SourceError::*)` → `ok=false` + code；空列表 → `ok=false`（`E_SOURCE_NO_RESULT`）。
- 超时：复用 `SourceConfig.limits.timeoutMs`（默认 15000）与 WinHTTP 超时基准（`epg_fetch.rs:26,137`）。
- 防限流：并发上限 + 请求间隔进配置（同直播规格 §2.8 的 `concurrency`/`intervalMs`）。

### 6.2 去重键（剧集结构，替代直播的 channel_key）

| 键 | 规则 | 用途 |
| --- | --- | --- |
| `source_key` | `normalize_url(brand + baseUrl)`（源去重，多发现器命中同源） | 候选源 / dismissed |
| `series_key` | `{sourceId}::{mediaId}`（`SourceItem.id` 或 `SourceMeta.id`，保留源前缀避免跨源误合并） | 剧集/影片身份 |
| `episode_key` | `{series_key}::S{season}E{number}` | 分集身份 |
| 跨源合并 | 默认**不合并**不同源的剧集（保留 `sourceId` 前缀）；可选 `mergeByTitle` 用归一标题 + 年份二次匹配（借鉴 M3U Editor Auto-Merge） | 可选开关 |

- `dismissed[]` 记 `source_key`，用户删过的源不再自动加回（LibreTV 原则）。
- 线路择优：同一 `episode_key` 下多条播放地址，按 `priority` + 验效延迟择优（直播规格 §2 方法论下沉到集级）。
- **时效 token**：`resolve_play` 对带过期 token 的源（LibreTV `has_expiring_token`）现取不缓存（`s4_sources.rs:487-499`），验效不能用缓存结果代替播放解析。

### 6.3 前端片库投影（内存，不落盘）

```
VodLibrary {
  sources: [{id, brand, label, categories, itemCount}],
  activeSourceId,
  pageCache: HashMap<(sourceId,category,page), SourcePage>  // 会话内缓存
}
```

切源/切分类走 `source_vod_list`，详情走 `source_vod_detail`，播放走 `source_vod_resolve` → `play_open`。重启后从配置重建（重新探测），不持久化片库内容（避免陈旧数据误导，同直播规格 §8）。

---

## 7. 配置 Schema（`plugin_config`，pluginId = `com.acme.vodhub`）

```jsonc
{
  "sources": [
    { "id": "x1", "brand": "xtream", "baseUrl": "http://…:8080",
      "username": "", "password": "", "priority": 0, "enabled": true },
    { "id": "l1", "brand": "libretv", "baseUrl": "http://…/api.php/provide/vod",
      "priority": 0, "enabled": true }
  ],
  "discovery": [
    { "id": "sub", "kind": "subscribe_json", "url": "https://…/sources.json", "enabled": true },
    { "id": "cms", "kind": "cms_home", "url": "https://…/", "extractRules": ["https?://[^\\s\"']+api.php/provide/vod"], "enabled": false }
  ],
  "dismissed": ["xtream|http://…"],
  "probe": { "enabled": true, "sampleSize": 12, "concurrency": 4, "intervalMs": 200, "timeoutMs": 15000 },
  "dedup": { "mergeByTitle": false, "priorityWeights": { "source": 3, "category": 1 } },
  "limits": { "maxBytesPerSource": 33554432, "userAgent": "FluxHub/0.6" }
}
```

**校验**：`brand ∈ {xtream,libretv}`（tvbox/libre 脚本源仅展示不支持提示）；正则编译失败整份拒收；`priority` 0..100；`concurrency` 1..16；`sampleSize` 1..100；序列化 ≤ `PLUGIN_CONFIG_MAX_BYTES`（32 KiB，`host_api.rs:1560`）。配置读写复用 `plugin_config_get/set` 语义。

---

## 8. 改动清单（文件级，本轮不执行）

### 宿主 / 内核
| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/plugins/vodhub.rs`（新建） | builtin 插件：发现器、`source_vod_probe/commit` 纯函数、`series_key`/`episode_key`、片库投影、`SourceProvider` 组合（委托 Xtream/LibreTV） |
| `src-tauri/src/plugins/mod.rs` | 注册 `vodhub` builtin（沿用 `load_s4_sources` 模式，`mod.rs:81-85`） |
| `src-tauri/src/shell/host_api.rs` | 7 条命令进 `SHARED_COMMANDS` + `dispatch_shared`；调 `SourceProvider` 六方法（当前命令层无此入口，F 项） |
| `src-tauri/src/seam/source.rs` | 不改六方法契约（`SourceProvider` 已够用）；如需 progress 可复用直播规格 `SourceEvent::Progress` 分支 |
| `src-tauri/tests/host_contract_gate.rs` | 命令存在、三壳一致、`source_vod_*` 走共享命令门禁 |

### Windows 壳
| 文件 | 改动 |
| --- | --- |
| `windows-shell/src/net_transport.rs` | 抽 `epg_fetch.rs` WinHTTP 为 `SourceTransport` 实现（与直播源设计共用，M 项） |
| `windows-shell/src/main.rs` | 路由新命令 |

### 前端
| 文件 | 改动 |
| --- | --- |
| `src/lib/stores/vodStore.ts`（新建） | 配置/发现/探活/入库/片库状态与命令封装 |
| `src/lib/components/VodManager.svelte`（新建） | 源管理、候选勾选、分类/剧集/分集浏览、播放入口 |
| `src/App.svelte` / 左侧导航 | 挂载「点播」入口（把 `ChronoRail` 演示标签接成真实页面） |
| `src/lib/bridge/index.ts` | mock `source_vod_*`；预览环境 `source_vod_resolve/probe` 明确报错，不伪造成功 |
| `src/lib/bridge` / PlayerView | `PlayTarget` 传给 `play_open`（带 headers，如 UA / no-store） |

### 工具 / 文档
| 文件 | 改动 |
| --- | --- |
| `scripts/probe-windows-contract.mjs` | 命令名一致性静态断言 |
| `docs/change-note-2026-12-17.md` | 大改动 → 按发布流程升版本后更新 |

---

## 9. 测试计划（用例表）

| 用例 | 前置 | 步骤 | 预期 |
| --- | --- | --- | --- |
| Xtream 探活 | 配 `brand=xtream` + 可达成 baseUrl | probe | ok=true，分类非空，latencyMs 合理 |
| LibreTV 探活 | 配订阅 JSON 发现器 | discover+probe | 展开源，首屏条目非空 |
| 订阅 JSON 发现 | discovery `subscribe_json` | discover | 候选按 source_key 去重 |
| CMS 页提取 | discovery `cms_home` + 正则 | discover | 提取 vod api 地址；正则非法整份拒收 |
| dismissed 跳过 | 删过的源重新发现 | discover | 该源不出现 |
| 分类导航 | 探活后 commit | list(category) | 返回该分类条目，分页正确 |
| 搜索 | 配两源 | search | 返回匹配标题，跨源结果带 sourceId |
| 详情+分集 | 选一部剧集 | detail | meta 完整、episodes 按 (season,number) 有序 |
| 时效 token 现取 | LibreTV 带过期 token | resolve | 带 `Cache-Control:no-store` 重取，返回新鲜 url |
| need_resolve 解析 | Xtream series 条目 | resolve | 取第一集真实播放地址 + UA |
| 剧集去重 | 同源同剧集重复条目 | commit | 按 series_key 合并，只留一条 |
| 跨源不误合 | 两源都有「CCTV」剧集 | commit | 默认按 sourceId 前缀分开（mergeByTitle=false） |
| 坏源保护 | 1 好 1 坏 | commit | 好源入库，坏源报错但不影响 |
| 全失败保护 | 全部源失败 | probe | 当前片库不变，错误提示 |
| TVBox 降级 | 配 tvbox 脚本源 | probe | `E_SOURCE_INCOMPATIBLE`，前端提示 Windows 不支持 |
| 并发上限 | 16 源待探，concurrency=4 | probe | 同时在途 ≤ 4 |
| 幂等 | 连点 discover 2 次 | discover×2 | 候选清单稳定不重复 |

**验证命令**（编码后）：`cargo test --offline --no-default-features --lib`、`cargo test --offline --test host_contract_gate`、`npm run check`、`npm run probe:win`；发布前按大改动流程出 MSI + 覆盖安装 + `explorer.exe` 启动验证。

---

## 10. 路线图（供排期，非承诺）

| 阶段 | 内容 | 产物 |
| --- | --- | --- |
| M1 | 命令层接出 `SourceProvider`（list/search/detail/resolve 4 条）+ 契约门禁 | 命令能返回真实 Xtream/LibreTV 数据 |
| M2 | 配置驱动源管理（config_get/set + schema 校验） | `plugin_config` 可存可改 |
| M3 | 发现 + 探活 + 去重（discover/probe/commit 3 条） | 候选清单 → 勾选 → 片库投影 |
| M4 | 前端点播页（源管理 + 分类/剧集/分集 + 播放） | UI 走通，接 `ChronoRail` 点播轨 |
| M5 | 用例表全跑 + 按大改动发布 | 新版本 MSI + 覆盖安装 + 启动验证 |

---

## 11. 风险与已知限制

1. **脚本源不支持**：TVBox / 需 JS Spider 的点播源在 Windows 返回 `E_SOURCE_INCOMPATIBLE`（H 项，架构事实，非遗漏）。
2. **片库不持久化**：重启后从配置重建、重新探测；不做断点续播/观看历史（超出本设计）。
3. **跨源合并默认关闭**：`mergeByTitle` 是可选开关，模糊匹配 + 置信度复核属独立项目（同直播规格 §12-4）。
4. **时效 token 现取**：不缓存播放地址（`resolve_play` 语义），每次播放多一次请求，属正确性问题不可优化掉。
5. **合规底线**：不内置任何盗版/侵权源；只处理用户显式配置的公开源；默认拒绝内网/保留地址（SSRF 防护，借鉴 LibreTV）；不提供通用网页爬虫。
6. **配置 32 KiB 上限**：别名/发现规则要控制体积（`host_api.rs:1560`）。
7. **前端点播轨当前是演示**：`ChronoRail` 的「点播」是静态标签（`chronoModel.ts`），本设计把它接成真实页面，不改变其它三轨。

---

## 12. 结论

点播源爬取在 FluxHub 当前架构下**可做，且底座比直播源更完整**——六方法契约与 Xtream/LibreTV 实现都在，缺的只是命令入口、前端页、配置驱动的发现。按内置 builtin 插件形态补齐 7 条命令与点播浏览链路即可，验效/去重按剧集结构另立规则（`series_key`/`episode_key`、调 `list()` 探活），不复用直播源的 m3u 规格。唯一硬限制是脚本源在 Windows 不可用（无 QuickJS/进程运行时）。

**本轮仅设计，未改代码、未构建、未安装。**
