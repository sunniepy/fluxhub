//! S7-A ASR provider：本地 whisper 类引擎（faster-whisper / whisper.cpp）。
//!
//! 遵循 S4-F/S5-B 先例：插件只描述「探测哪个二进制 + 传什么参数」，真正的
//! 音频采集与引擎启动由壳体注入的 [`AsrTransport`] 执行。本机无对应二进制时
//! `probe` 明确报不可用、识别请求拒绝 —— 绝不伪造识别文本或时间轴。
//!
//! 规格 §8.3⑥：AI provider 缺失时 `continue` 而非中断，主播放链不受影响。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::asr::{
    clamp_slice, AsrBrand, AsrCommand, AsrError, AsrProbe, AsrProvider, AsrReply, AsrRequest,
    AsrSegment, AsrTransport, NoopAsrTransport, SLICE_DEFAULT_S,
};
use std::any::Any;

pub const ASR_MANIFEST: &str = include_str!("../../../plugins/acme.asr/flux.plugin.json");

/// 默认外部引擎二进制（可由 config 覆盖，不在代码里写死模型路径/API key §8.3⑤）。
pub const WHISPER_BINARY: &str = "whisper-cli";

/// 本地 ASR provider。持有 transport（壳体注入）与采集状态。
pub struct LocalAsr {
    manifest: Manifest,
    brand: AsrBrand,
    binary: String,
    language: String,
    slice_s: u32,
    transport: Box<dyn AsrTransport>,
    capturing: bool,
    seq: u64,
    last_error: Option<String>,
}

impl LocalAsr {
    pub fn new() -> Self {
        Self::with_transport(Box::new(NoopAsrTransport))
    }

    /// 注入真实 transport（壳体按 `device` 权限做采集/起进程）。
    pub fn with_transport(transport: Box<dyn AsrTransport>) -> Self {
        Self {
            manifest: serde_json::from_str(ASR_MANIFEST).expect("asr provider manifest"),
            brand: AsrBrand::Local,
            binary: WHISPER_BINARY.into(),
            language: "zh".into(),
            slice_s: SLICE_DEFAULT_S,
            transport,
            capturing: false,
            seq: 0,
            last_error: None,
        }
    }

    pub fn binary(&self) -> &str {
        &self.binary
    }

    pub fn set_binary(&mut self, binary: impl Into<String>) {
        self.binary = binary.into();
    }

    pub fn slice_s(&self) -> u32 {
        self.slice_s
    }

    pub fn capturing(&self) -> bool {
        self.capturing
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// 探测外部引擎。不可用时不报错，只记原因——上层据此降级到键盘/遥控。
    pub fn probe_engine(&mut self) -> AsrProbe {
        match self.transport.execute(&AsrCommand::Probe {
            binary: self.binary.clone(),
        }) {
            Ok(AsrReply::Probe(p)) => {
                if !p.available {
                    self.last_error = Some(format!("asr engine unavailable: {}", self.binary));
                }
                p
            }
            Ok(_) => {
                self.last_error = Some("asr probe returned malformed reply".into());
                AsrProbe::missing()
            }
            Err(e) => {
                self.last_error = Some(e.message().to_string());
                AsrProbe::missing()
            }
        }
    }
}

impl Default for LocalAsr {
    fn default() -> Self {
        Self::new()
    }
}

impl AsrProvider for LocalAsr {
    fn brand(&self) -> AsrBrand {
        self.brand
    }

    fn probe(&self) -> Result<AsrProbe, AsrError> {
        match self.transport.execute(&AsrCommand::Probe {
            binary: self.binary.clone(),
        }) {
            Ok(AsrReply::Probe(p)) => Ok(p),
            Ok(_) => Err(AsrError::Unavailable(
                "asr probe returned malformed reply".into(),
            )),
            Err(e) => Err(e),
        }
    }

    fn start_capture(&mut self, req: &AsrRequest) -> Result<(), AsrError> {
        if req.slice_s < 2 || req.slice_s > 4 {
            return Err(AsrError::InvalidSlice(req.slice_s));
        }
        match self.transport.execute(&AsrCommand::StartCapture {
            slice_s: clamp_slice(req.slice_s),
            language: req.language.clone(),
        })? {
            AsrReply::CaptureStarted { slice_s } => {
                self.slice_s = slice_s;
                self.language = req.language.clone();
                self.capturing = true;
                self.last_error = None;
                Ok(())
            }
            _ => Err(AsrError::CaptureFailed("unexpected transport reply".into())),
        }
    }

    fn stop_capture(&mut self) -> Result<(), AsrError> {
        match self.transport.execute(&AsrCommand::StopCapture)? {
            AsrReply::CaptureStopped => {
                self.capturing = false;
                Ok(())
            }
            _ => Err(AsrError::CaptureFailed("unexpected transport reply".into())),
        }
    }

    fn recognize(&mut self, pcm_base64: &str) -> Result<Vec<AsrSegment>, AsrError> {
        if !self.capturing {
            return Err(AsrError::CaptureFailed("capture not started".into()));
        }
        let reply = self.transport.execute(&AsrCommand::Recognize {
            pcm_base64: pcm_base64.to_string(),
            language: self.language.clone(),
        })?;
        match reply {
            AsrReply::Recognized(mut segments) => {
                for s in &mut segments {
                    self.seq += 1;
                    s.seq = self.seq;
                }
                Ok(segments)
            }
            _ => Err(AsrError::RecognizeFailed(
                "unexpected transport reply".into(),
            )),
        }
    }

    fn set_language(&mut self, language: &str) {
        self.language = language.to_string();
    }
}

impl Plugin for LocalAsr {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        // 探测失败不阻断启用：语音指令关掉，键盘/遥控依然可用（§8.3②）。
        let probe = self.probe_engine();
        host.events.emit(
            "com.acme.asr",
            "asr:ready",
            serde_json::json!({
                "available": probe.available,
                "engine": self.brand.as_str(),
                "binary": self.binary,
            }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        self.capturing = false;
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct FakeTransport {
        available: bool,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl AsrTransport for FakeTransport {
        fn execute(&self, cmd: &AsrCommand) -> Result<AsrReply, AsrError> {
            self.calls.lock().unwrap().push(format!("{cmd:?}"));
            match cmd {
                AsrCommand::Probe { .. } => Ok(AsrReply::Probe(if self.available {
                    AsrProbe::available("whisper 1.0")
                } else {
                    AsrProbe::missing()
                })),
                AsrCommand::StartCapture { slice_s, .. } => {
                    Ok(AsrReply::CaptureStarted { slice_s: *slice_s })
                }
                AsrCommand::StopCapture => Ok(AsrReply::CaptureStopped),
                AsrCommand::Recognize { .. } => Ok(AsrReply::Recognized(vec![AsrSegment {
                    seq: 0,
                    start_ms: 0,
                    end_ms: 3000,
                    text: "打开播放".into(),
                    language: "zh".into(),
                    final_result: true,
                }])),
            }
        }
    }

    #[test]
    fn missing_engine_does_not_fake_recognition() {
        let mut p = LocalAsr::with_transport(Box::new(FakeTransport {
            available: false,
            calls: Arc::new(Mutex::new(Vec::new())),
        }));
        assert!(!p.probe_engine().available);
        assert!(p.last_error().unwrap().contains("unavailable"));
        // 没 start_capture 就不许识别
        let err = p.recognize("AAAA").unwrap_err();
        assert!(matches!(err, AsrError::CaptureFailed(_)));
    }

    #[test]
    fn capture_recognize_assigns_monotonic_seq() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut p = LocalAsr::with_transport(Box::new(FakeTransport {
            available: true,
            calls: calls.clone(),
        }));
        let req = AsrRequest::new("zh", 1); // 钳制到 2s
        p.start_capture(&req).unwrap();
        assert_eq!(p.slice_s(), 2);
        assert!(p.capturing());
        let first = p.recognize("AAAA").unwrap();
        let second = p.recognize("BBBB").unwrap();
        assert_eq!(first[0].seq, 1);
        assert_eq!(second[0].seq, 2);
        assert_eq!(first[0].end_ms, 3000);
        p.stop_capture().unwrap();
        assert!(!p.capturing());
        assert!(calls.lock().unwrap().iter().any(|c| c.contains("Probe")) == false);
    }

    #[test]
    fn explicit_invalid_slice_is_rejected() {
        // 直接构造跳过 AsrRequest 的钳制，provider 自己也要守住 [2,4]。
        let mut p = LocalAsr::new();
        let bad = AsrRequest {
            language: "zh".into(),
            slice_s: 99,
            source: String::new(),
        };
        assert!(matches!(
            p.start_capture(&bad),
            Err(AsrError::InvalidSlice(99))
        ));
    }
}
