//! 点播源聚合（builtin `com.acme.vodhub`）：配置校验、发现器、探活、片库投影与六方法组合。
//!
//! 设计权威：`design/windows/vod.md` §5（v0.6）。本模块只放**纯逻辑**，网络一律经
//! [`SourceTransport`] 由壳侧注入（`windows-shell/src/net_transport.rs` 的 7 条
//! `source_vod_*` 命令）；不建表、片库只是进程内投影，配置仍存 `plugin_config`
//! （`pluginId = com.acme.vodhub`，≤ 32 KiB，读写复用既有 `plugin_config_get/set`）。
//!
//! 六方法组合规则：
//! - `list`：`sourceId` 省略时取片库首个源；Xtream 源省略 `category` 时取 `vod`（电影）列表，
//!   传 `category = "series"` 取剧集总表（点播页只看点播，不落 live）；
//! - `search`：只搜已入库源（片库为空时退回配置里 enabled 的源），逐源 `search` 后带 `sourceId`，
//!   跨源**默认不合并**（`dedup.mergeByTitle=false`）；单源失败记入 `errors`，全失败才返回 `Err`；
//! - `detail`：`meta` 走 `get_meta`（LibreTV 未实现 → 用当前页列表条目兜底），分集只对 Xtream
//!   `xtream-series-*` 条目调用 `get_episodes`，按 `(season, number)` 排序；
//! - `resolve`：`target.type = "item" | "episode"` 二选一；episode 经
//!   [`episode_to_item`] 适配为 `SourceItem` 再 `resolve_play`（R4）。
use super::check_regex;
use crate::plugins::s4_sources::{LibreTvSource, XtreamConfig, XtreamSource};
use crate::plugins::s4_tvbox::BoxSource;
use crate::plugins::source_iptv::normalize_url;
use crate::seam::source::{
    validate_item, Episode, HttpRequest, ListRequest, PlayTarget, SourceError, SourceMeta,
    SourcePage, SourceProvider, SourceTransport, TransportError,
};
use crate::seam::{SourceItem, SourceKind};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

/// 内置插件 id（`plugin_config` 命名空间，也是 7 条命令的 `pluginId` 入参）。
pub const PLUGIN_ID: &str = "com.acme.vodhub";
pub const CONFIG_VERSION: u32 = 1;
/// 配置序列化上限，与 `host_api::PLUGIN_CONFIG_MAX_BYTES` 一致（32 KiB）。
pub const CONFIG_MAX_BYTES: usize = 32 * 1024;
/// 单次 `source_vod_discover` 最多返回的候选数。
pub const DISCOVER_MAX_CANDIDATES: usize = 100;
/// CMS 首页发现器的默认提取规则（配置里 `extractRules` 为空时使用）。
pub const DEFAULT_CMS_RULE: &str = r#"https?://[^\s"'<>]+api\.php/provide/vod"#;
/// 已知品牌：`xtream` / `libretv` / `tvbox` 都可执行（tvbox 用内核 QuickJS 跑 BoxJS，跨平台）。
pub const KNOWN_BRANDS: &[&str] = &["xtream", "libretv", "tvbox"];

fn d_version() -> u32 {
    CONFIG_VERSION
}
fn d_true() -> bool {
    true
}
fn d_sample_size() -> u32 {
    12
}
fn d_concurrency() -> u32 {
    4
}
fn d_interval_ms() -> u64 {
    200
}
fn d_timeout_ms() -> u64 {
    15_000
}
fn d_max_bytes_per_source() -> usize {
    33_554_432
}
fn d_user_agent() -> String {
    "FluxHub/0.6".into()
}
fn d_priority_weights() -> BTreeMap<String, u32> {
    let mut m = BTreeMap::new();
    m.insert("source".into(), 3);
    m.insert("category".into(), 1);
    m
}

// ---------------------------------------------------------------------------
// 配置 schema（旧稿 §7 + vod.md §5.4；camelCase 与前端一致）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VodSourceEntry {
    pub id: String,
    /// `xtream` | `libretv` | `tvbox`。
    pub brand: String,
    pub base_url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    /// BoxJS 脚本源码（仅 `tvbox` 使用；空 → 探活明确报 E_SOURCE_INCOMPATIBLE）。
    #[serde(default)]
    pub script: String,
    /// 展示名（缺省按品牌 + 主机名派生）。
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub priority: u8,
    #[serde(default = "d_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VodDiscoveryEntry {
    pub id: String,
    /// `subscribe_json` | `cms_home`。
    pub kind: String,
    pub url: String,
    #[serde(default = "d_true")]
    pub enabled: bool,
    #[serde(default)]
    pub extract_rules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VodProbeConfig {
    #[serde(default = "d_true")]
    pub enabled: bool,
    #[serde(default = "d_sample_size")]
    pub sample_size: u32,
    #[serde(default = "d_concurrency")]
    pub concurrency: u32,
    #[serde(default = "d_interval_ms")]
    pub interval_ms: u64,
    #[serde(default = "d_timeout_ms")]
    pub timeout_ms: u64,
}

impl Default for VodProbeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sample_size: d_sample_size(),
            concurrency: d_concurrency(),
            interval_ms: d_interval_ms(),
            timeout_ms: d_timeout_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VodDedupConfig {
    /// 跨源合并默认关闭（不同源同名片不合并，`series_key` 保留 `sourceId` 前缀）。
    #[serde(default)]
    pub merge_by_title: bool,
    #[serde(default = "d_priority_weights")]
    pub priority_weights: BTreeMap<String, u32>,
}

impl Default for VodDedupConfig {
    fn default() -> Self {
        Self {
            merge_by_title: false,
            priority_weights: d_priority_weights(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VodLimitsConfig {
    #[serde(default = "d_max_bytes_per_source")]
    pub max_bytes_per_source: usize,
    #[serde(default = "d_user_agent")]
    pub user_agent: String,
}

impl Default for VodLimitsConfig {
    fn default() -> Self {
        Self {
            max_bytes_per_source: d_max_bytes_per_source(),
            user_agent: d_user_agent(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VodHubConfig {
    #[serde(default = "d_version")]
    pub version: u32,
    #[serde(default)]
    pub sources: Vec<VodSourceEntry>,
    #[serde(default)]
    pub discovery: Vec<VodDiscoveryEntry>,
    #[serde(default)]
    pub dismissed: Vec<String>,
    #[serde(default)]
    pub probe: VodProbeConfig,
    #[serde(default)]
    pub dedup: VodDedupConfig,
    #[serde(default)]
    pub limits: VodLimitsConfig,
}

impl Default for VodHubConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            sources: Vec::new(),
            discovery: Vec::new(),
            dismissed: Vec::new(),
            probe: VodProbeConfig::default(),
            dedup: VodDedupConfig::default(),
            limits: VodLimitsConfig::default(),
        }
    }
}

/// JSON → 配置：形状错误/校验失败整份拒收（不做部分修补）。
pub fn parse_config(raw: &Value) -> Result<VodHubConfig, String> {
    if !raw.is_object() {
        return Err("config 必须是对象".into());
    }
    let mut cfg: VodHubConfig =
        serde_json::from_value(raw.clone()).map_err(|e| format!("配置解析失败：{e}"))?;
    validate_config(&cfg)?;
    cfg.version = CONFIG_VERSION;
    Ok(cfg)
}

pub fn config_to_json(cfg: &VodHubConfig) -> Value {
    serde_json::to_value(cfg).unwrap_or_else(|_| json!({}))
}

/// 纯校验（`vod.md` §5.4）：品牌、范围、正则先编译、序列化 ≤ 32 KiB；失败整份拒收。
pub fn validate_config(cfg: &VodHubConfig) -> Result<(), String> {
    let mut ids: HashSet<&str> = HashSet::new();
    for s in &cfg.sources {
        let id = s.id.trim();
        if id.is_empty() {
            return Err("source id 不能为空".into());
        }
        if !ids.insert(id) {
            return Err(format!("source id 重复：{id}"));
        }
        let brand = s.brand.to_ascii_lowercase();
        if !KNOWN_BRANDS.contains(&brand.as_str()) {
            return Err(format!("source {id} brand 不支持：{}", s.brand));
        }
        let base = s.base_url.trim();
        if base.is_empty() {
            return Err(format!("source {id} baseUrl 为空"));
        }
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(format!("source {id} baseUrl 必须是 http(s) 地址"));
        }
        if s.priority > 100 {
            return Err(format!("source {id} priority 超过 100"));
        }
    }
    let mut dids: HashSet<&str> = HashSet::new();
    let mut regex_count = 0usize;
    for d in &cfg.discovery {
        let id = d.id.trim();
        if id.is_empty() {
            return Err("discovery id 不能为空".into());
        }
        if !dids.insert(id) {
            return Err(format!("discovery id 重复：{id}"));
        }
        if !matches!(d.kind.as_str(), "subscribe_json" | "cms_home") {
            return Err(format!("discovery {id} kind 不支持：{}", d.kind));
        }
        let url = d.url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(format!("discovery {id} url 必须是 http(s) 地址"));
        }
        for r in &d.extract_rules {
            check_regex(r)?;
            regex_count += 1;
        }
    }
    if regex_count > 50 {
        return Err("正则总条数超过 50".into());
    }
    let p = &cfg.probe;
    if !(1..=100).contains(&p.sample_size) {
        return Err("probe.sampleSize 必须在 1..=100".into());
    }
    if !(1..=16).contains(&p.concurrency) {
        return Err("probe.concurrency 必须在 1..=16".into());
    }
    if p.interval_ms > 5_000 {
        return Err("probe.intervalMs 必须在 0..=5000".into());
    }
    if !(3_000..=120_000).contains(&p.timeout_ms) {
        return Err("probe.timeoutMs 必须在 3000..=120000".into());
    }
    let l = &cfg.limits;
    if l.max_bytes_per_source < 4_096 || l.max_bytes_per_source > 33_554_432 {
        return Err("limits.maxBytesPerSource 必须在 4096..=33554432".into());
    }
    if l.user_agent.trim().is_empty() || l.user_agent.len() > 200 {
        return Err("limits.userAgent 不能为空且不超过 200 字符".into());
    }
    let bytes = config_to_json(cfg).to_string().len();
    if bytes > CONFIG_MAX_BYTES {
        return Err(format!(
            "配置超过上限（{bytes} > {CONFIG_MAX_BYTES} 字节）"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 去重键（旧稿 §6.2：剧集结构，不复用直播 channel_key）
// ---------------------------------------------------------------------------

/// 源身份键：`{brand}|{normalize_url(baseUrl)}`（跨发现器命中同源时去重）。
pub fn source_key(brand: &str, base_url: &str) -> String {
    format!(
        "{}|{}",
        brand.to_ascii_lowercase(),
        normalize_url(base_url.trim())
    )
}

/// 剧集/影片身份键：`{sourceId}::{mediaId}`（保留源前缀，防跨源误合并）。
pub fn series_key(source_id: &str, media_id: &str) -> String {
    format!("{source_id}::{media_id}")
}

/// 分集身份键：`{series_key}::S{season}E{number}`。
pub fn episode_key(sk: &str, season: u32, number: u32) -> String {
    format!("{sk}::S{season}E{number}")
}

fn default_label(brand: &str, base_url: &str) -> String {
    let host = base_url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(base_url)
        .split('/')
        .next()
        .unwrap_or(base_url);
    if host.is_empty() {
        brand.to_string()
    } else {
        format!("{brand} · {host}")
    }
}

fn source_label(entry: &VodSourceEntry) -> String {
    let l = entry.label.trim();
    if l.is_empty() {
        default_label(&entry.brand, &entry.base_url)
    } else {
        l.to_string()
    }
}

// ---------------------------------------------------------------------------
// 发现（subscribe_json / cms_home）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VodCandidate {
    /// `source_key(brand, baseUrl)`。
    pub key: String,
    pub brand: String,
    pub base_url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    pub label: String,
    /// 产出该候选的 discovery 条目 id。
    pub from: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VodDiscoveryError {
    pub entry_id: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverReport {
    pub candidates: Vec<VodCandidate>,
    pub dismissed: Vec<String>,
    pub errors: Vec<VodDiscoveryError>,
}

fn jstr(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn jstr_any(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| jstr(v, k))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn err_of(e: &SourceError) -> (String, String) {
    (e.code().to_string(), e.to_string())
}

fn fetch_text(t: &mut dyn SourceTransport, req: &HttpRequest) -> Result<String, SourceError> {
    let resp = t.fetch(req).map_err(SourceError::from)?;
    if resp.status >= 400 {
        return Err(SourceError::Network(format!("HTTP {}", resp.status)));
    }
    Ok(resp.body)
}

/// 展开全部启用的发现器：候选按 `source_key` 去重、跳过 `dismissed` 与已配置源；只发现不入库。
pub fn discover(t: &mut dyn SourceTransport, cfg: &VodHubConfig) -> DiscoverReport {
    let mut out = DiscoverReport {
        candidates: Vec::new(),
        dismissed: cfg.dismissed.clone(),
        errors: Vec::new(),
    };
    let mut seen: HashSet<String> = HashSet::new();
    for s in &cfg.sources {
        seen.insert(source_key(&s.brand, &s.base_url));
    }
    let dismissed: HashSet<&str> = cfg.dismissed.iter().map(|s| s.as_str()).collect();
    let mut push = |c: &mut Vec<VodCandidate>, cand: VodCandidate| -> bool {
        if c.len() >= DISCOVER_MAX_CANDIDATES {
            return false;
        }
        if !seen.insert(cand.key.clone()) {
            return true;
        }
        if dismissed.contains(cand.key.as_str()) {
            return true;
        }
        c.push(cand);
        true
    };
    for d in &cfg.discovery {
        if !d.enabled {
            continue;
        }
        match d.kind.as_str() {
            "subscribe_json" => {
                let req = HttpRequest::get(d.url.trim()).with_header("Accept", "application/json");
                let body = match fetch_text(t, &req) {
                    Ok(b) => b,
                    Err(e) => {
                        let (code, message) = err_of(&e);
                        out.errors
                            .push(VodDiscoveryError { entry_id: d.id.clone(), code, message });
                        continue;
                    }
                };
                let v: Value = match serde_json::from_str(&body) {
                    Ok(v) => v,
                    Err(e) => {
                        out.errors.push(VodDiscoveryError {
                            entry_id: d.id.clone(),
                            code: "E_SOURCE_PARSE".into(),
                            message: format!("subscribe_json 解析失败：{e}"),
                        });
                        continue;
                    }
                };
                let arr = v
                    .as_array()
                    .or_else(|| v.get("sources").and_then(Value::as_array))
                    .or_else(|| v.get("data").and_then(Value::as_array))
                    .or_else(|| v.pointer("/data/sources").and_then(Value::as_array));
                let Some(arr) = arr else {
                    out.errors.push(VodDiscoveryError {
                        entry_id: d.id.clone(),
                        code: "E_SOURCE_PARSE".into(),
                        message: "subscribe_json 未找到源数组（顶层数组 / sources / data）".into(),
                    });
                    continue;
                };
                for item in arr {
                    let brand = jstr_any(item, &["brand", "type"]).to_ascii_lowercase();
                    if !KNOWN_BRANDS.contains(&brand.as_str()) {
                        continue;
                    }
                    let base = jstr_any(item, &["baseUrl", "base_url", "url"]);
                    if !(base.starts_with("http://") || base.starts_with("https://")) {
                        continue;
                    }
                    let label = jstr_any(item, &["label", "name"]);
                    let key = source_key(&brand, &base);
                    let derived = default_label(&brand, &base);
                    let cand = VodCandidate {
                        key,
                        brand,
                        base_url: base.clone(),
                        username: jstr(item, "username"),
                        password: jstr(item, "password"),
                        label: if label.is_empty() { derived } else { label },
                        from: d.id.clone(),
                    };
                    if !push(&mut out.candidates, cand) {
                        break;
                    }
                }
            }
            "cms_home" => {
                let body = match fetch_text(t, &HttpRequest::get(d.url.trim())) {
                    Ok(b) => b,
                    Err(e) => {
                        let (code, message) = err_of(&e);
                        out.errors
                            .push(VodDiscoveryError { entry_id: d.id.clone(), code, message });
                        continue;
                    }
                };
                let rules: Vec<String> = if d.extract_rules.is_empty() {
                    vec![DEFAULT_CMS_RULE.to_string()]
                } else {
                    d.extract_rules.clone()
                };
                for rule in rules {
                    let re = match Regex::new(&rule) {
                        Ok(re) => re,
                        Err(e) => {
                            out.errors.push(VodDiscoveryError {
                                entry_id: d.id.clone(),
                                code: "E_SOURCE_PARSE".into(),
                                message: format!("提取规则编译失败：{e}"),
                            });
                            continue;
                        }
                    };
                    for m in re.find_iter(&body) {
                        let raw = m.as_str().trim_end_matches(|c: char| {
                            matches!(c, ')' | ']' | '"' | '\'' | '<' | '>' | ',' | '，' | '。' | ';')
                        });
                        let url = raw.trim();
                        if !(url.starts_with("http://") || url.starts_with("https://")) {
                            continue;
                        }
                        let key = source_key("libretv", url);
                        let cand = VodCandidate {
                            key,
                            brand: "libretv".into(),
                            base_url: url.to_string(),
                            username: String::new(),
                            password: String::new(),
                            label: default_label("libretv", url),
                            from: d.id.clone(),
                        };
                        if !push(&mut out.candidates, cand) {
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 探活（§6.1：复用 list() 首屏，不使用 HEAD / Range）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VodProbe {
    pub id: String,
    pub brand: String,
    pub label: String,
    pub ok: bool,
    pub categories: Vec<String>,
    pub sample_count: usize,
    pub latency_ms: u64,
    pub code: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub probes: Vec<VodProbe>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VodCommitFailure {
    pub id: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitReport {
    pub committed: usize,
    pub libraries: VodLibrary,
    pub failed: Vec<VodCommitFailure>,
    pub elapsed_ms: u64,
}

/// 片库源摘要（§6.3 `VodLibrary.sources[]` 的进程内投影，不落盘）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VodLibrarySource {
    pub id: String,
    pub brand: String,
    pub label: String,
    pub categories: Vec<String>,
    pub item_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VodLibrary {
    pub sources: Vec<VodLibrarySource>,
    pub active_source_id: Option<String>,
}

enum Provider {
    Xtream(Box<XtreamSource>),
    LibreTv(Box<LibreTvSource>),
    TvBox(Box<BoxSource>),
}

impl Provider {
    fn as_provider(&mut self) -> &mut dyn SourceProvider {
        match self {
            Provider::Xtream(x) => x.as_mut(),
            Provider::LibreTv(l) => l.as_mut(),
            Provider::TvBox(b) => b.as_mut(),
        }
    }
    fn is_xtream(&self) -> bool {
        matches!(self, Provider::Xtream(_))
    }
}

/// 按品牌构造源适配器；`tvbox` 走内核 QuickJS 跑 BoxJS（脚本为空明确报 E_SOURCE_INCOMPATIBLE）。
fn build_provider(e: &VodSourceEntry) -> Result<Provider, SourceError> {
    match e.brand.to_ascii_lowercase().as_str() {
        "xtream" => Ok(Provider::Xtream(Box::new(XtreamSource::new(XtreamConfig {
            base: e.base_url.trim().to_string(),
            username: e.username.clone(),
            password: e.password.clone(),
            live_ext: "ts".into(),
            vod_ext: "mkv".into(),
            series_ext: "mkv".into(),
        })))),
        "libretv" => Ok(Provider::LibreTv(Box::new(LibreTvSource::new(
            e.base_url.trim(),
        )))),
        "tvbox" => {
            if e.script.trim().is_empty() {
                return Err(SourceError::Incompatible(
                    "TVBox 脚本源需要 BoxJS 脚本（请在源配置里粘贴脚本）".into(),
                ));
            }
            Ok(Provider::TvBox(Box::new(BoxSource::new(&e.script))))
        }
        other => Err(SourceError::Incompatible(format!("未知品牌：{other}"))),
    }
}

fn distinct_groups(items: &[SourceItem]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for it in items {
        if let Some(g) = it.group.as_ref() {
            let g = g.trim();
            if !g.is_empty() && seen.insert(g.to_string()) {
                out.push(g.to_string());
            }
        }
    }
    out
}

fn probe_entry(
    entry: &VodSourceEntry,
    t: &mut dyn SourceTransport,
    sample_size: u32,
) -> VodProbe {
    let t0 = Instant::now();
    let mut p = VodProbe {
        id: entry.id.clone(),
        brand: entry.brand.to_ascii_lowercase(),
        label: source_label(entry),
        ok: false,
        categories: Vec::new(),
        sample_count: 0,
        latency_ms: 0,
        code: None,
        message: None,
    };
    let mut prov = match build_provider(entry) {
        Ok(p) => p,
        Err(e) => {
            p.latency_ms = t0.elapsed().as_millis() as u64;
            p.code = Some(e.code().to_string());
            p.message = Some(e.to_string());
            return p;
        }
    };
    let req = ListRequest {
        category: None,
        page: 1,
        page_size: sample_size.max(1),
    };
    match prov.as_provider().list(t, &req) {
        Ok(page) => {
            p.sample_count = page.items.len();
            p.categories = distinct_groups(&page.items);
            p.ok = !page.items.is_empty();
            if !p.ok {
                p.code = Some("E_SOURCE_NO_RESULT".into());
                p.message = Some("探活返回空列表".into());
            }
        }
        Err(e) => {
            p.code = Some(e.code().to_string());
            p.message = Some(e.to_string());
        }
    }
    p.latency_ms = t0.elapsed().as_millis() as u64;
    p
}

/// 单源探活（壳侧可按 `probe.concurrency` 分片并发调用：每片自带一个 transport）。
pub fn probe_one(
    entry: &VodSourceEntry,
    t: &mut dyn SourceTransport,
    sample_size: u32,
) -> VodProbe {
    probe_entry(entry, t, sample_size)
}

/// 未知源 id 的探活条目（壳侧分片探活构造顺序保持时复用）。
pub fn probe_missing(id: &str) -> VodProbe {
    VodProbe {
        id: id.to_string(),
        brand: String::new(),
        label: String::new(),
        ok: false,
        categories: Vec::new(),
        sample_count: 0,
        latency_ms: 0,
        code: Some("E_SOURCE_NOT_FOUND".into()),
        message: Some(format!("配置里没有源 {id}")),
    }
}

// ---------------------------------------------------------------------------
// JSON 输出形状（SourceItem / SourcePage / SourceMeta / Episode / PlayTarget 无 Serialize）
// ---------------------------------------------------------------------------

pub fn item_json(it: &SourceItem, source_id: Option<&str>) -> Value {
    let mut o = json!({
        "id": it.id,
        "kind": it.kind.as_str(),
        "title": it.title,
        "url": it.url,
        "group": it.group,
        "logo": it.logo,
        "needResolve": it.need_resolve,
    });
    if let Some(sid) = source_id {
        o["sourceId"] = json!(sid);
    }
    o
}

pub fn page_json(p: &SourcePage, source_id: Option<&str>) -> Value {
    let mut o = json!({
        "items": p.items.iter().map(|i| item_json(i, source_id)).collect::<Vec<_>>(),
        "page": p.page,
        "hasMore": p.has_more,
        "total": p.total,
    });
    if let Some(sid) = source_id {
        o["sourceId"] = json!(sid);
    }
    o
}

pub fn meta_json(m: &SourceMeta) -> Value {
    json!({
        "id": m.id,
        "title": m.title,
        "plot": m.plot,
        "year": m.year,
        "poster": m.poster,
        "group": m.group,
        "episodeCount": m.episode_count,
    })
}

/// 分集 JSON 字段沿用 `Episode` 自身序列化的 snake_case（`series_id` / `need_resolve`），
/// 与 seam 契约一致；入参解析对 camelCase 也宽容（见 [`parse_episode_json`]）。
pub fn episode_json(e: &Episode) -> Value {
    json!({
        "id": e.id,
        "series_id": e.series_id,
        "title": e.title,
        "season": e.season,
        "number": e.number,
        "url": e.url,
        "need_resolve": e.need_resolve,
    })
}

pub fn play_target_json(t: &PlayTarget) -> Value {
    json!({
        "url": t.url,
        "headers": t.headers.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
    })
}

fn parse_item_json(v: &Value) -> Result<SourceItem, SourceError> {
    let id = jstr(v, "id");
    let title = jstr(v, "title");
    let url = jstr(v, "url");
    if id.is_empty() || title.is_empty() || url.is_empty() {
        return Err(SourceError::Parse(
            "target.item 需要非空 id / title / url".into(),
        ));
    }
    let kind = match jstr(v, "kind").as_str() {
        "live" => SourceKind::Live,
        "book" => SourceKind::Book,
        "file" => SourceKind::File,
        _ => SourceKind::Vod,
    };
    let need_resolve = v
        .get("needResolve")
        .or_else(|| v.get("need_resolve"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(SourceItem {
        id,
        kind,
        title,
        url,
        group: Some(jstr(v, "group")).filter(|s| !s.is_empty()),
        logo: Some(jstr(v, "logo")).filter(|s| !s.is_empty()),
        need_resolve,
    })
}

fn parse_episode_json(v: &Value) -> Result<Episode, SourceError> {
    let id = jstr(v, "id");
    let url = jstr(v, "url");
    if id.is_empty() || url.is_empty() {
        return Err(SourceError::Parse("target.episode 需要非空 id / url".into()));
    }
    let season = v
        .get("season")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let number = v
        .get("number")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let need_resolve = v
        .get("needResolve")
        .or_else(|| v.get("need_resolve"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(Episode {
        id,
        series_id: jstr_any(v, &["series_id", "seriesId"]),
        title: if jstr(v, "title").is_empty() {
            format!("S{season}E{number}")
        } else {
            jstr(v, "title")
        },
        season,
        number,
        url,
        need_resolve,
    })
}

/// R4 剧集 → 播放适配：`Episode` → `SourceItem`（`kind = Vod`，`id` 保持分集 id）。
pub fn episode_to_item(ep: &Episode, series_id: &str, title: &str) -> SourceItem {
    let sid = if series_id.trim().is_empty() {
        ep.series_id.as_str()
    } else {
        series_id
    };
    let t = title.trim();
    SourceItem {
        id: ep.id.clone(),
        kind: SourceKind::Vod,
        title: if t.is_empty() {
            if ep.title.trim().is_empty() {
                format!("{sid} · S{}E{}", ep.season, ep.number)
            } else {
                ep.title.clone()
            }
        } else {
            t.to_string()
        },
        url: ep.url.clone(),
        group: None,
        logo: None,
        need_resolve: ep.need_resolve,
    }
}

// ---------------------------------------------------------------------------
// 聚合宿主（片库投影 + 源适配器实例；不落盘）
// ---------------------------------------------------------------------------

pub struct VodHub {
    pub cfg: VodHubConfig,
    providers: HashMap<String, Provider>,
    /// 已入库源的 `source_key`（配置改址/改品牌后片库条目随之失效）。
    lib_keys: HashMap<String, String>,
    pub library: VodLibrary,
}

impl VodHub {
    pub fn new(cfg: VodHubConfig) -> Self {
        let mut h = Self {
            cfg: VodHubConfig::default(),
            providers: HashMap::new(),
            lib_keys: HashMap::new(),
            library: VodLibrary::default(),
        };
        h.apply_config(cfg);
        h
    }

    /// 应用新配置：重建适配器实例（缓存随之失效），并清掉已删除/已改址源的片库条目。
    pub fn apply_config(&mut self, cfg: VodHubConfig) {
        let mut providers = HashMap::new();
        for s in &cfg.sources {
            if let Ok(p) = build_provider(s) {
                providers.insert(s.id.clone(), p);
            }
        }
        let old_sources = self.library.sources.clone();
        let kept_keys: HashMap<String, String> = self
            .lib_keys
            .iter()
            .filter(|(id, k)| {
                cfg.sources.iter().any(|s| {
                    s.id == **id && source_key(&s.brand, &s.base_url) == **k
                })
            })
            .map(|(id, k)| (id.clone(), k.clone()))
            .collect();
        let kept: Vec<VodLibrarySource> = old_sources
            .into_iter()
            .filter(|ls| kept_keys.contains_key(&ls.id))
            .collect();
        self.lib_keys = kept_keys;
        self.library.sources = kept;
        self.library.active_source_id = match &self.library.active_source_id {
            Some(a) if self.library.sources.iter().any(|s| &s.id == a) => Some(a.clone()),
            _ => self.library.sources.first().map(|s| s.id.clone()),
        };
        self.cfg = cfg;
        self.providers = providers;
    }

    /// 探活：`selected` 省略时探活所有 enabled 源；未知 id 产出 `E_SOURCE_NOT_FOUND` 条目。
    pub fn probe(&mut self, t: &mut dyn SourceTransport, selected: Option<&[String]>) -> ProbeReport {
        let start = Instant::now();
        let interval = Duration::from_millis(self.cfg.probe.interval_ms);
        let sample = self.cfg.probe.sample_size;
        let mut probes = Vec::new();
        match selected {
            None => {
                let entries: Vec<VodSourceEntry> = self
                    .cfg
                    .sources
                    .iter()
                    .filter(|s| s.enabled)
                    .cloned()
                    .collect();
                for (i, e) in entries.iter().enumerate() {
                    probes.push(probe_entry(e, t, sample));
                    if !interval.is_zero() && i + 1 < entries.len() {
                        std::thread::sleep(interval);
                    }
                }
            }
            Some(ids) => {
                for id in ids {
                    match self.cfg.sources.iter().find(|s| &s.id == id) {
                        Some(e) => probes.push(probe_entry(e, t, sample)),
                        None => probes.push(probe_missing(id)),
                    }
                }
            }
        }
        ProbeReport {
            probes,
            elapsed_ms: start.elapsed().as_millis() as u64,
        }
    }

    /// 入库：选中源探活成功才写入片库投影；失败源报错但不影响成功源；全失败时片库不变。
    pub fn commit(&mut self, t: &mut dyn SourceTransport, selected: &[String]) -> CommitReport {
        let start = Instant::now();
        let sample = self.cfg.probe.sample_size;
        let mut committed = 0usize;
        let mut failed: Vec<VodCommitFailure> = Vec::new();
        let mut done: HashSet<String> = HashSet::new();
        let mut lib_map: HashMap<String, VodLibrarySource> = self
            .library
            .sources
            .iter()
            .map(|s| (s.id.clone(), s.clone()))
            .collect();
        for id in selected {
            if !done.insert(id.clone()) {
                continue;
            }
            let Some(entry) = self.cfg.sources.iter().find(|s| &s.id == id) else {
                failed.push(VodCommitFailure {
                    id: id.clone(),
                    code: "E_SOURCE_NOT_FOUND".into(),
                    message: format!("配置里没有源 {id}"),
                });
                continue;
            };
            let mut prov = match build_provider(entry) {
                Ok(p) => p,
                Err(e) => {
                    failed.push(VodCommitFailure {
                        id: id.clone(),
                        code: e.code().into(),
                        message: e.to_string(),
                    });
                    continue;
                }
            };
            let req = ListRequest {
                category: None,
                page: 1,
                page_size: sample.max(1),
            };
            match prov.as_provider().list(t, &req) {
                Ok(page) if page.items.is_empty() => {
                    failed.push(VodCommitFailure {
                        id: id.clone(),
                        code: "E_SOURCE_NO_RESULT".into(),
                        message: "探活返回空列表，未入库".into(),
                    });
                }
                Ok(page) => {
                    committed += 1;
                    let ls = VodLibrarySource {
                        id: entry.id.clone(),
                        brand: entry.brand.to_ascii_lowercase(),
                        label: source_label(entry),
                        categories: distinct_groups(&page.items),
                        item_count: page.total.unwrap_or(page.items.len() as u64) as usize,
                    };
                    lib_map.insert(entry.id.clone(), ls);
                    self.lib_keys
                        .insert(entry.id.clone(), source_key(&entry.brand, &entry.base_url));
                    self.providers.insert(entry.id.clone(), prov);
                }
                Err(e) => {
                    failed.push(VodCommitFailure {
                        id: id.clone(),
                        code: e.code().into(),
                        message: e.to_string(),
                    });
                }
            }
        }
        // 片库条目按配置顺序稳定排列（只留仍在片库的）。
        let sources: Vec<VodLibrarySource> = self
            .cfg
            .sources
            .iter()
            .filter_map(|s| lib_map.get(&s.id).cloned())
            .collect();
        let active = match &self.library.active_source_id {
            Some(a) if sources.iter().any(|s| &s.id == a) => Some(a.clone()),
            _ => sources.first().map(|s| s.id.clone()),
        };
        self.library = VodLibrary {
            sources,
            active_source_id: active,
        };
        CommitReport {
            committed,
            libraries: self.library.clone(),
            failed,
            elapsed_ms: start.elapsed().as_millis() as u64,
        }
    }

    /// 列出某源的片单。`source_id` 省略取片库首个源；Xtream 源省略 `category` 默认取 `vod`（电影）。
    pub fn list(
        &mut self,
        t: &mut dyn SourceTransport,
        source_id: Option<&str>,
        category: Option<&str>,
        page: u32,
    ) -> Result<Value, SourceError> {
        let sid = match source_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => self
                .library
                .active_source_id
                .clone()
                .or_else(|| self.library.sources.first().map(|s| s.id.clone()))
                .ok_or_else(|| SourceError::NotFound("尚未入库任何点播源".into()))?,
        };
        let is_xtream = self
            .providers
            .get(&sid)
            .map(|p| p.is_xtream())
            .ok_or_else(|| SourceError::NotFound(format!("源 {sid} 不可用")))?;
        let cat = category.map(str::trim).filter(|s| !s.is_empty());
        let cat_eff: Option<String> = match (cat, is_xtream) {
            (Some(c), _) => Some(c.to_string()),
            (None, true) => Some("vod".into()),
            (None, false) => None,
        };
        let page = page.max(1);
        let prov = self
            .providers
            .get_mut(&sid)
            .ok_or_else(|| SourceError::NotFound(format!("源 {sid} 不可用")))?;
        let req = ListRequest {
            category: cat_eff,
            page,
            page_size: 50,
        };
        let res = prov.as_provider().list(t, &req)?;
        Ok(page_json(&res, Some(&sid)))
    }

    /// 跨源搜索：条目逐条带 `sourceId`；跨源不合并（默认）；单源失败进 `errors`，全失败才 `Err`。
    pub fn search(
        &mut self,
        t: &mut dyn SourceTransport,
        kw: &str,
        page: u32,
    ) -> Result<Value, SourceError> {
        let kw = kw.trim();
        if kw.is_empty() {
            return Err(SourceError::Parse("kw 不能为空".into()));
        }
        let mut targets: Vec<String> = self.library.sources.iter().map(|s| s.id.clone()).collect();
        if targets.is_empty() {
            targets = self
                .cfg
                .sources
                .iter()
                .filter(|s| s.enabled && self.providers.contains_key(&s.id))
                .map(|s| s.id.clone())
                .collect();
        }
        if targets.is_empty() {
            return Err(SourceError::NotFound("尚未入库任何点播源".into()));
        }
        let page = page.max(1);
        let mut items: Vec<Value> = Vec::new();
        let mut errors: Vec<Value> = Vec::new();
        let mut total = 0u64;
        let mut has_more = false;
        let mut ok_sources = 0usize;
        let mut first_err: Option<SourceError> = None;
        for sid in &targets {
            let Some(prov) = self.providers.get_mut(sid) else {
                continue;
            };
            match prov.as_provider().search(t, kw, page) {
                Ok(p) => {
                    ok_sources += 1;
                    has_more |= p.has_more;
                    total += p.total.unwrap_or(p.items.len() as u64);
                    let sk = |media: &str| series_key(sid, media);
                    let mut seen: HashSet<String> = HashSet::new();
                    for it in &p.items {
                        if !seen.insert(sk(&it.id)) {
                            continue;
                        }
                        items.push(item_json(it, Some(sid)));
                    }
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e.clone());
                    }
                    errors.push(json!({
                        "sourceId": sid,
                        "code": e.code(),
                        "message": e.to_string(),
                    }));
                }
            }
        }
        if ok_sources == 0 {
            return Err(first_err.unwrap_or_else(|| SourceError::NotFound("没有可搜索的源".into())));
        }
        Ok(json!({
            "items": items,
            "page": page,
            "hasMore": has_more,
            "total": total,
            "errors": errors,
            "sources": targets.len(),
        }))
    }

    /// 详情：`{meta, episodes[]}`。Xtream 剧集条目（`xtream-series-*`）解析分集；电影无分集。
    pub fn detail(
        &mut self,
        t: &mut dyn SourceTransport,
        source_id: &str,
        id: &str,
    ) -> Result<Value, SourceError> {
        let sid = source_id.trim();
        let id = id.trim();
        if id.is_empty() {
            return Err(SourceError::Parse("id 不能为空".into()));
        }
        let (is_xtream, is_series) = match self.providers.get(sid) {
            Some(p) => (p.is_xtream(), p.is_xtream() && id.starts_with("xtream-series-")),
            None => return Err(SourceError::NotFound(format!("源 {sid} 不可用"))),
        };
        // meta：未实现 get_meta 的源（LibreTV）用当前页列表条目兜底；查不到就是 NotFound。
        let meta = {
            let prov = self
                .providers
                .get_mut(sid)
                .ok_or_else(|| SourceError::NotFound(format!("源 {sid} 不可用")))?;
            match prov.as_provider().get_meta(t, id) {
                Ok(m) => m,
                Err(SourceError::Unsupported(_)) => {
                    let mut found: Option<SourceMeta> = None;
                    for pg in 1..=3u32 {
                        let page = prov.as_provider().list(
                            t,
                            &ListRequest {
                                category: None,
                                page: pg,
                                page_size: 50,
                            },
                        )?;
                        if let Some(it) = page.items.iter().find(|i| i.id == id) {
                            found = Some(SourceMeta {
                                id: it.id.clone(),
                                title: it.title.clone(),
                                plot: None,
                                year: None,
                                poster: it.logo.clone(),
                                group: it.group.clone(),
                                episode_count: None,
                            });
                            break;
                        }
                        if !page.has_more {
                            break;
                        }
                    }
                    found.ok_or_else(|| SourceError::NotFound(id.to_string()))?
                }
                Err(e) => return Err(e),
            }
        };
        // episodes：只对 Xtream 剧集条目调用 get_episodes；其它情况一律空数组。
        let mut episodes: Vec<Episode> = if is_series {
            let raw = id.strip_prefix("xtream-series-").unwrap_or(id);
            let prov = self
                .providers
                .get_mut(sid)
                .ok_or_else(|| SourceError::NotFound(format!("源 {sid} 不可用")))?;
            prov.as_provider().get_episodes(t, raw)?
        } else if is_xtream {
            Vec::new()
        } else {
            let prov = self
                .providers
                .get_mut(sid)
                .ok_or_else(|| SourceError::NotFound(format!("源 {sid} 不可用")))?;
            match prov.as_provider().get_episodes(t, id) {
                Ok(eps) => eps,
                Err(SourceError::Unsupported(_)) | Err(SourceError::NotFound(_)) => Vec::new(),
                Err(e) => return Err(e),
            }
        };
        episodes.sort_by_key(|e| (e.season, e.number));
        Ok(json!({
            "meta": meta_json(&meta),
            "episodes": episodes.iter().map(episode_json).collect::<Vec<_>>(),
        }))
    }

    /// 播放解析（R4）：`target.type = "item"` 直接解析；`"episode"` 经 [`episode_to_item`]。
    pub fn resolve(
        &mut self,
        t: &mut dyn SourceTransport,
        source_id: &str,
        target: &Value,
    ) -> Result<Value, SourceError> {
        let sid = source_id.trim();
        if !target.is_object() {
            return Err(SourceError::Parse("target 必须是对象".into()));
        }
        let ty = target
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Parse("target.type 缺失（应为 item 或 episode）".into()))?;
        let item = match ty {
            "item" => {
                let iv = target
                    .get("item")
                    .ok_or_else(|| SourceError::Parse("target.item 缺失".into()))?;
                let it = parse_item_json(iv)?;
                validate_item(&it)?;
                it
            }
            "episode" => {
                let ev = target
                    .get("episode")
                    .ok_or_else(|| SourceError::Parse("target.episode 缺失".into()))?;
                let ep = parse_episode_json(ev)?;
                let series_id = target
                    .get("seriesId")
                    .or_else(|| target.get("series_id"))
                    .and_then(Value::as_str)
                    .unwrap_or(ep.series_id.as_str());
                let title = target
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or(ep.title.as_str());
                episode_to_item(&ep, series_id, title)
            }
            other => {
                return Err(SourceError::Parse(format!(
                    "target.type 必须是 item 或 episode，实际 {other}"
                )))
            }
        };
        let prov = self
            .providers
            .get_mut(sid)
            .ok_or_else(|| SourceError::NotFound(format!("源 {sid} 不可用")))?;
        let pt = prov.as_provider().resolve_play(t, &item)?;
        Ok(play_target_json(&pt))
    }
}

/// 供壳侧记录日志的摘要（不含账号密码 / 含凭据的 URL）。
pub fn describe_source(e: &VodSourceEntry) -> String {
    format!("{}:{}:{}", e.id, e.brand, default_label(&e.brand, &e.base_url))
}

/// 壳侧传输错误 → `SourceError`（保持 9 个 `E_SOURCE_*` 错误码）。
pub fn transport_error(e: TransportError) -> SourceError {
    SourceError::from(e)
}
