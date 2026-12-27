//! 内置播放器：视频面嵌进主窗口的「视频区」，控制条由页面画。
//!
//! 为什么不是「主窗口挖透明洞 + 页面覆盖层」：
//! - X11 里**子窗口天然叠在父窗口自身绘制内容之上**，所以只要在客户区的视频区
//!   矩形上开一个 mpv 子窗口，它就一定盖在 WebKit 绘制的内容上面，不需要给
//!   GtkWindow 开 RGBA、不需要同步洞矩形、也不会出现「合成器把透明区画成半透窗」
//!   那类真机上反复出现的问题；
//! - 页面只在视频区之外画东西（标题栏在上、控制条在下），两者互不遮挡。
//!   代价是视频区必须是矩形，且不能被页面元素覆盖——这正是「视频区 + 播放区」
//!   的布局，符合需求。
//!
//! 职责边界：本模块只管「窗口里的那块画面 + 命令 + 状态上报」；
//! 编解码、渲染选路、首帧判定全部复用 S2-D 引擎（`s2d::spawn_player_engine_in_window`），
//! 不另造一套播放链。

use serde_json::{json, Value};
use std::ffi::{c_int, c_ulong, c_void};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::seam::{EngineCmd, EngineEvent, EngineSnapshot, PlayEngineHandle, Viewport};
use crate::shell::hole::PhysicalRect;
use crate::shell::s2d::{
    is_playable_source, player_engine_config, spawn_player_engine_in_window, NativeParent,
};

unsafe extern "C" {
    fn fh_widget_xid(widget: *mut c_void) -> c_ulong;
    fn fh_widget_alloc(widget: *mut c_void, width: *mut c_int, height: *mut c_int);
    fn fh_scale_factor(widget: *mut c_void) -> c_int;
    fn fh_window_fullscreen(window: *mut c_void, on: c_int);
    fn fh_timeout_add(
        ms: u32,
        cb: unsafe extern "C" fn(*mut c_void) -> c_int,
        data: *mut c_void,
    ) -> u32;
}

/// 状态泵周期。100ms 与 `PlayEngineHandle` 的快照节流同拍，既不抖也不顿：
/// 进度条每秒走 10 格，人眼看到的是连续移动。
const PUMP_MS: u32 = 100;

/// 控制条 / 页头由页面画，视频区不能盖住它们；默认区域先给一个居中的 16:9，
/// 页面在首帧布局后会立刻上报真实矩形（`player_area`），这里只避免「起播瞬间
/// 视频窗口盖住整页」。
const DEFAULT_WIDTH_RATIO: f64 = 0.62;

struct Embedded {
    handle: PlayEngineHandle,
    /// GTK 主窗口（`GtkWindow*`），全屏切换与几何查询用。
    window: usize,
    title: String,
    url: String,
    /// 视频区在窗口客户区里的矩形，**设备像素**（X 坐标系）。
    area: PhysicalRect,
    scale: i32,
    fullscreen: bool,
    last_state: Option<EngineSnapshot>,
    opened_at: Instant,
}

static PLAYER: Mutex<Option<Embedded>> = Mutex::new(None);

fn scale_of(window: *mut c_void) -> i32 {
    unsafe { fh_scale_factor(window) }.max(1)
}

/// 页面给的 CSS 像素矩形 → 设备像素矩形。
///
/// 只做等比缩放，不做钳制：页面若把视频区铺到窗口外，是布局 bug，应该看得见
/// （窗口自然被裁掉），而不是被这里悄悄改小、事后对不上账。
fn to_device(x: f64, y: f64, w: f64, h: f64, scale: i32) -> PhysicalRect {
    let s = scale.max(1) as f64;
    PhysicalRect {
        x: (x * s).round() as i32,
        y: (y * s).round() as i32,
        w: (w * s).round().max(1.0) as i32,
        h: (h * s).round().max(1.0) as i32,
    }
}

/// 起播（内嵌）。`window` 是主窗口，`url` 可以是本地文件或网络地址。
///
/// `start_ms`：续播起播位（vod 设计 §3.5 / D9，整数毫秒，0 = 从头）。Windows 壳交给 mpv
/// `--start`；本壳沿用引擎已有的 `EngineCmd::Load { start_ms }`（loadfile 后 seek 到位）。
/// 失败一律返回原文错误：拿不到宿主 XID（窗口没 realize）、源不可播、引擎起不来，
/// 三者都不能假装成功——页面据此显示错误，而不是显示一个永远黑着的视频区。
pub fn open(window: *mut c_void, title: &str, url: &str, start_ms: i64) -> Result<Value, String> {
    if !is_playable_source(url) {
        return Err(format!("media not found: {url}"));
    }
    if PLAYER.lock().unwrap().is_some() {
        return Err("player already running".into());
    }
    if window.is_null() {
        return Err("宿主窗口不可用".into());
    }
    let xid = unsafe { fh_widget_xid(window) };
    if xid == 0 {
        return Err("拿不到宿主窗口 XID（窗口尚未 realize）".into());
    }
    let (mut w, mut h) = (0, 0);
    unsafe { fh_widget_alloc(window, &mut w, &mut h) };
    let scale = scale_of(window);
    let (dw, dh) = (w.max(1) * scale, h.max(1) * scale);
    let vw = (dw as f64 * DEFAULT_WIDTH_RATIO).round() as i32;
    let vh = (vw as f64 * 9.0 / 16.0).round() as i32;
    let area = PhysicalRect {
        x: (dw - vw) / 2,
        y: (dh - vh) / 2,
        w: vw,
        h: vh,
    };

    let t0 = Instant::now();
    let viewport = Viewport {
        x: area.x,
        y: area.y,
        w: area.w as u32,
        h: area.h as u32,
    };
    let mut cfg = player_engine_config();
    cfg.title = format!("FluxHub · {title}");
    let mut handle = spawn_player_engine_in_window(NativeParent::x11(xid as u32), viewport, cfg)
        .map_err(|e| format!("起视频面失败：{e}"))?;
    handle
        .send(EngineCmd::Load {
            url: url.to_string(),
            start_ms: if start_ms > 0 { start_ms } else { 0 },
        })
        .map_err(|e| format!("下发起播命令失败：{e}"))?;
    crate::elog!(
        "[player] 内置视频面已建立 xid=0x{xid:x} area={}x{}+{},{} scale={scale} took={}ms",
        area.w,
        area.h,
        area.x,
        area.y,
        t0.elapsed().as_millis()
    );
    *PLAYER.lock().unwrap() = Some(Embedded {
        handle,
        window: window as usize,
        title: title.to_string(),
        url: url.to_string(),
        area,
        scale,
        fullscreen: false,
        last_state: None,
        opened_at: Instant::now(),
    });
    unsafe { fh_timeout_add(PUMP_MS, pump, std::ptr::null_mut()) };
    Ok(json!({ "mode": "embedded", "title": title, "url": url, "area": rect_json(area) }))
}

fn rect_json(r: PhysicalRect) -> Value {
    json!({ "x": r.x, "y": r.y, "w": r.w, "h": r.h })
}

/// 页面上报视频区（CSS 像素）。窗口尺寸变化时页面会重算并再报一次。
pub fn set_area(args: &Value) -> Result<Value, String> {
    let num = |k: &str| args.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let (x, y, w, h) = (num("x"), num("y"), num("w"), num("h"));
    if w < 1.0 || h < 1.0 {
        return Err("player_area: 宽高必须 > 0".into());
    }
    let mut guard = PLAYER.lock().unwrap();
    let Some(player) = guard.as_mut() else {
        // 布局在起播之前/之后都可能报一次；没有播放器时不算错误，静默丢弃。
        return Ok(json!({ "applied": false }));
    };
    let next = to_device(x, y, w, h, player.scale);
    if next == player.area {
        return Ok(json!({ "applied": false, "area": rect_json(next) }));
    }
    player.area = next;
    // 位置和尺寸都要跟着走：窗口移动/缩放、全屏切换都会同时改这两者，
    // 只发尺寸会让画面留在旧位置（覆盖在标题栏或控制条上）。
    player
        .handle
        .send(EngineCmd::Resize {
            x: next.x,
            y: next.y,
            w: next.w,
            h: next.h,
        })
        .map_err(|e| format!("改变视频区失败：{e}"))?;
    crate::elog!(
        "[player] 视频区 → {}x{}+{},{}",
        next.w,
        next.h,
        next.x,
        next.y
    );
    Ok(json!({ "applied": true, "area": rect_json(next) }))
}

/// 控制条命令。只接受白名单动作，未知动作明确报错（不静默）。
pub fn command(args: &Value) -> Result<Value, String> {
    let action = args.get("action").and_then(Value::as_str).unwrap_or("");
    let mut guard = PLAYER.lock().unwrap();
    if action == "stop" {
        guard.take(); // Drop 里会发 Shutdown 并 join 引擎线程
        crate::elog!("[player] 内置播放器已关闭");
        super::webview::push_event("player:closed", json!({}));
        return Ok(json!({ "stopped": true }));
    }
    let Some(player) = guard.as_mut() else {
        return Err("player not running".into());
    };
    let int = |k: &str| args.get(k).and_then(Value::as_i64).unwrap_or(0);
    let cmd = match action {
        "toggle" => EngineCmd::TogglePause,
        "pause" => EngineCmd::Pause(args.get("value").and_then(Value::as_bool).unwrap_or(false)),
        "seek" => EngineCmd::SeekAbs(int("ms")),
        "seek_rel" => EngineCmd::SeekRel(int("ms")),
        "volume" => EngineCmd::Volume(int("value").clamp(0, 130) as i32),
        "mute" => EngineCmd::Mute(args.get("value").and_then(Value::as_bool).unwrap_or(false)),
        "track" => EngineCmd::SelectTrack {
            kind: args
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            id: int("id"),
        },
        "fullscreen" => {
            let on = args.get("value").and_then(Value::as_bool).unwrap_or(false);
            if player.fullscreen != on {
                unsafe { fh_window_fullscreen(player.window as *mut c_void, on as c_int) };
                player.fullscreen = on;
                crate::elog!("[player] 全屏 {}", if on { "开" } else { "关" });
            }
            return Ok(json!({ "fullscreen": on }));
        }
        other => return Err(format!("unknown player action: {other}")),
    };
    player
        .handle
        .send(cmd)
        .map_err(|e| format!("命令下发失败：{e}"))?;
    Ok(json!({ "sent": action }))
}

/// 是否正在内嵌播放（供命令表与诊断读取，不猜）。
pub fn is_open() -> bool {
    PLAYER.lock().unwrap().is_some()
}

/// 当前播放器信息（页面刷新/重挂载后拉一次，不必等下一个快照）。
pub fn info() -> Value {
    match PLAYER.lock().unwrap().as_ref() {
        Some(p) => json!({
            "open": true,
            "title": p.title,
            "url": p.url,
            "fullscreen": p.fullscreen,
            "area": rect_json(p.area),
        }),
        None => json!({ "open": false }),
    }
}

fn snapshot_json(s: &EngineSnapshot) -> Value {
    json!({
        "position_ms": s.position_ms,
        "duration_ms": s.duration_ms,
        "paused": s.paused,
        "volume": s.volume,
        "muted": s.muted,
        "eof": s.eof,
        "hwdec": s.hwdec,
        "vo": s.vo,
        "dropped": s.dropped_frames,
        "tracks": s.tracks.iter().map(|t| json!({
            "kind": t.kind, "id": t.id, "lang": t.lang, "title": t.title, "selected": t.selected,
        })).collect::<Vec<_>>(),
    })
}

/// GTK 主循环上的状态泵：收事件、推快照、把首帧/EOF 上报给页面。
///
/// 返回 1 继续（`G_SOURCE_CONTINUE`），返回 0 移除定时器——播放器关闭后自己停，
/// 不留下一个每 100ms 空转的回调。
unsafe extern "C" fn pump(_data: *mut c_void) -> c_int {
    let mut guard = match PLAYER.lock() {
        Ok(g) => g,
        Err(_) => return 0,
    };
    let Some(player) = guard.as_mut() else {
        return 0;
    };
    let batch = player.handle.poll(Duration::from_millis(0));
    for event in &batch.events {
        match event {
            EngineEvent::FirstFrame {
                elapsed_ms,
                stats,
                misalignment_px,
            } => {
                crate::elog!(
                    "[player] 首帧 {elapsed_ms}ms non_black={:.4} misalign={:.2}px（起播到首帧总 {}ms）",
                    stats.non_black_ratio,
                    misalignment_px,
                    player.opened_at.elapsed().as_millis()
                );
                super::webview::push_event(
                    "player:first_frame",
                    json!({
                        "elapsed_ms": elapsed_ms,
                        "non_black_ratio": stats.non_black_ratio,
                        "misalignment_px": misalignment_px,
                    }),
                );
            }
            EngineEvent::Loaded { duration_ms, .. } => {
                super::webview::push_event("player:loaded", json!({ "duration_ms": duration_ms }));
            }
            EngineEvent::Eof => {
                crate::elog!("[player] 播放到结尾");
                super::webview::push_event("player:eof", json!({}));
            }
            EngineEvent::Error(message) => {
                crate::elog!("[player] 引擎报错：{message}");
                super::webview::push_event("player:error", json!({ "message": message }));
            }
            EngineEvent::VideoReconfig { format } => {
                super::webview::push_event("player:video", json!({ "format": format }));
            }
        }
    }
    if batch.fatal.as_deref().is_some_and(|m| !m.is_empty()) {
        if let Some(message) = batch.fatal.clone() {
            super::webview::push_event("player:error", json!({ "message": message }));
        }
    }
    if let Some(snapshot) = batch.snapshot {
        let payload = snapshot_json(&snapshot);
        player.last_state = Some(snapshot);
        super::webview::push_event("player:state", payload);
    }
    1
}

/// 关窗/退出前的收尾：显式 drop 引擎，避免 mpv 在已消失的宿主窗口上收尾。
pub fn shutdown() {
    PLAYER.lock().unwrap().take();
}
