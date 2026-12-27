//! com.acme.tts —— tts_provider（§8.2 #9，S3 头部）。
//! 本地引擎 → 系统语音兜底；speak/stop/set_rate/set_voice；事件 tts:state/done。
use crate::kernel::error::KernelError;
use crate::kernel::event_bus::EventBus;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::TtsOpts;
use std::any::Any;
use std::collections::VecDeque;

pub const MANIFEST_JSON: &str = include_str!("../../../plugins/acme.tts/flux.plugin.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtsState {
    Idle,
    Speaking,
}

/// 引擎降级链：local → system（§8.3 降级表）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Local,
    System,
}

pub struct TtsPlugin {
    manifest: Manifest,
    queue: VecDeque<(String, TtsOpts)>,
    state: TtsState,
    engine: Engine,
    /// 本地引擎可用性（真实部署由壳体探测；此处为可配置开关）
    local_available: bool,
    opts: TtsOpts,
}

impl TtsPlugin {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("acme.tts manifest"),
            queue: VecDeque::new(),
            state: TtsState::Idle,
            engine: Engine::Local,
            local_available: true,
            opts: TtsOpts::default(),
        }
    }

    pub fn state(&self) -> TtsState {
        self.state
    }

    pub fn engine(&self) -> Engine {
        self.engine
    }

    /// 入队朗读；本地不可用自动降级到系统语音（continue 不中断）。
    pub fn speak(&mut self, text: &str, opts: Option<TtsOpts>, events: &EventBus) -> TtsState {
        let opts = opts.unwrap_or_else(|| self.opts.clone());
        self.queue.push_back((text.to_string(), opts));
        self.engine = if self.local_available {
            Engine::Local
        } else {
            Engine::System
        };
        self.state = TtsState::Speaking;
        events.emit(
            "com.acme.tts",
            "tts:state",
            serde_json::json!({ "state": "speaking", "engine": format!("{:?}", self.engine).to_lowercase(), "queued": self.queue.len() }),
        );
        self.state
    }

    /// 停止并清空队列。
    pub fn stop(&mut self, events: &EventBus) {
        self.queue.clear();
        self.state = TtsState::Idle;
        events.emit(
            "com.acme.tts",
            "tts:done",
            serde_json::json!({ "state": "idle" }),
        );
    }

    pub fn set_rate(&mut self, rate: f32) {
        self.opts.rate = rate.clamp(0.5, 3.0);
    }

    pub fn set_voice(&mut self, voice: &str) {
        self.opts.voice = voice.to_string();
    }

    pub fn set_local_available(&mut self, ok: bool) {
        self.local_available = ok;
    }

    /// 队列推进（真实部署由音频回调驱动）：队首完成 → 下一条 / done。
    pub fn tick(&mut self, events: &EventBus) -> TtsState {
        if self.state == TtsState::Speaking {
            self.queue.pop_front();
            if self.queue.is_empty() {
                self.state = TtsState::Idle;
                events.emit(
                    "com.acme.tts",
                    "tts:done",
                    serde_json::json!({ "state": "idle" }),
                );
            }
        }
        self.state
    }

    pub fn pending(&self) -> usize {
        self.queue.len()
    }
}

impl Default for TtsPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for TtsPlugin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.acme.tts",
            "tts:ready",
            serde_json::json!({ "chain": ["local", "system"] }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        self.queue.clear();
        self.state = TtsState::Idle;
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speak_queue_and_done() {
        let bus = EventBus::new();
        let mut p = TtsPlugin::new();
        p.speak("第一句", None, &bus);
        p.speak("第二句", None, &bus);
        assert_eq!(p.pending(), 2);
        assert_eq!(p.tick(&bus), TtsState::Speaking);
        assert_eq!(p.tick(&bus), TtsState::Idle);
        let rx = bus.take_receiver().unwrap();
        // S5-D：tts:done 属低优事件，走独立 worker 攒批队列，需带超时等待。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let mut seen_done = false;
        while std::time::Instant::now() < deadline {
            match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(e) if e.topic == "tts:done" => {
                    seen_done = true;
                    break;
                }
                Ok(_) => continue,
                Err(_) => continue,
            }
        }
        assert!(seen_done, "低优 tts:done 必须最终到达");
    }

    #[test]
    fn system_fallback_when_local_unavailable() {
        let bus = EventBus::new();
        let mut p = TtsPlugin::new();
        p.set_local_available(false);
        p.speak("兜底", None, &bus);
        assert_eq!(p.engine(), Engine::System);
        p.stop(&bus);
        assert_eq!(p.state(), TtsState::Idle);
    }

    #[test]
    fn rate_clamped() {
        let mut p = TtsPlugin::new();
        p.set_rate(9.0);
        assert!(p.opts.rate <= 3.0);
    }
}
