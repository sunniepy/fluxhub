//! 语音 OSD 胶囊（`voice-osd`）：**只有焦点在 FluxHub（主窗前台）**时，按下遥控语音键的
//! 「正在聆听… / 正在识别… / 结果」显示在屏幕顶部居中的顶层透明小胶囊里。
//! 其他软件在前台时钩子完全不拦截（Win+H 归微软语音输入），本窗保持隐藏。
//!
//! 设计要点：
//! - **独立顶层透明小窗**（Tauri 第二 webview，label `voice-osd`，启动即建、常驻隐藏）：
//!   不显示主窗、不抢焦点（`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` + `SWP_NOACTIVATE`），
//!   鼠标穿透（`set_ignore_cursor_events`）；位置在**前台窗口（即 FluxHub 主窗）所在显示器**顶部居中。
//! - **只做镜像**：主窗 `remote.ts` 的 OSD store 变化经 `host_command("osd_overlay")` 报上来；
//!   浮窗只渲染 `key === "voice"` 的那一条（聆听/识别/结果），不建第二套文案口径；
//!   非语音 OSD（音量/频道等）仍留在主窗内嵌 OSD。主窗失焦立即收胶囊。
//! - **页面就绪门**：首帧未挂载前不 `Show`，由页面 `osd_overlay_get` 拉状态时标 ready 再显，
//!   避免透明窗先闪一块未上色的底。
//! - **transient/critical 壳侧兜底收窗**：主窗定时器偶发节流时，2.2s 的结果条也要按时收；
//!   sticky（聆听中）不收，等主窗显式清或失焦立即收。
//!
//! 与前端契约：事件名 [`EVENT`] 与 `src/osd/VoiceOsdApp.svelte` 逐字一致；
//! 窗口 label [`LABEL`] 与 `src/main.ts` 的入口判断、`capabilities/osd.json` 的 windows 一致。

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::input_common::own_window_is_foreground;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, GWL_EXSTYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};

/// 浮窗 label（`capabilities/osd.json` 与 `src/main.ts` 按此值分派）。
pub const LABEL: &str = "voice-osd";
/// 宿 → 浮窗页面的推送事件名（与 `src/osd/VoiceOsdApp.svelte` 逐字一致）。
pub const EVENT: &str = "fluxhub://voice-osd";

/// 与 `src/lib/stores/remote.ts` 的 `T_TRANSIENT_MS` / `T_CRITICAL_MS` 同值（壳侧兜底收窗用）。
const TTL_TRANSIENT_MS: u64 = 2200;
const TTL_CRITICAL_MS: u64 = 4000;

/// 浮窗相对显示器顶部的逻辑间距（px，按 DPI 缩放）。
const TOP_MARGIN_LOGICAL: f64 = 28.0;

#[derive(Clone, Default)]
struct Overlay {
    visible: bool,
    /// 主窗当前 OSD 的语义 key：只有 `voice`（语音键聆听/识别/结果）上胶囊，其余留主窗内嵌 OSD。
    key: String,
    text: String,
    detail: String,
    level: String,
    seq: u64,
    /// 浮窗页面已挂载并拉过一次状态：之前不 Show（避免透明窗先露未上色底）。
    ready: bool,
    /// TTL 兜底线程的代次：任何一次镜像都递增，旧的过期线程作废。
    ttl_gen: u64,
}

static STATE: OnceLock<Mutex<Overlay>> = OnceLock::new();

fn state() -> &'static Mutex<Overlay> {
    STATE.get_or_init(|| Mutex::new(Overlay::default()))
}

fn payload(o: &Overlay) -> Value {
    json!({
        "visible": o.visible,
        "text": o.text,
        "detail": o.detail,
        "level": o.level,
        "seq": o.seq,
    })
}

fn hwnd_raw(app: &AppHandle) -> Option<HWND> {
    let win = app.get_webview_window(LABEL)?;
    let raw = win.hwnd().ok()?;
    Some(raw.0 as *mut c_void)
}

/// 浮窗不抢焦点、不进任务栏/Alt-Tab：沿用桌宠那套 `NOACTIVATE | TOOLWINDOW` 并清 `APPWINDOW`。
fn apply_overlay_exstyle(hwnd: HWND) {
    unsafe {
        let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = (cur | (WS_EX_NOACTIVATE as isize) | (WS_EX_TOOLWINDOW as isize))
            & !(WS_EX_APPWINDOW as isize);
        if next != cur {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

/// 在前台窗口所在显示器顶部居中显示（不激活、置顶、不改尺寸）。
fn show_overlay(app: &AppHandle) {
    let Some(hwnd) = hwnd_raw(app) else { return };
    unsafe {
        let fg = GetForegroundWindow();
        let mon = MonitorFromWindow(
            if fg.is_null() { hwnd } else { fg },
            MONITOR_DEFAULTTONEAREST,
        );
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let (mx, my, mw) = if !mon.is_null() && GetMonitorInfoW(mon, &mut mi) != 0 {
            (
                mi.rcMonitor.left,
                mi.rcMonitor.top,
                mi.rcMonitor.right - mi.rcMonitor.left,
            )
        } else {
            (0, 0, 1920)
        };
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut rect);
        let ww = (rect.right - rect.left).max(1);
        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
        let x = mx + ((mw - ww) / 2).max(0);
        let y = my + (TOP_MARGIN_LOGICAL * scale) as i32;
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

fn hide_overlay(app: &AppHandle) {
    if let Some(hwnd) = hwnd_raw(app) {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// 启动时建浮窗（隐藏常驻）。失败只记日志，不阻断宿主启动。
pub fn install(app: &AppHandle) {
    match WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("FluxHub OSD")
        .inner_size(460.0, 140.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .focused(false)
        .visible(false)
        .build()
    {
        Ok(win) => {
            let _ = win.set_ignore_cursor_events(true);
            if let Some(hwnd) = hwnd_raw(app) {
                apply_overlay_exstyle(hwnd);
            }
            fluxhub::elog!("[voice-osd] 浮窗已创建（{LABEL}，隐藏常驻）");
        }
        Err(e) => fluxhub::elog!("[voice-osd] 浮窗创建失败：{e}"),
    }
}

/// `host_command("osd_overlay")`：主窗 OSD store 的镜像入口。
pub fn mirror(app: &AppHandle, args: &Value) -> Value {
    let Some(mut st) = state().lock().ok() else {
        return json!({ "ok": false, "error": "lock poisoned" });
    };
    st.visible = args.get("visible").and_then(Value::as_bool).unwrap_or(false);
    st.key = args
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    st.text = args
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    st.detail = args
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    st.level = args
        .get("level")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    st.seq = args.get("seq").and_then(Value::as_u64).unwrap_or(0);
    st.ttl_gen = st.ttl_gen.wrapping_add(1);
    let pay = payload(&st);
    // 只有「语音键 OSD」且焦点在 FluxHub（主窗前台）时才显示顶部胶囊；其他软件前台不拦不显。
    let show = st.visible && st.key == "voice" && own_window_is_foreground();
    let ready = st.ready;
    let level = st.level.clone();
    let ttl_gen = st.ttl_gen;
    drop(st);

    let _ = app.emit(EVENT, pay);
    if !show {
        hide_overlay(app);
    } else if ready {
        show_overlay(app);
    }

    // 主窗隐藏久了定时器会被节流：transient/critical 由壳侧兜底按时收窗。
    if show && (level == "transient" || level == "critical") {
        let ttl = if level == "critical" {
            TTL_CRITICAL_MS
        } else {
            TTL_TRANSIENT_MS
        };
        let app2 = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ttl));
            let Ok(mut st) = state().lock() else { return };
            if st.ttl_gen != ttl_gen || !st.visible {
                return;
            }
            st.visible = false;
            let pay = payload(&st);
            drop(st);
            let _ = app2.emit(EVENT, pay);
            hide_overlay(&app2);
        });
    }
    json!({ "ok": true, "shown": show })
}

/// `host_command("osd_overlay_get")`：浮窗页面挂载后拉当前状态；同时标 ready 并补显。
pub fn snapshot(app: &AppHandle) -> Value {
    let Ok(mut st) = state().lock() else {
        return payload(&Overlay::default());
    };
    let first = !st.ready;
    st.ready = true;
    let pay = payload(&st);
    let show = st.visible && st.key == "voice" && own_window_is_foreground();
    drop(st);
    if first {
        fluxhub::elog!("[voice-osd] 浮窗页面就绪");
    }
    if show {
        show_overlay(app);
    } else {
        hide_overlay(app);
    }
    pay
}

/// 主窗焦点变化（`on_window_event` 转发）：焦点在 FluxHub 且语音 OSD 在显示 → 弹顶部胶囊；
/// 失焦 → 立即收胶囊（此后 Win+H 归系统 / 微软语音输入）。
pub fn on_main_focus(app: &AppHandle, focused: bool) {
    let (visible, ready, key) = match state().lock() {
        Ok(st) => (st.visible, st.ready, st.key.clone()),
        Err(_) => return,
    };
    if focused && visible && ready && key == "voice" {
        show_overlay(app);
    } else {
        hide_overlay(app);
    }
}
