//! 输入转发公共件（Windows 壳侧）：只在前台时把输入事件转成 `remote:key`。
//!
//! `raw_mouse`（G23 飞鼠 Raw Input 滚轮/右键）与 `remote_keys`（全局低级键盘钩子：
//! 媒体/音量/浏览器键 + Win+H 语音）是两条独立监听路径——各自装监听线程、各自持有
//! `APP` 做幂等守卫；共用的只有「前台判定」与「`remote:key` 发射」这两段，放这里唯一一份。

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// 当前前台窗口是否属于本进程。只比 PID，不依赖窗口句柄类型。
pub fn own_window_is_foreground() -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return false;
    }
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid == std::process::id()
}

/// 向前端发 `remote:key`：`state` 有值（`down`/`up`）带状态；滚轮/媒体键这类无状态事件为 `None`。
/// `app` 传调用方模块的 `APP.get()`——监听线程尚未注册时静默丢弃。
pub fn emit_key(app: Option<&AppHandle>, key: &str, state: Option<&str>) {
    emit_key_with(app, key, state, Value::Null);
}

/// 同 [`emit_key`]，并把 `extra` 对象的字段合并进 payload（语音键手势 `mode`/`heldMs`）。
pub fn emit_key_with(app: Option<&AppHandle>, key: &str, state: Option<&str>, extra: Value) {
    let Some(app) = app else { return };
    let mut payload = match state {
        Some(s) => json!({ "key": key, "state": s }),
        None => json!({ "key": key }),
    };
    if let (Some(obj), Some(ext)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in ext {
            obj.insert(k.clone(), v.clone());
        }
    }
    let _ = app.emit(
        super::NATIVE_EVENT,
        json!({ "topic": "remote:key", "payload": payload }),
    );
}
