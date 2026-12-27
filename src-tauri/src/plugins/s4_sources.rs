//! S4-B/D 长尾源：XTream Codes（含 ResolveSeries）与 LibreTV。
//!
//! 两者都只依赖 `seam::source` 契约，网络经 `SourceTransport` 由壳体执行；
//! 插件源码没有 socket / 壳体路径。条目输出后由 `filter_items` 校验入库。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::source::{
    filter_items, scheme_of, Episode, HttpRequest, ListRequest, PlayTarget, SourceBrand,
    SourceError, SourceMeta, SourcePage, SourceProvider, SourceTransport,
};
use crate::seam::{SourceItem, SourceKind};
use serde_json::Value;
use std::any::Any;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Xtream 三类列表的短缓存 TTL（P2 改进点 ②）：`search` 一次要拉 live/vod/series 三份全量
/// （兼容服务实测 1 万 / 1.2 万 / 5 千条 ≈ 8.5 MiB，回环 debug 0.66–0.70 s/次），连续搜索、翻页、
/// `get_stream` 回查在 TTL 内复用同一份列表，0 次 HTTP。
pub const XTREAM_LIST_CACHE_TTL: Duration = Duration::from_secs(60);

/// `get_series` 响应体上限（P2 改进点 ①，2026-12-26 按真实源差异上调）：
/// 兼容服务 5000 部剧 ≈ 2.22 MiB，但真实源 3.6 万部剧原始响应可达 39.35 MB（tuliprox #950），
/// 8 MiB 会误伤正常大源；提到 48 MiB（≈ 10 万部剧），超过仍明确报错（`E_SOURCE_PARSE`），
/// 不静默截断、不静默降级成「搜不到」。传输层读体上限同批上调到 `VODHUB_MAX_TEXT`。
pub const XTREAM_SERIES_MAX_BYTES: usize = 48 * 1024 * 1024;

/// 5xx 重试的固定退避（毫秒）；只重试 1 次，429 不重试（避免加剧限流）。
const XTREAM_RETRY_BACKOFF_MS: u64 = 350;

/// `Retry-After` 冷却时长上限（秒，差异报告 #6）：服务端给 3600 也只记 10 分钟，
/// 防止异常值把源长期锁死；冷却到点自动放行，无需用户手动操作。
const XTREAM_RETRY_AFTER_MAX_SECS: u64 = 600;

/// 5xx 带 `Retry-After` 且等待超过该秒数时，放弃那次 350 ms 后的即刻重试
/// （服务端已明说要等，立刻重试既无效又加剧限流）。
const XTREAM_RETRY_AFTER_SKIP_RETRY_SECS: u64 = 2;

/// 解析 `Retry-After`（RFC 9110）：delta-seconds（`"30"`）或 HTTP-date
/// （`"Wed, 21 Oct 2015 07:28:00 GMT"`）。返回从 `now_unix` 起的等待秒数
/// （HTTP-date 已过期 → 0），并按 [`XTREAM_RETRY_AFTER_MAX_SECS`] 封顶；无法解析 → `None`。
pub fn parse_retry_after(value: &str, now_unix: u64) -> Option<u64> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    if let Ok(secs) = v.parse::<u64>() {
        return Some(secs.min(XTREAM_RETRY_AFTER_MAX_SECS));
    }
    let ts = parse_http_date(v)?;
    Some(
        ts.saturating_sub(now_unix)
            .min(XTREAM_RETRY_AFTER_MAX_SECS),
    )
}

/// IMF-fixdate（`Sun, 06 Nov 1994 08:49:37 GMT`）→ Unix 秒；其它形态（RFC 850 / asctime）不收。
fn parse_http_date(s: &str) -> Option<u64> {
    let (_, rest) = s.split_once(',')?;
    let mut it = rest.split_whitespace();
    let day: i64 = it.next()?.parse().ok()?;
    let mon: i64 = match it.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = it.next()?.parse().ok()?;
    let mut hms = it.next()?.split(':');
    let h: i64 = hms.next()?.parse().ok()?;
    let m: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next()?.parse().ok()?;
    if !(1..=31).contains(&day) || !(0..=23).contains(&h) || !(0..=59).contains(&m) || sec > 60 {
        return None;
    }
    let days = days_from_civil(year, mon, day);
    let ts = days * 86_400 + h * 3600 + m * 60 + sec;
    if ts < 0 {
        None
    } else {
        Some(ts as u64)
    }
}

/// 公历日 → 自 1970-01-01 起的天数（Howard Hinnant `days_from_civil` 算法，`mon` 1..12）。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 源限流冷却表（差异报告 #6）：`host` → 冷却到点时刻。429（或带 `Retry-After` 的 5xx）
/// 读到 `Retry-After` 后写入；冷却期内对同一 host 的请求直接失败、不再发网络请求
/// （用户连点翻页 / 连续搜索时不会继续撞限流），到点自动放行。
fn retry_gate() -> &'static std::sync::Mutex<HashMap<String, Instant>> {
    static GATE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Instant>>> =
        std::sync::OnceLock::new();
    GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// 从 URL 取 `host[:port]`（小写）作冷却键：`http://h:8080/player_api.php?...` → `h:8080`。
fn retry_gate_host(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host_port.to_ascii_lowercase()
}

/// 冷却中返回剩余秒数（向上取整、至少 1）；到点顺手清理并放行（`None`）。
fn retry_gate_remaining(host: &str) -> Option<u64> {
    let mut g = retry_gate()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let until = *g.get(host)?;
    let now = Instant::now();
    if until <= now {
        g.remove(host);
        return None;
    }
    Some(((until - now).as_millis() as u64).div_ceil(1000).max(1))
}

fn set_retry_gate(host: &str, secs: u64) {
    if secs == 0 {
        return;
    }
    let mut g = retry_gate()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let until = Instant::now() + Duration::from_secs(secs.min(XTREAM_RETRY_AFTER_MAX_SECS));
    g.insert(host.to_string(), until);
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 429 文案：有 `Retry-After` 给出确切等待秒数，没有就保持「请稍后重试」。
fn rate_limit_message(secs: Option<u64>) -> String {
    match secs {
        Some(s) if s > 0 => format!("HTTP 429 请求过于频繁（服务端限流），请 {s} 秒后重试"),
        _ => "HTTP 429 请求过于频繁（服务端限流），请稍后重试".into(),
    }
}

fn jstr(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// 真实面板常把缺失元数据写成 `"N/A"` 占位（差异报告 #10）：`jopt` 一律当缺失处理，
/// 避免 `"N/A"` 进海报/类型/年份/EPG 索引。`jstr` 保持原样，关键标识字段不在此过滤。
fn is_placeholder(s: &str) -> bool {
    s.trim().eq_ignore_ascii_case("n/a")
}

fn jopt(v: &Value, k: &str) -> Option<String> {
    let s = jstr(v, k);
    let t = s.trim();
    if t.is_empty() || is_placeholder(t) {
        None
    } else {
        Some(s)
    }
}

/// 数字 / 数字字符串 / 浮点整值 → u32；其余（如 `"S01E02"`）返回 None 交给调用方兜底。
fn parse_u32_value(v: Option<&Value>) -> Option<u32> {
    match v? {
        Value::Number(n) => n
            .as_u64()
            .map(|x| x as u32)
            .or_else(|| n.as_i64().filter(|x| *x >= 0).map(|x| x as u32))
            .or_else(|| {
                n.as_f64()
                    .filter(|f| *f >= 0.0 && f.fract() == 0.0)
                    .map(|f| f as u32)
            }),
        Value::String(s) => s.trim().parse::<u32>().ok(),
        _ => None,
    }
}

/// 清洗扩展名：去掉前导 `.` 与空白、限 ASCII 字母数字（≤ 8 位），非法则回退默认扩展名。
fn clean_ext(ext: Option<&str>) -> Option<String> {
    let e = ext?.trim().trim_start_matches('.').to_ascii_lowercase();
    if e.is_empty() || e.len() > 8 || !e.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(e)
}

/// RFC 3986 百分号编码：unreserved（`A-Z a-z 0-9 - . _ ~`）原样保留，其余按 UTF-8 字节
/// 编成大写 `%XX`。用于把账号/密码拼进 query（`player_api.php`）与路径段（`/live|movie|series/`），
/// 避免 `& # + % / 空格 ?` 等字符截断参数、错位路径或让鉴权失败（差异报告 #9）。
fn pct_encode(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
        }
    }
    out
}

/// 主机是否本机 / 私网 / 保留地址（与产品 `allow_private=false` 合规底线同尺）。
fn is_private_host(host: &str) -> bool {
    let h = host
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    if h.is_empty()
        || h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
    {
        return true;
    }
    match h.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.octets()[0] == 0
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]))
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            v6.is_loopback() || v6.is_unspecified() || v6.is_unique_local() || v6.is_unicast_link_local()
        }
        Err(_) => false,
    }
}

/// 服务端 `direct_source`：仅接受 `http(s)://` 且主机不是本机/私网/保留地址的直链；
/// 其余（空串、内网、非 http、含空白/控制字符）返回 None，调用方回退到自拼模板 URL。
/// 提取 URL 中的主机段（容忍 `user:pass@host:port` 与 IPv6 `[::1]` 形态）。
fn url_host(raw: &str) -> Option<&str> {
    let lower = raw.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &raw[8..]
    } else if lower.starts_with("http://") {
        &raw[7..]
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = match authority.rsplit_once('@') {
        Some((_, h)) => h,
        None => authority,
    };
    if host_port.is_empty() {
        return None;
    }
    if let Some(stripped) = host_port.strip_prefix('[') {
        return stripped.split(']').next();
    }
    Some(host_port.split(':').next().unwrap_or(""))
}

fn public_direct_source(obj: &Value) -> Option<String> {
    let raw = jopt(obj, "direct_source")?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let host = url_host(trimmed)?;
    if host.is_empty() || is_private_host(host) {
        return None;
    }
    Some(trimmed.to_string())
}

/// `user_info.auth` 判 0：兼容整数 0、字符串 `"0"`/`"false"`、布尔 `false`。
/// 非 0 数字/`"1"`/`"true"`/缺失一律视为通过（部分面板鉴权成功不返 auth 字段）。
fn auth_is_zero(auth: &Value) -> bool {
    match auth {
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => {
            let t = s.trim();
            t.eq_ignore_ascii_case("false") || t.parse::<f64>().map(|v| v == 0.0).unwrap_or(false)
        }
        Value::Bool(b) => !*b,
        _ => false,
    }
}

/// 在 JSON 里按候选路径找数组（兼容 `list` / `data.list` / 顶层数组）。
fn find_list(v: &Value) -> Option<&Vec<Value>> {
    if let Some(a) = v.as_array() {
        return Some(a);
    }
    for path in [&["list"][..], &["data", "list"][..], &["data", "items"][..]] {
        let mut cur = v;
        let mut ok = true;
        for k in path {
            match cur.get(*k) {
                Some(next) => cur = next,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            if let Some(a) = cur.as_array() {
                return Some(a);
            }
        }
    }
    None
}

fn json_body(t: &mut dyn SourceTransport, url: String) -> Result<Value, SourceError> {
    fetch_json(t, url, None)
}

/// 同 [`json_body`]，但解析前先做响应体字节上限守卫（超大 `get_series` 不一次性推入内存）。
fn json_body_limited(
    t: &mut dyn SourceTransport,
    url: String,
    max_bytes: usize,
) -> Result<Value, SourceError> {
    fetch_json(t, url, Some(max_bytes))
}

/// 带状态码分类与有限重试的 JSON 取体（真实 Xtream 服务端差异，2026-12-26）：
/// - 401/403：鉴权失败（WAF 挑战 / 账号被封 / 凭证错）→ `SourceError::Auth`（E_SOURCE_AUTH），
///   不再笼统归成 Network；
/// - 429：明确限流文案、**不重试**（避免火上浇油）；响应带 `Retry-After`（秒数或 HTTP-date，
///   差异报告 #6）时按它写同 host 冷却并报确切等待秒数，冷却期内同 host 直接失败不发请求；
/// - 5xx：等 [`XTREAM_RETRY_BACKOFF_MS`] 后重试 1 次，仍失败才返回带「已重试 1 次」的 Network 错误；
///   若带 `Retry-After` 且要等超过 [`XTREAM_RETRY_AFTER_SKIP_RETRY_SECS`] 秒，则不即刻重试，
///   直接写冷却并报等待秒数（服务端已明说要等，350ms 后重试只会加剧过载）；
/// - 其它 4xx：`Network("HTTP N")`；
/// - 200 后按上限校验字节再解析 JSON。
fn fetch_json(
    t: &mut dyn SourceTransport,
    url: String,
    max_bytes: Option<usize>,
) -> Result<Value, SourceError> {
    let host = retry_gate_host(&url);
    if let Some(wait) = retry_gate_remaining(&host) {
        return Err(SourceError::Network(format!(
            "HTTP 429 请求过于频繁（服务端限流），请 {wait} 秒后重试"
        )));
    }
    let mut retried = false;
    loop {
        let resp = t.fetch(&HttpRequest::get(url.clone()))?;
        let status = resp.status;
        if status == 401 || status == 403 {
            return Err(SourceError::Auth);
        }
        let retry_after = resp
            .header("retry-after")
            .and_then(|v| parse_retry_after(v, now_unix_secs()));
        if status == 429 {
            if let Some(s) = retry_after {
                set_retry_gate(&host, s);
            }
            return Err(SourceError::Network(rate_limit_message(retry_after)));
        }
        if status >= 500 {
            if let Some(s) = retry_after.filter(|s| *s > XTREAM_RETRY_AFTER_SKIP_RETRY_SECS) {
                set_retry_gate(&host, s);
                return Err(SourceError::Network(format!(
                    "HTTP {status} 服务端错误（限流/过载），请 {s} 秒后重试"
                )));
            }
            if !retried {
                retried = true;
                std::thread::sleep(Duration::from_millis(XTREAM_RETRY_BACKOFF_MS));
                continue;
            }
            return Err(SourceError::Network(format!(
                "HTTP {status} 服务端错误（已重试 1 次）"
            )));
        }
        if status >= 400 {
            return Err(SourceError::Network(format!("HTTP {status}")));
        }
        if let Some(max) = max_bytes {
            if resp.body.len() > max {
                return Err(SourceError::Parse(format!(
                    "响应超过 {max} 字节上限（实际 {} 字节）",
                    resp.body.len()
                )));
            }
        }
        return parse_json_body(&resp.body);
    }
}

/// JSON 体解析（差异报告 #10）：剥离 UTF-8 BOM 与前导空白后再交给 serde_json；
/// 去 BOM 后为空（含仅 BOM / 空串）给明确 `Parse("empty body")`，不再落到 serde 的行列错。
fn parse_json_body(body: &str) -> Result<Value, SourceError> {
    let s = body.trim_start_matches(|c: char| c == '\u{feff}' || c.is_whitespace());
    if s.is_empty() {
        return Err(SourceError::Parse("empty body".into()));
    }
    serde_json::from_str(s).map_err(|e| SourceError::Parse(e.to_string()))
}

/// 一类列表的缓存条目：`total` 与 `rejected` 随条目一起存，命中缓存时返回口径与首次一致。
struct CachedList {
    at: Instant,
    items: Vec<SourceItem>,
    total: u64,
    rejected: Vec<(String, String)>,
}

// ---------------------------------------------------------------------------
// S4-B XTream Codes
// ---------------------------------------------------------------------------

pub const XTREAM_MANIFEST: &str = include_str!("../../../plugins/acme.xtream/flux.plugin.json");

#[derive(Debug, Clone)]
pub struct XtreamConfig {
    pub base: String,
    pub username: String,
    pub password: String,
    pub live_ext: String,
    pub vod_ext: String,
    pub series_ext: String,
}

impl Default for XtreamConfig {
    fn default() -> Self {
        Self {
            base: "http://127.0.0.1:8080".into(),
            username: "u".into(),
            password: "p".into(),
            live_ext: "ts".into(),
            vod_ext: "mkv".into(),
            series_ext: "mkv".into(),
        }
    }
}

pub struct XtreamSource {
    manifest: Manifest,
    pub config: XtreamConfig,
    /// 分类名缓存（只缓存非时效数据；播放直链不缓存）。
    categories: HashMap<String, String>,
    /// EPG 与 XMLTV 共存的频道号索引（tvg-id → epg_channel_id）。
    pub epg_ids: HashMap<String, String>,
    /// 上一批被校验过滤掉的脏条目（供 `source:error` 上报，不中断整批）。
    pub rejected: Vec<(String, String)>,
    /// 三类列表短缓存：`"live" | "vod" | "series"` → 写入时刻 + 条目 + 原始条目数。
    list_cache: HashMap<&'static str, CachedList>,
    /// 列表缓存 TTL（默认 [`XTREAM_LIST_CACHE_TTL`]；`Duration::ZERO` = 禁用；单测可改写以覆盖过期路径）。
    pub list_cache_ttl: Duration,
    /// 账号信息（`player_api.php` 无 action）是否已尝试拉取：每个源实例最多 1 次，
    /// 失败不重试、按配置 `live_ext` 回退（差异报告 #8）。
    account_info_checked: bool,
    /// 由 `user_info.allowed_output_formats` 选出的直播扩展名（`None` = 用配置 `live_ext`）。
    live_ext_resolved: Option<String>,
}

impl XtreamSource {
    pub fn new(config: XtreamConfig) -> Self {
        Self {
            manifest: serde_json::from_str(XTREAM_MANIFEST).expect("xtream manifest"),
            config,
            categories: HashMap::new(),
            epg_ids: HashMap::new(),
            rejected: Vec::new(),
            list_cache: HashMap::new(),
            list_cache_ttl: XTREAM_LIST_CACHE_TTL,
            account_info_checked: false,
            live_ext_resolved: None,
        }
    }

    fn api(&self, action: &str, extra: &str) -> String {
        format!(
            "{}/player_api.php?username={}&password={}&action={}{}",
            self.config.base.trim_end_matches('/'),
            pct_encode(&self.config.username),
            pct_encode(&self.config.password),
            action,
            extra
        )
    }

    /// 账号信息 URL（`player_api.php` 不带 action），返回 `user_info`（含 `allowed_output_formats`）。
    fn account_info_url(&self) -> String {
        format!(
            "{}/player_api.php?username={}&password={}",
            self.config.base.trim_end_matches('/'),
            pct_encode(&self.config.username),
            pct_encode(&self.config.password)
        )
    }

    /// 归一 `allowed_output_formats`：接受字符串数组或单字符串，去空白/前导点、转小写，
    /// 只保留播放器直链可播的 `ts` / `m3u8`（其它格式忽略）。
    fn parse_allowed_formats(v: &Value) -> Option<Vec<String>> {
        let raw = v.pointer("/user_info/allowed_output_formats")?;
        let mut out = Vec::new();
        let mut push = |s: &str| {
            let t = s.trim().trim_start_matches('.').to_ascii_lowercase();
            if t == "ts" || t == "m3u8" {
                out.push(t);
            }
        };
        match raw {
            Value::Array(arr) => {
                for x in arr {
                    if let Some(s) = x.as_str() {
                        push(s);
                    }
                }
            }
            Value::String(s) => push(s),
            _ => {}
        }
        Some(out)
    }

    /// 直播扩展名选择规则（差异报告 #8）：白名单含 `ts` 取 `ts`；否则含 `m3u8` 取 `m3u8`；
    /// 其余（空数组 / 缺字段 / 只有未知格式）回退配置 `live_ext`。
    fn choose_live_ext(formats: &[String], fallback: &str) -> String {
        if formats.iter().any(|f| f == "ts") {
            "ts".into()
        } else if formats.iter().any(|f| f == "m3u8") {
            "m3u8".into()
        } else {
            fallback.to_string()
        }
    }

    /// 首次直播列表前拉一次账号信息，按 `allowed_output_formats` 定直播扩展名。
    /// 任何失败（网络 / 非 JSON / 鉴权失败）都静默回退配置 `live_ext`，不阻断列表；
    /// 每个源实例只尝试一次，不重复发请求。
    fn ensure_account_info(&mut self, t: &mut dyn SourceTransport) {
        if self.account_info_checked {
            return;
        }
        self.account_info_checked = true;
        let Ok(v) = json_body(t, self.account_info_url()) else {
            return;
        };
        if Self::check_auth(&v).is_err() {
            return;
        }
        if let Some(fmts) = Self::parse_allowed_formats(&v) {
            self.live_ext_resolved = Some(Self::choose_live_ext(&fmts, &self.config.live_ext));
        }
    }

    pub fn live_url(&self, stream_id: &str) -> String {
        let ext = self
            .live_ext_resolved
            .as_deref()
            .unwrap_or(&self.config.live_ext);
        format!(
            "{}/live/{}/{}/{}.{}",
            self.config.base.trim_end_matches('/'),
            pct_encode(&self.config.username),
            pct_encode(&self.config.password),
            stream_id,
            ext
        )
    }
    pub fn vod_url(&self, stream_id: &str, ext: Option<&str>) -> String {
        let ext = clean_ext(ext).unwrap_or_else(|| self.config.vod_ext.clone());
        format!(
            "{}/movie/{}/{}/{}.{}",
            self.config.base.trim_end_matches('/'),
            pct_encode(&self.config.username),
            pct_encode(&self.config.password),
            stream_id,
            ext
        )
    }
    pub fn series_url(&self, episode_id: &str) -> String {
        self.series_url_with_ext(episode_id, None)
    }
    /// 剧集直链：优先用该集的 `container_extension`（真实源常见 mp4/ts/avi，缺省才回落配置的 series_ext）。
    pub fn series_url_with_ext(&self, episode_id: &str, ext: Option<&str>) -> String {
        let ext = clean_ext(ext).unwrap_or_else(|| self.config.series_ext.clone());
        format!(
            "{}/series/{}/{}/{}.{}",
            self.config.base.trim_end_matches('/'),
            pct_encode(&self.config.username),
            pct_encode(&self.config.password),
            episode_id,
            ext
        )
    }
    /// 剧集列表项不是可播地址：指向可二次解析的 API，`need_resolve=true`。
    pub fn series_entry_url(&self, series_id: &str) -> String {
        self.api("get_series_info", &format!("&series_id={series_id}"))
    }

    /// player_api.php 的鉴权结果：auth 为 0 / `"0"` / `"false"` / `false` 一律 E_SOURCE_AUTH，
    /// 不把空列表当成成功（真实面板会把 auth 序列化成字符串，见 2026-12-26 差异报告 #5）。
    pub fn check_auth(v: &Value) -> Result<(), SourceError> {
        if let Some(auth) = v.pointer("/user_info/auth") {
            if auth_is_zero(auth) {
                return Err(SourceError::Auth);
            }
        }
        Ok(())
    }

    pub fn parse_categories(&mut self, v: &Value) -> Result<Vec<(String, String)>, SourceError> {
        Self::check_auth(v)?;
        let arr = find_list(v).ok_or_else(|| SourceError::Parse("categories: no array".into()))?;
        let mut out = Vec::new();
        for c in arr {
            let id = jstr(c, "category_id");
            let name = jstr(c, "category_name");
            if id.is_empty() {
                continue;
            }
            self.categories.insert(id.clone(), name.clone());
            out.push((id, name));
        }
        Ok(out)
    }

    fn item_from_stream(&mut self, s: &Value, kind: SourceKind) -> Option<SourceItem> {
        let id = jstr(s, "stream_id");
        let title = jopt(s, "name").unwrap_or_default();
        if id.is_empty() || title.is_empty() {
            return None;
        }
        let cat = jopt(s, "category_id");
        let group = cat
            .as_ref()
            .and_then(|c| self.categories.get(c))
            .cloned()
            .or(cat);
        let item_id = format!("xtream-{kind:?}-{id}").to_ascii_lowercase();
        let epg = jopt(s, "epg_channel_id");
        if let Some(e) = &epg {
            // 用标准条目的 id 做索引：tvg-id → epg_channel_id，EPG 与 XMLTV 共存。
            self.epg_ids.insert(item_id.clone(), e.clone());
        }
        // 真实服务端可能直接给公网直链（反代/中转面板）：优先采用，内网/非 http 直链
        // 由 public_direct_source 拒绝并回退到自拼模板。
        let direct = public_direct_source(s);
        let url = match kind {
            SourceKind::Live => direct.unwrap_or_else(|| self.live_url(&id)),
            SourceKind::Vod => direct.unwrap_or_else(|| {
                self.vod_url(&id, jopt(s, "container_extension").as_deref())
            }),
            _ => return None,
        };
        Some(SourceItem {
            id: item_id,
            kind,
            title,
            url,
            group,
            logo: jopt(s, "stream_icon").or_else(|| jopt(s, "cover")),
            need_resolve: false,
        })
    }

    pub fn parse_streams(
        &mut self,
        v: &Value,
        kind: SourceKind,
    ) -> Result<Vec<SourceItem>, SourceError> {
        Self::check_auth(v)?;
        let arr = find_list(v).ok_or_else(|| SourceError::Parse("streams: no array".into()))?;
        Ok(arr
            .iter()
            .filter_map(|s| self.item_from_stream(s, kind))
            .collect())
    }

    /// 剧集总表：series 条目不可直播，need_resolve=true（§4.10.1）。
    pub fn parse_series(&mut self, v: &Value) -> Result<Vec<SourceItem>, SourceError> {
        Self::check_auth(v)?;
        let arr = find_list(v).ok_or_else(|| SourceError::Parse("series: no array".into()))?;
        let mut out = Vec::new();
        for s in arr {
            let id = jstr(s, "series_id");
            let title = jopt(s, "name").unwrap_or_default();
            if id.is_empty() || title.is_empty() {
                continue;
            }
            let cat = jopt(s, "category_id");
            out.push(SourceItem {
                id: format!("xtream-series-{id}"),
                kind: SourceKind::Vod,
                title,
                url: self.series_entry_url(&id),
                group: cat
                    .as_ref()
                    .and_then(|c| self.categories.get(c))
                    .cloned()
                    .or(cat),
                logo: jopt(s, "cover"),
                need_resolve: true,
            });
        }
        Ok(out)
    }

    /// ResolveSeries：get_series_info 的 `episodes` → 标准 Episode 列表。
    /// 真实源形态兼容（2026-12-26 差异报告 #3）：
    /// - 季号 map `{"1":[...], "0":[...]}`：`"0"` 季（Specials）保留为第 0 季，不再归入第 1 季；
    /// - 季键非数字：优先取每集自带的数字 `season`，仍无则记 0 季（不静默归 1）；
    /// - 索引式季数组 `[[...],[...]]` 或单集对象数组：按位置展开（数组内季号 = 索引 + 1，
    ///   单集自带 `season` 时以它为准）；
    /// - `episodes` 缺失 / null / 空数组 / 空对象：返回 NotFound（不再报 Parse「no episodes map」）；
    /// - 每集直链优先用该集 `container_extension` 与公网 `direct_source`。
    pub fn resolve_series(&self, v: &Value, series_id: &str) -> Result<Vec<Episode>, SourceError> {
        Self::check_auth(v)?;
        let mut out = Vec::new();
        match v.get("episodes") {
            None | Some(Value::Null) => {}
            Some(Value::Object(map)) => {
                for (season_key, list) in map {
                    let Some(arr) = list.as_array() else { continue };
                    let key_season = season_key.trim().parse::<u32>().ok();
                    for (idx, ep) in arr.iter().enumerate() {
                        self.push_episode(&mut out, ep, series_id, key_season, idx + 1);
                    }
                }
            }
            Some(Value::Array(items)) => {
                for (si, item) in items.iter().enumerate() {
                    match item {
                        Value::Array(arr) => {
                            for (idx, ep) in arr.iter().enumerate() {
                                self.push_episode(
                                    &mut out,
                                    ep,
                                    series_id,
                                    Some((si + 1) as u32),
                                    idx + 1,
                                );
                            }
                        }
                        Value::Object(_) => {
                            self.push_episode(&mut out, item, series_id, None, si + 1);
                        }
                        _ => {}
                    }
                }
            }
            Some(other) => {
                return Err(SourceError::Parse(format!(
                    "series_info: unsupported episodes type ({})",
                    serde_json::to_string(other).unwrap_or_default()
                )));
            }
        }
        out.sort_by_key(|e| (e.season, e.number));
        if out.is_empty() {
            return Err(SourceError::NotFound(format!("series {series_id}")));
        }
        Ok(out)
    }

    fn push_episode(
        &self,
        out: &mut Vec<Episode>,
        ep: &Value,
        series_id: &str,
        season_hint: Option<u32>,
        order: usize,
    ) {
        if !ep.is_object() {
            return;
        }
        let id = jstr(ep, "id");
        if id.is_empty() {
            return;
        }
        // 集内自带数字 season 优先（季键非数字/缺失时由它兜底），否则用季键或数组位置
        let season = parse_u32_value(ep.get("season"))
            .or(season_hint)
            .unwrap_or(0);
        // 集号：episode_num（数字或字符串）→ episode → 数组内顺序（非数字集号不再全退化成 0）
        let number = parse_u32_value(ep.get("episode_num"))
            .or_else(|| parse_u32_value(ep.get("episode")))
            .unwrap_or(order as u32);
        let title = jopt(ep, "title").unwrap_or_else(|| format!("第 {number} 集"));
        let url = public_direct_source(ep).unwrap_or_else(|| {
            self.series_url_with_ext(&id, jopt(ep, "container_extension").as_deref())
        });
        out.push(Episode {
            id,
            series_id: series_id.to_string(),
            title,
            season,
            number,
            url,
            need_resolve: false,
        });
    }

    pub fn parse_meta(&self, v: &Value, id: &str) -> SourceMeta {
        let info = v.get("info").unwrap_or(v);
        SourceMeta {
            id: id.to_string(),
            title: jopt(info, "name").unwrap_or_default(),
            plot: jopt(info, "plot"),
            year: jopt(info, "year"),
            poster: jopt(info, "cover").or_else(|| jopt(info, "movie_image")),
            group: jopt(info, "genre"),
            episode_count: v.get("episodes").and_then(|e| match e {
                Value::Object(m) => Some(
                    m.values()
                        .filter_map(|x| x.as_array().map(|a| a.len() as u32))
                        .sum(),
                ),
                Value::Array(items) => Some(
                    items
                        .iter()
                        .map(|x| match x {
                            Value::Array(a) => a.len() as u32,
                            Value::Object(_) => 1,
                            _ => 0,
                        })
                        .sum(),
                ),
                _ => None,
            }),
        }
    }

    fn fetch_categories(
        &mut self,
        t: &mut dyn SourceTransport,
        kind: &str,
    ) -> Result<(), SourceError> {
        let action = match kind {
            "vod" => "get_vod_categories",
            "series" => "get_series_categories",
            _ => "get_live_categories",
        };
        let v = json_body(t, self.api(action, ""))?;
        self.parse_categories(&v)?;
        Ok(())
    }
}

impl SourceProvider for XtreamSource {
    fn id(&self) -> &str {
        "com.acme.xtream"
    }
    fn brand(&self) -> SourceBrand {
        SourceBrand::Xtream
    }

    fn list(
        &mut self,
        t: &mut dyn SourceTransport,
        req: &ListRequest,
    ) -> Result<SourcePage, SourceError> {
        let (kind, action) = match req.category.as_deref() {
            Some(c) if c.starts_with("vod") => (SourceKind::Vod, "get_vod_streams"),
            Some(c) if c.starts_with("series") => (SourceKind::Vod, "get_series"),
            _ => (SourceKind::Live, "get_live_streams"),
        };
        let cache_key: &'static str = match action {
            "get_vod_streams" => "vod",
            "get_series" => "series",
            _ => "live",
        };
        // P2 改进点 ②：TTL 内复用上次列表（search 的三类扫描、翻页、get_stream 回查都命中）。
        if !self.list_cache_ttl.is_zero() {
            if let Some(c) = self
                .list_cache
                .get(cache_key)
                .filter(|c| c.at.elapsed() < self.list_cache_ttl)
            {
                self.rejected = c.rejected.clone();
                return Ok(SourcePage {
                    items: c.items.clone(),
                    page: req.page,
                    has_more: false,
                    total: Some(c.total),
                });
            }
        }
        self.fetch_categories(t, req.category.as_deref().unwrap_or("live"))?;
        // 差异报告 #8：直播直链扩展名按账号 `allowed_output_formats` 决定，首次直播列表前拉一次账号信息。
        if matches!(kind, SourceKind::Live) {
            self.ensure_account_info(t);
        }
        // P2 改进点 ①：get_series 走带字节上限的取体，避免超大响应一次性推入内存。
        let v = if action == "get_series" {
            json_body_limited(t, self.api(action, ""), XTREAM_SERIES_MAX_BYTES)?
        } else {
            json_body(t, self.api(action, ""))?
        };
        let items = match action {
            "get_series" => self.parse_series(&v)?,
            "get_vod_streams" => self.parse_streams(&v, kind)?,
            _ => self.parse_streams(&v, kind)?,
        };
        let (items, rejected) = filter_items(items);
        // 脏条目只丢弃不中断整批（§4.10.1），错误留给组合根上报 source:error。
        let total = items_len_hint(&v);
        self.rejected = rejected;
        if !self.list_cache_ttl.is_zero() {
            self.list_cache.insert(
                cache_key,
                CachedList {
                    at: Instant::now(),
                    items: items.clone(),
                    total,
                    rejected: self.rejected.clone(),
                },
            );
        }
        Ok(SourcePage {
            items,
            page: req.page,
            has_more: false,
            total: Some(total),
        })
    }

    /// R2（P2 阻断项）：依次查 live（`category=None`）、vod（`Some("vod")`）、series（`Some("series")`）三类，
    /// 按 id 去重后按标题包含过滤（`to_lowercase`）；任一类别返回 `Err` 整体返回该 `Err`（不静默降级成「搜不到」）。
    fn search(
        &mut self,
        t: &mut dyn SourceTransport,
        kw: &str,
        page: u32,
    ) -> Result<SourcePage, SourceError> {
        let kw_lower = kw.to_lowercase();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut matched: Vec<SourceItem> = Vec::new();
        for category in [None, Some("vod"), Some("series")] {
            let all = self.list(
                t,
                &ListRequest {
                    category: category.map(str::to_string),
                    page: 1,
                    page_size: 500,
                },
            )?;
            for it in all.items {
                if !seen.insert(it.id.clone()) {
                    continue;
                }
                if it.title.to_lowercase().contains(&kw_lower) {
                    matched.push(it);
                }
            }
        }
        let total = matched.len() as u64;
        Ok(SourcePage {
            items: matched,
            page,
            has_more: false,
            total: Some(total),
        })
    }

    fn get_stream(
        &mut self,
        t: &mut dyn SourceTransport,
        id: &str,
    ) -> Result<SourceItem, SourceError> {
        let all = self.list(t, &ListRequest::default())?;
        all.items
            .into_iter()
            .find(|i| i.id == id || i.id.ends_with(id))
            .ok_or_else(|| SourceError::NotFound(id.to_string()))
    }

    fn get_episodes(
        &mut self,
        t: &mut dyn SourceTransport,
        series_id: &str,
    ) -> Result<Vec<Episode>, SourceError> {
        let v = json_body(
            t,
            self.api("get_series_info", &format!("&series_id={series_id}")),
        )?;
        self.resolve_series(&v, series_id)
    }

    fn get_meta(
        &mut self,
        t: &mut dyn SourceTransport,
        id: &str,
    ) -> Result<SourceMeta, SourceError> {
        let raw = id.rsplit('-').next().unwrap_or(id);
        // 剧集条目（`xtream-series-<series_id>`）的元数据在 get_series_info 里（`info` + `episodes`），
        // 不能拿 series_id 去调 get_vod_info（那是电影接口）。
        if id.starts_with("xtream-series-") {
            let v = json_body(t, self.api("get_series_info", &format!("&series_id={raw}")))?;
            return Ok(self.parse_meta(&v, id));
        }
        let v = json_body(t, self.api("get_vod_info", &format!("&vod_id={raw}")))?;
        Ok(self.parse_meta(&v, id))
    }

    fn resolve_play(
        &mut self,
        t: &mut dyn SourceTransport,
        item: &SourceItem,
    ) -> Result<PlayTarget, SourceError> {
        if item.need_resolve {
            let raw = item.id.rsplit('-').next().unwrap_or(&item.id);
            let eps = self.get_episodes(t, raw)?;
            let first = eps
                .first()
                .ok_or_else(|| SourceError::NotFound(raw.to_string()))?;
            return Ok(PlayTarget {
                url: first.url.clone(),
                headers: vec![("User-Agent".into(), "FluxHub/0.7".into())],
            });
        }
        Ok(PlayTarget {
            url: item.url.clone(),
            headers: vec![("User-Agent".into(), "FluxHub/0.7".into())],
        })
    }
}

fn items_len_hint(v: &Value) -> u64 {
    find_list(v).map(|a| a.len() as u64).unwrap_or(0)
}

impl Plugin for XtreamSource {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            self.id(),
            "source_provider:ready",
            serde_json::json!({ "brand": "xtream" }),
        );
        Ok(())
    }
    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

// ---------------------------------------------------------------------------
// S4-D LibreTV（$$$ 多线路 / 时效 token 禁缓存 / pg·page 双兼容）
// ---------------------------------------------------------------------------

pub const LIBRETV_MANIFEST: &str = include_str!("../../../plugins/acme.libretv/flux.plugin.json");
pub const SOURCE_SEP: &str = "$$$";

pub struct LibreTvSource {
    manifest: Manifest,
    pub base: String,
    /// 只缓存不含时效 token 的条目；带 token 的结果一律不落缓存。
    cache: HashMap<String, Vec<SourceItem>>,
}

impl LibreTvSource {
    pub fn new(base: &str) -> Self {
        Self {
            manifest: serde_json::from_str(LIBRETV_MANIFEST).expect("libretv manifest"),
            base: base.to_string(),
            cache: HashMap::new(),
        }
    }

    /// 按 $$$ 拆多线路（§4.10.1 LibreTV）。
    pub fn split_sources(text: &str) -> Vec<String> {
        text.split(SOURCE_SEP)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect()
    }

    /// 时效参数：token / expires / sign / auth_key / t= 时间戳 → 禁止缓存。
    pub fn has_expiring_token(url: &str) -> bool {
        let q = url.split_once('?').map(|(_, q)| q).unwrap_or("");
        [
            "token=",
            "expires=",
            "exp=",
            "sign=",
            "auth_key=",
            "signature=",
            "t=",
        ]
        .iter()
        .any(|k| q.to_ascii_lowercase().contains(k))
    }

    pub fn cacheable(url: &str) -> bool {
        !Self::has_expiring_token(url) && scheme_of(url) != "udp"
    }

    /// 分页双兼容：URL 里已有 pg= 就改 pg，已有 page= 就改 page，否则补 pg=。
    pub fn page_url(base: &str, page: u32) -> String {
        let (path, query) = base.split_once('?').unwrap_or((base, ""));
        let mut pairs: Vec<(String, String)> = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (k.to_string(), v.to_string())
            })
            .collect();
        let key = if pairs.iter().any(|(k, _)| k == "page") {
            "page"
        } else if pairs.iter().any(|(k, _)| k == "pg") {
            "pg"
        } else {
            "pg"
        };
        let mut replaced = false;
        for (k, v) in pairs.iter_mut() {
            if k == key {
                *v = page.to_string();
                replaced = true;
            }
        }
        if !replaced {
            pairs.push((key.to_string(), page.to_string()));
        }
        let q = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        format!("{path}?{q}")
    }

    /// 兼容三种 JSON 形状：顶层数组 / {list:[...]} / {data:{list:[...]}}。
    pub fn parse_items(v: &Value, id_prefix: &str) -> Result<Vec<SourceItem>, SourceError> {
        let arr = find_list(v).ok_or_else(|| SourceError::Parse("libretv: no list".into()))?;
        let mut out = Vec::new();
        for (idx, o) in arr.iter().enumerate() {
            let id = jstr(o, "vod_id");
            let title = jopt(o, "vod_name")
                .or_else(|| jopt(o, "name"))
                .unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let play = jopt(o, "vod_play_url")
                .or_else(|| jopt(o, "url"))
                .unwrap_or_default();
            let lines = Self::split_sources(&play);
            let base_id = if id.is_empty() {
                format!("{id_prefix}-{idx}")
            } else {
                id
            };
            for (n, line) in lines.iter().enumerate() {
                // 每条线路常写成「第01集$http://...」：取最后一个 $ 之后的真实地址。
                let url = line.rsplit('$').next().unwrap_or(line).trim().to_string();
                if url.is_empty() {
                    continue;
                }
                out.push(SourceItem {
                    id: if lines.len() > 1 {
                        format!("{base_id}#{}", n + 1)
                    } else {
                        base_id.clone()
                    },
                    kind: SourceKind::Vod,
                    title: if lines.len() > 1 {
                        format!("{title} · 线路{}", n + 1)
                    } else {
                        title.clone()
                    },
                    url: url.clone(),
                    group: jopt(o, "type_name").or_else(|| jopt(o, "group")),
                    logo: jopt(o, "vod_pic").or_else(|| jopt(o, "pic")),
                    need_resolve: false,
                });
            }
        }
        Ok(out)
    }

    /// 返回 (条目, 总条数, 总页数)：`pagecount` 是页数不是条数，别混用。
    fn fetch_page(
        &mut self,
        t: &mut dyn SourceTransport,
        page: u32,
    ) -> Result<(Vec<SourceItem>, u64, u64), SourceError> {
        let url = Self::page_url(&self.base, page);
        if let Some(hit) = self.cache.get(&url) {
            return Ok((hit.clone(), hit.len() as u64, 1));
        }
        let v = json_body(t, url.clone())?;
        let (items, _) = filter_items(Self::parse_items(&v, "libretv")?);
        let pages = v
            .pointer("/pagecount")
            .and_then(|x| x.as_u64())
            .or_else(|| v.pointer("/page_count").and_then(|x| x.as_u64()))
            .unwrap_or(1);
        let total = v
            .pointer("/total")
            .and_then(|x| x.as_u64())
            .unwrap_or(items.len() as u64);
        if Self::cacheable(&url) {
            self.cache.insert(url, items.clone());
        }
        Ok((items, total, pages))
    }
}

impl SourceProvider for LibreTvSource {
    fn id(&self) -> &str {
        "com.acme.libretv"
    }
    fn brand(&self) -> SourceBrand {
        SourceBrand::LibreTv
    }

    fn list(
        &mut self,
        t: &mut dyn SourceTransport,
        req: &ListRequest,
    ) -> Result<SourcePage, SourceError> {
        let (items, total, pages) = self.fetch_page(t, req.page.max(1))?;
        let size = req.page_size.max(1) as u64;
        Ok(SourcePage {
            items,
            page: req.page.max(1),
            has_more: (req.page as u64) < pages || total > req.page as u64 * size,
            total: Some(total),
        })
    }

    fn search(
        &mut self,
        t: &mut dyn SourceTransport,
        kw: &str,
        page: u32,
    ) -> Result<SourcePage, SourceError> {
        let (items, _, _) = self.fetch_page(t, page.max(1))?;
        let kw_lower = kw.to_ascii_lowercase();
        let matched: Vec<SourceItem> = items
            .into_iter()
            .filter(|i| i.title.to_ascii_lowercase().contains(&kw_lower))
            .collect();
        Ok(SourcePage {
            items: matched.clone(),
            page,
            has_more: false,
            total: Some(matched.len() as u64),
        })
    }

    fn resolve_play(
        &mut self,
        t: &mut dyn SourceTransport,
        item: &SourceItem,
    ) -> Result<PlayTarget, SourceError> {
        if Self::has_expiring_token(&item.url) {
            // 时效 token 必须现取：不读缓存，重新请求一次并带 no-store。
            let resp = t.fetch(
                &HttpRequest::get(item.url.clone()).with_header("Cache-Control", "no-store"),
            )?;
            let fresh = serde_json::from_str::<Value>(&resp.body)
                .ok()
                .and_then(|v| jopt(&v, "url").or_else(|| jopt(&v, "play_url")))
                .unwrap_or_else(|| item.url.clone());
            return Ok(PlayTarget {
                url: fresh,
                headers: vec![("Cache-Control".into(), "no-store".into())],
            });
        }
        Ok(PlayTarget::direct(item.url.clone()))
    }
}

impl Plugin for LibreTvSource {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            self.id(),
            "source_provider:ready",
            serde_json::json!({ "brand": "libretv" }),
        );
        Ok(())
    }
    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}
