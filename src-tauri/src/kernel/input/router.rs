//! S3 五层调度的接线（§7A.8 输入调度五层）。
//!
//! 层次：捕获(`evdev`) → 归一化(`normalize`) → 策略(`policy`) → 反馈(`tri_state` 三态
//! + [`feedback`] 视图指令) → 业务（只收 [`Emitted`]）。
//!
//! 第 ④ 层此前只有三态与「该不该画环」的布尔判定，视图侧没有输出；现在
//! [`Self::frame`] 在同一拍同时产出**业务动作**与**视图指令**，五层闭环才算接上。
//!
//! 这里只做接线，不写规则：任何"如果按了 X 就 Y"的判定都属于上面某一层。
//! 接线本身有个必须显式处理的矛盾——**导航要按下沿生效**（首按即动），而普通键
//! 要**抬起沿结算**（否则长按会双触发）。所以导航在 router 层分流：按下即发，
//! 抬起只用来撤销连发，不进归一化器。
use super::action::{Action, CoreAction, SourceMark};
use super::feedback::{FeedbackFrame, FeedbackLayer};
use super::normalize::{Gesture, InputNormalizer, Normalized, RawEvent};
use super::policy::{Emitted, InputPolicy};
use super::tri_state::ThreeState;
use crate::kernel::device_profile::InputMode;

/// 导航键名（按下沿生效的那一组）。
fn nav_action_for(key: &str) -> Option<CoreAction> {
    Some(match key {
        "arrowup" => CoreAction::NavUp,
        "arrowdown" => CoreAction::NavDown,
        "arrowleft" => CoreAction::NavLeft,
        "arrowright" => CoreAction::NavRight,
        _ => return None,
    })
}

/// 一帧的完整结算结果：业务层只取 `business`，视图层只取 `view`。
#[derive(Debug, Clone, PartialEq)]
pub struct RouterFrame {
    pub business: Vec<Emitted>,
    pub view: FeedbackFrame,
}

pub struct InputRouter {
    normalizer: InputNormalizer,
    policy: InputPolicy,
    tri: ThreeState,
    feedback: FeedbackLayer,
}

impl InputRouter {
    pub fn new(source: SourceMark, mode: InputMode) -> Self {
        Self {
            normalizer: InputNormalizer::new(source, mode),
            policy: InputPolicy::new(),
            tri: ThreeState::new(),
            feedback: FeedbackLayer::new(source, mode, true, 0),
        }
    }

    pub fn source(&self) -> SourceMark {
        self.normalizer.source()
    }

    pub fn mode(&self) -> InputMode {
        self.normalizer.mode()
    }

    pub fn policy(&self) -> &InputPolicy {
        &self.policy
    }

    pub fn policy_mut(&mut self) -> &mut InputPolicy {
        &mut self.policy
    }

    pub fn tri(&self) -> &ThreeState {
        &self.tri
    }

    pub fn tri_mut(&mut self) -> &mut ThreeState {
        &mut self.tri
    }

    pub fn feedback(&self) -> &FeedbackLayer {
        &self.feedback
    }

    pub fn feedback_mut(&mut self) -> &mut FeedbackLayer {
        &mut self.feedback
    }

    /// 视图层注册可聚焦节点（几何由视图层给，反馈层只结算指令）。
    pub fn register_node(&mut self, node: super::feedback::ViewNode) {
        self.feedback.register(node);
    }

    /// 指针 hit-test 之后调用：写 hoverId（带来源校验）+ 记 hover 起点/控制条活动。
    pub fn on_pointer_move(&mut self, id: &str, now: u64) -> Result<(), &'static str> {
        self.tri.set_hover(id, self.source())?;
        self.feedback.on_pointer_move(id, now);
        Ok(())
    }

    pub fn on_pointer_leave(&mut self) -> Result<(), &'static str> {
        self.tri.clear_hover(self.source())?;
        self.feedback.on_pointer_leave();
        Ok(())
    }

    /// 业务层导航后写 focusId：三态校验 + 反馈层平滑移动/跟随滚动同步起拍。
    pub fn apply_focus(
        &mut self,
        id: &str,
        source: SourceMark,
        now: u64,
    ) -> Result<(), &'static str> {
        self.tri.set_focus(id, source)?;
        self.feedback.set_focus_target(id, now);
        Ok(())
    }

    /// 沿导航顺序移动焦点，自动跳过禁用控件与洞。
    pub fn move_focus(&mut self, step: i32, source: SourceMark, now: u64) -> Option<String> {
        let next = self.feedback.focus_next(step)?;
        self.apply_focus(&next, source, now).ok()?;
        Some(next)
    }

    /// 五层闭环：一帧同时产出业务动作与视图指令（第 ④ 层不再悬空）。
    pub fn frame(&mut self, now: u64, force: bool) -> RouterFrame {
        let business = self.tick(now, force);
        for e in &business {
            self.feedback.note_action(e.action.as_id(), now);
        }
        let focus = self.tri.focus().map(|s| s.to_string());
        let hover = self.tri.hover().map(|s| s.to_string());
        let view = self
            .feedback
            .render(focus.as_deref(), hover.as_deref(), now);
        RouterFrame { business, view }
    }

    /// 喂一条捕获层事件，返回本条事件直接产出的动作（连发/桶结算在 [`Self::tick`]）。
    pub fn on_raw(&mut self, ev: &RawEvent) -> Vec<Emitted> {
        match ev {
            RawEvent::KeyDown { name, at_ms } => {
                if let Some(core) = nav_action_for(name) {
                    let n = Normalized {
                        action: Action::Core(core),
                        source: self.source(),
                        at_ms: *at_ms,
                        raw: name.clone(),
                    };
                    return self.policy.on_nav_down(&n);
                }
                self.normalizer.feed(ev);
                Vec::new()
            }
            RawEvent::KeyUp { name, at_ms } => {
                if nav_action_for(name).is_some() {
                    self.policy.on_nav_up(name);
                    return Vec::new();
                }
                let norm = self.normalizer.feed(ev);
                let mut out = Vec::new();
                for n in norm {
                    out.extend(self.policy.feed(n, *at_ms));
                }
                out
            }
            RawEvent::ModeSwitch => {
                self.normalizer.feed(ev);
                Vec::new()
            }
            RawEvent::PointerMove { .. } | RawEvent::Wheel { .. } => Vec::new(),
        }
    }

    /// 每帧调一次：连发节拍 + 16ms 帧桶结算（`force` 用于收尾）。
    pub fn tick(&mut self, now: u64, force: bool) -> Vec<Emitted> {
        let mut out = self.policy.poll_repeat(now);
        out.extend(self.policy.flush(now, force));
        out
    }

    /// 手势查询（门禁与调试用：判断某键当前被识别成什么手势）。
    pub fn gesture_of(&self, key: &str, at_ms: u64) -> Option<Gesture> {
        // 只读视图：按 tracker 的按下时刻与当前时刻推断，不改变状态。
        self.normalizer
            .tracker()
            .held()
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, down)| {
                if at_ms.saturating_sub(down) >= super::normalize::LONG_PRESS_MS {
                    Gesture::Long
                } else {
                    Gesture::Short
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(k: &str, at: u64) -> RawEvent {
        RawEvent::KeyDown {
            name: k.into(),
            at_ms: at,
        }
    }
    fn up(k: &str, at: u64) -> RawEvent {
        RawEvent::KeyUp {
            name: k.into(),
            at_ms: at,
        }
    }

    #[test]
    fn arrow_fires_within_one_frame_and_not_again_on_release() {
        let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
        assert!(r.on_raw(&down("arrowright", 0)).is_empty(), "按下不抢跑");
        assert_eq!(r.tick(16, false).len(), 1, "同一帧内必须动");
        assert!(
            r.on_raw(&up("arrowright", 80)).is_empty(),
            "抬起不得再发一次"
        );
        assert!(r.tick(200, true).is_empty(), "一次按下只产生一次导航");
    }

    #[test]
    fn space_fires_on_release_only() {
        let mut r = InputRouter::new(SourceMark::Keypad, InputMode::Remote);
        assert!(r.on_raw(&down("space", 0)).is_empty());
        let out = r.on_raw(&up("space", 60));
        assert!(out.is_empty(), "普通键走帧桶，要等 tick 结算");
        let out = r.tick(80, true);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].action.as_id(), "x.fluxhub.player.media_play_pause");
    }

    #[test]
    fn held_arrow_repeats_through_tick() {
        let mut r = InputRouter::new(SourceMark::RemoteG23Pro, InputMode::Remote);
        r.on_raw(&down("arrowdown", 0));
        assert_eq!(r.tick(16, false).len(), 1, "首拍");
        assert!(r.tick(200, false).is_empty(), "300ms 前不连发");
        assert_eq!(r.tick(320, false).len(), 1, "300ms 后开始连发");
        assert_eq!(r.tick(470, false).len(), 1, "之后每 150ms 一拍");
        r.on_raw(&up("arrowdown", 500));
        assert!(r.tick(900, true).is_empty(), "抬起后停");
    }
}
