//! S5 `download_provider` 能力缝（规格 §5 / §4.10.1 下载 RPC / §8 WBS S5）。
//!
//! 契约优先（D0）：只定义「三下载引擎可切换」所必需的类型化接口与选路，
//! **不含任何网络、进程或文件 IO**。`DownloadTransport` 由壳体注入 —— 插件只
//! 描述要执行的能力原语，真正联网/起进程/写盘按 `network`/`local_file` 权限在
//! 壳体侧执行；内核与插件都不直接构造 socket 或 spawn。
//!
//! 下载 RPC（§4.10.1）：`Ping/SubmitTask/PauseTask/ResumeTask/CancelTask` +
//! `Progress`。薄壳维护「主程序 task_id ↔ 插件内部任务 ID」映射（[`TaskMap`]）；
//! 鉴权头/Cookie 随 [`DownloadRequest::headers`] 持久化，重试由壳体自动携带。
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

use super::TaskState;

// ---------------------------------------------------------------------------
// 引擎品牌与选路
// ---------------------------------------------------------------------------

/// 三下载引擎（S5 适配；首片 O4 只有直链单 provider）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadBrand {
    /// 静态 mp4 / 直链：HTTP 大文件、断点续传、多分片。
    Mdm,
    /// HLS / AES-128 / 分片合并 / 直播录制 / BT 磁力（m3u8 优先）。
    FluxDown,
    /// 图站 / 漫画 / 图集：命中站点正则。
    GalleryDl,
}

impl DownloadBrand {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadBrand::Mdm => "mdm",
            DownloadBrand::FluxDown => "fluxdown",
            DownloadBrand::GalleryDl => "gallery-dl",
        }
    }
}

/// gallery-dl 站点域名（大小写不敏感，按 host 精确匹配或子域匹配）。
/// 只列图站域名，避免把普通视频 CDN 误判成图集。
pub const GALLERY_SITE_PATTERNS: &[&str] = &[
    "pixiv.net",
    "danbooru.donmai.us",
    "gelbooru.com",
    "e-hentai.org",
    "exhentai.org",
    "nhentai.net",
    "twitter.com",
    "x.com",
    "instagram.com",
    "tumblr.com",
    "deviantart.com",
    "artstation.com",
    "fanbox.cc",
    "seiga.nicovideo.jp",
];

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    host_port
        .split('@')
        .next_back()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn is_gallery_site(url: &str) -> bool {
    let host = host_of(url);
    GALLERY_SITE_PATTERNS
        .iter()
        .any(|p| host == *p || host.ends_with(&format!(".{p}")))
}

fn is_torrent(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("magnet:") || lower.contains(".torrent")
}

fn is_hls(url: &str) -> bool {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    path.ends_with(".m3u8") || path.contains("/hls/")
}

/// URL → 引擎选路。图站优先（避免图站 CDN 上的 mp4 被 MDM 抢走），
/// 其次种子/HLS 走 FluxDown，其余直链走 MDM。
pub fn select_brand(url: &str) -> DownloadBrand {
    if is_gallery_site(url) {
        return DownloadBrand::GalleryDl;
    }
    if is_torrent(url) || is_hls(url) {
        return DownloadBrand::FluxDown;
    }
    DownloadBrand::Mdm
}

// ---------------------------------------------------------------------------
// 能力原语（壳体执行，插件不直接 IO）
// ---------------------------------------------------------------------------

/// `Ping` 的结果：外部引擎是否可用 + 版本串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub available: bool,
    pub version: Option<String>,
}

impl Probe {
    pub fn missing() -> Self {
        Self {
            available: false,
            version: None,
        }
    }
    pub fn available(version: impl Into<String>) -> Self {
        Self {
            available: true,
            version: Some(version.into()),
        }
    }
}

/// 插件向壳体请求执行的能力原语。壳体按 manifest 权限校验后再执行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadCommand {
    /// 探测外部下载引擎二进制（version 探测）。
    Probe { binary: String },
    /// 启动下载进程；参数由插件构造，壳体按权限执行并回报 PID。
    Spawn { program: String, args: Vec<String> },
    /// HTTP HEAD 取 Content-Length（断点续传/总大小探测）。
    Head {
        url: String,
        headers: Vec<(String, String)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadReply {
    Probe(Probe),
    Spawned {
        pid: u32,
    },
    Head {
        status: u16,
        content_length: Option<u64>,
    },
}

/// 唯一的能力出口。测试用固定应答桩，壳体用带权限校验的实现。
pub trait DownloadTransport {
    fn execute(&mut self, cmd: &DownloadCommand) -> Result<DownloadReply, DownloadError>;
}

/// 未装任何外部引擎时的默认出口：探测明确报"不可用"，执行明确报错，绝不伪造成功。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopTransport;

impl DownloadTransport for NoopTransport {
    fn execute(&mut self, cmd: &DownloadCommand) -> Result<DownloadReply, DownloadError> {
        match cmd {
            DownloadCommand::Probe { .. } => Ok(DownloadReply::Probe(Probe::missing())),
            DownloadCommand::Head { .. } => Ok(DownloadReply::Head {
                status: 0,
                content_length: None,
            }),
            DownloadCommand::Spawn { program, .. } => {
                Err(DownloadError::MissingBinary(program.clone()))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 请求 / 快照 / 任务映射
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    pub url: String,
    pub save_path: String,
    pub title: String,
    /// 鉴权头 / Cookie：随任务持久化，重试自动携带（§4.10.1）。
    pub headers: Vec<(String, String)>,
    pub total_size: Option<u64>,
}

impl DownloadRequest {
    pub fn new(url: impl Into<String>, save_path: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            save_path: save_path.into(),
            title: String::new(),
            headers: Vec::new(),
            total_size: None,
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn with_header(mut self, key: &str, value: &str) -> Self {
        self.headers.push((key.into(), value.into()));
        self
    }

    pub fn with_total_size(mut self, bytes: u64) -> Self {
        self.total_size = Some(bytes);
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskSnapshot {
    pub inner_id: String,
    pub state: TaskState,
    pub percent: f64,
    pub speed_bps: u64,
    pub error: Option<String>,
}

/// 薄壳任务映射：主程序 task_id ↔ (plugin_id, 插件内部任务 ID)（§4.10.1）。
/// 主 id 独立编号（`fh-0001`），避免与插件内部 `dl-0001` 撞号。
#[derive(Debug, Default)]
pub struct TaskMap {
    by_master: HashMap<String, (String, String)>,
    seq: u64,
}

impl TaskMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn allocate(&mut self, plugin_id: &str, inner_id: &str) -> String {
        self.seq += 1;
        let master = format!("fh-{:04}", self.seq);
        self.by_master
            .insert(master.clone(), (plugin_id.into(), inner_id.into()));
        master
    }

    /// 主 id → (plugin_id, 插件内部 id)。
    pub fn resolve(&self, master: &str) -> Option<(&str, &str)> {
        self.by_master
            .get(master)
            .map(|(plugin, inner)| (plugin.as_str(), inner.as_str()))
    }

    /// 反向查：插件内部 id → 主 id（插件回报进度时用）。
    pub fn master_of(&self, plugin_id: &str, inner_id: &str) -> Option<&str> {
        self.by_master
            .iter()
            .find(|(_, (p, i))| p == plugin_id && i == inner_id)
            .map(|(master, _)| master.as_str())
    }

    pub fn remove(&mut self, master: &str) -> Option<(String, String)> {
        self.by_master.remove(master)
    }

    pub fn len(&self) -> usize {
        self.by_master.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_master.is_empty()
    }
}

// ---------------------------------------------------------------------------
// 错误与事件载荷
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    Unsupported(&'static str),
    /// 引擎二进制缺失（能力探测失败）：如实报错，不伪造执行。
    MissingBinary(String),
    InvalidRequest(String),
    Spawn(String),
    Io(String),
}

impl DownloadError {
    pub fn code(&self) -> &'static str {
        match self {
            DownloadError::Unsupported(_) => "E_DOWNLOAD_UNSUPPORTED",
            DownloadError::MissingBinary(_) => "E_DOWNLOAD_NO_ENGINE",
            DownloadError::InvalidRequest(_) => "E_DOWNLOAD_INVALID",
            DownloadError::Spawn(_) => "E_DOWNLOAD_SPAWN",
            DownloadError::Io(_) => "E_DOWNLOAD_IO",
        }
    }
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DownloadError::Unsupported(m) => write!(f, "E_DOWNLOAD_UNSUPPORTED: {m}"),
            DownloadError::MissingBinary(m) => write!(f, "E_DOWNLOAD_NO_ENGINE: {m}"),
            DownloadError::InvalidRequest(m) => write!(f, "E_DOWNLOAD_INVALID: {m}"),
            DownloadError::Spawn(m) => write!(f, "E_DOWNLOAD_SPAWN: {m}"),
            DownloadError::Io(m) => write!(f, "E_DOWNLOAD_IO: {m}"),
        }
    }
}

impl std::error::Error for DownloadError {}

#[derive(Debug, Clone, PartialEq)]
pub enum DownloadEvent {
    Progress {
        master: String,
        plugin: String,
        brand: DownloadBrand,
        task: TaskSnapshot,
    },
    Error {
        master: String,
        plugin: String,
        code: String,
        message: String,
    },
}

impl DownloadEvent {
    pub fn topic(&self) -> &'static str {
        match self {
            DownloadEvent::Progress { .. } => "download:progress",
            DownloadEvent::Error { .. } => "download:error",
        }
    }

    /// 扁平载荷：事件消费者按字段名读，不再解一层枚举外标签。
    pub fn payload(&self) -> serde_json::Value {
        match self {
            DownloadEvent::Progress {
                master,
                plugin,
                brand,
                task,
            } => serde_json::json!({
                "taskId": master,
                "innerId": task.inner_id,
                "pluginId": plugin,
                "engine": brand.as_str(),
                "state": format!("{:?}", task.state).to_lowercase(),
                "percent": task.percent,
                "speedBps": task.speed_bps,
                "error": task.error,
            }),
            DownloadEvent::Error {
                master,
                plugin,
                code,
                message,
            } => serde_json::json!({
                "taskId": master,
                "pluginId": plugin,
                "code": code,
                "message": message,
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// 五方法契约（默认实现 = 不支持，provider 按需覆盖）
// ---------------------------------------------------------------------------

pub trait DownloadProvider {
    fn id(&self) -> &str;
    fn brand(&self) -> DownloadBrand;

    /// Ping：外部引擎能力探测（未安装 → `MissingBinary`，不伪造成功）。
    fn ping(&mut self, _t: &mut dyn DownloadTransport) -> Result<Probe, DownloadError> {
        Err(DownloadError::Unsupported("ping"))
    }

    /// SubmitTask：返回插件内部任务 id；主 id 由薄壳 [`TaskMap`] 分配。
    fn submit(
        &mut self,
        _t: &mut dyn DownloadTransport,
        _req: &DownloadRequest,
    ) -> Result<String, DownloadError> {
        Err(DownloadError::Unsupported("submit"))
    }

    fn pause(&mut self, _inner_id: &str) -> Result<(), DownloadError> {
        Err(DownloadError::Unsupported("pause"))
    }

    fn resume(&mut self, _inner_id: &str) -> Result<(), DownloadError> {
        Err(DownloadError::Unsupported("resume"))
    }

    fn cancel(&mut self, _inner_id: &str) -> Result<(), DownloadError> {
        Err(DownloadError::Unsupported("cancel"))
    }

    fn list(&self) -> Vec<TaskSnapshot> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_routing_by_url() {
        assert_eq!(
            select_brand("https://cdn.example.com/movie.mp4?token=1"),
            DownloadBrand::Mdm
        );
        assert_eq!(
            select_brand("https://cdn.example.com/live.m3u8"),
            DownloadBrand::FluxDown
        );
        assert_eq!(
            select_brand("https://example.com/hls/seg.ts"),
            DownloadBrand::FluxDown
        );
        assert_eq!(
            select_brand("magnet:?xt=urn:btih:abc"),
            DownloadBrand::FluxDown
        );
        assert_eq!(
            select_brand("https://pixiv.net/artworks/123"),
            DownloadBrand::GalleryDl
        );
        // 子域命中；普通域名含 "x.com" 子串不应误伤
        assert_eq!(
            select_brand("https://i.pixiv.net/img/a.png"),
            DownloadBrand::GalleryDl
        );
        assert_eq!(
            select_brand("https://examplex.com/a.mp4"),
            DownloadBrand::Mdm
        );
        // 图站上的 mp4 仍走 gallery-dl（图站优先）
        assert_eq!(
            select_brand("https://twitter.com/u/status/1/video.mp4"),
            DownloadBrand::GalleryDl
        );
    }

    #[test]
    fn task_map_roundtrip() {
        let mut map = TaskMap::new();
        let master = map.allocate("com.acme.mdm", "dl-0001");
        assert_eq!(master, "fh-0001");
        assert_eq!(map.resolve(&master), Some(("com.acme.mdm", "dl-0001")));
        assert_eq!(
            map.master_of("com.acme.mdm", "dl-0001"),
            Some(master.as_str())
        );
        assert_eq!(map.master_of("com.acme.mdm", "dl-9999"), None);
        assert_eq!(
            map.remove(&master),
            Some(("com.acme.mdm".into(), "dl-0001".into()))
        );
        assert!(map.is_empty());
    }

    #[test]
    fn request_carries_auth_headers() {
        let req = DownloadRequest::new("https://x/a.mp4", "/tmp/a.mp4")
            .with_title("A")
            .with_header("Cookie", "sid=abc")
            .with_total_size(4096);
        assert_eq!(
            req.headers,
            vec![("Cookie".to_string(), "sid=abc".to_string())]
        );
        assert_eq!(req.total_size, Some(4096));
    }

    #[test]
    fn noop_transport_never_fakes_success() {
        let mut t = NoopTransport;
        assert_eq!(
            t.execute(&DownloadCommand::Probe {
                binary: "mdm".into()
            }),
            Ok(DownloadReply::Probe(Probe::missing()))
        );
        assert_eq!(
            t.execute(&DownloadCommand::Spawn {
                program: "mdm".into(),
                args: vec![]
            }),
            Err(DownloadError::MissingBinary("mdm".into()))
        );
    }

    #[test]
    fn event_payload_is_flat() {
        let event = DownloadEvent::Progress {
            master: "fh-0001".into(),
            plugin: "com.acme.mdm".into(),
            brand: DownloadBrand::Mdm,
            task: TaskSnapshot {
                inner_id: "dl-0001".into(),
                state: TaskState::Running,
                percent: 42.5,
                speed_bps: 1024,
                error: None,
            },
        };
        assert_eq!(event.topic(), "download:progress");
        let p = event.payload();
        assert_eq!(p["taskId"], "fh-0001");
        assert_eq!(p["engine"], "mdm");
        assert_eq!(p["state"], "running");
        assert_eq!(p["percent"], 42.5);
        assert!(p.get("Progress").is_none(), "载荷不能带枚举外标签");
    }
}
