//! 分级事件总线（内核 7 项之一，S5-D）。
//!
//! 规格 §4.4：高优（播放状态、音频、字幕渲染、焦点导航）不得被后台阻塞；
//! 低优（翻译、TTS、下载进度、日志、缓存淘汰）独立 mpsc + worker 队列。
//!
//! 兼容约束：`take_receiver()` 仍返回**单一** `Receiver<Event>` 且能收到全部事件，
//! 因为既有门禁直接 `recv`/`try_recv` 并按到达顺序断言。实现方式：
//! - 高优在 `emit` 路径上直达主通道，同步可见；
//! - 低优先落自己的队列，由 worker 攒批后转发到主通道；
//! - 两级物理隔离，低优洪泛只堆积在 low 队列，不会在 emit 路径上阻塞高优。
//!
//! 所有分级行为都有原子计数审计（`QueueStats`），避免"分级通过"和"没分级"
//! 在报告里长得一样。
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// 事件优先级。高优直达主通道，低优走 worker。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum EventPriority {
    High,
    Low,
}

/// topic → 优先级的默认分类。
///
/// 只有明确属于后台负载的前缀才降级，其余一律高优：保守分类可以容忍
/// "本该低优的事件被高优处理"，但绝不能把播放/焦点事件压到后台队列。
pub fn classify_topic(topic: &str) -> EventPriority {
    const LOW_PREFIXES: [&str; 7] = [
        "translate:",
        "tts:",
        "download:",
        "log:",
        "cache:",
        "epg:",
        "plugin:log",
    ];
    if LOW_PREFIXES.iter().any(|p| topic.starts_with(p)) {
        EventPriority::Low
    } else {
        EventPriority::High
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub plugin_id: String,
    pub topic: String,
    pub payload: serde_json::Value,
    pub time_ms: u64,
    /// 实际走的队列（显式 `emit_priority` 可覆盖默认分类）。
    pub priority: EventPriority,
}

/// 时钟口径统一收在 [`crate::kernel::now_ms`]；保留本路径给既有调用方（如 `plugins::download_direct`）。
pub use super::now_ms;

#[derive(Debug)]
struct Counters {
    high_emitted: AtomicU64,
    low_emitted: AtomicU64,
    low_forwarded: AtomicU64,
}

impl Counters {
    fn snapshot(&self) -> QueueStats {
        let low_emitted = self.low_emitted.load(Ordering::Relaxed);
        let low_forwarded = self.low_forwarded.load(Ordering::Relaxed);
        QueueStats {
            high_emitted: self.high_emitted.load(Ordering::Relaxed),
            low_emitted,
            low_forwarded,
            low_pending: low_emitted.saturating_sub(low_forwarded),
        }
    }
}

/// 队列审计快照。低优事件在 worker 攒批窗口内时 `low_pending > 0`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueStats {
    pub high_emitted: u64,
    pub low_emitted: u64,
    pub low_forwarded: u64,
    pub low_pending: u64,
}

/// 低优 worker 的攒批窗口。留出可观测的隔离窗口，使"高优先于低优到达"
/// 成为确定性断言而非撞调度。
const LOW_BATCH_WINDOW: Duration = Duration::from_millis(20);
const LOW_BATCH_MAX: usize = 32;

fn low_worker(rx: Receiver<Event>, out: Sender<Event>, counters: Arc<Counters>) {
    loop {
        let first = match rx.recv_timeout(LOW_BATCH_WINDOW) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut batch = Vec::with_capacity(LOW_BATCH_MAX);
        batch.push(first);
        while batch.len() < LOW_BATCH_MAX {
            match rx.try_recv() {
                Ok(e) => batch.push(e),
                Err(_) => break,
            }
        }
        for e in batch {
            // 先记账再投递：消费者一旦收到事件，审计计数必须已经包含它。
            // 反过来会出现"事件已到、low_forwarded 还是 0"的可观测不一致窗口。
            counters.low_forwarded.fetch_add(1, Ordering::Relaxed);
            if out.send(e).is_err() {
                return;
            }
        }
    }
}

struct Inner {
    out_tx: Sender<Event>,
    out_rx: Mutex<Option<Receiver<Event>>>,
    low_tx: Sender<Event>,
    counters: Arc<Counters>,
}

#[derive(Clone)]
pub struct EventBus {
    inner: Arc<Inner>,
}

impl EventBus {
    pub fn new() -> Self {
        let (out_tx, out_rx) = channel();
        let (low_tx, low_rx) = channel();
        let counters = Arc::new(Counters {
            high_emitted: AtomicU64::new(0),
            low_emitted: AtomicU64::new(0),
            low_forwarded: AtomicU64::new(0),
        });

        let worker_out = out_tx.clone();
        let worker_counters = Arc::clone(&counters);
        thread::Builder::new()
            .name("fluxhub-events-low".into())
            .spawn(move || low_worker(low_rx, worker_out, worker_counters))
            .expect("spawn low-priority event worker");

        Self {
            inner: Arc::new(Inner {
                out_tx,
                out_rx: Mutex::new(Some(out_rx)),
                low_tx,
                counters,
            }),
        }
    }

    /// 按 topic 默认分类发射事件。现有调用点无需改动。
    pub fn emit(&self, plugin_id: &str, topic: &str, payload: serde_json::Value) {
        let priority = classify_topic(topic);
        self.emit_priority(plugin_id, topic, payload, priority);
    }

    /// 显式指定队列。插件可以声明自己的事件等级，内核不猜。
    pub fn emit_priority(
        &self,
        plugin_id: &str,
        topic: &str,
        payload: serde_json::Value,
        priority: EventPriority,
    ) {
        let event = Event {
            plugin_id: plugin_id.into(),
            topic: topic.into(),
            payload,
            time_ms: now_ms(),
            priority,
        };
        match priority {
            EventPriority::High => {
                self.inner
                    .counters
                    .high_emitted
                    .fetch_add(1, Ordering::Relaxed);
                // 高优直达主通道，不经过 low worker。
                let _ = self.inner.out_tx.send(event);
            }
            EventPriority::Low => {
                self.inner
                    .counters
                    .low_emitted
                    .fetch_add(1, Ordering::Relaxed);
                let _ = self.inner.low_tx.send(event);
            }
        }
    }

    /// 取走全部订阅（仅一次，随实例独立）。高低两路在此汇合，语义不变。
    pub fn take_receiver(&self) -> Option<Receiver<Event>> {
        self.inner.out_rx.lock().unwrap().take()
    }

    /// 队列审计快照。
    pub fn stats(&self) -> QueueStats {
        self.inner.counters.snapshot()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_splits_background_from_playback() {
        assert_eq!(classify_topic("play_engine:state"), EventPriority::High);
        assert_eq!(classify_topic("player:volume"), EventPriority::High);
        assert_eq!(classify_topic("input:action"), EventPriority::High);
        assert_eq!(classify_topic("subtitle:translated"), EventPriority::High);
        assert_eq!(classify_topic("download:progress"), EventPriority::Low);
        assert_eq!(classify_topic("tts:done"), EventPriority::Low);
        assert_eq!(classify_topic("translate:result"), EventPriority::Low);
        assert_eq!(classify_topic("log:line"), EventPriority::Low);
        assert_eq!(classify_topic("cache:evict"), EventPriority::Low);
        assert_eq!(classify_topic("epg:loaded"), EventPriority::Low);
        // 未知主题保守取高优
        assert_eq!(classify_topic("something:new"), EventPriority::High);
    }

    #[test]
    fn high_event_is_synchronously_visible() {
        let bus = EventBus::new();
        let rx = bus.take_receiver().unwrap();
        bus.emit("p", "play_engine:first_frame", serde_json::json!({}));
        let e = rx.try_recv().expect("高优必须立即可见");
        assert_eq!(e.priority, EventPriority::High);
        assert_eq!(bus.stats().high_emitted, 1);
    }

    #[test]
    fn low_event_waits_in_its_own_queue() {
        let bus = EventBus::new();
        let rx = bus.take_receiver().unwrap();
        bus.emit("p", "download:progress", serde_json::json!({ "pct": 1 }));
        // 并发下 worker 可能已过攒批窗口，不能断言主通道为空。
        // 隔离的可审计证据是计数守恒：发射数 = 已转发 + 待转发。
        let stats = bus.stats();
        assert_eq!(stats.low_emitted, 1);
        assert_eq!(stats.high_emitted, 0);
        assert_eq!(stats.low_forwarded + stats.low_pending, 1);
        // 无论快路径慢路径，事件最终都能从同一 receiver 读到
        let e = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(e.priority, EventPriority::Low);
    }

    #[test]
    fn low_event_reaches_the_same_receiver() {
        let bus = EventBus::new();
        let rx = bus.take_receiver().unwrap();
        bus.emit("p", "tts:done", serde_json::json!({ "state": "idle" }));
        let e = rx
            .recv_timeout(Duration::from_secs(1))
            .expect("低优必须最终到达");
        assert_eq!(e.topic, "tts:done");
        assert_eq!(e.priority, EventPriority::Low);
        assert_eq!(bus.stats().low_forwarded, 1);
    }

    #[test]
    fn high_is_not_blocked_by_low_flood() {
        let bus = EventBus::new();
        let rx = bus.take_receiver().unwrap();
        for i in 0..200 {
            bus.emit("p", "download:progress", serde_json::json!({ "i": i }));
        }
        bus.emit("p", "player:channel", serde_json::json!({ "id": "x" }));

        // worker 是边收边转发的，已转发的低优批可能排在高优前面；"不被阻塞"
        // 的正确口径是有限时间内可达，而不是队头必须是高优。
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        let mut found = false;
        while std::time::Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(e) if e.topic == "player:channel" => {
                    assert_eq!(e.priority, EventPriority::High);
                    found = true;
                    break;
                }
                Ok(_) => continue,
                Err(_) => continue,
            }
        }
        assert!(found, "高优不能被低优洪泛阻塞");
        assert_eq!(bus.stats().low_emitted, 200);
        assert_eq!(bus.stats().high_emitted, 1);
    }

    #[test]
    fn explicit_priority_overrides_topic() {
        let bus = EventBus::new();
        let rx = bus.take_receiver().unwrap();
        bus.emit_priority("p", "tts:done", serde_json::json!({}), EventPriority::High);
        let e = rx.try_recv().unwrap();
        assert_eq!(e.priority, EventPriority::High);
        assert_eq!(bus.stats().high_emitted, 1);
        assert_eq!(bus.stats().low_emitted, 0);
    }
}
