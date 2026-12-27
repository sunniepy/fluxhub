//! S4-A `source_provider` 能力缝（规格 §5 / §8.2 #2 / §8 WBS S4）。
//!
//! 契约优先（D0）：这里只定义「四类源可切换可解析」所必需的类型化接口，
//! **不含任何网络实现**。`SourceTransport` 由壳体注入 —— 插件只发请求，
//! 真正联网按 `network` 权限在壳体侧执行；内核与插件都不构造 socket。
//!
//! 源条目流转（§4.10.1）：插件输出标准条目 → 调度器 `validate_item` 校验过滤
//! → 入库 `source_item` → 前端渲染；播放/下载前按 `needs_resolve` 判断是否二次解析。
use super::SourceItem;
use serde::{Deserialize, Serialize};
use std::fmt;

/// 四类源 + 已存在的本地源（S4 扩容到 5 类品牌，可切换）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceBrand {
    M3u,
    Xtream,
    TvBox,
    LibreTv,
    Local,
}

impl SourceBrand {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceBrand::M3u => "m3u",
            SourceBrand::Xtream => "xtream",
            SourceBrand::TvBox => "tvbox",
            SourceBrand::LibreTv => "libretv",
            SourceBrand::Local => "local",
        }
    }
}

// ---------------------------------------------------------------------------
// 网络传输抽象（壳体实现，插件不联网）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub url: String,
    pub method: HttpMethod,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            method: HttpMethod::Get,
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn post(url: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            method: HttpMethod::Post,
            headers: Vec::new(),
            body: Some(body.into()),
        }
    }

    pub fn with_header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    /// 响应头（`(name, value)`；传输层写入时统一小写键，`header()` 大小写无关）。
    /// 目前两处用途（差异报告 #6 / #7）：`Retry-After`（429/5xx 限流冷却）与
    /// `Content-Encoding`（br / zstd 解码；brotli 没有魔数，只能按头判定）。
    /// 不关心头的桩/实现留空即可（`HttpResponse::ok` 即空表）。
    pub headers: Vec<(String, String)>,
}

impl HttpResponse {
    pub fn ok(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            headers: Vec::new(),
        }
    }

    /// 大小写无关读响应头（值去首尾空白）；不存在或值为空返回 `None`。
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    }

    /// 链式带一个响应头（测试桩 / 桩传输用）。
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_ascii_lowercase(), value.to_string()));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Network(String),
    Timeout,
    Http(u16),
}

/// 唯一的网络出口。测试用固定应答桩，壳体用带权限校验的 HTTP 实现。
pub trait SourceTransport {
    fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError>;
}

// ---------------------------------------------------------------------------
// 六方法契约的数据结构
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRequest {
    /// 分类 id（XTream category_id / TVBox tid / LibreTV type）。
    pub category: Option<String>,
    /// 页码，从 1 起；`pg`/`page` 双兼容由各源自己处理。
    pub page: u32,
    pub page_size: u32,
}

impl Default for ListRequest {
    fn default() -> Self {
        Self {
            category: None,
            page: 1,
            page_size: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourcePage {
    pub items: Vec<SourceItem>,
    pub page: u32,
    pub has_more: bool,
    pub total: Option<u64>,
}

impl SourcePage {
    pub fn empty(page: u32) -> Self {
        Self {
            items: Vec::new(),
            page,
            has_more: false,
            total: Some(0),
        }
    }
}

/// 剧集条目（`get_episodes` / `ResolveSeries` 的输出）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    pub id: String,
    pub series_id: String,
    pub title: String,
    pub season: u32,
    pub number: u32,
    pub url: String,
    /// 播放前是否需要 `resolve_play` 二次解析。
    pub need_resolve: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceMeta {
    pub id: String,
    pub title: String,
    pub plot: Option<String>,
    pub year: Option<String>,
    pub poster: Option<String>,
    pub group: Option<String>,
    pub episode_count: Option<u32>,
}

/// 二次解析结果：给 `play_engine` 的最终地址 + 请求头。
#[derive(Debug, Clone, PartialEq)]
pub struct PlayTarget {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

impl PlayTarget {
    pub fn direct(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            headers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// player_api.php 返回 auth=0 / 鉴权过期。
    Auth,
    Network(String),
    Parse(String),
    NotFound(String),
    /// TVBox 脚本含 DOM 标记 → 薄壳不兼容。
    Incompatible(String),
    /// 等 `setResult` 到超时仍无结果。
    NoResult,
    Timeout,
    MissingEntry(String),
    Unsupported(&'static str),
}

impl SourceError {
    pub fn code(&self) -> &'static str {
        match self {
            SourceError::Auth => "E_SOURCE_AUTH",
            SourceError::Network(_) => "E_SOURCE_NETWORK",
            SourceError::Parse(_) => "E_SOURCE_PARSE",
            SourceError::NotFound(_) => "E_SOURCE_NOT_FOUND",
            SourceError::Incompatible(_) => "E_SOURCE_INCOMPATIBLE",
            SourceError::NoResult => "E_SOURCE_NO_RESULT",
            SourceError::Timeout => "E_SOURCE_TIMEOUT",
            SourceError::MissingEntry(_) => "E_SOURCE_MISSING_ENTRY",
            SourceError::Unsupported(_) => "E_SOURCE_UNSUPPORTED",
        }
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::Auth => write!(f, "E_SOURCE_AUTH: credentials rejected"),
            SourceError::Network(m) => write!(f, "E_SOURCE_NETWORK: {m}"),
            SourceError::Parse(m) => write!(f, "E_SOURCE_PARSE: {m}"),
            SourceError::NotFound(m) => write!(f, "E_SOURCE_NOT_FOUND: {m}"),
            SourceError::Incompatible(m) => write!(f, "E_SOURCE_INCOMPATIBLE: {m}"),
            SourceError::NoResult => write!(f, "E_SOURCE_NO_RESULT: setResult not called"),
            SourceError::Timeout => write!(f, "E_SOURCE_TIMEOUT"),
            SourceError::MissingEntry(m) => write!(f, "E_SOURCE_MISSING_ENTRY: {m}"),
            SourceError::Unsupported(m) => write!(f, "E_SOURCE_UNSUPPORTED: {m}"),
        }
    }
}

impl std::error::Error for SourceError {}

impl From<TransportError> for SourceError {
    fn from(e: TransportError) -> Self {
        match e {
            TransportError::Network(m) => SourceError::Network(m),
            TransportError::Timeout => SourceError::Timeout,
            TransportError::Http(s) => SourceError::Network(format!("HTTP {s}")),
        }
    }
}

// ---------------------------------------------------------------------------
// 调度器校验（§4.10.1 源条目流转第二棒）
// ---------------------------------------------------------------------------

/// 允许进入 `source_item` 表的协议；其余一律过滤掉，不让脏 URL 流到播放/下载。
pub const PLAYABLE_SCHEMES: &[&str] =
    &["http", "https", "rtsp", "rtmp", "rtp", "udp", "mms", "file"];

pub fn scheme_of(url: &str) -> String {
    url.split_once("://")
        .map(|(s, _)| s)
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// 可直接播放的容器后缀（无需二次解析）。
const DIRECT_EXTS: &[&str] = &[
    "m3u8", "mp4", "ts", "mkv", "flv", "avi", "mov", "webm", "mp3", "aac", "mpd",
];

pub fn is_direct_playable(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('.')
        .next()
        .map(|e| DIRECT_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// 播放/下载前判定：条目自报 `need_resolve`，或地址本身不是可直连容器。
pub fn needs_resolve(item: &SourceItem) -> bool {
    item.need_resolve || !is_direct_playable(&item.url)
}

pub fn validate_item(item: &SourceItem) -> Result<(), SourceError> {
    if item.id.trim().is_empty() {
        return Err(SourceError::Parse("empty id".into()));
    }
    if item.title.trim().is_empty() {
        return Err(SourceError::Parse(format!("{}: empty title", item.id)));
    }
    if item.url.trim().is_empty() {
        return Err(SourceError::Parse(format!("{}: empty url", item.id)));
    }
    let scheme = scheme_of(&item.url);
    if !PLAYABLE_SCHEMES.contains(&scheme.as_str()) {
        return Err(SourceError::Parse(format!(
            "{}: scheme '{scheme}' not allowed",
            item.id
        )));
    }
    if scheme == "file" && item.url.contains("..") {
        return Err(SourceError::Parse(format!(
            "{}: path traversal in file url",
            item.id
        )));
    }
    Ok(())
}

/// 调度器批量过滤：坏条目丢弃并返回，不中断整批（§4.10.1 分批导入）。
pub fn filter_items(items: Vec<SourceItem>) -> (Vec<SourceItem>, Vec<(String, String)>) {
    let mut good = Vec::new();
    let mut bad = Vec::new();
    for item in items {
        match validate_item(&item) {
            Ok(()) => good.push(item),
            Err(e) => bad.push((item.id.clone(), e.to_string())),
        }
    }
    (good, bad)
}

// ---------------------------------------------------------------------------
// 事件载荷（§5 `source:loaded` / `source:error`）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceEvent {
    Loaded {
        plugin: String,
        brand: String,
        count: usize,
        elapsed_ms: u64,
    },
    Error {
        plugin: String,
        code: String,
        message: String,
    },
    /// 爬取流水线的阶段进度（`source:progress`）。后端已按「源数+7 阶段」聚合，低频。
    Progress {
        plugin: String,
        stage: String,
        done: u32,
        total: u32,
    },
    /// 失效提醒（`source:alert`）：刷新末尾判定 L1/L2 后低频发一条；
    /// `notified != 0` 的源不重发（「一次」语义在后端闭环）。
    Alert {
        plugin: String,
        level: u8,
        source_ids: Vec<String>,
    },
}

impl SourceEvent {
    pub fn topic(&self) -> &'static str {
        match self {
            SourceEvent::Loaded { .. } => "source:loaded",
            SourceEvent::Error { .. } => "source:error",
            SourceEvent::Progress { .. } => "source:progress",
            SourceEvent::Alert { .. } => "source:alert",
        }
    }

    /// 扁平载荷（不带枚举外标签）：事件总线的 `source:loaded` / `source:error`
    /// 消费者按字段名读，不应再解一层 `{"Loaded":{...}}`。
    pub fn payload(&self) -> serde_json::Value {
        match self {
            SourceEvent::Loaded {
                plugin,
                brand,
                count,
                elapsed_ms,
            } => serde_json::json!({
                "plugin": plugin, "brand": brand, "count": count, "elapsed_ms": elapsed_ms,
            }),
            SourceEvent::Error {
                plugin,
                code,
                message,
            } => serde_json::json!({
                "plugin": plugin, "code": code, "message": message,
            }),
            SourceEvent::Progress {
                plugin,
                stage,
                done,
                total,
            } => serde_json::json!({
                "plugin": plugin, "stage": stage, "done": done, "total": total,
            }),
            SourceEvent::Alert {
                plugin,
                level,
                source_ids,
            } => serde_json::json!({
                "plugin": plugin, "level": level, "sourceIds": source_ids,
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// 六方法契约（默认实现 = 不支持，源插件按需覆盖）
// ---------------------------------------------------------------------------

pub trait SourceProvider {
    fn id(&self) -> &str;
    fn brand(&self) -> SourceBrand;

    fn list(
        &mut self,
        _t: &mut dyn SourceTransport,
        _req: &ListRequest,
    ) -> Result<SourcePage, SourceError> {
        Err(SourceError::Unsupported("list"))
    }
    fn search(
        &mut self,
        _t: &mut dyn SourceTransport,
        _kw: &str,
        _page: u32,
    ) -> Result<SourcePage, SourceError> {
        Err(SourceError::Unsupported("search"))
    }
    fn get_stream(
        &mut self,
        _t: &mut dyn SourceTransport,
        _id: &str,
    ) -> Result<SourceItem, SourceError> {
        Err(SourceError::Unsupported("get_stream"))
    }
    fn get_episodes(
        &mut self,
        _t: &mut dyn SourceTransport,
        _series_id: &str,
    ) -> Result<Vec<Episode>, SourceError> {
        Err(SourceError::Unsupported("get_episodes"))
    }
    fn get_meta(
        &mut self,
        _t: &mut dyn SourceTransport,
        _id: &str,
    ) -> Result<SourceMeta, SourceError> {
        Err(SourceError::Unsupported("get_meta"))
    }
    fn resolve_play(
        &mut self,
        _t: &mut dyn SourceTransport,
        item: &SourceItem,
    ) -> Result<PlayTarget, SourceError> {
        Ok(PlayTarget::direct(item.url.clone()))
    }
}
