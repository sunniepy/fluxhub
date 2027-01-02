//! 直播源爬取（builtin 插件）：发现 → 采集 → 解析 → 归一 → 验效 → 择优 → 发布。
//!
//! 设计权威：`docs/design-source-crawl-master-2026-12-17.md`。本模块只放**纯函数**与
//! 配置/健康/提醒的数据结构；网络由壳体通过 [`SourceTransport`] 注入（`net_transport`
//! 文本入口，绝不复用 EPG 的字节入口——见 master §3.2 双入口硬约束）。
//!
//! 七段流水线：
//! 1 发现（[`discover`]）：8 类源 → 候选（不发布），带可信度分级；
//! 2 采集：`transport.fetch`（文本；gzip 由壳体按魔数解压后再交文本）；
//! 3 解析：`core_m3u::parse_m3u` / `txt` 行解析；
//! 4 归一：[`channel_key`] + 别名表/正则 + 分组/标题清洗；
//! 5 验效：[`probe_one`]（GET + `Range: bytes=0-0` 首字节嗅探 + 延迟分档 + Host 缓存）；
//! 6 择优：[`merge_channels`]（频道并集 + 每频道排序 + keepMaxV4/V6 配额）；
//! 7 发布：Overlay 重放 → 生成 M3U → `playlist::from_bytes`（调用方原子写快照）。
use super::check_regex;
use crate::kernel::fxhash;
use crate::seam::source::{HttpRequest, SourceEvent, SourceTransport};
use crate::seam::{SourceItem, SourceKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// 内置插件 id（`plugin_config` 的命名空间，也是命令入参的 `pluginId`）。
pub const PLUGIN_ID: &str = "com.fluxhub.source.iptv";
pub const CONFIG_VERSION: u32 = 2;
/// 配置序列化上限，与 `host_api::PLUGIN_CONFIG_MAX_BYTES` 一致。
pub const CONFIG_MAX_BYTES: usize = 32 * 1024;

// ---------------------------------------------------------------------------
// 配置 schema（master §11，camelCase 与前端一致）
// ---------------------------------------------------------------------------

fn d_version() -> u32 {
    CONFIG_VERSION
}
fn d_true() -> bool {
    true
}
fn d_kind_m3u() -> String {
    "m3u".to_string()
}
fn d_ttl() -> u64 {
    43_200_000
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryEntry {
    pub id: String,
    pub kind: String,
    pub url: String,
    #[serde(default = "d_true")]
    pub enabled: bool,
    #[serde(default)]
    pub extract_rules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceEntry {
    pub id: String,
    pub url: String,
    #[serde(default = "d_kind_m3u")]
    pub kind: String,
    #[serde(default)]
    pub priority: u8,
    #[serde(default = "d_true")]
    pub enabled: bool,
    /// 白名单源跳过验效直接 active（master §4.4）。
    #[serde(default)]
    pub whitelist: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelEdit {
    pub key: String,
    #[serde(default)]
    pub renamed: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub group: Option<String>,
}

/// 健康条目（master §6.3）。字段名是 snake（schema 原文如此）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HealthEntry {
    /// fxhash(normalize_url)
    pub h: u64,
    /// 0=active 1=suspect 2=frozen 3=dismissed
    #[serde(default)]
    pub s: u8,
    /// 连续失败次数（饱和 255）
    #[serde(default)]
    pub n: u8,
    /// 最后检查/探活时间（epoch 秒）——服务 frozen 判定
    #[serde(default)]
    pub t: u64,
    /// 最后成功刷新时间（epoch 秒）——只在成功时推进，服务启动 TTL 判定
    #[serde(default)]
    pub last_success_t: u64,
    /// 失效提醒等级 0=未提醒 1=L1 已提醒 2=L2 已提醒（master §6.5）
    #[serde(default)]
    pub notified: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizeConfig {
    #[serde(default = "d_keep_v4")]
    pub keep_max_v4: u32,
    #[serde(default = "d_keep_v6")]
    pub keep_max_v6: u32,
    #[serde(default)]
    pub drop_groups: Vec<String>,
    #[serde(default)]
    pub drop_patterns: Vec<String>,
    #[serde(default)]
    pub group_order: Vec<String>,
}

fn d_keep_v4() -> u32 {
    3
}
fn d_keep_v6() -> u32 {
    2
}

impl Default for NormalizeConfig {
    fn default() -> Self {
        Self {
            keep_max_v4: 3,
            keep_max_v6: 2,
            drop_groups: Vec::new(),
            drop_patterns: vec!["无信号".into(), "广告".into()],
            group_order: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeConfig {
    #[serde(default = "d_true")]
    pub enabled: bool,
    #[serde(default = "d_level")]
    pub level: String,
    #[serde(default = "d_true")]
    pub content_sniff: bool,
    /// 延迟分档阈值 [Fast, Normal]（毫秒）
    #[serde(default = "d_tiers")]
    pub tiers: Vec<u64>,
    #[serde(default = "d_per_channel")]
    pub per_channel_max: u32,
    #[serde(default = "d_host_ttl")]
    pub host_cache_ttl_ms: u64,
    #[serde(default = "d_concurrency")]
    pub concurrency: u32,
    #[serde(default = "d_interval")]
    pub interval_ms: u64,
    #[serde(default = "d_fail_codes")]
    pub fail_codes: Vec<u16>,
    #[serde(default = "d_frozen_after")]
    pub frozen_after: u8,
    #[serde(default = "d_freeze_ttl")]
    pub freeze_ttl_ms: u64,
}

fn d_level() -> String {
    "L1".into()
}
fn d_tiers() -> Vec<u64> {
    vec![500, 2000]
}
fn d_per_channel() -> u32 {
    5
}
fn d_host_ttl() -> u64 {
    300_000
}
fn d_concurrency() -> u32 {
    4
}
fn d_interval() -> u64 {
    200
}
fn d_fail_codes() -> Vec<u16> {
    vec![403, 404, 502, 503]
}
fn d_frozen_after() -> u8 {
    3
}
fn d_freeze_ttl() -> u64 {
    86_400_000
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            level: "L1".into(),
            content_sniff: true,
            tiers: vec![500, 2000],
            per_channel_max: 5,
            host_cache_ttl_ms: 300_000,
            concurrency: 4,
            interval_ms: 200,
            fail_codes: vec![403, 404, 502, 503],
            frozen_after: 3,
            freeze_ttl_ms: 86_400_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpgAlignConfig {
    #[serde(default = "d_true")]
    pub enabled: bool,
    #[serde(default)]
    pub use_subscription_hint: bool,
    #[serde(default = "d_logo_tpl")]
    pub logo_template: String,
}

fn d_logo_tpl() -> String {
    "https://live.fanmingming.cn/tv/{}.png".into()
}

impl Default for EpgAlignConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            use_subscription_hint: false,
            logo_template: d_logo_tpl(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitsConfig {
    #[serde(default = "d_max_bytes")]
    pub max_bytes_per_source: usize,
    #[serde(default = "d_timeout")]
    pub timeout_ms: u64,
    #[serde(default = "d_ua")]
    pub user_agent: String,
    #[serde(default = "d_max_discover")]
    pub max_per_discover: usize,
}

fn d_max_bytes() -> usize {
    33_554_432
}
fn d_timeout() -> u64 {
    15_000
}
fn d_ua() -> String {
    "FluxHub/0.6".into()
}
fn d_max_discover() -> usize {
    100
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            max_bytes_per_source: 33_554_432,
            timeout_ms: 15_000,
            user_agent: "FluxHub/0.6".into(),
            max_per_discover: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceConfig {
    #[serde(default = "d_version")]
    pub version: u32,
    #[serde(default)]
    pub discovery: Vec<DiscoveryEntry>,
    #[serde(default)]
    pub sources: Vec<SourceEntry>,
    #[serde(default)]
    pub dismissed: Vec<String>,
    #[serde(default)]
    pub block_hosts: Vec<String>,
    #[serde(default)]
    pub allow_private: bool,
    #[serde(default)]
    pub aliases: HashMap<String, String>,
    #[serde(default)]
    pub alias_regex: Vec<String>,
    #[serde(default)]
    pub channel_edits: Vec<ChannelEdit>,
    #[serde(default)]
    pub health: Vec<HealthEntry>,
    #[serde(default)]
    pub normalize: NormalizeConfig,
    #[serde(default)]
    pub probe: ProbeConfig,
    #[serde(default)]
    pub epg_align: EpgAlignConfig,
    #[serde(default)]
    pub refresh_on_start: bool,
    #[serde(default = "d_ttl")]
    pub refresh_on_start_ttl_ms: u64,
    #[serde(default)]
    pub limits: LimitsConfig,
}

impl Default for SourceConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            discovery: Vec::new(),
            sources: Vec::new(),
            dismissed: Vec::new(),
            block_hosts: Vec::new(),
            allow_private: false,
            aliases: HashMap::new(),
            alias_regex: Vec::new(),
            channel_edits: Vec::new(),
            health: Vec::new(),
            normalize: NormalizeConfig::default(),
            probe: ProbeConfig::default(),
            epg_align: EpgAlignConfig::default(),
            refresh_on_start: false,
            refresh_on_start_ttl_ms: 43_200_000,
            limits: LimitsConfig::default(),
        }
    }
}

/// JSON → 配置（v1→v2 补默认，`migrated` 为 true 表示读到的旧版缺字段）。
pub fn parse_config_json(raw: &Value) -> Result<(SourceConfig, bool), String> {
    let cfg: SourceConfig =
        serde_json::from_value(raw.clone()).map_err(|e| format!("配置解析失败：{e}"))?;
    let mut migrated = cfg.version != CONFIG_VERSION;
    if raw.get("refreshOnStart").is_none() || raw.get("refreshOnStartTtlMs").is_none() {
        migrated = true;
    }
    if let Some(arr) = raw.get("health").and_then(Value::as_array) {
        for h in arr {
            if h.get("last_success_t").is_none() || h.get("notified").is_none() {
                migrated = true;
            }
        }
    }
    Ok((cfg, migrated))
}

pub fn config_to_json(cfg: &SourceConfig) -> Value {
    serde_json::to_value(cfg).unwrap_or_else(|_| json!({}))
}

/// 配置校验（`source_config_set` 保存前）：正则先编译、范围检查。失败整份拒收。
pub fn validate_config(cfg: &SourceConfig) -> Result<(), String> {
    if cfg.normalize.keep_max_v4 < 1 || cfg.normalize.keep_max_v4 > 10 {
        return Err("normalize.keepMaxV4 必须在 1..=10".into());
    }
    if cfg.normalize.keep_max_v6 < 1 || cfg.normalize.keep_max_v6 > 10 {
        return Err("normalize.keepMaxV6 必须在 1..=10".into());
    }
    if cfg.probe.per_channel_max < 1 || cfg.probe.per_channel_max > 20 {
        return Err("probe.perChannelMax 必须在 1..=20".into());
    }
    if cfg.probe.concurrency < 1 || cfg.probe.concurrency > 16 {
        return Err("probe.concurrency 必须在 1..=16".into());
    }
    if cfg.probe.refresh_code_out_of_range() {
        return Err("probe.failCodes 必须在 100..=599".into());
    }
    if cfg.refresh_on_start_ttl_ms < 60_000 || cfg.refresh_on_start_ttl_ms > 604_800_000 {
        return Err("refreshOnStartTtlMs 必须在 60000..=604800000".into());
    }
    if cfg.limits.max_per_discover < 1 || cfg.limits.max_per_discover > 500 {
        return Err("limits.maxPerDiscover 必须在 1..=500".into());
    }
    for s in &cfg.sources {
        if s.priority > 100 {
            return Err(format!("source {} priority 超过 100", s.id));
        }
        if s.url.trim().is_empty() {
            return Err(format!("source {} url 为空", s.id));
        }
    }
    let mut regex_count = 0usize;
    for d in &cfg.discovery {
        for r in &d.extract_rules {
            check_regex(r)?;
            regex_count += 1;
        }
    }
    for r in &cfg.alias_regex {
        // 别名正则支持 `pattern` 或 `pattern=>replacement` 两种写法，校验 pattern 部分。
        let pat = r.split_once("=>").map(|(p, _)| p).unwrap_or(r.as_str());
        check_regex(pat)?;
        regex_count += 1;
    }
    if regex_count > 50 {
        return Err("正则总条数超过 50".into());
    }
    Ok(())
}

impl ProbeConfig {
    fn refresh_code_out_of_range(&self) -> bool {
        self.fail_codes.iter().any(|c| !(100..=599).contains(c))
    }
}

// ---------------------------------------------------------------------------
// 纯函数：URL 归一 / 频道键 / 嗅探 / 延迟分档 / SSRF
// ---------------------------------------------------------------------------

fn percent_upper(s: &str) -> String {
    // 按字节改 ASCII 十六进制位并原样拷贝其余字节：非 ASCII 的 UTF-8 序列不会被破坏。
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            out.push(b'%');
            out.push(bytes[i + 1].to_ascii_uppercase());
            out.push(bytes[i + 2].to_ascii_uppercase());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// URL 归一（master §5.3 九条规则，不做 DNS）：trim、scheme/host 小写、去默认端口、
/// 去 fragment、query 排序、去跟踪参数、百分号大写、不去尾斜杠。
pub fn normalize_url(raw: &str) -> String {
    let s = raw.trim();
    let Some((scheme_raw, rest)) = s.split_once("://") else {
        return s.to_string();
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority_raw, path_raw) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let mut authority = authority_raw.to_ascii_lowercase();
    if scheme == "http" {
        if let Some(h) = authority.strip_suffix(":80") {
            authority = h.to_string();
        }
    } else if scheme == "https" {
        if let Some(h) = authority.strip_suffix(":443") {
            authority = h.to_string();
        }
    }
    let (path, query) = match path_raw.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_raw, ""),
    };
    let mut params: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .filter(|p| {
            let k = p.split('=').next().unwrap_or("");
            !(k.starts_with("utm_") || k == "fbclid" || k == "gclid")
        })
        .map(|p| p.to_string())
        .collect();
    params.sort();
    let mut out = format!("{scheme}://{authority}{path}");
    if !params.is_empty() {
        out.push('?');
        out.push_str(&params.join("&"));
    }
    // 百分号大写对整条 URL 生效（路径与 query 都算）；非转义段原样保留。
    percent_upper(&out)
}

/// 频道名规范化：去空白 + 小写。
pub fn canon_title(t: &str) -> String {
    t.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 频道身份键（master §5.3）：`tvg-id` 优先（非 `m3u-` 前缀），否则按规范化标题。
pub fn channel_key(id: &str, title: &str) -> String {
    if !id.trim().is_empty() && !id.starts_with("m3u-") {
        format!("tvg:{}", id.trim())
    } else {
        format!("name:{}", canon_title(title))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentHint {
    M3u,
    Xmltv,
    HtmlError,
    Placeholder,
    Unknown,
}

/// 内容嗅探（前 512 字符）：错误页 / XMLTV / 占位词 → 不通过；M3u / Unknown → 不误杀。
pub fn sniff_content(body: &str, drop_patterns: &[String]) -> ContentHint {
    let head: String = body.chars().take(512).collect();
    let lower = head.to_lowercase();
    if lower.contains("#extm3u") {
        return ContentHint::M3u;
    }
    if lower.contains("<tv") || lower.contains("<tv>") {
        return ContentHint::Xmltv;
    }
    if lower.contains("<html")
        || lower.contains("<!doctype html")
        || lower.contains("<body")
        || lower.contains("404 not found")
        || lower.contains("错误页")
        || lower.contains("页面不存在")
    {
        return ContentHint::HtmlError;
    }
    for p in drop_patterns {
        if !p.is_empty() && head.contains(p.as_str()) {
            return ContentHint::Placeholder;
        }
    }
    ContentHint::Unknown
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatencyTier {
    Fast,
    Normal,
    Slow,
}

impl LatencyTier {
    pub fn rank(self) -> u8 {
        match self {
            LatencyTier::Fast => 0,
            LatencyTier::Normal => 1,
            LatencyTier::Slow => 2,
        }
    }
}

pub fn latency_tier(ms: u64, tiers: &[u64]) -> LatencyTier {
    let fast = tiers.first().copied().unwrap_or(500);
    let normal = tiers.get(1).copied().unwrap_or(2000);
    if ms < fast {
        LatencyTier::Fast
    } else if ms < normal {
        LatencyTier::Normal
    } else {
        LatencyTier::Slow
    }
}

fn host_of(url: &str) -> Option<(&str, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let default_port = if scheme.eq_ignore_ascii_case("https") {
        443
    } else {
        80
    };
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .split('@')
        .next_back()
        .unwrap_or("");
    if authority.starts_with('[') {
        let host = authority.split(']').next().map(|h| &h[1..]).unwrap_or("");
        let port = authority
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return Some((host, port));
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => Some((
            h,
            p.parse::<u16>()
                .ok()
                .filter(|v| *v != 0)
                .unwrap_or(default_port),
        )),
        None => Some((authority, default_port)),
    }
}

/// Host 级缓存键：小写 host + 非默认端口（master §5.3 ③）。
pub fn host_key(url: &str) -> String {
    match host_of(url) {
        Some((h, port)) => {
            let default_port = url.to_ascii_lowercase().starts_with("https://");
            let is_default = (default_port && port == 443) || (!default_port && port == 80);
            if is_default {
                h.to_ascii_lowercase()
            } else {
                format!("{}:{port}", h.to_ascii_lowercase())
            }
        }
        None => url.to_string(),
    }
}

/// IPv6 字面量 host（用于 keepMaxV6 配额）。
pub fn is_v6_url(url: &str) -> bool {
    match host_of(url) {
        Some((h, _)) => h.contains(':'),
        None => false,
    }
}

/// SSRF 门禁（master §8.1）：只留 http/https，拒 userinfo、localhost 与私网/回环/链路本地。
pub fn is_public_url(url: &str, allow_private: bool) -> Result<(), String> {
    let Some((scheme, _)) = url.split_once("://") else {
        return Err("地址必须以 http:// 或 https:// 开头".into());
    };
    let scheme_lc = scheme.to_ascii_lowercase();
    if scheme_lc != "http" && scheme_lc != "https" {
        return Err(format!("不支持的协议：{scheme}"));
    }
    let rest = &url[scheme.len() + 3..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("地址不支持 user@host 形式".into());
    }
    let Some((host, _)) = host_of(url) else {
        return Err("地址缺少主机名".into());
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty() {
        return Err("地址缺少主机名".into());
    }
    if allow_private {
        return Ok(());
    }
    if host == "localhost" || host.ends_with(".localhost") || host == "0.0.0.0" {
        return Err("拒绝访问本机/内网地址".into());
    }
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let o = ip.octets();
        let private = ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || ip.is_unspecified()
            || ip.is_broadcast()
            || o[0] == 0
            || (o[0] == 100 && (o[1] & 0xc0) == 64); // CGNAT 100.64/10
        if private {
            return Err("拒绝访问本机/内网地址".into());
        }
    } else if host.contains(':') {
        let h = host.trim_start_matches('[').trim_end_matches(']');
        if h == "::1"
            || h == "::"
            || h.starts_with("fc")
            || h.starts_with("fd")
            || h.starts_with("fe80")
        {
            return Err("拒绝访问内网 IPv6 地址".into());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 文本解析辅助
// ---------------------------------------------------------------------------

/// `txt` 源：`频道名,URL` + `#genre#` 分组行（master §4.1）。
pub fn parse_txt_list(text: &str) -> Vec<SourceItem> {
    let mut out = Vec::new();
    let mut group: Option<String> = None;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        // 分组行：`央视,#genre#`（TVBox/IPTV 常见写法，行首是分组名而不是 `#`）——先判它，
        // 再判普通 `#` 注释行，否则 `央视,#genre#` 会被当成「名称,URL」而丢掉分组。
        if l.contains("#genre#") {
            let g = l
                .split(',')
                .next()
                .unwrap_or("")
                .trim()
                .trim_start_matches('#')
                .trim();
            if !g.is_empty() {
                group = Some(g.to_string());
            }
            continue;
        }
        if l.starts_with('#') {
            continue;
        }
        let (name, url) = match l.split_once(',') {
            Some((n, u)) => (n.trim(), u.trim()),
            None => continue,
        };
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        out.push(SourceItem {
            id: format!("m3u-{:x}", fxhash(url)),
            kind: crate::seam::SourceKind::Live,
            title: if name.is_empty() {
                url.to_string()
            } else {
                name.to_string()
            },
            url: url.to_string(),
            group: group.clone(),
            logo: None,
            need_resolve: false,
        });
    }
    out
}

/// 别名表 + 别名正则（`pattern=>replacement`）应用到标题。
pub fn apply_alias(title: &str, cfg: &SourceConfig) -> String {
    let mut t = title.to_string();
    for rule in &cfg.alias_regex {
        if let Some((pat, rep)) = rule.split_once("=>") {
            if let Ok(re) = regex::Regex::new(pat.trim()) {
                t = re.replace_all(&t, rep.trim()).to_string();
            }
        }
    }
    if let Some(mapped) = cfg.aliases.get(&t) {
        return mapped.clone();
    }
    if let Some(mapped) = cfg.aliases.get(&canon_title(&t)) {
        return mapped.clone();
    }
    t
}

/// 从 M3U 头行提取 `x-tvg-url` / `url-tvg`（`epg_hint` 类源）。
pub fn extract_epg_hints(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines().take(5) {
        let l = line.trim();
        if !l.to_ascii_uppercase().starts_with("#EXTM3U") {
            continue;
        }
        for key in ["x-tvg-url", "url-tvg"] {
            let mut rest = l;
            while let Some(pos) = rest.to_ascii_lowercase().find(key) {
                let after = &rest[pos + key.len()..];
                let after = after.trim_start();
                if let Some(after) = after.strip_prefix('=') {
                    let after = after.trim_start();
                    if let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') {
                        if let Some(end) = after[1..].find(q) {
                            let url = after[1..1 + end].trim();
                            if !url.is_empty() {
                                out.push(url.to_string());
                            }
                        }
                    }
                }
                rest = &rest[pos + key.len()..];
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 发现（Discovery）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceCandidate {
    pub id: String,
    pub url: String,
    pub kind: String,
    pub label: String,
    /// high / medium / low
    pub trust: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverResult {
    pub candidates: Vec<SourceCandidate>,
    pub dismissed: Vec<String>,
    #[serde(default)]
    pub epg_hints: Vec<String>,
    #[serde(default)]
    pub errors: Vec<String>,
}

fn transport_err_code(e: &crate::seam::source::TransportError) -> &'static str {
    use crate::seam::source::TransportError;
    match e {
        TransportError::Timeout => "E_SOURCE_TIMEOUT",
        TransportError::Http(_) => "E_SOURCE_NETWORK",
        TransportError::Network(_) => "E_SOURCE_NETWORK",
    }
}

fn approx_eq_ignore_case(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// 发现器：把配置里的 discovery 源展开成候选（不发布）。失败记入 `errors` 不中断。
pub fn discover(transport: &mut dyn SourceTransport, cfg: &SourceConfig) -> DiscoverResult {
    let mut res = DiscoverResult::default();
    let dismissed: HashSet<String> = cfg.dismissed.iter().map(|u| normalize_url(u)).collect();
    res.dismissed = cfg.dismissed.clone();
    let mut seen: HashSet<String> = HashSet::new();
    let mut epg_seen: HashSet<String> = HashSet::new();
    let cap = cfg.limits.max_per_discover.max(1);
    let ua = cfg.limits.user_agent.clone();

    let mut push = |res: &mut DiscoverResult, url: &str, kind: &str, label: &str, trust: &str| {
        if res.candidates.len() >= cap {
            return;
        }
        let url = url.trim();
        if url.is_empty() {
            return;
        }
        if is_public_url(url, cfg.allow_private).is_err() {
            return;
        }
        let norm = normalize_url(url);
        if dismissed.contains(&norm) || seen.contains(&norm) {
            return;
        }
        if let Some(host) = host_of(url).map(|(h, _)| h.to_ascii_lowercase()) {
            if cfg
                .block_hosts
                .iter()
                .any(|b| approx_eq_ignore_case(b.trim(), &host))
            {
                return;
            }
        }
        seen.insert(norm);
        res.candidates.push(SourceCandidate {
            id: format!("cand-{:x}", fxhash(url)),
            url: url.to_string(),
            kind: kind.to_string(),
            label: label.to_string(),
            trust: trust.to_string(),
            selected: trust == "high",
        });
    };

    let entries = cfg.discovery.clone();
    for d in &entries {
        if !d.enabled || d.url.trim().is_empty() {
            continue;
        }
        match d.kind.as_str() {
            // R68：catalog 与 m3u / txt 一样属于「直入候选」——discover 只登记候选地址，
            // 真正的内容解析在 refresh 的 `parse_items_by_kind` 里按 kind 分派。
            "m3u" | "m3u_gz" | "txt" | "catalog" => {
                push(&mut res, &d.url, &d.kind, &d.id, "high");
            }
            "subscribe_json" => {
                let req = HttpRequest::get(&d.url).with_header("User-Agent", &ua);
                match transport.fetch(&req) {
                    Ok(resp) if resp.status == 200 => {
                        match serde_json::from_str::<Value>(&resp.body) {
                            Ok(v) => {
                                if let Some(arr) = v.get("liveSources").and_then(Value::as_array) {
                                    for s in arr {
                                        let url = s.as_str().map(|x| x.to_string()).or_else(|| {
                                            s.get("url")
                                                .and_then(Value::as_str)
                                                .map(|x| x.to_string())
                                        });
                                        let label = s
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or("订阅子源");
                                        if let Some(u) = url {
                                            let kind = if u.to_ascii_lowercase().ends_with(".txt") {
                                                "txt"
                                            } else {
                                                "m3u"
                                            };
                                            push(&mut res, &u, kind, label, "high");
                                        }
                                    }
                                }
                            }
                            Err(e) => res
                                .errors
                                .push(format!("{}: 订阅 JSON 解析失败（{e}）", d.id)),
                        }
                    }
                    Ok(resp) => res.errors.push(format!("{}: HTTP {}", d.id, resp.status)),
                    Err(e) => res
                        .errors
                        .push(format!("{}: {}", d.id, transport_err_code(&e))),
                }
            }
            "tvbox" => {
                let req = HttpRequest::get(&d.url).with_header("User-Agent", &ua);
                match transport.fetch(&req) {
                    Ok(resp) if resp.status == 200 => {
                        match serde_json::from_str::<Value>(&resp.body) {
                            Ok(v) => {
                                if let Some(sites) = v.get("sites").and_then(Value::as_array) {
                                    for s in sites {
                                        // type:3 = Spider（JS 脚本），薄壳不兼容，跳过。
                                        if s.get("type").and_then(Value::as_i64) == Some(3) {
                                            continue;
                                        }
                                        let api =
                                            s.get("api").and_then(Value::as_str).unwrap_or("");
                                        let name = s
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or("tvbox");
                                        if !api.is_empty() {
                                            push(&mut res, api, "m3u", name, "medium");
                                        }
                                    }
                                }
                                if let Some(urls) = v.get("urls").and_then(Value::as_array) {
                                    for s in urls {
                                        let u = s.as_str().map(|x| x.to_string()).or_else(|| {
                                            s.get("url")
                                                .and_then(Value::as_str)
                                                .map(|x| x.to_string())
                                        });
                                        if let Some(u) = u {
                                            push(&mut res, &u, "m3u", "tvbox url", "medium");
                                        }
                                    }
                                }
                            }
                            Err(e) => res
                                .errors
                                .push(format!("{}: TVBox JSON 解析失败（{e}）", d.id)),
                        }
                    }
                    Ok(resp) => res.errors.push(format!("{}: HTTP {}", d.id, resp.status)),
                    Err(e) => res
                        .errors
                        .push(format!("{}: {}", d.id, transport_err_code(&e))),
                }
            }
            "github" => {
                let is_github = host_of(&d.url)
                    .map(|(h, _)| h.eq_ignore_ascii_case("github.com"))
                    .unwrap_or(false);
                let path = d
                    .url
                    .split("github.com/")
                    .nth(1)
                    .unwrap_or("")
                    .trim_end_matches('/');
                let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
                if is_github && segs.len() >= 5 && segs[2] == "blob" {
                    // github.com/<u>/<r>/blob/<branch...>/<path>
                    let (u, repo) = (segs[0], segs[1]);
                    let branch = segs[3];
                    let rest = segs[4..].join("/");
                    let raw =
                        format!("https://raw.githubusercontent.com/{u}/{repo}/{branch}/{rest}");
                    push(&mut res, &raw, "m3u", &d.id, "high");
                } else if is_github && segs.len() == 2 {
                    let (u, repo) = (segs[0], segs[1]);
                    let api = format!(
                        "https://api.github.com/repos/{u}/{repo}/git/trees/HEAD?recursive=1"
                    );
                    let req = HttpRequest::get(&api).with_header("User-Agent", &ua);
                    match transport.fetch(&req) {
                        Ok(resp) if resp.status == 200 => {
                            match serde_json::from_str::<Value>(&resp.body) {
                                Ok(v) => {
                                    if let Some(tree) = v.get("tree").and_then(Value::as_array) {
                                        for node in tree {
                                            let p = node
                                                .get("path")
                                                .and_then(Value::as_str)
                                                .unwrap_or("");
                                            let lower = p.to_ascii_lowercase();
                                            let kind = if lower.ends_with(".m3u")
                                                || lower.ends_with(".m3u8")
                                            {
                                                "m3u"
                                            } else if lower.ends_with(".txt") {
                                                "txt"
                                            } else {
                                                continue;
                                            };
                                            let raw = format!("https://raw.githubusercontent.com/{u}/{repo}/HEAD/{p}");
                                            push(&mut res, &raw, kind, p, "high");
                                        }
                                    }
                                }
                                Err(e) => res
                                    .errors
                                    .push(format!("{}: GitHub tree 解析失败（{e}）", d.id)),
                            }
                        }
                        Ok(resp) => res.errors.push(format!("{}: HTTP {}", d.id, resp.status)),
                        Err(e) => res
                            .errors
                            .push(format!("{}: {}", d.id, transport_err_code(&e))),
                    }
                } else {
                    // 其它 GitHub 形态：按聚合页处理（提取 m3u 链接）。
                    fetch_and_extract(transport, d, cfg, &mut push, &mut res);
                }
            }
            "page" => fetch_and_extract(transport, d, cfg, &mut push, &mut res),
            "epg_hint" => {
                let req = HttpRequest::get(&d.url).with_header("User-Agent", &ua);
                if let Ok(resp) = transport.fetch(&req) {
                    if resp.status == 200 {
                        for u in extract_epg_hints(&resp.body) {
                            if epg_seen.insert(u.clone()) {
                                res.epg_hints.push(u);
                            }
                        }
                    }
                }
            }
            other => res.errors.push(format!("{}: 未知 kind {other}", d.id)),
        }
    }
    res
}

fn fetch_and_extract(
    transport: &mut dyn SourceTransport,
    d: &DiscoveryEntry,
    cfg: &SourceConfig,
    push: &mut dyn FnMut(&mut DiscoverResult, &str, &str, &str, &str),
    res: &mut DiscoverResult,
) {
    let req = HttpRequest::get(&d.url).with_header("User-Agent", &cfg.limits.user_agent);
    match transport.fetch(&req) {
        Ok(resp) if resp.status == 200 => {
            let patterns: Vec<String> = if d.extract_rules.is_empty() {
                vec![r#"https?://[^\s"'<>]+\.(?:m3u8?|txt)"#.to_string()]
            } else {
                d.extract_rules.clone()
            };
            for pat in patterns {
                let Ok(re) = regex::Regex::new(&pat) else {
                    continue;
                };
                for m in re.find_iter(&resp.body).take(cfg.limits.max_per_discover) {
                    let url = m.as_str();
                    let kind = if url
                        .to_ascii_lowercase()
                        .split('?')
                        .next()
                        .unwrap_or("")
                        .ends_with(".txt")
                    {
                        "txt"
                    } else {
                        "m3u"
                    };
                    push(res, url, kind, &d.id, "low");
                }
            }
        }
        Ok(resp) => res.errors.push(format!("{}: HTTP {}", d.id, resp.status)),
        Err(e) => res
            .errors
            .push(format!("{}: {}", d.id, transport_err_code(&e))),
    }
}

// ---------------------------------------------------------------------------
// 刷新流水线（Fetch → Parse → Normalize → Probe → Merge → Overlay → Publish）
// ---------------------------------------------------------------------------

/// 暂停标志（master §9.1）：`source_refresh_pause` 置 true，worker 在源/探活边界检查。
pub static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn wait_while_paused() {
    use std::sync::atomic::Ordering;
    while PAUSED.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceReport {
    pub url: String,
    pub kind: String,
    pub ok: bool,
    pub count: u32,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RefreshReport {
    pub discovered: u32,
    pub fetched: u32,
    pub failed: u32,
    pub items: u32,
    pub groups: u32,
    pub matched_epg: u32,
    pub probed: u32,
    pub probe_passed: u32,
    pub content_rejected: u32,
    pub frozen: u32,
    pub dismissed: u32,
    pub hidden_by_edits: u32,
    pub per_source_only: u32,
    /// 拿到中枢线路结论的条数（只有 catalog 源会给）。
    pub relay_hinted: u32,
    /// 其中中枢判为 bad 的条数——客户端仍按自己的实测决定去留，这里只作显示。
    pub relay_bad: u32,
    /// 中枢判 bad、本机探活却通过的条数。
    ///
    /// 大于 0 就说明中枢那台机器的判断在这台机器上不成立（出口网络 / 地区不同），
    /// 此时应当信本机实测，而不是反过来把能播的台藏掉。
    pub relay_beats_hint: u32,
    /// R85：本次走了几次 Relay 目录增量（0 = 全量兜底、或没配 catalog 源）。
    pub catalog_delta: u32,
    /// 同步到的中枢目录版本（0 = 没有版本信息，只走过 `/sub/catalog.json` 全量）。
    pub catalog_rev: i64,
    /// 本机快照里的线路行数。
    pub catalog_lines: u32,
    pub catalog_upserted: u32,
    pub catalog_deleted: u32,
    /// 中枢给的字段级说明，**结构化**（R87）：`{id, op, fields}` 列表，按 id 稳定排序。
    ///
    /// v1 版这里是一行机器串（`rh:A|G:status; rh:B|G:title+url`），界面只能原样贴出来——
    /// 用户看到的是一串带竖线和加号的编码。字符串拼好在 Rust 侧、再在 TS 侧解析回来，
    /// 是两端衔接里最容易腐烂的一种写法：任一侧改个分隔符，另一侧只会"少一半明细"而不报错。
    ///
    /// `fields` 为空有三种来源，界面上要分开说：**没有变更**（整个列表为空）、
    /// **中枢说「改了但明细不可知」**（`fields: []` 且 `op != "delete"`）、
    /// 以及**这条被下线**（`op == "delete"`）。
    pub catalog_fields: Vec<CatalogFieldNote>,
    /// 字段说明超过上限被截掉的条数（R87）。大于 0 时界面要说「另有 N 条」，
    /// 不能让用户以为变动就这么多。
    pub catalog_fields_more: u32,
    /// 本次是整包替换（首次同步 / 中枢回 `reset`）。
    pub catalog_replaced: bool,
    /// 快照曾超限被丢弃、本次已重新整包打底（R88）。
    ///
    /// 与 `catalog_replaced` 分开：那个是「中枢要求的整包」（首次 / `reset`），
    /// 这个是「本地快照自己不合格、被迫重打」。两者对用户是两句话，
    /// 混在一起会让人以为中枢回了一次 reset。超限正常不该发生（见 `SNAPSHOT_MAX_LINES`），
    /// 一旦出现就说明有人把中枢的条目数或线路数调到了上限之外。
    pub catalog_overflow: bool,
    /// 本次刷新后**离开了清单**的线路地址（R89），按地址去重排序，最多 [`CATALOG_REMOVED_MAX`] 条。
    ///
    /// 收藏与最近播放按 `url` 存，中枢撤掉一条线路（整组下线、或某台线路数变少）之后
    /// 它们就指向死链：用户点开收藏、播不出来，还得自己猜是订阅源坏了还是网络问题。
    /// 有了这份地址，界面才能说「本次下线 M 条，其中 2 个在你的收藏里」。
    ///
    /// **只提示，绝不自动清理**——源抖动也会造成下线，自动删收藏等于替用户做不可逆的决定。
    ///
    /// 整包替换（首次同步 / `reset` / 快照超限重打）**不报**：那是「以这份为准」，
    /// 不是「中枢告诉你下架了」，报出来只是噪音。
    pub catalog_removed: Vec<String>,
    /// 下线地址超过上限被截掉的条数；大于 0 时界面要说「另有 N 条」。
    pub catalog_removed_more: u32,
    pub sources: Vec<SourceReport>,
    pub elapsed_ms: u64,
    pub published: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlist: Option<Value>,
}

#[derive(Debug, Clone, Default)]
pub struct RefreshOutcome {
    pub report: RefreshReport,
    /// 已发布时生成的 M3U 文本（供调用方写快照）。
    pub m3u: Option<String>,
}

#[derive(Debug, Clone)]
struct NormLine {
    key: String,
    title: String,
    group: Option<String>,
    logo: Option<String>,
    url: String,
    /// 入口解析层给的流类型（v2.19）。**不参与合并键**：键必须只由 id / 标题决定，
    /// 把类型塞进键会让同一频道在"中枢说有类型 / 第三方没说"时裂成两条。
    /// 这里只是把它一路带到发布环节，让重拼出的 M3U 与播放列表不丢类型。
    kind: crate::seam::SourceKind,
    priority: u8,
    source_url: String,
    content_ok: bool,
    content_code: Option<String>,
    tier: LatencyTier,
    latency_ms: u64,
    /// 中枢把这条线路所在频道判为 `bad`（0/1/2 的 2）。
    ///
    /// **不参与排序，也不参与去留**：中枢按频道给结论，同一频道的全部 `alt_urls` 拿到的是同一个
    /// 值，所以它天然分不出同频道内哪条线路更好；跨源比较时又该以用户设的 `priority` 为准。
    /// 把它塞进排序键只会变成一个永不生效的装饰。这里只留作诊断：
    /// 中枢说坏、本机探活却通过，说明那台机器的判断在这台机器上不成立。
    relay_bad: bool,
}

#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub passed: bool,
    pub code: Option<String>,
    pub latency_ms: u64,
    pub tier: LatencyTier,
}

/// 探活一条地址（GET + `Range: bytes=0-0`，首字节嗅探）。纯函数只读 transport。
pub fn probe_one(
    transport: &mut dyn SourceTransport,
    url: &str,
    cfg: &SourceConfig,
) -> ProbeOutcome {
    let started = Instant::now();
    let req = HttpRequest::get(url)
        .with_header("Range", "bytes=0-0")
        .with_header("User-Agent", &cfg.limits.user_agent);
    let latency_ms = started.elapsed().as_millis() as u64;
    let tier = latency_tier(latency_ms, &cfg.probe.tiers);
    match transport.fetch(&req) {
        Err(e) => ProbeOutcome {
            passed: false,
            code: Some(transport_err_code(&e).to_string()),
            latency_ms,
            tier,
        },
        Ok(resp) => {
            let latency_ms = started.elapsed().as_millis() as u64;
            let tier = latency_tier(latency_ms, &cfg.probe.tiers);
            // `Range: bytes=0-0` 的合法响应是 206（Partial Content）或 200（忽略 Range 的服务器）。
            if resp.status != 200 && resp.status != 206 {
                return ProbeOutcome {
                    passed: false,
                    code: Some("E_SOURCE_NETWORK".into()),
                    latency_ms,
                    tier,
                };
            }
            if !cfg.probe.content_sniff {
                return ProbeOutcome {
                    passed: true,
                    code: None,
                    latency_ms,
                    tier,
                };
            }
            match sniff_content(&resp.body, &cfg.normalize.drop_patterns) {
                ContentHint::HtmlError | ContentHint::Xmltv | ContentHint::Placeholder => {
                    ProbeOutcome {
                        passed: false,
                        code: Some("E_SOURCE_PARSE".into()),
                        latency_ms,
                        tier,
                    }
                }
                ContentHint::M3u | ContentHint::Unknown => ProbeOutcome {
                    passed: true,
                    code: None,
                    latency_ms,
                    tier,
                },
            }
        }
    }
}

fn fetch_text(
    transport: &mut dyn SourceTransport,
    url: &str,
    ua: &str,
) -> Result<String, (String, String)> {
    let req = HttpRequest::get(url).with_header("User-Agent", ua);
    match transport.fetch(&req) {
        Err(e) => Err(("E_SOURCE_NETWORK".into(), format!("请求失败：{e:?}"))),
        Ok(resp) => {
            if resp.status != 200 {
                return Err(("E_SOURCE_NETWORK".into(), format!("HTTP {}", resp.status)));
            }
            Ok(resp.body)
        }
    }
}

/// 解析 Relay 目录 JSON（`{items:[{id,title,group,logo,url,alt_urls,hint_kind,score,status,source_id}]}`）。
///
/// 与 `parse_m3u` 严格同构：**一条线路一条 `SourceItem`**。`alt_urls` 在这里展开成多条同 `id`
/// 的条目，归并仍走内核既有的 `channel_map`（按 `(key, norm_url)` 去重、按探活与延迟择优），
/// 不在这里另造一套「一条目多线路」的模型——两套模型迟早会漂。
///
/// `id` 直接用中枢给的稳定键（`rh:…`）：它与走 m3u 导入拿到的 `tvg-id` 是同一把键，
/// 两条导入路径才会落到同一个频道身份上，否则屏蔽 / 改名 / 收藏会按路径分裂成两套。
///
/// `kind` 一律 `Live`：m3u 出口不带类型信息（`#EXTINF` 只有 tvg-id/logo/group），客户端本来
/// 就把中枢的 live / vod 都当 Live；只让 catalog 单独区分会让两条路径结果不一致。要区分得
/// 两边同时改（中枢在 m3u 里编码 kind），那是独立的一项。
///
/// `status` / `score` **不落 `HealthEntry`**：那是客户端按 URL 哈希维护的 0/1/2/3 状态机，
/// 语义与中枢的 ok/pending/bad 不同，混进去会污染状态机、进而影响选路。
///
/// 它们走旁路（[`parse_catalog_hints`]）进 `NormLine.relay_bad`，**只做诊断、不进排序也不定去留**：
/// 中枢按频道给结论，同频道的全部 `alt_urls` 拿到同一个值，当排序键永远轮不到它；
/// 当 `content_ok` 用又等于让一份可能过期的快照获得删频道的权力——两者都是错的。
/// 客户端自己的探活结论（`content_ok` / `tier` / `latency_ms`）始终说了算。
pub fn parse_catalog_json(text: &str) -> Vec<SourceItem> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(arr) = v.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<SourceItem> = Vec::with_capacity(arr.len() * 2);
    for e in arr {
        out.extend(parse_catalog_entry(e));
    }
    out
}

/// 单个目录条目 → 若干 `SourceItem`（主地址 + 展开的 `alt_urls`，共用同一个 `id`）。
///
/// 抽成 `pub` 是为了让**全量**（`/sub/catalog.json` 的 `items[]`）与**增量**
/// （`/api/v1/catalog` 的 `index[]` / `changed[]`，见 [`super::catalog_sync`]）
/// 走同一套展开、`kind` 过滤与 `id` 回落规则。两条路各写一遍的后果很具体：
/// 同一条线路经全量导入与经增量打补丁会拿到不同的 `id`，然后频道身份就分裂成两套。
pub fn parse_catalog_entry(e: &Value) -> Vec<SourceItem> {
    let str_of = |e: &Value, k: &str| -> Option<String> {
        e.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let Some(url) = str_of(e, "url") else {
        return Vec::new();
    };
    // v2.19：中枢在 `hint_kind` 里声明流类型（live / vod / music / epg / other）。
    // `epg` 整条跳过——它是节目单文件，不是可播条目；进清单只会变成一个点开就播 XML 的频道。
    let kind = match e.get("hint_kind").and_then(Value::as_str) {
        Some(h) => match SourceKind::from_hint(h) {
            Some(k) => k,
            None => return Vec::new(),
        },
        None => SourceKind::Live,
    };
    let title = str_of(e, "title").unwrap_or_else(|| url.clone());
    // id 缺失时与 m3u 同规则回落哈希，保证同一条线路两次解析得到同一个 id。
    let id = str_of(e, "id").unwrap_or_else(|| format!("m3u-{:x}", fxhash(&url)));
    let group = str_of(e, "group");
    let logo = str_of(e, "logo");
    let mut out = vec![SourceItem {
        id: id.clone(),
        kind,
        title: title.clone(),
        url: url.clone(),
        group: group.clone(),
        logo: logo.clone(),
        need_resolve: false,
    }];
    if let Some(alts) = e.get("alt_urls").and_then(Value::as_array) {
        for a in alts {
            let a = a.as_str().unwrap_or("").trim();
            if a.is_empty() || a == url {
                continue;
            }
            out.push(SourceItem {
                id: id.clone(),
                kind,
                title: title.clone(),
                url: a.to_string(),
                group: group.clone(),
                logo: logo.clone(),
                need_resolve: false,
            });
        }
    }
    out
}

/// 中枢在 catalog 里对每条线路的探活结论，键 = `SourceItem.id`（出口稳定键）。
///
/// 只取 `status`，**不取 `score`**：`score` 是中枢的连续评分，客户端没有任何一处按分值排序的
/// 语义（排序键是 content_ok / tier / latency / priority），凭空引入一个浮点权重只会让
/// 选路变成不可解释的黑箱。`status` 则是离散的三态，能干净地映射成次序。
///
/// 返回 `id -> rank`，`rank` 越小越优：`ok`=0、`pending`=1、`bad`=2。**未知或无法识别的
/// 状态不插入**——缺失即"中枢没意见"，绝不能默认成 ok（那会把没表态当成表态）。
pub fn parse_catalog_hints(text: &str) -> HashMap<String, u8> {
    let mut out: HashMap<String, u8> = HashMap::new();
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return out;
    };
    let Some(arr) = v.get("items").and_then(Value::as_array) else {
        return out;
    };
    for e in arr {
        let Some(url) = e.get("url").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if url.is_empty() {
            continue;
        }
        // 与 parse_catalog_json 同规则回落 id，两处必须给出同一个键，否则 hint 挂不上线路。
        let id = e
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("m3u-{:x}", fxhash(url)));
        let Some(status) = e.get("status").and_then(Value::as_str) else {
            continue;
        };
        let rank = match status.trim().to_ascii_lowercase().as_str() {
            "ok" => 0u8,
            "pending" => 1,
            "bad" => 2,
            // 中枢将来加了别的状态：不猜，按"没意见"处理。
            _ => continue,
        };
        out.insert(id, rank);
    }
    out
}

fn parse_items_by_kind(kind: &str, text: &str) -> Vec<SourceItem> {
    match kind {
        "txt" => parse_txt_list(text),
        // Relay 目录 JSON（`/sub/catalog.json`）：带完整备选线路，m3u 出口会被 max_per_channel 截断。
        "catalog" => parse_catalog_json(text),
        _ => crate::plugins::core_m3u::parse_m3u(text),
    }
}

/// 抓取表达式：普通源直接拉；subscribe_json 展开子源（深度 1）。
///
/// 一次抓取的产物。
///
/// 把响应文本带出来（R85），是为了让 refresh 里的「头行 EPG 提示」与「有没有 EPG 头」
/// 判断复用**这一份**响应。旧实现每源拉完后又在 `refresh` 里对同一 URL 再 fetch 一次，
/// 一次刷新等于整包拉两遍——对 catalog 源尤其亏，那是最贵的一条。
struct Fetched {
    items: Vec<SourceItem>,
    latency_ms: u64,
    /// 中枢对线路的探活结论（只有 `catalog` 源有，其余为空）。
    hints: HashMap<String, u8>,
    /// 响应文本（subscribe_json 时为包装 JSON，其 EPG 头无意义，调用方按 kind 判断）。
    text: String,
}

#[allow(clippy::type_complexity)]
fn fetch_items(
    transport: &mut dyn SourceTransport,
    url: &str,
    kind: &str,
    cfg: &SourceConfig,
) -> Result<Fetched, (String, String)> {
    let started = Instant::now();
    let text = fetch_text(transport, url, &cfg.limits.user_agent)?;
    if text.len() > cfg.limits.max_bytes_per_source {
        return Err((
            "E_SOURCE_PARSE".into(),
            format!("响应超过 {} 字节上限", cfg.limits.max_bytes_per_source),
        ));
    }
    if kind == "subscribe_json" && text.trim_start().starts_with('{') {
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| ("E_SOURCE_PARSE".into(), format!("JSON 解析失败：{e}")))?;
        let mut all = Vec::new();
        if let Some(arr) = v.get("liveSources").and_then(Value::as_array) {
            for s in arr {
                let child = s
                    .as_str()
                    .map(|x| x.to_string())
                    .or_else(|| s.get("url").and_then(Value::as_str).map(|x| x.to_string()));
                if let Some(u) = child {
                    if let Ok(t2) = fetch_text(transport, &u, &cfg.limits.user_agent) {
                        all.extend(parse_items_by_kind("m3u", &t2));
                    }
                }
            }
        }
        return Ok(Fetched {
            items: all,
            latency_ms: started.elapsed().as_millis() as u64,
            hints: HashMap::new(),
            text,
        });
    }
    let items = parse_items_by_kind(kind, &text);
    // 只有 catalog 源带线路级结论；m3u / txt 出口没有这个信息，不伪造。
    let hints = if kind == "catalog" {
        parse_catalog_hints(&text)
    } else {
        HashMap::new()
    };
    Ok(Fetched {
        items,
        latency_ms: started.elapsed().as_millis() as u64,
        hints,
        text,
    })
}

/// Relay 目录同步（R85）：v1 优先，全量兜底。
///
/// 首次（无快照 / 换了源）用 `since=0` 请中枢回整包——**这样全量也带 `rev`**，
/// 下一次才有增量可打。这与「只吃 `/sub/catalog.json` 的 `{items:[]}`」的旧路径
/// 拿到的东西一样多，只是多了一个版本号。
///
/// 回退路径（老中枢没有 v1、或 v1 请求失败）会把快照清掉、`rev` 归零：宁可下次重新打底，
/// 也不留一份「版本号说有、内容对不上」的快照。
fn sync_catalog(
    transport: &mut dyn SourceTransport,
    cfg: &mut SourceConfig,
    src: &SourceEntry,
    memo: &mut super::catalog_sync::CatalogSnapshot,
) -> Result<(Fetched, Option<super::catalog_sync::PatchReport>), (String, String)> {
    use super::catalog_sync as cs;
    if let Some(base) = cs::base_url(&src.url) {
        // 源没换过才认旧 rev；换了中枢/换了 key，旧版本号对不上对面的日志。
        // **快照超限也归到「不可信」这一档**（R88）：判定必须前移到发请求之前。
        // 放在 `patch` 里判已经太晚——那时增量响应已经拿到，只能拿它去并一份空快照，
        // 并出来的是「只剩本次变更的那几条」，而它随后会被当成整份清单返回。
        let trust = memo.base == base && memo.lines.len() <= cs::SNAPSHOT_MAX_LINES;
        let since = if trust { memo.rev } else { 0 };
        if let Some(url) = cs::delta_url(&src.url, since) {
            if let Ok(text) = fetch_text(transport, &url, &cfg.limits.user_agent) {
                if text.len() <= cfg.limits.max_bytes_per_source {
                    if let Some(d) = cs::parse_delta(&text) {
                        // `since=0` 必须回整包。若对面回了增量，说明合约不成立，
                        // 不拿半截结果去覆盖快照，直接走全量兜底。
                        if since > 0 || d.full {
                            let rep = cs::patch(memo, &d);
                            if rep.overflow {
                                // 前移到请求之前判定之后，这里不该走到；留作最后一道防线：
                                // 宁可整包重拉，也不能把「几条」当整份清单交出去。
                                let f = fetch_items(transport, &src.url, &src.kind, cfg)?;
                                *memo = Default::default();
                                return Ok((f, Some(rep)));
                            }
                            if d.rev > 0 {
                                memo.rev = d.rev;
                            }
                            memo.base = base;
                            let f = Fetched {
                                items: cs::items(memo),
                                // 增量的耗时与「拉整包」不可比，不写进 latency 口径。
                                latency_ms: 0,
                                hints: cs::hints(memo),
                                // v1 响应没有 m3u 头，EPG 计数不应把它当成一份 m3u。
                                text: String::new(),
                            };
                            return Ok((f, Some(rep)));
                        }
                    }
                }
            }
        }
    }
    let f = fetch_items(transport, &src.url, &src.kind, cfg)?;
    *memo = Default::default();
    Ok((f, None))
}

/// 一条「哪个频道、改了哪几项、是更新还是下线」（R87）。
///
/// 从 `catalog_sync::FieldNote` 投影而来，但**换成了序列化形状**：前端要直接用，
/// 就不能只有 Rust 内部结构。`op` 必须带上——`fields: []` 配上 `op = "delete"`
/// 是「整条下线」，配上 `op = "upsert"` 才是「中枢说改了但说不清哪项」，界面文案完全不同。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CatalogFieldNote {
    pub id: String,
    pub op: String,
    pub fields: Vec<String>,
}

/// 字段说明最多给多少条（R87）。界面只展示前几条，其余折成「另有 N 条」——
/// 但也不能让报告体无限长：一次整包替换最多能带出几千条变更。
pub const CATALOG_FIELD_NOTE_MAX: usize = 80;

/// 下线地址最多给多少条（R89）。与字段说明同一个量级：界面只用来点收藏，
/// 一次下线几千条时全量回传既撑大报告，也没人看得完。
pub const CATALOG_REMOVED_MAX: usize = 80;

/// 把中枢的字段级说明投影成可序列化列表（R87）。
///
/// 排序按 `id`：中枢的 `changes` 顺序是「日志里的顺序」，对用户没有意义；按 id 排
/// 至少让同样一份变更每次刷新都排在同一个位置，不会一刷新就换顺序。
/// `fields` 为空的**保留**：它不是"没变"，是"说不清"，界面要说这个区别。
fn to_field_notes(notes: &[super::catalog_sync::FieldNote]) -> (Vec<CatalogFieldNote>, u32) {
    let mut out: Vec<CatalogFieldNote> = notes
        .iter()
        .map(|n| CatalogFieldNote {
            id: n.id.clone(),
            op: if n.op.is_empty() {
                "upsert".to_string()
            } else {
                n.op.clone()
            },
            fields: n.fields.clone(),
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    let more = if out.len() > CATALOG_FIELD_NOTE_MAX {
        (out.len() - CATALOG_FIELD_NOTE_MAX) as u32
    } else {
        0
    };
    out.truncate(CATALOG_FIELD_NOTE_MAX);
    (out, more)
}

fn health_find<'a>(cfg: &'a SourceConfig, url: &str) -> Option<&'a HealthEntry> {
    let h = fxhash(&normalize_url(url));
    cfg.health.iter().find(|e| e.h == h)
}

fn health_ensure<'a>(cfg: &'a mut SourceConfig, url: &str) -> &'a mut HealthEntry {
    let h = fxhash(&normalize_url(url));
    if let Some(pos) = cfg.health.iter().position(|e| e.h == h) {
        return &mut cfg.health[pos];
    }
    cfg.health.push(HealthEntry {
        h,
        ..Default::default()
    });
    cfg.health.last_mut().expect("just pushed")
}

/// 刷新（master §3.1/§9.2/§6.5）。`selected_urls` 给出时先更新 `cfg.sources`。
///
/// `memo` 是 Relay 目录增量用的快照（R85）。**它是 in/out 参数，故意不挂在 `SourceConfig` 上**：
/// 配置有 32 KiB 序列化上限（`CONFIG_MAX_BYTES`），一份 800 频道的快照就是几十 KB，
/// 塞进去会让「刷新完保存配置」失败——症状是刷一次丢一次设置，最难查的那种。
/// 持久化交给壳侧（`host_api` 的 `source_catalog_memo_*`），本层只做纯逻辑。
pub fn refresh(
    transport: &mut dyn SourceTransport,
    cfg: &mut SourceConfig,
    selected_urls: Option<&[String]>,
    memo: &mut crate::plugins::catalog_sync::CatalogSnapshot,
    emit: &mut dyn FnMut(&SourceEvent),
) -> RefreshOutcome {
    let started = Instant::now();
    let now = unix_now();
    let mut report = RefreshReport {
        discovered: cfg.discovery.iter().filter(|d| d.enabled).count() as u32,
        ..Default::default()
    };

    // 选中 URL → 写入 sources（同 normalize_url 去重；保留已有 id/priority）。
    if let Some(urls) = selected_urls {
        for url in urls {
            let u = url.trim();
            if u.is_empty() {
                continue;
            }
            let norm = normalize_url(u);
            if cfg.sources.iter().any(|s| normalize_url(&s.url) == norm) {
                continue;
            }
            let kind = if u
                .to_ascii_lowercase()
                .split('?')
                .next()
                .unwrap_or("")
                .ends_with(".txt")
            {
                "txt"
            } else if u.to_ascii_lowercase().ends_with(".gz") {
                "m3u_gz"
            } else {
                "m3u"
            };
            cfg.sources.push(SourceEntry {
                id: format!("src-{:x}", fxhash(u)),
                url: u.to_string(),
                kind: kind.to_string(),
                priority: 0,
                enabled: true,
                whitelist: false,
            });
        }
    }

    let active: Vec<SourceEntry> = cfg.sources.iter().filter(|s| s.enabled).cloned().collect();
    let total_sources = active.len().max(1) as u32;
    emit(&SourceEvent::Progress {
        plugin: PLUGIN_ID.into(),
        stage: "fetch".into(),
        done: 0,
        total: total_sources,
    });

    let dismissed: HashSet<String> = cfg.dismissed.iter().map(|u| normalize_url(u)).collect();
    let mut dismissed_count = 0u32;
    let mut frozen_count = 0u32;
    let mut attempted = 0usize;
    let mut fetched_ok = 0u32;
    let mut failed_urls: Vec<String> = Vec::new();
    let mut matched_epg = 0u32;
    let mut channel_map: HashMap<String, Vec<NormLine>> = HashMap::new();
    let mut channel_order: Vec<String> = Vec::new();

    for (idx, src) in active.iter().enumerate() {
        wait_while_paused();
        emit(&SourceEvent::Progress {
            plugin: PLUGIN_ID.into(),
            stage: "fetch".into(),
            done: (idx + 1) as u32,
            total: total_sources,
        });
        let norm = normalize_url(&src.url);
        if dismissed.contains(&norm) {
            dismissed_count += 1;
            continue;
        }
        // 冻结判定：frozen 且 now - t < freezeTtlMs/1000 → 跳过拉取/探活。
        if let Some(h) = health_find(cfg, &src.url) {
            let ttl_s = cfg.probe.freeze_ttl_ms / 1000;
            if h.s == 2 && h.t > 0 && now.saturating_sub(h.t) < ttl_s {
                frozen_count += 1;
                continue;
            }
        }
        attempted += 1;
        // R85：catalog 源优先走 v1（首次 `since=0` 拿全量 + rev，之后拿增量），
        // 认不出协议或请求失败就退回老的 `/sub/catalog.json` 全量——增量是加速器，不是新故障点。
        let (fetched, delta_rep) = if src.kind == "catalog" {
            match sync_catalog(transport, cfg, src, memo) {
                Ok((f, rep)) => (Ok(f), rep),
                Err(e) => (Err(e), None),
            }
        } else {
            (fetch_items(transport, &src.url, &src.kind, cfg), None)
        };
        if let Some(rep) = &delta_rep {
            report.catalog_delta += 1;
            report.catalog_rev = memo.rev;
            report.catalog_lines = rep.lines as u32;
            report.catalog_upserted = rep.upserted as u32;
            report.catalog_deleted = rep.deleted as u32;
            let (notes, more) = to_field_notes(&rep.fields);
            report.catalog_fields = notes;
            report.catalog_fields_more = more;
            // R89：下线地址跨源累加，最后统一截断（一台设备可能配了多个 catalog 源）。
            for u in &rep.removed {
                if !report.catalog_removed.iter().any(|x| x == u) {
                    report.catalog_removed.push(u.clone());
                }
            }
            report.catalog_overflow = rep.overflow;
            report.catalog_replaced = rep.replaced;
        }
        match fetched {
            Ok(f) => {
                let Fetched {
                    items,
                    latency_ms,
                    hints,
                    text,
                } = f;
                let count = items.len() as u32;
                // 头行 EPG 提示（简单计数）：用同一份响应，不再为它二次拉取。
                // subscribe_json 的包装 JSON 里没有 m3u 头，跳过（旧实现会拉两遍仍得 0）。
                if src.kind != "subscribe_json" {
                    matched_epg += extract_epg_hints(&text).len() as u32;
                }
                let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
                for it in items {
                    let title = apply_alias(&it.title, cfg);
                    if let Some(g) = &it.group {
                        if cfg.normalize.drop_groups.iter().any(|d| d == g) {
                            continue;
                        }
                    }
                    if cfg
                        .normalize
                        .drop_patterns
                        .iter()
                        .any(|p| !p.is_empty() && title.contains(p.as_str()))
                    {
                        continue;
                    }
                    let key = channel_key(&it.id, &title);
                    let norm_url = normalize_url(&it.url);
                    if !seen_pairs.insert((key.clone(), norm_url.clone())) {
                        continue;
                    }
                    if !channel_map.contains_key(&key) {
                        channel_order.push(key.clone());
                    }
                    // 中枢结论按 `it.id`（出口稳定键）挂到线路上；主线路与它的 alt_urls 共用同一个
                    // id，于是同频道拿到的是同一个判断——这既是它的价值（一眼看出中枢认为这个台坏）
                    // 也是它的上限（分不出同频道哪条线路更好），所以只做诊断、不进排序。
                    let relay_bad = hints.get(&it.id).copied();
                    if let Some(r) = relay_bad {
                        report.relay_hinted += 1;
                        if r >= 2 {
                            report.relay_bad += 1;
                        }
                    }
                    channel_map.entry(key.clone()).or_default().push(NormLine {
                        key,
                        title,
                        group: it.group.clone(),
                        logo: it.logo.clone(),
                        url: it.url.clone(),
                        kind: it.kind,
                        priority: src.priority,
                        source_url: src.url.clone(),
                        content_ok: true,
                        content_code: None,
                        tier: LatencyTier::Normal,
                        latency_ms,
                        relay_bad: relay_bad == Some(2),
                    });
                }
                fetched_ok += 1;
                report.sources.push(SourceReport {
                    url: src.url.clone(),
                    kind: src.kind.clone(),
                    ok: true,
                    count,
                    latency_ms,
                    error: None,
                });
            }
            Err((code, msg)) => {
                failed_urls.push(src.url.clone());
                report.sources.push(SourceReport {
                    url: src.url.clone(),
                    kind: src.kind.clone(),
                    ok: false,
                    count: 0,
                    latency_ms: 0,
                    error: Some(format!("{code}: {msg}")),
                });
            }
        }
    }
    report.fetched = fetched_ok;
    report.failed = failed_urls.len() as u32;
    report.frozen = frozen_count;
    report.dismissed = dismissed_count;
    report.matched_epg = matched_epg;

    // ---- 验效（Probe）----
    let mut probed = 0u32;
    let mut probe_passed = 0u32;
    let mut content_rejected = 0u32;
    if cfg.probe.enabled {
        let per_channel = cfg.probe.per_channel_max.max(1) as usize;
        let mut host_cache: HashMap<String, ProbeOutcome> = HashMap::new();
        let total_probes: u32 = channel_order
            .iter()
            .map(|k| {
                channel_map
                    .get(k)
                    .map(|v| v.len().min(per_channel))
                    .unwrap_or(0)
            })
            .sum::<usize>() as u32;
        let total_probes = total_probes.max(1);
        let white: HashSet<String> = active
            .iter()
            .filter(|s| s.whitelist)
            .map(|s| normalize_url(&s.url))
            .collect();
        for key in &channel_order {
            let Some(lines) = channel_map.get_mut(key) else {
                continue;
            };
            let mut done_here = 0usize;
            for line in lines.iter_mut() {
                if done_here >= per_channel {
                    // 超配额的候选不探：保留原样（不进主线路，由配额裁剪）。
                    line.content_ok = true;
                    line.content_code = Some("E_SKIPPED_OVER_QUOTA".into());
                    continue;
                }
                done_here += 1;
                wait_while_paused();
                probed += 1;
                emit(&SourceEvent::Progress {
                    plugin: PLUGIN_ID.into(),
                    stage: "probe".into(),
                    done: probed.min(total_probes),
                    total: total_probes,
                });
                if white.contains(&normalize_url(&line.source_url)) {
                    line.content_ok = true;
                    line.content_code = None;
                    line.tier = LatencyTier::Normal;
                    line.latency_ms = 0;
                    probe_passed += 1;
                    continue;
                }
                let hk = host_key(&line.url);
                let outcome = if let Some(cached) = host_cache.get(&hk).cloned() {
                    cached
                } else {
                    let o = probe_one(transport, &line.url, cfg);
                    host_cache.insert(hk, o.clone());
                    o
                };
                line.latency_ms = outcome.latency_ms;
                line.tier = outcome.tier;
                if outcome.passed {
                    line.content_ok = true;
                    line.content_code = None;
                    probe_passed += 1;
                } else {
                    line.content_ok = false;
                    content_rejected += 1;
                    line.content_code = outcome.code.clone();
                }
            }
        }
    }
    report.probed = probed;
    report.probe_passed = probe_passed;
    report.content_rejected = content_rejected;

    // ---- 择优合并（Merge）----
    emit(&SourceEvent::Progress {
        plugin: PLUGIN_ID.into(),
        stage: "merge".into(),
        done: 1,
        total: 1,
    });
    struct Merged {
        key: String,
        title: String,
        group: Option<String>,
        logo: Option<String>,
        /// 频道类型取排序后第一条线路的类型。同一频道内各路线的类型天然一致
        /// （中枢按同一把键聚合，同键必同 kind），所以取首条不是"猜"，也没有歧义。
        kind: crate::seam::SourceKind,
        lines: Vec<NormLine>,
        pinned: bool,
    }
    let mut merged: Vec<Merged> = Vec::new();
    let mut per_source_only = 0u32;
    for key in &channel_order {
        let Some(mut lines) = channel_map.remove(key) else {
            continue;
        };
        // 排序：content_ok → latency_tier → latency_ms → priority（降序优先级）
        lines.sort_by(|a, b| {
            b.content_ok
                .cmp(&a.content_ok)
                .then(a.tier.rank().cmp(&b.tier.rank()))
                .then(a.latency_ms.cmp(&b.latency_ms))
                .then(b.priority.cmp(&a.priority))
        });
        let mut kept: Vec<NormLine> = Vec::new();
        let mut n_v4 = 0u32;
        let mut n_v6 = 0u32;
        for l in lines.into_iter() {
            if !l.content_ok {
                continue;
            }
            if is_v6_url(&l.url) {
                if n_v6 >= cfg.normalize.keep_max_v6 {
                    continue;
                }
                n_v6 += 1;
            } else {
                if n_v4 >= cfg.normalize.keep_max_v4 {
                    continue;
                }
                n_v4 += 1;
            }
            kept.push(l);
        }
        if kept.is_empty() {
            continue;
        }
        let best = &kept[0];
        let sources_used: HashSet<&str> = kept.iter().map(|l| l.source_url.as_str()).collect();
        if sources_used.len() == 1 {
            per_source_only += 1;
        }
        merged.push(Merged {
            key: best.key.clone(),
            title: best.title.clone(),
            group: best.group.clone(),
            logo: best.logo.clone(),
            kind: best.kind,
            lines: kept,
            pinned: false,
        });
    }
    report.per_source_only = per_source_only;
    // 中枢说 bad、本机却探活通过：这里 `merged` 的线路全是 content_ok 的（上面已把探活失败的丢掉），
    // 所以凡带 relay_bad 的都是一条「中枢判断在本机不成立」的证据。
    report.relay_beats_hint = merged
        .iter()
        .flat_map(|m| m.lines.iter())
        .filter(|l| l.relay_bad)
        .count() as u32;

    // ---- Overlay 重放（§4.3）----
    emit(&SourceEvent::Progress {
        plugin: PLUGIN_ID.into(),
        stage: "overlay".into(),
        done: 1,
        total: 1,
    });
    let mut hidden_by_edits = 0u32;
    let mut out: Vec<Merged> = Vec::new();
    for mut ch in merged {
        if let Some(edit) = cfg.channel_edits.iter().find(|e| e.key == ch.key) {
            if edit.hidden {
                hidden_by_edits += 1;
                continue;
            }
            if let Some(renamed) = &edit.renamed {
                if !renamed.trim().is_empty() {
                    ch.title = renamed.clone();
                }
            }
            if let Some(g) = &edit.group {
                ch.group = Some(g.clone());
            }
            ch.pinned = edit.pinned;
        }
        out.push(ch);
    }
    // pinned 置顶（稳定排序）
    out.sort_by_key(|c| if c.pinned { 0 } else { 1 });
    report.hidden_by_edits = hidden_by_edits;

    // ---- 发布（Publish）----
    emit(&SourceEvent::Progress {
        plugin: PLUGIN_ID.into(),
        stage: "publish".into(),
        done: 1,
        total: 1,
    });
    let all_failed = attempted > 0 && failed_urls.len() == attempted;
    let items_total: u32 = out.iter().map(|c| c.lines.len() as u32).sum();
    report.items = items_total;
    let mut groups: HashMap<String, u32> = HashMap::new();
    for c in &out {
        let g = c.group.clone().unwrap_or_else(|| "未分组".to_string());
        *groups.entry(g).or_insert(0) += 1;
    }
    report.groups = groups.len() as u32;

    let mut outcome = RefreshOutcome { report, m3u: None };
    if !all_failed && items_total > 0 {
        let mut m3u = String::from("#EXTM3U\n");
        for c in &out {
            for l in &c.lines {
                let mut attrs = String::new();
                if c.key.starts_with("tvg:") {
                    attrs.push_str(&format!(" tvg-id=\"{}\"", c.key.trim_start_matches("tvg:")));
                }
                if let Some(logo) = &c.logo {
                    attrs.push_str(&format!(" tvg-logo=\"{logo}\""));
                }
                if let Some(g) = &c.group {
                    attrs.push_str(&format!(" group-title=\"{g}\""));
                }
                // 发布物是 M3U 文本，类型位只有 `fluxhub-kind` 能承载。不写回去，
                // 下游 `playlist::from_bytes` 重新解析时类型就丢了——这条链上 type 会连着丢四次。
                attrs.push_str(&format!(" fluxhub-kind=\"{}\"", c.kind.as_str()));
                m3u.push_str(&format!("#EXTINF:-1{attrs},{}\n{}\n", c.title, l.url));
            }
        }
        if let Ok(pl) = crate::shell::playlist::from_bytes("source:refresh", m3u.as_bytes()) {
            outcome.report.published = true;
            outcome.report.playlist = Some(pl.to_json());
            outcome.m3u = Some(m3u);
        }
    }

    // ---- 健康更新 + 失效提醒分级（§6.3 / §6.5）----
    let attempted_urls: Vec<String> = active
        .iter()
        .filter(|s| {
            let norm = normalize_url(&s.url);
            if dismissed.contains(&norm) {
                return false;
            }
            if let Some(h) = health_find(cfg, &s.url) {
                let ttl_s = cfg.probe.freeze_ttl_ms / 1000;
                if h.s == 2 && h.t > 0 && now.saturating_sub(h.t) < ttl_s {
                    return false;
                }
            }
            true
        })
        .map(|s| s.url.clone())
        .collect();
    let frozen_after = cfg.probe.frozen_after.max(1);
    for url in &attempted_urls {
        let failed = failed_urls.iter().any(|f| f == url);
        let e = health_ensure(cfg, url);
        e.t = now;
        if failed {
            e.n = e.n.saturating_add(1);
            e.s = if e.n >= frozen_after { 2 } else { 1 };
        } else {
            e.s = 0;
            e.n = 0;
            e.last_success_t = now;
            e.notified = 0;
        }
    }

    // 分级：L2 全失败；L1 部分失败且存在独有频道（perSourceOnly>0）；否则 L0 静默。
    let level: u8 = if all_failed {
        2
    } else if !failed_urls.is_empty() && outcome.report.per_source_only > 0 {
        1
    } else {
        0
    };
    if level > 0 {
        let mut newly: Vec<String> = Vec::new();
        for url in &failed_urls {
            let e = health_ensure(cfg, url);
            if e.notified == 0 {
                e.notified = level;
                newly.push(url.clone());
            }
        }
        if !newly.is_empty() {
            emit(&SourceEvent::Alert {
                plugin: PLUGIN_ID.into(),
                level,
                source_ids: newly,
            });
        }
    }

    // R89：下线地址统一排序 + 截断。跨源累加之后才定序，否则同一份报告里
    // 两个源的地址会按「源的先后」而不是按地址排，每次刷新顺序都可能不一样。
    if !outcome.report.catalog_removed.is_empty() {
        outcome.report.catalog_removed.sort();
        outcome.report.catalog_removed.dedup();
        if outcome.report.catalog_removed.len() > CATALOG_REMOVED_MAX {
            outcome.report.catalog_removed_more =
                (outcome.report.catalog_removed.len() - CATALOG_REMOVED_MAX) as u32;
            outcome.report.catalog_removed.truncate(CATALOG_REMOVED_MAX);
        }
    }

    outcome.report.elapsed_ms = started.elapsed().as_millis() as u64;
    outcome
}

/// 清 `health[].notified`：`source_id` 给定时（按 URL 匹配）只清该源，否则全清。
/// 返回被清零的条数。
pub fn clear_notified(cfg: &mut SourceConfig, source_id: Option<&str>) -> usize {
    let mut cleared = 0usize;
    match source_id.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(id) => {
            let target = normalize_url(id);
            let h = fxhash(&target);
            for e in cfg.health.iter_mut() {
                // 只清哈希命中的那一条：health 里只存 h（fxhash(normalize_url)），
                // 不能拿 `normalize_url(id) == target` 之类的恒真式当条件，否则会清成全量。
                if e.h == h && e.notified != 0 {
                    e.notified = 0;
                    cleared += 1;
                }
            }
        }
        None => {
            for e in cfg.health.iter_mut() {
                if e.notified != 0 {
                    e.notified = 0;
                    cleared += 1;
                }
            }
        }
    }
    cleared
}

/// 把 URL 写进 `dismissed`（按 normalize_url 去重）。返回是否新增。
pub fn dismiss_url(cfg: &mut SourceConfig, url: &str) -> bool {
    let norm = normalize_url(url);
    if cfg.dismissed.iter().any(|u| normalize_url(u) == norm) {
        return false;
    }
    cfg.dismissed.push(norm);
    true
}

/// 启动刷新判定（master §11 五条规则，按序短路）。返回是否允许本次启动刷新。
pub fn should_refresh_on_start(cfg: &SourceConfig, now: u64) -> bool {
    if !cfg.refresh_on_start {
        return false;
    }
    let has_source =
        cfg.sources.iter().any(|s| s.enabled) || cfg.discovery.iter().any(|d| d.enabled);
    if !has_source {
        return false;
    }
    // TTL 判定只读 last_success_t（成功才推进）；缺字段=0 视为从未成功 → 允许刷新。
    let last = cfg
        .health
        .iter()
        .map(|h| h.last_success_t)
        .max()
        .unwrap_or(0);
    !(last > 0 && now.saturating_sub(last) < cfg.refresh_on_start_ttl_ms / 1000)
}

/// 校验并序列化配置（`source_config_set` 用）。返回文本字节数。
pub fn validate_and_serialize(cfg: &SourceConfig) -> Result<(String, usize), String> {
    validate_config(cfg)?;
    let text = config_to_json(cfg).to_string();
    let bytes = text.len();
    if bytes > CONFIG_MAX_BYTES {
        return Err(format!(
            "配置超过上限（{bytes} > {CONFIG_MAX_BYTES} 字节），请精简别名表/编辑项"
        ));
    }
    Ok((text, bytes))
}

#[cfg(test)]
mod catalog_sync_tests {
    //! R85：`sync_catalog` 的接线行为——全量打底一次、之后走增量、换源重新打底。
    //!
    //! 这里测的是**接线**，协议解析本身由 `catalog_sync` 的 15 条单测覆盖。
    //! 分开测的理由：解析对了但没接上，等于白解析。

    use super::*;
    use crate::seam::source::{HttpRequest, HttpResponse, SourceTransport, TransportError};

    struct Stub {
        replies: Vec<(String, String)>,
        seen: Vec<String>,
    }

    impl SourceTransport for Stub {
        fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
            self.seen.push(req.url.clone());
            for (u, b) in &self.replies {
                if req.url == *u {
                    return Ok(HttpResponse::ok(b.clone()));
                }
            }
            Err(TransportError::Http(404))
        }
    }

    fn cfg_with(url: &str) -> SourceConfig {
        let mut cfg = SourceConfig::default();
        cfg.allow_private = true;
        cfg.sources.push(SourceEntry {
            id: "s1".into(),
            url: url.into(),
            kind: "catalog".into(),
            priority: 0,
            enabled: true,
            whitelist: false,
        });
        cfg
    }

    fn full(rev: i64) -> String {
        format!(
            r#"{{"protocol":"relay.catalog.v1","rev":{rev},"full":true,"count":2,
                "index":[{{"id":"rh:A|G","title":"A","group":"G","url":"u1","alt_urls":["u2"],"hint_kind":"live","status":"ok"}},
                         {{"id":"rh:B|G","title":"B","group":"G","url":"u3","hint_kind":"vod","status":"bad"}}],
                "changes":[]}}"#
        )
    }

    fn up_to_date(rev: i64) -> String {
        format!(
            r#"{{"protocol":"relay.catalog.v1","rev":{rev},"full":false,"since":{rev},
                "up_to_date":true,"count":0,"changed":[],"deleted":[],"changes":[]}}"#
        )
    }

    #[test]
    fn first_call_takes_full_then_next_call_takes_delta() {
        let url = "http://h:1/sub/catalog.json?key=k";
        let mut cfg = cfg_with(url);
        let src = cfg.sources[0].clone();
        let mut stub = Stub {
            replies: vec![
                (
                    "http://h:1/api/v1/catalog?key=k&since=0".to_string(),
                    full(5),
                ),
                (
                    "http://h:1/api/v1/catalog?key=k&since=5".to_string(),
                    up_to_date(5),
                ),
            ],
            seen: Vec::new(),
        };
        let mut memo = crate::plugins::catalog_sync::CatalogSnapshot::default();

        // 第一次：没有快照 → since=0 → 整包（带 rev），3 条线路（A 主 + A 备 + B）。
        let (f, rep) = sync_catalog(&mut stub, &mut cfg, &src, &mut memo).expect("首次同步不该失败");
        assert_eq!(stub.seen[0], "http://h:1/api/v1/catalog?key=k&since=0");
        assert_eq!(f.items.len(), 3, "alt_urls 要展开成线路");
        assert_eq!(memo.rev, 5);
        assert_eq!(memo.base, "http://h:1/api/v1/catalog?key=k");
        assert!(rep.expect("首次应带报告").replaced);
        // 中枢结论要落到 hints 上（A 是 ok、B 是 bad）。
        assert_eq!(f.hints.get("rh:A|G"), Some(&0));
        assert_eq!(f.hints.get("rh:B|G"), Some(&2));

        // 第二次：有快照 → since=5 → up_to_date，清单**不得缩水**。
        let (f2, _) = sync_catalog(&mut stub, &mut cfg, &src, &mut memo).expect("增量同步不该失败");
        assert_eq!(stub.seen[1], "http://h:1/api/v1/catalog?key=k&since=5");
        assert_eq!(f2.items.len(), 3, "up_to_date 不得清空清单");
        assert_eq!(memo.rev, 5);
    }

    #[test]
    fn a_different_base_restarts_from_zero() {
        let mut cfg = cfg_with("http://h:1/sub/catalog.json?key=k");
        let src = cfg.sources[0].clone();
        let mut memo = crate::plugins::catalog_sync::CatalogSnapshot {
            rev: 9,
            base: "http://other:2/api/v1/catalog?key=old".to_string(),
            lines: Vec::new(),
        };
        let mut stub = Stub {
            replies: vec![(
                "http://h:1/api/v1/catalog?key=k&since=0".to_string(),
                full(3),
            )],
            seen: Vec::new(),
        };
        sync_catalog(&mut stub, &mut cfg, &src, &mut memo).expect("换源后应重新打底");
        assert_eq!(
            stub.seen[0], "http://h:1/api/v1/catalog?key=k&since=0",
            "换了中枢/换了 key 还拿旧 rev 去问，会得到一个错的版本号或 reset"
        );
        assert_eq!(memo.rev, 3);
    }

    #[test]
    fn unknown_protocol_falls_back_to_plain_catalog() {
        // 老中枢没有 v1：`/api/v1/catalog` 回 404 → 回退 `/sub/catalog.json` 全量，
        // 且快照必须清掉（不留「版本号说有、内容对不上」）。
        let url = "http://h:1/sub/catalog.json?key=k";
        let mut cfg = cfg_with(url);
        let src = cfg.sources[0].clone();
        let mut memo = crate::plugins::catalog_sync::CatalogSnapshot {
            rev: 7,
            base: "http://h:1/api/v1/catalog?key=k".to_string(),
            lines: Vec::new(),
        };
        let plain = r#"{"items":[{"id":"rh:A|G","title":"A","group":"G","url":"u1","hint_kind":"live","status":"ok"}]}"#;
        let mut stub = Stub {
            replies: vec![(url.to_string(), plain.to_string())],
            seen: Vec::new(),
        };
        let (f, rep) = sync_catalog(&mut stub, &mut cfg, &src, &mut memo).expect("回退全量应成功");
        assert_eq!(f.items.len(), 1);
        assert!(rep.is_none(), "回退路径没有增量报告");
        assert_eq!(memo.rev, 0, "回退后版本号必须归零");
        assert!(memo.lines.is_empty(), "回退后不得留旧快照");
    }

    // R87：字段级明细从「拼一行机器串」改成结构化列表。下面三条各自守一个分支，
    // 因为它们在界面上是完全不同的三句话（「另有 N 条」/「明细不可知」/「下线」）。
    fn note(
        id: &str,
        op: &str,
        fields: &[&str],
    ) -> crate::plugins::catalog_sync::FieldNote {
        crate::plugins::catalog_sync::FieldNote {
            id: id.to_string(),
            op: op.to_string(),
            fields: fields.iter().map(|f| f.to_string()).collect(),
        }
    }

    #[test]
    fn field_notes_keep_empty_fields_and_sort_by_id() {
        let notes = vec![
            note("rh:Z|G", "upsert", &["logo"]),
            note("rh:A|G", "upsert", &[]),
            note("rh:M|G", "delete", &[]),
        ];
        let (out, more) = to_field_notes(&notes);
        assert_eq!(more, 0);
        let ids: Vec<&str> = out.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids,
            ["rh:A|G", "rh:M|G", "rh:Z|G"],
            "按 id 稳定排序：同一份变更每次刷新都排在同一个位置，不会一刷就换顺序"
        );
        assert!(
            out[0].fields.is_empty(),
            "空 fields 不能被过滤掉——它是「明细不可知」，不是「没变」"
        );
        assert_eq!(out[1].op, "delete", "下线要带上 op，界面文案全靠它");
        assert_eq!(out[2].fields, vec!["logo".to_string()]);
    }

    #[test]
    fn field_notes_cap_and_report_how_many_were_dropped() {
        let notes: Vec<crate::plugins::catalog_sync::FieldNote> = (0..CATALOG_FIELD_NOTE_MAX + 7)
            .map(|i| note(&format!("rh:{i:04}"), "upsert", &["logo"]))
            .collect();
        let (out, more) = to_field_notes(&notes);
        assert_eq!(out.len(), CATALOG_FIELD_NOTE_MAX, "报告体不能无限长");
        assert_eq!(
            more, 7,
            "被截掉的条数必须报出来，界面才能说「另有 N 条」——否则用户以为变动就这么多"
        );
    }

    #[test]
    fn field_notes_default_missing_op_to_upsert() {
        // 中枢若不回 op（老日志形状），不能凭空当「下线」——那会让界面把活着的频道写成已下线。
        let (out, _) = to_field_notes(&[note("rh:A|G", "", &["title"])]);
        assert_eq!(out[0].op, "upsert");
    }

    #[test]
    fn an_oversized_snapshot_forces_a_full_request() {
        // R88：超限判定必须**前移到发请求之前**。放在 `patch` 里判已经太晚 ——
        // 那时增量响应已经拿到，只能把它并进一份空快照，并出来的是「只剩本次变更的几条」，
        // 随后被当成整份清单返回。
        let mut cfg = cfg_with("http://h:1/sub/catalog.json?key=k");
        let src = cfg.sources[0].clone();
        let mut memo = crate::plugins::catalog_sync::CatalogSnapshot {
            rev: 9,
            base: "http://h:1/api/v1/catalog?key=k".to_string(),
            lines: (0..(crate::plugins::catalog_sync::SNAPSHOT_MAX_LINES + 1))
                .map(|i| crate::plugins::catalog_sync::SnapLine {
                    id: format!("id{i}"),
                    title: format!("T{i}"),
                    url: format!("u{i}"),
                    ..Default::default()
                })
                .collect(),
        };
        let mut stub = Stub {
            replies: vec![(
                "http://h:1/api/v1/catalog?key=k&since=0".to_string(),
                full(11),
            )],
            seen: Vec::new(),
        };
        let (f, _) = sync_catalog(&mut stub, &mut cfg, &src, &mut memo).expect("超限应回全量");
        assert_eq!(
            stub.seen[0], "http://h:1/api/v1/catalog?key=k&since=0",
            "带着旧 rev 去问，回来的增量并进空快照就只剩几条"
        );
        assert_eq!(memo.rev, 11);
        assert_eq!(f.items.len(), 3, "重新打底后应是整包，不是几条");
    }

}
