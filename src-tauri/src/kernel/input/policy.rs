//! S3 策略层（§7.5 16ms 帧桶 / §9.7 双通道阈值）：决定**哪些动作真的送到业务层**。
//!
//! 这一层的存在理由只有一个：用户的手比帧快。快速连按三下右键，如果三条都执行，
//! 焦点会飞出去三个格；如果「只取第一条」，用户会觉得「按了没反应」。规格选的是
//! **保留末个导航、丢更早**——用户看得到焦点停在他最后想去的地方。
//!
//! 规则（照抄 §7.5，逐条都有断言）：
//! 1. **16ms 帧桶**：桶内多条导航 → 只保留最后一条，其余丢弃；
//! 2. **导航 + 触发同桶 → 全丢**：焦点位置还在变，此时执行 confirm 会作用在旧焦点上，
//!    这是最危险的一类误操作，宁可丢一次；
//! 3. **不同触发同桶 → 全丢**（`confirm` + `back` 同时到 = 意图不明）；
//! 4. **同源 50ms 单一防抖**：同一来源的同一动作 50ms 内只发一次（去抖与帧桶合并为一条）；
//! 5. **音量白名单合并计数**：连按音量是明确意图，合并成一条并带上次数，绝不静默丢弃；
//! 6. **长按连发**：导航首按即动，按住 300ms 后每 150ms 连发（±30ms 容差）；
//! 7. **焦点锁优先**：模态打开时跨组导航一律不进业务层。
use super::action::{Action, CoreAction, SourceMark};
use super::normalize::Normalized;
use std::collections::HashMap;

/// 帧桶长度（16ms ≈ 60Hz 一帧）。
pub const BUCKET_MS: u64 = 16;
/// 同源同动作防抖窗口。
pub const SAME_SOURCE_DEBOUNCE_MS: u64 = 50;
/// 长按连发起始延迟（首按即动，之后等这么久开始连发）。
pub const REPEAT_FIRST_MS: u64 = 300;
/// 长按连发周期（150±30ms 容差即 120–180）。
pub const REPEAT_PERIOD_MS: u64 = 150;

/// 送达业务层的一次动作。
#[derive(Debug, Clone, PartialEq)]
pub struct Emitted {
    pub action: Action,
    pub source: SourceMark,
    pub at_ms: u64,
    /// 合并次数（音量白名单用；其余恒 1）。
    pub count: u32,
}

impl Emitted {
    fn one(action: Action, source: SourceMark, at_ms: u64) -> Self {
        Self {
            action,
            source,
            at_ms,
            count: 1,
        }
    }
}

/// 长按连发状态（每物理键一份）。
#[derive(Debug, Clone)]
struct RepeatState {
    action: Action,
    source: SourceMark,
    next_at: u64,
}

/// 输入策略机。时间全部由调用方注入，便于门禁把时钟推快 20 步。
#[derive(Default)]
pub struct InputPolicy {
    bucket: Vec<Normalized>,
    bucket_start: Option<u64>,
    /// (source, action_id) → 上次放行时刻
    last_fire: HashMap<(SourceMark, String), u64>,
    /// 音量合并计数：action_id → (次数, 最后来源, 最后时刻)
    volume: HashMap<String, (u32, SourceMark, u64)>,
    repeats: HashMap<String, RepeatState>,
    focus_locked: bool,
    /// 被丢弃的导航数（诊断用，门禁可断言「吞了但没全吞」）。
    dropped: u32,
}

impl InputPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    /// 模态打开/关闭。打开期间导航不送业务层（跨组导航丢弃，§7A.8 焦点锁优先）。
    pub fn set_focus_lock(&mut self, locked: bool) {
        self.focus_locked = locked;
        if locked {
            self.repeats.clear();
        }
    }

    pub fn focus_locked(&self) -> bool {
        self.focus_locked
    }

    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// 导航按下沿：登记连发 + 入帧桶。
    ///
    /// 为什么导航也入桶：不在桶里就谈不上「保留末个导航、丢更早」——一帧内连按三下
    /// 右键会真的跳三格。入桶后本帧结算（≤16ms 一个刷新周期）即动，手感上就是
    /// 「首按即动」，但同帧多余的导航被合并掉。连发走 [`Self::poll_repeat`]，不经过桶。
    pub fn on_nav_down(&mut self, n: &Normalized) -> Vec<Emitted> {
        if self.focus_locked {
            self.dropped += 1;
            return Vec::new();
        }
        let Some(core) = n.action.core_action() else {
            return Vec::new();
        };
        if !core.is_nav() {
            return Vec::new();
        }
        self.repeats.insert(
            n.raw.clone(),
            RepeatState {
                action: n.action.clone(),
                source: n.source,
                next_at: n.at_ms + REPEAT_FIRST_MS,
            },
        );
        self.push_bucket(n);
        Vec::new()
    }

    fn push_bucket(&mut self, n: &Normalized) {
        if self.bucket_start.is_none() {
            self.bucket_start = Some(n.at_ms);
        }
        self.bucket.push(n.clone());
    }

    /// 导航抬起：撤销连发。
    pub fn on_nav_up(&mut self, raw: &str) {
        self.repeats.remove(raw);
    }

    /// 连发节拍：调用方每帧调一次，到点就发。
    pub fn poll_repeat(&mut self, now: u64) -> Vec<Emitted> {
        if self.focus_locked {
            return Vec::new();
        }
        let mut out = Vec::new();
        for st in self.repeats.values_mut() {
            if now >= st.next_at {
                out.push(Emitted::one(st.action.clone(), st.source, now));
                // 按**计划时刻**推进，不用 `now + period`：后者会把每帧的量化误差
                // 累加成漂移（实测 150ms 变 160ms）。落后超过一整拍才跳过错过的拍，
                // 避免卡顿后爆发一串。
                if now >= st.next_at + REPEAT_PERIOD_MS {
                    st.next_at = now + REPEAT_PERIOD_MS;
                } else {
                    st.next_at += REPEAT_PERIOD_MS;
                }
            }
        }
        out
    }

    /// 非导航动作入桶：音量走白名单合并，其余等帧桶结算。
    pub fn feed(&mut self, n: Normalized, now: u64) -> Vec<Emitted> {
        if let Some(core) = n.action.core_action() {
            if core.is_volume() {
                let e = self
                    .volume
                    .entry(n.action.as_id().to_string())
                    .or_insert((0, n.source, now));
                e.0 += 1;
                e.1 = n.source;
                e.2 = now;
                return Vec::new();
            }
        }
        self.push_bucket(&n);
        Vec::new()
    }

    /// 结算 16ms 帧桶 + 音量白名单。`force` 用于「本帧该结束了」的收尾。
    pub fn flush(&mut self, now: u64, force: bool) -> Vec<Emitted> {
        let mut out = Vec::new();

        // 音量：合并计数后按同源 50ms 去抖放行（连按不丢，但不会一帧发十几次）。
        let vols: Vec<(String, (u32, SourceMark, u64))> =
            self.volume.iter().map(|(k, v)| (k.clone(), *v)).collect();
        for (id, (count, source, at)) in vols {
            let action = Action::parse(&id).unwrap_or(Action::Core(CoreAction::VolumeUp));
            if self.debounce_ok(source, &id, at) {
                out.push(Emitted {
                    action,
                    source,
                    at_ms: at,
                    count,
                });
                self.volume.remove(&id);
            }
        }

        let Some(start) = self.bucket_start else {
            return out;
        };
        if !force && now.saturating_sub(start) < BUCKET_MS {
            return out;
        }
        let bucket = std::mem::take(&mut self.bucket);
        self.bucket_start = None;
        if bucket.is_empty() {
            return out;
        }

        let navs: Vec<&Normalized> = bucket
            .iter()
            .filter(|n| n.action.core_action().map(|c| c.is_nav()).unwrap_or(false))
            .collect();
        let triggers: Vec<&Normalized> = bucket
            .iter()
            .filter(|n| {
                n.action
                    .core_action()
                    .map(|c| c.is_trigger())
                    .unwrap_or(false)
            })
            .collect();
        let others: Vec<&Normalized> = bucket
            .iter()
            .filter(|n| match n.action.core_action() {
                Some(c) => !c.is_nav() && !c.is_trigger() && !c.is_volume(),
                None => true,
            })
            .collect();

        // 导航 + 触发同桶：全丢（焦点还在动，触发会打到旧位置）。
        if !navs.is_empty() && !triggers.is_empty() {
            self.dropped += (navs.len() + triggers.len()) as u32;
            return out;
        }
        // 不同触发同桶：全丢。
        let distinct: std::collections::HashSet<&str> =
            triggers.iter().map(|n| n.action.as_id()).collect();
        if distinct.len() > 1 {
            self.dropped += triggers.len() as u32;
            return out;
        }

        // 导航：只保留最后一条。
        if !navs.is_empty() {
            let last = navs.iter().max_by_key(|n| n.at_ms).copied().unwrap();
            self.dropped += (navs.len() - 1) as u32;
            if self.debounce_ok(last.source, last.action.as_id(), last.at_ms) {
                out.push(Emitted::one(last.action.clone(), last.source, last.at_ms));
            }
            return out;
        }

        // 触发：同类只留最后一条。
        if let Some(last) = triggers.iter().max_by_key(|n| n.at_ms).copied() {
            self.dropped += (triggers.len() - 1) as u32;
            if self.debounce_ok(last.source, last.action.as_id(), last.at_ms) {
                out.push(Emitted::one(last.action.clone(), last.source, last.at_ms));
            }
            return out;
        }

        // 其余（page_* / focus_reset / 扩展动作）：同 id 留最后一条。
        let mut seen: HashMap<&str, &Normalized> = HashMap::new();
        for n in &others {
            let id = n.action.as_id();
            match seen.get(id) {
                Some(prev) if prev.at_ms > n.at_ms => {}
                _ => {
                    seen.insert(id, n);
                }
            }
        }
        for (id, n) in seen {
            if self.debounce_ok(n.source, id, n.at_ms) {
                out.push(Emitted::one(n.action.clone(), n.source, n.at_ms));
            }
        }
        out
    }

    /// 同源同动作 50ms 单一防抖：通过则记账。
    ///
    /// 用的是**事件时刻**而不是结算时刻：结算被帧桶推迟 16ms，用结算时刻会把
    /// 40ms 内的两次按压缩成两次放行（差了半个窗口）。
    fn debounce_ok(&mut self, source: SourceMark, action_id: &str, at_ms: u64) -> bool {
        let key = (source, action_id.to_string());
        if let Some(prev) = self.last_fire.get(&key) {
            if at_ms.saturating_sub(*prev) < SAME_SOURCE_DEBOUNCE_MS {
                self.dropped += 1;
                return false;
            }
        }
        self.last_fire.insert(key, at_ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nav(a: CoreAction, at: u64) -> Normalized {
        Normalized {
            action: Action::Core(a),
            source: SourceMark::RemoteG23Pro,
            at_ms: at,
            raw: format!("key_{}", a.as_str()),
        }
    }

    fn confirm(at: u64) -> Normalized {
        Normalized {
            action: Action::Core(CoreAction::Confirm),
            source: SourceMark::RemoteG23Pro,
            at_ms: at,
            raw: "ok".into(),
        }
    }

    #[test]
    fn bucket_keeps_last_nav_only() {
        let mut p = InputPolicy::new();
        for (i, a) in [
            CoreAction::NavRight,
            CoreAction::NavRight,
            CoreAction::NavRight,
        ]
        .into_iter()
        .enumerate()
        {
            p.feed(nav(a, i as u64), i as u64);
        }
        let out = p.flush(BUCKET_MS, true);
        assert_eq!(out.len(), 1, "桶内三条导航只能出一条");
        assert_eq!(p.dropped(), 2);
    }

    #[test]
    fn nav_plus_trigger_drops_everything() {
        let mut p = InputPolicy::new();
        p.feed(nav(CoreAction::NavDown, 0), 0);
        p.feed(confirm(2), 2);
        let out = p.flush(BUCKET_MS, true);
        assert!(
            out.is_empty(),
            "导航+触发同桶必须全丢（否则 confirm 打到旧焦点）"
        );
    }

    #[test]
    fn different_triggers_drop_all() {
        let mut p = InputPolicy::new();
        p.feed(confirm(0), 0);
        p.feed(
            Normalized {
                action: Action::Core(CoreAction::Back),
                source: SourceMark::RemoteG23Pro,
                at_ms: 3,
                raw: "back".into(),
            },
            3,
        );
        assert!(p.flush(BUCKET_MS, true).is_empty());
    }

    #[test]
    fn same_trigger_twice_fires_once() {
        let mut p = InputPolicy::new();
        p.feed(confirm(0), 0);
        p.feed(confirm(5), 5);
        let out = p.flush(BUCKET_MS, true);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn same_source_debounce_is_50ms() {
        let mut p = InputPolicy::new();
        p.feed(confirm(0), 0);
        assert_eq!(p.flush(BUCKET_MS, true).len(), 1);
        p.feed(confirm(40), 40);
        assert!(p.flush(80, true).is_empty(), "40ms 内同源同动作必须去抖");
        p.feed(confirm(120), 120);
        assert_eq!(p.flush(140, true).len(), 1, "过 50ms 后应重新放行");
    }

    #[test]
    fn volume_merges_and_never_silently_drops() {
        let mut p = InputPolicy::new();
        for i in 0..5 {
            p.feed(nav(CoreAction::VolumeUp, i * 2), i * 2);
        }
        let out = p.flush(60, true);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].count, 5,
            "连按 5 次必须合并成一条 count=5，而不是丢掉"
        );
    }

    #[test]
    fn nav_emits_in_the_same_frame() {
        let mut p = InputPolicy::new();
        assert!(
            p.on_nav_down(&nav(CoreAction::NavRight, 0)).is_empty(),
            "按下只登记，不抢跑"
        );
        let out = p.flush(BUCKET_MS, false);
        assert_eq!(out.len(), 1, "同一个 16ms 帧内必须动");
        assert_eq!(out[0].action, Action::Core(CoreAction::NavRight));
    }

    #[test]
    fn hold_repeats_at_150ms_after_300ms() {
        let mut p = InputPolicy::new();
        p.on_nav_down(&nav(CoreAction::NavDown, 0));
        assert!(p.poll_repeat(299).is_empty(), "300ms 之前不连发");
        assert_eq!(p.poll_repeat(300).len(), 1);
        assert!(p.poll_repeat(330).is_empty());
        assert_eq!(p.poll_repeat(450).len(), 1, "之后每 150ms 一拍");
        assert_eq!(p.poll_repeat(600).len(), 1);
    }

    #[test]
    fn release_stops_repeat() {
        let mut p = InputPolicy::new();
        let n = nav(CoreAction::NavDown, 0);
        p.on_nav_down(&n);
        p.on_nav_up(&n.raw);
        assert!(p.poll_repeat(1_000).is_empty(), "抬起后必须停");
    }

    #[test]
    fn focus_lock_swallows_nav() {
        let mut p = InputPolicy::new();
        p.set_focus_lock(true);
        assert!(
            p.on_nav_down(&nav(CoreAction::NavRight, 0)).is_empty(),
            "模态打开时跨组导航丢弃"
        );
        assert_eq!(p.dropped(), 1);
        p.set_focus_lock(false);
        p.on_nav_down(&nav(CoreAction::NavRight, 100));
        assert_eq!(p.flush(116, false).len(), 1, "解锁后恢复");
    }
}
