//! 播放引擎适配层：命令归一化、后端契约、共享实况快照与 mpv 路径探测。
//!
//! 历史与结论：这里曾同时承载 mpv 与 libVLC 两个后端，并按「长尾协议优先 libVLC」选路。
//! 2026-12-15 决定**取消 libVLC**、收敛为单引擎 mpv：mpv 底层是 FFmpeg，rtsp/udp/rmvb/avi
//! 这类长尾源本来就能处理，再带 138 MiB 的 libVLC 不划算。适配层形状保留（命令归一化 +
//! [`EngineBackend`] 契约 + 共享 [`Snapshot`]），后续若要接新引擎只需实现该 trait 并在
//! `player::play_open` 处加选路。

use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Emitter};

/// 后端→前端的事件频道（与 `src/lib/bridge/tauri.ts`、`main.rs` 逐字相同）。
pub(crate) const NATIVE_EVENT: &str = "fluxhub://native-event";

/// 当前唯一引擎的标识（事件 / `player_state` 里 `engine` 字段的取值）。
pub(crate) const ENGINE_ID: &str = "mpv";

/// 宿主事件出口（D2 收窄）：envelope 带唯一代次 `gen`，前端按非递减丢弃旧代次事件。
/// 段 / 分片 / 草稿属于内部通道（`live_state::segment_bus`），禁止从这里 emit——
/// 39.88s 连续流原型中这类事件会造成 234 次同步序列化（F12）。
pub(crate) fn emit(app: &AppHandle, topic: &str, payload: Value) {
    if crate::live_state::is_internal_topic(topic) {
        fluxhub::elog!("[player] 拒绝 emit 内部事件 {topic}：应走 SegmentBus");
        return;
    }
    let envelope = json!({
        "topic": topic,
        "payload": payload,
        "gen": crate::live_state::current_gen(),
    });
    if let Err(e) = app.emit(NATIVE_EVENT, envelope) {
        fluxhub::elog!("[player] emit {topic} 失败：{e}");
    }
}

/// 状态 / 错误 / 三态按钮专用出口：topic 必须在白名单内。
/// 批 1 已接入：`live_bilingual.rs` 只走这里，`asr.segment` 等一律走内部通道。
pub(crate) fn emit_live_state(app: &AppHandle, topic: &str, payload: Value) -> bool {
    if !crate::live_state::is_live_topic(topic) {
        fluxhub::elog!("[player] 拒绝 emit 非白名单事件 {topic}");
        return false;
    }
    emit(app, topic, payload);
    true
}

/// 带代次校验的白名单出口（候选 C 用）：结果属于捕获时的 `gen`，若此刻已换台则丢弃，
/// 避免「判完代次到真正 emit 之间被 bump」的窗口把旧动作下发到新频道。
pub(crate) fn emit_live_state_for(app: &AppHandle, topic: &str, payload: Value, gen: u64) -> bool {
    if !crate::live_state::gen_matches(gen) {
        return false;
    }
    emit_live_state(app, topic, payload)
}

/* ---------------- 引擎请求 ---------------- */

/// 解析 `play_open.engine` / `FLUXHUB_ENGINE`：只接受空串 / `auto` / `mpv`。
/// `vlc` / `libvlc` 明确报错（不再静默当作 mpv），其它值同样报错。
/// 返回归一化后的请求值（`"auto"` 或 `"mpv"`），供 `engine_reason` 使用。
pub(crate) fn parse_engine_request(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => Ok("auto"),
        "mpv" => Ok("mpv"),
        "vlc" | "libvlc" => Err("不支持 vlc：已取消 libVLC 引擎，当前仅支持 mpv".to_string()),
        other => Err(format!("unknown player engine: {other}（当前仅支持 mpv）")),
    }
}

pub(crate) const MISSING_MPV: &str =
    "找不到 mpv.exe：请把 mpv 放到 <应用目录>/tools/mpv/mpv.exe，或设置 FLUXHUB_MPV";

/* ---------------- 归一化命令 ---------------- */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrackKind {
    Audio,
    Sub,
}

/// 页面 `player_cmd` 归一化后的引擎指令。全屏是窗口级动作，不在这里。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EngineCommand {
    TogglePause,
    Pause(bool),
    SeekAbs(i64),
    SeekRel(i64),
    Volume(i32),
    Mute(bool),
    /// `id <= 0` 表示关闭该类轨道。
    Track {
        kind: TrackKind,
        id: i64,
    },
    /// 换片（播放队列上一集/下一集）：替换当前文件继续播，不重建窗口。
    /// `start_ms` 是起播位（>0 时随 `loadfile` 选项传 `start`，与 `--start` 同语义）。
    Load { url: String, start_ms: i64 },
    /// 停止当前文件（回到 idle，不退出 mpv 进程）。
    Stop,
    /// 倍速（0.25×–4×，1.0 = 原速）：切到新片时由壳复位为 1.0。
    Speed(f64),
}

/// 引擎后端契约。实现方维护连接（mpv 管道）与读线程，实况写入共享的 [`Snapshot`]，
/// 一次性事件自行 `emit`。
pub(crate) trait EngineBackend: Send {
    fn command(&self, cmd: &EngineCommand) -> Result<(), String>;
    fn close(&mut self);
}

/* ---------------- 实况快照（引擎共用） ---------------- */

#[derive(Debug, Clone, Default)]
pub(crate) struct TrackInfo {
    pub kind: String,
    pub id: i64,
    pub lang: String,
    pub title: String,
    pub selected: bool,
    /// 外挂字幕轨（`sub-add` 或同名自动加载）：`external_filename` 指向磁盘文件，
    /// 双语字幕据此直接读原文，不必经 ffmpeg 提取。
    pub external: bool,
    pub external_filename: String,
}

/// 引擎快照。字段名与 Linux 壳 `snapshot_json` 一致（前端 `PlayerState` 直接吃）。
#[derive(Debug, Clone)]
pub(crate) struct Snapshot {
    pub position_ms: i64,
    pub duration_ms: i64,
    pub paused: bool,
    pub volume: i32,
    pub muted: bool,
    pub eof: bool,
    pub hwdec: Option<String>,
    pub vo: Option<String>,
    /// 当前音频输出后端（mpv `ao` 属性）。为空时表示还没起播；`null` 表示没有可用输出
    /// （此时视频照放但没有声音，页面据此如实提示，而不是让用户猜）。
    pub ao: Option<String>,
    pub dropped: i64,
    pub tracks: Vec<TrackInfo>,
    /// 当前倍速（mpv `speed` 属性；0 表示尚未上报，前端按 1× 显示）。
    pub speed: f64,
    /// 流信息（mpv 属性实测值，供「流信息」浮条只读展示）。
    pub cache_seconds: f64,
    pub video_width: i64,
    pub video_height: i64,
    pub fps: f64,
    pub video_codec: String,
    pub audio_codec: String,
}

impl Default for Snapshot {
    /// mpv 的默认音量就是 100：首个 `volume` 属性回报到达前，快照不能先报 0。
    /// 否则页面音量滑块会先停在 0（用户以为没声音/往上拖却从 0 起跳），
    /// 遥控/滚轮音量也会以 0 为基准（`info()["state"]["volume"]`）。
    fn default() -> Self {
        Self {
            position_ms: 0,
            duration_ms: 0,
            paused: false,
            volume: 100,
            muted: false,
            eof: false,
            hwdec: None,
            vo: None,
            ao: None,
            dropped: 0,
            tracks: Vec::new(),
            speed: 0.0,
            cache_seconds: 0.0,
            video_width: 0,
            video_height: 0,
            fps: 0.0,
            video_codec: String::new(),
            audio_codec: String::new(),
        }
    }
}

impl Snapshot {
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "position_ms": self.position_ms,
            "duration_ms": self.duration_ms,
            "paused": self.paused,
            "volume": self.volume,
            "muted": self.muted,
            "eof": self.eof,
            "hwdec": self.hwdec,
            "vo": self.vo,
            "dropped": self.dropped,
            "speed": self.speed,
            "stream": {
                "width": self.video_width,
                "height": self.video_height,
                "fps": self.fps,
                "video_codec": self.video_codec,
                "audio_codec": self.audio_codec,
                "ao": self.ao,
                "cache_seconds": self.cache_seconds,
            },
            "tracks": self.tracks.iter().map(|t| json!({
                "kind": t.kind, "id": t.id, "lang": t.lang, "title": t.title, "selected": t.selected,
                "external": t.external,
            })).collect::<Vec<_>>(),
        })
    }
}

/// 快照泵：每 100ms 推一次 `player:state`（与 Linux 壳同拍）。
pub(crate) fn spawn_snapshot_pump(
    app: AppHandle,
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Arc<AtomicBool>,
) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(100));
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let payload = match snapshot.lock() {
            Ok(s) => s.to_json(),
            Err(_) => break,
        };
        emit(&app, "player:state", payload);
    });
}

/* ---------------- 路径探测 ---------------- */

/// 从可执行文件目录逐级向上找 `rel`（打包布局 `<exe dir>/tools/...` 与开发构建
/// `windows-shell/target/release` 共用同一套查找）。
fn probe_upwards(rels: &[&str]) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let mut dir = exe.parent()?.to_path_buf();
    for _ in 0..6 {
        for rel in rels {
            let cand = dir.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// 可执行的 mpv 路径。查找顺序（不猜，找不到就报错）：
/// 1. 环境变量 `FLUXHUB_MPV`（用户显式指定）；
/// 2. 可执行文件同级 `mpv/mpv.exe`、`tools/mpv/mpv.exe`（打包布局）；
/// 3. 从可执行文件目录逐级向上找 `tools/mpv/mpv.exe`（开发构建：`windows-shell/target/release`）。
pub(crate) fn find_mpv() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("FLUXHUB_MPV") {
        let p = PathBuf::from(&raw);
        if p.is_file() {
            return Some(p);
        }
        fluxhub::elog!("[player] FLUXHUB_MPV={raw} 不存在，继续按默认位置查找");
    }
    probe_upwards(&["mpv/mpv.exe", "tools/mpv/mpv.exe", "mpv.exe"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_request_accepts_only_auto_and_mpv() {
        assert_eq!(parse_engine_request("").unwrap(), "auto");
        assert_eq!(parse_engine_request("auto").unwrap(), "auto");
        assert_eq!(parse_engine_request(" MPV ").unwrap(), "mpv");
    }

    #[test]
    fn vlc_is_rejected_explicitly() {
        for raw in ["vlc", "VLC", "libvlc"] {
            let e = parse_engine_request(raw).unwrap_err();
            assert!(
                e.contains("已取消 libVLC") && e.contains("仅支持 mpv"),
                "{e}"
            );
        }
        let e = parse_engine_request("ffmpeg").unwrap_err();
        assert!(e.contains("unknown player engine"), "{e}");
    }
}
