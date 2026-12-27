//! 批 4 / C4 路线 A：`asr_stream` —— 直播无字幕语音的**内部段事件生产者**。
//!
//! 设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §7.2 O1–O7、§7.8 事件协议、
//! §7.17（F9 / VAD 切点 / mask-k + 尾部确认窗）、§10.3 流式策略、§7.18 D1/D2/D6。
//!
//! **路线 A**：内核 `AsrCommand::StartCapture{slice_s}` 的 2–4s 契约钉死在 5 处（F9），
//! 所以流式切窗完全在壳层做——连续 PCM 按批窗口累积 → 一次 `--srt --keep-tags` 粗筛
//! （O1/O2/O3）→ mask-k 冻结前缀出草稿 → 只在段尾开 2–3 个帧精确前缀窗做 LSA-2 确认
//! → 末窗强制定稿。内核 seam / manifest / 单测零改动；每句 ASR 调用 12 → ≤3（7.17 C）。
//!
//! **绝不 emit**：段事件只进 `live_state::segment_bus()`（D2/F12），由 `live_bilingual.rs`
//! 唯一编排者消费；状态 / 错误才走 `engine::emit_live_state` 白名单。代次只读单一
//! `LIVE_GEN`（D1），换台后生产者自然退出，不自行 bump。
//!
//! 三条已固化的实测约束：
//! - F2：批调用句尾裁 ~440ms，粗文本尾词永不直接上屏 / 送译 → mask-k + 段尾确认窗；
//! - F5：窗口尾假句号会误触发整句送译 → 句末定稿须叠加 VAD ≥400ms 静音确认；
//! - F6：切点毫秒级敏感，起点必须严格用 `(ms*16000+500)/1000` 整数帧，禁止左 padding。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::AppHandle;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::asr::{self, AsrSeg};
use crate::util::CREATE_NO_WINDOW;
use crate::{engine, live_bilingual, live_state};

// ---------------------------------------------------------------------------
// 参数表（§10.3 / §7.17 C：集中一处，不散落在代码里）
// ---------------------------------------------------------------------------

pub const SAMPLE_RATE: u64 = 16000;
/// 批窗口 30–60s（O1：一次喂给 CLI，内部 VAD 再切段，加载开销摊薄到 <0.05s/段）。
pub const BATCH_WINDOW_MS: u64 = 30_000;
/// Google mask-k 默认；短句按比例降到 2–3。
pub const MASK_K: usize = 5;
pub const SHORT_MASK_K: usize = 3;
pub const MIN_MASK_K: usize = 2;
/// 段尾 LSA-2 确认窗数（7.17 C：3 窗/句，对比 7.15 全扫 12 窗/句）。
pub const TAIL_WINDOWS: usize = 3;
pub const TAIL_STEP_MS: u64 = 500;
/// VAD 静音确认 / 相邻 SRT 段间隙（F5 假句号拦截、§10.3）。
pub const SILENCE_GAP_MS: u64 = 400;
/// F2 尾裁 ~440ms + 确认窗；末窗取 `end_ms + 456ms`。
pub const CONFIRM_PAD_MS: u64 = 456;
/// §7.17 C 尾部确认窗起点 ≥6.5s；§10.3 首窗 ≥2.0s。
pub const TAIL_START_MS: u64 = 6500;
pub const MIN_PREFIX_MS: u64 = 2000;
/// §10.3 音频分片节拍 200ms。
const POLL: Duration = Duration::from_millis(200);

// ---------------------------------------------------------------------------
// 纯策略层：词元 / mask-k / LocalAgreement-2（零 IO，常规单测全覆盖）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{3040}'..='\u{30ff}' | '\u{ac00}'..='\u{d7af}')
}

/// 英文按空白分词、CJK 逐字成 token；保留字节范围以便 `prefix_text` 原样切回文本。
pub fn tokenize(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut cur: Option<(usize, usize)> = None;
    let flush = |out: &mut Vec<Token>, cur: &mut Option<(usize, usize)>| {
        if let Some((a, b)) = cur.take() {
            out.push(Token {
                text: text[a..b].to_string(),
                start: a,
                end: b,
            });
        }
    };
    for (i, ch) in text.char_indices() {
        if ch.is_whitespace() {
            flush(&mut out, &mut cur);
        } else if is_cjk(ch) {
            flush(&mut out, &mut cur);
            out.push(Token {
                text: ch.to_string(),
                start: i,
                end: i + ch.len_utf8(),
            });
        } else {
            // CJK 之后的标点跟随前一个字，不单独成 token（`"上."` 而非 `"上" + "."`）。
            if let Some(t) = out.last_mut() {
                if t.end == i && (ch.is_ascii_punctuation() || "。，！？；：、".contains(ch))
                {
                    t.end = i + ch.len_utf8();
                    t.text = text[t.start..t.end].to_string();
                    continue;
                }
            }
            match &mut cur {
                Some((_, e)) => *e = i + ch.len_utf8(),
                None => cur = Some((i, i + ch.len_utf8())),
            }
        }
    }
    flush(&mut out, &mut cur);
    out
}

pub fn token_count(text: &str) -> usize {
    tokenize(text).len()
}

/// 取前 n 个 token 的**原文子串**：保真空格与标点，不会因 join 改变文本形态。
pub fn prefix_text(text: &str, n: usize) -> String {
    let t = tokenize(text);
    if t.is_empty() || n == 0 {
        return String::new();
    }
    let end = t[n.min(t.len()) - 1].end;
    text[..end].trim().to_string()
}

/// 最长公共前缀词数（LocalAgreement 的比较口径）。
pub fn lcp_tokens(a: &str, b: &str) -> usize {
    let (x, y) = (tokenize(a), tokenize(b));
    x.iter()
        .zip(y.iter())
        .take_while(|(p, q)| p.text == q.text)
        .count()
}

/// 短句按比例降 k：n≥10 用 k=5，6–9 用 3，≤3 不 mask（否则没内容上屏）。
pub fn mask_k_for(n: usize, k: usize) -> usize {
    if n <= MIN_MASK_K + 1 {
        return 0;
    }
    let kk = if n >= 10 { k } else { SHORT_MASK_K.min(k) };
    kk.min(n.saturating_sub(1))
}

/// 丢掉尾部 k 个词后的冻结前缀（7.17 B/C：k=3~5 时前缀 5/5 逐词一致，k=0 仅 3/5）。
pub fn mask_prefix(text: &str, k: usize) -> String {
    let n = token_count(text);
    prefix_text(text, n.saturating_sub(mask_k_for(n, k)))
}

/// 归一化词元：小写 + 只留字母/数字/CJK（去标点、空白）。批 `--srt` 粗筛与逐段前缀
/// 是两次不同调用，同一句话常在大小写/标点/句末点上不一致（实测定稿率 7/42 的主因之一），
/// 单调前缀比对必须走这把归一化尺而不是逐字节 `starts_with`。
pub fn norm_tokens(text: &str) -> Vec<String> {
    tokenize(text)
        .into_iter()
        .map(|t| {
            t.text
                .chars()
                .filter(|c| c.is_alphanumeric() || is_cjk(*c))
                .flat_map(|c| c.to_lowercase())
                .collect::<String>()
        })
        .filter(|t| !t.is_empty())
        .collect()
}

/// `shown` 的归一化词元是否仍是 `hyp` 的归一化词元前缀（允许标点/大小写/空格差异）。
pub fn consistent_prefix(shown: &str, hyp: &str) -> bool {
    let s = norm_tokens(shown);
    if s.is_empty() {
        return true;
    }
    let h = norm_tokens(hyp);
    h.len() >= s.len() && h.iter().zip(s.iter()).all(|(a, b)| a == b)
}

/// LocalAgreement-2：连续两次假设的 LCP 单调冻结，稳定前缀只增不回退（7.13 实测 0→15）。
#[derive(Debug, Clone, Default)]
pub struct Lsa2 {
    prev: Option<String>,
    agreed: usize,
}

impl Lsa2 {
    pub fn push(&mut self, cur: &str) -> usize {
        if let Some(p) = &self.prev {
            let l = lcp_tokens(p, cur);
            if l > self.agreed {
                self.agreed = l;
            }
        }
        self.prev = Some(cur.to_string());
        self.agreed
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn agreed(&self) -> usize {
        self.agreed
    }
}

fn ends_with_punct(s: &str) -> bool {
    matches!(
        s.trim_end().chars().last(),
        Some('.' | '!' | '?' | '。' | '！' | '？')
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamStats {
    /// 处理的批窗口数。
    pub windows: u64,
    /// 粗筛出的段数。
    pub segments: u64,
    /// 发出的 partial 事件数。
    pub drafts: u64,
    /// 发出的 final 事件数。
    pub finals: u64,
    /// ASR 调用次数（1 次批 SRT + 每句 ≤TAIL_WINDOWS 次确认窗）。
    pub asr_calls: u64,
    /// 被 mask 掉的尾部词数。
    pub mask_tokens: u64,
    /// 末窗确认不可用（空/跑偏）时退回窗口粗筛全文兜底定稿的次数。
    pub final_fallbacks: u64,
    /// 单调前缀违例被丢的帧数（§10.3）。
    pub dropped_frames: u64,
    /// 假句号被静音确认挡住的次数（F5）。
    pub blocked_periods: u64,
    /// 代次变更被丢弃的事件数。
    pub discarded: u64,
    /// ASR / 采集错误数。
    pub errors: u64,
}

#[derive(Debug, Clone)]
struct StreamSeg {
    seq: u64,
    /// 相对**采集起点**的毫秒（§7.8）：多窗口时累加窗口偏移，避免时间轴重叠。
    start_ms: u64,
    end_ms: u64,
    /// 本段所属批窗口的起点偏移；`tail_bounds` 需换算回窗口相对位置给 `stream_prefix`。
    window_offset: u64,
    lang: String,
    /// 批 SRT 粗文本（仅作参考，尾词永不直接上屏）。
    #[cfg_attr(not(test), allow(dead_code))]
    coarse: String,
    /// 已上屏文本（单调前缀基线）。
    shown: String,
    /// 与下一段的静音间隙（VAD 切点确认）。
    gap_ms: u64,
    lsa: Lsa2,
    tail_used: usize,
    finalized: bool,
}

fn event(gen: u64, seg: &StreamSeg, is_final: bool, text: &str) -> live_state::SegmentEvent {
    live_state::SegmentEvent::segment(
        gen,
        seg.seq,
        is_final,
        text,
        &seg.lang,
        seg.start_ms,
        seg.end_ms,
    )
}

/// 增量式切窗状态机：`ingest_srt` 出草稿，`confirm_window` 出定稿。
pub struct StreamSlicer {
    pub gen: u64,
    pub mask_k: usize,
    pub tail_windows: usize,
    pub stats: StreamStats,
    next_seq: u64,
    segs: Vec<StreamSeg>,
}

impl StreamSlicer {
    pub fn new(gen: u64) -> Self {
        StreamSlicer {
            gen,
            mask_k: MASK_K,
            tail_windows: TAIL_WINDOWS,
            stats: StreamStats::default(),
            next_seq: 1,
            segs: Vec::new(),
        }
    }

    pub fn seg_count(&self) -> usize {
        self.segs.len()
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_final(&self, idx: usize) -> bool {
        self.segs.get(idx).map(|s| s.finalized).unwrap_or(false)
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn shown(&self, idx: usize) -> String {
        self.segs
            .get(idx)
            .map(|s| s.shown.clone())
            .unwrap_or_default()
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn coarse(&self, idx: usize) -> String {
        self.segs
            .get(idx)
            .map(|s| s.coarse.clone())
            .unwrap_or_default()
    }

    /// 一次批 `--srt` 粗筛（O1/O2/O3）：mask-k 冻结前缀出 partial；粗文本尾词不直接送译。
    pub fn ingest_srt(
        &mut self,
        segs: &[AsrSeg],
        default_lang: &str,
        offset_ms: u64,
    ) -> Vec<live_state::SegmentEvent> {
        self.stats.windows += 1;
        self.stats.asr_calls += 1; // 一次批调用
        let mut out = Vec::new();
        let mut prev_end = 0u64;
        let mut had_prev = false;
        for s in segs {
            if s.text.trim().is_empty() || s.end_ms <= s.start_ms {
                continue;
            }
            // VAD 切点：相邻 SRT 段的静音间隙；窗口首段视为已确认（起点即静音）。
            let gap = if had_prev {
                s.start_ms.saturating_sub(prev_end)
            } else {
                SILENCE_GAP_MS
            };
            let seq = self.next_seq;
            self.next_seq += 1;
            let n = token_count(&s.text);
            let kk = mask_k_for(n, self.mask_k);
            let draft = mask_prefix(&s.text, self.mask_k);
            self.stats.mask_tokens += kk as u64;
            self.stats.segments += 1;
            let lang = s.lang.clone().unwrap_or_else(|| default_lang.to_string());
            let seg = StreamSeg {
                seq,
                start_ms: s.start_ms.saturating_add(offset_ms),
                end_ms: s.end_ms.saturating_add(offset_ms),
                window_offset: offset_ms,
                lang,
                coarse: s.text.clone(),
                shown: draft.clone(),
                gap_ms: gap,
                lsa: Lsa2::default(),
                tail_used: 0,
                finalized: false,
            };
            if !draft.is_empty() {
                self.stats.drafts += 1;
                out.push(event(self.gen, &seg, false, &draft));
            }
            self.segs.push(seg);
            prev_end = s.end_ms;
            had_prev = true;
        }
        out
    }

    /// 段尾确认窗的毫秒位置：末窗严格 `end_ms + CONFIRM_PAD_MS`，步长 500ms，
    /// 起点 ≥6.5s（7.17 C）/ ≥2.0s（§10.3），最多 `tail_windows` 个。
    pub fn tail_bounds(&self, idx: usize) -> Vec<u64> {
        let Some(seg) = self.segs.get(idx) else {
            return Vec::new();
        };
        let n = self.tail_windows.max(1);
        // `stream_prefix` 作用在**当前批窗口 WAV** 上，位置必须换算回窗口相对毫秒。
        let last = seg
            .end_ms
            .saturating_sub(seg.window_offset)
            .saturating_add(CONFIRM_PAD_MS);
        let floor = TAIL_START_MS.min(last).max(MIN_PREFIX_MS.min(last));
        let mut out = Vec::new();
        for i in 0..n {
            let ms = last.saturating_sub(((n - 1 - i) as u64).saturating_mul(TAIL_STEP_MS));
            if ms >= floor && ms >= MIN_PREFIX_MS.min(last) {
                out.push(ms);
            }
        }
        if out.last() != Some(&last) {
            out.push(last);
        }
        out.truncate(n);
        out
    }

    /// 段起点在当前批窗口 WAV 内的相对毫秒（`stream_prefix` 切片的起点）。
    pub fn seg_start_rel(&self, idx: usize) -> u64 {
        self.segs
            .get(idx)
            .map(|s| s.start_ms.saturating_sub(s.window_offset))
            .unwrap_or(0)
    }

    /// 喂一个段尾前缀假设：LSA-2 冻结 → 单调前缀 → 假句号拦截 → 末窗强制定稿。
    /// `is_last_bound` 由 `run_stream` 按 `tail_bounds` 的实际长度给出（可能少于
    /// `tail_windows`，7.17 C 的「起点 ≥7.0s」即 2 窗）。
    pub fn confirm_window(
        &mut self,
        idx: usize,
        hyp: &str,
        is_last_bound: bool,
    ) -> Vec<live_state::SegmentEvent> {
        if idx >= self.segs.len() {
            return Vec::new();
        }
        let gen = self.gen;
        let tail_windows = self.tail_windows;
        let mut stats = std::mem::take(&mut self.stats);
        stats.asr_calls += 1;
        let mut out = Vec::new();
        {
            let seg = &mut self.segs[idx];
            if seg.finalized {
                self.stats = stats;
                return out;
            }
            seg.tail_used += 1;
            let agreed = seg.lsa.push(hyp);
            let stable = prefix_text(hyp, agreed);
            let is_last = is_last_bound || seg.tail_used >= tail_windows;
            // 单调前缀（§10.3）：按归一化词元比对，允许标点/大小写/空格差异；
            // 真正的回跳（换词/倒序）仍丢帧。
            let monotonic = seg.shown.is_empty()
                || consistent_prefix(&seg.shown, &stable)
                || consistent_prefix(&seg.shown, hyp);
            if !monotonic {
                stats.dropped_frames += 1;
            } else if stable.len() > seg.shown.len()
                && !is_last
                && consistent_prefix(&seg.shown, &stable)
            {
                seg.shown = stable.clone();
                stats.drafts += 1;
                out.push(event(gen, seg, false, &stable));
            }
            // F5：窗口尾假句号须叠加 VAD ≥400ms 静音，且连续两窗仍以该标点结尾（LSA-2）。
            let ends = ends_with_punct(hyp) || ends_with_punct(&stable);
            let silence_ok = seg.gap_ms >= SILENCE_GAP_MS;
            if ends && !silence_ok && !is_last {
                stats.blocked_periods += 1;
            }
            let early = ends && silence_ok && seg.tail_used >= 2;
            if is_last || early {
                // 末窗强制定稿：优先完整前缀假设；假设为空/跑偏（归一化不一致或比已显示更短）
                // 时退回本窗口粗筛全文兜底——整句进翻译好过整句凭空消失。
                let cand = hyp.trim();
                let shown_n = norm_tokens(&seg.shown).len();
                let usable = !cand.is_empty()
                    && consistent_prefix(&seg.shown, cand)
                    && norm_tokens(cand).len() >= shown_n;
                let text = if usable {
                    cand.to_string()
                } else if !seg.coarse.trim().is_empty()
                    && consistent_prefix(&seg.shown, &seg.coarse)
                {
                    stats.final_fallbacks += 1;
                    seg.coarse.trim().to_string()
                } else {
                    seg.shown.clone()
                };
                if !usable {
                    stats.dropped_frames += 1;
                }
                if !text.is_empty() {
                    seg.shown = text.clone();
                    seg.finalized = true;
                    stats.finals += 1;
                    out.push(event(gen, seg, true, &text));
                }
            }
        }
        self.stats = stats;
        out
    }
}

// ---------------------------------------------------------------------------
// IO seam：批窗口源 / 粗筛 / 前缀识别（真机与单测共用同一套编排）
// ---------------------------------------------------------------------------

pub enum WindowPoll {
    Window(PathBuf),
    Pending,
    Eof,
}

pub trait WindowSource: Send {
    fn next_window(&mut self) -> Result<WindowPoll, String>;
}

/// 生产侧按参数选择文件源 / 麦克风源，用 trait 对象统一交给 `run_stream`。
impl WindowSource for Box<dyn WindowSource> {
    fn next_window(&mut self) -> Result<WindowPoll, String> {
        (**self).next_window()
    }
}

pub trait SrtRecognizer: Send {
    fn srt(&self, wav: &Path) -> Result<(Option<String>, Vec<AsrSeg>), String>;
}

pub trait PrefixRecognizer: Send {
    /// 对当前批窗口 WAV 的 `[from_ms, upto_ms)` 切片做前缀识别（`from_ms` = 段首窗口相对毫秒）。
    fn prefix(&self, wav: &Path, from_ms: u64, upto_ms: u64) -> Result<String, String>;
}

pub struct SenseVoiceSrt;
impl SrtRecognizer for SenseVoiceSrt {
    fn srt(&self, wav: &Path) -> Result<(Option<String>, Vec<AsrSeg>), String> {
        asr::stream_srt(wav)
    }
}

pub struct SenseVoicePrefix;
impl PrefixRecognizer for SenseVoicePrefix {
    fn prefix(&self, wav: &Path, from_ms: u64, upto_ms: u64) -> Result<String, String> {
        asr::stream_prefix(wav, from_ms, upto_ms)
    }
}

pub struct FileWindowSource {
    path: PathBuf,
    pcm: bool,
    offset: u64, // 帧
    total: u64,  // 帧
    frames_per_window: u64,
}

impl FileWindowSource {
    pub fn new(path: &Path, window_ms: u64) -> Result<Self, String> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let pcm = ext == "pcm" || ext == "raw";
        let total = if pcm {
            std::fs::metadata(path)
                .map_err(|e| format!("asr_stream: 读取 PCM 失败：{e}"))?
                .len()
                / 2
        } else {
            asr::wav_frames(path)?
        };
        Ok(FileWindowSource {
            path: path.to_path_buf(),
            pcm,
            offset: 0,
            total,
            frames_per_window: asr::ms_to_frames(window_ms.max(1000)),
        })
    }
}

impl WindowSource for FileWindowSource {
    fn next_window(&mut self) -> Result<WindowPoll, String> {
        if self.offset >= self.total {
            return Ok(WindowPoll::Eof);
        }
        let take = self.frames_per_window.min(self.total - self.offset);
        let wav = if self.pcm {
            asr::pcm_window(&self.path, self.offset * 2, take)?
        } else {
            asr::wav_window(&self.path, self.offset, take)?
        };
        self.offset += take;
        Ok(WindowPoll::Window(wav))
    }
}

/// 直播采集：FFmpeg dshow → 持续追加的裸 PCM 文件（与 `voice_start` 同款写法），
/// 累积满一个批窗口才切出 WAV；200ms 节拍轮询，不新起 mpv 音频管道。
pub struct PcmTailSource {
    pcm: PathBuf,
    child: Option<std::process::Child>,
    offset: u64, // 字节
    frames_per_window: u64,
}

impl PcmTailSource {
    pub fn start(window_ms: u64) -> Result<Self, String> {
        let ff = asr::ffmpeg_path()?;
        let dev = asr::dshow_device()?;
        let pcm =
            std::env::temp_dir().join(format!("fluxhub-asr-stream-{}.pcm", std::process::id()));
        let _ = std::fs::remove_file(&pcm);
        let mut cmd = Command::new(&ff);
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "dshow",
            "-i",
        ])
        .arg(format!("audio={dev}"))
        .args(asr::pcm_out_args(SAMPLE_RATE as u32))
        .arg(&pcm)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let child = cmd
            .spawn()
            .map_err(|e| format!("asr_stream: 启动连续采集失败：{e}"))?;
        Ok(PcmTailSource {
            pcm,
            child: Some(child),
            offset: 0,
            frames_per_window: asr::ms_to_frames(window_ms.max(1000)),
        })
    }
}

impl WindowSource for PcmTailSource {
    fn next_window(&mut self) -> Result<WindowPoll, String> {
        let len = std::fs::metadata(&self.pcm).map(|m| m.len()).unwrap_or(0);
        let need = self.frames_per_window * 2;
        if len.saturating_sub(self.offset) >= need {
            let wav = asr::pcm_window(&self.pcm, self.offset, self.frames_per_window)?;
            self.offset += need;
            return Ok(WindowPoll::Window(wav));
        }
        if let Some(c) = self.child.as_mut() {
            if c.try_wait().ok().flatten().is_some() {
                return Ok(WindowPoll::Eof);
            }
        }
        Ok(WindowPoll::Pending)
    }
}

impl Drop for PcmTailSource {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_file(&self.pcm);
    }
}

/// 代次 + 白名单：段事件只进内部通道，绝不 emit 到 `NATIVE_EVENT`（D2 / F12）。
/// `sink` 可注入，让常规单测不碰全局 `SegmentBus`；生产传 `segment_bus().push`。
fn publish<F: Fn(live_state::SegmentEvent) -> bool>(
    events: Vec<live_state::SegmentEvent>,
    stats: &mut StreamStats,
    sink: &F,
    gen_ok: &dyn Fn() -> bool,
) {
    if events.is_empty() {
        return;
    }
    if !gen_ok() {
        stats.discarded += events.len() as u64;
        return;
    }
    for ev in events {
        if !gen_ok() {
            stats.discarded += 1;
            continue;
        }
        sink(ev);
    }
}

/// 生产循环（可注入代次校验）：批窗口 → 粗筛草稿 → 段尾确认窗 → 定稿；stop / 换台即退出。
/// `gen_ok` 让单测不依赖全局 `LIVE_GEN` 的并发 bump（D1 校验口径本身不变）。
pub fn run_stream_checked<S, R, P, F>(
    mut source: S,
    srt: R,
    prefix: P,
    gen: u64,
    mask_k: usize,
    tail_windows: usize,
    stop: Arc<AtomicBool>,
    sink: F,
    report: impl Fn(StreamStats),
    gen_ok: &dyn Fn() -> bool,
) -> StreamStats
where
    S: WindowSource,
    R: SrtRecognizer,
    P: PrefixRecognizer,
    F: Fn(live_state::SegmentEvent) -> bool,
{
    let mut slicer = StreamSlicer::new(gen);
    slicer.mask_k = mask_k;
    slicer.tail_windows = tail_windows;
    // §7.8：段事件时间轴相对采集起点；每处理完一个批窗口累加其真实时长。
    let mut window_offset_ms = 0u64;
    loop {
        if stop.load(Ordering::SeqCst) || !gen_ok() {
            break;
        }
        let wav = match source.next_window() {
            Ok(WindowPoll::Window(w)) => w,
            Ok(WindowPoll::Pending) => {
                std::thread::sleep(POLL);
                continue;
            }
            Ok(WindowPoll::Eof) => break,
            Err(e) => {
                slicer.stats.errors += 1;
                fluxhub::elog!("[asr_stream] 采集失败：{e}");
                break;
            }
        };
        if stop.load(Ordering::SeqCst) || !gen_ok() {
            let _ = std::fs::remove_file(&wav);
            break;
        }
        let (lang, segs) = match srt.srt(&wav) {
            Ok(v) => v,
            Err(e) => {
                slicer.stats.errors += 1;
                fluxhub::elog!("[asr_stream] 批 SRT 粗筛失败：{e}");
                let _ = std::fs::remove_file(&wav);
                continue;
            }
        };
        let window_frames = asr::wav_frames(&wav).unwrap_or(0);
        let first_new = slicer.seg_count();
        let drafts = slicer.ingest_srt(&segs, lang.as_deref().unwrap_or("en"), window_offset_ms);
        publish(drafts, &mut slicer.stats, &sink, gen_ok);
        let n = slicer.seg_count();
        // 只对**本窗口新切出**的段做段尾确认：前缀识别作用在当前窗口 WAV 上，
        // 对旧窗口的段再跑只会把别处语音当假设（单调校验必然失败 → 白烧识别调用：
        // 实测 13 窗口曾跑到 806 次调用，修后应回落到 段数×≤3）。
        for i in first_new..n {
            // 切片起点 = 本段段首（窗口相对）：从 0 起会把前面各段文本算进假设，前缀比对必失配。
            let from = slicer.seg_start_rel(i);
            // 末窗 `end + CONFIRM_PAD_MS` 可能越过本窗口下一段起点（快语速新闻）：对齐段首后
            // 不钳位会把下一段首词并进本段定稿 → 上限钳到下一段起点（不串段）。
            let next_from = if i + 1 < n {
                Some(slicer.seg_start_rel(i + 1))
            } else {
                None
            };
            let bounds = slicer.tail_bounds(i);
            let nb = bounds.len();
            let mut prev_eff: Option<u64> = None;
            for (bi, bound) in bounds.into_iter().enumerate() {
                if stop.load(Ordering::SeqCst) || !gen_ok() {
                    break;
                }
                let eff = match next_from {
                    Some(nx) if nx > from && nx < bound => nx,
                    _ => bound,
                };
                // 相邻多个确认窗钳到同一上限时只调一次；最后一个 bound 仍照常调用以触发末窗强制定稿。
                if Some(eff) == prev_eff && bi + 1 < nb {
                    continue;
                }
                prev_eff = Some(eff);
                if eff <= from {
                    // 空切片：不烧识别调用。
                    continue;
                }
                let hyp = match prefix.prefix(&wav, from, eff) {
                    Ok(t) => t,
                    Err(e) => {
                        slicer.stats.errors += 1;
                        fluxhub::elog!("[asr_stream] 段尾确认窗失败：{e}");
                        continue;
                    }
                };
                let evs = slicer.confirm_window(i, &hyp, bi + 1 == nb);
                publish(evs, &mut slicer.stats, &sink, gen_ok);
            }
        }
        let _ = std::fs::remove_file(&wav);
        window_offset_ms =
            window_offset_ms.saturating_add(window_frames.saturating_mul(1000) / SAMPLE_RATE);
        report(slicer.stats.clone());
    }
    report(slicer.stats.clone());
    slicer.stats.clone()
}

/// 生产入口：代次校验绑定唯一源 `live_state::LIVE_GEN`（D1），
/// 业务主体在 `run_stream_checked`，单测可注入稳定校验避免并发 bump 干扰。
pub fn run_stream<S, R, P, F>(
    source: S,
    srt: R,
    prefix: P,
    gen: u64,
    mask_k: usize,
    tail_windows: usize,
    stop: Arc<AtomicBool>,
    sink: F,
    report: impl Fn(StreamStats),
) -> StreamStats
where
    S: WindowSource,
    R: SrtRecognizer,
    P: PrefixRecognizer,
    F: Fn(live_state::SegmentEvent) -> bool,
{
    run_stream_checked(
        source,
        srt,
        prefix,
        gen,
        mask_k,
        tail_windows,
        stop,
        sink,
        report,
        &|| live_state::gen_matches(gen),
    )
}

// ---------------------------------------------------------------------------
// 全局作业与宿主命令
// ---------------------------------------------------------------------------

struct Job {
    stop: Arc<AtomicBool>,
    gen: u64,
    /// 作业令牌：重排（换台自动续上）时旧线程可能晚于新作业退出，收尾必须凭令牌确认
    /// 自己仍是当前作业，不能把新作业的 JOB/状态清掉。
    token: u64,
}

static NEXT_JOB_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// 仅当 `token` 仍是当前作业时才清槽（防旧线程误清刚起的新作业）。
fn clear_job_if_token(token: u64) -> bool {
    if let Ok(mut g) = JOB.lock() {
        if g.as_ref().map(|j| j.token) == Some(token) {
            *g = None;
            return true;
        }
    }
    false
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static STATS: Mutex<StreamStats> = Mutex::new(StreamStats {
    windows: 0,
    segments: 0,
    drafts: 0,
    finals: 0,
    asr_calls: 0,
    mask_tokens: 0,
    final_fallbacks: 0,
    dropped_frames: 0,
    blocked_periods: 0,
    discarded: 0,
    errors: 0,
});
static STATUS: Mutex<Value> = Mutex::new(Value::Null);

fn set_status(v: Value) {
    if let Ok(mut s) = STATUS.lock() {
        *s = v;
    }
}

/// `asr_stream_start { path?, windowMs?, maskK?, tailWindows?, lang? }`。
/// `path` 给定时走文件/PCM 窗口源（真机复验与运维）；不给则 FFmpeg dshow 连续采集。
pub fn start(app: &AppHandle, args: &Value) -> Result<Value, String> {
    if JOB.lock().map(|g| g.is_some()).unwrap_or(false) {
        return Ok(status());
    }
    if !fluxhub::shell::host_api::plugin_enabled(asr::PLUGIN_ID) {
        return Err("com.acme.asr 未启用：请先到「插件市场 → 本地 ASR 语音识别」启用".into());
    }
    // D6：编排者必须先开，否则段事件无人消费，SegmentBus 会积压到 64 上限。
    if live_bilingual::status()["on"] != true {
        return Err("请先开启「直播双轨」，再启动实时语音识别流".into());
    }
    let window_ms = args
        .get("windowMs")
        .and_then(Value::as_u64)
        .unwrap_or(BATCH_WINDOW_MS)
        .clamp(2000, 60_000);
    let mask_k = args
        .get("maskK")
        .and_then(Value::as_u64)
        .unwrap_or(MASK_K as u64)
        .clamp(2, 7) as usize;
    let tail_windows = args
        .get("tailWindows")
        .and_then(Value::as_u64)
        .unwrap_or(TAIL_WINDOWS as u64)
        .clamp(1, 3) as usize;
    let gen = live_state::current_gen(); // D1：只读单一代次源，不自行 bump
    let token = NEXT_JOB_TOKEN.fetch_add(1, Ordering::SeqCst);
    let stop = Arc::new(AtomicBool::new(false));
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .trim_matches('"')
        .to_string();
    let is_file = !path.is_empty();
    {
        let mut g = JOB
            .lock()
            .map_err(|_| "asr_stream 状态锁已污染".to_string())?;
        *g = Some(Job {
            stop: Arc::clone(&stop),
            gen,
            token,
        });
    }
    let app2 = app.clone();
    let stop2 = Arc::clone(&stop);
    let spawn = std::thread::Builder::new().name("fluxhub-asr-stream".into()).spawn(move || {
        let make = |window_ms: u64| -> Result<Box<dyn WindowSource>, String> {
            if path.is_empty() {
                Ok(Box::new(PcmTailSource::start(window_ms)?))
            } else {
                Ok(Box::new(FileWindowSource::new(Path::new(&path), window_ms)?))
            }
        };
        let source = match make(window_ms) {
            Ok(s) => s,
            Err(e) => {
                fluxhub::elog!("[asr_stream] 采集源启动失败：{e}");
                engine::emit_live_state(&app2, "live.error", json!({
                    "code": "E_ASR_STREAM_SOURCE", "detail": e, "gen": gen,
                }));
                // 直播错误播报（P1，live 场景；空文案由生产者回退默认文案；默认关闭时调度器丢弃）。
                crate::announce_producer::live_error("");
                if clear_job_if_token(token) {
                    set_status(json!({ "on": false, "phase": "error", "gen": gen, "error": e }));
                }
                return;
            }
        };
        let stats = run_stream(
            source, SenseVoiceSrt, SenseVoicePrefix, gen, mask_k, tail_windows,
            stop2, |ev| live_state::segment_bus().push(ev),
            |s| { if let Ok(mut g) = STATS.lock() { *g = s; } },
        );
        if clear_job_if_token(token) {
            set_status(json!({ "on": false, "phase": "stopped", "gen": gen }));
            engine::emit_live_state(&app2, "asr.state", json!({
                "phase": "stopped", "gen": gen, "segments": stats.segments, "finals": stats.finals,
            }));
        }
        fluxhub::elog!(
            "[asr_stream] done gen={gen} windows={} segments={} drafts={} finals={} calls={} fallbacks={}",
            stats.windows, stats.segments, stats.drafts, stats.finals, stats.asr_calls,
            stats.final_fallbacks
        );
    });
    if let Err(e) = spawn {
        if let Ok(mut g) = JOB.lock() {
            *g = None;
        }
        return Err(format!("asr_stream: 启动工作线程失败：{e}"));
    }
    engine::emit_live_state(
        app,
        "asr.state",
        json!({ "phase": "streaming", "gen": gen }),
    );
    set_status(json!({
        "on": true, "phase": "streaming", "gen": gen,
        "windowMs": window_ms, "maskK": mask_k, "tailWindows": tail_windows,
        "source": if is_file { "file" } else { "dshow" },
    }));
    Ok(status())
}

/// 停流：只置 stop 标志，不 bump 代次（换台由 `live_bilingual::stop` / `play_open` 统一 bump）。
pub fn stop() -> Result<Value, String> {
    let job = JOB
        .lock()
        .map_err(|_| "asr_stream 状态锁已污染".to_string())?
        .take();
    if let Some(j) = job {
        j.stop.store(true, Ordering::SeqCst);
        set_status(json!({ "on": false, "phase": "stopping", "gen": j.gen }));
    }
    Ok(status())
}

/// 退出应用时收尾，不留孤儿 FFmpeg。
pub fn shutdown() {
    if let Ok(mut g) = JOB.lock() {
        if let Some(j) = g.take() {
            j.stop.store(true, Ordering::SeqCst);
        }
    }
}

pub fn status() -> Value {
    let job = JOB.lock().ok().and_then(|g| g.as_ref().map(|j| j.gen));
    let stats = STATS.lock().map(|s| s.clone()).unwrap_or_default();
    let state = STATUS.lock().map(|s| s.clone()).unwrap_or(Value::Null);
    json!({
        "on": job.is_some(),
        "gen": live_state::current_gen(),
        "jobGen": job,
        "phase": state.get("phase").and_then(Value::as_str).unwrap_or(if job.is_some() { "streaming" } else { "off" }),
        "source": state.get("source").and_then(Value::as_str).unwrap_or(""),
        "windowMs": state.get("windowMs").and_then(Value::as_u64).unwrap_or(BATCH_WINDOW_MS),
        "maskK": state.get("maskK").and_then(Value::as_u64).unwrap_or(MASK_K as u64),
        "tailWindows": state.get("tailWindows").and_then(Value::as_u64).unwrap_or(TAIL_WINDOWS as u64),
        "windows": stats.windows,
        "segments": stats.segments,
        "drafts": stats.drafts,
        "finals": stats.finals,
        "asrCalls": stats.asr_calls,
        "maskTokens": stats.mask_tokens,
        "finalFallbacks": stats.final_fallbacks,
        "droppedFrames": stats.dropped_frames,
        "blockedPeriods": stats.blocked_periods,
        "discarded": stats.discarded,
        "errors": stats.errors,
        "segmentLen": live_state::segment_bus().len(),
        "segmentDropped": live_state::segment_bus().dropped(),
    })
}

// ---------------------------------------------------------------------------
// 单测：策略层零 IO；注入假源/假识别器验证编排、代次与「不 emit」
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn seg(seq: u32, start: u64, end: u64, text: &str, lang: Option<&str>) -> AsrSeg {
        AsrSeg {
            seq,
            start_ms: start,
            end_ms: end,
            text: text.into(),
            lang: lang.map(str::to_string),
        }
    }

    const REF: &str =
        "A chieftain called for the young boy and gave him fifty bright pieces of gold.";

    #[test]
    fn tokenize_keeps_byte_ranges_and_prefix_is_verbatim() {
        let t = tokenize("The rain 落在窗上.");
        assert_eq!(
            t.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(),
            vec!["The", "rain", "落", "在", "窗", "上."]
        );
        assert_eq!(prefix_text("The rain 落在窗上.", 3), "The rain 落");
        assert_eq!(token_count(REF), 15, "与 7.13 的 15 词口径一致");
    }

    #[test]
    fn mask_k_drops_tail_and_scales_for_short_sentences() {
        assert_eq!(
            mask_prefix(REF, 5),
            "A chieftain called for the young boy and gave him"
        );
        assert_eq!(mask_k_for(15, 5), 5);
        assert_eq!(mask_k_for(8, 5), 3, "6–9 词按比例降到 3");
        assert_eq!(mask_k_for(3, 5), 0, "≤3 词不 mask，否则没内容上屏");
        assert_eq!(mask_prefix("Hello there.", 5), "Hello there.");
        assert_eq!(
            mask_prefix("One two three four five six.", 5),
            "One two three"
        );
        assert_eq!(lcp_tokens("A chieftain called", "A chieftain code"), 2);
    }

    #[test]
    fn lsa2_freezes_monotonic_prefix_without_regression() {
        let mut l = Lsa2::default();
        let hyps: Vec<String> = vec![
            prefix_text(REF, 2),
            prefix_text(REF, 4),
            "A chieftain code".into(),
            prefix_text(REF, 8),
            prefix_text(REF, 12),
            REF.into(),
            REF.into(),
        ];
        let mut last = 0;
        for h in &hyps {
            let a = l.push(h);
            assert!(a >= last, "稳定前缀单调不回退");
            last = a;
        }
        assert_eq!(l.agreed(), 15, "7.13 实测全句 15/15 定稿");
    }

    #[test]
    fn coarse_srt_emits_only_masked_draft_never_final() {
        let mut s = StreamSlicer::new(4);
        let evs = s.ingest_srt(&[seg(1, 800, 6720, REF, Some("en"))], "en", 0);
        assert_eq!(evs.len(), 1);
        assert!(!evs[0].is_final, "粗文本尾词永不直接定稿 / 送译（F2）");
        assert_eq!(evs[0].text, mask_prefix(REF, MASK_K));
        assert_eq!(evs[0].gen, 4);
        assert_eq!(evs[0].seq, 1);
        assert_eq!(evs[0].lang, "en");
        assert_eq!(evs[0].start_ms, 800);
        assert_eq!(evs[0].end_ms, 6720);
        assert_eq!(s.stats.asr_calls, 1, "批 SRT 只算 1 次调用");
        assert_eq!(s.stats.mask_tokens, 5);
        assert_eq!(s.coarse(0), REF, "粗文本只留作参考");
        assert_eq!(s.shown(0), mask_prefix(REF, MASK_K));
    }

    #[test]
    fn tail_bounds_are_frame_exact_and_bounded_to_three() {
        let mut s = StreamSlicer::new(1);
        s.ingest_srt(&[seg(1, 800, 6720, REF, None)], "en", 0);
        let b = s.tail_bounds(0);
        assert!(b.len() <= TAIL_WINDOWS, "每句 ≤3 个确认窗（7.17 C：12→3）");
        assert_eq!(
            b.last(),
            Some(&(6720 + CONFIRM_PAD_MS)),
            "末窗 = VAD end + 456ms"
        );
        assert!(b[0] >= TAIL_START_MS, "尾部确认窗起点 ≥6.5s");
        assert!(b.windows(2).all(|w| w[1] - w[0] == TAIL_STEP_MS));
        for ms in &b {
            assert_eq!(
                asr::ms_to_frames(*ms),
                (*ms * 16000 + 500) / 1000,
                "F6 整数帧"
            );
        }
        assert_eq!(s.tail_bounds(9), Vec::<u64>::new());
    }

    #[test]
    fn three_tail_windows_finalize_same_seq_and_cap_asr_calls() {
        let mut s = StreamSlicer::new(9);
        s.ingest_srt(&[seg(1, 800, 6720, REF, None)], "en", 0);
        let b = s.tail_bounds(0);
        let mut finals = Vec::new();
        for (i, ms) in b.iter().enumerate() {
            let hyp = prefix_text(REF, 10 + i.min(5));
            let evs = s.confirm_window(0, &hyp, i + 1 == b.len());
            finals.extend(evs.into_iter().filter(|e| e.is_final));
            let _ = ms;
        }
        assert_eq!(
            s.stats.asr_calls,
            1 + b.len() as u64,
            "1 批 SRT + ≤3 确认窗"
        );
        assert!(s.is_final(0), "末窗强制定稿");
        assert_eq!(finals.len(), 1, "同 seq 只定稿一次");
        assert_eq!(finals[0].seq, 1, "partial/final 同 seq 覆盖关系");
        assert_eq!(finals[0].gen, 9);
        assert_eq!(s.stats.finals, 1);
    }

    #[test]
    fn vad_gap_blocks_fake_period_until_silence_confirmed() {
        // 相邻段间隙 0ms（无 VAD 静音确认）：句末标点不得提前定稿。
        let mut s = StreamSlicer::new(1);
        s.ingest_srt(
            &[
                seg(1, 0, 3000, "The boy.", Some("en")),
                seg(2, 3000, 6000, "He ran home.", Some("en")),
            ],
            "en",
            0,
        );
        assert_eq!(s.seg_count(), 2);
        // 第二段的 gap = 3000 - 3000 = 0ms
        let evs = s.confirm_window(1, "He ran home.", false);
        assert!(evs.iter().all(|e| !e.is_final), "假句号被挡住（F5）");
        assert_eq!(s.stats.blocked_periods, 1);
        // 有 2260ms 静音间隙时，第二窗仍以句号结尾即可定稿。
        let mut s2 = StreamSlicer::new(1);
        s2.ingest_srt(
            &[
                seg(1, 0, 3000, "The boy.", Some("en")),
                seg(2, 5260, 8260, "He ran home.", Some("en")),
            ],
            "en",
            0,
        );
        let a = s2.confirm_window(1, "He ran home", false);
        assert!(a.iter().all(|e| !e.is_final));
        let b = s2.confirm_window(1, "He ran home.", false);
        assert!(
            b.iter().any(|e| e.is_final),
            "≥400ms 静音 + LSA-2 确认后定稿"
        );
        assert_eq!(s2.stats.blocked_periods, 0);
    }

    #[test]
    fn reordered_hypothesis_never_rewrites_shown_text_and_falls_back_to_coarse() {
        let mut s = StreamSlicer::new(1);
        s.ingest_srt(&[seg(1, 0, 7000, REF, None)], "en", 0);
        let shown = s.shown(0);
        assert!(shown.starts_with("A chieftain"));
        let evs = s.confirm_window(0, "Completely different words here.", true);
        assert!(s.stats.dropped_frames >= 1, "回跳帧记丢帧");
        assert_eq!(s.stats.final_fallbacks, 1, "确认不可用 → 退回粗筛全文兜底");
        let fin = evs.iter().find(|e| e.is_final).expect("末窗仍定稿（不整句丢失）");
        assert_eq!(fin.text, REF, "兜底文本是粗筛全文，绝不是跑偏假设");
        assert_eq!(s.shown(0), REF, "已显示前缀只能被一致文本扩展");
    }

    #[test]
    fn punctuation_and_case_differences_do_not_block_finalization() {
        // 批 SRT 与逐段前缀是两次调用：标点/大小写不同不得再误判回跳。
        let mut s = StreamSlicer::new(1);
        s.ingest_srt(&[seg(1, 0, 7000, REF, None)], "en", 0);
        let hyp = "a CHIEFTAIN called for the young boy and gave him fifty bright pieces of gold";
        let evs = s.confirm_window(0, hyp, true);
        let fin = evs.iter().find(|e| e.is_final).expect("标点/大小写差异仍定稿");
        assert_eq!(fin.text, hyp, "定稿采用确认窗完整假设");
        assert_eq!(s.stats.final_fallbacks, 0);
        assert_eq!(s.stats.dropped_frames, 0);
        assert!(consistent_prefix("Hello, world.", "hello world"));
        assert!(!consistent_prefix("Hello, world.", "world hello"));
    }

    #[test]
    fn empty_prefix_falls_back_to_coarse_text() {
        let mut s = StreamSlicer::new(1);
        s.ingest_srt(&[seg(1, 0, 7000, REF, None)], "en", 0);
        let evs = s.confirm_window(0, "   ", true);
        let fin = evs.iter().find(|e| e.is_final).expect("空假设也兜底定稿");
        assert_eq!(fin.text, REF);
        assert_eq!(s.stats.final_fallbacks, 1);
    }

    #[test]
    fn multi_window_timeline_offsets_do_not_overlap() {
        let mut s = StreamSlicer::new(1);
        let a = s.ingest_srt(&[seg(1, 800, 6720, REF, None)], "en", 0);
        let b = s.ingest_srt(&[seg(1, 800, 6720, REF, None)], "en", 30_000);
        assert_eq!(a[0].start_ms, 800);
        assert_eq!(
            b[0].start_ms, 30_800,
            "§7.8 时间轴相对采集起点，不重复从 0 起"
        );
        assert_eq!(b[0].end_ms, 36_720);
        assert!(b[0].start_ms > a[0].end_ms);
        assert_eq!(s.tail_bounds(1), s.tail_bounds(0), "确认窗仍是窗口相对位置");
    }

    #[test]
    fn seq_is_monotonic_and_lang_falls_back_to_config() {
        let mut s = StreamSlicer::new(3);
        let evs = s.ingest_srt(
            &[
                seg(7, 0, 3000, "First sentence goes here.", None),
                seg(9, 5260, 8260, "Second sentence goes here.", Some("ja")),
            ],
            "en",
            0,
        );
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].seq, 1);
        assert_eq!(evs[1].seq, 2, "seq 由生产者单调递增，不用 SRT 内部序号");
        assert_eq!(evs[0].lang, "en", "无标签回退配置语种（§7.8）");
        assert_eq!(evs[1].lang, "ja", "<|ja|> 直接定 from（O3）");
    }

    // --- 注入式编排：不联网、不起进程、不 emit ---

    struct FakeSource(Vec<PathBuf>, usize);
    impl WindowSource for FakeSource {
        fn next_window(&mut self) -> Result<WindowPoll, String> {
            if self.1 >= self.0.len() {
                return Ok(WindowPoll::Eof);
            }
            let p = self.0[self.1].clone();
            self.1 += 1;
            Ok(WindowPoll::Window(p))
        }
    }

    struct FakeSrt(Vec<AsrSeg>);
    impl SrtRecognizer for FakeSrt {
        fn srt(&self, _w: &Path) -> Result<(Option<String>, Vec<AsrSeg>), String> {
            Ok((Some("en".into()), self.0.clone()))
        }
    }

    struct FakePrefix(Arc<AtomicUsize>);
    impl PrefixRecognizer for FakePrefix {
        fn prefix(&self, _w: &Path, _from: u64, _ms: u64) -> Result<String, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(REF.to_string())
        }
    }

    #[test]
    fn run_stream_pushes_internal_sink_and_never_emits() {
        let gen = live_state::current_gen();
        let got = Arc::new(Mutex::new(Vec::<live_state::SegmentEvent>::new()));
        let g2 = Arc::clone(&got);
        let sink = move |ev: live_state::SegmentEvent| {
            g2.lock().unwrap().push(ev);
            true
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let tmp = std::env::temp_dir().join("fluxhub-asr-stream-fake.wav");
        let stats = run_stream(
            FakeSource(vec![tmp], 0),
            FakeSrt(vec![seg(1, 800, 6720, REF, Some("en"))]),
            FakePrefix(Arc::clone(&calls)),
            gen,
            MASK_K,
            TAIL_WINDOWS,
            Arc::new(AtomicBool::new(false)),
            sink,
            |_| {},
        );
        let got = got.lock().unwrap();
        assert!(got.iter().any(|e| !e.is_final), "mask-k 草稿入队");
        assert!(got.iter().any(|e| e.is_final), "末窗定稿入队");
        assert!(got.iter().all(|e| e.gen == gen));
        assert_eq!(stats.asr_calls, 1 + calls.load(Ordering::SeqCst) as u64);
        assert!(
            calls.load(Ordering::SeqCst) <= TAIL_WINDOWS,
            "每句确认窗 ≤3"
        );
        // D2/F12：段事件属内部 topic，生产实现只 push SegmentBus，不进宿主事件频道。
        assert!(live_state::is_internal_topic("asr.segment"));
        assert!(!live_state::is_live_topic("asr.segment"));
        assert_eq!(
            live_state::LIVE_TOPICS,
            &[
                "asr.state",
                "mt.state",
                "live.error",
                "voice.intent",
                "voice.ended"
            ]
        );
    }

    #[test]
    fn stop_flag_ends_stream_without_extra_windows() {
        let gen = live_state::current_gen();
        let stop = Arc::new(AtomicBool::new(true));
        let stats = run_stream(
            FakeSource(vec![], 0),
            FakeSrt(vec![]),
            FakePrefix(Arc::new(AtomicUsize::new(0))),
            gen,
            MASK_K,
            TAIL_WINDOWS,
            stop,
            |_| true,
            |_| {},
        );
        assert_eq!(stats.windows, 0);
        assert_eq!(stats.asr_calls, 0);
    }

    #[test]
    fn stale_gen_discards_events_and_stops_producing() {
        let gen = live_state::current_gen();
        let pushed = Arc::new(AtomicUsize::new(0));
        let p2 = Arc::clone(&pushed);
        let sink = move |_ev: live_state::SegmentEvent| {
            p2.fetch_add(1, Ordering::SeqCst);
            true
        };
        let stale = gen.wrapping_add(7);
        let stats = run_stream(
            FakeSource(
                vec![std::env::temp_dir().join("fluxhub-asr-stream-stale.wav")],
                0,
            ),
            FakeSrt(vec![seg(1, 800, 6720, REF, None)]),
            FakePrefix(Arc::new(AtomicUsize::new(0))),
            stale,
            MASK_K,
            TAIL_WINDOWS,
            Arc::new(AtomicBool::new(false)),
            sink,
            |_| {},
        );
        assert_eq!(stats.windows, 0, "代次不符时循环立即退出（D1）");
        assert_eq!(pushed.load(Ordering::SeqCst), 0, "旧代次不得写段事件");
    }

    #[test]
    fn publish_counts_stale_events_as_discarded() {
        let mut stats = StreamStats::default();
        let stale = live_state::current_gen().wrapping_add(3);
        let pushed = Arc::new(AtomicUsize::new(0));
        let p2 = Arc::clone(&pushed);
        let sink = move |_ev: live_state::SegmentEvent| {
            p2.fetch_add(1, Ordering::SeqCst);
            true
        };
        let ev = live_state::SegmentEvent::segment(stale, 1, true, "x", "en", 0, 1);
        publish(vec![ev.clone(), ev], &mut stats, &sink, &|| false);
        assert_eq!(stats.discarded, 2);
        assert_eq!(pushed.load(Ordering::SeqCst), 0);
    }

    /// 手写 44 字节 WAV 头 + 静音 PCM，供纯内存编排测试计算真实窗口帧数。
    fn write_minimal_wav(p: &Path, frames: u64) {
        let n = frames as usize * 2;
        let mut b = Vec::with_capacity(44 + n);
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + n as u32).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&16000u32.to_le_bytes());
        b.extend_from_slice(&32000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(n as u32).to_le_bytes());
        b.resize(44 + n, 0);
        std::fs::write(p, b).unwrap();
    }

    #[test]
    fn run_stream_accumulates_window_offsets_for_timeline() {
        let dir =
            std::env::temp_dir().join(format!("fluxhub-asr-stream-offset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let w1 = dir.join("w1.wav");
        let w2 = dir.join("w2.wav");
        write_minimal_wav(&w1, 16000); // 1s
        write_minimal_wav(&w2, 16000);
        let got = Arc::new(Mutex::new(Vec::<live_state::SegmentEvent>::new()));
        let g2 = Arc::clone(&got);
        let sink = move |ev: live_state::SegmentEvent| {
            g2.lock().unwrap().push(ev);
            true
        };
        let gen = live_state::current_gen();
        // 注入稳定代次校验：本测试只验时间轴偏移，不受并发 bump 全局 LIVE_GEN 影响。
        run_stream_checked(
            FakeSource(vec![w1, w2], 0),
            FakeSrt(vec![seg(1, 100, 900, REF, Some("en"))]),
            FakePrefix(Arc::new(AtomicUsize::new(0))),
            gen,
            MASK_K,
            TAIL_WINDOWS,
            Arc::new(AtomicBool::new(false)),
            sink,
            |_| {},
            &|| true,
        );
        let got = got.lock().unwrap();
        let starts: Vec<u64> = got
            .iter()
            .filter(|e| !e.is_final)
            .map(|e| e.start_ms)
            .collect();
        assert!(starts.contains(&100), "首窗口按原时间轴");
        assert!(starts.contains(&1100), "次窗口累加 1000ms 偏移，ASS 不串轨");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_confirmation_only_runs_for_segments_of_the_current_window() {
        // 两个窗口各 1 句：确认窗只对本窗口新切出的段跑（每段 ≤ TAIL_WINDOWS 次），
        // 不再把上一窗口的段拖进本窗口重跑前缀识别（曾把 calls 放大到 806）。
        let dir =
            std::env::temp_dir().join(format!("fluxhub-asr-stream-cwin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let w1 = dir.join("w1.wav");
        let w2 = dir.join("w2.wav");
        write_minimal_wav(&w1, 16000);
        write_minimal_wav(&w2, 16000);
        let calls = Arc::new(AtomicUsize::new(0));
        let gen = live_state::current_gen();
        let stats = run_stream_checked(
            FakeSource(vec![w1, w2], 0),
            FakeSrt(vec![seg(1, 100, 900, REF, Some("en"))]),
            FakePrefix(Arc::clone(&calls)),
            gen,
            MASK_K,
            TAIL_WINDOWS,
            Arc::new(AtomicBool::new(false)),
            |_| true,
            |_| {},
            &|| true,
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2, "两窗口各 1 次确认，不上溯旧段");
        assert_eq!(stats.asr_calls, 4, "2 次批粗筛 + 2 次确认");
        assert_eq!(stats.finals, 2, "两句都定稿");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frame_conversion_is_integer_and_has_no_left_padding() {
        assert_eq!(asr::ms_to_frames(1000), 16000);
        assert_eq!(asr::ms_to_frames(1), 16); // (16+500)/1000 = 0? 实际 16500/1000=16
        assert_eq!(asr::ms_to_frames(6720), 107520);
        assert_eq!(asr::ms_to_frames(6720 + CONFIRM_PAD_MS), 114816);
        // F6：起点严格用 start_ms 换算的样本索引，不加 100ms 左 padding。
        assert_eq!(asr::ms_to_frames(800), 12800);
        assert_eq!(asr::ms_to_frames(900) - asr::ms_to_frames(800), 1600);
    }

    /// 真机闭环：真实 SenseVoice + 本机 5 句连续流夹具（long.wav），验证 SRT 粗筛 →
    /// mask-k 草稿 → 段尾确认窗 → final 事件进 SegmentBus。需 `FLUXHUB_ASR_FIXTURE` 指定 wav。
    #[test]
    #[ignore = "live: 需本机 SenseVoice 与 FLUXHUB_ASR_FIXTURE 指向 16k/mono WAV"]
    fn asr_stream_real_srt_and_tail_confirm() {
        let fixture = std::env::var("FLUXHUB_ASR_FIXTURE").expect("FLUXHUB_ASR_FIXTURE");
        let path = PathBuf::from(&fixture);
        let gen = live_state::current_gen();
        let source = FileWindowSource::new(&path, BATCH_WINDOW_MS).unwrap();
        let got = Arc::new(Mutex::new(Vec::<live_state::SegmentEvent>::new()));
        let g2 = Arc::clone(&got);
        let sink = move |ev: live_state::SegmentEvent| {
            g2.lock().unwrap().push(ev);
            true
        };
        let stats = run_stream(
            source,
            SenseVoiceSrt,
            SenseVoicePrefix,
            gen,
            MASK_K,
            TAIL_WINDOWS,
            Arc::new(AtomicBool::new(false)),
            sink,
            |_| {},
        );
        assert!(stats.windows >= 1);
        assert!(stats.segments >= 1, "真机 --srt 应至少出 1 段");
        let got = got.lock().unwrap();
        let mut finals = 0;
        for e in got.iter() {
            assert_eq!(e.gen, gen);
            if e.is_final {
                finals += 1;
            }
        }
        assert!(finals >= 1, "末窗强制定稿应有 final 事件");
        assert!(
            stats.asr_calls <= 1 + stats.segments as u64 * TAIL_WINDOWS as u64,
            "每句 ≤3 确认窗（7.17 C）"
        );
    }

    // --- 段尾确认切片起点对齐段首（ASR 兜底回归） ---

    const MULTI_SEG_TEXTS: [&str; 3] = [
        "A chieftain called for the young boy.",
        "Second speaker talks about weather.",
        "Third line closes the window.",
    ];

    /// 记录每次 `(from_ms, upto_ms)`，并按窗口相对起点 `from` 返回对应段全文的假前缀识别器。
    struct RecordingPrefix {
        calls: Arc<Mutex<Vec<(u64, u64)>>>,
        table: Vec<(u64, &'static str)>,
    }

    impl PrefixRecognizer for RecordingPrefix {
        fn prefix(&self, _w: &Path, from_ms: u64, upto_ms: u64) -> Result<String, String> {
            self.calls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((from_ms, upto_ms));
            self.table
                .iter()
                .find(|(rel, _)| *rel == from_ms)
                .map(|(_, text)| (*text).to_string())
                .ok_or_else(|| format!("unexpected prefix slice from={from_ms} upto={upto_ms}"))
        }
    }

    #[test]
    fn seg_start_rel_is_window_relative_and_saturates() {
        let mut s = StreamSlicer::new(1);
        // 第 2 个批窗口（offset=30000ms）：段落在 1000–3000ms（全局 31000–33000）。
        s.ingest_srt(
            &[seg(1, 1000, 3000, "Window two opens here.", Some("en"))],
            "en",
            30_000,
        );
        assert_eq!(
            s.seg_start_rel(0),
            1000,
            "from 必须是窗口相对起点（start_ms - window_offset）"
        );
        assert_eq!(s.seg_start_rel(1), 0, "越界 idx 兜底 0");
        assert_eq!(s.seg_start_rel(usize::MAX), 0, "极大越界 idx 兜底 0");
        // 边界：start_ms < window_offset 饱和归 0，不得回绕成巨大 u64。
        s.segs.push(StreamSeg {
            seq: 99,
            start_ms: 2000,
            end_ms: 4000,
            window_offset: 5000,
            lang: "en".into(),
            coarse: String::new(),
            shown: String::new(),
            gap_ms: 0,
            lsa: Lsa2::default(),
            tail_used: 0,
            finalized: false,
        });
        assert_eq!(s.seg_start_rel(1), 0, "start_ms < window_offset 必须饱和到 0");
    }

    /// 核心回归：同一窗口 3 段各自从本段窗口相对起点切片确认；不再整窗从 0 切片，
    /// 否则第 2/3 段确认假设必然失配 → 整段掉进粗文本兜底。
    #[test]
    fn multi_segment_window_confirms_each_segment_from_its_own_start() {
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-asr-stream-ownstart-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("window.wav");
        write_minimal_wav(&wav, 16_000 * 10); // 单窗口 10s
        let segs_fixture = vec![
            seg(1, 0, 3000, MULTI_SEG_TEXTS[0], Some("en")),
            seg(2, 4000, 6000, MULTI_SEG_TEXTS[1], Some("en")),
            seg(3, 7000, 9000, MULTI_SEG_TEXTS[2], Some("en")),
        ];
        let gen = live_state::current_gen();
        let calls = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let got = Arc::new(Mutex::new(Vec::<live_state::SegmentEvent>::new()));
        let g2 = Arc::clone(&got);
        let sink = move |ev: live_state::SegmentEvent| {
            g2.lock().unwrap_or_else(|p| p.into_inner()).push(ev);
            true
        };
        let prefix = RecordingPrefix {
            calls: Arc::clone(&calls),
            table: vec![
                (0, MULTI_SEG_TEXTS[0]),
                (4000, MULTI_SEG_TEXTS[1]),
                (7000, MULTI_SEG_TEXTS[2]),
            ],
        };
        let stats = run_stream_checked(
            FakeSource(vec![wav], 0),
            FakeSrt(segs_fixture.clone()),
            prefix,
            gen,
            MASK_K,
            TAIL_WINDOWS,
            Arc::new(AtomicBool::new(false)),
            sink,
            |_| {},
            &|| true,
        );

        // 1) 每次确认调用的 from 对齐被确认段的窗口相对起点（本窗口 offset=0 ⇒ 即段 start_ms）
        let calls = calls.lock().unwrap_or_else(|p| p.into_inner());
        let froms: Vec<u64> = calls.iter().map(|(from, _)| *from).collect();
        let mut uniq = froms.clone();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(
            uniq,
            vec![0u64, 4000, 7000],
            "第 2/3 段 from 必须等于各自 start_ms - window_offset（4000/7000），不得再从 0 起切"
        );
        assert!(
            froms.contains(&4000) && froms.contains(&7000),
            "第 2/3 段确认起点不得为 0：{froms:?}"
        );
        for (from, upto) in calls.iter() {
            assert!(
                upto > from,
                "空切片 bound <= from 必须跳过不调用：from={from} upto={upto}"
            );
        }
        // 2) 调用次数 ≤ 各段 bounds.len() 之和且 > 0
        let mut probe = StreamSlicer::new(gen);
        probe.ingest_srt(&segs_fixture, "en", 0);
        let bound_sum: usize = (0..probe.seg_count())
            .map(|i| probe.tail_bounds(i).len())
            .sum();
        assert!(
            !calls.is_empty() && calls.len() <= bound_sum,
            "确认调用应 >0 且 ≤ 各段 bounds.len() 之和（实际 {} / 上界 {}）",
            calls.len(),
            bound_sum
        );
        drop(calls);

        // 3) 三段各自定稿：无兜底、无丢帧
        assert_eq!(stats.finals, 3, "三段各定稿一次");
        assert_eq!(stats.final_fallbacks, 0, "起点对齐后假设可用，不落粗文本兜底");
        assert_eq!(stats.dropped_frames, 0, "前缀一致，无丢帧");

        // 4) 每条 final 只含本段文本，不含其它段文本（不得把整窗拼接当本段）
        let events = got.lock().unwrap_or_else(|p| p.into_inner());
        let finals: Vec<&live_state::SegmentEvent> =
            events.iter().filter(|e| e.is_final).collect();
        assert_eq!(finals.len(), 3, "三条 final 事件入队");
        let expected = [
            (0u64, MULTI_SEG_TEXTS[0], "chieftain"),
            (4000, MULTI_SEG_TEXTS[1], "weather"),
            (7000, MULTI_SEG_TEXTS[2], "closes"),
        ];
        let words = ["chieftain", "weather", "closes"];
        for (i, (start, own_text, own_word)) in expected.iter().enumerate() {
            let fin = finals
                .iter()
                .find(|e| e.start_ms == *start)
                .unwrap_or_else(|| panic!("缺少 start_ms={start} 的 final 事件"));
            assert_eq!(
                fin.text.as_str(),
                *own_text,
                "第 {} 段 final 文本必须恰好是本段文本",
                i + 1
            );
            assert!(
                fin.text.contains(*own_word),
                "第 {} 段 final 应含本段词 {own_word}",
                i + 1
            );
            for (j, other) in words.iter().enumerate() {
                if j != i {
                    assert!(
                        !fin.text.contains(*other),
                        "第 {} 段 final 不得含第 {} 段文本 {other}",
                        i + 1,
                        j + 1
                    );
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 短间隙（< CONFIRM_PAD_MS）钳位回归：seg1 末窗 `end + 456ms` 越到 seg2 起点（3200）之外时，
    /// 确认切片上限必须钳到下一段起点，不把 seg2 首词并进 seg1 定稿（不串段）。
    #[test]
    fn gap_under_confirm_pad_clamps_last_bound_to_next_segment_start() {
        let texts = ["Alpha beta gamma delta.", "Epsilon zeta eta theta."];
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-asr-stream-gapclamp-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("window.wav");
        write_minimal_wav(&wav, 16_000 * 10); // 单窗口 10s
        // 段间静音仅 200ms（< CONFIRM_PAD_MS=456，< SILENCE_GAP_MS=400）
        let segs_fixture = vec![
            seg(1, 0, 3000, texts[0], Some("en")),
            seg(2, 3200, 6000, texts[1], Some("en")),
        ];
        let gen = live_state::current_gen();
        let calls = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let got = Arc::new(Mutex::new(Vec::<live_state::SegmentEvent>::new()));
        let g2 = Arc::clone(&got);
        let sink = move |ev: live_state::SegmentEvent| {
            g2.lock().unwrap_or_else(|p| p.into_inner()).push(ev);
            true
        };
        let prefix = RecordingPrefix {
            calls: Arc::clone(&calls),
            table: vec![(0, texts[0]), (3200, texts[1])],
        };
        let stats = run_stream_checked(
            FakeSource(vec![wav], 0),
            FakeSrt(segs_fixture.clone()),
            prefix,
            gen,
            MASK_K,
            TAIL_WINDOWS,
            Arc::new(AtomicBool::new(false)),
            sink,
            |_| {},
            &|| true,
        );

        let calls = calls.lock().unwrap_or_else(|p| p.into_inner());
        let mut uniq: Vec<u64> = calls.iter().map(|(from, _)| *from).collect();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(
            uniq,
            vec![0u64, 3200],
            "确认切片只从两段各自段首起（0 / 3200）"
        );
        let seg1_calls: Vec<(u64, u64)> = calls
            .iter()
            .copied()
            .filter(|(from, _)| *from == 0)
            .collect();
        assert!(!seg1_calls.is_empty(), "seg1 至少一次确认调用");
        assert!(
            seg1_calls.iter().all(|(_, upto)| *upto <= 3200),
            "seg1 确认上限必须全部钳到下一段起点 3200（不跨段）：{seg1_calls:?}"
        );
        assert!(
            seg1_calls.iter().any(|(_, upto)| *upto == 3200),
            "seg1 末窗应恰好钳到 3200（原始 end+456=3456 越界）：{seg1_calls:?}"
        );
        // 调用数 ≤ 两段 bounds.len() 之和且 > 0
        let mut probe = StreamSlicer::new(gen);
        probe.ingest_srt(&segs_fixture, "en", 0);
        let bound_sum: usize = (0..probe.seg_count())
            .map(|i| probe.tail_bounds(i).len())
            .sum();
        assert!(
            !calls.is_empty() && calls.len() <= bound_sum,
            "确认调用应 >0 且 ≤ 两段 bounds.len() 之和（实际 {} / 上界 {}）",
            calls.len(),
            bound_sum
        );
        drop(calls);

        assert_eq!(stats.finals, 2, "两段各定稿一次");
        assert_eq!(stats.final_fallbacks, 0, "钳位后确认假设可用，不落粗文本兜底");
        assert_eq!(stats.dropped_frames, 0, "无丢帧");

        let events = got.lock().unwrap_or_else(|p| p.into_inner());
        let finals: Vec<&live_state::SegmentEvent> =
            events.iter().filter(|e| e.is_final).collect();
        assert_eq!(finals.len(), 2, "两条 final 事件入队");
        let seg1_fin = finals
            .iter()
            .find(|e| e.start_ms == 0)
            .expect("缺少 seg1 final 事件");
        assert!(
            seg1_fin.text.contains("Alpha"),
            "seg1 final 应含本段词 Alpha：{}",
            seg1_fin.text
        );
        assert!(
            !seg1_fin.text.contains("Epsilon"),
            "seg1 final 不得串入 seg2 的 Epsilon：{}",
            seg1_fin.text
        );
        let seg2_fin = finals
            .iter()
            .find(|e| e.start_ms == 3200)
            .expect("缺少 seg2 final 事件");
        assert_eq!(
            seg2_fin.text.as_str(),
            texts[1],
            "seg2 final 应为 seg2 自己的全文"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
