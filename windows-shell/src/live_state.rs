//! 批 2.5 / D1 + D2：直播链路的**唯一代次源**与**内部段事件通道骨架**。
//!
//! 为什么单独成模块：0.6.56 时 `bilingual.rs::GEN`、`backend_router::Inner.gen`、未来的
//! `live_bilingual.gen` 是三个互不知晓的代次（F11），换台只有一处感知；而宿主
//! `NATIVE_EVENT` 是单频道同步序列化，段事件若直接 emit 会与 source/player/subtitle
//! 混流并造成背压（F12，原型 234 次 emit / 5.87s）。批 1 的 `live_bilingual.rs`
//! 直接接管本模块的 gen 与 SegmentBus，不再各建一份。
//!
//! 本模块只提供**骨架与契约**，不含任何 ASR / MT 业务：批 2.5 不实现 `asr_stream`，
//! 也不改内核 seam / manifest。

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

// ---------------------------------------------------------------------------
// D1：单一代次源
// ---------------------------------------------------------------------------

static LIVE_GEN: OnceLock<Arc<AtomicU64>> = OnceLock::new();

/// 全局唯一的代次源；`Router::prod()`、`RouteRequest::from_args`、`bilingual`、`live_bilingual`
/// 全部读同一把原子量。单测可用 `Router::with_gen_source` 注入独立源，不污染全局。
pub fn live_gen() -> Arc<AtomicU64> {
    LIVE_GEN.get_or_init(|| Arc::new(AtomicU64::new(0))).clone()
}

pub fn current_gen() -> u64 {
    live_gen().load(Ordering::SeqCst)
}

/// 换台 / 换片 / 停播时调用，返回新代次。
pub fn bump_live_gen() -> u64 {
    live_gen().fetch_add(1, Ordering::SeqCst) + 1
}

pub fn gen_matches(gen: u64) -> bool {
    gen == current_gen()
}

// ---------------------------------------------------------------------------
// D2：内部段事件通道（不进 NATIVE_EVENT）
// ---------------------------------------------------------------------------

pub const SEGMENT_CAP: usize = 64;

/// 只有状态 / 错误 / 候选 C 语义动作结果允许 emit 到宿主事件频道。
/// `voice.intent` 只带「文本 + 白名单 actionId + 置信度」，是离散结果不是段流；
/// 段 / 分片 / 草稿仍只走 `SegmentBus`。
pub const LIVE_TOPICS: &[&str] = &[
    "asr.state",
    "mt.state",
    "live.error",
    "voice.intent",
    "voice.ended",
];

/// 明确禁止 emit 的内部事件 topic：段 / 分片 / 草稿一律走 `SegmentBus`。
pub const INTERNAL_TOPICS: &[&str] = &[
    "asr.segment",
    "asr.shard",
    "asr.partial",
    "mt.segment",
    "mt.shard",
    "mt.partial",
];

pub fn is_live_topic(topic: &str) -> bool {
    LIVE_TOPICS.contains(&topic)
}

pub fn is_internal_topic(topic: &str) -> bool {
    INTERNAL_TOPICS.contains(&topic)
}

/// 内部段事件（§7.8 契约）。`seq` 单调递增，同 seq 的 partial/final 是覆盖关系；
/// `lang` 由 `<|xx|>` 标签归一化，缺省用配置语种；`is_final` 由 ASR 段完成或 LSA-2 决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentEvent {
    pub gen: u64,
    pub seq: u64,
    pub is_final: bool,
    pub text: String,
    pub lang: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl SegmentEvent {
    /// 批 1 之前的最小构造器（seq=0 / lang 空），供背压单测与运维注入使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn draft(gen: u64, text: &str) -> Self {
        SegmentEvent {
            gen,
            seq: 0,
            is_final: false,
            text: text.into(),
            lang: String::new(),
            start_ms: 0,
            end_ms: 0,
        }
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn final_(gen: u64, text: &str) -> Self {
        SegmentEvent {
            gen,
            seq: 0,
            is_final: true,
            text: text.into(),
            lang: String::new(),
            start_ms: 0,
            end_ms: 0,
        }
    }
    /// `asr_stream`（C4）与宿主 `live_bilingual_segment` 的完整构造器。
    pub fn segment(
        gen: u64,
        seq: u64,
        is_final: bool,
        text: &str,
        lang: &str,
        start_ms: u64,
        end_ms: u64,
    ) -> Self {
        SegmentEvent {
            gen,
            seq,
            is_final,
            text: text.into(),
            lang: lang.into(),
            start_ms,
            end_ms,
        }
    }
}

/// 有界内部通道：草稿满则丢最旧，final 必达。
/// `rx` 用 Mutex 包住，便于编排者线程持有接收端的同时让生产侧丢最旧。
pub struct SegmentBus {
    tx: mpsc::SyncSender<SegmentEvent>,
    rx: Mutex<mpsc::Receiver<SegmentEvent>>,
    len: AtomicUsize,
    dropped: AtomicUsize,
}

impl SegmentBus {
    pub fn new(cap: usize) -> Self {
        let (tx, rx) = mpsc::sync_channel(cap.max(1));
        SegmentBus {
            tx,
            rx: Mutex::new(rx),
            len: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
        }
    }

    /// 草稿：`try_send` 满则丢最旧再重试一次；final：仍满则阻塞 `send` 保证必达。
    /// 返回是否入队成功（只有接收端已释放才算失败）。
    pub fn push(&self, ev: SegmentEvent) -> bool {
        for _ in 0..2 {
            match self.tx.try_send(ev.clone()) {
                Ok(()) => {
                    self.len.fetch_add(1, Ordering::SeqCst);
                    return true;
                }
                Err(mpsc::TrySendError::Full(_)) => {
                    if self.drop_oldest() {
                        self.dropped.fetch_add(1, Ordering::SeqCst);
                        continue;
                    }
                }
                Err(mpsc::TrySendError::Disconnected(_)) => return false,
            }
        }
        if ev.is_final {
            // final 必达：编排者必须消费，阻塞到有空位是唯一正确行为。
            if self.tx.send(ev).is_ok() {
                self.len.fetch_add(1, Ordering::SeqCst);
                return true;
            }
        }
        false
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn try_recv(&self) -> Option<SegmentEvent> {
        let ev = self
            .rx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .try_recv()
            .ok()?;
        self.len.fetch_sub(1, Ordering::SeqCst);
        Some(ev)
    }

    #[allow(dead_code)] // 批 1 编排者以 timeout 轮询消费；批 2.5 先备好接口
    pub fn recv_timeout(&self, d: Duration) -> Option<SegmentEvent> {
        let ev = self
            .rx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recv_timeout(d)
            .ok()?;
        self.len.fetch_sub(1, Ordering::SeqCst);
        Some(ev)
    }

    /// 丢弃队头最旧的一条（只为腾位），返回是否真丢到。
    fn drop_oldest(&self) -> bool {
        if self
            .rx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .try_recv()
            .is_ok()
        {
            self.len.fetch_sub(1, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    pub fn len(&self) -> usize {
        self.len.load(Ordering::SeqCst)
    }
    pub fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

static BUS: OnceLock<Arc<SegmentBus>> = OnceLock::new();

pub fn segment_bus() -> Arc<SegmentBus> {
    BUS.get_or_init(|| Arc::new(SegmentBus::new(SEGMENT_CAP)))
        .clone()
}

/// 运维/验收口径（`live_state_status` 宿主命令）：代次、通道水位、丢弃数与主题契约。
pub fn status() -> Value {
    let bus = segment_bus();
    json!({
        "gen": current_gen(),
        "segmentCap": SEGMENT_CAP,
        "segmentLen": bus.len(),
        "segmentDropped": bus.dropped(),
        "liveTopics": LIVE_TOPICS,
        "internalTopics": INTERNAL_TOPICS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_gen_source_is_shared_and_monotonic() {
        let a = live_gen();
        let b = live_gen();
        assert!(Arc::ptr_eq(&a, &b), "所有调用方必须拿到同一个 Arc");
        let g = bump_live_gen();
        assert_eq!(current_gen(), g);
        assert!(gen_matches(g));
        assert!(!gen_matches(g.wrapping_sub(1)));
    }

    #[test]
    fn topic_contract_accepts_only_state_and_error() {
        assert!(is_live_topic("asr.state"));
        assert!(is_live_topic("mt.state"));
        assert!(is_live_topic("live.error"));
        assert!(
            is_live_topic("voice.intent"),
            "候选 C 语义动作结果是离散白名单事件"
        );
        assert!(!is_live_topic("asr.segment"));
        assert!(is_internal_topic("asr.segment"));
        assert!(is_internal_topic("mt.shard"));
        assert!(!is_internal_topic("player:state"));
    }

    #[test]
    fn draft_full_drops_oldest() {
        let bus = SegmentBus::new(3);
        for i in 0..3 {
            assert!(bus.push(SegmentEvent::draft(0, &format!("d{i}"))));
        }
        assert_eq!(bus.len(), 3);
        assert!(
            bus.push(SegmentEvent::draft(0, "d3")),
            "满通道仍应接纳新草稿"
        );
        assert_eq!(bus.len(), 3, "容量恒定");
        assert_eq!(bus.dropped(), 1);
        assert_eq!(bus.try_recv().unwrap().text, "d1", "丢的是最旧 d0");
        assert_eq!(bus.try_recv().unwrap().text, "d2");
        assert_eq!(bus.try_recv().unwrap().text, "d3");
        assert_eq!(bus.try_recv(), None);
    }

    #[test]
    fn final_event_is_never_dropped_even_when_full() {
        let bus = SegmentBus::new(2);
        bus.push(SegmentEvent::draft(0, "a"));
        bus.push(SegmentEvent::draft(0, "b"));
        assert_eq!(bus.len(), 2);
        // 消费端不在跑：final 若走到阻塞 send 会卡住，故实现必须靠丢最旧草稿腾位。
        assert!(
            bus.push(SegmentEvent::final_(0, "FINAL")),
            "满通道时 final 靠丢最旧草稿入队"
        );
        let mut texts = Vec::new();
        while let Some(ev) = bus.try_recv() {
            texts.push(ev.text);
        }
        assert_eq!(texts, vec!["b", "FINAL"]);
    }

    #[test]
    fn global_bus_uses_design_capacity() {
        assert_eq!(segment_bus().len(), 0);
        assert_eq!(status()["segmentCap"], 64);
        assert_eq!(status()["gen"], current_gen());
    }
}
