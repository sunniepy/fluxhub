//! 能力缝（Seam）契约（§5）：类型化数据结构，插件按缝实现。
//! 内核只定义契约与事件载荷，不绑定任何具体实现（D0 × §8.3）。
pub mod asr;
pub mod book;
pub mod download;
pub mod play;
pub mod render_surface;
pub mod source;

// S8 阅读契约：book_source_provider / book_renderer 类型化缝（D0，只定义形状）。
pub use asr::{
    clamp_slice, AsrBrand, AsrCommand, AsrError, AsrProbe, AsrProvider, AsrReply, AsrRequest,
    AsrSegment, AsrTransport, NoopAsrTransport, SLICE_DEFAULT_S, SLICE_MAX_S, SLICE_MIN_S,
};
pub use book::{
    BookKind, BookMeta, BookRenderer, BookSourceError, BookSourceProvider, CatalogEntry, Chapter,
    ChapterBody, ImagePage, RenderBlock, RenderDocument, RichNode,
};
pub use download::{
    select_brand, DownloadBrand, DownloadCommand, DownloadError, DownloadEvent, DownloadProvider,
    DownloadReply, DownloadRequest, DownloadTransport, NoopTransport, Probe, TaskMap, TaskSnapshot,
};
pub use play::{
    EngineBatch, EngineCmd, EngineEvent, EngineSnapshot, FrameView, PlayEngine, PlayEngineHandle,
    PlayError, Viewport,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SourceKind {
    Live,
    Vod,
    Book,
    File,
}

impl SourceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceKind::Live => "live",
            SourceKind::Vod => "vod",
            SourceKind::Book => "book",
            SourceKind::File => "file",
        }
    }

    /// 把中枢出口声明的流类型翻成内核 kind（v2.19 起两端共用一套取值）。
    ///
    /// 中枢在两个出口都带类型：m3u 的 `fluxhub-kind` 属性与 catalog 的 `hint_kind`，
    /// 取值 `live` / `vod` / `music` / `epg` / `other`（空串表示上游没声明）。
    ///
    /// 返回 `None` 的含义是**这条不该进源清单**：
    /// - `epg` 是节目单文件而非可播内容。以前它会被当成一个频道进播放列表，
    ///   点开就是一段 XML——既播不了，还会在健康检查里长期挂着一条失败。
    ///
    /// 其余映射口径：
    /// - `music` 落 `Vod`。内核没有独立的音频 kind，而这里真正要断的是"它不是直播"，
    ///   别被套上直播断流恢复；分不分出音频轨是界面层的取舍，不该靠架构缝扩张来表达。
    /// - 空 / `other` / 未知一律 `Live`：上游没声明类型时沿用客户端一直以来的口径
    ///   （m3u 条目默认直播），**不在这一层猜**。第三方清单永远不会带这些属性，
    ///   所以旧行为逐字节不变。
    pub fn from_hint(raw: &str) -> Option<SourceKind> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "epg" | "xmltv" | "节目单" => None,
            "vod" | "video" | "movie" | "film" | "点播" | "电影" => Some(SourceKind::Vod),
            "music" | "audio" | "mv" | "音乐" => Some(SourceKind::Vod),
            _ => Some(SourceKind::Live),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceItem {
    pub id: String,
    pub kind: SourceKind,
    pub title: String,
    pub url: String,
    pub group: Option<String>,
    pub logo: Option<String>,
    /// 播放/下载前是否需二次解析（§4.10.1）
    pub need_resolve: bool,
}

/// 字幕 cue（喂 §7.5 pill 衬底）。
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    Lyric,
    Subtitle,
    Plain,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranslateCtx {
    pub from: String,
    pub to: String,
    pub hint: Hint,
}

/// TTS 选项（语速/音色可调，§4.10.1）。
#[derive(Debug, Clone, PartialEq)]
pub struct TtsOpts {
    pub rate: f32,
    pub voice: String,
}

impl Default for TtsOpts {
    fn default() -> Self {
        Self {
            rate: 1.0,
            voice: "default".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Running,
    Paused,
    Done,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub state: TaskState,
    pub percent: f64,
    pub speed_bps: u64,
    pub error: Option<String>,
}

/// EPG 节目条目。
#[derive(Debug, Clone, PartialEq)]
pub struct Programme {
    pub channel_id: String,
    pub start_ms: i64,
    pub stop_ms: i64,
    pub title: String,
}
