//! com.acme.download-direct —— download_provider（§8.2 #12，S3 头部）。
//! 直链单任务下载；SubmitTask/PauseTask/ResumeTask/CancelTask + Progress；
//! 取消后 5s 撤销窗口；薄壳维护 task_id 映射（§4.10.1 下载 RPC）。
use crate::kernel::error::KernelError;
use crate::kernel::event_bus::now_ms;
use crate::kernel::event_bus::EventBus;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::{Progress, TaskState};
use std::any::Any;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const PLUGIN_ID: &str = "com.acme.download-direct";
pub const MANIFEST_JSON: &str =
    include_str!("../../../plugins/acme.download-direct/flux.plugin.json");

pub const UNDO_WINDOW: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub id: String,
    pub url: String,
    pub state: TaskState,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

pub struct DownloadDirect {
    manifest: Manifest,
    tasks: HashMap<String, Task>,
    /// 撤销墓地：取消任务 → (任务, 取消时刻)，5s 内可 undo。
    graveyard: Vec<(Task, Instant)>,
    seq: u64,
}

impl DownloadDirect {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("acme.download-direct manifest"),
            tasks: HashMap::new(),
            graveyard: Vec::new(),
            seq: 0,
        }
    }

    /// SubmitTask → task_id。头/Cookie 随任务持久化在薄壳层（集成时落盘）。
    pub fn submit(&mut self, url: &str, bytes_total: u64, events: &EventBus) -> String {
        self.seq += 1;
        let id = format!("dl-{:04}", self.seq);
        let task = Task {
            id: id.clone(),
            url: url.into(),
            state: TaskState::Queued,
            bytes_done: 0,
            bytes_total,
        };
        self.tasks.insert(id.clone(), task.clone());
        self.emit(&task, events);
        id
    }

    pub fn pause(&mut self, id: &str, events: &EventBus) -> bool {
        self.set_state(id, TaskState::Paused, events)
    }

    pub fn resume(&mut self, id: &str, events: &EventBus) -> bool {
        self.set_state(id, TaskState::Running, events)
    }

    /// CancelTask → 移入撤销墓地（5s 窗口）。
    pub fn cancel(&mut self, id: &str, events: &EventBus) -> bool {
        if let Some(mut t) = self.tasks.remove(id) {
            t.state = TaskState::Cancelled;
            self.graveyard.push((t, Instant::now()));
            self.emit_cancelled(id, events);
            true
        } else {
            false
        }
    }

    /// 5s 撤销：恢复到 Paused 并重新入列。
    pub fn undo(&mut self, id: &str, events: &EventBus) -> bool {
        if let Some(pos) = self.graveyard.iter().position(|(t, _)| t.id == id) {
            let (mut t, at) = self.graveyard.remove(pos);
            if at.elapsed() > UNDO_WINDOW {
                return false;
            }
            t.state = TaskState::Paused;
            self.tasks.insert(t.id.clone(), t.clone());
            self.emit(&t, events);
            true
        } else {
            false
        }
    }

    /// 进度推进（真实部署由 HTTP 分片回调驱动）。
    pub fn advance(&mut self, id: &str, bytes: u64, events: &EventBus) {
        if let Some(t) = self.tasks.get_mut(id) {
            if t.state != TaskState::Running {
                return;
            }
            t.bytes_done = (t.bytes_done + bytes).min(t.bytes_total);
            if t.bytes_done >= t.bytes_total && t.bytes_total > 0 {
                t.state = TaskState::Done;
            }
            let t2 = t.clone();
            self.emit(&t2, events);
        }
    }

    pub fn progress(&self, id: &str) -> Option<Progress> {
        self.tasks.get(id).map(|t| Progress {
            state: t.state,
            percent: if t.bytes_total > 0 {
                t.bytes_done as f64 / t.bytes_total as f64 * 100.0
            } else {
                0.0
            },
            speed_bps: 0,
            error: None,
        })
    }

    pub fn task_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.tasks.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn graveyard_size(&self) -> usize {
        self.graveyard.len()
    }

    fn set_state(&mut self, id: &str, s: TaskState, events: &EventBus) -> bool {
        if let Some(t) = self.tasks.get_mut(id) {
            t.state = s;
            let t2 = t.clone();
            self.emit(&t2, events);
            true
        } else {
            false
        }
    }

    fn emit(&self, t: &Task, events: &EventBus) {
        events.emit(
            "com.acme.download-direct",
            "download:progress",
            serde_json::json!({
                "taskId": t.id, "state": format!("{:?}", t.state).to_lowercase(),
                "bytesDone": t.bytes_done, "bytesTotal": t.bytes_total,
                "pluginId": "com.acme.download-direct", "time": now_ms(),
            }),
        );
    }

    fn emit_cancelled(&self, id: &str, events: &EventBus) {
        events.emit(
            "com.acme.download-direct",
            "download:cancelled",
            serde_json::json!({ "taskId": id, "undoWindowMs": 5000, "pluginId": "com.acme.download-direct", "time": now_ms() }),
        );
    }
}

impl Default for DownloadDirect {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for DownloadDirect {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.acme.download-direct",
            "download:ready",
            serde_json::json!({ "mode": "direct-link" }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        self.tasks.clear();
        self.graveyard.clear();
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submit_progress_done() {
        let bus = EventBus::new();
        let mut d = DownloadDirect::new();
        let id = d.submit("http://example.com/a.mp4", 1000, &bus);
        d.resume(&id, &bus);
        d.advance(&id, 600, &bus);
        let p = d.progress(&id).unwrap();
        assert_eq!(p.percent, 60.0);
        d.advance(&id, 400, &bus);
        assert_eq!(d.progress(&id).unwrap().state, TaskState::Done);
    }

    #[test]
    fn cancel_then_undo_within_window() {
        let bus = EventBus::new();
        let mut d = DownloadDirect::new();
        let id = d.submit("http://example.com/b.mp4", 100, &bus);
        assert!(d.cancel(&id, &bus));
        assert_eq!(d.graveyard_size(), 1);
        assert!(d.undo(&id, &bus));
        assert_eq!(d.progress(&id).unwrap().state, TaskState::Paused);
        assert_eq!(d.graveyard_size(), 0);
    }

    #[test]
    fn undo_expired_fails() {
        let bus = EventBus::new();
        let mut d = DownloadDirect::new();
        let id = d.submit("u", 10, &bus);
        d.cancel(&id, &bus);
        // 直接把墓碑时间拨回 6s 前
        if let Some((_, at)) = d.graveyard.first_mut() {
            *at = Instant::now() - Duration::from_secs(6);
        }
        assert!(!d.undo(&id, &bus));
    }
}
