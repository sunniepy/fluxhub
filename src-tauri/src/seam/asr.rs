//! S7 `asr_provider` 能力缝（规格 §4.10.1 / §8.3 / §8 WBS S7）。
//!
//! 契约优先（D0）：只定义「ASR provider 可替换、流式吐带时间轴条目」所必需的
//! 类型化接口，**不含任何音频采集、进程或网络 IO**。`AsrTransport` 由壳体注入：
//! 插件只描述要执行的能力原语，真正的麦克风采集/外部引擎启动按 `audio_capture`
//! 权限在壳体侧执行；内核与插件都不直接开设备或 spawn。
//!
//! 规格要点：
//! - 切片 2–4s 兼顾延迟与准确率；
//! - 流式逐条吐 `AsrSegment`（带相对时间轴），partial 与 final 分开；
//! - 降级链：本地 faster-whisper/whisper.cpp → 云端（若配置）；
//! - 任一 provider 缺失 `continue`，主播放链不受影响（§8.3⑥）。
use serde::{Deserialize, Serialize};

/// ASR 切片时长边界（秒）。小于 2s 准确率不够，大于 4s 延迟不可接受。
pub const SLICE_MIN_S: u32 = 2;
pub const SLICE_MAX_S: u32 = 4;
pub const SLICE_DEFAULT_S: u32 = 3;

/// 把任意切片秒数钳制到规格窗口。
pub fn clamp_slice(seconds: u32) -> u32 {
    seconds.clamp(SLICE_MIN_S, SLICE_MAX_S)
}

/// 识别引擎品牌（只做选路，不绑定实现）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AsrBrand {
    /// 本地 faster-whisper / whisper.cpp（离线优先）。
    Local,
    /// 云端 ASR（需配置端点与密钥，密钥不落代码/日志）。
    Cloud,
}

impl AsrBrand {
    pub fn as_str(self) -> &'static str {
        match self {
            AsrBrand::Local => "local",
            AsrBrand::Cloud => "cloud",
        }
    }
}

/// 能力探测结果：外部引擎是否可用 + 版本串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrProbe {
    pub available: bool,
    pub version: Option<String>,
}

impl AsrProbe {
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
    pub fn is_available(&self) -> bool {
        self.available
    }
}

/// 插件向壳体请求执行的能力原语。壳体按 manifest 权限校验后再执行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsrCommand {
    /// 探测外部 ASR 引擎（version 探测）。
    Probe { binary: String },
    /// 开始采集：slice_s 必须落在 [2,4]。
    StartCapture { slice_s: u32, language: String },
    /// 停止采集并释放设备。
    StopCapture,
    /// 识别一段 PCM（base64），返回带时间轴条目。
    Recognize {
        pcm_base64: String,
        language: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsrReply {
    Probe(AsrProbe),
    CaptureStarted {
        slice_s: u32,
    },
    CaptureStopped,
    /// 识别条目：每条带相对毫秒时间轴。
    Recognized(Vec<AsrSegment>),
}

/// 一条识别结果。partial 条目可后续被 final 覆盖（同 `seq`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsrSegment {
    pub seq: u64,
    /// 相对采集起点的毫秒偏移。
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub language: String,
    pub final_result: bool,
}

impl AsrSegment {
    pub fn is_partial(&self) -> bool {
        !self.final_result
    }
}

/// 识别请求（插件 → provider）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrRequest {
    pub language: String,
    pub slice_s: u32,
    pub source: String,
}

impl AsrRequest {
    pub fn new(language: impl Into<String>, slice_s: u32) -> Self {
        Self {
            language: language.into(),
            slice_s: clamp_slice(slice_s),
            source: String::new(),
        }
    }
}

/// ASR 错误：明确区分"引擎不可用"与"识别失败"，便于上层降级。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsrError {
    Unavailable(String),
    CaptureFailed(String),
    RecognizeFailed(String),
    InvalidSlice(u32),
}

impl AsrError {
    pub fn message(&self) -> &str {
        match self {
            AsrError::Unavailable(m) => m,
            AsrError::CaptureFailed(m) => m,
            AsrError::RecognizeFailed(m) => m,
            AsrError::InvalidSlice(_) => "slice must be 2..=4 seconds",
        }
    }
}

impl std::fmt::Display for AsrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

/// 能力原语执行器：由壳体注入，插件不直接做 IO。
/// `Send`：插件实例要跨线程交给 Registry（§4 生命周期）。
pub trait AsrTransport: Send {
    fn execute(&self, cmd: &AsrCommand) -> Result<AsrReply, AsrError>;
}

/// 无 IO 的探针：用于测试与"未配置 shell"下的明确拒绝，不伪造识别结果。
pub struct NoopAsrTransport;

impl AsrTransport for NoopAsrTransport {
    fn execute(&self, cmd: &AsrCommand) -> Result<AsrReply, AsrError> {
        match cmd {
            AsrCommand::Probe { .. } => Ok(AsrReply::Probe(AsrProbe::missing())),
            _ => Err(AsrError::Unavailable("asr transport not attached".into())),
        }
    }
}

/// ASR provider 契约（插件实现，内核只认这个缝）。
pub trait AsrProvider {
    fn brand(&self) -> AsrBrand;
    fn probe(&self) -> Result<AsrProbe, AsrError>;
    fn start_capture(&mut self, req: &AsrRequest) -> Result<(), AsrError>;
    fn stop_capture(&mut self) -> Result<(), AsrError>;
    fn recognize(&mut self, pcm_base64: &str) -> Result<Vec<AsrSegment>, AsrError>;
    fn set_language(&mut self, language: &str);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slice_is_clamped_to_spec_window() {
        assert_eq!(clamp_slice(0), SLICE_MIN_S);
        assert_eq!(clamp_slice(99), SLICE_MAX_S);
        assert_eq!(clamp_slice(3), 3);
        let req = AsrRequest::new("zh", 1);
        assert_eq!(
            req.slice_s, SLICE_MIN_S,
            "请求构造时也要钳制，不能等 provider 兜底"
        );
    }

    #[test]
    fn noop_transport_never_fakes_a_recognition() {
        let t = NoopAsrTransport;
        let AsrReply::Probe(p) = t
            .execute(&AsrCommand::Probe {
                binary: "whisper".into(),
            })
            .unwrap()
        else {
            panic!("probe 必须回 Probe");
        };
        assert!(!p.is_available());
        assert!(matches!(
            t.execute(&AsrCommand::Recognize {
                pcm_base64: "AAAA".into(),
                language: "zh".into()
            }),
            Err(AsrError::Unavailable(_))
        ));
    }

    #[test]
    fn segment_partial_and_final_are_distinguishable() {
        let s = AsrSegment {
            seq: 1,
            start_ms: 100,
            end_ms: 900,
            text: "打开".into(),
            language: "zh".into(),
            final_result: false,
        };
        assert!(s.is_partial());
        assert!(!AsrSegment {
            final_result: true,
            ..s
        }
        .is_partial());
    }
}
