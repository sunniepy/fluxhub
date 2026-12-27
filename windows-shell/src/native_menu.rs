//! 播放器原生右键菜单（Win32 `TrackPopupMenuEx`）。
//!
//! 入口统一走 `host_command("native_menu", { kind: "player" })`，不新增 Tauri
//! command（命令白名单锁定为 4 个，见 docs/design-source-crawl-master）。菜单项
//! 来自 `player::info()` 的真实快照：播放/暂停、全屏切换、音轨、字幕；选中后
//! 复用 `player::command` 同一条命令通道，不另造状态。
//!
//! 触发路径有两条：
//! - 视频子窗口右键（`player.rs` 泵线程收到 `WM_RBUTTONUP` 发 `RawPointer::Menu`）；
//! - 页面控制条/宿主区域右键（`PlayerView.svelte` `oncontextmenu` 调 `bridge.nativeMenu`）。
//!
//! `TrackPopupMenuEx` 必须与菜单属主窗口在同一线程，所以跨线程调用会先
//! `run_on_main_thread` 再等待结果；点击本身是异步命令线程，不会被卡住。

use serde_json::{json, Value};
use std::sync::mpsc;
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetWindowRect,
    GetWindowThreadProcessId, PostMessageW, SetForegroundWindow, TrackPopupMenuEx, HMENU,
    MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TPM_TOPALIGN, WM_NULL,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerAction {
    Toggle,
    Fullscreen(bool),
    Track { kind: &'static str, id: i64 },
}

impl PlayerAction {
    pub fn command_args(&self) -> Value {
        match self {
            Self::Toggle => json!({ "action": "toggle" }),
            Self::Fullscreen(on) => json!({ "action": "fullscreen", "value": on }),
            Self::Track { kind, id } => json!({ "action": "track", "kind": kind, "id": id }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackItem {
    pub action: PlayerAction,
    pub label: String,
    pub checked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuPlan {
    pub toggle_label: &'static str,
    pub fullscreen_label: &'static str,
    pub fullscreen_on: bool,
    pub audio: Vec<TrackItem>,
    pub subs: Vec<TrackItem>,
    pub sub_off_checked: bool,
}

fn track_label(kind: &str, title: &str, lang: &str, id: i64, ordinal: usize) -> String {
    let title = title.trim();
    let lang = lang.trim();
    match (title.is_empty(), lang.is_empty()) {
        (false, false) => format!("{title}（{}）", lang.to_ascii_uppercase()),
        (false, true) => title.to_string(),
        (true, false) => lang.to_ascii_uppercase(),
        (true, true) => {
            let label = if kind == "audio" { "音轨" } else { "字幕" };
            format!("{label} {}", if id > 0 { id } else { ordinal as i64 })
        }
    }
}

/// 从 `player::info()` 的快照生成可测试的菜单计划；未在播直接报错。
pub fn plan_from_info(info: &Value) -> Result<MenuPlan, String> {
    if info.get("open").and_then(Value::as_bool) != Some(true) {
        return Err("native_menu: player 未在播放".to_string());
    }
    let state = info.get("state");
    let paused = state
        .and_then(|s| s.get("paused"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let fullscreen_on = info
        .get("fullscreen")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut audio = Vec::new();
    let mut subs = Vec::new();
    if let Some(list) = state
        .and_then(|s| s.get("tracks"))
        .and_then(Value::as_array)
    {
        for (ordinal, track) in list.iter().enumerate() {
            let kind = track.get("kind").and_then(Value::as_str).unwrap_or("");
            let id = track.get("id").and_then(Value::as_i64).unwrap_or(0);
            if id <= 0 || (kind != "audio" && kind != "sub") {
                continue;
            }
            let label = track_label(
                kind,
                track.get("title").and_then(Value::as_str).unwrap_or(""),
                track.get("lang").and_then(Value::as_str).unwrap_or(""),
                id,
                ordinal + 1,
            );
            let item = TrackItem {
                action: PlayerAction::Track {
                    kind: if kind == "audio" { "audio" } else { "sub" },
                    id,
                },
                label,
                checked: track
                    .get("selected")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            if kind == "audio" {
                audio.push(item);
            } else {
                subs.push(item);
            }
        }
    }
    let sub_off_checked = !subs.iter().any(|t| t.checked);
    Ok(MenuPlan {
        toggle_label: if paused { "播放" } else { "暂停" },
        fullscreen_label: if fullscreen_on { "退出全屏" } else { "全屏" },
        fullscreen_on,
        audio,
        subs,
        sub_off_checked,
    })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

struct MenuGuard(HMENU);

impl Drop for MenuGuard {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}

unsafe fn append_label(menu: HMENU, label: &str, flags: u32, id: usize) -> bool {
    let text = wide(label);
    AppendMenuW(menu, MF_STRING | flags, id, text.as_ptr()) != 0
}

unsafe fn append_track(
    menu: HMENU,
    actions: &mut Vec<PlayerAction>,
    item: &TrackItem,
    extra: u32,
) -> Result<(), String> {
    let id = actions.len() + 1;
    if !append_label(
        menu,
        &item.label,
        extra | if item.checked { MF_CHECKED } else { 0 },
        id,
    ) {
        return Err(format!("native_menu: 追加菜单项失败：{}", item.label));
    }
    actions.push(item.action.clone());
    Ok(())
}

fn validate_kind(kind: &str) -> Result<(), String> {
    if kind == "player" {
        Ok(())
    } else {
        Err(format!("native_menu: 未知菜单类型 {kind}"))
    }
}

unsafe fn build_submenu(
    entries: &[TrackItem],
    actions: &mut Vec<PlayerAction>,
    empty_label: &str,
) -> Result<HMENU, String> {
    let sub = CreatePopupMenu();
    if sub.is_null() {
        return Err("native_menu: CreatePopupMenu 失败".to_string());
    }
    if entries.is_empty() {
        append_label(sub, empty_label, MF_GRAYED, 0);
    } else {
        for item in entries {
            append_track(sub, actions, item, 0)?;
        }
    }
    Ok(sub)
}

fn run_menu_on_current_thread(app: &AppHandle, plan: &MenuPlan) -> Result<Value, String> {
    let root = unsafe { CreatePopupMenu() };
    if root.is_null() {
        return Err("native_menu: CreatePopupMenu 失败".to_string());
    }
    let root = MenuGuard(root);
    let mut actions: Vec<PlayerAction> = Vec::new();
    unsafe {
        let toggle_id = actions.len() + 1;
        if !append_label(root.0, plan.toggle_label, 0, toggle_id) {
            return Err("native_menu: 追加播放/暂停失败".to_string());
        }
        actions.push(PlayerAction::Toggle);

        let fullscreen_id = actions.len() + 1;
        if !append_label(root.0, plan.fullscreen_label, 0, fullscreen_id) {
            return Err("native_menu: 追加全屏失败".to_string());
        }
        actions.push(PlayerAction::Fullscreen(!plan.fullscreen_on));

        if AppendMenuW(root.0, MF_SEPARATOR, 0, std::ptr::null()) == 0 {
            return Err("native_menu: 追加分隔线失败".to_string());
        }

        let audio_sub = build_submenu(&plan.audio, &mut actions, "无可用音轨")?;
        let audio_label = wide("音轨");
        if AppendMenuW(
            root.0,
            MF_POPUP | MF_STRING,
            audio_sub as usize,
            audio_label.as_ptr(),
        ) == 0
        {
            return Err("native_menu: 追加音轨子菜单失败".to_string());
        }

        let sub_sub = CreatePopupMenu();
        if sub_sub.is_null() {
            return Err("native_menu: 创建字幕子菜单失败".to_string());
        }
        let off_id = actions.len() + 1;
        if !append_label(
            sub_sub,
            "字幕关",
            if plan.sub_off_checked { MF_CHECKED } else { 0 },
            off_id,
        ) {
            return Err("native_menu: 追加字幕关失败".to_string());
        }
        actions.push(PlayerAction::Track {
            kind: "sub",
            id: 0,
        });
        for item in &plan.subs {
            append_track(sub_sub, &mut actions, item, 0)?;
        }
        let sub_label = wide("字幕");
        if AppendMenuW(
            root.0,
            MF_POPUP | MF_STRING,
            sub_sub as usize,
            sub_label.as_ptr(),
        ) == 0
        {
            return Err("native_menu: 追加字幕子菜单失败".to_string());
        }
    }

    let hwnd = app
        .get_webview_window("main")
        .and_then(|w| w.hwnd().ok())
        .ok_or_else(|| "native_menu: 拿不到主窗口 HWND".to_string())?;
    let hwnd: windows_sys::Win32::Foundation::HWND = hwnd.0 as _;
    let mut point = POINT { x: 0, y: 0 };
    let selected: i32;
    unsafe {
        if GetCursorPos(&mut point) == 0 {
            let mut rect: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut rect) != 0 {
                point.x = (rect.left + rect.right) / 2;
                point.y = (rect.top + rect.bottom) / 2;
            }
        }
        SetForegroundWindow(hwnd);
        selected = TrackPopupMenuEx(
            root.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN,
            point.x,
            point.y,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
    }
    drop(root);

    if selected <= 0 {
        return Ok(json!({
            "ok": true,
            "kind": "player",
            "selected": false,
        }));
    }
    let Some(action) = actions.get(selected as usize - 1) else {
        return Err(format!("native_menu: 未知菜单命令 {selected}"));
    };
    let args = action.command_args();
    let result = crate::player::command(app, &args)
        .map_err(|e| format!("native_menu: 执行 {} 失败：{e}", args["action"]))?;
    Ok(json!({
        "ok": true,
        "kind": "player",
        "selected": true,
        "action": args["action"],
        "result": result,
    }))
}

/// 打开原生菜单。`kind` 目前只支持 `"player"`（播放器的右键菜单）。
pub fn show_player_menu(app: &AppHandle, kind: &str) -> Result<Value, String> {
    validate_kind(kind)?;
    let info = crate::player::info();
    let plan = plan_from_info(&info)?;
    let hwnd = app
        .get_webview_window("main")
        .and_then(|w| w.hwnd().ok())
        .ok_or_else(|| "native_menu: 拿不到主窗口 HWND".to_string())?;
    let hwnd: windows_sys::Win32::Foundation::HWND = hwnd.0 as _;
    let mut pid = 0u32;
    let owner_tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if owner_tid == 0 || owner_tid == unsafe { GetCurrentThreadId() } {
        return run_menu_on_current_thread(app, &plan);
    }
    let (tx, rx) = mpsc::channel();
    let app_clone = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(run_menu_on_current_thread(&app_clone, &plan));
    })
    .map_err(|e| format!("native_menu: 调度主线程失败：{e}"))?;
    rx.recv()
        .map_err(|_| "native_menu: 主线程未返回菜单结果".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info_with_tracks() -> Value {
        json!({
            "open": true,
            "fullscreen": false,
            "state": {
                "paused": true,
                "tracks": [
                    { "kind": "audio", "id": 1, "lang": "jpn", "title": "日语", "selected": true },
                    { "kind": "audio", "id": 2, "lang": "eng", "title": "", "selected": false },
                    { "kind": "sub", "id": 3, "lang": "chi", "title": "", "selected": true }
                ]
            }
        })
    }

    #[test]
    fn plan_reflects_real_snapshot_labels_and_checked_state() {
        let plan = plan_from_info(&info_with_tracks()).unwrap();
        assert_eq!(plan.toggle_label, "播放");
        assert_eq!(plan.fullscreen_label, "全屏");
        assert!(!plan.fullscreen_on);
        assert_eq!(plan.audio.len(), 2);
        assert_eq!(plan.audio[0].label, "日语（JPN）");
        assert_eq!(plan.audio[1].label, "ENG");
        assert!(plan.audio[0].checked);
        assert_eq!(
            plan.audio[0].action,
            PlayerAction::Track {
                kind: "audio",
                id: 1
            }
        );
        assert_eq!(plan.subs.len(), 1);
        assert_eq!(plan.subs[0].label, "CHI");
        assert!(!plan.sub_off_checked);
    }

    #[test]
    fn no_selected_subtitle_checks_off_and_fullscreen_label_toggles() {
        let mut info = info_with_tracks();
        info["fullscreen"] = json!(true);
        info["state"]["paused"] = json!(false);
        info["state"]["tracks"][2]["selected"] = json!(false);
        let plan = plan_from_info(&info).unwrap();
        assert_eq!(plan.toggle_label, "暂停");
        assert_eq!(plan.fullscreen_label, "退出全屏");
        assert!(plan.sub_off_checked);
        assert_eq!(
            PlayerAction::Fullscreen(!plan.fullscreen_on).command_args(),
            json!({ "action": "fullscreen", "value": false })
        );
    }

    #[test]
    fn closed_player_is_rejected_instead_of_faking_a_menu() {
        assert!(plan_from_info(&json!({ "open": false })).is_err());
    }

    #[test]
    fn unknown_kind_is_rejected_before_touching_player_state() {
        assert!(validate_kind("player").is_ok());
        assert!(validate_kind("tray").is_err());
    }

    #[test]
    fn missing_state_still_builds_a_usable_plan() {
        let plan = plan_from_info(&json!({ "open": true, "state": null })).unwrap();
        assert_eq!(plan.toggle_label, "暂停");
        assert!(plan.audio.is_empty());
        assert!(plan.subs.is_empty());
        assert!(plan.sub_off_checked);
    }
}