//! 通用语音播报调度器与单线程 Action Executor（P0-A / P0-B）。
//!
//! 设计依据：`docs/FluxHub-通用语音播报-技术详设-v1.0.docx` §3.2 / §4.1 / §4.3 / §5.3 / §7。
//!
//! 职责边界：
//! - 请求校验、策略门禁（语音会话门禁 / 去重 / 限流 / 优先级 / 内容会话等待）、通知队列、结构化日志；
//! - 把 `Duck` / `Speak` / `Stop` / `Restore` / `Clear` 写入单条串行队列，逐条确认后推进；
//! - 不直接拉起系统语音子进程（委托 [`crate::tts::speak_raw`]），不直接写播放器音量
//!   （Duck/Restore 委托 [`crate::volume_controller`] 唯一租约）。
//!
//! 关键约束：
//! - D09 首期不抢占用户主动内容：当前发声未结束时所有通知等待，最长 3 秒，超时丢弃并记 `waitMs`。
//! - D11 连续失败 3 次熔断 30 秒由 `tts.rs` 判定；本模块只消费 `available` 与 `circuitUntilMs`。
//! - `host_command` 异步不保证顺序，因此执行器把「提交动作」与「确认动作完成」分开，
//!   每条动作二次校验 `requestId / sessionId / epoch / volumeVersion`，过期一律丢弃并记 `staleAction`。

use crate::{tts, tts_queue};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

/// 同 eventKey 去重窗口。
pub const DEDUP_WINDOW_MS: u64 = 3_000;
/// 普通通知每分钟上限；超出只保留最新一条。
pub const RATE_LIMIT_WINDOW_MS: u64 = 60_000;
pub const RATE_LIMIT_MAX: usize = 3;
/// 通知队列容量（不含正在发声的请求）。
pub const NOTIFY_QUEUE_CAP: usize = 2;
/// 等待内容会话当前句结束的最长时间（D09）。
pub const CONTENT_WAIT_MAX_MS: u64 = 3_000;
/// 语音会话排空 / 冷却默认值（P0-B）：前端上报语音结束后先排空 300ms、再冷却 150ms，
/// 期间禁止任何 TTS 启动（防止麦克风/系统声音串入与快速连按补播）。
pub const CAPTURE_DRAIN_MS: u64 = 300;
pub const COOLDOWN_MS: u64 = 150;
/// `captureDrainMs` 入参钳制范围（设置项 `voice.announcements.captureDrainMs` 校准 200–500ms）。
pub const VOICE_DRAIN_MIN_MS: u64 = 50;
pub const VOICE_DRAIN_MAX_MS: u64 = 2_000;
/// 执行器轮询间隔。
const POLL: Duration = Duration::from_millis(50);
const RECENT_ERRORS_CAP: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    P0 = 0,
    P1 = 1,
    P2 = 2,
}

impl Priority {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "P0" | "0" | "CRITICAL" => Priority::P0,
            "P1" | "1" | "HIGH" => Priority::P1,
            _ => Priority::P2,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::P0 => "P0",
            Priority::P1 => "P1",
            Priority::P2 => "P2",
        }
    }
}

/// 播报预设（设置页 `voice.announcements.preset`）：只收缩 P1/P2，P0 严重提醒始终放行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Severe,
    Important,
    All,
}

impl Preset {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "severe" => Preset::Severe,
            "all" => Preset::All,
            _ => Preset::Important,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Preset::Severe => "severe",
            Preset::Important => "important",
            Preset::All => "all",
        }
    }
    pub fn allows(self, priority: Priority) -> bool {
        match self {
            Preset::Severe => priority == Priority::P0,
            Preset::Important => priority <= Priority::P1,
            Preset::All => true,
        }
    }
}

/// 场景开关（任务 / 播放 / 直播 / 系统）；缺省全部开启，仅显式 false 关闭。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneSwitches {
    pub task: bool,
    pub playback: bool,
    pub live: bool,
    pub system: bool,
}

impl Default for SceneSwitches {
    fn default() -> Self {
        Self { task: true, playback: true, live: true, system: true }
    }
}

impl SceneSwitches {
    pub fn allows(&self, scene: &str) -> bool {
        match normalize_scene(scene) {
            "task" => self.task,
            "playback" => self.playback,
            "live" => self.live,
            _ => self.system,
        }
    }
}

/// 场景归一化：未知或空场景按 `system` 处理（`test` 为设置页试听的旁路场景）。
pub fn normalize_scene(scene: &str) -> &'static str {
    match scene.trim().to_ascii_lowercase().as_str() {
        "task" => "task",
        "playback" | "player" | "play" => "playback",
        "live" => "live",
        "test" => "test",
        _ => "system",
    }
}

/// `HH:MM` → 当日分钟数；非法值返回 None（调用方回默认）。
pub fn parse_clock(raw: &str) -> Option<u16> {
    let (h, m) = raw.trim().split_once(':')?;
    let h: u16 = h.parse().ok()?;
    let m: u16 = m.parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

fn clock_label(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// 夜间免打扰时段（本地墙上时间，分钟）。跨零点窗口（start > end）合法；
/// `start == end` 视为未启用，避免误设成全天静音。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuietHours {
    pub enabled: bool,
    pub start_min: u16,
    pub end_min: u16,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self { enabled: false, start_min: 22 * 60, end_min: 7 * 60 }
    }
}

impl QuietHours {
    pub fn active_at(&self, minutes: u16) -> bool {
        if !self.enabled || self.start_min == self.end_min {
            return false;
        }
        if self.start_min < self.end_min {
            minutes >= self.start_min && minutes < self.end_min
        } else {
            minutes >= self.start_min || minutes < self.end_min
        }
    }
}

/// 自动播报策略配置（P1 第一步：总开关 / 预设 / 场景 / 免打扰），由设置页同步到宿主。
#[derive(Debug, Clone, PartialEq)]
pub struct PolicyConfig {
    pub enabled: bool,
    pub preset: Preset,
    pub scenes: SceneSwitches,
    pub quiet_hours: QuietHours,
    /// 播放中播报是否压低播放器音量（默认开）。
    pub duck_playback: bool,
    /// 压低时保留的原振幅百分比（默认 25 = 约 −12 dB，按 mpv 实测曲线反算档位）。
    pub duck_pct: i32,
    /// 系统语音音色名（`default` 走系统默认；其余为 SAPI 已装音色）。
    pub voice: String,
    /// 播报语速（0.5–2.0，1.0 为原速；映射到 SAPI Rate）。
    pub rate: f32,
    /// 系统语音实例音量（0–100，与播放器压低比例独立）。
    pub volume: i32,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: Preset::Important,
            scenes: SceneSwitches::default(),
            quiet_hours: QuietHours::default(),
            duck_playback: true,
            duck_pct: tts_queue::DUCK_PCT,
            voice: "default".into(),
            rate: 1.0,
            volume: tts::DEFAULT_VOLUME,
        }
    }
}

impl PolicyConfig {
    /// 从设置页 `voice.announcements` 对象解析；坏字段回默认，不整份作废（与前端校验同口径）。
    pub fn from_announcements(a: &Value) -> Self {
        let d = Self::default();
        let scenes = a.get("scenes");
        let q = a.get("quietHours");
        let clock = |key: &str, fallback: u16| -> u16 {
            q.and_then(|q| q.get(key))
                .and_then(Value::as_str)
                .and_then(parse_clock)
                .unwrap_or(fallback)
        };
        let flag = |obj: Option<&Value>, key: &str| -> bool {
            obj.and_then(|o| o.get(key))
                .and_then(Value::as_bool)
                .unwrap_or(true)
        };
        Self {
            enabled: a.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            preset: Preset::parse(a.get("preset").and_then(Value::as_str).unwrap_or("")),
            scenes: SceneSwitches {
                task: flag(scenes, "task"),
                playback: flag(scenes, "playback"),
                live: flag(scenes, "live"),
                system: flag(scenes, "system"),
            },
            quiet_hours: QuietHours {
                enabled: q.and_then(|q| q.get("enabled"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                start_min: clock("start", d.quiet_hours.start_min),
                end_min: clock("end", d.quiet_hours.end_min),
            },
            duck_playback: a
                .get("duckPlayback")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            duck_pct: a
                .get("duckPercent")
                .and_then(Value::as_i64)
                .map(|v| (v as i32).clamp(10, 80))
                .unwrap_or(d.duck_pct),
            voice: a
                .get("voice")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| v.chars().take(120).collect::<String>())
                .unwrap_or_else(|| d.voice.clone()),
            rate: a
                .get("rate")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .map(|v| (v as f32).clamp(0.5, 2.0))
                .unwrap_or(d.rate),
            volume: a
                .get("volume")
                .and_then(Value::as_i64)
                .map(|v| tts::clamp_volume(v as i32))
                .unwrap_or(d.volume),
        }
    }

    /// 单测用全放行配置（总开关开、预设全部、场景全开、无免打扰）。
    #[cfg(test)]
    pub fn permissive() -> Self {
        Self {
            enabled: true,
            preset: Preset::All,
            scenes: SceneSwitches::default(),
            quiet_hours: QuietHours::default(),
            duck_playback: true,
            duck_pct: tts_queue::DUCK_PCT,
            voice: "default".into(),
            rate: 1.0,
            volume: tts::DEFAULT_VOLUME,
        }
    }

    pub fn to_json(&self, minutes: u16) -> Value {
        json!({
            "enabled": self.enabled,
            "preset": self.preset.as_str(),
            "scenes": {
                "task": self.scenes.task,
                "playback": self.scenes.playback,
                "live": self.scenes.live,
                "system": self.scenes.system,
            },
            "quietHours": {
                "enabled": self.quiet_hours.enabled,
                "start": clock_label(self.quiet_hours.start_min),
                "end": clock_label(self.quiet_hours.end_min),
                "active": self.quiet_hours.active_at(minutes),
            },
            "duckPlayback": self.duck_playback,
            "duckPercent": self.duck_pct,
            "duckAttenDb": (tts_queue::duck_attenuation_db(self.duck_pct) * 100.0).round() / 100.0,
            "voice": self.voice,
            "rate": self.rate,
            "volume": self.volume,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PolicyGate {
    block: Option<&'static str>,
    visual_required: bool,
}

/// 策略门禁（纯函数）：
/// - `scene=test`（设置页试听）是用户显式动作，不受自动播报策略限制；
/// - 总开关关闭：所有自动播报被拦（`announcements_disabled`）；
/// - P1/P2 依次过 预设 → 场景开关 → 免打扰时段；
/// - P0 严重提醒不被预设/场景过滤；声音之外**始终**保留 OSD 视觉提示（白天与免打扰一致，
///   TTS 不可用被丢弃时也不丢视觉；§5.2.3 / §5.3「严重故障不能只依赖声音」）。
fn policy_gate(config: &PolicyConfig, req: &AnnouncementRequest, minutes: u16) -> PolicyGate {
    if req.scene.eq_ignore_ascii_case("test") {
        return PolicyGate { block: None, visual_required: false };
    }
    if !config.enabled {
        return PolicyGate { block: Some("announcements_disabled"), visual_required: false };
    }
    if req.priority != Priority::P0 {
        if !config.preset.allows(req.priority) {
            return PolicyGate { block: Some("preset_filtered"), visual_required: false };
        }
        if !config.scenes.allows(&req.scene) {
            return PolicyGate { block: Some("scene_disabled"), visual_required: false };
        }
        if config.quiet_hours.active_at(minutes) {
            return PolicyGate { block: Some("quiet_hours"), visual_required: false };
        }
        return PolicyGate { block: None, visual_required: false };
    }
    // 严重故障 P0：不依赖策略过滤，且任何时段都要求视觉提示（白天发声 + OSD、夜间仅视觉兜底）。
    PolicyGate { block: None, visual_required: true }
}

/// 本地墙上时间（当日 0 点起的分钟数）；免打扰按本地时间判定，不引入时区依赖。
pub fn local_minutes_of_day() -> u16 {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        extern "system" {
            fn GetLocalTime(st: *mut SystemTime);
        }
        let mut st = SystemTime::default();
        unsafe { GetLocalTime(&mut st) };
        st.hour.saturating_mul(60).saturating_add(st.minute)
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        ((secs % 86_400) / 60) as u16
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Speak,
    Queue,
    Replace,
    #[allow(dead_code)]
    Merge,
    Drop,
    Defer,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Speak => "speak",
            Decision::Queue => "queue",
            Decision::Replace => "replace",
            Decision::Merge => "merge",
            Decision::Drop => "drop",
            Decision::Defer => "defer",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnnouncementRequest {
    pub request_id: String,
    pub session_id: String,
    pub source: String,
    pub event_key: String,
    pub priority: Priority,
    pub text: String,
    pub scene: String,
    pub ttl_ms: Option<u64>,
    pub dedup_key: String,
    pub epoch: u64,
    pub volume_version: u64,
    pub sentence_index: u64,
    pub created_ms: u64,
}

impl AnnouncementRequest {
    pub fn from_args(args: &Value, now: u64, epoch: u64, volume_version: u64) -> Self {
        let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let request_id = s("requestId");
        let request_id = if request_id.is_empty() {
            format!("ann-{now}-{}", REQ_SEQ.fetch_add(1, Ordering::Relaxed))
        } else {
            request_id
        };
        let event_key = s("eventKey");
        let dedup_key = s("dedupKey");
        let dedup_key = if dedup_key.is_empty() {
            event_key.clone()
        } else {
            dedup_key
        };
        let priority = Priority::parse(&s("priority"));
        Self {
            request_id,
            session_id: s("sessionId"),
            source: if s("source").is_empty() { "unknown".into() } else { s("source") },
            event_key,
            priority,
            text: s("text"),
            scene: s("scene"),
            ttl_ms: args.get("ttlMs").and_then(Value::as_u64),
            dedup_key,
            epoch: args.get("epoch").and_then(Value::as_u64).unwrap_or(epoch),
            volume_version: args
                .get("volumeVersion")
                .and_then(Value::as_u64)
                .unwrap_or(volume_version),
            sentence_index: args.get("sentenceIndex").and_then(Value::as_u64).unwrap_or(0),
            created_ms: now,
        }
    }
}

static REQ_SEQ: AtomicU64 = AtomicU64::new(1);
static ACTION_SEQ: AtomicU64 = AtomicU64::new(1);

/// 单线程 Action Executor 的动作类型；每条携带代次与版本令牌供执行前二次校验。
/// P0-A 已建立 Duck/Restore 动作链与 owner/target 字段，实际音量写入在 P0-B 接入。
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum Action {
    Duck {
        owner: String,
        volume_version: u64,
        target: i32,
        req: AnnouncementRequest,
    },
    Speak {
        req: AnnouncementRequest,
        rate: f32,
        voice: String,
        volume: i32,
        timeout_ms: u64,
        run_id: u64,
    },
    Stop {
        reason: String,
        request_id: String,
        epoch: u64,
    },
    Restore {
        owner: String,
        volume_version: u64,
        to: i32,
        req: AnnouncementRequest,
    },
    Clear {
        scope: String,
        epoch: u64,
    },
}

impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Action::Duck { .. } => "Duck",
            Action::Speak { .. } => "Speak",
            Action::Stop { .. } => "Stop",
            Action::Restore { .. } => "Restore",
            Action::Clear { .. } => "Clear",
        }
    }
    fn request(&self) -> Option<&AnnouncementRequest> {
        match self {
            Action::Duck { req, .. } | Action::Speak { req, .. } | Action::Restore { req, .. } => {
                Some(req)
            }
            _ => None,
        }
    }
}

/// 策略环境抽象：生产走 `tts::status`，单测用可控假环境，无需拉起 PowerShell。
pub trait PolicyEnv {
    fn now(&self) -> u64;
    fn speaking(&self) -> bool;
    fn available(&self) -> bool;
}

pub struct HostEnv;

impl PolicyEnv for HostEnv {
    fn now(&self) -> u64 {
        crate::util::now_ms()
    }
    fn speaking(&self) -> bool {
        tts::status(&json!({}))
            .ok()
            .and_then(|v| v["speaking"].as_bool())
            .unwrap_or(false)
    }
    fn available(&self) -> bool {
        tts::status(&json!({}))
            .ok()
            .and_then(|v| v["available"].as_bool())
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone)]
pub struct PolicyResult {
    pub decision: Decision,
    pub reason: String,
    pub wait_ms: u64,
    pub queue_len: usize,
    pub actions: Vec<Action>,
    /// 免打扰时段放行的 P0 仍需视觉提示（§5.3）。
    pub visual_required: bool,
}

/// 纯策略状态机（无 IO）：去重、限流、优先级、队列容量与 D09 不抢占。
pub struct Scheduler {
    dedup: Vec<(String, u64)>,
    recent: Vec<u64>,
    queue: Vec<AnnouncementRequest>,
    current: Option<AnnouncementRequest>,
    state: &'static str,
    epoch: u64,
    volume_version: u64,
    voice_phase: &'static str,
    /// captureDrain / cooldown 的截止时间（毫秒，单调时钟）。
    voice_deadline_ms: u64,
    /// 语音轮次：前端每次开始/收尾 +1，迟到的旧轮上报按轮次丢弃。
    voice_round: u64,
    /// 语音侧纪元（信息位，供诊断与日志）。
    voice_epoch: u64,
    cancelled: HashSet<String>,
    /// duck 申请失败的 requestId：紧随其后的 Speak 必须跳过，避免绕开用户音量发声。
    duck_failed: HashSet<String>,
    /// 已拿到 hold 租约、待 SAPI ready 后 apply 的 requestId。
    duck_held: HashSet<String>,
    stale_actions: u64,
    recent_errors: VecDeque<String>,
    /// 自动播报策略：总开关 / 预设 / 场景 / 免打扰（由设置页同步）。
    config: PolicyConfig,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new(0, 0)
    }
}

impl Scheduler {
    pub fn new(epoch: u64, volume_version: u64) -> Self {
        Self {
            dedup: Vec::new(),
            recent: Vec::new(),
            queue: Vec::new(),
            current: None,
            state: "idle",
            epoch,
            volume_version,
            voice_phase: "idle",
            voice_deadline_ms: 0,
            voice_round: 0,
            voice_epoch: 0,
            cancelled: HashSet::new(),
            duck_failed: HashSet::new(),
            duck_held: HashSet::new(),
            stale_actions: 0,
            recent_errors: VecDeque::new(),
            config: PolicyConfig::default(),
        }
    }

    /// 更新策略配置，并剔除新配置下不再放行的排队通知（正在发声的当前条不打断）。
    /// 返回被剔除的条数。
    pub fn set_config(&mut self, config: PolicyConfig) -> usize {
        self.config = config;
        self.prune_disallowed(local_minutes_of_day())
    }

    fn prune_disallowed(&mut self, minutes: u16) -> usize {
        let before = self.queue.len();
        let config = self.config.clone();
        self.queue
            .retain(|r| policy_gate(&config, r, minutes).block.is_none());
        before - self.queue.len()
    }

    pub fn note_error(&mut self, msg: String) {
        self.recent_errors.push_back(msg);
        while self.recent_errors.len() > RECENT_ERRORS_CAP {
            self.recent_errors.pop_front();
        }
    }

    pub fn note_stale(&mut self) {
        self.stale_actions = self.stale_actions.saturating_add(1);
    }

    pub fn cancel(&mut self, request_id: Option<&str>, source: Option<&str>, epoch: Option<u64>) -> usize {
        let mut n = 0;
        if let Some(rid) = request_id {
            self.cancelled.insert(rid.to_string());
            if self.queue.iter().any(|r| r.request_id == rid) {
                self.queue.retain(|r| r.request_id != rid);
                n += 1;
            }
            if self.current.as_ref().map(|r| r.request_id.as_str()) == Some(rid) {
                self.current = None;
                n += 1;
            }
        }
        if let Some(src) = source {
            let before = self.queue.len();
            self.queue.retain(|r| r.source != src);
            n += before - self.queue.len();
        }
        if let Some(ep) = epoch {
            if ep != self.epoch {
                self.queue.clear();
                self.current = None;
                self.dedup.clear();
                self.recent.clear();
            }
        }
        n
    }

    pub fn is_cancelled(&self, request_id: &str) -> bool {
        self.cancelled.contains(request_id)
    }

    pub fn prune_cancelled(&mut self) {
        if self.cancelled.len() > 512 {
            self.cancelled.clear();
        }
    }

    /// 纯时间推进：captureDrain → cooldown → idle（无 IO，可单测）。
    pub fn advance_voice(&mut self, now: u64) {
        loop {
            match self.voice_phase {
                "captureDrain" if now >= self.voice_deadline_ms => {
                    self.voice_phase = "cooldown";
                    self.voice_deadline_ms = self.voice_deadline_ms.saturating_add(COOLDOWN_MS);
                }
                "cooldown" if now >= self.voice_deadline_ms => {
                    self.voice_phase = "idle";
                    self.voice_deadline_ms = 0;
                }
                _ => break,
            }
        }
    }

    /// 前端上报语音会话状态：`recording` / `processing` 立即关门；上报 `idle`（语音结束）
    /// 进入 `captureDrain`，随后由 [`advance_voice`] 推进到 `cooldown` → `idle`。
    /// 返回（当前 phase, 是否因轮次过旧被忽略）。
    pub fn voice_update(
        &mut self,
        state: &str,
        round: u64,
        epoch: u64,
        now: u64,
        drain_ms: u64,
    ) -> (&'static str, bool) {
        self.advance_voice(now);
        if round != 0 && self.voice_round != 0 && round < self.voice_round {
            return (self.voice_phase, true);
        }
        if round > self.voice_round {
            self.voice_round = round;
        }
        if epoch > self.voice_epoch {
            self.voice_epoch = epoch;
        }
        match state {
            "recording" => {
                self.voice_phase = "recording";
                self.voice_deadline_ms = 0;
            }
            "processing" => {
                self.voice_phase = "processing";
                self.voice_deadline_ms = 0;
            }
            _ => {
                if matches!(self.voice_phase, "recording" | "processing") {
                    let drain = drain_ms.clamp(VOICE_DRAIN_MIN_MS, VOICE_DRAIN_MAX_MS);
                    self.voice_phase = "captureDrain";
                    self.voice_deadline_ms = now.saturating_add(drain);
                }
            }
        }
        (self.voice_phase, false)
    }

    /// 语音门禁：非 `idle` 时返回（原因, 预计还需关闭的毫秒数）。
    pub fn voice_gate(&mut self, now: u64) -> Option<(&'static str, u64)> {
        self.advance_voice(now);
        self.voice_gate_reason(now)
    }

    fn voice_gate_reason(&self, now: u64) -> Option<(&'static str, u64)> {
        match self.voice_phase {
            "idle" => None,
            "recording" => Some(("voice_recording", CONTENT_WAIT_MAX_MS)),
            "processing" => Some(("voice_processing", CONTENT_WAIT_MAX_MS)),
            "captureDrain" => Some((
                "capture_drain",
                self.voice_deadline_ms
                    .saturating_sub(now)
                    .saturating_add(COOLDOWN_MS),
            )),
            "cooldown" => Some((
                "voice_cooldown",
                self.voice_deadline_ms.saturating_sub(now),
            )),
            _ => Some(("voice_gate", CONTENT_WAIT_MAX_MS)),
        }
    }

    fn dedup_hit(&self, key: &str, now: u64) -> bool {
        self.dedup
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, ts)| now.saturating_sub(*ts) < DEDUP_WINDOW_MS)
            .unwrap_or(false)
    }

    fn remember(&mut self, key: &str, now: u64, priority: Priority) {
        self.dedup.retain(|(_, ts)| now.saturating_sub(*ts) < DEDUP_WINDOW_MS);
        self.dedup.retain(|(k, _)| k != key);
        self.dedup.push((key.to_string(), now));
        if priority != Priority::P0 {
            self.recent.retain(|ts| now.saturating_sub(*ts) < RATE_LIMIT_WINDOW_MS);
            self.recent.push(now);
        }
    }

    fn make_actions(&self, req: &AnnouncementRequest) -> Vec<Action> {
        let owner = req.source.clone();
        let target = tts_queue::duck_target(100, self.config.duck_pct);
        vec![
            Action::Duck {
                owner: owner.clone(),
                volume_version: req.volume_version,
                target,
                req: req.clone(),
            },
            Action::Speak {
                req: req.clone(),
                rate: self.config.rate,
                voice: self.config.voice.clone(),
                volume: self.config.volume,
                timeout_ms: tts::DEFAULT_TIMEOUT_MS,
                run_id: ACTION_SEQ.fetch_add(1, Ordering::Relaxed),
            },
            Action::Restore {
                owner,
                volume_version: req.volume_version,
                to: 100,
                req: req.clone(),
            },
        ]
    }

    #[cfg(test)]
    pub fn evaluate(&mut self, req: AnnouncementRequest, env: &dyn PolicyEnv) -> PolicyResult {
        self.evaluate_at(req, env, local_minutes_of_day())
    }

    /// 带显式本地分钟数的求值入口（单测用固定时刻验证免打扰窗口）。
    fn evaluate_at(
        &mut self,
        req: AnnouncementRequest,
        env: &dyn PolicyEnv,
        minutes: u16,
    ) -> PolicyResult {
        let now = env.now();
        let mut res = PolicyResult {
            decision: Decision::Drop,
            reason: String::new(),
            wait_ms: 0,
            queue_len: self.queue.len(),
            actions: Vec::new(),
            visual_required: false,
        };
        if req.text.trim().is_empty() || req.text.chars().count() > tts::MAX_TEXT_CHARS {
            res.reason = "invalid_text".into();
            return res;
        }
        if (self.epoch != 0 && req.epoch != self.epoch) || self.is_cancelled(&req.request_id) {
            res.reason = "stale_epoch_or_cancelled".into();
            return res;
        }
        // P1：自动播报策略门禁（总开关 / 预设 / 场景 / 免打扰）先于 TTS 可用性判断，
        // 被策略拦下的通知不需要拉起 SAPI 子进程，也不污染熔断计数。
        let gate = policy_gate(&self.config, &req, minutes);
        if let Some(reason) = gate.block {
            res.reason = reason.into();
            return res;
        }
        res.visual_required = gate.visual_required;
        if !env.available() {
            res.reason = "tts_unavailable".into();
            return res;
        }
        // 语音会话门禁（§3.3 / §5.3）：recording / processing / captureDrain / cooldown
        // 下普通通知丢弃；P0 进入延迟槽（不丢弃、也不直接发声）。
        if let Some((gate_reason, remaining)) = self.voice_gate(now) {
            if req.priority != Priority::P0 {
                res.reason = gate_reason.into();
                return res;
            }
            res.decision = Decision::Defer;
            res.reason = "voice_gate_deferred".into();
            res.wait_ms = remaining.clamp(1, CONTENT_WAIT_MAX_MS);
            if self.queue.len() >= NOTIFY_QUEUE_CAP {
                if let Some(i) = self.queue.iter().position(|r| r.priority >= req.priority) {
                    self.queue.remove(i);
                } else {
                    res.decision = Decision::Drop;
                    res.reason = "queue_full".into();
                    res.wait_ms = 0;
                    return res;
                }
            }
            self.queue.push(req);
            self.queue.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.created_ms.cmp(&b.created_ms)));
            if self.current.is_none() {
                self.state = "queued";
            }
            res.queue_len = self.queue.len();
            return res;
        }
        // P0 绕过去重窗口，但仍受录音静音、排空与熔断约束（§5.3）。
        if req.priority != Priority::P0 && self.dedup_hit(&req.dedup_key, now) {
            res.reason = "dedup".into();
            return res;
        }
        self.recent.retain(|ts| now.saturating_sub(*ts) < RATE_LIMIT_WINDOW_MS);
        let over_rate = req.priority != Priority::P0 && self.recent.len() >= RATE_LIMIT_MAX;

        let speaking = env.speaking();
        let wait_ms = if speaking {
            req.ttl_ms.unwrap_or(CONTENT_WAIT_MAX_MS).min(CONTENT_WAIT_MAX_MS)
        } else {
            0
        };
        res.wait_ms = wait_ms;

        // D09：首期不抢占；当前发声中一律排队等待，P0 仅提高队列优先级。
        if over_rate {
            if let Some(pos) = self
                .queue
                .iter()
                .position(|r| r.priority >= req.priority)
            {
                self.queue.remove(pos);
                self.queue.push(req.clone());
                self.queue.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.created_ms.cmp(&b.created_ms)));
                self.remember(&req.dedup_key, now, req.priority);
                res.decision = Decision::Replace;
                res.reason = "rate_limit_keep_latest".into();
                res.queue_len = self.queue.len();
                return res;
            }
            res.reason = "rate_limited".into();
            return res;
        }

        if wait_ms == 0 && self.queue.is_empty() && self.current.is_none() {
            self.current = Some(req.clone());
            self.state = "speaking";
            self.remember(&req.dedup_key, now, req.priority);
            res.decision = Decision::Speak;
            res.reason = "idle".into();
            res.actions = self.make_actions(&req);
            res.queue_len = 0;
            return res;
        }

        if self.queue.len() >= NOTIFY_QUEUE_CAP {
            let victim = self
                .queue
                .iter()
                .enumerate()
                .filter(|(_, r)| r.priority >= req.priority)
                .min_by_key(|(_, r)| (r.priority, r.created_ms))
                .map(|(i, _)| i);
            if let Some(i) = victim {
                self.queue.remove(i);
                res.decision = Decision::Replace;
                res.reason = "queue_cap_replace".into();
            } else {
                res.reason = "queue_full".into();
                return res;
            }
        } else {
            res.decision = if wait_ms > 0 {
                Decision::Defer
            } else {
                Decision::Queue
            };
            res.reason = if wait_ms > 0 {
                "content_sentence_wait"
            } else {
                "queued"
            }
            .into();
        }
        self.queue.push(req.clone());
        self.queue.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.created_ms.cmp(&b.created_ms)));
        self.remember(&req.dedup_key, now, req.priority);
        if self.current.is_none() {
            self.state = "queued";
        }
        res.queue_len = self.queue.len();
        res
    }

    /// 当前发声结束后弹出下一条最高优先级通知并生成串行动作链（P0-B 排空后接线）。
    /// 出队时按当前时间复核策略：排队期间进入免打扰或场景被关闭的条目直接剔除并记原因。
    pub fn drain_next(&mut self, now: u64) -> Option<Vec<Action>> {
        if self.current.is_some() {
            return None;
        }
        let minutes = local_minutes_of_day();
        while !self.queue.is_empty() {
            let req = self.queue.remove(0);
            if self.is_cancelled(&req.request_id) {
                continue;
            }
            if let Some(block) = policy_gate(&self.config, &req, minutes).block {
                self.note_error(format!("requestId={} reason={block}", req.request_id));
                continue;
            }
            if let Some(ttl) = req.ttl_ms {
                if now.saturating_sub(req.created_ms) > ttl.saturating_add(CONTENT_WAIT_MAX_MS) {
                    self.note_error(format!("requestId={} reason=expired", req.request_id));
                    continue;
                }
            }
            self.current = Some(req.clone());
            self.state = "speaking";
            return Some(self.make_actions(&req));
        }
        None
    }

    pub fn status_json(&self, circuit: &Value, minutes: u16) -> Value {
        json!({
            "state": self.state,
            "currentRequestId": self.current.as_ref().map(|r| r.request_id.as_str()).unwrap_or(""),
            "queueLen": self.queue.len(),
            "voicePhase": self.voice_phase,
            "voiceRound": self.voice_round,
            "voiceDeadlineMs": self.voice_deadline_ms,
            "voiceEpoch": self.voice_epoch,
            "volumeVersion": self.volume_version,
            "epoch": self.epoch,
            "circuit": circuit,
            "config": self.config.to_json(minutes),
            "recentErrors": Vec::<String>::from(self.recent_errors.clone()),
            "staleActions": self.stale_actions,
        })
    }
}


// ---------------------------------------------------------------------------
// 全局调度器 + 单线程 Action Executor
// ---------------------------------------------------------------------------

static SCHEDULER: OnceLock<Mutex<Scheduler>> = OnceLock::new();
static INIT: OnceLock<()> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
static SENDER: Mutex<Option<mpsc::Sender<Action>>> = Mutex::new(None);
static HANDLE: Mutex<Option<thread::JoinHandle<()>>> = Mutex::new(None);
/// 宿主事件出口：`announcement_enqueue` 返回 `visualRequired=true` 时向前端派发 OSD 提示。
/// 启动时由 main.rs 绑定；未绑定（单测/诊断）时只计算标志不派发。
static APP: OnceLock<tauri::AppHandle> = OnceLock::new();

/// 绑定宿主 `AppHandle`（幂等）；`host_command` 与 setup 都会调用，先到者生效。
pub fn bind_app(app: &tauri::AppHandle) {
    let _ = APP.set(app.clone());
}

fn scheduler() -> &'static Mutex<Scheduler> {
    SCHEDULER.get_or_init(|| {
        // volumeVersion 必须与唯一 Volume Controller 同源起步（控制器从 1 起）：
        // 若从 0 起步，首条请求会带 0 令牌，被 Duck 后同步的 1 判成 staleAction。
        Mutex::new(Scheduler::new(
            crate::live_state::current_gen(),
            crate::volume_controller::current_version(),
        ))
    })
}

/// 启动孤儿临时文本清理与执行器线程（幂等）。
pub fn init() {
    INIT.get_or_init(|| {
        let _ = tts::cleanup_orphan_temp_files();
        let (tx, rx) = mpsc::channel::<Action>();
        if let Ok(mut g) = SENDER.lock() {
            *g = Some(tx);
        }
        if let Ok(handle) = thread::Builder::new()
            .name("fluxhub-announce-exec".into())
            .spawn(move || executor_loop(rx))
        {
            if let Ok(mut h) = HANDLE.lock() {
                *h = Some(handle);
            }
        }
    });
}

fn submit(action: Action) -> bool {
    init();
    SENDER
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|tx| tx.send(action).is_ok()))
        .unwrap_or(false)
}

/// 结构化日志：固定字段齐备，不记录播报原文。
fn log_action(
    action: &str,
    req: Option<&AnnouncementRequest>,
    outcome: &str,
    exit_code: Option<i32>,
    reason: &str,
    wait_ms: u64,
    run_id: u64,
) {
    let field = |k: &str| req.map(|r| match k {
        "requestId" => r.request_id.clone(),
        "sessionId" => r.session_id.clone(),
        "source" => r.source.clone(),
        "eventKey" => r.event_key.clone(),
        "priority" => r.priority.as_str().to_string(),
        "scene" => r.scene.clone(),
        "epoch" => r.epoch.to_string(),
        "volumeVersion" => r.volume_version.to_string(),
        "sentenceIndex" => r.sentence_index.to_string(),
        _ => String::new(),
    }).unwrap_or_default();
    fluxhub::elog!(
        "[announce] action={action} requestId={} sessionId={} epoch={} source={} eventKey={} priority={} scene={} sentenceIndex={} volumeVersion={} runId={run_id} outcome={outcome} exitCode={} reason={reason} waitMs={wait_ms}",
        field("requestId"), field("sessionId"), field("epoch"), field("source"),
        field("eventKey"), field("priority"), field("scene"), field("sentenceIndex"),
        field("volumeVersion"),
        exit_code.map(|c| c.to_string()).unwrap_or_else(|| "-".into()),
    );
}

fn stale(action: &Action, sched: &Scheduler, now: u64) -> Option<String> {
    if let Some(req) = action.request() {
        if matches!(action, Action::Speak { .. }) && sched.duck_failed.contains(&req.request_id) {
            return Some("duckFailed".into());
        }
        // Restore 豁免 cancelled：即使请求被取消，仍必须归还音量租约，避免音量残留。
        let cancelled = !matches!(action, Action::Restore { .. })
            && sched.is_cancelled(&req.request_id);
        if (sched.epoch != 0 && req.epoch != sched.epoch)
            || (sched.volume_version != 0 && req.volume_version != sched.volume_version)
            || cancelled
        {
            return Some("staleAction".into());
        }
        if let Some(ttl) = req.ttl_ms {
            if now.saturating_sub(req.created_ms) > ttl {
                return Some("expired".into());
            }
        }
    } else if let Action::Stop { epoch, .. } | Action::Clear { epoch, .. } = action {
        if *epoch != 0 && *epoch != sched.epoch {
            return Some("staleAction".into());
        }
    }
    None
}

/// 语音门禁当前是否放行（同时按时间推进 captureDrain → cooldown → idle）。
fn gate_open(now: u64) -> bool {
    scheduler()
        .lock()
        .ok()
        .map(|mut s| {
            s.advance_voice(now);
            s.voice_phase == "idle"
        })
        .unwrap_or(true)
}

/// 当前无发声、门禁放行时，从队列弹出下一条最高优先级通知并提交串行动作链。
/// 由执行器在动作结束后调用；循环空转（50ms）时也会重试，保证排空/冷却到点后自动补播。
fn drain_ready() {
    let now = crate::util::now_ms();
    let should = scheduler()
        .lock()
        .ok()
        .map(|mut s| {
            s.advance_voice(now);
            s.voice_phase == "idle" && s.current.is_none() && !s.queue.is_empty()
        })
        .unwrap_or(false);
    if !should {
        return;
    }
    // 外部内容朗读（非调度器发起）仍在发声：等它结束（D09 不抢占）。
    if HostEnv.speaking() {
        return;
    }
    let actions = {
        let Ok(mut s) = scheduler().lock() else { return; };
        match s.drain_next(crate::util::now_ms()) {
            Some(a) => a,
            None => return,
        }
    };
    for action in actions {
        submit(action);
    }
}

fn executor_loop(rx: mpsc::Receiver<Action>) {
    while !STOP.load(Ordering::SeqCst) {
        match rx.recv_timeout(POLL) {
            Ok(action) => {
                if STOP.load(Ordering::SeqCst) {
                    break;
                }
                execute(action);
            }
            // 通道空闲时推进语音门禁与延迟队列（captureDrain/cooldown 到点、内容句结束）。
            Err(mpsc::RecvTimeoutError::Timeout) => drain_ready(),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// 逐条确认执行；任一动作失败走确定收尾分支后继续处理下一条。
fn execute(action: Action) {
    let env = HostEnv;
    let now = env.now();
    let reason = scheduler()
        .lock()
        .ok()
        .and_then(|s| stale(&action, &s, now));
    if let Some(reason) = reason {
        // Speak 被丢弃时必须释放调度器占位，否则 current 永久卡住、队列再也排不出去。
        if matches!(action, Action::Speak { .. }) {
            if let Some(req) = action.request() {
                if let Ok(mut s) = scheduler().lock() {
                    if s.current.as_ref().map(|r| r.request_id.as_str()) == Some(req.request_id.as_str()) {
                        s.current = None;
                        s.state = "idle";
                    }
                }
            }
        }
        if let Ok(mut s) = scheduler().lock() {
            s.note_stale();
        }
        log_action(action.name(), action.request(), "staleAction", None, &reason, 0, 0);
        drain_ready();
        return;
    }

    match action {
        Action::Duck { req, owner, volume_version, .. } => {
            // P0-B：唯一 Volume Controller 申请 hold 租约；真正淡出要等 SAPI 就绪后由
            // Speak 触发 apply，这样 PowerShell 冷启动的空窗被隐藏在正常播放里。
            let (duck_playback, duck_pct) = scheduler()
                .lock()
                .map(|s| (s.config.duck_playback, s.config.duck_pct))
                .unwrap_or((true, crate::volume_controller::DEFAULT_DUCK_PCT));
            if !duck_playback {
                log_action("Duck", Some(&req), "skipped", None, "duckPlaybackOff", 0, 0);
            } else {
                let args = json!({
                    "owner": owner,
                    "pct": duck_pct,
                    "hold": true,
                    "requestId": req.request_id,
                });
                let res = crate::volume_controller::acquire(&args).unwrap_or_else(|e| {
                    json!({ "acquired": false, "reason": e, "volumeVersion": volume_version })
                });
                let acquired = res["acquired"].as_bool().unwrap_or(false);
                let ver = res["volumeVersion"].as_u64().unwrap_or(volume_version);
                let reason = res["reason"].as_str().unwrap_or("unknown");
                if acquired {
                    log_action("Duck", Some(&req), "acquired", None, reason, 0, 0);
                    if let Ok(mut s) = scheduler().lock() {
                        s.state = "ducking";
                        if reason == "held" {
                            s.duck_held.insert(req.request_id.clone());
                        }
                        if ver > s.volume_version {
                            s.volume_version = ver;
                        }
                    }
                } else {
                    log_action("Duck", Some(&req), "duckFailed", None, reason, 0, 0);
                    if let Ok(mut s) = scheduler().lock() {
                        s.duck_failed.insert(req.request_id.clone());
                        s.note_error(format!("requestId={} reason=duckFailed:{reason}", req.request_id));
                    }
                }
            }
        }
        Action::Speak {
            req,
            rate,
            voice,
            volume,
            timeout_ms,
            run_id,
        } => {
            // D09：等待当前发声/内容句结束，最长 CONTENT_WAIT_MAX_MS；超时丢弃不抢占。
            // P0-B：同时等待语音门禁放行（captureDrain 完成前 TTS 启动 0 次）。
            let budget = req.ttl_ms.unwrap_or(CONTENT_WAIT_MAX_MS).min(CONTENT_WAIT_MAX_MS);
            let started = env.now();
            loop {
                let now = env.now();
                let gate = gate_open(now);
                if !env.speaking() && gate {
                    break;
                }
                let waited = now.saturating_sub(started);
                if waited >= budget {
                    log_action("Speak", Some(&req), "expired", None, "wait_timeout", waited, 0);
                    if let Ok(mut s) = scheduler().lock() {
                        s.note_error(format!("requestId={} reason=expired waitMs={waited}", req.request_id));
                        s.current = None;
                        s.state = "idle";
                    }
                    return;
                }
                thread::sleep(POLL);
            }
            let wait_ms = env.now().saturating_sub(started);
            let args = json!({
                "text": req.text,
                "rate": rate,
                "voice": voice,
                "volume": volume,
                "timeoutMs": timeout_ms,
                "runId": run_id,
            });
            let held = scheduler()
                .lock()
                .map(|s| s.duck_held.contains(&req.request_id))
                .unwrap_or(false);
            // 先武装（冷启动 SAPI / 读文本 / 选音色），此时播放器仍是原音量。
            let mut failure: Option<String> = None;
            match tts::arm_speak(&args) {
                Ok(_) => {
                    match tts::wait_ready(run_id, 3_000) {
                        Ok(true) => {}
                        Ok(false) => {
                            let _ = tts::stop(&json!({}));
                            failure = Some("tts_ready_timeout".into());
                        }
                        Err(e) => {
                            let _ = tts::stop(&json!({}));
                            failure = Some(e);
                        }
                    }
                    // SAPI 已就绪：此刻才淡出播放器（120ms），再放行发声，duck→起音空窗最短。
                    if failure.is_none() && held {
                        let apply_args = json!({
                            "owner": req.source,
                            "volumeVersion": req.volume_version,
                        });
                        let res = crate::volume_controller::apply(&apply_args).unwrap_or_else(|e| {
                            json!({ "acquired": false, "reason": e })
                        });
                        let ok = res["acquired"].as_bool().unwrap_or(false);
                        if let Ok(mut s) = scheduler().lock() {
                            s.duck_held.remove(&req.request_id);
                            if !ok {
                                s.duck_failed.insert(req.request_id.clone());
                            }
                        }
                        if ok {
                            let reason = res["reason"].as_str().unwrap_or("applied");
                            log_action("Duck", Some(&req), "applied", None, reason, 0, 0);
                        } else {
                            let reason = res["reason"].as_str().unwrap_or("applyFailed");
                            log_action("Duck", Some(&req), "applyFailed", None, reason, 0, 0);
                            let _ = tts::stop(&json!({}));
                            failure = Some(format!("duckApplyFailed:{reason}"));
                        }
                    }
                    if failure.is_none() {
                        if let Err(e) = tts::go_speak(run_id) {
                            let _ = tts::stop(&json!({}));
                            failure = Some(e);
                        }
                    }
                }
                Err(e) => {
                    let _ = tts::stop(&json!({}));
                    failure = Some(e);
                }
            }
            if let Some(e) = failure {
                // 确定收尾：停子进程 + 清临时文本（恢复音量由紧随其后的 Restore 动作负责）。
                log_action("Speak", Some(&req), "failed", None, &e, wait_ms, run_id);
                if let Ok(mut s) = scheduler().lock() {
                    s.note_error(format!("requestId={} reason={e}", req.request_id));
                    s.duck_held.remove(&req.request_id);
                }
            } else {
                if let Ok(mut s) = scheduler().lock() {
                    s.state = "speaking";
                    s.duck_held.remove(&req.request_id);
                }
                log_action("Speak", Some(&req), "started", None, "ok", wait_ms, run_id);
                crate::pet_ipc::notify(
                    "announce.speak.start",
                    json!({ "text": req.text, "scene": req.scene, "priority": req.priority.as_str() }),
                );
                // 等待本进程确认退出（超时与失败判定在 tts::reap_locked 内完成）。
                let cap = timeout_ms.saturating_add(2_000);
                let t0 = env.now();
                while env.speaking() && env.now().saturating_sub(t0) < cap {
                    thread::sleep(POLL);
                }
                let st = tts::status(&json!({})).unwrap_or_else(|_| json!({}));
                let outcome = st["lastOutcome"].as_str().unwrap_or("unknown");
                let exit_code = st["exitCode"].as_i64().map(|c| c as i32);
                crate::pet_ipc::notify("announce.speak.end", json!({}));
                log_action("Speak", Some(&req), outcome, exit_code, "done", wait_ms, run_id);
                if outcome != "completed" {
                    if let Ok(mut s) = scheduler().lock() {
                        s.note_error(format!(
                            "requestId={} runId={run_id} outcome={outcome} exitCode={:?}",
                            req.request_id, exit_code
                        ));
                    }
                }
            }
            if let Ok(mut s) = scheduler().lock() {
                s.current = None;
                s.state = "idle";
                s.prune_cancelled();
            }
        }
        Action::Stop { reason, request_id, .. } => {
            let stopped = tts::stop(&json!({}))
                .ok()
                .and_then(|v| v["stopped"].as_bool())
                .unwrap_or(false);
            log_action("Stop", None, if stopped { "stopped" } else { "noop" }, None, &reason, 0, 0);
            if let Ok(mut s) = scheduler().lock() {
                s.current = None;
                s.queue.clear();
                if !request_id.is_empty() {
                    s.cancelled.insert(request_id);
                }
                s.state = "idle";
            }
        }
        Action::Restore { req, owner, volume_version, .. } => {
            let args = json!({ "owner": owner, "volumeVersion": volume_version });
            let res = crate::volume_controller::release(&args).unwrap_or_else(|e| {
                json!({ "restored": false, "reason": e, "volumeVersion": volume_version })
            });
            let restored = res["restored"].as_bool().unwrap_or(false);
            let ver = res["volumeVersion"].as_u64().unwrap_or(volume_version);
            let reason = res["reason"].as_str().unwrap_or("unknown");
            log_action(
                "Restore", Some(&req),
                if restored { "restored" } else { "guarded" },
                None, reason, 0, 0,
            );
            if let Ok(mut s) = scheduler().lock() {
                s.duck_failed.remove(&req.request_id);
                s.duck_held.remove(&req.request_id);
                if ver > s.volume_version {
                    s.volume_version = ver;
                }
                s.state = "idle";
            }
        }
        Action::Clear { scope, .. } => {
            log_action("Clear", None, "cleared", None, &scope, 0, 0);
        }
    }
    // 本条动作（含 Speak/Restore 收尾）完成后，若门禁放行且队列非空则继续下一条。
    drain_ready();
}

fn circuit_json() -> Value {
    let st = tts::status(&json!({})).unwrap_or_else(|_| json!({}));
    let circuit_until = st["circuitUntilMs"].as_u64().unwrap_or(0);
    json!({
        "active": crate::util::now_ms() < circuit_until,
        "untilMs": circuit_until,
        "consecutiveFailures": st["consecutiveFailures"].as_u64().unwrap_or(0),
        "available": st["available"].as_bool().unwrap_or(false),
        "unavailableReason": st["unavailableReason"].as_str().unwrap_or(""),
        "lastOutcome": st["lastOutcome"].as_str().unwrap_or("idle"),
        "exitCode": st["exitCode"],
    })
}

// ---------------------------------------------------------------------------
// 宿主命令
// ---------------------------------------------------------------------------

/// `visualRequired=true`（P0 严重提醒）时给前端的 OSD 事件载荷；其它情况返回 None。
/// 纯函数，便于单测锁定字段；派发本身在 [`enqueue`] 里做（不依赖声音是否成功发出）。
fn visual_event_payload(req: &AnnouncementRequest, res: &Value) -> Option<Value> {
    if res.get("visualRequired").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    Some(json!({
        "requestId": req.request_id,
        "source": req.source,
        "scene": req.scene,
        "priority": req.priority.as_str(),
        "eventKey": req.event_key,
        "text": req.text,
        "decision": res.get("decision").and_then(Value::as_str).unwrap_or(""),
        "reason": res.get("reason").and_then(Value::as_str).unwrap_or(""),
        "quietHours": res.get("quietHours").and_then(Value::as_bool).unwrap_or(false),
    }))
}

/// `announcement_enqueue`：只提交策略决定与串行动作，不等待 SAPI 播完。
pub fn enqueue(args: &Value) -> Result<Value, String> {
    init();
    let (decision, reason, wait_ms, queue_len, visual_required, req, quiet_hours) = {
        let mut s = scheduler()
            .lock()
            .map_err(|_| "announce: 状态锁已污染".to_string())?;
        let req = AnnouncementRequest::from_args(args, crate::util::now_ms(), s.epoch, s.volume_version);
        let minutes = local_minutes_of_day();
        let quiet = s.config.quiet_hours.active_at(minutes);
        let res = s.evaluate_at(req.clone(), &HostEnv, minutes);
        for action in &res.actions {
            submit(action.clone());
        }
        (
            res.decision.as_str().to_string(),
            res.reason,
            res.wait_ms,
            res.queue_len,
            res.visual_required,
            req,
            quiet,
        )
    };
    // 带上真实请求字段（requestId / source / scene / priority / reason），策略丢弃也能追溯来源。
    log_action("Enqueue", Some(&req), "accepted", None, &reason, wait_ms, 0);
    let out = json!({
        "requestId": req.request_id.clone(),
        "accepted": decision != "drop",
        "decision": decision,
        "reason": reason.clone(),
        "queueLen": queue_len,
        "waitMs": wait_ms,
        // P0 严重故障始终保留视觉提示（§5.2.3）；quietHours 仅决定 OSD 副文案口径。
        "visualRequired": visual_required,
        "quietHours": quiet_hours,
    });
    // 消费 P0 visualRequired：向前端派发 OSD 视觉提示（即使 TTS 不可用被 drop 也要保留视觉）。
    if let Some(payload) = visual_event_payload(&req, &out) {
        if let Some(app) = APP.get() {
                        // 桌宠：P0 视觉提示的第二落点（免打扰也不丢）；不在线直接丢弃。
            crate::pet_ipc::notify(
                "announce.visual",
                json!({
                    "text": payload.get("text").cloned().unwrap_or(Value::Null),
                    "scene": req.scene,
                    "priority": req.priority.as_str(),
                    "eventKey": req.event_key,
                    "requestId": req.request_id,
                }),
            );
            crate::engine::emit(app, "announcement:visual", payload);
            fluxhub::elog!(
                "[announce] action=Visual requestId={} source={} eventKey={} scene={} priority={} reason={}",
                req.request_id, req.source, req.event_key, req.scene, req.priority.as_str(), reason
            );
        }
    }
    Ok(out)
}

/// `announcement_cancel`：幂等，按代次拒绝迟到取消。
pub fn cancel(args: &Value) -> Result<Value, String> {
    init();
    let request_id = args.get("requestId").and_then(Value::as_str);
    let source = args.get("source").and_then(Value::as_str);
    let epoch = args.get("epoch").and_then(Value::as_u64);
    let cancelled = {
        let mut s = scheduler()
            .lock()
            .map_err(|_| "announce: 状态锁已污染".to_string())?;
        let stale_ignored = epoch.map(|e| s.epoch != 0 && e != s.epoch).unwrap_or(false);
        let n = if stale_ignored {
            0
        } else {
            s.cancel(request_id, source, epoch)
        };
        (n, stale_ignored)
    };
    // 只清本调度器的在途动作，不杀正在发声的内容会话（D09）。
    submit(Action::Clear {
        scope: request_id
            .map(|r| format!("requestId={r}"))
            .unwrap_or_else(|| source.map(|s| format!("source={s}")).unwrap_or_else(|| "all".into())),
        epoch: epoch.unwrap_or(0),
    });
    Ok(json!({
        "cancelled": cancelled.0 > 0,
        "staleIgnored": cancelled.1,
    }))
}

/// `tts_stop` 入口：先停调度器在途动作与队列，再让 `tts::stop()` 收子进程。
pub fn cancel_all() -> Result<Value, String> {
    init();
    if let Ok(mut s) = scheduler().lock() {
        s.cancel(None, None, None);
    }
    submit(Action::Stop {
        reason: "tts_stop".into(),
        request_id: String::new(),
        epoch: 0,
    });
    Ok(json!({ "cancelled": true }))
}

/// `announcement_status`：查询执行器状态、生效策略与最近错误，不返回播报原文。
pub fn status() -> Value {
    init();
    let circuit = circuit_json();
    let minutes = local_minutes_of_day();
    let mut v = scheduler()
        .lock()
        .ok()
        .map(|s| s.status_json(&circuit, minutes))
        .unwrap_or_else(|| json!({ "state": "idle", "queueLen": 0 }));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("lastOutcome".into(), circuit["lastOutcome"].clone());
        obj.insert("exitCode".into(), circuit["exitCode"].clone());
    }
    v
}

/// `announcement_test`：设置页试听；`force=true` 先重置熔断重新探测。
pub fn test(args: &Value) -> Result<Value, String> {
    init();
    let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
    if force {
        tts::reset_circuit();
    }
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("语音播报测试");
    let mut payload = args.clone();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("text".into(), json!(text));
        obj.insert("source".into(), json!("settings"));
        obj.insert("eventKey".into(), json!("announcement_test"));
        obj.insert("priority".into(), json!("P0"));
        obj.insert("scene".into(), json!("test"));
        obj.insert("force".into(), json!(force));
    }
    enqueue(&payload)
}

/// 把设置页 `voice.announcements` 同步进调度器策略（总开关 / 预设 / 场景 / 免打扰），
/// 并剔除新配置下不再放行的排队通知。`settings_set`、启动对账与
/// `announcement_config_update` 共用这一入口；配置未变化时不重复记日志。
pub fn apply_settings(settings: &Value) -> Option<Value> {
    let ann = settings.pointer("/voice/announcements")?;
    if !ann.is_object() {
        return None;
    }
    let cfg = PolicyConfig::from_announcements(ann);
    let minutes = local_minutes_of_day();
    let (pruned, changed) = {
        let mut s = scheduler().lock().ok()?;
        if s.config == cfg {
            (0usize, false)
        } else {
            (s.set_config(cfg.clone()), true)
        }
    };
    if changed {
        fluxhub::elog!(
            "[announce] action=Config enabled={} preset={} scenes=task:{},playback:{},live:{},system:{} quietHours={} quietWindow={}-{} quietActive={} voice={} rate={:.2} volume={} pruned={pruned}",
            cfg.enabled,
            cfg.preset.as_str(),
            cfg.scenes.task,
            cfg.scenes.playback,
            cfg.scenes.live,
            cfg.scenes.system,
            cfg.quiet_hours.enabled,
            clock_label(cfg.quiet_hours.start_min),
            clock_label(cfg.quiet_hours.end_min),
            cfg.quiet_hours.active_at(minutes),
            cfg.voice,
            cfg.rate,
            cfg.volume,
        );
    }
    let mut out = cfg.to_json(minutes);
    if let Some(o) = out.as_object_mut() {
        o.insert("pruned".into(), json!(pruned));
        o.insert("changed".into(), json!(changed));
    }
    Some(out)
}

/// `announcement_config_update`：接受整份 settings、`{ settings }`、`{ voice: {...} }`
/// 或直接的 announcements 对象，解析后立即生效并回显生效策略。
pub fn config_update(args: &Value) -> Result<Value, String> {
    init();
    let root = args.get("settings").unwrap_or(args);
    let ann = if root.get("voice").is_some() {
        root.pointer("/voice/announcements").cloned()
    } else if root.get("announcements").is_some() {
        root.get("announcements").cloned()
    } else {
        Some(root.clone())
    };
    let Some(ann) = ann.filter(|v| v.is_object()) else {
        return Err("announcement_config_update: 缺少 voice.announcements".into());
    };
    apply_settings(&json!({ "voice": { "announcements": ann } }))
        .ok_or_else(|| "announcement_config_update: 应用失败".to_string())
}

/// `voice_session_update { state: idle|recording|processing, round?, epoch?, captureDrainMs? }`：
/// 前端上报语音键会话阶段；宿主驱动 captureDrain(默认 300ms) → cooldown(150ms) → idle 门禁。
pub fn voice_session_update(args: &Value) -> Result<Value, String> {
    init();
    let state = args
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("idle");
    let round = args.get("round").and_then(Value::as_u64).unwrap_or(0);
    let epoch = args.get("epoch").and_then(Value::as_u64).unwrap_or(0);
    let drain_ms = args
        .get("captureDrainMs")
        .and_then(Value::as_u64)
        .unwrap_or(CAPTURE_DRAIN_MS);
    let now = crate::util::now_ms();
    let (phase, stale_ignored) = {
        let mut s = scheduler()
            .lock()
            .map_err(|_| "announce: 状态锁已污染".to_string())?;
        s.voice_update(state, round, epoch, now, drain_ms)
    };
    fluxhub::elog!(
        "[announce] action=VoiceSession state={state} round={round} epoch={epoch} voicePhase={phase} staleIgnored={stale_ignored}"
    );
    drain_ready();
    Ok(json!({
        "accepted": !stale_ignored,
        "staleIgnored": stale_ignored,
        "voicePhase": phase,
    }))
}

/// 外部音量变更或播放器会话切换后，由唯一 Volume Controller 同步最新版本令牌，
/// 使调度器中的在途恢复请求一律过期。
pub fn sync_volume_version(version: u64) -> u64 {
    scheduler()
        .lock()
        .ok()
        .map(|mut g| {
            if version > g.volume_version {
                g.volume_version = version;
            }
            g.volume_version
        })
        .unwrap_or(version)
}

/// `RunEvent::Exit` 收尾：先停执行器（丢弃在途动作），再让 `tts_queue::shutdown` / `tts::shutdown` 收尾。
pub fn shutdown() {
    STOP.store(true, Ordering::SeqCst);
    if let Ok(mut g) = SENDER.lock() {
        g.take();
    }
    if let Ok(mut handle) = HANDLE.lock() {
        if let Some(h) = handle.take() {
            let _ = h.join();
        }
    }
    if let Ok(mut s) = scheduler().lock() {
        s.queue.clear();
        s.current = None;
        s.state = "idle";
        s.voice_phase = "idle";
        s.voice_deadline_ms = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeEnv {
        now: u64,
        speaking: bool,
        available: bool,
    }
    impl PolicyEnv for FakeEnv {
        fn now(&self) -> u64 { self.now }
        fn speaking(&self) -> bool { self.speaking }
        fn available(&self) -> bool { self.available }
    }

    fn req(key: &str, priority: Priority, now: u64) -> AnnouncementRequest {
        AnnouncementRequest {
            request_id: format!("rid-{key}-{now}"),
            session_id: String::new(),
            source: "alarm".into(),
            event_key: key.into(),
            priority,
            text: "测试通知".into(),
            scene: "live".into(),
            ttl_ms: None,
            dedup_key: key.into(),
            epoch: 0,
            volume_version: 0,
            sentence_index: 0,
            created_ms: now,
        }
    }

    /// 既有策略单测默认跑在「全放行」配置上（免打扰/场景/预设由下方专门用例覆盖）。
    fn open_scheduler(epoch: u64, volume_version: u64) -> Scheduler {
        let mut s = Scheduler::new(epoch, volume_version);
        s.config = PolicyConfig::permissive();
        s
    }

    #[test]
    fn dedup_window_blocks_repeat_except_p0() {
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        let mut s = open_scheduler(0, 0);
        assert_eq!(s.evaluate(req("k1", Priority::P1, 1_000), &env).decision, Decision::Speak);
        s.current = None;
        assert_eq!(s.evaluate(req("k1", Priority::P1, 2_000), &env).reason, "dedup");
        let r = s.evaluate(req("k1", Priority::P0, 2_000), &env);
        assert_eq!(r.decision, Decision::Speak);
        assert_eq!(r.actions.len(), 3, "Duck -> Speak -> Restore 串行动作链");
        assert_eq!(r.actions[0].name(), "Duck");
        assert_eq!(r.actions[1].name(), "Speak");
        assert_eq!(r.actions[2].name(), "Restore");
    }

    #[test]
    fn rate_limit_keeps_latest_normal_and_p0_bypasses() {
        let mut s = open_scheduler(0, 0);
        for i in 0..RATE_LIMIT_MAX {
            let env = FakeEnv { now: 1_000 + (i as u64) * 4_000, speaking: false, available: true };
            assert_eq!(s.evaluate(req(&format!("k{i}"), Priority::P2, env.now), &env).decision, Decision::Speak);
            s.current = None;
        }
        let env = FakeEnv { now: 20_000, speaking: true, available: true };
        // 超限时优先替换队列里尚未开始的普通通知，保留最新一条。
        s.recent.clear();
        s.queue.push(req("old", Priority::P2, 19_000));
        s.recent.extend([16_000, 17_000, 18_000]);
        let r = s.evaluate(req("k9", Priority::P2, env.now), &env);
        assert_eq!(r.reason, "rate_limit_keep_latest");
        assert_eq!(r.decision, Decision::Replace);
        assert_eq!(s.queue.len(), 1);
        assert_eq!(s.queue[0].event_key, "k9");
        let r0 = s.evaluate(req("p0-1", Priority::P0, env.now), &env);
        assert_eq!(r0.decision, Decision::Defer);
        assert_eq!(r0.wait_ms, CONTENT_WAIT_MAX_MS);
    }

    #[test]
    fn no_preemption_when_content_is_speaking() {
        let env = FakeEnv { now: 5_000, speaking: true, available: true };
        let mut s = open_scheduler(0, 0);
        let r = s.evaluate(req("p0", Priority::P0, env.now), &env);
        assert_eq!(r.decision, Decision::Defer);
        assert!(r.actions.is_empty(), "首期绝不抢占当前发声");
        assert_eq!(s.queue.len(), 1);
        assert_eq!(s.state, "queued");
    }

    #[test]
    fn queue_cap_replaces_same_priority_and_drops_lower() {
        let mut s = open_scheduler(0, 0);
        let env = FakeEnv { now: 1_000, speaking: true, available: true };
        // 隔离队列容量策略：每步清速率窗口，避免与每分钟 3 条限流混淆。
        assert_eq!(s.evaluate(req("a", Priority::P1, 1_000), &env).decision, Decision::Defer);
        s.recent.clear();
        assert_eq!(s.evaluate(req("b", Priority::P1, 1_001), &env).decision, Decision::Defer);
        s.recent.clear();
        assert_eq!(s.queue.len(), 2);
        assert_eq!(s.evaluate(req("c", Priority::P1, 1_002), &env).decision, Decision::Replace);
        s.recent.clear();
        assert_eq!(s.queue.len(), 2);
        assert_eq!(s.evaluate(req("d", Priority::P2, 1_003), &env).reason, "queue_full");
    }

    #[test]
    fn circuit_blocks_all_priorities() {
        let env = FakeEnv { now: 1_000, speaking: false, available: false };
        let mut s = open_scheduler(0, 0);
        assert_eq!(s.evaluate(req("p0", Priority::P0, 1_000), &env).reason, "tts_unavailable");
        assert!(s.queue.is_empty());
    }

    #[test]
    fn epoch_and_cancellation_reject_stale_actions() {
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        let mut s = open_scheduler(7, 0);
        let mut r = req("k", Priority::P0, 1_000);
        r.epoch = 6;
        assert_eq!(s.evaluate(r, &env).reason, "stale_epoch_or_cancelled");
        let mut r2 = req("k", Priority::P0, 1_000);
        r2.epoch = 7;
        let res = s.evaluate(r2.clone(), &env);
        assert_eq!(res.decision, Decision::Speak);
        s.cancel(Some(&r2.request_id), None, None);
        assert!(s.is_cancelled(&r2.request_id));
        assert_eq!(stale(&res.actions[1], &s, 1_000).as_deref(), Some("staleAction"));
    }

    #[test]
    fn volume_version_stale_action_is_discarded() {
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        let mut s = open_scheduler(0, 3);
        let mut r = req("k", Priority::P0, 1_000);
        r.volume_version = 3;
        let res = s.evaluate(r, &env);
        s.volume_version = 4;
        assert_eq!(stale(&res.actions[2], &s, 1_000).as_deref(), Some("staleAction"));
    }

    #[test]
    fn voice_recording_drops_normal_and_defers_p0() {
        let mut s = open_scheduler(0, 0);
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        let (phase, stale) = s.voice_update("recording", 1, 0, 1_000, CAPTURE_DRAIN_MS);
        assert_eq!(phase, "recording");
        assert!(!stale);
        let r = s.evaluate(req("n1", Priority::P2, 1_000), &env);
        assert_eq!(r.decision, Decision::Drop);
        assert_eq!(r.reason, "voice_recording");
        assert!(s.queue.is_empty());
        let r0 = s.evaluate(req("p0", Priority::P0, 1_000), &env);
        assert_eq!(r0.decision, Decision::Defer);
        assert_eq!(r0.reason, "voice_gate_deferred");
        assert!(r0.actions.is_empty(), "门禁期间不得直接发声");
        assert_eq!(s.queue.len(), 1);
        let (phase, _) = s.voice_update("processing", 1, 0, 1_100, CAPTURE_DRAIN_MS);
        assert_eq!(phase, "processing");
        assert_eq!(s.evaluate(req("n2", Priority::P1, 1_100), &env).reason, "voice_processing");
    }

    #[test]
    fn voice_end_runs_capture_drain_then_cooldown_then_idle() {
        let mut s = open_scheduler(0, 0);
        s.voice_update("recording", 1, 0, 1_000, CAPTURE_DRAIN_MS);
        let (phase, _) = s.voice_update("idle", 2, 0, 2_000, CAPTURE_DRAIN_MS);
        assert_eq!(phase, "captureDrain");
        assert_eq!(s.voice_deadline_ms, 2_300);
        // 排空未结束：门禁仍关，剩余 = 排空 + 冷却。
        let g = s.voice_gate(2_100).expect("drain gate still closed");
        assert_eq!(g.0, "capture_drain");
        assert_eq!(g.1, 350);
        // 排空到点 → cooldown（150ms），仍禁止 TTS。
        let g = s.voice_gate(2_300).expect("cooldown gate closed");
        assert_eq!(g.0, "voice_cooldown");
        assert_eq!(g.1, 150);
        assert_eq!(s.evaluate(req("n", Priority::P2, 2_300), &FakeEnv { now: 2_300, speaking: false, available: true }).reason, "voice_cooldown");
        // 冷却结束 → idle，放行并弹出延迟的 P0。
        assert!(s.voice_gate(2_450).is_none());
        s.advance_voice(2_500);
        assert_eq!(s.voice_phase, "idle");
        assert!(s.queue.is_empty(), "无待播队列");
        s.voice_update("recording", 3, 0, 1_000, CAPTURE_DRAIN_MS);
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        assert_eq!(s.evaluate(req("p0", Priority::P0, 1_000), &env).decision, Decision::Defer);
        s.voice_update("idle", 4, 0, 2_000, CAPTURE_DRAIN_MS);
        s.advance_voice(2_500);
        let actions = s.drain_next(2_500).expect("deferred P0 drained after gate opens");
        assert_eq!(actions.len(), 3);
    }

    #[test]
    fn voice_update_ignores_stale_round() {
        let mut s = open_scheduler(0, 0);
        s.voice_update("recording", 5, 0, 1_000, CAPTURE_DRAIN_MS);
        let (phase, stale) = s.voice_update("idle", 4, 0, 1_100, CAPTURE_DRAIN_MS);
        assert!(stale);
        assert_eq!(phase, "recording");
        assert_eq!(s.voice_round, 5);
        // 关掉语音后旧轮再次上报 recording 不得重新关门。
        s.voice_update("idle", 6, 0, 1_200, CAPTURE_DRAIN_MS);
        s.advance_voice(2_000);
        let (phase, stale) = s.voice_update("recording", 5, 0, 2_000, CAPTURE_DRAIN_MS);
        assert!(stale);
        assert_eq!(phase, "idle");
    }

    #[test]
    fn drain_next_orders_priority_and_drops_expired() {
        let mut s = open_scheduler(0, 0);
        assert!(s.drain_next(1_000).is_none());
        let env = FakeEnv { now: 1_000, speaking: true, available: true };
        s.evaluate(req("p2", Priority::P2, 1_000), &env);
        s.evaluate(req("p0", Priority::P0, 1_001), &env);
        let actions = s.drain_next(1_002).expect("highest priority drained");
        match &actions[1] {
            Action::Speak { req, .. } => assert_eq!(req.event_key, "p0"),
            _ => panic!("second action should be Speak"),
        }
        assert_eq!(s.queue.len(), 1);
    }

    #[test]
    fn quiet_window_handles_overnight_and_boundaries() {
        let q = QuietHours { enabled: true, start_min: 22 * 60, end_min: 7 * 60 };
        assert!(q.active_at(22 * 60));
        assert!(q.active_at(23 * 60 + 59));
        assert!(q.active_at(0));
        assert!(q.active_at(6 * 60 + 59));
        assert!(!q.active_at(7 * 60));
        assert!(!q.active_at(12 * 60));
        assert!(!q.active_at(21 * 60 + 59));
        let day = QuietHours { enabled: true, start_min: 13 * 60, end_min: 14 * 60 };
        assert!(!day.active_at(12 * 60 + 59));
        assert!(day.active_at(13 * 60));
        assert!(!day.active_at(14 * 60));
        assert!(!QuietHours { enabled: false, ..q }.active_at(23 * 60));
        assert!(
            !QuietHours { enabled: true, start_min: 600, end_min: 600 }.active_at(600),
            "起止相同视为未启用，避免误设成全天静音"
        );
    }

    #[test]
    fn policy_master_switch_and_test_scene() {
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        let mut s = Scheduler::default(); // 默认关闭（保持既有行为不变）
        let r = s.evaluate_at(req("n", Priority::P1, 1_000), &env, 12 * 60);
        assert_eq!(r.decision, Decision::Drop);
        assert_eq!(r.reason, "announcements_disabled");
        assert!(r.actions.is_empty());
        // 设置页试听（scene=test）是用户显式动作，不受自动播报总开关影响。
        let mut t = req("t", Priority::P0, 1_000);
        t.scene = "test".into();
        let rt = s.evaluate_at(t, &env, 12 * 60);
        assert_eq!(rt.decision, Decision::Speak);
        assert!(!rt.visual_required);
    }

    #[test]
    fn policy_preset_filters_lower_priorities_but_not_p0() {
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        let mut cfg = PolicyConfig::permissive();
        cfg.preset = Preset::Severe;
        let mut s = open_scheduler(0, 0);
        s.config = cfg.clone();
        assert_eq!(s.evaluate_at(req("p1", Priority::P1, 1_000), &env, 600).reason, "preset_filtered");
        assert_eq!(s.evaluate_at(req("p2", Priority::P2, 1_000), &env, 600).reason, "preset_filtered");
        let r0 = s.evaluate_at(req("p0", Priority::P0, 1_000), &env, 600);
        assert_eq!(r0.decision, Decision::Speak);
        s.current = None;
        cfg.preset = Preset::Important;
        s.config = cfg;
        let r1 = s.evaluate_at(req("p1b", Priority::P1, 1_100), &env, 600);
        assert_eq!(r1.decision, Decision::Speak);
        let r2 = s.evaluate_at(req("p2b", Priority::P2, 1_100), &env, 600);
        assert_eq!(r2.reason, "preset_filtered");
    }

    #[test]
    fn policy_scene_switch_filters_only_that_scene() {
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        let mut cfg = PolicyConfig::permissive();
        cfg.scenes.task = false;
        let mut s = open_scheduler(0, 0);
        s.config = cfg.clone();
        let mut task = req("task", Priority::P1, 1_000);
        task.scene = "task".into();
        let r = s.evaluate_at(task.clone(), &env, 600);
        assert_eq!(r.decision, Decision::Drop);
        assert_eq!(r.reason, "scene_disabled");
        let mut live = req("live", Priority::P2, 1_000);
        live.scene = "live".into();
        assert_eq!(s.evaluate_at(live, &env, 600).decision, Decision::Speak);
        s.current = None;
        // P0 不受场景开关限制；未知/空场景按 system 处理。
        task.priority = Priority::P0;
        task.request_id = "task-p0".into();
        assert_eq!(s.evaluate_at(task, &env, 600).decision, Decision::Speak);
        s.current = None;
        let mut unknown = req("u", Priority::P1, 1_000);
        unknown.scene = String::new();
        assert_eq!(normalize_scene(""), "system");
        cfg.scenes.system = false;
        s.config = cfg;
        assert_eq!(s.evaluate_at(unknown, &env, 600).reason, "scene_disabled");
    }

    #[test]
    fn policy_quiet_hours_drops_normal_and_marks_p0_visual() {
        let env = FakeEnv { now: 1_000, speaking: false, available: true };
        let mut cfg = PolicyConfig::permissive();
        cfg.quiet_hours = QuietHours { enabled: true, start_min: 22 * 60, end_min: 7 * 60 };
        let mut s = open_scheduler(0, 0);
        s.config = cfg.clone();
        assert_eq!(s.evaluate_at(req("p1", Priority::P1, 1_000), &env, 23 * 60).reason, "quiet_hours");
        assert_eq!(s.evaluate_at(req("p2", Priority::P2, 1_000), &env, 23 * 60).reason, "quiet_hours");
        let r0 = s.evaluate_at(req("p0", Priority::P0, 1_000), &env, 23 * 60);
        assert_eq!(r0.decision, Decision::Speak);
        assert!(r0.visual_required, "免打扰期间 P0 仍发声但需保留视觉提示");
        // 非免打扰时段 P1 正常放行且不要求视觉；P0 严重故障白天也要保留 OSD（§5.2.3）。
        let mut s3 = open_scheduler(0, 0);
        s3.config = PolicyConfig::permissive();
        let p0 = s3.evaluate_at(req("p0-day", Priority::P0, 1_000), &env, 12 * 60);
        assert_eq!(p0.decision, Decision::Speak);
        assert!(p0.visual_required, "P0 白天同样必须保留视觉提示");
        // 非免打扰时段恢复正常。
        let mut s2 = open_scheduler(0, 0);
        s2.config = cfg;
        let r = s2.evaluate_at(req("p1b", Priority::P1, 1_000), &env, 12 * 60);
        assert_eq!(r.decision, Decision::Speak);
        assert!(!r.visual_required);
    }

    #[test]
    fn config_change_prunes_disallowed_queue_and_drain_skips_blocked() {
        let mut s = open_scheduler(0, 0);
        s.config = PolicyConfig::permissive();
        // 正在发声时入队两条：P1（task）与 P2（live）。
        let env = FakeEnv { now: 1_000, speaking: true, available: true };
        let mut a = req("task", Priority::P1, 1_000);
        a.scene = "task".into();
        let mut b = req("live", Priority::P2, 1_000);
        b.scene = "live".into();
        s.evaluate_at(a, &env, 600);
        s.evaluate_at(b, &env, 600);
        assert_eq!(s.queue.len(), 2);
        // 关闭 task 场景：重新应用配置后，队列里不再放行的 P1 被剔除，live 的 P2 保留。
        let mut cfg2 = PolicyConfig::permissive();
        cfg2.scenes.task = false;
        s.config = cfg2;
        s.current = None;
        assert_eq!(s.prune_disallowed(600), 1);
        assert_eq!(s.queue.len(), 1);
        assert_eq!(s.queue[0].scene, "live");
        // drain_next 出队时按当前策略复核：总开关关闭后直接剔除并记原因。
        s.queue.clear();
        let mut blocked = req("blocked", Priority::P1, 1_000);
        blocked.scene = "task".into();
        s.queue.push(blocked);
        s.config = PolicyConfig::default();
        assert!(s.drain_next(1_000).is_none());
        assert!(s.queue.is_empty());
        assert!(s.recent_errors.iter().any(|e| e.contains("announcements_disabled")));
    }

    #[test]
    fn config_parses_settings_defaults_and_rejects_garbage() {
        let d = PolicyConfig::from_announcements(&json!({}));
        assert!(!d.enabled);
        assert_eq!(d.preset, Preset::Important);
        assert!(d.scenes.task && d.scenes.playback && d.scenes.live && d.scenes.system);
        assert!(!d.quiet_hours.enabled);
        assert_eq!((d.quiet_hours.start_min, d.quiet_hours.end_min), (22 * 60, 7 * 60));
        assert_eq!(d.voice, "default");
        assert_eq!(d.rate, 1.0);
        assert_eq!(d.volume, tts::DEFAULT_VOLUME);
        let parsed = PolicyConfig::from_announcements(&json!({
            "enabled": true,
            "preset": "severe",
            "scenes": { "task": false, "playback": true, "live": false, "system": true },
            "quietHours": { "enabled": true, "start": "23:30", "end": "06:15" },
            "voice": "Microsoft Huihui Desktop",
            "rate": 1.25,
            "volume": 65
        }));
        assert!(parsed.enabled);
        assert_eq!(parsed.preset, Preset::Severe);
        assert!(!parsed.scenes.task && parsed.scenes.system && !parsed.scenes.live);
        assert_eq!(
            (parsed.quiet_hours.start_min, parsed.quiet_hours.end_min),
            (23 * 60 + 30, 6 * 60 + 15)
        );
        assert!(parsed.quiet_hours.active_at(0));
        assert_eq!(parsed.voice, "Microsoft Huihui Desktop");
        assert_eq!(parsed.rate, 1.25);
        assert_eq!(parsed.volume, 65);
        // 非法时间/预设回默认，不整份作废；音色/语速/音量越界钳制。
        let bad = PolicyConfig::from_announcements(&json!({
            "enabled": true,
            "preset": "nonsense",
            "quietHours": { "enabled": true, "start": "25:99", "end": "oops" },
            "voice": "   ",
            "rate": 9.0,
            "volume": 999
        }));
        assert_eq!(bad.preset, Preset::Important);
        assert_eq!((bad.quiet_hours.start_min, bad.quiet_hours.end_min), (22 * 60, 7 * 60));
        assert_eq!(bad.voice, "default");
        assert_eq!(bad.rate, 2.0);
        assert_eq!(bad.volume, 100);
        assert!(parse_clock("07:00") == Some(420) && parse_clock("24:00").is_none());
    }

    #[test]
    fn actions_carry_configured_voice_rate_and_volume() {
        let mut cfg = PolicyConfig::permissive();
        cfg.voice = "Microsoft Huihui Desktop".into();
        cfg.rate = 1.25;
        cfg.volume = 65;
        let mut s = Scheduler::new(1, 1);
        s.config = cfg;
        let actions = s.make_actions(&req("cfg", Priority::P1, 1_000));
        let got = actions.iter().find_map(|a| match a {
            Action::Speak { rate, voice, volume, .. } => Some((*rate, voice.clone(), *volume)),
            _ => None,
        });
        assert_eq!(got, Some((1.25, "Microsoft Huihui Desktop".to_string(), 65)));
    }

    #[test]
    fn visual_required_p0_builds_osd_event_payload() {
        let r = req("p0-visual", Priority::P0, 1_000);
        let res = json!({ "decision": "speak", "reason": "quiet_hours", "visualRequired": true });
        let p = visual_event_payload(&r, &res).expect("免打扰 P0 必须派发视觉提示");
        assert_eq!(p["priority"], "P0");
        assert_eq!(p["source"], "alarm");
        assert_eq!(p["scene"], "live");
        assert_eq!(p["eventKey"], "p0-visual");
        assert_eq!(p["text"], "测试通知");
        assert_eq!(p["reason"], "quiet_hours");
        assert!(
            visual_event_payload(&r, &json!({ "visualRequired": false })).is_none(),
            "非 visualRequired 不派发 OSD"
        );
    }
}
