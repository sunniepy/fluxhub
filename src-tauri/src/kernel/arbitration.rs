//! 两层仲裁（§7A.11）：
//! ① 模式抢占（输入来源层）＝内核不变量 SOURCE_PREEMPTION_CHAIN；
//! ② 动作处理器仲裁（业务派发层）＝元组 (user_pin, priority, id)。
use crate::kernel::slots::SOURCE_PREEMPTION_CHAIN;
use std::time::{Duration, Instant};

/// 动作处理器候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerCandidate {
    /// 用户 pin：>100 最高；core 兜底 priority=0 且无 pin。
    pub user_pin: u32,
    pub priority: i32,
    pub id: String,
}

/// 按 (user_pin, priority) 降序取唯一，同分按 id 字典序升序保持确定性。
/// 业务层只收 1 条归一化动作。
pub fn resolve_handler(candidates: &[HandlerCandidate]) -> Option<HandlerCandidate> {
    let mut v: Vec<HandlerCandidate> = candidates.to_vec();
    v.sort_by(|a, b| {
        (b.user_pin, b.priority)
            .cmp(&(a.user_pin, a.priority))
            .then_with(|| a.id.cmp(&b.id))
    });
    v.into_iter().next()
}

/// 模式抢占锁（300ms 防抖）。`set_source_preemption` 仅内核可调用（K-008）。
#[derive(Debug)]
pub struct SourcePreemption {
    active: Option<String>,
    locked_until: Option<Instant>,
}

pub const DEBOUNCE: Duration = Duration::from_millis(300);

impl SourcePreemption {
    pub fn new() -> Self {
        Self {
            active: None,
            locked_until: None,
        }
    }

    /// 内核专用：按抢占链刷新活跃来源。插件调用返回 E_KERNEL_INVARIANT。
    pub fn set_source_preemption(
        &mut self,
        caller_is_kernel: bool,
        source: &str,
    ) -> Result<(), String> {
        if !caller_is_kernel {
            return Err("E_KERNEL_INVARIANT".into());
        }
        if !SOURCE_PREEMPTION_CHAIN.contains(&source) {
            return Err(format!("unknown source: {source}"));
        }
        self.active = Some(source.into());
        self.locked_until = Some(Instant::now() + DEBOUNCE);
        Ok(())
    }

    /// 仲裁：给定并发来源，按链取唯一活跃来源（含防抖锁窗口）。
    pub fn resolve_source<'a>(&self, concurrent: &[&'a str]) -> Option<&'a str> {
        if let Some(until) = self.locked_until {
            if Instant::now() < until {
                if let Some(a) = &self.active {
                    if let Some(found) = concurrent.iter().find(|c| **c == a.as_str()) {
                        return Some(*found);
                    }
                }
            }
        }
        for rank in SOURCE_PREEMPTION_CHAIN {
            if concurrent.contains(rank) {
                return Some(*rank);
            }
        }
        None
    }
}

impl Default for SourcePreemption {
    fn default() -> Self {
        Self::new()
    }
}
