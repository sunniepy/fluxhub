//! S3 输入体系（§7A.8 五层调度）：捕获 → 归一化 → 策略 → 反馈 → 业务。
//!
//! 分层的判据很简单：**新增一类设备，只该动捕获层和键表**。所以这里没有「设备分支
//! if-else」，只有事件、动作、策略规则和三态。
//!
//! - [`evdev`]：捕获层，24 字节事件 → 稳定键名（不认识动作）
//! - [`normalize`]：归一化层，键名 + 手势 → [`action::Action`]（不认识策略）
//! - [`policy`]：策略层，16ms 帧桶 / 同源 50ms 去抖 / 长按连发 / 焦点锁（不认识业务）
//! - [`tri_state`]：反馈层第 ④ 层的三态分离（`hoverId` / `focusId` / `selectedId` 互不写入）
//! - [`feedback`]：反馈层第 ④ 层的**视图侧**（hover 气泡 / 焦点环 / 平滑移动 / 面板跟随滚动）
//! - [`router`]：把五层接起来，一帧同时产出业务 [`policy::Emitted`] 与视图 [`feedback::FeedbackFrame`]
pub mod action;
pub mod evdev;
pub mod feedback;
pub mod normalize;
pub mod policy;
pub mod router;
pub mod tri_state;

pub use action::{Action, CoreAction, InputError, SourceMark, CORE_ACTIONS};
pub use feedback::{
    ease_focus, mode_for as feedback_mode_for, BarState, FeedbackFrame, FeedbackLayer,
    FeedbackMode, FeedbackOp, NodeRole, ViewNode, ViewRect, BAR_FADE_MS, BAR_IDLE_MS,
    CENTER_TOLERANCE_PX, FOCUS_MOVE_MS, HOVER_IN_MS, ISLAND_ALPHA_ACTIVE, ISLAND_ALPHA_DEFAULT,
};
pub use normalize::{Gesture, InputNormalizer, Normalized, RawEvent};
pub use policy::{Emitted, InputPolicy, BUCKET_MS, REPEAT_FIRST_MS, REPEAT_PERIOD_MS};
pub use router::{InputRouter, RouterFrame};
pub use tri_state::{focus_ring_visible, ThreeState, Writer};
