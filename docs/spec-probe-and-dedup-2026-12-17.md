# 直播源爬取 · 验效与去重 实现规格（2026-12-17）

> 状态：**实现规格稿，未编码**。本轮只写文档，未改代码、未构建、未安装。
> 上游：`docs/design-source-crawl-optimization-2026-12-17.md`（七段流水线、命令契约、配置 schema 以它为准）。
> 本文只把「验效（Probe）」与「去重（Dedup）」两块下沉到函数级，作为下一步编码的直接依据。

---

## 0. 为什么要单独成文

设计稿把验效与去重写成了「能力描述 + 参数」，但落到代码前还有几个**源码事实决定的分支**必须先钉死，否则编码时会反复返工：

| 事项 | 设计稿措辞 | 源码事实（本轮核对） | 本规格的决定 |
| --- | --- | --- | --- |
| 探活方法 | 「HTTP HEAD 或 Range 首字节」 | `HttpMethod` 只有 `Get`/`Post`（`source.rs:40-43`），**没有 HEAD** | 统一用 `GET + Range: bytes=0-0`（§2.3） |
| 响应体 | 「状态 2xx + 有响应体即通过」 | `HttpResponse{status:u16, body:String}`（`source.rs:68-72`），**无响应头**，body 是 String | 壳体把 Range 首块按 `from_utf8_lossy` 填 body；内核只看 `status` + `body.len()>0`（§2.3） |
| 频道身份键 | 「优先 tvg-id」 | `tvg-id` 与 fallback 哈希**都塞在 `SourceItem.id`**（`core_m3u.rs:102,107-109`），无独立字段 | 用 `id` 前缀识别 fallback，`m3u-` 开头的回退到归一频道名（§3.3） |
| gzip | 采集层按魔数解压 | M3U 走 `playlist::from_bytes`（16 MiB、`playlist::decode`、**不解压 gzip**） | 探活只读首字节，与 M3U 解码路径无关（§2.2） |

以上 4 条都是「设计 → 代码」之间必须补的桥，本文逐条给出可执行规则。

---

## 1. 源码锚点（签名逐字对齐，编码时不得改名）

| 类型 / 函数 | 真实签名与位置 | 本文用途 |
| --- | --- | --- |
| `SourceTransport` | `fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError>`（`seam/source.rs:88-90`） | 唯一网络出口，探活也走它 |
| `HttpRequest` | `{ url:String, method:HttpMethod, headers:Vec<(String,String)>, body:Option<String> }`；构造器 `get(url)` / `post(url,body)` / `with_header(k,v)`（`source.rs:46-65`） | `get(url).with_header("Range","bytes=0-0")` |
| `HttpMethod` | `enum { Get, Post }`（`source.rs:40-43`） | 无 HEAD，故用 Range GET |
| `HttpResponse` | `{ status:u16, body:String }`，`ok(body)`（`source.rs:68-78`） | 探活判定只看这两个字段 |
| `TransportError` | `enum { Network(String), Timeout, Http(u16) }`（`source.rs:80-85`） | 探活失败来源 |
| `SourceError` | `enum { Auth, Network, Parse, NotFound, Incompatible, NoResult, Timeout, MissingEntry, Unsupported }`；`code() -> &'static str`（`source.rs:162-192`） | 错误码映射（§2.6） |
| `SourceEvent` | `enum { Loaded{plugin,brand,count,elapsed_ms}, Error{plugin,code,message} }`，`topic()` / `payload()`（`source.rs:284-300`） | 需**新增** `Progress` 变体（§2.7） |
| `SourceItem` | `{ id, kind:SourceKind, title, url, group:Option<String>, logo:Option<String>, need_resolve:bool }`（`seam/mod.rs:48-57`） | 去重/择优的操作对象，无独立 `tvg-id` 字段 |
| `SourceKind` | `enum { Live, Vod, Book, File }`，`as_str()`（`seam/mod.rs:29-44`） | 直播源恒为 `Live` |
| `Playlist` | `{ path, encoding, gbk_detected, warning, total, items:Vec<SourceItem>, groups:Vec<(String,usize)> }`，`to_json()`（`shell/playlist.rs:29-73`） | 去重后发布产物 |
| `playlist::from_bytes` | `from_bytes(path:&str, bytes:&[u8]) -> Result<Playlist,String>`，`MAX_BYTES=16 MiB`（`playlist.rs:90,130`） | 采集路径，不解压 gzip |
| `parse_m3u` | `parse_m3u(text:&str) -> Vec<SourceItem>`（`plugins/core_m3u.rs:89-114`） | `tvg-id`→`id`，fallback `m3u-{fxhash(url)}` |
| `epg_channels` | 返回 `[{id,name}]`（`host_api.rs:2116-2122`） | EPG 对齐（本文不展开） |
| `PLUGIN_CONFIG_MAX_BYTES` | `32*1024`（32 KiB，`host_api.rs:1560`） | 去重规则/别名表体积上限 |
| WinHTTP 下载 | `MAX_DOWNLOAD=32MiB`，`WinHttpSetTimeouts(6000,10000,10000,20000)`（`epg_fetch.rs:26,137`） | 壳体 fetch/探活超时基准 |

---

# 第一部分 · 验效（Probe）实现规格

## 2.1 目标与非目标

- **目标**：在归一之后、择优之前，对「将被选中的候选线路」做一次轻量存活判定，产出结构化结果供择优评分与前端展示。
- **非目标**：不做分辨率/码率/帧率（L2，Windows 无 ffprobe / 进程运行时，架构事实）；不做 JS 渲染；不做常驻定时（沿用手动更新）。
- **默认关闭 / 谨慎**：L1 默认开但每频道最多探 N 条，避免触发上游限流（M3U Editor 的「按分辨率选主」警告）。

## 2.2 数据结构（新增，放 `plugins/source_iptv.rs`）

```rust
/// 验效级别。L2 只保留枚举位，编码时不实现，前端置灰。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeLevel { L0, L1, L2 }

/// 单次探活结果（内存态，不落盘）。
#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub url: String,          // 原始 URL（归一化键另存，不覆盖）
    pub host_key: String,     // Host 级缓存键，见 §2.4
    pub status: u16,          // HTTP 状态码
    pub has_body: bool,       // body 非空即视为有响应
    pub latency_ms: u64,      // 从发请求到拿到首字节
    pub error_code: Option<&'static str>, // SourceError::code()
    pub checked_at_ms: u64,   // 本轮时间戳（epoch ms）
}

impl ProbeResult {
    /// 通过判定：2xx 且有响应体。非 2xx 但已拿到响应也算"探到了"，
    /// 交由状态机按 failCodes 判 suspect，不在这里吞掉。
    pub fn passed(&self) -> bool {
        self.error_code.is_none() && (200..300).contains(&self.status) && self.has_body
    }
}

/// 验效配置（SourceConfig.probe 段，见 §2.8）。
#[derive(Debug, Clone)]
pub struct ProbeConfig {
    pub enabled: bool,
    pub level: ProbeLevel,
    pub per_channel_max: usize,   // 1..20
    pub host_cache_ttl_ms: u64,
    pub concurrency: usize,       // 1..16
    pub interval_ms: u64,
    pub fail_codes: Vec<u16>,     // 默认 [403,404,502,503]
    pub frozen_after: usize,      // 连续失败 N 次进 frozen
}

/// Host 级缓存条目（进程内，随 RefreshRuntime 存活）。
#[derive(Debug, Clone)]
pub struct HostCacheEntry {
    pub result: ProbeResult,
    pub expires_at_ms: u64,
}
```

## 2.3 L1 探活算法（核心，逐字对齐 `SourceTransport`）

**方法选择**：`HttpMethod` 无 HEAD，统一用 Range GET。壳体 `net_transport::fetch` 对带 `Range: bytes=0-0` 的请求，把读到的首块字节用 `String::from_utf8_lossy` 填入 `body`（可能含 `\0`，内核不解析内容，只看长度）。这是对 `HttpResponse.body:String` 约定的**新增壳体行为**，不改 `SourceTransport` 契约。

**边界（重要，见上游 §2.2 双入口）**：入口② `SourceTransport::fetch` 只服务直播源爬取/探活，**EPG 地址导入绝不能走它**。`body:String` 无法无损承载 gzip 二进制——`1f 8b` 魔数经 UTF-8 转换会被破坏，内核 `epg_import_bytes` 的解压直接失败，51zmt 那条链会断。EPG 必须走 `net_transport::download_bytes(url, limits) -> Vec<u8>`（入口①）拿原始字节。两条入口共享 WinHTTP 基础设施，但载荷通道严格分开。

```rust
/// 探活一条 URL。transport 由壳体注入，内核不构造 socket。
fn probe_one(
    transport: &mut dyn SourceTransport,
    url: &str,
    cfg: &ProbeConfig,
    now_ms: u64,
) -> ProbeResult {
    let req = HttpRequest::get(url)
        .with_header("Range", "bytes=0-0")
        .with_header("User-Agent", &cfg.user_agent);
    let started = now_ms;
    match transport.fetch(&req) {
        Ok(resp) => ProbeResult {
            url: url.to_string(),
            host_key: host_key(url),
            status: resp.status,
            has_body: !resp.body.is_empty(),
            latency_ms: now_ms.saturating_sub(started),
            error_code: None,
            checked_at_ms: now_ms,
        },
        Err(e) => {
            let code = match e {
                TransportError::Timeout => "E_SOURCE_TIMEOUT",
                TransportError::Http(s) => {
                    // Http(u16) 由 From<TransportError> 映射为 Network("HTTP …")，
                    // 这里保留状态码供 failCodes 判定，code 仍按 SourceError 口径。
                    let _ = s;
                    "E_SOURCE_NETWORK"
                }
                TransportError::Network(_) => "E_SOURCE_NETWORK",
            };
            ProbeResult {
                url: url.to_string(), host_key: host_key(url),
                status: 0, has_body: false,
                latency_ms: now_ms.saturating_sub(started),
                error_code: Some(code), checked_at_ms: now_ms,
            }
        }
    }
}
```

**采集范围**（防限流第②条）：只对「本轮将被选中的候选」探活，最多 `per_channel_max` 条；不对全量线路遍历。调用顺序固定在择优之前：

```
归一完成 → 按 channel_key 分组 → 每组内按 priority 排序 → 取前 per_channel_max 条
        → 逐条 probe_one（Host 缓存命中则跳过）→ 结果回流择优评分
```

**并发与间隔**：`concurrency` 是本轮探活的并发上限，`intervalMs` 是同 host 两次请求的最小间隔；二者在 `RefreshRuntime` 里用信号量 + 时间戳节流实现，参数进 `config.probe`（§2.8）。禁用并发时退化为串行，便于单测。

## 2.4 Host 级缓存键 `host_key`

同一 host 的多条线路复用一次探活结果（借鉴 live-source-manager）。键规则（纯函数，可单测）：

1. 用 `url::Url::parse`，失败时退回「去 scheme 后取 `/` 与 `?` 之前」的字符串；
2. 取 `host_str()` 转小写；
3. 附端口（仅当非默认端口：http≠80、https≠443）；
4. 形如 `host` 或 `host:port`。

```rust
fn host_key(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => {
            let host = u.host_str().unwrap_or("").to_ascii_lowercase();
            match u.port() {
                Some(p) if !u.scheme().eq_ignore_ascii_case("http") || p != 80 =>
                    format!("{}:{}", host, p),
                Some(p) if !u.scheme().eq_ignore_ascii_case("https") || p != 443 =>
                    format!("{}:{}", host, p),
                _ => host,
            }
        }
        Err(_) => url.split("//").nth(1).unwrap_or(url)
            .split(['/', '?', '#']).next().unwrap_or(url)
            .to_ascii_lowercase(),
    }
}
```

> 注意：`host_key` 与 §3.2 的 `normalize_url` 是**两个不同用途的键**——前者按 host 聚合缓存，后者按完整 URL 去重。不得混用。

## 2.5 验效结果 → 状态机联动

探活结果不改数据库，只更新内存中的候选状态（`source_iptv.rs` 内 `CandidateState`）：

| 输入 | 状态迁移 | 处理 |
| --- | --- | --- |
| `passed()` 为真 | → `active` | 参与主线路评分 |
| `error_code` 或 `status ∈ failCodes` 单次 | → `suspect` | 本轮不参与主线路，保留在结果里 |
| 连续失败次数 ≥ `frozen_after` | → `frozen` | 本轮不拉取不验效；`checked_at + ttl` 到期自动解冻重试 |
| 白名单命中 | 跳过验效 | 直接 `active`，忽略体积上限（§2.8 `whitelist`） |

**全部失败保护**：本轮所有源失败 → 保留当前播放列表不动（全有或全无，设计稿 P7）。

## 2.6 错误码映射

统一用 `SourceError::code()` 的 9 个 code（`E_SOURCE_AUTH/NETWORK/PARSE/NOT_FOUND/INCOMPATIBLE/NO_RESULT/TIMEOUT/MISSING_ENTRY/UNSUPPORTED`），前端按 code 做多语言展示。探活阶段实际只会产出：

| 场景 | code |
| --- | --- |
| `TransportError::Timeout` | `E_SOURCE_TIMEOUT` |
| `TransportError::Network(_)` / `Http(u16)` | `E_SOURCE_NETWORK` |
| HTTP 403/404/502/503（拿到响应但非 2xx） | `E_SOURCE_NETWORK`，状态另记入 `status` 供 `failCodes` 判定 |
| 聚合页正则编译失败 | `E_SOURCE_UNSUPPORTED`（配置保存时拒收，不在探活期产生） |

## 2.7 事件与报告字段

`SourceEvent` 当前只有 `Loaded` / `Error`（`source.rs:284-287`）。**新增 `Progress` 变体**，并给 `topic()` / `payload()` 加分支：

```rust
Progress {
    plugin: String,
    stage: &'static str,   // "discover" | "fetch" | "probe" | "merge" | "publish"
    done: usize,
    total: usize,
}
// topic() -> "source:progress"
// payload() -> { plugin, stage, done, total }（扁平，与 Loaded/Error 同风格）
```

报告字段沿用设计稿 §4.8，验效相关固定为 `probed` / `probePassed` / `frozen`，单源报告里带 `latencyMs`。三壳事件语义必须一致，由 `host_contract_gate` 门禁覆盖。

## 2.8 配置片段（`SourceConfig.probe`）

```jsonc
"probe": {
  "enabled": true,
  "level": "L1",                 // L0 不验 / L1 Range 探活 / L2 保留位（不实现）
  "perChannelMax": 5,            // 1..20
  "hostCacheTtlMs": 300000,      // 5 min
  "concurrency": 4,              // 1..16
  "intervalMs": 200,
  "failCodes": [403,404,502,503],
  "frozenAfter": 3,
  "userAgent": "FluxHub/0.6"
}
```

**校验**：`perChannelMax` 1..20、`concurrency` 1..16、`level ∈ {L0,L1,L2}`、`failCodes` 每项 100..599、整份配置序列化后 ≤ `PLUGIN_CONFIG_MAX_BYTES`（32 KiB）。

## 2.9 验效单元测试清单（编码后必跑）

| 用例 | 前置 | 操作 | 预期 |
| --- | --- | --- | --- |
| Range 请求构造 | fake transport 记录请求 | `probe_one` | `method=Get`，headers 含 `Range: bytes=0-0` 和 UA |
| 2xx 通过 | fake 返回 `status=200, body="x"` | `probe_one` | `passed()=true`，`has_body=true` |
| 空 body 不通过 | fake 返回 `status=200, body=""` | `probe_one` | `passed()=false` |
| 非 2xx 不通过 | fake 返回 `status=404` | `probe_one` | `passed()=false`，`status=404` 供 failCodes |
| 超时映射 | fake 返回 `Err(Timeout)` | `probe_one` | `error_code="E_SOURCE_TIMEOUT"` |
| 网络错误映射 | fake 返回 `Err(Network("x"))` / `Err(Http(500))` | `probe_one` | `error_code="E_SOURCE_NETWORK"` |
| Host 缓存命中 | 同 host 两条 URL | 连续两次探活 | 只 `fetch` 1 次，第二条复用 `ProbeResult` |
| Host 缓存过期 | `checked_at + ttl < now` | 再探活 | 重新 `fetch` |
| 每频道上限 | 同频道 8 条线路，`perChannelMax=5` | 探活编排 | 只探 5 条 |
| suspect 迁移 | 单次 failCode | 状态机 | `suspect`，不进主线路 |
| frozen 迁移 | 连续 `frozenAfter` 次失败 | 状态机 | `frozen`，不拉取不验效 |
| 解冻重试 | frozen 且 TTL 到期 | 下一轮 | 自动回 `active` 重试 |
| 白名单跳过 | URL 命中 `whitelist` | 探活编排 | 不调用 `fetch`，直接 `active` |
| 并发上限 | 16 条待探，`concurrency=4` | 探活编排 | 同时在途 ≤ 4 |
| Progress 事件 | 七段流水线跑一轮 | 观察事件 | 收到 `source:progress`，stage 覆盖 fetch→probe→merge |

---

# 第二部分 · 去重（Dedup）实现规格

## 3.1 四层去重总览

去重不是一个函数，而是分布在流水线四层，各层键不同、互不替代：

| 层 | 位置 | 去重键 | 目的 | 数据落点 |
| --- | --- | --- | --- | --- |
| ① 发现层 | `source_discover` 产出候选后 | `normalize_url(候选.url)` | 同一订阅被多个发现器命中只留一条 | `candidates[]` 去重 |
| ② 用户覆盖层 | 发现时对照 `dismissed[]` | `normalize_url` | 用户删过的源不自动加回 | `config.dismissed[]` |
| ③ 验效层 | 探活时对照 Host 缓存 | `host_key(url)` | 同 host 多流复用一次探测 | 内存缓存 |
| ④ 发布层 | 合并后写播放列表前 | `channel_key(item)` + 线路择优 | 同频道多条线路择优保留 `keepMaxV4/V6` | `Playlist.items` |

**幂等**横贯四层：连点「更新」两次，结果集合与报告稳定（不追加、不重复）。

## 3.2 URL 归一化 `normalize_url`（①②层共用，纯函数）

用于「同一个订阅地址」的判等。规则按序执行，编码时逐条单测：

1. `trim()` 首尾空白；
2. scheme 转小写（`HTTP://` → `http://`）；
3. host 转小写（含 IPv6 方括号保留）；
4. 去默认端口（`http:80` / `https:443`），非默认端口保留；
5. 去 fragment（`#` 及其后）；
6. query 参数按 key 字典序重排（`?b=2&a=1` → `?a=1&b=2`），保留 value；
7. 去跟踪参数（默认 `utm_source` / `utm_medium` / `utm_campaign` / `fbclid` / `gclid`），可配；
8. 百分号编码统一大写（`%2f` → `%2F`）；
9. **不**去尾斜杠（`/a` 与 `/a/` 可能不同资源）、**不**做 DNS 解析、不展开短链。

```rust
fn normalize_url(url: &str) -> String {
    let s = url.trim();
    // 2-9 步用 url::Url 解析 + 手工 query 重排实现；
    // 解析失败时只做 1 + scheme/host 小写 + 去 fragment 的降级归一化。
    // 返回值必须是去掉跟踪参数、query 有序的规范串。
    // TODO(编码): 见 §3.5 单测表逐项锁定行为。
}
```

> 与 `host_key`（§2.4）的区别：`normalize_url` 保留完整路径与 query，用于判等；`host_key` 只取 host+port，用于缓存聚合。

## 3.3 频道身份键 `channel_key`（④层核心）

**源码陷阱**：`SourceItem` 没有独立 `tvg-id` 字段；`parse_m3u` 把 `tvg-id` 写进 `id`，无 id 时写 `m3u-{fxhash(url)}`（`core_m3u.rs:102,107-109`）。若直接拿 `id` 当跨源身份键，fallback 哈希会导致同一频道在所有源里都不相等、永远合并不了。

因此 `channel_key` 规则：

```
1. 若 item.id 非空且不以 "m3u-" 开头 → key = "tvg:" + item.id   // 真 tvg-id
2. 否则 → key = "name:" + canon(item.title)                     // fallback 用归一频道名
3. canon(name)：繁→简、去 "US:"/"[UK]" 等前缀、去 HD/FHD/4K 质量标记、
   套 aliases 精确映射 + aliasRegex 正则替换（配置提供）
```

```rust
fn channel_key(item: &SourceItem, aliases: &AliasRules) -> String {
    if !item.id.is_empty() && !item.id.starts_with("m3u-") {
        return format!("tvg:{}", item.id.to_ascii_lowercase());
    }
    format!("name:{}", canon_name(&item.title, aliases))
}
```

- 未匹配分类：既无 tvg-id 又无法归一的条目 → 落入「未匹配」，不参与合并但不丢弃（借鉴 iptv-api `open_unmatch_category`）。
- EPG 对齐：按 `channel_key` 查 `epg_channels`（`{id,name}`），命中则回填 `logo`（fanmingming 模板）与 `matchedEpg` 计数；不新增 `SourceItem` 字段（§1 锚点、设计稿 §4.6）。

## 3.4 dismissed（用户覆盖优先）

- **写入**：`source_candidate_dismiss{pluginId,url}` 把 `normalize_url(url)` 追加进 `config.dismissed[]`（去重后），`source_config_set` 持久化到 `plugin_config` 表（≤32 KiB）。
- **读取**：`source_discover` 产出候选后，对每个候选算 `normalize_url`，命中 `dismissed` 即跳过，不进候选清单。
- **语义**：用户手动删除的源**永不自动加回**（LibreTV 原则）；即使上游仍返回该 URL，发现层也过滤掉。
- **二次确认**：删除候选需前端确认条（沿用 EPG 清空模式），防误触。

## 3.5 去重单元测试清单（编码后必跑）

**URL 归一化**

| 输入 | 预期输出 |
| --- | --- |
| ` HTTP://Example.COM:80/a/#frag ` | `http://example.com/a/` |
| `https://EXAMPLE.com:443/a?b=2&a=1#x` | `https://example.com/a?a=1&b=2` |
| `https://x.com/a?utm_source=f&id=7&fbclid=q` | `https://x.com/a?id=7` |
| `http://x.com/p%2fq` | `http://x.com/p%2Fq` |
| `http://x.com/a` vs `http://x.com/a/` | 两者**不相等**（尾斜杠保留） |
| 非法串 `not a url` | 降级归一化，不 panic |

**频道身份键**

| SourceItem | 预期 key |
| --- | --- |
| `id="cctv1"` | `tvg:cctv1` |
| `id="m3u-1a2b3c"`（fallback） + `title="CCTV文化精品"` + 别名映射 | `name:央视文化精品` |
| `id=""` + `title="CCTV-13 新闻 HD"` | `name:cctv-13 新闻`（质量标记剥离，具体归一规则按 canon） |

**四层去重 / 幂等**

| 用例 | 前置 | 预期 |
| --- | --- | --- |
| 发现层去重 | 两个发现器返回同一 URL（大小写/端口不同） | 候选清单只 1 条 |
| dismissed 跳过 | `dismissed` 含某 URL，重新发现 | 该源不出现 |
| Host 缓存 | 同 host 5 条线路 | 只探 1 次（与 §2.9 共用） |
| 线路择优 | 同频道 5 条 V4 + 3 条 V6，`keepMaxV4=3,keepMaxV6=2` | 结果 3+2 条 |
| 幂等 | 连点更新 2 次 | 播放列表条目数与集合不变，报告稳定 |
| 坏下载不去重覆盖 | 上游返回 HTML 错误页 | 本轮失败，当前列表不变（P7） |

## 3.6 去重函数清单（新增到 `plugins/source_iptv.rs`）

```rust
fn normalize_url(url: &str) -> String;                 // §3.2
fn host_key(url: &str) -> String;                      // §2.4（探活用，导出复用）
fn canon_name(title: &str, aliases: &AliasRules) -> String; // §3.3
fn channel_key(item: &SourceItem, aliases: &AliasRules) -> String; // §3.3
fn dedup_candidates(cands: Vec<SourceCandidate>, dismissed: &[String]) -> Vec<SourceCandidate>; // ①②层
fn select_lines(
    grouped: &HashMap<String, Vec<SourceItem>>,
    probes: &HashMap<String, ProbeResult>,
    cfg: &NormalizeConfig,
) -> Vec<SourceItem>;  // ④层：每频道择优保留 keepMaxV4/V6
```

---

## 4. 改动清单（函数级，本轮不执行）

| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/plugins/source_iptv.rs`（新建） | §2.2 数据结构、§2.3 `probe_one`、§2.4 `host_key`、§3.2-3.6 全部去重纯函数 + `SourceProvider::list()` |
| `src-tauri/src/seam/source.rs` | `SourceEvent` 新增 `Progress` 变体及 `topic()`/`payload()` 分支（§2.7）；不动 `SourceTransport` 契约 |
| `src-tauri/src/shell/host_api.rs` | 命令进 `SHARED_COMMANDS` + `dispatch_shared`；探活/去重纯函数由插件调用，命令层只包 JSON |
| `windows-shell/src/net_transport.rs`（新建） | 共享 WinHTTP 基础设施，**双入口**：① `download_bytes(url,limits)->Vec<u8>` 供 EPG（原始 gzip 字节，含重定向/代理/超时/status=200 的 51zmt 5 处行为）；② `impl SourceTransport::fetch` 供爬取，Range 首字节按 `from_utf8_lossy` 填 body（§2.3）。详见上游 §2.2 |
| `windows-shell/src/epg_fetch.rs` | 仅把 `download(&target)` 换成 `net_transport::download_bytes(...)`；`parse_url`/`fetch_and_import` 不动，禁止让 gzip 字节经过 `body:String`；抽完重跑 ignored 测试 `fetch_real_epg_is_gzip`（覆盖 51zmt 301 + gzip + 入库） |
| `src-tauri/tests/host_contract_gate.rs` | `Progress` 事件、`source:progress` 三壳一致、覆盖需二次确认门禁 |
| `src-tauri/tests/source_probe_dedup.rs`（新建） | §2.9 + §3.5 两张单测表落为 `#[test]` |
| `src/lib/stores/sourceStore.ts`（新建） | 验效开关/报告、`dismissed` 封装（沿用设计稿 §9） |
| `src/lib/components/SourceManager.svelte`（新建） | 探活按钮、去重后的候选清单、报告条（沿用设计稿 §9） |

---

## 5. 验收标准（编码完成的判据）

1. §2.9 与 §3.5 两张单测表全部 `#[test]` 通过：`cargo test --offline --no-default-features --lib`。
2. `host_contract_gate` 通过：`source:progress` 事件三壳一致、命令全进共享表。
3. `npm run check` 与 `npm run probe:win` 通过；bridge mock 对 `source_refresh` 明确报错，不伪造成功。
4. 真实网络冒烟：配 1 个公开 m3u 地址 → 探活产出 `ProbeResult` → 去重后写播放列表 → 连点更新两次结果不变。
5. 按大改动流程出 MSI + 用户级覆盖安装 + `explorer.exe` 启动验证（沿用既定升级流程）。

---

## 6. 源码核对记录（本轮新增事实，配合上游 §13）

| # | 本文声明 | 核对结果 | 处理 |
| --- | --- | --- | --- |
| Q | `HttpMethod` 无 HEAD | ✅ `source.rs:40-43` 只有 `Get`/`Post` | 探活改 `GET + Range`（§2.3），纠正设计稿 HEAD 措辞 |
| R | `HttpResponse` 无响应头、body:String | ✅ `source.rs:68-72` | 壳体 `from_utf8_lossy` 填 body，内核只看 status + 长度（§2.3） |
| S | `tvg-id` 与 fallback 都在 `SourceItem.id` | ✅ `core_m3u.rs:102,107-109`：`id=tvg_id` 否则 `m3u-{fxhash(url)}` | `channel_key` 用 `m3u-` 前缀识别 fallback（§3.3） |
| T | `SourceEvent` 现只有 2 变体 | ✅ `source.rs:284-287`：`Loaded`/`Error` | 明确「新增 Progress」（§2.7） |
| U | `SourceTransport` 契约不改 | ✅ `source.rs:88-90`；Range 行为是壳体实现细节 | 不新增 trait 方法，避免三壳契约分叉 |
| V | M3U 不解压 gzip、16 MiB 上限 | ✅ `playlist.rs:90,130` + 上游 §13-D | 探活只读首字节，与解码路径解耦（§2.2） |
| W | `net_transport` 双入口，EPG 不能走 `fetch` | ❌ 原设计只写「抽为 SourceTransport 供 EPG 与爬取共用」：EPG 的 gzip 字节经 `body:String` 会破坏魔数 → 51zmt 断链（实际 `epg_fetch.rs:120,196-211` 返回 `Vec<u8>`、`:160-170` 跟随 301、`:128` 系统代理） | §2.3 补边界 + 上游 §2.2 双入口：① `download_bytes()->Vec<u8>` 供 EPG，② `fetch` 供爬取；51zmt 5 处行为逐字保留 + ignored 测试回归 |

**未改动源码**：本轮全部为只读核对 + 写本文档；未改代码、未构建、未安装。上游设计稿 `docs/design-source-crawl-optimization-2026-12-17.md` 中「HTTP HEAD 探活」措辞以本文 §2.3 为准。

---

## 7. 结论

验效与去重两块已下沉到函数级：验效收敛为「GET+Range 探活 → Host 缓存 → 状态机联动 → 择优评分」四步，去重拆成「发现 / dismissed / Host 缓存 / 发布」四层并给出各自的键。所有签名与源码逐字对齐（`SourceTransport`、`HttpResponse`、`SourceItem`、`SourceEvent` 均已核对），并补上了设计稿未覆盖的 4 个源码事实（无 HEAD、body:String、tvg-id 落点、事件变体数）。

**本轮仅写规格，未改代码、未构建、未安装。**
