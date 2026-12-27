//! 批 5 / D5：声音翻译的**定稿队列**与 **ducking 四态**（修 F15）。
//!
//! §10.5 的硬约束：语音一旦播出无法回改，所以 partial / 草稿只走字幕路，绝不合成语音
//! （Google re-translation 的闪烁在音频上是灾难）。本模块是唯一的「声音路」出口：
//!
//! - **只接 `final:true` 段**，且只接已经译出中文的定稿（`live_bilingual` 在 `flush`
//!   回填译文后提交，D6 唯一编排者）；草稿、旧代次、重复 seq、degraded 一律拒收。
//! - **单句合成队列**：上限 3 句（§10.5 建议 2–3），超限丢最旧，保证「说最近的话」。
//! - **ducking 显式四态**：`idle → duck(记原音量) → speaking → restore`；
//!   异常 / 换台 / `tts_stop` / worker 退出一律 `restore()`，绝不把音量永久压低。
//! - 合成**不在 `host_command` 同步路径**：命令只入队，独立 worker 按 80ms 节拍驱动。
//!
//! 复用既有积木，不新造平台能力：朗读走 `tts.rs`（SAPI / `reap_locked` 轮询 /
//! `tts_stop`），原声压低走 `player::command({"action":"volume"})` 与 `player::info()`
//! 的音量快照。内核 seam / manifest / 内核单测零改动。
//!
//! 两条可注入 seam 让纯策略层零 IO 可测：`Speaker`（是否在念 / 起念 / 停念）与
//! `VolumeControl`（当前音量 / 设音量）。生产实现分别是 `SapiSpeaker` 与 `PlayerVolume`。

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tauri::AppHandle;

use crate::{live_bilingual, live_state, player, tts};

// ---------------------------------------------------------------------------
// 参数表（§10.5：集中一处，不散落在代码里）
// ---------------------------------------------------------------------------

/// TTS 队列上限：§10.5 建议 2–3 句，超限丢最旧（说最近的话）。
pub const QUEUE_CAP: usize = 3;
/// 原声保留比例：ducking 到 20–30%，默认 25%。
pub const DUCK_PCT: i32 = 25;
/// 原音量极低时不降到 0，避免「ducking 后等于静音」。
pub const DUCK_FLOOR: i32 = 5;
/// 单句合成上限：过长先压缩译文再合成（§10.5 第 2 条），不直接截断到半个词。
pub const MAX_CUE_CHARS: usize = 400;
/// 同传语速可放宽到 1.0–1.3×（VideoLingo 配音上限 1.08×，同传更宽）。
pub const DEFAULT_RATE: f32 = 1.15;
/// 已提交 seq 去重窗口（有界，避免长直播常驻增长）。
const SEEN_CAP: usize = 256;
/// worker 轮询节拍：与 `tts.rs::reap_locked` 的收割方式一致。
const POLL: Duration = Duration::from_millis(80);

// ---------------------------------------------------------------------------
// 可注入的两条 seam（单测不联网、不起 SAPI、不碰 mpv）
// ---------------------------------------------------------------------------

/// 发声侧：`speaking()` 对应 `tts.rs::reap_locked` 轮询，`stop()` 对应 `tts_stop`。
pub trait Speaker: Send + Sync {
    fn speaking(&self) -> bool;
    fn speak(&self, text: &str, rate: f32, voice: &str) -> Result<(), String>;
    fn stop(&self) -> bool;
}

/// 原声侧：`current()` 来自 `player::info()` 的 10Hz 快照；`set()` 走 mpv IPC。
pub trait VolumeControl: Send + Sync {
    fn current(&self) -> Option<i32>;
    fn set(&self, v: i32) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechItem {
    pub gen: u64,
    pub seq: u64,
    pub text: String,
}

/// D5 的显式四态。`Restore` 是可观测的过渡态：`tick` 中执行恢复后立即回 `Idle`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Duck,
    Speaking,
    Restore,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Duck => "duck",
            Phase::Speaking => "speaking",
            Phase::Restore => "restore",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueStats {
    /// 入队成功的定稿句数。
    pub accepted: u64,
    /// `is_final=false` 的草稿被拒（§10.5 第 1 条的核心门禁）。
    pub drafts: u64,
    /// 旧代次被拒。
    pub stale: u64,
    /// 同 seq 重复提交被拒（定稿不回改）。
    pub duplicates: u64,
    /// 空文本被拒。
    pub empty: u64,
    /// 队列满丢最旧的句数。
    pub dropped: u64,
    /// 超长译文被压缩的句数。
    pub compressed: u64,
    /// 真正起念的句数。
    pub spoken: u64,
    pub ducks: u64,
    pub restores: u64,
    /// restore 时发现音量被用户/其它组件改过，主动不覆盖的次数。
    pub guarded: u64,
    pub errors: u64,
    pub stops: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submit {
    Accepted,
    Draft,
    Stale,
    Duplicate,
    Empty,
    Closed,
}

impl Submit {
    pub fn as_str(self) -> &'static str {
        match self {
            Submit::Accepted => "accepted",
            Submit::Draft => "draft",
            Submit::Stale => "stale",
            Submit::Duplicate => "duplicate",
            Submit::Empty => "empty",
            Submit::Closed => "closed",
        }
    }
}

/// `tick` 的可见动作，供单测断言四态与恢复。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Duck {
        from: i32,
        to: i32,
    },
    Speak {
        seq: u64,
    },
    Restore {
        to: i32,
    },
    /// 无播放器 / 无需 duck：仍念译文，但不改音量（不留下待恢复状态）。
    SkippedDuck,
    Error {
        stage: &'static str,
    },
    Stopped,
}

// ---------------------------------------------------------------------------
// 纯策略层：定稿门禁 + 有界队列 + ducking 四态
// ---------------------------------------------------------------------------

/// mpv 音量档位 → 输出增益（dB，相对 `volume=100`）实测标定表。
///
/// 数据来自 2026-12-24 0.6.81 WASAPI 回环连续实测（440 Hz 测试音，Realtek 端点，48 kHz；
/// 采样点锚定、逐档稳定 0.7 s 后取 1.5 s RMS，两轮取均值，80 档绝对电平 −24.5 dBFS）：
/// mpv 的音量刻度是陡峭非线性的——80→25 实际掉约 −50 dB（听感等于伴奏消失），
/// 50 档已约 −24.5 dB，而不是线性百分比直觉的 −6 dB。0.6.78 的旧表把 50 档估浅了
/// 约 5 dB、25 档估浅了约 16 dB，故按本轮实测重标。ducking 必须按目标衰减 dB 反算 mpv
/// 档位：保留 25% 振幅 = −12.04 dB，基线 80 → mpv 56 档（实测约 −12.4 dB）。
pub const MPV_GAIN_TABLE: &[(i32, f32)] = &[
    (25, -57.74),
    (30, -51.02),
    (40, -36.01),
    (50, -24.50),
    (60, -18.11),
    (70, -11.97),
    (80, -8.11),
    (90, -5.28),
    (100, 0.0),
];

/// 查 mpv 档位对应增益（dB）：表内按 `ln(volume)` 线性插值，表外沿端点斜率外推。
pub fn mpv_gain_db(volume: i32) -> f32 {
    let v = volume.max(1) as f32;
    let pts = MPV_GAIN_TABLE;
    if v <= pts[0].0 as f32 {
        let (v0, db0) = (pts[0].0 as f32, pts[0].1);
        let (v1, db1) = (pts[1].0 as f32, pts[1].1);
        let slope = (db1 - db0) / (v1.ln() - v0.ln());
        return db0 + slope * (v.ln() - v0.ln());
    }
    let last = pts[pts.len() - 1];
    if v >= last.0 as f32 {
        // >100：mpv 允许到 130 的增益未逐点标定，按 80→100 段斜率平推。
        let prev = pts[pts.len() - 2];
        let slope = (last.1 - prev.1) / ((last.0 as f32).ln() - (prev.0 as f32).ln());
        return last.1 + slope * (v.ln() - (last.0 as f32).ln());
    }
    for w in pts.windows(2) {
        let (v0, db0) = (w[0].0 as f32, w[0].1);
        let (v1, db1) = (w[1].0 as f32, w[1].1);
        if v >= v0 && v <= v1 {
            let f = (v.ln() - v0.ln()) / (v1.ln() - v0.ln());
            return db0 + (db1 - db0) * f;
        }
    }
    last.1
}

/// 反查：在 `[floor, ceiling]` 内取增益最接近 `target_db` 的 mpv 档位。
pub fn volume_for_gain_db(target_db: f32, floor: i32, ceiling: i32) -> i32 {
    let lo = floor.clamp(1, 130);
    let hi = ceiling.clamp(lo, 130);
    if !target_db.is_finite() || target_db >= mpv_gain_db(hi) {
        return hi;
    }
    if target_db <= mpv_gain_db(lo) {
        return lo;
    }
    let mut a = lo;
    let mut b = hi;
    while a < b {
        let mid = (a + b) / 2;
        if mpv_gain_db(mid) < target_db {
            a = mid + 1;
        } else {
            b = mid;
        }
    }
    if a > lo && (mpv_gain_db(a - 1) - target_db).abs() < (mpv_gain_db(a) - target_db).abs() {
        a - 1
    } else {
        a
    }
}

/// 保留振幅 `pct`% 对应的目标衰减（dB）：25% → 12.04 dB；0% 按 1% 封顶 40 dB。
pub fn duck_attenuation_db(pct: i32) -> f32 {
    let p = pct.clamp(1, 100) as f32;
    -20.0 * (p / 100.0).log10()
}

/// ducking 目标音量：把「保留原振幅 `pct`%」换算成目标衰减 dB，再按 mpv 实测增益曲线
/// 反算档位（不高于原音量、不低于 `DUCK_FLOOR`）。默认 pct=25、base=80 → 约 −12 dB → mpv 56。
pub fn duck_target(current: i32, pct: i32) -> i32 {
    let v = current.max(0);
    if v == 0 {
        return 0;
    }
    let p = pct.clamp(0, 100);
    if p >= 100 {
        return v;
    }
    let floor = DUCK_FLOOR.min(v);
    let want_db = mpv_gain_db(v) - duck_attenuation_db(p);
    if mpv_gain_db(floor) > want_db {
        return floor;
    }
    // 档位越高增益越大：二分找「增益不超过 want_db」的最高档位（压得刚好不超目标）。
    let mut lo = floor;
    let mut hi = v;
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if mpv_gain_db(mid) <= want_db {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo.clamp(floor, v)
}

/// 超长译文压缩：优先在最后一个句末/分句标点处收口，否则按字符硬截。
/// 只用于 TTS 文本，字幕路仍显示完整译文。
pub fn compress_cue(text: &str) -> (String, bool) {
    let n = text.chars().count();
    if n <= MAX_CUE_CHARS {
        return (text.to_string(), false);
    }
    let mut end = 0usize;
    // (已扫描字符数, 字节尾)：`char_indices` 的 i 是字节偏移，不能与字符上限直接比。
    let mut last_break: Option<(usize, usize)> = None;
    for (count, (i, ch)) in text.char_indices().enumerate() {
        if count >= MAX_CUE_CHARS {
            break;
        }
        end = i + ch.len_utf8();
        if matches!(
            ch,
            '。' | '！' | '？' | '.' | '!' | '?' | '；' | ';' | '，' | ','
        ) {
            last_break = Some((count + 1, end));
        }
    }
    let cut = last_break
        .filter(|(c, _)| *c >= MAX_CUE_CHARS / 2)
        .map(|(_, e)| e)
        .unwrap_or(end);
    (text[..cut].trim().to_string(), true)
}

pub struct TtsQueue<V: VolumeControl, S: Speaker> {
    pub volume: V,
    pub speaker: S,
    /// 与 `live_state::LIVE_GEN` 对齐的代次；由 `start` 注入，不自行 bump（D1）。
    pub gen: u64,
    pub cap: usize,
    pub duck_pct: i32,
    pub rate: f32,
    pub voice: String,
    pub phase: Phase,
    /// duck 前记下的原音量；`None` = 无播放器 / 无需 duck，restore 时不写音量。
    pub saved: Option<i32>,
    /// 本次 duck 实际设下的目标值，用于 restore 前的「外部改过音量」判定。
    pub duck_target_value: Option<i32>,
    pub queue: VecDeque<SpeechItem>,
    /// 有界 seq 去重：定稿不回改，同 seq 第二次提交直接丢。
    pub seen: VecDeque<u64>,
    pub stats: QueueStats,
}

impl<V: VolumeControl, S: Speaker> TtsQueue<V, S> {
    pub fn new(volume: V, speaker: S, gen: u64) -> Self {
        TtsQueue {
            volume,
            speaker,
            gen,
            cap: QUEUE_CAP,
            duck_pct: DUCK_PCT,
            rate: DEFAULT_RATE,
            voice: "default".into(),
            phase: Phase::Idle,
            saved: None,
            duck_target_value: None,
            queue: VecDeque::new(),
            seen: VecDeque::new(),
            stats: QueueStats::default(),
        }
    }

    /// **唯一入队口（D5）**：非 final 段绝不入队；旧代次 / 重复 seq / 空文本一律拒。
    /// 只比较 `self.gen`（纯策略可注入任意值），全局 `gen_matches` 校验放在宿主入口。
    pub fn submit(&mut self, gen: u64, seq: u64, is_final: bool, text: &str) -> Submit {
        if !is_final {
            self.stats.drafts += 1;
            return Submit::Draft;
        }
        if gen != self.gen {
            self.stats.stale += 1;
            return Submit::Stale;
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.stats.empty += 1;
            return Submit::Empty;
        }
        if self.seen.contains(&seq) {
            self.stats.duplicates += 1;
            return Submit::Duplicate;
        }
        let (cue, compressed) = compress_cue(trimmed);
        if cue.is_empty() {
            self.stats.empty += 1;
            return Submit::Empty;
        }
        if compressed {
            self.stats.compressed += 1;
        }
        while self.queue.len() >= self.cap.max(1) {
            self.queue.pop_front();
            self.stats.dropped += 1;
        }
        self.seen.push_back(seq);
        while self.seen.len() > SEEN_CAP {
            self.seen.pop_front();
        }
        self.queue.push_back(SpeechItem {
            gen,
            seq,
            text: cue,
        });
        self.stats.accepted += 1;
        Submit::Accepted
    }

    /// 恢复原音量并回到 `Idle`。带 guard：若 duck 期间用户/其它组件改过音量，
    /// 说明当前值是用户意图，绝不覆盖（只清态、计 `guarded`）。
    pub fn restore(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some(saved) = self.saved.take() {
            let changed_externally = self
                .duck_target_value
                .and_then(|t| self.volume.current().map(|cur| cur != t))
                .unwrap_or(false);
            if changed_externally {
                self.stats.guarded += 1;
            } else {
                match self.volume.set(saved) {
                    Ok(()) => {
                        self.stats.restores += 1;
                        out.push(Action::Restore { to: saved });
                    }
                    Err(_) => {
                        self.stats.errors += 1;
                        out.push(Action::Error { stage: "restore" });
                    }
                }
            }
        }
        self.duck_target_value = None;
        self.phase = Phase::Idle;
        out
    }

    /// 异常 / 换台 / `tts_stop` / worker 退出的统一收尾：清队列、停当前朗读、强制 restore。
    pub fn stop(&mut self) -> Vec<Action> {
        self.queue.clear();
        self.seen.clear();
        let _ = self.speaker.stop();
        let mut out = self.restore();
        self.phase = Phase::Idle;
        self.stats.stops += 1;
        out.push(Action::Stopped);
        out
    }

    fn begin_duck(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        match self.volume.current() {
            Some(cur) => {
                let to = duck_target(cur, self.duck_pct);
                if to < cur {
                    match self.volume.set(to) {
                        Ok(()) => {
                            self.saved = Some(cur);
                            self.duck_target_value = Some(to);
                            self.stats.ducks += 1;
                            out.push(Action::Duck { from: cur, to });
                        }
                        Err(_) => {
                            self.stats.errors += 1;
                            out.push(Action::Error { stage: "duck" });
                            out.push(Action::SkippedDuck);
                        }
                    }
                } else {
                    out.push(Action::SkippedDuck);
                }
            }
            None => out.push(Action::SkippedDuck),
        }
        self.phase = Phase::Duck;
        out
    }

    /// 一次状态机推进（worker 每 80ms 调一次）。不阻塞、不在命令同步路径上合成。
    pub fn tick(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        match self.phase {
            Phase::Idle => {
                if !self.queue.is_empty() {
                    out.extend(self.begin_duck());
                }
            }
            Phase::Duck => {
                if let Some(item) = self.queue.pop_front() {
                    match self.speaker.speak(&item.text, self.rate, &self.voice) {
                        Ok(()) => {
                            self.stats.spoken += 1;
                            self.phase = Phase::Speaking;
                            out.push(Action::Speak { seq: item.seq });
                        }
                        Err(_) => {
                            self.stats.errors += 1;
                            out.push(Action::Error { stage: "speak" });
                            self.phase = Phase::Restore;
                        }
                    }
                } else {
                    // 队列被 stop 清空：立即走恢复，不空转在 duck 态。
                    self.phase = Phase::Restore;
                }
            }
            Phase::Speaking => {
                // 复用 `tts.rs::reap_locked` 的轮询结果（SapiSpeaker::speaking）。
                if !self.speaker.speaking() {
                    self.phase = Phase::Restore;
                }
            }
            Phase::Restore => {
                out.extend(self.restore());
            }
        }
        out
    }

    pub fn status_json(&self) -> Value {
        json!({
            "gen": self.gen,
            "phase": self.phase.as_str(),
            "queueCap": self.cap,
            "queueLen": self.queue.len(),
            "duckPct": self.duck_pct,
            "duckFloor": DUCK_FLOOR,
            "savedVolume": self.saved,
            "duckVolume": self.duck_target_value,
            "rate": self.rate,
            "voice": self.voice,
            "speaking": self.speaker.speaking(),
            "accepted": self.stats.accepted,
            "drafts": self.stats.drafts,
            "stale": self.stats.stale,
            "duplicates": self.stats.duplicates,
            "empty": self.stats.empty,
            "dropped": self.stats.dropped,
            "compressed": self.stats.compressed,
            "spoken": self.stats.spoken,
            "ducks": self.stats.ducks,
            "restores": self.stats.restores,
            "guarded": self.stats.guarded,
            "errors": self.stats.errors,
            "stops": self.stats.stops,
        })
    }
}

// ---------------------------------------------------------------------------
// 生产实现：SAPI 发声 + mpv 音量
// ---------------------------------------------------------------------------

pub struct SapiSpeaker;

impl Speaker for SapiSpeaker {
    fn speaking(&self) -> bool {
        tts::status(&json!({}))
            .ok()
            .and_then(|v| v["speaking"].as_bool())
            .unwrap_or(false)
    }
    fn speak(&self, text: &str, rate: f32, voice: &str) -> Result<(), String> {
        tts::speak(&json!({ "text": text, "rate": rate, "voice": voice })).map(|_| ())
    }
    fn stop(&self) -> bool {
        tts::stop(&json!({}))
            .ok()
            .and_then(|v| v["stopped"].as_bool())
            .unwrap_or(false)
    }
}

/// P0-B：生产音量适配器，写入全部委托唯一 `volume_controller` 租约。
/// `TtsQueue` 内的 `saved`/`duck_target_value` 仅用于纯策略与外部改动判定，
/// 原音量与 `volumeVersion` 的唯一所有权在 `volume_controller::VolumeState`。
pub struct PlayerVolume;

impl VolumeControl for PlayerVolume {
    fn current(&self) -> Option<i32> {
        player::info()["state"]["volume"].as_i64().map(|v| v as i32)
    }
    fn set(&self, v: i32) -> Result<(), String> {
        let cur = player::info()["state"]["volume"].as_i64().map(|x| x as i32);
        if v < cur.unwrap_or(i32::MAX) {
            let res = crate::volume_controller::acquire(&json!({
                "owner": "translation",
                "pct": DUCK_PCT,
            }))?;
            if !res["acquired"].as_bool().unwrap_or(false) {
                return Err(format!("volume_acquire rejected: {}", res["reason"]));
            }
        } else {
            let res = crate::volume_controller::release(&json!({ "owner": "translation" }))?;
            if res["reason"] == "volumeWriteFailed" {
                return Err("volume_release write failed".into());
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 全局作业与宿主命令
// ---------------------------------------------------------------------------

type ProdQueue = TtsQueue<PlayerVolume, SapiSpeaker>;

static QUEUE: OnceLock<Mutex<ProdQueue>> = OnceLock::new();

struct Job {
    stop: Arc<AtomicBool>,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);

/// 配置变更（重启 worker 前的参数）只写在队列里，`status()` 直接读 `status_json()`。
fn configure(q: &mut ProdQueue, gen: u64, args: &Value) {
    q.gen = gen;
    q.rate = args
        .get("rate")
        .and_then(Value::as_f64)
        .map(|v| (v as f32).clamp(0.5, 3.0))
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_RATE);
    q.duck_pct = args
        .get("duckPct")
        .and_then(Value::as_i64)
        .map(|v| (v as i32).clamp(0, 100))
        .unwrap_or(DUCK_PCT);
    q.voice = args
        .get("voice")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".into());
}

/// `tts_queue_start { rate?, duckPct?, voice? }`：起独立 worker，命令本身只做门禁与配置。
/// 前置：`com.acme.tts` 启用 + 直播双轨已开（D6 唯一编排者先就位，否则没有定稿译文）。
pub fn start(app: &AppHandle, args: &Value) -> Result<Value, String> {
    crate::volume_controller::init(app);
    if !fluxhub::shell::host_api::plugin_enabled(tts::PLUGIN_ID) {
        return Err("com.acme.tts 未启用：请先到「插件市场 → 语音朗读」启用".into());
    }
    if live_bilingual::status()["on"] != true {
        return Err("请先开启「直播双轨」：声音翻译只接唯一编排者提交的定稿译文".into());
    }
    let gen = live_state::current_gen();
    if JOB.lock().map(|g| g.is_some()).unwrap_or(false) {
        if let Some(q) = QUEUE.get() {
            if let Ok(mut g) = q.lock() {
                configure(&mut g, gen, args);
            }
        }
        return Ok(status());
    }
    let mut fresh = TtsQueue::new(PlayerVolume, SapiSpeaker, gen);
    configure(&mut fresh, gen, args);
    match QUEUE.set(Mutex::new(fresh)) {
        Ok(()) => {}
        Err(_) => {
            // OnceLock 已被占用（上次 worker 异常但队列对象还在）：复位配置与状态。
            if let Some(q) = QUEUE.get() {
                if let Ok(mut g) = q.lock() {
                    configure(&mut g, gen, args);
                    g.stop();
                }
            }
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut g = JOB
            .lock()
            .map_err(|_| "tts_queue 状态锁已污染".to_string())?;
        *g = Some(Job {
            stop: Arc::clone(&stop),
        });
    }
    let worker_stop = Arc::clone(&stop);
    std::thread::Builder::new()
        .name("fluxhub-tts-queue".into())
        .spawn(move || {
            while !worker_stop.load(Ordering::SeqCst) {
                // 换台兜底：即使漏调 stop，唯一代次一变就立即清队列并恢复音量（F15）。
                if !live_state::gen_matches(gen) {
                    if let Some(q) = QUEUE.get() {
                        if let Ok(mut g) = q.lock() {
                            g.stop();
                        }
                    }
                    break;
                }
                if let Some(q) = QUEUE.get() {
                    if let Ok(mut g) = q.lock() {
                        g.tick();
                    }
                }
                std::thread::sleep(POLL);
            }
            if let Some(q) = QUEUE.get() {
                if let Ok(mut g) = q.lock() {
                    g.stop();
                }
            }
        })
        .map_err(|e| format!("启动声音翻译 worker 失败：{e}"))?;
    fluxhub::elog!("[tts_queue] start gen={gen} cap={QUEUE_CAP} duck={DUCK_PCT}%");
    Ok(status())
}

/// 停播 / 换台 / `tts_stop` 的统一收尾：清队列 + 停当前朗读 + 强制恢复原音量。
/// **不 bump 代次**（D1：`live_bilingual::stop` 才是换台的唯一 bump 点）。
pub fn stop() -> Result<Value, String> {
    let job = JOB
        .lock()
        .map_err(|_| "tts_queue 状态锁已污染".to_string())?
        .take();
    if let Some(j) = job {
        j.stop.store(true, Ordering::SeqCst);
    }
    if let Some(q) = QUEUE.get() {
        if let Ok(mut g) = q.lock() {
            g.stop();
        }
    }
    Ok(status())
}

/// 轻量恢复：只把音量恢复、清 duck 态，不动 worker 与队列（供 `tts_stop` 之外的调用方）。
pub fn restore() {
    if let Some(q) = QUEUE.get() {
        if let Ok(mut g) = q.lock() {
            g.restore();
        }
    }
}

/// `tts_queue_submit { seq, text, final? }`：宿主运维/验收注入口。
/// 正式路径是 `live_bilingual::flush` 回填译文后经 `QueueVoice` 直接调本函数。
pub fn submit_final(gen: u64, seq: u64, is_final: bool, text: &str) -> Value {
    if !live_state::gen_matches(gen) {
        // 换台后旧编排者的在途提交：立即恢复 ducking 音量，不等 worker 轮询（F15）。
        restore();
        return json!({ "accepted": false, "reason": "stale", "gen": live_state::current_gen() });
    }
    let r = QUEUE
        .get()
        .and_then(|q| {
            q.lock()
                .ok()
                .map(|mut g| g.submit(gen, seq, is_final, text))
        })
        .unwrap_or(Submit::Closed);
    json!({
        "accepted": r == Submit::Accepted,
        "reason": r.as_str(),
        "gen": gen,
        "seq": seq,
        "queueLen": QUEUE.get().and_then(|q| q.lock().ok().map(|g| g.queue.len())).unwrap_or(0),
    })
}

pub fn status() -> Value {
    let on = JOB.lock().map(|g| g.is_some()).unwrap_or(false);
    let mut v = QUEUE
        .get()
        .and_then(|q| q.lock().ok().map(|g| g.status_json()))
        .unwrap_or_else(|| json!({ "phase": "idle", "queueLen": 0, "queueCap": QUEUE_CAP }));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("on".into(), json!(on));
        obj.insert("pluginId".into(), json!(tts::PLUGIN_ID));
        obj.insert("engine".into(), json!(tts::ENGINE));
        obj.insert(
            "volumeVersion".into(),
            json!(crate::volume_controller::current_version()),
        );
        obj.insert(
            "volumeOwner".into(),
            crate::volume_controller::status()["owner"].clone(),
        );
        obj.insert("contentSessionId".into(), Value::Null);
    }
    v
}

/// `RunEvent::Exit` 收尾：先停队列并恢复音量，再让 `tts::shutdown()` 杀 SAPI 子进程。
pub fn shutdown() {
    let _ = stop();
}

// ---------------------------------------------------------------------------
// 单测：定稿门禁 / 背压 / 四态 / 异常恢复 / 去重压缩
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI32;

    struct FakeVolume {
        cur: AtomicI32,
        sets: Mutex<Vec<i32>>,
        available: bool,
        fail: bool,
    }
    impl FakeVolume {
        fn new(v: i32) -> Self {
            FakeVolume {
                cur: AtomicI32::new(v),
                sets: Mutex::new(Vec::new()),
                available: true,
                fail: false,
            }
        }
    }
    impl VolumeControl for FakeVolume {
        fn current(&self) -> Option<i32> {
            if self.available {
                Some(self.cur.load(Ordering::SeqCst))
            } else {
                None
            }
        }
        fn set(&self, v: i32) -> Result<(), String> {
            if self.fail {
                return Err("mock volume failure".into());
            }
            self.sets.lock().unwrap().push(v);
            self.cur.store(v, Ordering::SeqCst);
            Ok(())
        }
    }
    struct FakeSpeaker {
        speaking: AtomicBool,
        spoken: Mutex<Vec<String>>,
        stops: Mutex<usize>,
        fail: bool,
    }
    impl FakeSpeaker {
        fn new() -> Self {
            FakeSpeaker {
                speaking: AtomicBool::new(false),
                spoken: Mutex::new(Vec::new()),
                stops: Mutex::new(0),
                fail: false,
            }
        }
    }
    impl Speaker for FakeSpeaker {
        fn speaking(&self) -> bool {
            self.speaking.load(Ordering::SeqCst)
        }
        fn speak(&self, text: &str, _rate: f32, _voice: &str) -> Result<(), String> {
            if self.fail {
                return Err("mock speak failure".into());
            }
            self.spoken.lock().unwrap().push(text.to_string());
            self.speaking.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn stop(&self) -> bool {
            *self.stops.lock().unwrap() += 1;
            self.speaking.store(false, Ordering::SeqCst);
            true
        }
    }

    /// 共享观测器：把 seam 包进 Arc 后仍满足 trait bound（与 live_bilingual 同款做法）。
    impl<T: VolumeControl + ?Sized> VolumeControl for Arc<T> {
        fn current(&self) -> Option<i32> {
            (**self).current()
        }
        fn set(&self, v: i32) -> Result<(), String> {
            (**self).set(v)
        }
    }
    impl<T: Speaker + ?Sized> Speaker for Arc<T> {
        fn speaking(&self) -> bool {
            (**self).speaking()
        }
        fn speak(&self, t: &str, r: f32, v: &str) -> Result<(), String> {
            (**self).speak(t, r, v)
        }
        fn stop(&self) -> bool {
            (**self).stop()
        }
    }

    /// 用共享 Arc 造一对 seam，便于测试在 tick 后读回观测值。
    fn queue(
        gen: u64,
    ) -> (
        TtsQueue<Arc<FakeVolume>, Arc<FakeSpeaker>>,
        Arc<FakeVolume>,
        Arc<FakeSpeaker>,
    ) {
        let v = Arc::new(FakeVolume::new(80));
        let s = Arc::new(FakeSpeaker::new());
        (TtsQueue::new(Arc::clone(&v), Arc::clone(&s), gen), v, s)
    }

    fn drain(q: &mut TtsQueue<Arc<FakeVolume>, Arc<FakeSpeaker>>) -> Vec<Action> {
        let mut out = Vec::new();
        for _ in 0..12 {
            out.extend(q.tick());
        }
        out
    }

    #[test]
    fn duck_target_inverts_mpv_curve_by_db_and_never_mutes() {
        // 基线 80 保留 25% 振幅（−12.04 dB）→ mpv 56 档（实测约 −12.4 dB）。
        let t80 = duck_target(80, 25);
        assert_eq!(t80, 56);
        let atten = mpv_gain_db(80) - mpv_gain_db(t80);
        assert!((11.5..=13.0).contains(&atten), "衰减应贴近 12 dB，实际 {atten:.2}");
        // 不同基线都保持约 −12 dB，而不是固定乘 25%。
        for base in [100, 80, 50] {
            let t = duck_target(base, 25);
            let a = mpv_gain_db(base) - mpv_gain_db(t);
            assert!((11.5..=13.0).contains(&a), "base={base} target={t} atten={a:.2}");
            assert!(t < base, "必须低于原音量");
        }
        assert_eq!(duck_target(100, 25), 69);
        assert_eq!(duck_target(50, 25), 39);
        // 保留 50% 振幅 = −6.02 dB。
        let a50 = mpv_gain_db(80) - mpv_gain_db(duck_target(80, 50));
        assert!((5.5..=6.5).contains(&a50), "atten={a50:.2}");
        // 极低音量不低于 floor，也不超过原音量；0% 封顶 40 dB 但绝不静音。
        assert_eq!(duck_target(3, 25), 3);
        assert_eq!(duck_target(10, 25), 7);
        assert!(duck_target(100, 0) >= DUCK_FLOOR);
        assert!(mpv_gain_db(100) - mpv_gain_db(duck_target(100, 0)) <= 40.5);
        assert_eq!(duck_target(100, 100), 100);
        assert_eq!(duck_target(0, 25), 0);
        // 反查：给定 dB 能找回接近的档位（淡入淡出复用同一曲线）。
        assert!((mpv_gain_db(volume_for_gain_db(-19.6, 25, 100)) + 19.6).abs() < 0.8);
    }

    #[test]
    fn compress_cue_prefers_sentence_boundary() {
        let (short, c1) = compress_cue("你好，世界。");
        assert_eq!(short, "你好，世界。");
        assert!(!c1);
        let long = format!("{}。{}", "甲".repeat(380), "乙".repeat(100));
        let (cut, c2) = compress_cue(&long);
        assert!(c2);
        assert!(
            cut.chars().count() <= MAX_CUE_CHARS,
            "压缩后不超限：{}",
            cut.chars().count()
        );
        assert!(cut.ends_with('。'), "优先在句末收口");
        let (hard, c3) = compress_cue(&"字".repeat(MAX_CUE_CHARS + 50));
        assert!(c3);
        assert_eq!(hard.chars().count(), MAX_CUE_CHARS);
    }

    #[test]
    fn only_final_segments_are_accepted() {
        let (mut q, _, s) = queue(7);
        assert_eq!(q.submit(7, 1, false, "草稿"), Submit::Draft);
        assert_eq!(q.submit(7, 2, false, "partial"), Submit::Draft);
        assert_eq!(q.submit(7, 3, true, "定稿译文"), Submit::Accepted);
        assert_eq!(q.stats.drafts, 2, "草稿绝不入队（§10.5 第 1 条）");
        assert_eq!(q.queue.len(), 1);
        drain(&mut q);
        assert_eq!(
            *s.spoken.lock().unwrap(),
            vec!["定稿译文".to_string()],
            "只念定稿"
        );
    }

    #[test]
    fn stale_gen_duplicate_and_empty_are_rejected() {
        let (mut q, _, _) = queue(7);
        assert_eq!(q.submit(6, 1, true, "旧代次"), Submit::Stale);
        assert_eq!(q.submit(7, 1, true, ""), Submit::Empty);
        assert_eq!(q.submit(7, 1, true, "   "), Submit::Empty);
        assert_eq!(q.submit(7, 1, true, "第一句"), Submit::Accepted);
        assert_eq!(
            q.submit(7, 1, true, "回改"),
            Submit::Duplicate,
            "定稿不回改"
        );
        assert_eq!(q.stats.stale, 1);
        assert_eq!(q.stats.empty, 2);
        assert_eq!(q.stats.duplicates, 1);
        assert_eq!(q.queue.len(), 1);
    }

    #[test]
    fn queue_cap_drops_oldest_and_keeps_most_recent() {
        let (mut q, _, _) = queue(1);
        for i in 0..5 {
            assert_eq!(
                q.submit(1, i + 1, true, &format!("句{i}")),
                Submit::Accepted
            );
        }
        assert_eq!(q.queue.len(), QUEUE_CAP);
        assert_eq!(q.stats.dropped, 2);
        let texts: Vec<&str> = q.queue.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(texts, vec!["句2", "句3", "句4"], "说最近的话");
    }

    #[test]
    fn four_phases_idle_duck_speaking_restore() {
        let (mut q, v, s) = queue(1);
        assert_eq!(q.phase, Phase::Idle);
        q.submit(1, 1, true, "第一句译文");
        let a = q.tick();
        assert!(
            a.contains(&Action::Duck { from: 80, to: 56 }),
            "idle → duck 并记原音量 80（按 dB 反算目标 56）"
        );
        assert_eq!(q.phase, Phase::Duck);
        assert_eq!(q.saved, Some(80));
        let b = q.tick();
        assert!(b.contains(&Action::Speak { seq: 1 }), "duck → speaking");
        assert_eq!(q.phase, Phase::Speaking);
        assert!(s.speaking.load(Ordering::SeqCst));
        let c = q.tick();
        assert!(c.is_empty(), "仍在朗读，保持 speaking");
        s.speaking.store(false, Ordering::SeqCst);
        let d = q.tick();
        assert!(d.is_empty(), "speaking → restore 过渡");
        assert_eq!(q.phase, Phase::Restore);
        let e = q.tick();
        assert!(
            e.contains(&Action::Restore { to: 80 }),
            "restore 写回原音量"
        );
        assert_eq!(q.phase, Phase::Idle);
        assert_eq!(q.saved, None);
        assert_eq!(
            *v.sets.lock().unwrap(),
            vec![56, 80],
            "只有降与升两次音量写入"
        );
        assert_eq!(q.stats.ducks, 1);
        assert_eq!(q.stats.restores, 1);
        assert_eq!(q.stats.spoken, 1);
    }

    #[test]
    fn restore_guard_never_overwrites_user_volume_change() {
        let (mut q, v, s) = queue(1);
        q.submit(1, 1, true, "定稿");
        drain_while_speaking(&mut q, &s);
        // duck 期间用户手动把音量从 20 调到 65。
        v.cur.store(65, Ordering::SeqCst);
        s.speaking.store(false, Ordering::SeqCst);
        drain(&mut q);
        assert_eq!(q.stats.guarded, 1, "检测到外部改音量，主动不覆盖");
        assert_eq!(q.stats.restores, 0);
        assert_eq!(v.cur.load(Ordering::SeqCst), 65, "保留用户意图");
        assert_eq!(q.phase, Phase::Idle);
    }

    fn drain_while_speaking(
        q: &mut TtsQueue<Arc<FakeVolume>, Arc<FakeSpeaker>>,
        s: &Arc<FakeSpeaker>,
    ) {
        for _ in 0..4 {
            q.tick();
            if s.speaking.load(Ordering::SeqCst) {
                break;
            }
        }
    }

    #[test]
    fn stop_always_clears_queue_and_restores_even_mid_speech() {
        let (mut q, v, s) = queue(1);
        q.submit(1, 1, true, "第一句");
        drain_while_speaking(&mut q, &s);
        q.submit(1, 2, true, "第二句");
        let out = q.stop();
        assert!(out.contains(&Action::Stopped));
        assert!(
            out.contains(&Action::Restore { to: 80 }),
            "中途停播也强制恢复"
        );
        assert_eq!(q.phase, Phase::Idle);
        assert!(q.queue.is_empty(), "换台清队列，避免旧句串台");
        assert_eq!(v.cur.load(Ordering::SeqCst), 80);
        assert!(!s.speaking.load(Ordering::SeqCst));
        assert_eq!(*s.stops.lock().unwrap(), 1);
        assert_eq!(q.stats.stops, 1);
    }

    #[test]
    fn no_player_means_no_duck_but_still_speaks() {
        let v = Arc::new(FakeVolume {
            cur: AtomicI32::new(0),
            sets: Mutex::new(Vec::new()),
            available: false,
            fail: false,
        });
        let s = Arc::new(FakeSpeaker::new());
        let mut q = TtsQueue::new(Arc::clone(&v), Arc::clone(&s), 1);
        q.submit(1, 1, true, "无播放器也念");
        let out = drain(&mut q);
        assert!(out.contains(&Action::SkippedDuck));
        assert!(
            v.sets.lock().unwrap().is_empty(),
            "绝不写音量、不留待恢复状态"
        );
        assert!(s.spoken.lock().unwrap().len() == 1);
        assert_eq!(q.saved, None);
        s.speaking.store(false, Ordering::SeqCst);
        drain(&mut q);
        assert_eq!(q.phase, Phase::Idle, "念完自然回 idle，无需 restore");
    }

    #[test]
    fn volume_failure_is_counted_and_never_leaves_duck_state() {
        let v = Arc::new(FakeVolume {
            cur: AtomicI32::new(80),
            sets: Mutex::new(Vec::new()),
            available: true,
            fail: true,
        });
        let s = Arc::new(FakeSpeaker::new());
        let mut q = TtsQueue::new(Arc::clone(&v), Arc::clone(&s), 1);
        q.submit(1, 1, true, "异常路径");
        let out = drain(&mut q);
        assert!(out.contains(&Action::Error { stage: "duck" }));
        assert_eq!(q.stats.errors, 1);
        assert_eq!(q.saved, None);
        assert_ne!(q.phase, Phase::Duck, "异常不得停在 duck");
        assert_eq!(v.cur.load(Ordering::SeqCst), 80, "原音量未被改动");
        s.speaking.store(false, Ordering::SeqCst);
        drain(&mut q);
        assert_eq!(q.phase, Phase::Idle, "最终回到 idle，无待恢复状态");
    }

    #[test]
    fn speak_failure_goes_through_restore() {
        let v = Arc::new(FakeVolume::new(80));
        let s = Arc::new(FakeSpeaker {
            speaking: AtomicBool::new(false),
            spoken: Mutex::new(Vec::new()),
            stops: Mutex::new(0),
            fail: true,
        });
        let mut q = TtsQueue::new(Arc::clone(&v), Arc::clone(&s), 1);
        q.submit(1, 1, true, "合成失败");
        let out = drain(&mut q);
        assert!(out.contains(&Action::Error { stage: "speak" }));
        assert!(out.contains(&Action::Restore { to: 80 }), "合成异常也恢复");
        assert_eq!(q.phase, Phase::Idle);
    }

    #[test]
    fn status_json_exposes_observable_four_state_and_counters() {
        let (mut q, _, _) = queue(9);
        q.submit(9, 1, true, "定稿");
        let v = q.status_json();
        assert_eq!(v["phase"], "idle");
        assert_eq!(v["queueCap"], QUEUE_CAP);
        assert_eq!(v["queueLen"], 1);
        assert_eq!(v["accepted"], 1);
        assert_eq!(v["gen"], 9);
        q.tick();
        assert_eq!(q.status_json()["phase"], "duck");
    }

    /// 真机自检：SAPI 可用时 `SapiSpeaker::speaking` 走 `tts.rs::reap_locked` 轮询，
    /// 空闲期必须报 false（不启动子进程、不改系统音量、不依赖扬声器）。
    #[test]
    #[ignore = "真机自检：需要本机 SAPI / com.acme.tts"]
    fn sapi_speaker_reports_idle_through_reap_locked() {
        assert!(!SapiSpeaker.speaking(), "空闲时 reap_locked 轮询应为 false");
        assert_eq!(
            tts::status(&json!({})).unwrap()["engine"],
            json!(tts::ENGINE)
        );
    }
}
