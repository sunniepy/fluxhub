//! play_engine 缝（§5 / §8.2 #1）：播放引擎契约 + 引擎宿主句柄。
//!
//! 分两层，目的是让「插件驱动播放」不破坏 D0：
//!
//! - [`PlayEngine`] 是**契约**：插件只知道「能加载/暂停/跳转/调音量/取快照」，
//!   不知道底下是 libmpv、X11 还是别的实现。插件 crate 内不得出现 `crate::shell`。
//! - [`PlayEngineHandle`] 是**宿主**：把引擎实例搬到专属线程。mpv 句柄有线程亲和性
//!   （`mpv_wait_event` 必须单线程消费），所以引擎在哪个线程创建就只在哪个线程用，
//!   绝不跨线程移动。插件拿到的是通道句柄（`Send`），因此 `CoreMpv` 仍是 `Send`，
//!   而 `S2dEngine` 里那个 `!Send` 的 mpv 指针一次都没有离开过工作线程。
//!
//! 命令是异步下发（通道），插件不阻塞在解码上；实况靠快照回传（100ms 节流）。
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 洞窗口的物理矩形（逻辑层结算结果，注入给引擎；插件只透传不懂几何）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Viewport {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// 窗内像素统计（首帧/白闪的客观依据，由引擎读真实像素得出）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameView {
    pub non_black_ratio: f64,
    pub white_ratio: f64,
    pub mean_luma: f64,
}

/// 一条可选轨道（音频/字幕）。控制条的下拉列表直接用它。
///
/// 为什么不只上报「当前选中」：`aid`/`sid` 只说选中了谁，不说还有谁可选；
/// 而 UI 需要「全集 + 谁被选中」，所以按条带上 `selected`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackView {
    /// `audio` / `sub`（mpv `track-list/N/type`，只保留这两类）。
    pub kind: String,
    /// mpv 的 track id，切轨时原样回传。
    pub id: i64,
    pub lang: String,
    pub title: String,
    pub selected: bool,
}

impl TrackView {
    /// 下拉框显示名：标题 > 语言 > id，三者都没有时至少还能选。
    pub fn label(&self) -> String {
        if !self.title.is_empty() {
            if !self.lang.is_empty() {
                return format!("{} ({})", self.title, self.lang);
            }
            return self.title.clone();
        }
        if !self.lang.is_empty() {
            return self.lang.clone();
        }
        format!("{} #{}", self.kind, self.id)
    }
}

/// 引擎实况快照：插件用它同步 `PlayState`，不猜、不自报。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EngineSnapshot {
    pub position_ms: i64,
    pub duration_ms: i64,
    pub paused: bool,
    pub volume: i32,
    pub muted: bool,
    pub speed: f32,
    pub video_format: Option<String>,
    pub hwdec: Option<String>,
    pub vo: Option<String>,
    /// 音频输出后端（`ao-current`）。无可用声卡时 mpv 退 `null`，必须如实上报。
    pub ao: Option<String>,
    /// 音频编码名（`audio-codec-name`）。
    pub audio_codec: Option<String>,
    pub dropped_frames: i64,
    pub eof: bool,
    /// 可选音轨/字幕轨全集（控制条据此渲染下拉）。空 = 没有可选轨道。
    pub tracks: Vec<TrackView>,
}

/// 引擎上抛的事件（插件转成总线事件，UI 只订阅总线）。
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    Loaded {
        url: String,
        duration_ms: i64,
    },
    /// 首帧：`elapsed_ms` 从 load 起算，`stats` 来自窗口真实像素。
    FirstFrame {
        elapsed_ms: u64,
        stats: FrameView,
        misalignment_px: f64,
    },
    VideoReconfig {
        format: Option<String>,
    },
    Eof,
    Error(String),
}

/// 下发给引擎的命令（唯一入口：插件只能通过这些命令驱动播放）。
#[derive(Debug, Clone, PartialEq)]
pub enum EngineCmd {
    Load {
        url: String,
        start_ms: i64,
    },
    Pause(bool),
    TogglePause,
    SeekAbs(i64),
    SeekRel(i64),
    Volume(i32),
    Mute(bool),
    Speed(f32),
    /// 视频面几何变化。`x/y` 只在「位置由本端决定」的模式下生效
    /// （root 子窗口 / 内嵌到主窗口视频区）；GtkSocket/Qt 整块容器那种
    /// 宿主定位模式会忽略 `x/y`，只改宽高。
    Resize {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    },
    /// 切轨：`kind` = `audio` / `sub`，`id` ≤ 0 表示关闭该类轨道。
    SelectTrack {
        kind: String,
        id: i64,
    },
    Stop,
    Shutdown,
}

impl EngineCmd {
    pub fn kind(&self) -> &'static str {
        match self {
            EngineCmd::Load { .. } => "load",
            EngineCmd::Pause(_) => "pause",
            EngineCmd::TogglePause => "toggle_pause",
            EngineCmd::SeekAbs(_) => "seek_abs",
            EngineCmd::SeekRel(_) => "seek_rel",
            EngineCmd::Volume(_) => "volume",
            EngineCmd::Mute(_) => "mute",
            EngineCmd::Speed(_) => "speed",
            EngineCmd::Resize { .. } => "resize",
            EngineCmd::SelectTrack { .. } => "select_track",
            EngineCmd::Stop => "stop",
            EngineCmd::Shutdown => "shutdown",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PlayError {
    #[error("E_PLAY_UNSUPPORTED: {0}")]
    Unsupported(String),
    #[error("E_PLAY_IO: {0}")]
    Io(String),
    #[error("E_PLAY_ENGINE: {0}")]
    Engine(String),
    #[error("E_PLAY_CLOSED")]
    Closed,
}

/// 播放引擎契约。实现方（壳体适配器）负责把命令落到具体后端。
pub trait PlayEngine {
    /// 执行一条命令；失败即返回，不静默吞掉。
    fn apply(&mut self, cmd: &EngineCmd) -> Result<(), PlayError>;
    /// 推进后端事件循环并回收事件（`timeout_secs`=0 为非阻塞轮询）。
    fn pump(&mut self, timeout_secs: f64) -> Vec<EngineEvent>;
    /// 当前实况。
    fn snapshot(&self) -> EngineSnapshot;
}

enum EngineMessage {
    Event(EngineEvent),
    Snapshot(EngineSnapshot),
    Fatal(String),
}

/// 一次 `poll` 的产物：事件 + 最新快照 + 致命错误。
#[derive(Debug, Clone, Default)]
pub struct EngineBatch {
    pub events: Vec<EngineEvent>,
    pub snapshot: Option<EngineSnapshot>,
    pub fatal: Option<String>,
}

impl EngineBatch {
    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.snapshot.is_none() && self.fatal.is_none()
    }
}

/// 引擎宿主：引擎实例只活在自己线程里，外部只拿通道。
pub struct PlayEngineHandle {
    tx: Sender<EngineCmd>,
    rx: Receiver<EngineMessage>,
    thread: Option<JoinHandle<()>>,
    sent: u64,
    viewport: Viewport,
    closed: bool,
}

impl PlayEngineHandle {
    /// 起引擎线程。工厂在**线程内**执行（窗口与 mpv 都在那里创建），
    /// 因此引擎类型无需 `Send`，mpv 句柄也不会跨线程。
    pub fn spawn<E, F>(viewport: Viewport, factory: F) -> Result<Self, PlayError>
    where
        E: PlayEngine + 'static,
        F: FnOnce() -> Result<E, PlayError> + Send + 'static,
    {
        let (cmd_tx, cmd_rx) = channel::<EngineCmd>();
        let (msg_tx, msg_rx) = channel::<EngineMessage>();
        let (ready_tx, ready_rx) = channel::<Result<(), String>>();

        let thread = std::thread::Builder::new()
            .name("fluxhub-play-engine".into())
            .spawn(move || {
                let mut engine = match factory() {
                    Ok(e) => {
                        let _ = ready_tx.send(Ok(()));
                        e
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                let mut last_snap = Instant::now() - Duration::from_secs(1);
                loop {
                    let mut stop = false;
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        if matches!(cmd, EngineCmd::Shutdown) {
                            stop = true;
                            break;
                        }
                        if let Err(e) = engine.apply(&cmd) {
                            let _ = msg_tx.send(EngineMessage::Fatal(e.to_string()));
                        }
                    }
                    if stop {
                        break;
                    }
                    for ev in engine.pump(0.01) {
                        // 关键事件后立刻补一张快照，插件不必多等一个节流周期。
                        if matches!(
                            ev,
                            EngineEvent::Loaded { .. }
                                | EngineEvent::FirstFrame { .. }
                                | EngineEvent::Eof
                        ) {
                            last_snap = Instant::now() - Duration::from_millis(500);
                        }
                        let _ = msg_tx.send(EngineMessage::Event(ev));
                    }
                    if last_snap.elapsed() >= Duration::from_millis(100) {
                        let _ = msg_tx.send(EngineMessage::Snapshot(engine.snapshot()));
                        last_snap = Instant::now();
                    }
                }
            })
            .map_err(|e| PlayError::Engine(format!("spawn engine thread: {e}")))?;

        match ready_rx.recv_timeout(Duration::from_secs(15)) {
            Ok(Ok(())) => Ok(Self {
                tx: cmd_tx,
                rx: msg_rx,
                thread: Some(thread),
                sent: 0,
                viewport,
                closed: false,
            }),
            Ok(Err(e)) => Err(PlayError::Engine(e)),
            Err(_) => Err(PlayError::Engine(
                "engine thread did not become ready".into(),
            )),
        }
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// 已下发命令条数（门禁可证「播放确实是插件驱动的」）。
    pub fn sent(&self) -> u64 {
        self.sent
    }

    pub fn send(&mut self, cmd: EngineCmd) -> Result<(), PlayError> {
        if self.closed {
            return Err(PlayError::Closed);
        }
        self.tx.send(cmd).map_err(|_| {
            self.closed = true;
            PlayError::Closed
        })?;
        self.sent += 1;
        Ok(())
    }

    /// 阻塞至多 `timeout` 收一条，再非阻塞取尽（门禁等待首帧用）。
    pub fn poll(&mut self, timeout: Duration) -> EngineBatch {
        let mut batch = EngineBatch::default();
        if timeout > Duration::ZERO {
            if let Ok(m) = self.rx.recv_timeout(timeout) {
                absorb(&mut batch, m);
            }
        }
        while let Ok(m) = self.rx.try_recv() {
            absorb(&mut batch, m);
        }
        batch
    }

    /// 轮询直到 `pred` 成立或超时；返回期间累积的批次。
    pub fn poll_until<F>(&mut self, timeout: Duration, mut pred: F) -> EngineBatch
    where
        F: FnMut(&EngineBatch) -> bool,
    {
        let deadline = Instant::now() + timeout;
        let mut acc = EngineBatch::default();
        loop {
            let remain = deadline.saturating_duration_since(Instant::now());
            let b = self.poll(remain.min(Duration::from_millis(50)));
            acc.events.extend(b.events);
            if b.snapshot.is_some() {
                acc.snapshot = b.snapshot;
            }
            if b.fatal.is_some() {
                acc.fatal = b.fatal;
            }
            if pred(&acc) || Instant::now() >= deadline {
                return acc;
            }
        }
    }
}

fn absorb(batch: &mut EngineBatch, m: EngineMessage) {
    match m {
        EngineMessage::Event(e) => batch.events.push(e),
        EngineMessage::Snapshot(s) => batch.snapshot = Some(s),
        EngineMessage::Fatal(e) => {
            batch.fatal = Some(e.clone());
            batch.events.push(EngineEvent::Error(e));
        }
    }
}

impl Drop for PlayEngineHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(EngineCmd::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
