//! 批 1 / D6：直播双轨的**唯一编排者**。
//!
//! 接四条既有链路，不另建状态：
//! - `live_state::segment_bus()`（D1/D2）：内部段事件，绝不 emit 到 `NATIVE_EVENT`；
//! - `backend_router::prod()`（批 2）：缓存 / 场景路由 / 熔断 / 代次隔离；
//! - `player::bilingual_ctx()` 的 mpv IPC 写端（与 `bilingual.rs` 同款，不新增 mpv 命令）；
//! - `engine::emit_live_state()`：`asr.state` / `mt.state` / `live.error` 白名单状态出口。
//!
//! 双轨（§4.1）：原文轨恒真（段到即原子写 ASS + `sub-reload`，毫秒级上屏）；
//! 译文轨攒批 4 句 / 800ms 双触发，增量翻译后回填译文再 reload，再慢也不拖累观感。
//! `bilingual.rs` 的文件/电影状态机保持不动（§4.3 隔离）。
//!
//! C4 `asr_stream` 尚未编码：本批用宿主命令 `live_bilingual_segment` 往 `SegmentBus`
//! 注入 §7.8 契约的段事件，C4 落地后直接换生产者即可，编排者零改动。

use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::AppHandle;

use crate::backend_router::{Choice, RouteRequest, Scene};
use crate::{ai_summary, backend_router, bilingual, engine, live_state, player, tts_queue};

// ---------------------------------------------------------------------------
// 参数默认值（§7.8 表 + §4.2：集中一张表，不散落在代码里）
// ---------------------------------------------------------------------------

/// 攒批句数（首批 4 句，与 `bilingual.rs` 参数一致）。
pub const BATCH_SIZE: usize = 4;
/// 超时触发：冷门时段也必须出译文，不能一直等攒够。
pub const BATCH_TIMEOUT: Duration = Duration::from_millis(800);
/// 滑动上下文窗口（最近 N 句）；`RouterTranslator` 逐句请求，此处只作观测上限。
pub const CONTEXT_WINDOW: usize = 3;
/// 编排者轮询 SegmentBus 的节拍。
const POLL: Duration = Duration::from_millis(40);
/// 独立 ASS 文件：与 `bilingual.rs` 的 `双语字幕.ass` 不互抢 `sub-reload`。
const ASS_FILE_NAME: &str = "直播双语字幕.ass";
const TRACK_TITLE: &str = "FluxHub 直播双语";
/// 活字幕显示槽（「产出即现在」锚定）：段事件自带的是采集起点时间轴，30s 批窗 + 段尾确认
/// 产出时对应音频往往已经播过（mpv 按 time-pos 渲染，过期 cue 永不上屏），所以上屏一律
/// 按「写盘此刻的播放位置」重排显示槽：新句 / 译文回填排队顺显，槽内刷新只换字不动时间。
const SLOT_LEAD_MS: i64 = 200;
const SLOT_GAP_MS: i64 = 120;
const SLOT_KEEP_TAIL_MS: i64 = 400;
const SLOT_MIN_MS: i64 = 1800;
const SLOT_MAX_MS: i64 = 5200;
/// 一次渲染里要新排/重排的句数 ≥ 此值 → 改用紧凑时长（30s 批窗一口气吐多句时不越排越落后）。
const SLOT_DENSE_PENDING: usize = 4;

// ---------------------------------------------------------------------------
// 可注入的四个 seam（单测不联网、不起 mpv、不起 WebView）
// ---------------------------------------------------------------------------

/// 译文轨翻译器：返回与 `texts` 等长，`None` = 该句未译出（degraded，保留原文）。
pub trait Translator: Send + Sync {
    fn translate(&self, texts: &[String], from: &str, to: &str, gen: u64) -> Vec<Option<String>>;
}

/// 注入口：原文轨与译文轨共用；实现方负责 gen 校验 + ASS 原子写 + `sub-reload`。
pub trait Sink: Send + Sync {
    fn render(&self, cues: &[LiveCue], gen: u64) -> Result<(), String>;
}

/// 状态 / 错误出口：只允许 `LIVE_TOPICS` 白名单。
pub trait StateSink: Send + Sync {
    fn emit(&self, topic: &str, payload: Value) -> bool;
}

/// 批 5 / D5：声音路出口。**唯一编排者**在译文回填后把定稿译文交给 TTS 队列；
/// 草稿、degraded（未译出）绝不触达声音路。单测可注入 FakeVoice 断言门禁。
pub trait VoiceSink: Send + Sync {
    fn submit(&self, gen: u64, seq: u64, is_final: bool, text: &str);
}

/// 候选 E：摘要域出口。只接 final 且已译出的定稿译文，默认关闭；
/// 生产由 `start` 注入 `LiveSummarySink`，不自行消费 `SegmentBus`（D6 单消费者）。
pub trait SummarySink: Send + Sync {
    fn push(&self, gen: u64, seq: u64, text: &str);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveCue {
    pub seq: u64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub original: String,
    pub lang: String,
    pub is_final: bool,
    pub translated: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveStats {
    /// 原文轨注入次数（每个到达的段事件一次，恒真）。
    pub original_renders: u64,
    /// 译文轨注入次数（每批一次）。
    pub translation_renders: u64,
    /// 已回填译文的句数。
    pub translated: u64,
    /// 双通道均失败、保留原文的句数。
    pub degraded: u64,
    /// 旧代次被丢弃的段事件数。
    pub discarded: u64,
    /// 注入失败次数（IPC / 写盘）。
    pub sink_errors: u64,
    /// 最近一批实际使用的源语种（`auto` 模式下的检测/多数票结果，供 UI 展示真实方向）。
    pub active_from: String,
}

/// `accept` / `tick` 的可见动作，供单测断言「原文恒真 / 攒批 / 丢弃」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Original { seq: u64 },
    Translated { seqs: Vec<u64>, filled: usize },
    Discarded { seq: u64 },
    SinkError { stage: &'static str },
}

// ---------------------------------------------------------------------------
// 编排者核心（纯决策 + 注入 seam，不含线程 / 全局状态）
// ---------------------------------------------------------------------------

pub struct LiveEngine<T: Translator, S: Sink, E: StateSink> {
    pub translator: T,
    pub sink: S,
    pub events: E,
    pub gen: u64,
    pub batch_size: usize,
    pub batch_timeout: Duration,
    #[cfg_attr(not(test), allow(dead_code))]
    pub context_window: usize,
    pub from: String,
    pub to: String,
    pub cues: Vec<LiveCue>,
    /// 待译 seq 队列；当前句优先：按 `start_ms` 降序，最新句强制首批首位。
    pub pending: Vec<u64>,
    pub first_pending: Option<Instant>,
    pub stats: LiveStats,
    /// 声音路（D5）：默认关闭，生产由 `start` 注入 `QueueVoice`。
    pub voice: Option<Box<dyn VoiceSink>>,
    /// 摘要路（候选 E）：默认关闭，生产由 `start` 注入 `LiveSummarySink`。
    pub summary: Option<Box<dyn SummarySink>>,
}

impl<T: Translator, S: Sink, E: StateSink> LiveEngine<T, S, E> {
    pub fn new(translator: T, sink: S, events: E, gen: u64) -> Self {
        LiveEngine {
            translator,
            sink,
            events,
            gen,
            batch_size: BATCH_SIZE,
            batch_timeout: BATCH_TIMEOUT,
            context_window: CONTEXT_WINDOW,
            from: "en".into(),
            to: "zh".into(),
            cues: Vec::new(),
            pending: Vec::new(),
            first_pending: None,
            stats: LiveStats::default(),
            voice: None,
            summary: None,
        }
    }

    /// 批 5：注入声音路出口（不改变 `new` 签名，既有单测零改动）。
    pub fn with_voice(&mut self, v: Box<dyn VoiceSink>) {
        self.voice = Some(v);
    }

    /// 候选 E：注入摘要路出口（同样不改 `new` 签名）。
    pub fn with_summary(&mut self, s: Box<dyn SummarySink>) {
        self.summary = Some(s);
    }

    fn cue(&self, seq: u64) -> Option<&LiveCue> {
        self.cues.iter().find(|c| c.seq == seq)
    }

    fn cue_mut(&mut self, seq: u64) -> Option<&mut LiveCue> {
        self.cues.iter_mut().find(|c| c.seq == seq)
    }

    /// 原文轨：注入整份 cues。失败只记数、不中断译文轨。
    fn render_original(&mut self) -> Option<Action> {
        match self.sink.render(&self.cues, self.gen) {
            Ok(()) => {
                self.stats.original_renders += 1;
                None
            }
            Err(_) => {
                self.stats.sink_errors += 1;
                Some(Action::SinkError { stage: "original" })
            }
        }
    }

    /// 段事件到达：代次校验 → upsert（同 seq 覆盖）→ 原文轨恒真 → 译文轨入队。
    pub fn accept(&mut self, ev: live_state::SegmentEvent, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if ev.gen != self.gen {
            self.stats.discarded += 1;
            // 换台：在途批次与新段的旧代次一律丢弃，缓冲清空，避免串台。
            self.pending.clear();
            self.first_pending = None;
            out.push(Action::Discarded { seq: ev.seq });
            return out;
        }
        if let Some(c) = self.cue_mut(ev.seq) {
            // partial 覆盖同 seq 草稿；final 定稿后不再回改（§7.8）。
            if !c.is_final {
                c.original = ev.text.clone();
                c.lang = ev.lang.clone();
                c.is_final = ev.is_final;
                c.start_ms = ev.start_ms as i64;
                c.end_ms = ev.end_ms as i64;
            }
        } else {
            self.cues.push(LiveCue {
                seq: ev.seq,
                start_ms: ev.start_ms as i64,
                end_ms: ev.end_ms as i64,
                original: ev.text.clone(),
                lang: ev.lang.clone(),
                is_final: ev.is_final,
                translated: None,
            });
            self.cues.sort_by_key(|c| (c.start_ms, c.seq));
        }
        if let Some(a) = self.render_original() {
            out.push(a);
        }
        out.push(Action::Original { seq: ev.seq });

        // 译文轨：只接 final 且尚无译文的句；当前句（start_ms 最大）排首批首位。
        if ev.is_final
            && self
                .cue(ev.seq)
                .map(|c| c.translated.is_none())
                .unwrap_or(false)
            && !self.pending.contains(&ev.seq)
        {
            self.pending.push(ev.seq);
            if self.first_pending.is_none() {
                self.first_pending = Some(now);
            }
            let starts: std::collections::HashMap<u64, i64> =
                self.cues.iter().map(|c| (c.seq, c.start_ms)).collect();
            let sa = |s: &u64| *starts.get(s).unwrap_or(&0);
            self.pending
                .sort_by(|a, b| sa(b).cmp(&sa(a)).then(b.cmp(a)));
        }
        if self.batch_due(now) {
            out.extend(self.flush(now));
        }
        out
    }

    /// 超时兜底：没有新段事件也必须出译文（§4.2 第 2 条）。
    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        if self.batch_due(now) {
            self.flush(now)
        } else {
            Vec::new()
        }
    }

    /// 本批实际源语种：固定语种直接用；`auto` 时统计本批定稿段语种取多数票
    /// （单段误检不影响整批），段标签缺失时按文本脚本粗判（假名→ja / 谚文→ko /
    /// 汉字→zh / 拉丁→en）；平票取先出现者，仍无法判断则回退 `en`（兼容历史 en→zh）。
    fn batch_from(&self, seqs: &[u64]) -> String {
        if self.from != "auto" {
            return self.from.clone();
        }
        let mut votes: Vec<(String, usize)> = Vec::new();
        for s in seqs {
            if let Some(c) = self.cue(*s) {
                let n = normalize_lang(&c.lang);
                let cand = if n != "auto" {
                    Some(n)
                } else {
                    infer_lang_from_text(&c.original).map(str::to_string)
                };
                if let Some(k) = cand {
                    if let Some(e) = votes.iter_mut().find(|(l, _)| *l == k) {
                        e.1 += 1;
                    } else {
                        votes.push((k, 1));
                    }
                }
            }
        }
        let mut best: Option<(String, usize)> = None;
        for (lang, count) in votes {
            if best.as_ref().map(|(_, n)| count > *n).unwrap_or(true) {
                best = Some((lang, count));
            }
        }
        best.map(|(l, _)| l).unwrap_or_else(|| "en".to_string())
    }

    fn batch_due(&self, now: Instant) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        if self.pending.len() >= self.batch_size {
            return true;
        }
        self.first_pending
            .map(|t| now.saturating_duration_since(t) >= self.batch_timeout)
            .unwrap_or(false)
    }

    /// 取一批 → 翻译 → 回填（None 保留原文）→ 译文轨注入。
    fn flush(&mut self, now: Instant) -> Vec<Action> {
        let n = self.batch_size.min(self.pending.len());
        if n == 0 {
            return Vec::new();
        }
        let seqs: Vec<u64> = self.pending.drain(..n).collect();
        self.first_pending = if self.pending.is_empty() {
            None
        } else {
            Some(now)
        };
        let texts: Vec<String> = seqs
            .iter()
            .map(|s| self.cue(*s).map(|c| c.original.clone()).unwrap_or_default())
            .collect();
        let from = self.batch_from(&seqs);
        let to = self.to.clone();
        self.stats.active_from = from.clone();
        // 源语种与目标一致（例如中文直播译到中文）：不上译轨、不调模型，
        // 保留原文轨即可，避免同一句原文与译文重复两行。
        if from == to {
            self.events.emit(
                "mt.state",
                json!({
                    "phase": "batch", "batch": n, "filled": 0, "degraded": 0, "skipped": n,
                    "from": from, "to": to, "gen": self.gen
                }),
            );
            return vec![Action::Translated { seqs, filled: 0 }];
        }
        let results = self
            .translator
            .translate(&texts, &from, &to, self.gen);
        let mut filled = 0usize;
        for (i, seq) in seqs.iter().enumerate() {
            match results.get(i).cloned().unwrap_or(None) {
                Some(tr) if !tr.trim().is_empty() => {
                    if let Some(c) = self.cue_mut(*seq) {
                        c.translated = Some(tr.clone());
                    }
                    self.stats.translated += 1;
                    filled += 1;
                    // 批 5 / D5：只有 final 段且已译出译文才交声音路；degraded 保留原文、
                    // 绝不合成（§10.5 第 1 条）。`is_final` 恒 true：pending 只收 final 段。
                    if let Some(v) = &self.voice {
                        v.submit(self.gen, *seq, true, &tr);
                    }
                    // 候选 E：同一条 final 定稿译文进摘要窗口；摘要线程不占 mt 桶、
                    // 不写 ASS / 不 reload，零阻塞译文轨（§13.5）。
                    if let Some(s) = &self.summary {
                        s.push(self.gen, *seq, &tr);
                    }
                }
                _ => self.stats.degraded += 1, // 原文轨仍显示原文，稍后新段会再入队重试
            }
        }
        let mut out = Vec::new();
        match self.sink.render(&self.cues, self.gen) {
            Ok(()) => self.stats.translation_renders += 1,
            Err(_) => {
                self.stats.sink_errors += 1;
                out.push(Action::SinkError {
                    stage: "translated",
                });
            }
        }
        self.events.emit(
            "mt.state",
            json!({
                "phase": "batch", "batch": n, "filled": filled, "degraded": n - filled,
                "from": from, "to": to, "gen": self.gen
            }),
        );
        out.push(Action::Translated { seqs, filled });
        out
    }

    /// 滑动上下文：最近 N 句原文，供后续批 3 的 prompt / 术语表使用（本批只观测）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn context(&self) -> Vec<&str> {
        self.cues
            .iter()
            .rev()
            .take(self.context_window)
            .map(|c| c.original.as_str())
            .collect()
    }

    /// 生产循环：由调用方提供接收函数，便于真机与单测共用同一套编排逻辑。
    pub fn run<F>(mut self, mut recv: F, stop: Arc<AtomicBool>, publish: impl Fn(LiveStats))
    where
        F: FnMut(Duration) -> Option<live_state::SegmentEvent>,
    {
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let now = Instant::now();
            if let Some(ev) = recv(POLL) {
                self.accept(ev, now);
            }
            self.tick(now);
            publish(self.stats.clone());
        }
        self.events
            .emit("asr.state", json!({ "phase": "stopped", "gen": self.gen }));
    }
}

// ---------------------------------------------------------------------------
// 生产实现：router / mpv IPC / WebView 白名单
// ---------------------------------------------------------------------------

/// 译文轨翻译器：接 `backend_router`，`choice` 来自应用设置 `app.settings.translation.backend`
/// （§9.4 的「后端可切而 UI 无法选」修复：前端在 `live_bilingual_start` 时传入）。
pub struct RouterTranslator {
    pub choice: Choice,
}

/// 批 5 / D5：把定稿译文交给 `tts_queue`（声音路）。本结构是唯一编排者与
/// 声音队列之间的唯一缝，队列不自行消费 `SegmentBus`，避免两个消费者争抢（D6）。
pub struct QueueVoice;

impl VoiceSink for QueueVoice {
    fn submit(&self, gen: u64, seq: u64, is_final: bool, text: &str) {
        tts_queue::submit_final(gen, seq, is_final, text);
    }
}

/// 候选 E / §13.5：唯一编排者 → 摘要窗口的唯一缝。
pub struct LiveSummarySink;

impl SummarySink for LiveSummarySink {
    fn push(&self, gen: u64, seq: u64, text: &str) {
        let _ = ai_summary::push(gen, seq, text);
    }
}

impl Translator for RouterTranslator {
    fn translate(&self, texts: &[String], from: &str, to: &str, gen: u64) -> Vec<Option<String>> {
        let req = RouteRequest {
            texts: texts.to_vec(),
            from: from.to_string(),
            to: to.to_string(),
            scene: Scene::Live,
            choice: self.choice,
            gen,
        };
        let out = backend_router::prod().route_batch(&req);
        if out.discarded {
            return vec![None; texts.len()];
        }
        // degraded 时 router 原样返回原文；映射成 None 让原文轨保持原样，绝不伪造译文。
        out.texts
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if t == &texts[i] {
                    None
                } else {
                    Some(t.clone())
                }
            })
            .collect()
    }
}

/// 复用 `bilingual.rs` 的 ASS 样式与转义；独立文件名避免两个状态机互抢 reload。
pub fn render_ass_live(cues: &[LiveCue]) -> String {
    let mut out = String::from(bilingual::ASS_HEADER);
    for c in cues {
        let orig = bilingual::ass_escape(&c.original);
        let tr = c
            .translated
            .as_deref()
            .map(bilingual::ass_escape)
            .unwrap_or_default();
        let body = if tr.is_empty() || tr == orig {
            format!("{{\\rBi}}{orig}")
        } else {
            format!("{{\\rSmall}}{orig}{{\\rBi}}\\N{tr}")
        };
        out.push_str(&format!(
            "Dialogue: 0,{},{},Bi,,0,0,0,,{}\n",
            bilingual::ass_time(c.start_ms),
            bilingual::ass_time(c.end_ms),
            body
        ));
    }
    out
}

fn write_ass_text(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("ass.tmp");
    std::fs::write(&tmp, text.as_bytes())?;
    std::fs::rename(&tmp, path)
}

fn write_ass(path: &Path, cues: &[LiveCue]) -> std::io::Result<()> {
    write_ass_text(path, &render_ass_live(cues))
}

/// 屏幕上「此刻这一版」的显示槽：`rev` 是内容指纹（原文 + 译文），内容没变就沿用旧槽。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShownSlot {
    pub rev: u64,
    pub start_ms: i64,
    pub end_ms: i64,
}

fn cue_rev(c: &LiveCue) -> u64 {
    let mut h = DefaultHasher::new();
    c.original.hash(&mut h);
    c.translated.as_deref().unwrap_or("").hash(&mut h);
    h.finish()
}

/// 显示时长按「实际读到的字数」估：有译文按译文字数（中文信息密度高），否则按原文字数。
fn slot_hold_ms(c: &LiveCue, dense: bool) -> i64 {
    let tr = c.translated.as_deref().unwrap_or("").trim();
    let n = if tr.is_empty() {
        c.original.chars().count()
    } else {
        tr.chars().count()
    } as i64;
    let raw = if dense { 1100 + n * 40 } else { 1400 + n * 55 };
    raw.clamp(if dense { 1500 } else { SLOT_MIN_MS }, SLOT_MAX_MS)
}

/// 把 cue 列表排成屏幕槽位（纯函数，供单测）：
/// - 内容没变：沿用旧槽（过期的不再写盘）；
/// - 内容变了但旧槽正在显示（`now` 落在槽内）：原位换字，不动时间（草稿 → 定稿 / 译文回填）；
/// - 其余（新句 / 槽已过期 / 回填太晚）：从 `now + LEAD` 或上一槽末尾之后顺排新槽。
pub(crate) fn schedule_slots(
    cues: &[LiveCue],
    seen: &HashMap<u64, ShownSlot>,
    now_ms: i64,
) -> (Vec<(usize, i64, i64)>, HashMap<u64, ShownSlot>) {
    // 0 = 沿用（内容没变或槽还亮着），1 = 重新排槽
    let mut plans: Vec<u8> = Vec::with_capacity(cues.len());
    let mut pending = 0usize;
    for c in cues {
        let rev = cue_rev(c);
        let plan = match seen.get(&c.seq) {
            Some(s) if s.rev == rev => 0u8,
            Some(s) if now_ms >= s.start_ms && now_ms < s.end_ms => 0u8,
            _ => {
                pending += 1;
                1u8
            }
        };
        plans.push(plan);
    }
    let dense = pending >= SLOT_DENSE_PENDING;
    let mut last_end = now_ms;
    for (i, c) in cues.iter().enumerate() {
        if plans[i] == 0 {
            if let Some(s) = seen.get(&c.seq) {
                if s.end_ms > now_ms - SLOT_KEEP_TAIL_MS {
                    last_end = last_end.max(s.end_ms);
                }
            }
        }
    }
    let mut next: HashMap<u64, ShownSlot> = HashMap::new();
    let mut slots: Vec<(usize, i64, i64)> = Vec::new();
    for (i, c) in cues.iter().enumerate() {
        let rev = cue_rev(c);
        if plans[i] == 0 {
            let Some(s) = seen.get(&c.seq) else { continue };
            let entry = ShownSlot {
                rev,
                start_ms: s.start_ms,
                end_ms: s.end_ms,
            };
            if entry.end_ms > now_ms - SLOT_KEEP_TAIL_MS {
                slots.push((i, entry.start_ms, entry.end_ms));
                last_end = last_end.max(entry.end_ms);
            }
            next.insert(c.seq, entry);
        } else {
            let start = (now_ms + SLOT_LEAD_MS).max(last_end + SLOT_GAP_MS);
            let end = start + slot_hold_ms(c, dense);
            next.insert(
                c.seq,
                ShownSlot {
                    rev,
                    start_ms: start,
                    end_ms: end,
                },
            );
            last_end = end;
            slots.push((i, start, end));
        }
    }
    (slots, next)
}

/// 按显示槽渲染 ASS（与 `render_ass_live` 同一套样式 / 转义）。
fn render_ass_slots(cues: &[LiveCue], slots: &[(usize, i64, i64)]) -> String {
    let mut out = String::from(bilingual::ASS_HEADER);
    for &(i, start, end) in slots {
        let Some(c) = cues.get(i) else { continue };
        let orig = bilingual::ass_escape(&c.original);
        let tr = c
            .translated
            .as_deref()
            .map(bilingual::ass_escape)
            .unwrap_or_default();
        let body = if tr.is_empty() || tr == orig {
            format!("{{\\rBi}}{orig}")
        } else {
            format!("{{\\rSmall}}{orig}{{\\rBi}}\\N{tr}")
        };
        out.push_str(&format!(
            "Dialogue: 0,{},{},Bi,,0,0,0,,{}\n",
            bilingual::ass_time(start),
            bilingual::ass_time(end),
            body
        ));
    }
    out
}

/// 当前播放位置（毫秒）：拿不到（没在播 / 没起播）返回 None，`render` 退回原始音频时间轴。
fn player_now_ms() -> Option<i64> {
    let info = player::info();
    let v = info.get("state")?.get("position_ms")?.as_i64()?;
    (v >= 0).then_some(v)
}

pub struct AssSink {
    pub ipc: Arc<Mutex<File>>,
    pub ass: PathBuf,
    /// 每句当前占的显示槽（沿 `render` 迭代）；内容指纹变了或槽过期才重排。
    pub shown: Mutex<HashMap<u64, ShownSlot>>,
}

impl AssSink {
    pub fn new(ipc: Arc<Mutex<File>>, ass: PathBuf) -> Self {
        Self {
            ipc,
            ass,
            shown: Mutex::new(HashMap::new()),
        }
    }
}

/// D1 / F11 残留收口：写盘前与 `sub-reload` 下发前各校验一次唯一代次源。
fn guard_gen(gen: u64) -> Result<(), String> {
    if live_state::gen_matches(gen) {
        Ok(())
    } else {
        Err("discarded:gen".into())
    }
}

impl Sink for AssSink {
    fn render(&self, cues: &[LiveCue], gen: u64) -> Result<(), String> {
        guard_gen(gen)?;
        let rendered = match player_now_ms() {
            Some(now) => {
                let mut seen = self.shown.lock().unwrap_or_else(|p| p.into_inner());
                let (slots, next) = schedule_slots(cues, &seen, now);
                *seen = next;
                render_ass_slots(cues, &slots)
            }
            // 没有播放位置（单测 / 非播放态）：保持原始音频时间轴语义。
            None => render_ass_live(cues),
        };
        write_ass_text(&self.ass, &rendered).map_err(|e| format!("写入直播双语字幕失败：{e}"))?;
        guard_gen(gen)?;
        bilingual::send_ipc(&self.ipc, json!({ "command": ["sub-reload"] }))
    }
}

pub struct AppStateSink(pub AppHandle);

impl StateSink for AppStateSink {
    fn emit(&self, topic: &str, payload: Value) -> bool {
        engine::emit_live_state(&self.0, topic, payload)
    }
}

// ---------------------------------------------------------------------------
// 全局作业与宿主命令
// ---------------------------------------------------------------------------

struct Job {
    stop: Arc<AtomicBool>,
    ass: PathBuf,
    ipc: Arc<Mutex<File>>,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static STATS: Mutex<LiveStats> = Mutex::new(LiveStats {
    original_renders: 0,
    translation_renders: 0,
    translated: 0,
    degraded: 0,
    discarded: 0,
    sink_errors: 0,
    active_from: String::new(),
});
static STATUS: Mutex<Value> = Mutex::new(Value::Null);

fn publish(v: Value) {
    if let Ok(mut s) = STATUS.lock() {
        *s = v;
    }
}

fn ass_dir() -> PathBuf {
    fluxhub::shell::crash::state_dir().join("bilingual")
}

/// 语种参数收敛成短码：`zh-CN` / `zh_CN` / `JA-jp` → `zh` / `ja`；
/// 空值与 `auto`（含 `detect`）统一返回 `auto`，由每批段的检测语种决定源语言。
pub fn normalize_lang(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    let head = s.split(['-', '_']).next().unwrap_or("");
    match head {
        "" | "auto" | "detect" => "auto".to_string(),
        other => other.to_string(),
    }
}

/// 文本脚本粗判语种：只在段事件缺 `lang` 标签（或标签为 `auto`）时兜底，
/// 不替代 ASR 的语种检测。假名 → `ja`（日文常夹汉字，先判）；谚文 → `ko`；
/// 汉字 → `zh`；拉丁字母 → `en`；其它（纯数字/符号）→ `None`。
pub fn infer_lang_from_text(text: &str) -> Option<&'static str> {
    let mut has_kana = false;
    let mut has_hangul = false;
    let mut has_han = false;
    let mut has_latin = false;
    for ch in text.chars() {
        let c = ch as u32;
        if (0x3040..=0x30ff).contains(&c) {
            has_kana = true;
        } else if (0xac00..=0xd7af).contains(&c) {
            has_hangul = true;
        } else if (0x3400..=0x9fff).contains(&c) || (0xf900..=0xfaff).contains(&c) {
            has_han = true;
        } else if ch.is_ascii_alphabetic() {
            has_latin = true;
        }
    }
    if has_kana {
        Some("ja")
    } else if has_hangul {
        Some("ko")
    } else if has_han {
        Some("zh")
    } else if has_latin {
        Some("en")
    } else {
        None
    }
}

/// 开一条直播双轨：`sub-add` 独立 ASS 轨 → bump 唯一代次 → 起编排者线程。
/// 与 `bilingual.rs` 的文件/电影状态机互斥（两者都会 select 字幕轨并 reload）。
pub fn start(app: &AppHandle, args: &Value) -> Result<Value, String> {
    if JOB.lock().map(|g| g.is_some()).unwrap_or(false) {
        return Ok(status());
    }
    if bilingual::status()["on"] == true {
        return Err("请先关闭「双语」（文件/电影状态机），再开启直播双轨".to_string());
    }
    let ctx = player::bilingual_ctx().ok_or_else(|| "player not running".to_string())?;
    let dir = ass_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建字幕目录失败：{e}"))?;
    let ass = dir.join(ASS_FILE_NAME);
    write_ass(&ass, &[]).map_err(|e| format!("初始化直播双语字幕失败：{e}"))?;

    let from = normalize_lang(args.get("from").and_then(Value::as_str).unwrap_or("en"));
    // 目标语种不能是 auto：缺省/自动一律收敛到简体中文。
    let to = match normalize_lang(args.get("to").and_then(Value::as_str).unwrap_or("zh")).as_str() {
        "auto" => "zh".to_string(),
        other => other.to_string(),
    };
    let choice = Choice::parse(
        args.get("backend")
            .and_then(Value::as_str)
            .unwrap_or("auto"),
    );
    let gen = live_state::bump_live_gen();
    let stop = Arc::new(AtomicBool::new(false));
    if let Err(e) = bilingual::send_ipc(
        &ctx.ipc,
        json!({ "command": ["sub-add", ass.to_string_lossy(), "select", TRACK_TITLE] }),
    ) {
        return Err(format!("注入直播双语字幕轨失败：{e}"));
    }
    {
        let mut g = JOB
            .lock()
            .map_err(|_| "live_bilingual 状态锁已污染".to_string())?;
        *g = Some(Job {
            stop: Arc::clone(&stop),
            ass: ass.clone(),
            ipc: Arc::clone(&ctx.ipc),
        });
    }
    let mut eng = LiveEngine::new(
        RouterTranslator { choice },
        AssSink::new(Arc::clone(&ctx.ipc), ass.clone()),
        AppStateSink(app.clone()),
        gen,
    );
    eng.from = from.clone();
    eng.to = to.clone();
    eng.with_voice(Box::new(QueueVoice));
    eng.with_summary(Box::new(LiveSummarySink));
    // 新作业从零计数：避免上一轮残留的 translated/activeFrom 在新批到达前被 UI 读到。
    if let Ok(mut g) = STATS.lock() {
        *g = LiveStats::default();
    }
    let bus = live_state::segment_bus();
    let stop_flag = Arc::clone(&stop);
    std::thread::Builder::new()
        .name("fluxhub-live-bilingual".into())
        .spawn(move || {
            eng.run(
                |d| bus.recv_timeout(d),
                stop_flag,
                |s| {
                    if let Ok(mut g) = STATS.lock() {
                        *g = s;
                    }
                },
            );
        })
        .map_err(|e| format!("启动直播双轨编排者失败：{e}"))?;

    engine::emit_live_state(
        app,
        "asr.state",
        json!({ "phase": "listening", "gen": gen }),
    );
    engine::emit_live_state(app, "mt.state", json!({ "phase": "idle", "gen": gen }));
    publish(
        json!({ "on": true, "phase": "listening", "gen": gen, "from": from, "to": to, "backend": choice.as_str() }),
    );
    fluxhub::elog!(
        "[live_bilingual] start gen={gen} {from}->{to} ass={}",
        ass.display()
    );
    Ok(status())
}

/// 停播 / 换台：先 stop 标志 + bump 唯一代次（在途一律丢弃），再清空 ASS 轨。
pub fn stop(app: Option<&AppHandle>) -> Result<Value, String> {
    let job = JOB
        .lock()
        .map_err(|_| "live_bilingual 状态锁已污染".to_string())?
        .take();
    // 换台 / 停播：声音路先清队列并强制恢复原音量（D5 / F15），不自行 bump 代次。
    let _ = tts_queue::stop();
    // 候选 E：摘要窗口也一并清空，换台后旧定稿句不进新派生条目。
    let _ = ai_summary::reset();
    // 无条件 bump：即便双轨没开，换台/换片/停播也要让 router 的在途响应失效（§4.2 第 5 条）。
    let gen = live_state::bump_live_gen();
    let had_job = job.is_some();
    if let Some(j) = job {
        j.stop.store(true, Ordering::SeqCst);
        // 空 ASS + 一次 reload：轨仍在但不显示任何行，下次 start 覆盖写。
        let _ = write_ass(&j.ass, &[]);
        let _ = bilingual::send_ipc(&j.ipc, json!({ "command": ["sub-reload"] }));
        fluxhub::elog!("[live_bilingual] stop gen={gen}");
    }
    // 双轨没开时不 emit 状态，避免换台制造无意义事件（F12）。
    if had_job {
        if let Some(a) = app {
            engine::emit_live_state(a, "asr.state", json!({ "phase": "stopped", "gen": gen }));
        }
    }
    publish(json!({ "on": false, "phase": "off", "gen": gen }));
    Ok(status())
}

/// §7.8 段事件注入口：C4 `asr_stream` 落地后改为内部生产者，本命令保留作验收/运维。
pub fn push_segment(args: &Value) -> Result<Value, String> {
    let seq = args.get("seq").and_then(Value::as_u64).unwrap_or(0);
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let is_final = args.get("final").and_then(Value::as_bool).unwrap_or(true);
    let lang = args
        .get("lang")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let start_ms = args.get("startMs").and_then(Value::as_u64).unwrap_or(0);
    let end_ms = args
        .get("endMs")
        .and_then(Value::as_u64)
        .unwrap_or(start_ms);
    let ev = live_state::SegmentEvent::segment(
        live_state::current_gen(),
        seq,
        is_final,
        &text,
        &lang,
        start_ms,
        end_ms,
    );
    let bus = live_state::segment_bus();
    let queued = bus.push(ev);
    if !queued {
        return Err("段事件通道已关闭".to_string());
    }
    Ok(json!({
        "queued": queued, "gen": live_state::current_gen(),
        "segmentLen": bus.len(), "segmentDropped": bus.dropped(),
    }))
}

pub fn status() -> Value {
    let on = JOB.lock().map(|g| g.is_some()).unwrap_or(false);
    let stats = STATS.lock().map(|s| s.clone()).unwrap_or_default();
    let state = STATUS.lock().map(|s| s.clone()).unwrap_or(Value::Null);
    let bus = live_state::segment_bus();
    json!({
        "on": on,
        "gen": live_state::current_gen(),
        "phase": state.get("phase").and_then(Value::as_str).unwrap_or(if on { "listening" } else { "off" }),
        "from": state.get("from").and_then(Value::as_str).unwrap_or("en"),
        "to": state.get("to").and_then(Value::as_str).unwrap_or("zh"),
        "activeFrom": stats.active_from,
        "backend": state.get("backend").and_then(Value::as_str).unwrap_or("auto"),
        "batchSize": BATCH_SIZE,
        "batchTimeoutMs": BATCH_TIMEOUT.as_millis() as u64,
        "contextWindow": CONTEXT_WINDOW,
        "originalRenders": stats.original_renders,
        "translationRenders": stats.translation_renders,
        "translated": stats.translated,
        "degraded": stats.degraded,
        "discarded": stats.discarded,
        "sinkErrors": stats.sink_errors,
        "segmentLen": bus.len(),
        "segmentDropped": bus.dropped(),
    })
}

// ---------------------------------------------------------------------------
// 单测：原文轨恒真 / 攒批超时 / 当前句优先 / 代次丢弃 / degraded / ASS 渲染
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct FakeTranslator {
        calls: Mutex<Vec<Vec<String>>>,
        fail_all: bool,
    }
    impl Translator for FakeTranslator {
        fn translate(&self, texts: &[String], _f: &str, _t: &str, _g: u64) -> Vec<Option<String>> {
            self.calls.lock().unwrap().push(texts.to_vec());
            if self.fail_all {
                return vec![None; texts.len()];
            }
            texts.iter().map(|s| Some(format!("〔译〕{s}"))).collect()
        }
    }

    #[derive(Default)]
    struct FakeEvents {
        topics: Mutex<Vec<String>>,
    }
    impl StateSink for FakeEvents {
        fn emit(&self, topic: &str, _p: Value) -> bool {
            if !live_state::is_live_topic(topic) {
                return false;
            }
            self.topics.lock().unwrap().push(topic.to_string());
            true
        }
    }

    /// 单测用独立 gen（不碰全局 `LIVE_GEN`）；FakeSink 的 gen 校验改为恒真。
    struct NoGenSink(Mutex<Vec<Vec<LiveCue>>>);
    impl Sink for NoGenSink {
        fn render(&self, cues: &[LiveCue], _gen: u64) -> Result<(), String> {
            self.0.lock().unwrap().push(cues.to_vec());
            Ok(())
        }
    }

    /// 批 5：声音路观测器，断言「只有 final + 已译出译文」才提交。
    #[derive(Default)]
    struct FakeVoice(Mutex<Vec<(u64, u64, bool, String)>>);
    impl VoiceSink for Arc<FakeVoice> {
        fn submit(&self, gen: u64, seq: u64, is_final: bool, text: &str) {
            self.0
                .lock()
                .unwrap()
                .push((gen, seq, is_final, text.to_string()));
        }
    }

    /// 带共享观测器的构造：translator / sink / events 都可被测试读取。
    fn with_shared(
        gen: u64,
        fail_all: bool,
    ) -> (
        LiveEngine<Arc<FakeTranslator>, Arc<NoGenSink>, Arc<FakeEvents>>,
        Arc<FakeTranslator>,
        Arc<NoGenSink>,
        Arc<FakeEvents>,
    ) {
        let tr = Arc::new(FakeTranslator {
            calls: Mutex::new(Vec::new()),
            fail_all,
        });
        let sk = Arc::new(NoGenSink(Mutex::new(Vec::new())));
        let ev = Arc::new(FakeEvents::default());
        let e = LiveEngine::new(Arc::clone(&tr), Arc::clone(&sk), Arc::clone(&ev), gen);
        (e, tr, sk, ev)
    }

    impl Translator for Arc<FakeTranslator> {
        fn translate(&self, t: &[String], f: &str, to: &str, g: u64) -> Vec<Option<String>> {
            (**self).translate(t, f, to, g)
        }
    }
    impl Sink for Arc<NoGenSink> {
        fn render(&self, c: &[LiveCue], g: u64) -> Result<(), String> {
            (**self).render(c, g)
        }
    }
    impl StateSink for Arc<FakeEvents> {
        fn emit(&self, t: &str, p: Value) -> bool {
            (**self).emit(t, p)
        }
    }

    fn seg(gen: u64, seq: u64, final_: bool, text: &str, start: u64) -> live_state::SegmentEvent {
        live_state::SegmentEvent::segment(gen, seq, final_, text, "en", start, start + 1000)
    }

    #[test]
    fn original_track_is_always_true_and_partial_overwrites_same_seq() {
        let (mut e, tr, sk, _ev) = with_shared(7, false);
        let t0 = Instant::now();
        let a = e.accept(seg(7, 1, false, "The rain", 0), t0);
        assert!(a.contains(&Action::Original { seq: 1 }));
        assert_eq!(sk.0.lock().unwrap().len(), 1, "草稿也立即上屏");
        assert_eq!(sk.0.lock().unwrap()[0][0].original, "The rain");
        let b = e.accept(seg(7, 1, true, "The rain falls softly.", 0), t0);
        assert!(b.contains(&Action::Original { seq: 1 }));
        assert_eq!(
            sk.0.lock().unwrap().last().unwrap()[0].original,
            "The rain falls softly."
        );
        assert_eq!(tr.calls.lock().unwrap().len(), 0, "草稿不触发翻译");
        assert_eq!(e.stats.original_renders, 2);
    }

    #[test]
    fn batch_fires_on_four_sentences() {
        let (mut e, tr, sk, ev) = with_shared(7, false);
        let t0 = Instant::now();
        for i in 1..=3 {
            let a = e.accept(seg(7, i, true, &format!("S{i}"), i * 1000), t0);
            assert!(
                !a.iter().any(|x| matches!(x, Action::Translated { .. })),
                "未攒够不触发"
            );
        }
        let a = e.accept(seg(7, 4, true, "S4", 4000), t0);
        let translated = a.iter().find_map(|x| match x {
            Action::Translated { seqs, filled } => Some((seqs.clone(), *filled)),
            _ => None,
        });
        assert_eq!(
            translated,
            Some((vec![4, 3, 2, 1], 4)),
            "当前句（startMs 最大）排首批首位"
        );
        assert_eq!(tr.calls.lock().unwrap().len(), 1);
        assert_eq!(e.stats.translated, 4);
        assert_eq!(e.stats.translation_renders, 1);
        assert_eq!(sk.0.lock().unwrap().len(), 5, "4 次原文 + 1 次译文");
        assert_eq!(ev.topics.lock().unwrap().as_slice(), &["mt.state"]);
    }

    #[test]
    fn timeout_fires_single_sentence_after_800ms() {
        let (mut e, tr, _sk, _ev) = with_shared(7, false);
        let t0 = Instant::now();
        e.accept(seg(7, 1, true, "Alone", 0), t0);
        assert_eq!(tr.calls.lock().unwrap().len(), 0);
        let a = e.tick(t0 + Duration::from_millis(799));
        assert!(a.is_empty(), "未到 800ms 不发");
        let b = e.tick(t0 + Duration::from_millis(800));
        assert!(
            b.iter().any(|x| matches!(x, Action::Translated { .. })),
            "超时必须出译文"
        );
        assert_eq!(tr.calls.lock().unwrap()[0], vec!["Alone"]);
    }

    #[test]
    fn old_gen_events_are_discarded_and_clear_pending() {
        let (mut e, tr, sk, _ev) = with_shared(7, false);
        let t0 = Instant::now();
        e.accept(seg(7, 1, true, "Old", 0), t0);
        assert_eq!(e.pending.len(), 1);
        let a = e.accept(seg(6, 2, true, "Stale", 1000), t0);
        assert!(a.contains(&Action::Discarded { seq: 2 }));
        assert!(e.pending.is_empty(), "换台清空在途批次");
        assert_eq!(e.stats.discarded, 1);
        let b = e.tick(t0 + Duration::from_millis(900));
        assert!(b.is_empty());
        assert_eq!(tr.calls.lock().unwrap().len(), 0, "旧代次不触后端");
        assert_eq!(sk.0.lock().unwrap().len(), 1, "旧段不写 ASS");
    }

    #[test]
    fn degraded_keeps_original_and_reports_state() {
        let (mut e, _tr, sk, ev) = with_shared(7, true);
        let t0 = Instant::now();
        let a = e.tick(t0);
        assert!(a.is_empty());
        e.accept(seg(7, 1, true, "No backend", 0), t0);
        e.tick(t0 + Duration::from_millis(800));
        assert_eq!(e.stats.degraded, 1);
        assert_eq!(e.stats.translated, 0);
        assert!(
            sk.0.lock().unwrap().last().unwrap()[0].translated.is_none(),
            "绝不伪造译文"
        );
        assert_eq!(ev.topics.lock().unwrap().as_slice(), &["mt.state"]);
    }

    #[test]
    fn context_window_is_bounded_and_most_recent_first() {
        let (mut e, _tr, _sk, _ev) = with_shared(7, false);
        let t0 = Instant::now();
        for i in 1..=6 {
            e.accept(seg(7, i, false, &format!("D{i}"), i * 1000), t0);
        }
        assert_eq!(e.context(), vec!["D6", "D5", "D4"]);
    }

    #[test]
    fn voice_sink_only_gets_final_translated_cues() {
        let (mut e, _tr, _sk, _ev) = with_shared(7, false);
        let voice = Arc::new(FakeVoice::default());
        e.with_voice(Box::new(Arc::clone(&voice)));
        let t0 = Instant::now();
        // 草稿只上字幕，绝不触发声音路（D5）。
        e.accept(seg(7, 1, false, "Draft", 0), t0);
        assert!(
            voice.0.lock().unwrap().is_empty(),
            "草稿/partial 绝不合 TTS"
        );
        for i in 1..=4 {
            e.accept(seg(7, i, true, &format!("S{i}"), i * 1000), t0);
        }
        let got = voice.0.lock().unwrap().clone();
        assert_eq!(got.len(), 4, "4 句定稿译文各提交一次");
        assert!(
            got.iter().all(|(g, _, f, _)| *g == 7 && *f),
            "代次一致且恒为 final:true"
        );
        let seqs: Vec<u64> = got.iter().map(|x| x.1).collect();
        assert_eq!(seqs, vec![4, 3, 2, 1], "顺序与译文批一致");
        assert!(
            got.iter().all(|(_, _, _, t)| t.starts_with("〔译〕")),
            "提交的是译文而非原文"
        );
    }

    #[test]
    fn degraded_and_stale_never_reach_voice_sink() {
        let (mut e, _tr, _sk, _ev) = with_shared(7, true);
        let voice = Arc::new(FakeVoice::default());
        e.with_voice(Box::new(Arc::clone(&voice)));
        let t0 = Instant::now();
        e.accept(seg(7, 1, true, "No backend", 0), t0);
        e.tick(t0 + Duration::from_millis(800));
        e.accept(seg(6, 2, true, "Stale", 1000), t0);
        assert!(
            voice.0.lock().unwrap().is_empty(),
            "degraded / 旧代次不合成语音"
        );
        assert_eq!(e.stats.degraded, 1);
        assert_eq!(e.stats.discarded, 1);
    }

    #[test]
    fn ass_sink_gen_guard_rejects_stale_generation() {
        let g = live_state::current_gen();
        assert!(guard_gen(g).is_ok(), "当代次放行");
        assert!(guard_gen(g.wrapping_add(1))
            .unwrap_err()
            .contains("discarded:gen"));
        // 写盘前、reload 前两次都用同一把原子量，换台后的在途响应一律不落 ASS。
    }

    #[test]
    fn render_ass_live_matches_bilingual_style() {
        let s = render_ass_live(&[
            LiveCue {
                seq: 1,
                start_ms: 1000,
                end_ms: 5000,
                original: "Hello there.".into(),
                lang: "en".into(),
                is_final: true,
                translated: Some("你好。".into()),
            },
            LiveCue {
                seq: 2,
                start_ms: 5500,
                end_ms: 9000,
                original: "Not yet translated.".into(),
                lang: "en".into(),
                is_final: true,
                translated: None,
            },
        ]);
        assert!(s.contains("Style: Bi,"));
        assert!(s.contains(
            "Dialogue: 0,0:00:01.00,0:00:05.00,Bi,,0,0,0,,{\\rSmall}Hello there.{\\rBi}\\N你好。"
        ));
        assert!(
            s.contains("Dialogue: 0,0:00:05.50,0:00:09.00,Bi,,0,0,0,,{\\rBi}Not yet translated.")
        );
    }

    fn cue(seq: u64, start_ms: i64, orig: &str, tr: Option<&str>) -> LiveCue {
        LiveCue {
            seq,
            start_ms,
            end_ms: start_ms + 3000,
            original: orig.into(),
            lang: "en".into(),
            is_final: true,
            translated: tr.map(|s| s.to_string()),
        }
    }

    #[test]
    fn slots_anchor_to_now_and_sequence_without_overlap() {
        // 句子的音频时间轴（0-3s）早于写盘时的播放位置（50s）：必须锚到「现在」才能上屏。
        let cues = vec![
            cue(1, 0, "First sentence here.", Some("第一句。")),
            cue(2, 3000, "Second sentence here.", None),
        ];
        let (slots, seen) = schedule_slots(&cues, &HashMap::new(), 50_000);
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].0, 0);
        assert!(slots[0].1 >= 50_000 + SLOT_LEAD_MS, "新槽必须从当前播放位置起");
        assert!(slots[0].2 > slots[0].1);
        assert_eq!(slots[1].0, 1);
        assert!(
            slots[1].1 >= slots[0].2 + SLOT_GAP_MS,
            "后一句排在前一句播完之后，不重叠"
        );
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn slot_updates_in_place_when_translation_backfills_mid_window() {
        let mut cues = vec![cue(1, 0, "Draft text.", None)];
        let (slots, seen) = schedule_slots(&cues, &HashMap::new(), 10_000);
        let (start, end) = (slots[0].1, slots[0].2);
        // 译文回填时槽仍在显示：只换字不重排（时间不变）
        cues[0].translated = Some("草稿译文。".into());
        let (slots2, seen2) = schedule_slots(&cues, &seen, start + 500);
        assert_eq!(slots2.len(), 1);
        assert_eq!((slots2[0].1, slots2[0].2), (start, end));
        assert_ne!(seen2[&1].rev, seen[&1].rev, "内容指纹必须变化");
        // ASS 里是双语两行
        let ass = render_ass_slots(&cues, &slots2);
        assert!(ass.contains("Draft text."));
        assert!(ass.contains("草稿译文。"));
    }

    #[test]
    fn expired_slot_drops_from_disk_and_late_translation_reschedules() {
        let mut cues = vec![cue(1, 0, "Old line.", Some("旧句。"))];
        let (_, seen) = schedule_slots(&cues, &HashMap::new(), 10_000);
        // 槽播完后：不再写盘（过期 cue 不上屏）
        let (slots_gone, seen2) = schedule_slots(&cues, &seen, 40_000);
        assert!(slots_gone.is_empty());
        // 译文晚到且槽已过期：重新排一个新槽
        cues[0].translated = Some("迟到的译文。".into());
        let (slots_new, _) = schedule_slots(&cues, &seen2, 40_000);
        assert_eq!(slots_new.len(), 1);
        assert!(slots_new[0].1 >= 40_000 + SLOT_LEAD_MS);
    }

    #[test]
    fn burst_of_many_cues_uses_compact_hold_to_keep_up() {
        let cues: Vec<LiveCue> = (0..8)
            .map(|i| cue(i + 1, i as i64 * 3000, &format!("Line number {i} in the burst."), None))
            .collect();
        let (slots, _) = schedule_slots(&cues, &HashMap::new(), 0);
        assert_eq!(slots.len(), 8);
        let span = slots[7].2 - slots[0].1;
        // 紧凑档：8 句总跨度不超过 30s 批窗，下一批到来前能播完
        assert!(span <= 30_000, "burst span {span}ms 应 ≤ 30s 批窗");
        for w in slots.windows(2) {
            assert!(w[1].1 >= w[0].2 + SLOT_GAP_MS, "顺排不重叠");
        }
    }

    #[test]
    fn live_topics_reject_internal_topics() {
        let ev = FakeEvents::default();
        assert!(ev.emit("mt.state", json!({})));
        assert!(!ev.emit("asr.segment", json!({})), "段事件不得走状态出口");
        assert_eq!(ev.topics.lock().unwrap().as_slice(), &["mt.state"]);
    }

    /// 真机闭环：真实 Hy-MT3（8080）+ 临时 ASS/IPC 文件，验证段事件 → 原文轨 → 译文回填 → reload。
    #[test]
    #[ignore = "live: 需要本机 llama-server 在 127.0.0.1:8080 运行"]
    fn live_bilingual_real_dual_track_with_local_llama() {
        let gen = live_state::current_gen();
        let dir =
            std::env::temp_dir().join(format!("fluxhub-live-bilingual-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ass = dir.join("live.ass");
        let ipc_path = dir.join("ipc.log");
        let ipc = Arc::new(Mutex::new(File::create(&ipc_path).unwrap()));
        let ev = Arc::new(FakeEvents::default());
        let mut e = LiveEngine::new(
            RouterTranslator {
                choice: Choice::Auto,
            },
            AssSink::new(ipc, ass.clone()),
            Arc::clone(&ev),
            gen,
        );
        let t0 = Instant::now();
        let lines = [
            "Hello world.",
            "The rain falls softly.",
            "Good evening.",
            "Thank you.",
        ];
        for (i, s) in lines.iter().enumerate() {
            e.accept(seg(gen, i as u64 + 1, true, s, (i as u64) * 1000), t0);
        }
        assert_eq!(e.stats.original_renders, 4, "原文轨恒真：4 段 4 次注入");
        assert_eq!(e.stats.translation_renders, 1, "攒够 4 句触发一批译文轨");
        let text = std::fs::read_to_string(&ass).unwrap();
        assert_eq!(text.matches("Dialogue:").count(), 4);
        assert!(text.contains("Style: Bi,"));
        assert!(e.stats.translated >= 1, "真实本地模型应至少译出 1 句");
        let ipc_text = std::fs::read_to_string(&ipc_path).unwrap();
        assert!(
            ipc_text.contains("sub-reload"),
            "原文轨与译文轨都走 mpv IPC"
        );
        assert!(ev.topics.lock().unwrap().contains(&"mt.state".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 记录实际传入翻译器的 (from, to)，用于校验多语种/自动语种接线。
    #[derive(Default)]
    struct RecordingTranslator {
        dirs: Mutex<Vec<(String, String)>>,
    }
    impl Translator for Arc<RecordingTranslator> {
        fn translate(&self, texts: &[String], from: &str, to: &str, _gen: u64) -> Vec<Option<String>> {
            self.dirs
                .lock()
                .unwrap()
                .push((from.to_string(), to.to_string()));
            texts.iter().map(|s| Some(format!("〔译〕{s}"))).collect()
        }
    }

    #[test]
    fn lang_args_normalize_and_batch_auto_uses_segment_lang() {
        assert_eq!(normalize_lang("zh-CN"), "zh");
        assert_eq!(normalize_lang("JA_jp"), "ja");
        assert_eq!(normalize_lang("  "), "auto");
        assert_eq!(normalize_lang("auto"), "auto");

        let tr = Arc::new(RecordingTranslator::default());
        let sk = Arc::new(NoGenSink(Mutex::new(Vec::new())));
        let ev = Arc::new(FakeEvents::default());
        let mut e = LiveEngine::new(Arc::clone(&tr), sk, ev, 7);
        e.from = "auto".into();
        e.to = "zh".into();
        let t0 = Instant::now();
        let seg_with_lang = |seq: u64, lang: &str| {
            live_state::SegmentEvent::segment(
                7,
                seq,
                true,
                "テスト",
                lang,
                seq * 1000,
                seq * 1000 + 900,
            )
        };
        for seq in 1..=4u64 {
            e.accept(seg_with_lang(seq, if seq == 1 { "ja-JP" } else { "ja" }), t0);
        }
        assert_eq!(
            tr.dirs.lock().unwrap().as_slice(),
            &[("ja".to_string(), "zh".to_string())],
            "auto 源语种取本批多数语种（ja-JP 收敛为 ja）"
        );

        // 单段误检为 en、其余 3 段为 ja：多数票仍取 ja。
        let tr4 = Arc::new(RecordingTranslator::default());
        let sk4 = Arc::new(NoGenSink(Mutex::new(Vec::new())));
        let ev4 = Arc::new(FakeEvents::default());
        let mut e4 = LiveEngine::new(Arc::clone(&tr4), sk4, ev4, 10);
        e4.from = "auto".into();
        e4.to = "zh".into();
        for seq in 1..=4u64 {
            let ev = live_state::SegmentEvent::segment(
                10,
                seq,
                true,
                "テスト",
                if seq == 1 { "en" } else { "ja" },
                seq * 1000,
                seq * 1000 + 900,
            );
            e4.accept(ev, t0);
        }
        assert_eq!(
            tr4.dirs.lock().unwrap().as_slice(),
            &[("ja".to_string(), "zh".to_string())],
            "auto 批内单段误检不影响多数票"
        );
        assert_eq!(e.stats.translated, 4);

        // 源语种与目标一致（中文直播译到中文）：跳过翻译，不调模型、不出重复译文。
        let tr2 = Arc::new(RecordingTranslator::default());
        let sk2 = Arc::new(NoGenSink(Mutex::new(Vec::new())));
        let ev2 = Arc::new(FakeEvents::default());
        let mut e2 = LiveEngine::new(Arc::clone(&tr2), sk2, ev2, 8);
        e2.from = "auto".into();
        e2.to = "zh".into();
        for seq in 1..=4u64 {
            let ev = live_state::SegmentEvent::segment(
                8,
                seq,
                true,
                "你好",
                "zh-CN",
                seq * 1000,
                seq * 1000 + 900,
            );
            e2.accept(ev, t0);
        }
        assert!(tr2.dirs.lock().unwrap().is_empty(), "同语种不调翻译");
        assert_eq!(e2.stats.translated, 0);

        // 段事件缺 lang 标签时：按文本脚本兜底判断源语种（假名→ja / 谚文→ko / 汉字→zh）。
        assert_eq!(infer_lang_from_text("今日はいい天気ですね"), Some("ja"));
        assert_eq!(infer_lang_from_text("안녕하세요 반갑습니다"), Some("ko"));
        assert_eq!(infer_lang_from_text("今天天气不错"), Some("zh"));
        assert_eq!(infer_lang_from_text("Hello world"), Some("en"));
        assert_eq!(infer_lang_from_text("12345 !!!"), None);

        let tr3 = Arc::new(RecordingTranslator::default());
        let sk3 = Arc::new(NoGenSink(Mutex::new(Vec::new())));
        let ev3 = Arc::new(FakeEvents::default());
        let mut e3 = LiveEngine::new(Arc::clone(&tr3), sk3, ev3, 9);
        e3.from = "auto".into();
        e3.to = "zh".into();
        for seq in 1..=4u64 {
            let ev = live_state::SegmentEvent::segment(
                9,
                seq,
                true,
                "こんにちは",
                "",
                seq * 1000,
                seq * 1000 + 900,
            );
            e3.accept(ev, t0);
        }
        assert_eq!(
            tr3.dirs.lock().unwrap().as_slice(),
            &[("ja".to_string(), "zh".to_string())],
            "缺 lang 标签时按假名文本兜底为 ja"
        );
    }

    #[test]
    fn run_loop_stops_on_flag_and_emits_stopped() {
        let (e, _tr, _sk, ev) = with_shared(7, false);
        let stop = Arc::new(AtomicBool::new(true));
        let seen = Arc::new(AtomicUsize::new(0));
        let s2 = Arc::clone(&seen);
        e.run(
            |_| None,
            stop,
            move |_| {
                s2.fetch_add(1, Ordering::SeqCst);
            },
        );
        assert_eq!(seen.load(Ordering::SeqCst), 0);
        assert_eq!(ev.topics.lock().unwrap().as_slice(), &["asr.state"]);
    }
}
