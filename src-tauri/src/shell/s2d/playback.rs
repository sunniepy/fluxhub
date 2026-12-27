//! S2-D → play_engine 缝的适配器：把真窗口 mpv 引擎变成插件可用的 `PlayEngine`。
//!
//! 方向很重要：**壳体适配缝，插件不依赖壳体**。
//! - 本文件知道 X11 / libmpv / 物理矩形；
//! - `plugins/core_mpv.rs` 只知道 `EngineCmd` / `EngineSnapshot` / `EngineEvent`；
//! - 组合根（`plugins::player::PlayerSession`）把两者接上。
//!
//! 首帧判定沿用 S2-D 的客观口径：读窗口真实像素，非黑才算首帧，不信 `file-loaded`。
pub use super::first_frame::FIRST_FRAME_TIMEOUT_MS;
use super::first_frame::{FirstFrameGate, FramePoll};
use super::{EngineConfig, EngineError, MpvEvent, NativeParent, S2dEngine};
use crate::seam::{
    EngineCmd, EngineEvent, EngineSnapshot, FrameView, PlayEngine, PlayEngineHandle, PlayError,
    Viewport,
};
use crate::shell::hole::PhysicalRect;
use crate::shell::pixels::PixelStats;
use std::path::Path;
use std::time::Instant;

pub fn rect_of(v: Viewport) -> PhysicalRect {
    PhysicalRect {
        x: v.x,
        y: v.y,
        w: v.w.max(1) as i32,
        h: v.h.max(1) as i32,
    }
}

/// 真窗口播放引擎（mpv 单实例，切台复用实例不重建 vo）。
pub struct S2dPlayEngine {
    engine: S2dEngine,
    loaded_url: Option<String>,
    frame_gate: FirstFrameGate,
    load_epoch: u64,
    shot_path: Option<String>,
}

impl S2dPlayEngine {
    pub fn open(viewport: Viewport, cfg: EngineConfig) -> Result<Self, EngineError> {
        Self::with_engine(S2dEngine::open(rect_of(viewport), cfg)?)
    }

    /// 附着模式：引擎起在宿主提供的容器窗口里（GtkSocket / Qt widget）。
    /// 首帧门禁、epoch 隔离、切台复用实例等行为与 `open` 完全一致。
    pub fn open_attached(
        parent: NativeParent,
        viewport: Viewport,
        cfg: EngineConfig,
    ) -> Result<Self, EngineError> {
        Self::with_engine(S2dEngine::open_attached(parent, rect_of(viewport), cfg)?)
    }

    /// 内嵌模式：视频面是宿主窗口内指定偏移的子窗口（页面里的视频区）。
    pub fn open_child(
        parent: NativeParent,
        viewport: Viewport,
        cfg: EngineConfig,
    ) -> Result<Self, EngineError> {
        Self::with_engine(S2dEngine::open_child(parent, rect_of(viewport), cfg)?)
    }

    fn with_engine(engine: S2dEngine) -> Result<Self, EngineError> {
        Ok(Self {
            engine,
            loaded_url: None,
            frame_gate: FirstFrameGate::default(),
            load_epoch: 0,
            shot_path: std::env::var("FLUXHUB_S2D_SHOT")
                .ok()
                .filter(|s| !s.is_empty()),
        })
    }

    pub fn window_id(&self) -> u64 {
        self.engine.window().wid()
    }

    pub fn depth(&self) -> u8 {
        self.engine.window().depth()
    }

    pub fn misalignment_px(&self) -> f64 {
        self.engine.window().misalignment().unwrap_or(f64::MAX)
    }

    /// 调试用：把窗内真实像素写成 PPM（`FLUXHUB_S2D_SHOT` 指定路径）。
    fn dump_shot(&self) {
        let Some(path) = &self.shot_path else { return };
        let Ok((w, h, data)) = self.engine.capture() else {
            return;
        };
        let (wu, hu) = (w as usize, h as usize);
        if wu == 0 || hu == 0 {
            return;
        }
        let stride = data.len() / hu;
        let bpp = (stride / wu).max(1);
        let mut rgb = Vec::with_capacity(wu * hu * 3);
        for y in 0..hu {
            for x in 0..wu {
                let i = y * stride + x * bpp;
                if i + 2 >= data.len() {
                    return;
                }
                rgb.push(data[i + 2]);
                rgb.push(data[i + 1]);
                rgb.push(data[i]);
            }
        }
        use std::io::Write;
        if let Ok(mut f) = std::fs::File::create(path) {
            let _ = write!(f, "P6\n{w} {h}\n255\n");
            let _ = f.write_all(&rgb);
        }
    }
}

impl PlayEngine for S2dPlayEngine {
    fn apply(&mut self, cmd: &EngineCmd) -> Result<(), PlayError> {
        let r = match cmd {
            EngineCmd::Load { url, start_ms } => {
                // 先清黑：窗里残留的上一帧会让「非黑 = 首帧」误判成 2ms 出画。
                self.engine.clear_frame()?;
                self.engine.loadfile_now(url)?;
                if *start_ms > 0 {
                    self.engine.seek_abs(*start_ms)?;
                }
                self.loaded_url = Some(url.clone());
                // 每次 Load 都推进 epoch：旧文件迟到的就绪事件/像素样本不能算新首帧。
                self.load_epoch = self.load_epoch.wrapping_add(1).max(1);
                self.frame_gate.begin(self.load_epoch, Instant::now());
                Ok(())
            }
            EngineCmd::Pause(b) => self.engine.set_paused(*b),
            EngineCmd::TogglePause => {
                let p = self.engine.paused();
                self.engine.set_paused(!p)
            }
            EngineCmd::SeekAbs(ms) => self.engine.seek_abs(*ms),
            EngineCmd::SeekRel(ms) => self.engine.seek_rel(*ms),
            EngineCmd::Volume(v) => self.engine.set_volume(*v),
            EngineCmd::Mute(m) => self.engine.set_muted(*m),
            EngineCmd::Speed(s) => self.engine.set_speed(*s),
            EngineCmd::Resize { x, y, w, h } => {
                // 宿主定位模式忽略 x/y（窗口层自己会归零），内嵌模式按给的偏移摆。
                self.engine
                    .resize(crate::shell::hole::PhysicalRect {
                        x: *x,
                        y: *y,
                        w: *w,
                        h: *h,
                    })
                    .map(|_| ())
            }
            EngineCmd::SelectTrack { kind, id } => self.engine.select_track(kind, *id),
            EngineCmd::Stop => {
                self.loaded_url = None;
                self.frame_gate.abort();
                self.engine.stop()
            }
            EngineCmd::Shutdown => {
                self.frame_gate.abort();
                Ok(())
            }
        };
        r.map_err(PlayError::from)
    }

    fn pump(&mut self, timeout_secs: f64) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        let trace = std::env::var("FLUXHUB_S2D_TRACE").as_deref() == Ok("1");
        let mut first = true;
        loop {
            let t = if first { timeout_secs } else { 0.0 };
            first = false;
            match self.engine.next_event(t) {
                MpvEvent::None => break,
                MpvEvent::Shutdown => break,
                MpvEvent::FileLoaded => {
                    if trace {
                        crate::elog!("[mpv] FileLoaded url={:?}", self.loaded_url);
                    }
                    self.frame_gate.mark_ready(self.load_epoch);
                    out.push(EngineEvent::Loaded {
                        url: self.loaded_url.clone().unwrap_or_default(),
                        duration_ms: self.engine.duration_ms(),
                    });
                }
                MpvEvent::PlaybackRestart => {
                    if trace {
                        crate::elog!("[mpv] PlaybackRestart");
                    }
                    self.frame_gate.mark_ready(self.load_epoch);
                }
                MpvEvent::VideoReconfig => {
                    if trace {
                        crate::elog!("[mpv] VideoReconfig fmt={:?}", self.engine.video_format());
                    }
                    out.push(EngineEvent::VideoReconfig {
                        format: self.engine.video_format(),
                    });
                }
                MpvEvent::EndFile { reason } => {
                    // mpv 的 end-file reason：0=EOF, 2=STOP, 3=QUIT, 4=ERROR, 5=REDIRECT。
                    // 切台走 loadfile，mpv 会**先结束旧文件**并报 STOP —— 那不是「播完了」，
                    // 更不是错误。若在这里清掉 pending，新文件的 FileLoaded 就没人接，
                    // 首帧会一直等到超时（实测：切台 6s 等不到首帧）。
                    if trace {
                        crate::elog!("[mpv] EndFile reason={reason}");
                    }
                    match reason {
                        0 => {
                            // EOF 要归属判定：新文件还没就绪时收到的 EOF，一定是**旧文件**的
                            // （loadfile 会先让旧文件结束）。这时清掉 pending，新文件的首帧
                            // 就没人接了——实测表现为切台 6s 等不到首帧。
                            if self.frame_gate.is_waiting() && !self.frame_gate.is_ready() {
                                if trace {
                                    crate::elog!("[mpv] EndFile(0) 属于旧文件，保留 pending");
                                }
                            } else {
                                self.frame_gate.abort();
                                out.push(EngineEvent::Eof);
                            }
                        }
                        4 => {
                            self.frame_gate.abort();
                            out.push(EngineEvent::Error(format!("end-file reason {reason}")));
                        }
                        _ => {
                            // STOP / QUIT / REDIRECT：主动切台或退出，不当作播放结束。
                        }
                    }
                }
                _ => {}
            }
        }

        // 首帧：新文件就绪后读真实像素，非黑才算（与 S2-D 门禁同一口径）。
        // 注意：未 ready 时不要回读像素——旧画面非黑，回读只会制造误判。
        if self.frame_gate.is_waiting() {
            let stats = if self.frame_gate.is_ready() {
                self.engine
                    .frame_stats()
                    .map(PixelStats::from)
                    .unwrap_or_default()
            } else {
                PixelStats::default()
            };
            let poll = self
                .frame_gate
                .observe(self.load_epoch, Instant::now(), stats);
            if trace {
                match &poll {
                    FramePoll::NotReady { elapsed_ms } => {
                        if *elapsed_ms < 1200 && elapsed_ms % 10 == 0 {
                            crate::elog!("[wait] t={elapsed_ms}ms 等待新文件就绪");
                        }
                    }
                    FramePoll::Black { elapsed_ms, stats } => {
                        if *elapsed_ms < 1200 && elapsed_ms % 10 == 0 {
                            crate::elog!(
                                "[wait] t={elapsed_ms}ms ready=true black={:?}",
                                stats.is_black()
                            );
                        }
                    }
                    _ => {}
                }
            }
            match poll {
                FramePoll::Accepted { elapsed_ms, stats } => {
                    out.push(EngineEvent::FirstFrame {
                        elapsed_ms,
                        stats: FrameView {
                            non_black_ratio: stats.non_black_ratio,
                            white_ratio: stats.white_ratio,
                            mean_luma: stats.mean_luma,
                        },
                        misalignment_px: self.misalignment_px(),
                    });
                    self.dump_shot();
                }
                FramePoll::TimedOut { waited_ms, .. } => {
                    out.push(EngineEvent::Error(format!(
                        "first frame timeout {waited_ms}ms"
                    )));
                }
                FramePoll::StaleEpoch { expected, got } => {
                    if trace {
                        crate::elog!("[wait] 丢弃旧 epoch 样本 expected={expected} got={got}");
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn snapshot(&self) -> EngineSnapshot {
        EngineSnapshot {
            position_ms: self.engine.position_ms(),
            duration_ms: self.engine.duration_ms(),
            paused: self.engine.paused(),
            volume: self.engine.volume(),
            muted: self.engine.muted(),
            speed: self.engine.speed(),
            video_format: self.engine.video_format(),
            hwdec: Some(self.engine.hwdec_current()).filter(|s| !s.is_empty()),
            vo: self.engine.vo_current(),
            ao: self.engine.ao_current(),
            audio_codec: self.engine.audio_codec(),
            dropped_frames: self.engine.dropped_frames(),
            eof: self.engine.eof_reached(),
            tracks: self.engine.tracks(),
        }
    }
}

impl From<EngineError> for PlayError {
    fn from(e: EngineError) -> Self {
        match e {
            EngineError::Io(m) => PlayError::Io(m),
            EngineError::X11(m) => PlayError::Engine(format!("X11: {m}")),
            other => PlayError::Engine(other.to_string()),
        }
    }
}

/// 产品播放用的引擎配置：**开音频**（S2-E）。
///
/// S2-D 首片为了只验视频链路把 `audio` 关着；产品路径必须开。
/// 无声卡环境 mpv 会自动降到 `null` ao，不影响出画，也不会假装有声音。
///
/// `FLUXHUB_S2D_VO` 是**排障用的 vo 覆盖**（默认仍是 `gpu,x11`）：
/// 真机上「视频落到 mpv 自建窗口、宿主窗口全黑」这类问题，第一步就要能把 vo
/// 固定成单个后端做对照，否则分不清是「vo 选错」还是「wid 嵌入坏了」。
pub fn player_engine_config() -> EngineConfig {
    let mut cfg = EngineConfig {
        audio: true,
        ..EngineConfig::default()
    };
    if let Ok(vo) = std::env::var("FLUXHUB_S2D_VO") {
        if !vo.trim().is_empty() {
            cfg.vo = vo;
        }
    }
    cfg
}

/// 组合根入口：在专属线程起真窗口引擎，返回插件可持有的句柄。
pub fn spawn_player_engine(
    viewport: Viewport,
    cfg: EngineConfig,
) -> Result<PlayEngineHandle, PlayError> {
    PlayEngineHandle::spawn(viewport, move || {
        S2dPlayEngine::open(viewport, cfg).map_err(PlayError::from)
    })
}

/// 组合根入口（附着模式）：引擎起在宿主容器窗口里，供 GTK/Qt 壳共用。
///
/// `parent` 必须是已 realize 并 map 的原生窗口（GtkSocket 的视频 XID / Qt 的 winId）。
/// 线程模型与 `spawn_player_engine` 一致：窗口与 mpv 都在引擎专属线程里创建，
/// 宿主只持有 XID 与句柄，跨线程不传 GTK/Qt 对象。
pub fn spawn_player_engine_on_surface(
    parent: NativeParent,
    viewport: Viewport,
    cfg: EngineConfig,
) -> Result<PlayEngineHandle, PlayError> {
    PlayEngineHandle::spawn(viewport, move || {
        S2dPlayEngine::open_attached(parent, viewport, cfg).map_err(PlayError::from)
    })
}

/// 组合根入口（内嵌模式）：视频面是宿主窗口内的子窗口，位置由 `viewport` 决定。
///
/// 与 `spawn_player_engine_on_surface` 的差别只在窗口位置归属——内嵌到主窗口
/// 的「视频区」时，宿主并不为视频单独提供一个容器控件，而是整块窗口 + 页面里的
/// 一块矩形，所以位置必须由调用方按页面布局给出（并随窗口 resize 更新）。
pub fn spawn_player_engine_in_window(
    parent: NativeParent,
    viewport: Viewport,
    cfg: EngineConfig,
) -> Result<PlayEngineHandle, PlayError> {
    PlayEngineHandle::spawn(viewport, move || {
        S2dPlayEngine::open_child(parent, viewport, cfg).map_err(PlayError::from)
    })
}

/// 媒体是否存在（插件侧命令前的廉价前置校验，避免把网络地址当本地文件）。
pub fn local_media_exists(url: &str) -> bool {
    Path::new(url).exists()
}
