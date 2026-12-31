//! 业务事件生产者（P1 第二步）：把业务事实翻成统一播报请求（scene + priority + 事件键）。
//!
//! 设计依据：`docs/FluxHub-通用语音播报优化设计-v0.2-评审稿.docx` 表 4 / 表 6 / 表 8。
//!
//! 边界：
//! - 只构造 `announcement_enqueue` 入参并交给 [`crate::announce::enqueue`]（策略门禁 / 去重 /
//!   限流 / 队列 / P0 视觉提示全在调度器一处决定），本模块不直接发声、不直接写音量；
//! - 默认设置 `voice.announcements.enabled=false` 时全部请求由调度器按
//!   `announcements_disabled` 丢弃，不改变默认行为；业务主链不等待播报结果。
//!
//! 事件映射（scene 与设置页四场景开关一致）：
//! - 语音指令结果 `voice_result` → scene `system`，P1（只播执行结果，不复述识别原文）
//! - 任务完成 `task_done` → scene `task`，P2；1.2s 窗口内连续完成合并成一句「N 个任务已完成」
//! - 播放失败 `playback_failed` → scene `playback`，P1
//! - 换台 `channel_switch` → scene `playback`，P1（念台名；按频道各自去重，不挡换到别的台）
//! - 直播错误 `live_error` → scene `live`，P1
//! - 磁盘严重不足 `disk_low` → scene `system`，P0（严重；检测见 `fault_monitor`）
//! - 关键组件损坏 `component_fault` → scene `system`，P0（严重；检测见 `fault_monitor`）

use serde_json::{json, Value};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// 连续完成合并窗口（A03）：窗口内完成的任务只播一句。
pub const TASK_BATCH_MS: u64 = 1_200;

/// 业务事件类型；映射到固定 `source / eventKey / scene / priority`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    VoiceResult,
    TaskDone,
    PlaybackFailed,
    ChannelSwitch,
    LiveError,
    DiskLow,
    ComponentFault,
}

impl EventKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "voice_result" | "voice" => Some(EventKind::VoiceResult),
            "task_done" | "task" => Some(EventKind::TaskDone),
            "playback_failed" | "playback" => Some(EventKind::PlaybackFailed),
            "channel_switch" | "channel" | "switch_channel" => Some(EventKind::ChannelSwitch),
            "live_error" | "live" => Some(EventKind::LiveError),
            "disk_low" | "disk" | "disk_critical" => Some(EventKind::DiskLow),
            "component_fault" | "component" | "component_damaged" => Some(EventKind::ComponentFault),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::VoiceResult => "voice_result",
            EventKind::TaskDone => "task_done",
            EventKind::PlaybackFailed => "playback_failed",
            EventKind::ChannelSwitch => "channel_switch",
            EventKind::LiveError => "live_error",
            EventKind::DiskLow => "disk_low",
            EventKind::ComponentFault => "component_fault",
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            EventKind::VoiceResult => "voice",
            EventKind::TaskDone => "task",
            EventKind::PlaybackFailed => "player",
            EventKind::ChannelSwitch => "channel",
            EventKind::LiveError => "live",
            EventKind::DiskLow => "disk",
            EventKind::ComponentFault => "component",
        }
    }

    pub fn event_key(self) -> &'static str {
        match self {
            EventKind::VoiceResult => "voice.result",
            EventKind::TaskDone => "task.done",
            EventKind::PlaybackFailed => "playback.failed",
            EventKind::ChannelSwitch => "channel.switch",
            EventKind::LiveError => "live.error",
            EventKind::DiskLow => "disk.critical",
            EventKind::ComponentFault => "component.critical",
        }
    }

    pub fn scene(self) -> &'static str {
        match self {
            EventKind::VoiceResult => "system",
            EventKind::TaskDone => "task",
            EventKind::PlaybackFailed => "playback",
            EventKind::ChannelSwitch => "playback",
            EventKind::LiveError => "live",
            EventKind::DiskLow | EventKind::ComponentFault => "system",
        }
    }

    pub fn priority(self) -> &'static str {
        // 换台单独一条：默认预设 `important` 只放行 P0/P1，写字数更少的一条便于单独调整。
        match self {
            EventKind::ChannelSwitch => "P1",
            EventKind::VoiceResult | EventKind::PlaybackFailed | EventKind::LiveError => "P1",
            EventKind::TaskDone => "P2",
            EventKind::DiskLow | EventKind::ComponentFault => "P0",
        }
    }

    pub fn default_text(self) -> &'static str {
        match self {
            EventKind::VoiceResult => "指令已执行",
            EventKind::TaskDone => "下载完成",
            EventKind::PlaybackFailed => "播放失败，请检查播放源",
            EventKind::ChannelSwitch => "已切换频道",
            EventKind::LiveError => "直播出现错误，请检查直播源",
            EventKind::DiskLow => "磁盘空间严重不足",
            EventKind::ComponentFault => "关键组件损坏，请重新安装或修复",
        }
    }
}

/// 构造 `announcement_enqueue` 入参（纯函数）：空文本回退该事件默认文案。
pub fn build_args(kind: EventKind, text: &str) -> Value {
    let trimmed = text.trim();
    let body = if trimmed.is_empty() { kind.default_text() } else { trimmed };
    // 换台按「频道」各自去重：同一台 3s 内不重复念，连按换到别的台不被去重窗口吞掉
    // （其余事件仍用 eventKey 作为去重键，同类事件 3s 内只播一次）。
    let dedup_key = if kind == EventKind::ChannelSwitch {
        format!("{}.{body}", kind.event_key())
    } else {
        kind.event_key().to_string()
    };
    json!({
        "source": kind.source(),
        "eventKey": kind.event_key(),
        "dedupKey": dedup_key,
        "scene": kind.scene(),
        "priority": kind.priority(),
        "text": body,
    })
}

/// 提交一条业务事件到播报调度器；调度器不可用时返回结构化原因，不 panic、不阻塞业务。
pub fn produce(kind: EventKind, text: &str) -> Value {
    let args = build_args(kind, text);
    let chars = args["text"].as_str().map(|s| s.chars().count()).unwrap_or(0);
    fluxhub::elog!(
        "[announce] action=Produce kind={} source={} eventKey={} scene={} priority={} chars={chars}",
        kind.as_str(),
        kind.source(),
        kind.event_key(),
        kind.scene(),
        kind.priority()
    );
    // 桌宠是播报事件的第二显示面（design/windows/desktop-pet.md §6）：有则发、不在线忽略。
    // 磁盘/组件类 P0 不走这里（它们的 `announce.visual` 由 announce.rs 统一派发）。
    match kind {
        EventKind::VoiceResult => crate::pet_ipc::notify("voice.result", json!({ "ok": true })),
        EventKind::TaskDone => crate::pet_ipc::notify("task.done", json!({ "text": args["text"] })),
        EventKind::PlaybackFailed => {
            crate::pet_ipc::notify("playback.failed", json!({ "text": args["text"] }))
        }
        EventKind::LiveError => crate::pet_ipc::notify("live.error", json!({ "text": args["text"] })),
        // 换台太频繁，桌宠气泡不再跟播（避免每次换台都弹一下），只出声。
        EventKind::ChannelSwitch | EventKind::DiskLow | EventKind::ComponentFault => {}
    }
    crate::announce::enqueue(&args).unwrap_or_else(|e| {
        json!({
            "accepted": false,
            "decision": "drop",
            "reason": e,
            "visualRequired": false,
        })
    })
}

/// `announcement_produce`：前端/其它模块提交业务事件的统一命令入口
/// （`{ kind, text? }` → `build_args → announce::enqueue` 的回包）。
pub fn command(args: &Value) -> Result<Value, String> {
    let raw = args.get("kind").and_then(Value::as_str).unwrap_or("");
    let kind = EventKind::parse(raw)
        .ok_or_else(|| format!("announcement_produce: unknown kind: {raw}"))?;
    let text = args.get("text").and_then(Value::as_str).unwrap_or("");
    Ok(produce(kind, text))
}

/// 判定地址是否直播/网络流（与前端 `playbackKind` 的协议/扩展名分支同口径）：
/// rtsp/rtmp/rtmps/udp/rtp 与 http(s) 的 `.m3u8/.flv/.ts`（含无扩展名直链）为直播；
/// http(s) 常见点播音视频扩展与本地路径为点播。前端若已声明点播（`watch === 'vod'`），
/// 以声明为准（壳侧只拿到地址，无法知道声明）。
pub fn is_live_source(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    if ["rtsp://", "rtmp://", "rtmps://", "udp://", "rtp://"]
        .iter()
        .any(|p| u.starts_with(p))
    {
        return true;
    }
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return false;
    }
    let path = u.split(|c| c == '?' || c == '#').next().unwrap_or("");
    const VOD_EXT: [&str; 18] = [
        ".mp4", ".m4v", ".mkv", ".avi", ".mov", ".wmv", ".webm", ".mpg", ".mpeg", ".m2ts",
        ".mp3", ".flac", ".wav", ".aac", ".m4a", ".ogg", ".opus", ".wma",
    ];
    !VOD_EXT.iter().any(|ext| path.ends_with(ext))
}

/// 播放失败的事件类型与文案（纯函数）：网络流走 `live` 场景，本地/点播走 `playback` 场景。
pub fn playback_failure_spec(live: bool) -> (EventKind, &'static str) {
    if live {
        (EventKind::LiveError, "直播播放失败，请检查直播源")
    } else {
        (EventKind::PlaybackFailed, "播放失败，请检查播放源")
    }
}

/// 播放失败（`player.rs` 的 `player:error` 两个出口共用）。
pub fn playback_failed(live: bool) -> Value {
    let (kind, text) = playback_failure_spec(live);
    produce(kind, text)
}

/// 直播错误（`asr_stream` 的 `live.error`、前端直播线路耗尽等）。
pub fn live_error(text: &str) -> Value {
    produce(EventKind::LiveError, text)
}

/// 磁盘严重不足（`fault_monitor` 边沿检测命中时调用；默认文案「磁盘空间严重不足」）。
pub fn disk_low(text: &str) -> Value {
    produce(EventKind::DiskLow, text)
}

/// 关键组件损坏/不可用（`fault_monitor` 组件校验失败时调用；默认文案回退为通用修复提示）。
pub fn component_fault(text: &str) -> Value {
    produce(EventKind::ComponentFault, text)
}

/// 连续任务完成的合并计数（纯状态，便于单测）。
#[derive(Debug, Default)]
struct TaskBatch {
    pending: usize,
    scheduled: bool,
}

impl TaskBatch {
    /// 记一次完成；返回 true 表示调用方需要起一次延迟结算（当前没有在途批次）。
    fn push(&mut self) -> bool {
        self.pending += 1;
        if self.scheduled {
            false
        } else {
            self.scheduled = true;
            true
        }
    }

    /// 结算当前窗口并重置「在途批次」标记。
    fn take(&mut self) -> usize {
        self.scheduled = false;
        let n = self.pending;
        self.pending = 0;
        n
    }
}

static TASK_BATCH: Mutex<TaskBatch> = Mutex::new(TaskBatch { pending: 0, scheduled: false });

/// 任务完成播报文案：单条「下载完成」，多条合并「N 个任务已完成」（表 8）。
pub fn task_done_text(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "下载完成".to_string(),
        n => format!("{n} 个任务已完成"),
    }
}

/// 记录一次任务完成（`download` / `fluxdown` / `gallery_dl` 共用）。
/// 1.2s 窗口内连续完成会合并成一句；窗口结束由后台线程提交调度器（不阻塞任务收尾）。
pub fn task_completed() {
    let start = {
        let mut g = TASK_BATCH.lock().unwrap_or_else(|e| e.into_inner());
        g.push()
    };
    if !start {
        return;
    }
    let _ = thread::Builder::new()
        .name("fluxhub-announce-batch".into())
        .spawn(|| {
            thread::sleep(Duration::from_millis(TASK_BATCH_MS));
            let count = {
                let mut g = TASK_BATCH.lock().unwrap_or_else(|e| e.into_inner());
                g.take()
            };
            let text = task_done_text(count);
            if !text.is_empty() {
                produce(EventKind::TaskDone, &text);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_kinds_map_to_scene_priority_and_source() {
        let cases = [
            (EventKind::VoiceResult, "system", "P1", "voice", "voice.result"),
            (EventKind::TaskDone, "task", "P2", "task", "task.done"),
            (EventKind::PlaybackFailed, "playback", "P1", "player", "playback.failed"),
            (EventKind::ChannelSwitch, "playback", "P1", "channel", "channel.switch"),
            (EventKind::LiveError, "live", "P1", "live", "live.error"),
            (EventKind::DiskLow, "system", "P0", "disk", "disk.critical"),
            (
                EventKind::ComponentFault,
                "system",
                "P0",
                "component",
                "component.critical",
            ),
        ];
        for (kind, scene, prio, source, key) in cases {
            let a = build_args(kind, "  结果  ");
            assert_eq!(a["scene"], scene, "{} scene", kind.as_str());
            assert_eq!(a["priority"], prio, "{} priority", kind.as_str());
            assert_eq!(a["source"], source, "{} source", kind.as_str());
            assert_eq!(a["eventKey"], key, "{} eventKey", kind.as_str());
            if kind == EventKind::ChannelSwitch {
                // 换台按频道去重：键里带台名，换到别的台不会被 3s 去重窗口吞掉。
                assert_eq!(a["dedupKey"], "channel.switch.结果", "换台 dedupKey 带频道");
            } else {
                assert_eq!(a["dedupKey"], key, "{} dedupKey", kind.as_str());
            }
            assert_eq!(a["text"], "结果");
        }
        assert_eq!(EventKind::parse("voice_result"), Some(EventKind::VoiceResult));
        assert_eq!(EventKind::parse(" LIVE "), Some(EventKind::LiveError));
        assert_eq!(EventKind::parse("channel_switch"), Some(EventKind::ChannelSwitch));
        assert_eq!(EventKind::parse("CHANNEL"), Some(EventKind::ChannelSwitch));
        assert_eq!(EventKind::parse("disk_low"), Some(EventKind::DiskLow));
        assert_eq!(EventKind::parse("DISK"), Some(EventKind::DiskLow));
        assert_eq!(EventKind::parse("component_fault"), Some(EventKind::ComponentFault));
        assert_eq!(EventKind::parse("nope"), None);
    }

    #[test]
    fn p0_fault_events_default_to_severe_wording() {
        assert_eq!(build_args(EventKind::DiskLow, "")["text"], "磁盘空间严重不足");
        assert_eq!(
            build_args(EventKind::ComponentFault, "  ")["text"],
            "关键组件损坏，请重新安装或修复"
        );
        let a = build_args(EventKind::DiskLow, "自定义磁盘文案");
        assert_eq!(a["priority"], "P0");
        assert_eq!(a["scene"], "system");
        assert_eq!(a["text"], "自定义磁盘文案");
    }

    #[test]
    fn empty_text_falls_back_to_default_wording() {
        assert_eq!(build_args(EventKind::PlaybackFailed, " ")["text"], "播放失败，请检查播放源");
        assert_eq!(build_args(EventKind::LiveError, "")["text"], "直播出现错误，请检查直播源");
        assert_eq!(build_args(EventKind::TaskDone, "")["text"], "下载完成");
    }

    #[test]
    fn playback_failure_routes_live_sources_to_live_scene() {
        let (k, text) = playback_failure_spec(true);
        assert_eq!(k, EventKind::LiveError);
        assert_eq!(text, "直播播放失败，请检查直播源");
        let (k, text) = playback_failure_spec(false);
        assert_eq!(k, EventKind::PlaybackFailed);
        assert_eq!(text, "播放失败，请检查播放源");
    }

    #[test]
    fn live_source_detection_matches_stream_schemes() {
        for u in [
            "http://example.com/a.ts",
            "HTTPS://example.com/a.m3u8",
            "https://example.com/a.m3u8?token=1",
            "rtsp://10.0.0.2/live",
            "rtmp://host/app/stream",
            "rtmps://host/app/stream",
            "udp://@239.0.0.1:5000",
            "rtp://239.0.0.1:5000",
        ] {
            assert!(is_live_source(u), "{u} 应判为直播流");
        }
        for u in [
            "C:\\media\\movie.mp4",
            "/tmp/a.mkv",
            "file:///x.mp4",
            "build/media/s2e_av.mp4",
            "http://example.com/movie.mp4",
            "https://cdn.example.com/a.mkv?sign=1",
        ] {
            assert!(!is_live_source(u), "{u} 应判为本地/点播");
        }
    }

    #[test]
    fn task_batch_merges_consecutive_completions() {
        let mut b = TaskBatch::default();
        assert!(b.push(), "首条完成起一个批次");
        assert!(!b.push(), "窗口内第二条并入同一批次");
        assert!(!b.push(), "窗口内第三条并入同一批次");
        assert_eq!(b.take(), 3);
        assert!(b.push(), "结算后的新完成重新起批次");
        assert_eq!(b.take(), 1);
        assert_eq!(task_done_text(0), "");
        assert_eq!(task_done_text(1), "下载完成");
        assert_eq!(task_done_text(3), "3 个任务已完成");
    }

    #[test]
    fn produce_command_rejects_unknown_kind() {
        assert!(command(&json!({ "kind": "nope" })).is_err());
        assert!(command(&json!({})).is_err());
    }
}
