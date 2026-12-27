# FluxHub 网络直播源爬取 · 二次优化设计 · 2026-12-17

> 状态：**设计稿，未编码、未构建、未安装**。本轮只写文档，不改任何代码。
>
> 定位：在 `design-source-crawl-optimization`（七段流水线 / 命令契约 / 配置 schema）与 `spec-probe-and-dedup`（验效 / 去重函数级规格）之上，做**第二轮深化**。不推翻前两份文档，只补它们没写透的 6 个短板，重点仍是"爬取网络各种源"。
>
> 目标：在两条硬降级（无 JS 渲染、无 ffprobe 码率）**不突破**的前提下，把爬取结果的"质量"与"可控性"再提一档。

---

## 0. 二次优化的出发点

上一轮汇报的"实施后能得到什么"里有两条做不到：

| 边界 | 原因（架构事实） | 二次优化的态度 |
| --- | --- | --- |
| 抓不到 JS 动态渲染页 | Windows 无 QuickJS / 进程运行时（`kernel/script.rs` 非 unix 分支、`installer.rs:292` 只放行 builtin） | 不硬突破，但用**来源可信度分级 + 人工投递**把静态发现做得更好用（§2） |
| 无码率/分辨率探测 | `HttpResponse{status,body:String}` 无响应头、无 ffprobe | 不假装有 L2，但把 L1 从"通/断二元"升级为**内容嗅探 + 延迟分档的软质量评分**（§1） |

另外三项是核对源码时发现的**现有设计空白**：

| 空白 | 源码事实 | 后果 |
| --- | --- | --- |
| 人工编辑无落点 | `playlistSession.ts` 注释明确"会话级、不落盘"；`settingsStore` 只有 `playlist.recents`；前端 `sortBy/group/selectedIndex` 全在 `$state` 或会话 store | 设计稿 §1.3-P1 声称"采纳 Overlay（产出单列表覆盖）"，但实际没有保护用户改名/隐藏/排序的机制——刷新一次全丢 |
| 健康状态不持久 | 现有规格 §8 明确"验效缓存内存、重启重探"，`frozen` 也在内存 | 重启后所有 frozen 源复活又被探一遍，既浪费又可能触发限流 |
| "覆盖"语义含糊 | 设计稿 §3.1 写"覆盖当前播放列表"，规格 §3.3 `select_lines` 写"每频道保留 keepMaxV4/V6" | 实现者可能误解成"选一个源为准"，丢掉其它源独有的频道 |

再补一项工程性短板：P7"坏下载不覆盖旧数据"只有原则、没有落点（32 KiB 的 `plugin_config` 装不下 600 条列表）。

**本轮 6 项优化**：①软质量评分 ②来源可信度分级 ③人工编辑 Overlay ④健康状态持久化防抖 ⑤频道并集语义 ⑥好数据文件快照。

---

## 1. 优化①：L1 验效升级为软质量评分

### 1.1 为什么

现有 `probe_one`（规格 §2.3）只判 `status ∈ 2xx && has_body`，太粗：

- 上游返回 HTML 错误页 / "频道维护中"占位文本 → `status=200, body` 非空 → **误判通过**；
- 一条 3 秒才响应的线路和一条 80ms 的线路**同等通过**，择优失去区分度。

`HttpResponse` 无响应头、无 ffprobe，拿不到码率/分辨率（这是硬约束），但 `body:String` 里已经有可挖的信号：**内容类型**与**响应延迟**。

### 1.2 内容嗅探（纯字符串判定，无新依赖）

壳体 `net_transport::fetch` 对 Range 请求把首块字节 `from_utf8_lossy` 填进 `body`（规格 §2.3，不改契约）。内核对 `body` 前 512 字符做轻量分类：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentHint {
    M3u,        // 含 #EXTM3U / #EXTINF —— 真播放列表
    Xmltv,      // 含 <tv 或 <?xml —— 误配的 EPG 地址
    HtmlError,  // 含 <html/doctype/维护/404/错误页 —— 错误页，判失败
    Placeholder,// 命中 dropPatterns（无信号/测试/广告）—— 占位源
    Unknown,    // 其它（可能是二进制首字节、空串）
}

fn sniff_content(body: &str, drop_patterns: &[String]) -> ContentHint {
    let head = &body[..body.len().min(512)];
    let lower = head.to_ascii_lowercase();
    if lower.contains("#extm3u") || lower.contains("#extinf") { return ContentHint::M3u; }
    if lower.contains("<tv") || lower.contains("<?xml") { return ContentHint::Xmltv; }
    if lower.contains("<html") || lower.contains("<!doctype")
        || ["maintenance", "not found", "404", "错误"].iter().any(|s| lower.contains(s)) {
        return ContentHint::HtmlError;
    }
    if drop_patterns.iter().any(|p| lower.contains(&p.to_ascii_lowercase())) {
        return ContentHint::Placeholder;
    }
    ContentHint::Unknown
}
```

**判定规则**（扩展 `ProbeResult`，不删原字段）：

- `HtmlError` / `Xmltv` / `Placeholder` → `passed() = false`（即使 `status=200`）；
- `M3u` / `Unknown` → 维持原 `status + has_body` 判定。

> `Unknown` 不直接判失败：Range 首字节可能落在二进制或 BOM 附近，过度严格会误杀。**内容嗅探只做"减法"（排除明显坏内容），不做"加法"（不要求必须是 M3U）**——这是防误杀的保守设计。

### 1.3 延迟分档（择优的输入）

把 `latency_ms` 映射为稳定分档，避免单次抖动导致主线路频繁跳变：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LatencyTier { Fast, Normal, Slow }  // 0/1/2

fn latency_tier(ms: u64) -> LatencyTier {
    if ms < 500 { LatencyTier::Fast }
    else if ms < 2000 { LatencyTier::Normal }
    else { LatencyTier::Slow }
}
```

`select_lines` 评分键从"最低延迟"改为 **`content_ok → latency_tier → 原始 latency_ms`** 三级排序（见 §5 频道并集）。阈值 500/2000 进 `config.probe.tiers`（可选，默认如上）。

### 1.4 需要改的源码锚点

| 文件 | 改动 |
| --- | --- |
| `plugins/source_iptv.rs` | 新增 `ContentHint` / `sniff_content` / `LatencyTier` / `latency_tier`；`ProbeResult` 加 `hint: ContentHint` 与 `tier: LatencyTier`；`passed()` 纳入 hint 判定 |
| `config.probe` | 新增 `contentSniff: bool`（默认 true）、`tiers: [500,2000]` |
| `tests/source_probe_dedup.rs` | 新增 6 条单测（见 §7） |

**单测**：HTML 错误页 status=200 → 不通过；`#EXTM3U` → 通过；`<tv>` → 不通过；占位词命中 → 不通过；80ms→Fast、800ms→Normal、3000ms→Slow；未知内容不误杀。

---

## 2. 优化②：发现层来源可信度分级

### 2.1 为什么

用户强调"重点爬取网络各种源"，但不同发现方式的可信度差别很大：

- 订阅 JSON（`liveSources`）→ 结构化、可信度高；
- GitHub 仓库 raw → 明确文件、可信度高；
- **聚合页正则提取** → 规则可能抓到广告/跳转/过期链接，可信度低。

现有设计把候选一律展示、默认全启用，低质量候选会污染结果。

### 2.2 分级模型

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceTrust {
    High,     // subscribe_json / github / local_file / 用户手填
    Medium,   // tvbox（可播接口，但可能是时效地址）
    Low,      // page 正则提取 / epg_hint 反推
}
```

`SourceCandidate` 增字段 `trust: SourceTrust`、`discoveredVia: String`（发现器 id）。前端候选清单：

- **High 默认勾选**，Medium/Low 默认不勾选，需用户确认；
- 每行显示来源标签（`来源: sub1` / `正则: pg1`）与可信度徽标；
- 报告里按可信度分组计数。

### 2.3 反垃圾规则（发现层）

- 正则提取的子 URL 先过 `normalize_url` 去重（规格 §3.2）；
- 命中 `config.discovery.blockHosts[]` 的跳过（广告/统计域名）；
- 单个发现器一次提取上限 `maxPerDiscover`（默认 100），防正则失控；
- 提取结果只保留 http/https，拒绝 `file:`/`data:`/`javascript:`（与 SSRF 防护一致，设计稿 §12-6）。

**不改** `SourceTransport` 契约，只在发现层纯函数里做。

---

## 3. 优化③：人工编辑 Overlay（补最大的设计空白）

### 3.1 为什么

`playlistSession.ts` 明确"会话级、不落盘"，前端 `sortBy/group/selectedIndex` 全在 `$state`。设计稿 §1.3-P1 说"采纳 Overlay"，但**没有任何持久化的人工编辑**。`source_refresh` 覆盖一次，用户改过的频道名、隐藏、排序全部丢失——这是与成熟软件（IPTV Editor / LibreTV）最大的体感差距。

**注意**：这不是"多条源列表"（用户已明确不做）。Overlay 只是"在单列表上叠加用户编辑"，不引入多列表管理。

### 3.2 数据结构

按 `channel_key`（规格 §3.3）存编辑，与源内容解耦：

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelEdit {
    pub key: String,          // channel_key
    pub renamed: Option<String>,
    pub hidden: bool,
    pub pinned: bool,         // 置顶
    pub group: Option<String>,
}
```

存 `SourceConfig.channelEdits: Vec<ChannelEdit>`（进 `plugin_config`，32 KiB 上限——每条约 80 字节，600 频道全编辑约 48 KiB 会超，见 §6.3 的体积治理）。

### 3.3 重放流程

```
source_refresh 产出新 Playlist
  → 对每条 item 算 channel_key
  → 查 channelEdits：
       hidden  → 从 items 移除（但计入报告 hidden 数）
       renamed → 覆盖 title（用编辑名）
       group   → 覆盖 group
       pinned  → 排到分组最前
  → 未命中编辑的条目照常
  → 写播放列表
```

**关键**：编辑按 `channel_key` 而非 URL/位置匹配——线路换了、源换了，只要频道身份不变，编辑仍在。这正是 `channel_key`（含别名归一）的价值。

### 3.4 前端入口

`SourceManager.svelte` 增加"编辑映射"面板：列出 `channelEdits`，可增/改/删；播放列表页的改名/隐藏操作写回这里（需新增一个 `source_channel_edit` 命令或复用 `plugin_config_set`——建议后者，命令层不扩张）。

**幂等与冲突**：源里已删除的频道，其编辑项保留（TTL 一个周期后清理，借鉴软删除）；同名频道（fallback key）冲突时以 `tvg:` key 优先。

---

## 4. 优化④：健康状态持久化与重启防抖

### 4.1 为什么

现有规格 §8 明确"验效缓存内存、重启重探"，`frozen` 也在内存。后果：每次重启，上一轮判定 frozen 的失效源全部复活、重新探一遍——既慢又可能触发上游限流。成熟软件（iptv-api 冻结过滤、M3U Editor 失效退避）都是持久化的。

### 4.2 紧凑持久化格式

32 KiB 装不下完整 URL + 状态，用 **fxhash(url) 缩短键**：

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthEntry {
    pub h: u64,       // fxhash(normalize_url)
    pub s: u8,        // 0=active 1=suspect 2=frozen 3=dismissed
    pub n: u8,        // 连续失败次数（饱和到 255）
    pub t: u64,       // 最后检查时间（epoch 秒）
}
```

存 `SourceConfig.health: Vec<HealthEntry>`。每项约 24 字节，600 条约 14 KiB，在 32 KiB 预算内（与 `channelEdits` 争抢，见 §6.3）。

### 4.3 启动行为

- 进程启动时把 `health` 载入内存 `CandidateState`；
- `frozen` 且 `now - t < freezeTtlMs`（默认 24h）→ 本轮跳过拉取/探活，直接用旧列表（重启不抖）；
- TTL 到期 → 解冻重试，成功后 `s=0,n=0`；
- `dismissed`（用户删过）→ 永久跳过，不受 TTL 影响（用户覆盖优先）。

**注意**：dismissed 已在 `config.dismissed[]`（规格 §3.4）存了 URL；这里 `health.s=3` 是冗余加速，二者以 `dismissed[]` 为准（避免双真值）。

### 4.4 单测

重启模拟（重建 runtime、载入 health）→ frozen 源跳过探活；TTL 到期 → 重试；成功后状态复位。

---

## 5. 优化⑤：频道并集发布语义（消除歧义）

### 5.1 明确语义

`source_refresh` 的发布产物是 **"所有启用源的频道并集 + 每频道保留若干可用线路"**，不是"选一个源为准"：

```
每个 channel_key：
  - 收集所有源里该频道的线路
  - 验效过滤（§1 软质量）
  - 按 content_ok → latency_tier → latency_ms → priority 排序
  - 保留前 keepMaxV4 / keepMaxV6 条，其余进 failover 链（不丢弃）
频道之间：取并集，各频道独立择优
```

**单源故障隔离**：某个源整份失败，只影响"仅在该源出现的频道"；其它源独有的频道照常进结果（区别于现有"全部失败则不动列表"——那是**所有源都失败**才触发的兜底）。

### 5.2 报告字段补充

在 §4.8 报告里增加：

```json
{
  "channels": 624,
  "channelUnionFrom": 7,
  "perSourceOnly": 18,
  "hiddenByEdits": 3,
  "contentRejected": 11
}
```

`perSourceOnly` = 只在一个源出现的频道数（提示用户哪些频道依赖单一源、脆弱）。

### 5.3 与"全有或全无"的关系

- **所有源失败** → 保留当前列表（P7 不变）；
- **部分源失败** → 用成功源产出并集，失败源独有的频道本轮缺失（报告里列出），**不覆盖**这些频道到空——因为它们本就没进新列表。

> 这里要防止一个 bug：部分失败时若直接覆盖，用户在旧列表里手动加的、失败源独有的频道会消失。Overlay（§3）+ 好数据快照（§6）共同兜底：编辑项保留，可一键回滚到上次好列表。

---

## 6. 优化⑥：好数据快照落点（文件，不新增表）

### 6.1 为什么

设计稿 P7"坏下载不覆盖旧数据"只有原则。32 KiB 的 `plugin_config` 装不下 600 条列表，不能把上次好列表塞进配置。

### 6.2 方案

复用现有 data dir（`%LOCALAPPDATA%\fluxhub\`，`fluxhub.db` / `boot.log` 已在此），写文件快照：

```
%LOCALAPPDATA%\fluxhub\snapshots\source-last-good.m3u
```

- **写入时机**：`source_refresh` 成功发布后，把新 `Playlist` 序列化成 M3U 文本（复用现有 `Playlist` 的序列化）写入（原子写：临时文件 + rename）；
- **回滚入口**：报告条加"回滚到上次"按钮 → `source_rollback` 命令（读该文件 → `playlist::from_bytes` → 发布）。这是**第 7 条命令**，进共享表；
- **保留策略**：只留最后一份好快照（覆盖写），不做历史堆叠；文件大小无 32 KiB 限制。

### 6.3 配置体积治理（重要）

`plugin_config` 32 KiB 要同时装：discovery / sources / dismissed / aliases / 规则 / channelEdits / health。治理规则：

| 数据 | 落点 | 理由 |
| --- | --- | --- |
| 核心规则、开关、dismissed、health、channelEdits | `plugin_config` | 小、需随插件卸载清除 |
| 大别名表 | 内置基线（编译进二进制）+ 配置只存**增量** | 避免 7254 条别名撑爆配置 |
| 上次好列表 | 文件快照（§6.2） | 大，配置装不下 |
| 验效缓存明细 | 内存 | 不落盘，重启重探（但 health 摘要已持久化，§4） |

**校验**：`source_config_set` 沿用现有 `text.len() > PLUGIN_CONFIG_MAX_BYTES` 拒收（`host_api.rs:1628`）；前端显示当前配置占用字节数，接近上限时提示精简别名/规则。

---

## 7. 命令契约增补

在前稿 6 条 + 回滚 1 条，共 7 条：

| 命令 | 入参 | 返回 | 语义 |
| --- | --- | --- | --- |
| `source_config_get/set` | 同上 | 同上 | 沿用；config 增加 `channelEdits`/`health`/`sourceTrust` 字段 |
| `source_discover` | `{pluginId}` | 候选含 `trust`/`discoveredVia` | 发现层分级（§2） |
| `source_refresh` | `{pluginId, selectedUrls?}` | 报告含 §5.2 新字段 | 并集发布 + Overlay 重放 + 写快照 |
| `source_refresh_pause/resume` | 同上 | 同上 | 沿用 |
| `source_candidate_dismiss` | 同上 | 同上 | 沿用 |
| **`source_rollback`（新）** | `{pluginId}` | `Playlist` | 回滚到上次好快照（§6.2） |

`source:progress` 事件 `stage` 增加 `sniff` / `overlay` 两个值。全部进 `SHARED_COMMANDS` + `dispatch_shared`，三壳门禁覆盖。

---

## 8. 测试计划增补（在前稿 15 条基础上 +12）

| 用例 | 前置 | 步骤 | 预期 |
| --- | --- | --- | --- |
| HTML 错误页误判 | Range 返回 status=200 + `<html>` | 探活 | `hint=HtmlError`，不通过 |
| M3U 首块通过 | 返回 `#EXTM3U...` | 探活 | `hint=M3u`，通过 |
| EPG 地址误配 | 返回 `<tv>` | 探活 | `hint=Xmltv`，不通过 |
| 占位源过滤 | 返回含"无信号" | 探活（配 dropPatterns） | `hint=Placeholder`，不通过 |
| 未知内容不误杀 | 返回 BOM/二进制首字节 | 探活 | `hint=Unknown`，维持 status 判定 |
| 延迟分档 | 80/800/3000ms | 探活 | Fast/Normal/Slow |
| 可信度勾选 | 同批 High+Low 候选 | 发现 | High 默认勾选、Low 不勾选 |
| 正则提取反垃圾 | 提取含广告域名/javascript: | 发现 | 过滤，只留 http/https |
| Overlay 改名 | channelEdits 含 renamed | 刷新 | 新列表该频道用编辑名 |
| Overlay 隐藏 | hidden=true | 刷新 | 条目移除，报告 hidden+1 |
| 健康持久化 | frozen 后重建 runtime | 刷新 | frozen 源跳过探活 |
| 好快照回滚 | 成功刷新后改坏源再刷新 | rollback | 恢复到上次好列表 |

---

## 9. 改动清单增补（文件级，本轮不执行）

| 文件 | 相对前稿的新增改动 |
| --- | --- |
| `src-tauri/src/plugins/source_iptv.rs` | §1 `ContentHint`/`sniff_content`/`LatencyTier`；§2 `SourceTrust`；§3 `ChannelEdit` + Overlay 重放；§4 `HealthEntry` + 启动载入；§5 并集择优；§6 快照序列化 |
| `src-tauri/src/seam/source.rs` | `SourceEvent::Progress` 的 `stage` 增 `sniff`/`overlay`（不改 `SourceTransport`） |
| `src-tauri/src/shell/host_api.rs` | `source_rollback` 进共享表 + 分发；快照文件读写走 data dir |
| `src-tauri/tests/host_contract_gate.rs` | `source_rollback` 存在、`stage` 新值三壳一致 |
| `src-tauri/tests/source_probe_dedup.rs` | §8 的 12 条新用例 |
| `src/lib/stores/sourceStore.ts` | `trust`/`channelEdits`/`health`/快照状态封装 |
| `src/lib/components/SourceManager.svelte` | 可信度徽标、编辑映射面板、回滚按钮、配置占用提示 |
| `src/lib/bridge/index.ts` | mock `source_rollback`；预览环境明确报错 |

**未新增数据库表**：快照是文件，health/edits 进 `plugin_config`，验效明细在内存。

---

## 10. 仍然做不到的（诚实边界）

1. **真·码率/分辨率探测** —— 无 ffprobe、无进程运行时、`HttpResponse` 无响应头。软质量评分只是"排除坏内容 + 延迟分档"，不是码率测量。
2. **JS 动态渲染页** —— 发现仍只提取静态链接；可信度分级让低质候选更可控，但抓不到动态内容。
3. **自定义爬虫代码侧载** —— 安装器只放行 builtin；`.fxp` 最多换配置/规则。
4. **定时自动刷新** —— 沿用手动触发；health TTL 只是"跳过探活"，不是定时器。
5. **大别名表无限扩张** —— 32 KiB 上限下必须走"内置基线 + 配置增量"。

---

## 11. 源码核对记录（二次优化新增，X–AD）

| # | 本文声明 | 核对结果 | 依据 |
| --- | --- | --- | --- |
| X | `HttpResponse{status,body:String}` 无响应头 | ✅ 属实（`seam/source.rs:68-72`），body 可取前 512 字符嗅探 | §1.2 内容嗅探不改契约 |
| Y | `playlistSession` 不落盘、无人工编辑落点 | ✅ 属实：`playlistSession.ts:1-8` 注释"会话级、不落盘"，`settingsStore.ts` 仅 `playlist.recents`（:67-68） | §3 Overlay 必须新增 `channelEdits` 持久化 |
| Z | `PLUGIN_CONFIG_MAX_BYTES = 32 KiB` | ✅ 属实（`host_api.rs:1560` 定义；`:1628` 按 `text.len()` 拒收） | §4.2 紧凑 health、§6.3 体积治理 |
| AA | 发布入口 `m3u_admission` → `m3u_import` → `playlist::from_bytes` | ✅ 属实（`host_api.rs:1899-1939`） | §5 并集发布复用同一入口 |
| AB | data dir 已有 `fluxhub.db`/`boot.log` | ✅ 属实（`%LOCALAPPDATA%\fluxhub\` 实机确认） | §6.2 快照写同目录，不新增表 |
| AC | `SourceItem` 无独立 tvg-id、fallback 在 id | ✅ 属实（`core_m3u.rs:102,107-109`，上游规格 §3.3） | §3.3 Overlay 按 `channel_key` 匹配 |
| AD | `source_config_set` 只写配置、不触发拉取 | ✅ 属实（`host_api.rs:1616-1634`） | §7 复用它写 channelEdits/health，不扩命令 |

**未改动源码**：本轮全部为只读核对 + 写本文档；未改代码、未构建、未安装。前两份文档（`design-source-crawl-optimization`、`spec-probe-and-dedup`）保持原样，本文是其二次深化。

---

## 12. 结论

二次优化把"爬取网络各种源"从"能用"推向"好用且可控"：

- **质量**：L1 从通/断升级为内容嗅探 + 延迟分档（§1），不假装有码率探测；
- **覆盖**：来源可信度分级 + 反垃圾，让"各种源"里的低质源不污染结果（§2）；
- **可控**：补上最大的设计空白——人工编辑 Overlay（§3），刷新不再丢用户修改；
- **稳定**：健康状态持久化，重启不抖（§4）；频道并集语义消除歧义（§5）；好数据文件快照兜底（§6）。

六项均在两条硬降级内可实现，接口签名与源码逐字核对（§11）。按用户规则这属于大改动，进入编码时走发布流程升版本。

**本轮仅设计与核对，未改代码、未构建、未安装。**
