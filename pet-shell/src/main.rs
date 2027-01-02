// 发布版用 windows 子系统：否则控制台子系统会让桌宠启动时多带一个黑色控制台窗口（任务栏 / Alt+Tab 可见）。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! FluxHub 桌宠独立壳（Tauri 2 + WebView2）。
//! 只做：透明置顶窗、命名管道收事件、按可交互矩形裁窗口区域实现透明处点击穿透、
//! 拖拽吸附/位置记忆、单实例、托盘、开机自启、右键菜单命令。

mod ipc;
mod tts;
#[path = "../../shared/pet_pipe.rs"]
mod pet_pipe;

use crate::pet_pipe::wide;

use serde_json::{json, Value};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::menu::CheckMenuItem;
use tauri::{Emitter, Manager};

static HITS: Mutex<Vec<[i32; 4]>> = Mutex::new(Vec::new());
static PASS_THROUGH: AtomicBool = AtomicBool::new(false);
/// 桌宠显隐（P2）：真值镜像自 pet.json 的 `visible`；托盘 / 设置页 / 管道三处入口都走 apply_visible。
static VISIBLE: AtomicBool = AtomicBool::new(true);
/// 托盘「显示桌宠」勾选项句柄：显隐变化时同步勾选态。
static TRAY_SHOW: OnceLock<CheckMenuItem<tauri::Wry>> = OnceLock::new();
/// 托盘「大小：小/中/大」勾选项句柄（P2）：页面右键菜单 / 设置页 / 宿主管道改大小都经 apply_size 同步。
static TRAY_SIZE: OnceLock<Vec<(PetSize, CheckMenuItem<tauri::Wry>)>> = OnceLock::new();
/// 全屏避让（P2）：前台全屏 / 演示 / 勿扰时自动让位，独立于用户偏好 `VISIBLE`。
/// 本项为真时窗口临时隐藏（不写 pet.json、不动托盘勾选），退出全屏自动恢复原位置。
static AUTO_HIDDEN: AtomicBool = AtomicBool::new(false);
/// 播放让位（R46）：内置播放页在放视频（直播 / 本地文件 / 点播）时临时让开画面。
/// 与全屏避让同层：不写 pet.json、不动托盘勾选，出画 / 停播自动回位。
static PLAYBACK_HIDDEN: AtomicBool = AtomicBool::new(false);
/// 让位隐藏的实际窗口状态（全屏避让与播放让位的并集），只由 [`sync_window_hidden`] 读写。
static WINDOW_HIDDEN: AtomicBool = AtomicBool::new(false);
/// 桌面漫步（P3，默认关）：真值镜像自 pet.json 的 `walk`；托盘 / 右键 / 设置页 / 快捷键都走 apply_walk。
static WALK: AtomicBool = AtomicBool::new(false);
/// 漫步方向（P3）：+1 向右、-1 向左；到工作区边沿折返时翻转并广播 sys.walk 让形象转身。
static WALK_DIR: AtomicI32 = AtomicI32::new(-1);
/// 托盘「桌面漫步」勾选项句柄：与右键 / 设置页 / 快捷键同源同步（P3）。
static TRAY_WALK: OnceLock<CheckMenuItem<tauri::Wry>> = OnceLock::new();

const WIN_W: f64 = 300.0;
const WIN_H: f64 = 340.0;
const EDGE_SNAP: f64 = 40.0;

/// 桌宠大小三档（设计稿 §4 / P2）：逻辑宽 96 / 128 / 160；窗口恒为 300×340，页面用 `--pet-scale` 缩放形象。
#[derive(Clone, Copy, PartialEq, Eq)]
enum PetSize {
    Small,
    Medium,
    Large,
}

impl PetSize {
    fn parse(raw: &str) -> Self {
        match raw {
            "small" => PetSize::Small,
            "medium" | "mid" => PetSize::Medium,
            _ => PetSize::Large,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            PetSize::Small => "small",
            PetSize::Medium => "medium",
            PetSize::Large => "large",
        }
    }
    fn width(self) -> f64 {
        match self {
            PetSize::Small => 96.0,
            PetSize::Medium => 128.0,
            PetSize::Large => 160.0,
        }
    }
}

/// 桌宠皮肤（P3）：只换配色、不改形象；四套配色在页面里以 CSS 变量 + `data-skin` 实现，壳只存偏好并广播。
#[derive(Clone, Copy, PartialEq, Eq)]
enum PetSkin {
    Classic,
    Peach,
    Grape,
    Ocean,
}

impl PetSkin {
    fn parse(raw: &str) -> Self {
        match raw {
            "peach" => PetSkin::Peach,
            "grape" => PetSkin::Grape,
            "ocean" => PetSkin::Ocean,
            _ => PetSkin::Classic,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            PetSkin::Classic => "classic",
            PetSkin::Peach => "peach",
            PetSkin::Grape => "grape",
            PetSkin::Ocean => "ocean",
        }
    }
}

/// 桌宠配饰（P3 第二批）：只加装饰、不改配色与表情；四件配饰在页面里是固定配色的 SVG 小件，壳只存偏好并广播。
#[derive(Clone, Copy, PartialEq, Eq)]
enum PetAccessory {
    None,
    Bow,
    Crown,
    Scarf,
    Cape,
}

impl PetAccessory {
    fn parse(raw: &str) -> Self {
        match raw {
            "bow" => PetAccessory::Bow,
            "crown" => PetAccessory::Crown,
            "scarf" => PetAccessory::Scarf,
            "cape" => PetAccessory::Cape,
            _ => PetAccessory::None,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            PetAccessory::None => "none",
            PetAccessory::Bow => "bow",
            PetAccessory::Crown => "crown",
            PetAccessory::Scarf => "scarf",
            PetAccessory::Cape => "cape",
        }
    }
}

/// 桌宠音色（v0.10 / R68）：soft 柔声（默认）/ child 儿童童声 / broadcast 播音；
/// 页面语气只改基频、语速、音量与短尾；神经合成里对应不同说话人与语速。
#[derive(Clone, Copy, PartialEq, Eq)]
enum PetVoiceTone {
    Soft,
    Child,
    Broadcast,
}

impl PetVoiceTone {
    fn parse(raw: &str) -> Self {
        match raw {
            "child" => PetVoiceTone::Child,
            "broadcast" => PetVoiceTone::Broadcast,
            _ => PetVoiceTone::Soft,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            PetVoiceTone::Soft => "soft",
            PetVoiceTone::Child => "child",
            PetVoiceTone::Broadcast => "broadcast",
        }
    }
}

/// 桌面漫步一步（P3）：在 [left, right] 工作区内水平走 `step` 像素，到边夹住并折返；返回 (新 x, 新方向)。
/// 纯函数便于单测：不碰窗口，只算坐标与方向。
fn walk_step(x: i32, dir: i32, step: i32, w: i32, left: i32, right: i32) -> (i32, i32) {
    let mut d = if dir >= 0 { 1 } else { -1 };
    let max_x = (right - w).max(left);
    if max_x <= left {
        return (left, d);
    }
    let mut nx = x + d * step.max(1);
    if nx <= left {
        nx = left;
        d = 1;
    } else if nx >= max_x {
        nx = max_x;
        d = -1;
    }
    (nx.clamp(left, max_x), d)
}

/// 左键是否按下：漫步期间用户按住左键拖动时暂停让位，拖拽落点仍由 commit_drag_landing 记录。
fn left_button_down() -> bool {
    unsafe {
        let s = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_LBUTTON as i32,
        ) as u16;
        (s & 0x8000) != 0
    }
}

/// 多显示器恢复（P2）：把归一化坐标 (fx, fy ∈ 0..1) 还原到指定显示器物理矩形并夹在屏内。
fn restore_on_monitor(fx: f64, fy: f64, mx: i32, my: i32, mw: i32, mh: i32, w: i32, h: i32) -> (i32, i32) {
    let rx = mx + (fx.clamp(0.0, 1.0) * mw as f64).round() as i32;
    let ry = my + (fy.clamp(0.0, 1.0) * mh as f64).round() as i32;
    (
        rx.clamp(mx, (mx + mw - w).max(mx)),
        ry.clamp(my, (my + mh - h).max(my)),
    )
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

fn hwnd_raw(window: &tauri::WebviewWindow) -> Option<*mut c_void> {
    window.hwnd().ok().map(|h| h.0 as *mut c_void)
}

fn config_path() -> PathBuf {
    ipc::dirs_data().join("pet.json")
}

fn default_config() -> Value {
    json!({
        "enabled": true,
        "x": Value::Null,
        "y": Value::Null,
        "passThrough": false,
        "autoStart": false,
        // 桌宠语音（v0.2）：默认开，右键菜单可关；前端用 WebView2 本地系统语音念自己的短提示。
        "voice": true,
        // 桌宠显隐（P2）：记住上次状态，默认显示；托盘菜单 / 设置页可切。
        "visible": true,
        // 桌宠大小（P2）：small / medium / large = 逻辑宽 96 / 128 / 160；默认 large 保持既有观感。
        "size": "large",
        // 桌宠气泡（P2）：false 时只做表情不出气泡（critical 也不出）；右键菜单 / 设置页可切。
        "bubble": true,
        // 桌宠皮肤（P3）：classic / peach / grape / ocean，只换配色不改形象；默认 classic（既有观感）。
        "skin": "classic",
        // 桌宠配饰（P3 第二批）：none / bow / crown / scarf / cape，只戴装饰不改配色与表情；默认无。
        "accessory": "none",
        // 桌宠音色（v0.10）：soft 柔声（默认）/ child 儿童童声；设置页分段切换，重启保持。
        "voiceTone": "soft",
        // 桌面漫步（P3）：默认关；开启后沿所在显示器工作区底边左右走、到边折返。
        "walk": false
    })
}

fn load_config() -> Value {
    let mut cfg = default_config();
    if let Ok(text) = std::fs::read_to_string(config_path()) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let Some(o) = v.as_object() {
                for (k, val) in o {
                    cfg[k] = val.clone();
                }
            }
        }
    }
    cfg
}

fn save_config(cfg: &Value) {
    let _ = std::fs::create_dir_all(ipc::dirs_data());
    let _ = std::fs::write(config_path(), cfg.to_string());
}

fn set_config_bool(key: &str, val: bool) -> Value {
    let mut cfg = load_config();
    cfg[key] = json!(val);
    save_config(&cfg);
    cfg
}

fn set_config_value(key: &str, val: Value) -> Value {
    let mut cfg = load_config();
    cfg[key] = val;
    save_config(&cfg);
    cfg
}

/// 大小三档的唯一实现（P2）：写 pet.json `size` → 同步托盘勾选 → 通知页面缩放（sys.size）。
/// 入口：页面右键菜单（pet_set_size）/ 托盘三项 / 宿主设置页（pet.config）。
fn apply_size(app: &tauri::AppHandle, raw: &str, source: &str) -> PetSize {
    let size = PetSize::parse(raw);
    let _ = set_config_value("size", json!(size.as_str()));
    if let Some(items) = TRAY_SIZE.get() {
        for (id, item) in items {
            let _ = item.set_checked(*id == size);
        }
    }
    let _ = app.emit(
        "pet://event",
        json!({ "name": "sys.size", "data": { "size": size.as_str(), "width": size.width() } }),
    );
    ipc::log(&format!("size={} source={source}", size.as_str()));
    size
}

#[tauri::command]
fn pet_set_size(app: tauri::AppHandle, size: String) -> Value {
    let s = apply_size(&app, &size, "menu");
    json!({ "ok": true, "size": s.as_str() })
}

/// 气泡开关（P2）唯一实现：写 pet.json `bubble` → 通知页面（sys.bubble，关时立即收气泡）。
fn apply_bubble(app: &tauri::AppHandle, enabled: bool, source: &str) {
    let _ = set_config_value("bubble", json!(enabled));
    let _ = app.emit(
        "pet://event",
        json!({ "name": "sys.bubble", "data": { "enabled": enabled } }),
    );
    ipc::log(&format!("bubble={enabled} source={source}"));
}

#[tauri::command]
fn pet_set_bubble(app: tauri::AppHandle, enabled: bool) -> Value {
    apply_bubble(&app, enabled, "menu");
    json!({ "ok": true, "bubble": enabled })
}

/// 皮肤切换唯一实现（P3）：写 pet.json `skin` → 通知页面（sys.skin）。入口：右键菜单 / 设置页（pet.config）。
fn apply_skin(app: &tauri::AppHandle, raw: &str, source: &str) -> PetSkin {
    let skin = PetSkin::parse(raw);
    let _ = set_config_value("skin", json!(skin.as_str()));
    let _ = app.emit(
        "pet://event",
        json!({ "name": "sys.skin", "data": { "skin": skin.as_str() } }),
    );
    ipc::log(&format!("skin={} source={source}", skin.as_str()));
    skin
}

#[tauri::command]
fn pet_set_skin(app: tauri::AppHandle, skin: String) -> Value {
    let s = apply_skin(&app, &skin, "menu");
    json!({ "ok": true, "skin": s.as_str() })
}

/// 配饰切换唯一实现（P3 第二批）：写 pet.json `accessory` → 通知页面（sys.accessory）。
/// 入口：页面右键菜单（pet_set_accessory）/ 设置页（pet.config）。
fn apply_accessory(app: &tauri::AppHandle, raw: &str, source: &str) -> PetAccessory {
    let acc = PetAccessory::parse(raw);
    let _ = set_config_value("accessory", json!(acc.as_str()));
    let _ = app.emit(
        "pet://event",
        json!({ "name": "sys.accessory", "data": { "accessory": acc.as_str() } }),
    );
    ipc::log(&format!("accessory={} source={source}", acc.as_str()));
    acc
}

#[tauri::command]
fn pet_set_accessory(app: tauri::AppHandle, accessory: String) -> Value {
    let a = apply_accessory(&app, &accessory, "menu");
    json!({ "ok": true, "accessory": a.as_str() })
}

/// 切换桌宠音色（v0.10）：写 pet.json `voiceTone` + 广播 sys.voiceTone（设置页经宿主 pet.config 热同步，同一实现）。
fn apply_voice_tone(app: &tauri::AppHandle, raw: &str, source: &str) -> PetVoiceTone {
    let tone = PetVoiceTone::parse(raw);
    let _ = set_config_value("voiceTone", json!(tone.as_str()));
    let _ = app.emit(
        "pet://event",
        json!({ "name": "sys.voiceTone", "data": { "tone": tone.as_str() } }),
    );
    ipc::log(&format!("voiceTone={} source={source}", tone.as_str()));
    tone
}

#[tauri::command]
fn pet_set_voice_tone(app: tauri::AppHandle, tone: String) -> Value {
    let t = apply_voice_tone(&app, &tone, "page");
    json!({ "ok": true, "tone": t.as_str() })
}

/// 漫步落点写回 pet.json（P3）：与拖拽落点同格式（x/y + monitor/fx/fy），不刷 drag 日志。
fn persist_position(window: &tauri::WebviewWindow, x: i32, y: i32) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let w = (WIN_W * scale) as i32;
    let h = (WIN_H * scale) as i32;
    let mut cfg = load_config();
    cfg["x"] = json!(x);
    cfg["y"] = json!(y);
    if let Some((name, mx, my, mw, mh)) = monitor_for_point(window, x, y, w, h) {
        cfg["monitor"] = json!(name);
        cfg["fx"] = json!(round6((x - mx) as f64 / mw.max(1) as f64));
        cfg["fy"] = json!(round6((y - my) as f64 / mh.max(1) as f64));
    }
    save_config(&cfg);
}

/// 桌面漫步开关唯一实现（P3）：写 pet.json `walk` → 同步托盘勾选 → 通知页面（sys.walk）。
/// 入口：右键菜单（pet_set_walk）/ 托盘勾选 / 设置页（pet.config）/ 全局快捷键 Ctrl+Alt+W。
/// 关闭时把当前落点写回 pet.json，下次启动从停下的位置继续。
fn apply_walk(app: &tauri::AppHandle, enabled: bool, source: &str) {
    let was = WALK.swap(enabled, Ordering::SeqCst);
    let _ = set_config_value("walk", json!(enabled));
    if let Some(item) = TRAY_WALK.get() {
        let _ = item.set_checked(enabled);
    }
    if !enabled && was {
        if let Some(win) = app.get_webview_window("pet") {
            if let Ok(p) = win.outer_position() {
                persist_position(&win, p.x, p.y);
            }
        }
    }
    let _ = app.emit(
        "pet://event",
        json!({
            "name": "sys.walk",
            "data": { "enabled": enabled, "walking": false, "dir": WALK_DIR.load(Ordering::SeqCst) }
        }),
    );
    ipc::log(&format!("walk={enabled} source={source}"));
}

#[tauri::command]
fn pet_set_walk(app: tauri::AppHandle, enabled: bool) -> Value {
    apply_walk(&app, enabled, "menu");
    json!({ "ok": true, "walk": enabled })
}

/// 窗口所在显示器的工作区（已扣任务栏）：漫步沿它的底边来回走，不越到别的显示器、不压任务栏。
fn work_area_for_window(window: &tauri::WebviewWindow) -> (i32, i32, i32, i32) {
    unsafe {
        use windows_sys::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        let Some(hwnd) = hwnd_raw(window) else {
            return primary_work_area();
        };
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if mon.is_null() {
            return primary_work_area();
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return primary_work_area();
        }
        let r = mi.rcWork;
        (r.left, r.top, r.right, r.bottom)
    }
}

/// 桌面漫步循环（P3，默认关）：开启时约 25fps、每拍 2px（≈50px/s）水平挪窗，y 不动。
/// 关闭 / 隐藏 / 全屏避让 / 锁定位置 / 按住左键拖动时自动暂停；起步与转身广播 sys.walk；
/// 停下时把落点写回 pet.json（每 5s 也落一次盘，避免强退丢位）。关闭时线程只做 160ms 一次的廉价检查。
fn spawn_walk(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new()
        .name("fluxhub-pet-walk".into())
        .spawn(move || {
            let step = 2;
            let mut moving = false;
            let mut ticks_since_save = 0u32;
            loop {
                if !WALK.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(160));
                    continue;
                }
                std::thread::sleep(Duration::from_millis(40));
                let Some(win) = app.get_webview_window("pet") else {
                    continue;
                };
                let can_walk = WALK.load(Ordering::SeqCst)
                    && is_visible()
                    && !PASS_THROUGH.load(Ordering::SeqCst)
                    && !left_button_down();
                if !can_walk {
                    if moving {
                        moving = false;
                        ticks_since_save = 0;
                        if let Ok(p) = win.outer_position() {
                            persist_position(&win, p.x, p.y);
                            ipc::log(&format!("walk stop x={} y={}", p.x, p.y));
                        }
                        let _ = app.emit(
                            "pet://event",
                            json!({
                                "name": "sys.walk",
                                "data": {
                                    "enabled": WALK.load(Ordering::SeqCst),
                                    "walking": false,
                                    "dir": WALK_DIR.load(Ordering::SeqCst)
                                }
                            }),
                        );
                    }
                    continue;
                }
                let Ok(pos) = win.outer_position() else {
                    continue;
                };
                let scale = win.scale_factor().unwrap_or(1.0);
                let w = (WIN_W * scale) as i32;
                let (wl, _wt, wr, _wb) = work_area_for_window(&win);
                let dir = WALK_DIR.load(Ordering::SeqCst);
                let (nx, ndir) = walk_step(pos.x, dir, step, w, wl, wr);
                if nx != pos.x {
                    let _ = win.set_position(tauri::PhysicalPosition::new(nx, pos.y));
                }
                let flipped = ndir != dir;
                WALK_DIR.store(ndir, Ordering::SeqCst);
                if !moving || flipped {
                    moving = true;
                    let _ = app.emit(
                        "pet://event",
                        json!({
                            "name": "sys.walk",
                            "data": { "enabled": true, "walking": true, "dir": ndir }
                        }),
                    );
                }
                ticks_since_save += 1;
                if ticks_since_save >= 125 {
                    ticks_since_save = 0;
                    persist_position(&win, nx, pos.y);
                }
            }
        });
}

/// 按可交互矩形裁窗口区域：区域外不属于窗口，鼠标天然落到下层桌面/窗口（无需命中钩子）。
fn apply_region(window: &tauri::WebviewWindow, hits: &[[i32; 4]], pass: bool) {
    let Some(hwnd) = hwnd_raw(window) else {
        return;
    };
    unsafe {
        use windows_sys::Win32::Graphics::Gdi::{
            CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_OR,
        };
        if pass || hits.is_empty() {
            SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
            return;
        }
        let rgn = CreateRectRgn(0, 0, 1, 1);
        if rgn.is_null() {
            return;
        }
        for r in hits {
            let tmp = CreateRectRgn(r[0], r[1], r[2], r[3]);
            if tmp.is_null() {
                continue;
            }
            CombineRgn(rgn, rgn, tmp, RGN_OR);
            DeleteObject(tmp);
        }
        if SetWindowRgn(hwnd, rgn, 1) == 0 {
            DeleteObject(rgn);
        }
    }
}

/// 用户偏好（托盘勾选 / pet.json 的 `visible`）；与全屏避让无关。
fn user_visible() -> bool {
    VISIBLE.load(Ordering::SeqCst)
}

fn auto_hidden() -> bool {
    AUTO_HIDDEN.load(Ordering::SeqCst)
}

fn playback_hidden() -> bool {
    PLAYBACK_HIDDEN.load(Ordering::SeqCst)
}

/// 对外口径（IPC 事件门禁）：用户关了、正在全屏避让或正在播放让位，都算「不可见」——事件丢弃、不补播。
pub fn is_visible() -> bool {
    user_visible() && !auto_hidden() && !playback_hidden()
}

/// `SHQueryUserNotificationState` 的取值（Win32 `QUERY_USER_NOTIFICATION_STATE`）。
const QUNS_BUSY: i32 = 2;
const QUNS_RUNNING_D3D_FULL_SCREEN: i32 = 3;
const QUNS_PRESENTATION_MODE: i32 = 4;

/// 全屏避让判据（设计稿 desktop-pet.md §全屏避让）：忙碌 / 独占全屏 / 演示模式让位。
fn should_avoid(state: i32) -> bool {
    matches!(state, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
}

fn notification_state() -> i32 {
    unsafe {
        let mut st = 0i32;
        let hr = windows_sys::Win32::UI::Shell::SHQueryUserNotificationState(&mut st);
        if hr >= 0 { st } else { 0 }
    }
}

/// 前台窗口是否占满整个显示器（无边框全屏 / 游戏 / 全屏视频播放）：
/// 仅当窗口未最大化（`IsZoomed`=0）、不是桌面/任务栏外壳、不是本进程窗口，
/// 且矩形覆盖所在显示器才成立——普通窗口与带任务栏的最大化窗口不误判。
fn foreground_covers_monitor() -> bool {
    unsafe {
        use windows_sys::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
            IsZoomed,
        };
        let fg = GetForegroundWindow();
        if fg.is_null() || IsWindowVisible(fg) == 0 || IsZoomed(fg) != 0 {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == windows_sys::Win32::System::Threading::GetCurrentProcessId() {
            return false;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, cls.as_mut_ptr(), cls.len() as i32);
        if n > 0 {
            let name = String::from_utf16_lossy(&cls[..n as usize]);
            if matches!(
                name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }
        let mut wr: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
        if GetWindowRect(fg, &mut wr) == 0 {
            return false;
        }
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if mon.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        // 容忍 1px 取整误差；要求确实有面积。
        wr.right - wr.left > 0
            && wr.bottom - wr.top > 0
            && wr.left <= m.left + 1
            && wr.top <= m.top + 1
            && wr.right >= m.right - 1
            && wr.bottom >= m.bottom - 1
    }
}

/// 当前是否应让位：外壳通知状态命中三态之一，或前台窗口占满显示器。
fn compute_auto_hide() -> (bool, i32) {
    let st = notification_state();
    (should_avoid(st) || foreground_covers_monitor(), st)
}

/// 全屏避让唯一实现：只切窗口显隐（不写配置、不动托盘、不发 sys.visibility），退出时恢复原位置。
fn apply_auto_hide(app: &tauri::AppHandle, hidden: bool, state: i32, source: &str) {
    if AUTO_HIDDEN.swap(hidden, Ordering::SeqCst) == hidden {
        return;
    }
    sync_window_hidden(app);
    ipc::log(&format!("autoHide={hidden} state={state} source={source}"));
}

/// 播放让位（R46）：宿主在内置播放页出现视频轨时发 `sys.playback {hidden:true}`，
/// 出画（纯音频 / 切换音轨）或停播时发 false。与全屏避让共用同一套让位 / 回位实现。
fn apply_playback_hide(app: &tauri::AppHandle, hidden: bool, source: &str) {
    if PLAYBACK_HIDDEN.swap(hidden, Ordering::SeqCst) == hidden {
        return;
    }
    sync_window_hidden(app);
    ipc::log(&format!("playbackHide={hidden} source={source}"));
}

/// 让位判据：全屏避让与播放让位任一成立就隐藏（纯函数，单测直接拨）。
fn should_hide_window(auto: bool, playback: bool) -> bool {
    auto || playback
}

/// 让位唯一实现：按两条让位标记的并集切窗口显隐；回位时仍尊重用户偏好（关了就保持关）。
fn sync_window_hidden(app: &tauri::AppHandle) {
    let hidden = should_hide_window(auto_hidden(), playback_hidden());
    if WINDOW_HIDDEN.swap(hidden, Ordering::SeqCst) == hidden {
        return;
    }
    if let Some(win) = app.get_webview_window("pet") {
        if hidden {
            let _ = win.hide();
        } else if user_visible() {
            let _ = win.show();
            // 同 apply_visible：show 会重写扩展样式，重贴后再按命中矩形裁区域。
            apply_exstyle(&win);
            let pass = PASS_THROUGH.load(Ordering::SeqCst);
            let hits = HITS.lock().map(|h| h.clone()).unwrap_or_default();
            apply_region(&win, &hits, pass);
        }
    }
}

/// 全屏避让轮询（约 1.2s）：前台变化对桌宠是低频事件，轮询足够且不引入钩子。
fn spawn_fullscreen_watch(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new()
        .name("fluxhub-pet-fullscreen".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(1200));
            let (avoid, st) = compute_auto_hide();
            if avoid != auto_hidden() {
                apply_auto_hide(&app, avoid, st, if should_avoid(st) { "shell" } else { "foreground" });
            }
        });
}

/// 桌宠全局快捷键（v0.7）：Ctrl+Alt+ 字母，无论前台是哪个软件都生效。
/// 用系统 RegisterHotKey（不进前台键盘钩子，不拦截其他软件输入），单个冲突只记日志不阻断其余项。
const PET_HOTKEY_ID: i32 = 0x4648; // 'FH' 隐藏 / 显示桌宠（切换）
const HOTKEY_SHOW_MAIN: i32 = 0x464D; // 'FM' 显示主界面
const HOTKEY_LOCK: i32 = 0x464C; // 'FL' 锁定位置（点击穿透切换）
const HOTKEY_VOICE: i32 = 0x4656; // 'FV' 语音提示开关
const HOTKEY_BUBBLE: i32 = 0x4642; // 'FB' 气泡提示开关
const HOTKEY_SIZE: i32 = 0x4653; // 'FS' 大小三档循环
const HOTKEY_WALK: i32 = 0x4657; // 'FW' 桌面漫步开关（P3）

fn spawn_hotkey_toggle(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new()
        .name("fluxhub-pet-hotkey".into())
        .spawn(move || unsafe {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
            };
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, GetMessageW, TranslateMessage, MSG, WM_HOTKEY,
            };
            let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
            let table: [(i32, &str, u32); 7] = [
                (PET_HOTKEY_ID, "ctrl+alt+h", 0x48),
                (HOTKEY_SHOW_MAIN, "ctrl+alt+m", 0x4D),
                (HOTKEY_LOCK, "ctrl+alt+l", 0x4C),
                (HOTKEY_VOICE, "ctrl+alt+v", 0x56),
                (HOTKEY_BUBBLE, "ctrl+alt+b", 0x42),
                (HOTKEY_SIZE, "ctrl+alt+s", 0x53),
                (HOTKEY_WALK, "ctrl+alt+w", 0x57),
            ];
            let mut ok_count = 0;
            for (id, label, vk) in table {
                if RegisterHotKey(std::ptr::null_mut(), id, mods, vk) != 0 {
                    ok_count += 1;
                } else {
                    ipc::log(&format!(
                        "hotkey register failed {label} err={}",
                        windows_sys::Win32::Foundation::GetLastError()
                    ));
                }
            }
            if ok_count == 0 {
                return;
            }
            ipc::log(&format!("hotkey registered count={ok_count}"));
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
                if r <= 0 {
                    break;
                }
                if msg.message == WM_HOTKEY {
                    match msg.wParam as i32 {
                        PET_HOTKEY_ID => apply_visible(&app, !user_visible(), "hotkey"),
                        HOTKEY_SHOW_MAIN => {
                            let action = forward_to_main("show_main");
                            ipc::log(&format!("hotkey show_main action={action}"));
                        }
                        HOTKEY_LOCK => {
                            let next = !load_config()["passThrough"].as_bool().unwrap_or(false);
                            let _ = set_config_bool("passThrough", next);
                            if let Some(win) = app.get_webview_window("pet") {
                                set_pass_through_window(&win, next);
                            }
                            let _ = app.emit(
                                "pet://event",
                                json!({ "name": "sys.passThrough", "data": { "state": next } }),
                            );
                            ipc::log(&format!("passThrough={next} source=hotkey"));
                        }
                        HOTKEY_VOICE => {
                            let next = !load_config()["voice"].as_bool().unwrap_or(true);
                            let _ = set_config_bool("voice", next);
                            let _ = app.emit(
                                "pet://event",
                                json!({ "name": "sys.voice", "data": { "enabled": next } }),
                            );
                            ipc::log(&format!("voice={next} source=hotkey"));
                        }
                        HOTKEY_BUBBLE => {
                            let next = !load_config()["bubble"].as_bool().unwrap_or(true);
                            apply_bubble(&app, next, "hotkey");
                        }
                        HOTKEY_SIZE => {
                            let cur = load_config()["size"].as_str().unwrap_or("large").to_string();
                            let next = match cur.as_str() {
                                "small" => "medium",
                                "medium" => "large",
                                _ => "small",
                            };
                            apply_size(&app, next, "hotkey");
                        }
                        HOTKEY_WALK => {
                            let next = !load_config()["walk"].as_bool().unwrap_or(false);
                            apply_walk(&app, next, "hotkey");
                        }
                        _ => {}
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
}

/// 桌宠显隐的唯一实现（P2）：托盘菜单 / 托盘双击 / 右键菜单 / 主程序管道 / 全局快捷键都调这里。
/// 做四件事：切窗口显隐（隐藏时保留托盘图标）、同步托盘勾选、写 pet.json 记住状态、通知页面收声。
fn apply_visible(app: &tauri::AppHandle, visible: bool, source: &str) {
    VISIBLE.store(visible, Ordering::SeqCst);
    // 全屏避让 / 播放让位期间只记偏好不弹窗：退出让位后 sync_window_hidden 会按 user_visible() 恢复。
    let show_now = visible && !auto_hidden() && !playback_hidden();
    if let Some(win) = app.get_webview_window("pet") {
        if show_now {
            let _ = win.show();
            // tao 的 show 会重写 GWL_EXSTYLE：重贴「不进任务栏 / Alt+Tab / 不抢焦点」。
            apply_exstyle(&win);
            // 隐藏期间页面可能更新过命中矩形：重新按当前矩形裁窗口区域。
            let pass = PASS_THROUGH.load(Ordering::SeqCst);
            let hits = HITS.lock().map(|h| h.clone()).unwrap_or_default();
            apply_region(&win, &hits, pass);
        } else {
            let _ = win.hide();
        }
    }
    if let Some(item) = TRAY_SHOW.get() {
        let _ = item.set_checked(visible);
    }
    let _ = set_config_bool("visible", visible);
    let _ = app.emit(
        "pet://event",
        json!({ "name": "sys.visibility", "data": { "visible": visible } }),
    );
    ipc::log(&format!("visible={visible} source={source}"));
}

fn set_pass_through_window(window: &tauri::WebviewWindow, state: bool) {
    PASS_THROUGH.store(state, Ordering::SeqCst);
    let _ = window.set_ignore_cursor_events(state);
    let hits = HITS.lock().map(|h| h.clone()).unwrap_or_default();
    apply_region(window, &hits, state);
}

fn primary_work_area() -> (i32, i32, i32, i32) {
    unsafe {
        let mut rect: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
        let ok = windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(
            windows_sys::Win32::UI::WindowsAndMessaging::SPI_GETWORKAREA,
            0,
            &mut rect as *mut _ as *mut c_void,
            0,
        );
        if ok != 0 {
            (rect.left, rect.top, rect.right, rect.bottom)
        } else {
            (0, 0, 1920, 1080)
        }
    }
}

fn default_position(window: &tauri::WebviewWindow) -> (i32, i32) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let w = (WIN_W * scale) as i32;
    let h = (WIN_H * scale) as i32;
    let (_left, _top, right, bottom) = primary_work_area();
    (right - w - 16, bottom - h)
}

/// 窗口中心落在哪块显示器上：返回 (设备名, 物理 x, y, 宽, 高)；都不命中退回主显示器。
fn monitor_for_point(
    window: &tauri::WebviewWindow,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Option<(String, i32, i32, i32, i32)> {
    let cx = x + w / 2;
    let cy = y + h / 2;
    let mut list = window.available_monitors().unwrap_or_default();
    if list.is_empty() {
        if let Ok(Some(p)) = window.primary_monitor() {
            list.push(p);
        }
    }
    let mut first: Option<(String, i32, i32, i32, i32)> = None;
    for m in &list {
        let p = m.position();
        let s = m.size();
        let (mx, my, mw, mh) = (p.x, p.y, s.width as i32, s.height as i32);
        let item = (m.name().cloned().unwrap_or_default(), mx, my, mw, mh);
        if cx >= mx && cx < mx + mw && cy >= my && cy < my + mh {
            return Some(item);
        }
        if first.is_none() {
            first = Some(item);
        }
    }
    first
}

/// 宿主设置页改桌宠项（P2）：`pet.config` 管道事件带 size / bubble / passThrough / voice，
/// 逐项写 pet.json 并热更新页面与窗口（与右键菜单/托盘同一实现）。
pub fn apply_host_config(app: &tauri::AppHandle, data: &Value) {
    if let Some(v) = data.get("size").and_then(Value::as_str) {
        apply_size(app, v, "host");
    }
    if let Some(v) = data.get("bubble").and_then(Value::as_bool) {
        apply_bubble(app, v, "host");
    }
    if let Some(v) = data.get("voice").and_then(Value::as_bool) {
        let _ = set_config_value("voice", json!(v));
        let _ = app.emit(
            "pet://event",
            json!({ "name": "sys.voice", "data": { "enabled": v } }),
        );
        ipc::log(&format!("voice={v} source=host"));
    }
    if let Some(v) = data.get("passThrough").and_then(Value::as_bool) {
        let _ = set_config_value("passThrough", json!(v));
        if let Some(win) = app.get_webview_window("pet") {
            set_pass_through_window(&win, v);
        }
        let _ = app.emit(
            "pet://event",
            json!({ "name": "sys.passThrough", "data": { "state": v } }),
        );
        ipc::log(&format!("passThrough={v} source=host"));
    }
    // P3：皮肤换色 + 桌面漫步（设置页入口，与右键菜单/托盘/快捷键同一实现）。
    if let Some(v) = data.get("skin").and_then(Value::as_str) {
        apply_skin(app, v, "host");
    }
    if let Some(v) = data.get("walk").and_then(Value::as_bool) {
        apply_walk(app, v, "host");
    }
    if let Some(v) = data.get("accessory").and_then(Value::as_str) {
        apply_accessory(app, v, "host");
    }
    // v0.10：语音音色（柔和 / 儿童），设置页入口。
    if let Some(v) = data.get("voiceTone").and_then(Value::as_str) {
        apply_voice_tone(app, v, "host");
    }
}

/// 位置归位（设置页「归位到主屏右下角」/ `pet.reset_position`）：清掉多屏记忆回默认位。
pub fn reset_position(app: &tauri::AppHandle) {
    let Some(win) = app.get_webview_window("pet") else {
        return;
    };
    let (x, y) = default_position(&win);
    let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
    let mut cfg = load_config();
    cfg["x"] = json!(x);
    cfg["y"] = json!(y);
    if let Some(o) = cfg.as_object_mut() {
        o.remove("monitor");
        o.remove("fx");
        o.remove("fy");
    }
    save_config(&cfg);
    ipc::log(&format!("position reset x={x} y={y}"));
}

#[tauri::command]
fn pet_init(window: tauri::WebviewWindow) -> Value {
    let cfg = load_config();
    let pass = cfg["passThrough"].as_bool().unwrap_or(false);
    let scale = window.scale_factor().unwrap_or(1.0);
    let hwnd = hwnd_raw(&window).map(|p| p as isize).unwrap_or(0);
    let size = PetSize::parse(cfg["size"].as_str().unwrap_or("large"));
    let out = json!({
        "ok": true,
        "config": cfg,
        "scale": scale,
        "window": { "w": WIN_W, "h": WIN_H },
        "passThrough": pass,
        "hwnd": hwnd,
        // 页面据此决定启动问候是否发声（隐藏/全屏避让中不打扰）。
        "shown": is_visible(),
        "size": { "id": size.as_str(), "width": size.width() }
    });
    ipc::log("cmd pet_init");
    out
}

#[tauri::command]
fn pet_set_hit(window: tauri::WebviewWindow, rects: Vec<Vec<f64>>) -> Value {
    let scale = window.scale_factor().unwrap_or(1.0);
    let mut next: Vec<[i32; 4]> = Vec::new();
    for r in &rects {
        if r.len() != 4 {
            continue;
        }
        let x1 = (r[0] * scale).floor() as i32;
        let y1 = (r[1] * scale).floor() as i32;
        let x2 = (r[2] * scale).ceil() as i32;
        let y2 = (r[3] * scale).ceil() as i32;
        if x2 > x1 && y2 > y1 {
            next.push([x1, y1, x2, y2]);
        }
    }
    let pass = PASS_THROUGH.load(Ordering::SeqCst);
    if let Ok(mut guard) = HITS.lock() {
        *guard = next.clone();
    }
    apply_region(&window, &next, pass);
    json!({ "ok": true, "count": next.len() })
}

/// 拖拽采样世代（P2）：每次按下开始拖拽自增；旧的采样线程发现世代变了直接退出。
static DRAG_SEQ: AtomicU64 = AtomicU64::new(0);

/// 拖拽落点：夹到所在显示器内、写回 x/y + monitor/fx/fy 并记日志。
fn commit_drag_landing(window: &tauri::WebviewWindow, x: i32, y: i32) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let size = window
        .outer_size()
        .unwrap_or(tauri::PhysicalSize::new((WIN_W * scale) as u32, (WIN_H * scale) as u32));
    let (mut x, mut y) = (x, y);
    let (w, h) = (size.width as i32, size.height as i32);
    if let Ok(Some(m)) = window.current_monitor() {
        let mp = m.position();
        let ms = m.size();
        let (mx, my) = (mp.x, mp.y);
        let (mw, mh) = (ms.width as i32, ms.height as i32);
        let edge = (EDGE_SNAP * scale) as i32;
        if x < mx + edge {
            x = mx;
        }
        if x + w > mx + mw - edge {
            x = mx + mw - w;
        }
        if y < my {
            y = my;
        }
        if y + h > my + mh {
            y = my + mh - h;
        }
    }
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    let mut cfg = load_config();
    cfg["x"] = json!(x);
    cfg["y"] = json!(y);
    // 多显示器恢复（P2）：同时记显示器设备名 + 屏内归一化坐标；下次启动按设备名找回该屏。
    if let Some((name, mx, my, mw, mh)) = monitor_for_point(window, x, y, w, h) {
        cfg["monitor"] = json!(name);
        cfg["fx"] = json!(round6((x - mx) as f64 / mw.max(1) as f64));
        cfg["fy"] = json!(round6((y - my) as f64 / mh.max(1) as f64));
    }
    save_config(&cfg);
    ipc::log(&format!("drag end x={x} y={y}"));
}

#[tauri::command]
fn pet_begin_drag(window: tauri::WebviewWindow) -> Value {
    let _ = window.start_dragging();
    let seq = DRAG_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let win = window.clone();
    // Windows 上 start_dragging 立即返回、不阻塞到松手：另起采样线程等左键松开且位置落定后再记终点，
    // 否则读到的是拖拽前旧坐标，多屏 fx/fy 会记成起点、重启还原不回拖到的位置。
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut last: Option<(i32, i32)> = None;
        loop {
            std::thread::sleep(Duration::from_millis(120));
            if DRAG_SEQ.load(Ordering::SeqCst) != seq {
                return;
            }
            let held = unsafe {
                (windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_LBUTTON as i32,
                ) as u16
                    & 0x8000)
                    != 0
            };
            if let Ok(p) = win.outer_position() {
                let cur = (p.x, p.y);
                if !held && last == Some(cur) {
                    commit_drag_landing(&win, cur.0, cur.1);
                    return;
                }
                last = Some(cur);
            }
            if std::time::Instant::now() >= deadline {
                if let Some(p) = last {
                    commit_drag_landing(&win, p.0, p.1);
                }
                return;
            }
        }
    });
    json!({ "ok": true, "pending": true })
}

fn forward_to_main(cmd: &str) -> String {
    match ipc::send_request(cmd) {
        Ok(()) => "forwarded".to_string(),
        Err(_) => match ipc::spawn_main() {
            Ok(()) => "spawned".to_string(),
            Err(e) => format!("spawn_failed:{e}"),
        },
    }
}

#[tauri::command]
fn pet_click() -> Value {
    let action = forward_to_main("toggle_main");
    ipc::log(&format!("click action={action}"));
    json!({ "ok": true, "action": action })
}

#[tauri::command]
fn pet_request(cmd: String) -> Value {
    let allowed = ["show_main", "toggle_main", "hide_main", "open_settings", "sync_state"];
    if !allowed.contains(&cmd.as_str()) {
        return json!({ "ok": false, "error": "unknown_cmd" });
    }
    let action = forward_to_main(&cmd);
    json!({ "ok": true, "action": action })
}

/// P3 对话（v0.11）：按住果果说话 —— 把「起录」请求连同轮次号转给宿主（宿主走 ASR 录音链路）。
/// 成功只代表请求已送达；真正的回答 / 失败由宿主 `talk.reply` / `talk.error` 事件回推。
#[tauri::command]
fn pet_talk_start(seq: u64) -> Value {
    match ipc::send_request_with("talk_start", &json!({ "seq": seq })) {
        Ok(()) => {
            ipc::log(&format!("talk start seq={seq}"));
            json!({ "ok": true })
        }
        Err(e) => {
            ipc::log(&format!("talk start seq={seq} failed={e}"));
            json!({ "ok": false, "error": e })
        }
    }
}

/// P3 对话（v0.11）：松手 —— 请宿主停录、识别（只取文本）并让本机模型作答。
#[tauri::command]
fn pet_talk_stop(seq: u64) -> Value {
    match ipc::send_request_with("talk_stop", &json!({ "seq": seq })) {
        Ok(()) => {
            ipc::log(&format!("talk stop seq={seq}"));
            json!({ "ok": true })
        }
        Err(e) => {
            ipc::log(&format!("talk stop seq={seq} failed={e}"));
            json!({ "ok": false, "error": e })
        }
    }
}

#[tauri::command]
fn pet_set_pass_through(window: tauri::WebviewWindow, state: bool) -> Value {
    set_pass_through_window(&window, state);
    let _ = set_config_bool("passThrough", state);
    ipc::log(&format!("passThrough={state}"));
    json!({ "ok": true, "passThrough": state })
}

/// 主程序 exe：安装版桌宠在 `<install>/tools/pet/`（主程序 `<install>/fluxhub.exe`），
/// 开发版在 `pet-shell/target/release`（主程序 `windows-shell/target/release/fluxhub.exe`）。
fn host_exe() -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(up) = dir.parent().and_then(|p| p.parent()) {
                cands.push(up.join("fluxhub.exe"));
            }
            cands.push(dir.join("fluxhub.exe"));
        }
    }
    cands.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../windows-shell/target/release/fluxhub.exe"),
    );
    cands.into_iter().find(|p| p.exists())
}

fn reg_run(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg.exe")
        .args(args)
        .creation_flags(0x0800_0000)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 开机自启：桌宠随软件生命周期，自启项指向主程序 `fluxhub.exe`（开机起 FluxHub，桌宠随之拉起）；
/// 旧版本曾直接写桌宠 exe 的 `FluxHubPet` 值，这里顺手清掉。
fn set_autostart(enabled: bool) -> bool {
    const RUN: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    let _ = reg_run(&["delete", RUN, "/v", "FluxHubPet", "/f"]);
    let ok = if enabled {
        match host_exe() {
            Some(exe) => reg_run(&[
                "add",
                RUN,
                "/v",
                "FluxHub",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{}\"", exe.display()),
                "/f",
            ]),
            None => false,
        }
    } else {
        reg_run(&["delete", RUN, "/v", "FluxHub", "/f"])
    };
    let _ = set_config_bool("autoStart", enabled);
    ipc::log(&format!("autostart host={enabled} ok={ok}"));
    ok
}

#[tauri::command]
fn pet_set_autostart(enabled: bool) -> Value {
    let ok = set_autostart(enabled);
    json!({ "ok": ok, "autoStart": enabled })
}

#[tauri::command]
fn pet_quit(app: tauri::AppHandle) -> Value {
    ipc::log("quit requested by page");
    app.exit(0);
    json!({ "ok": true })
}

/// 桌宠语音开关（右键菜单）：写 pet.json 的 `voice`，默认 true。
#[tauri::command]
fn pet_set_voice(enabled: bool) -> Value {
    let _ = set_config_bool("voice", enabled);
    ipc::log(&format!("voice={enabled}"));
    json!({ "ok": true, "voice": enabled })
}

/// 页面右键菜单「隐藏桌宠」（P2）：与托盘菜单同一实现，隐藏后经托盘 / 设置页唤回。
#[tauri::command]
fn pet_set_visible(app: tauri::AppHandle, visible: bool) -> Value {
    apply_visible(&app, visible, "menu");
    json!({ "ok": true, "visible": visible })
}

/// 桌宠离线神经 TTS（VITS fanchen-C 16kHz）：动态文案合成 wav 回 data URI；失败由前端回落系统语音。
#[tauri::command]
async fn pet_tts_synth(text: String, tone: String) -> Value {
    tauri::async_runtime::spawn_blocking(move || tts::synth(&text, &tone))
        .await
        .unwrap_or_else(|e| json!({ "ok": false, "code": format!("join: {e}") }))
}

/// 页面日志桥（只写短文本）：把前端语音开始/结束/失败落到 pet.log，便于真机核对。
#[tauri::command]
fn pet_log(msg: String) -> Value {
    let clean: String = msg.chars().filter(|c| !c.is_control()).take(160).collect();
    ipc::log(&format!("page {clean}"));
    json!({ "ok": true })
}

/// 桌宠壳窗口的扩展样式：`WS_EX_TOOLWINDOW`（不进任务栏、不进 Alt+Tab）+ 清掉 `WS_EX_APPWINDOW`
/// （主程序/tao 默认会给的「应用窗口」位）+ `WS_EX_NOACTIVATE`（被点也不抢焦点）。
/// 注意 tao 在显隐切换（`show` / `hide`）时会按自己的窗口标志整份重写 `GWL_EXSTYLE`，把这三项抹掉，
/// 所以每次 `show` 之后都要重贴一次（`setup_window` 与 `apply_visible` 两处）。
fn apply_exstyle(window: &tauri::WebviewWindow) {
    let Some(hwnd) = hwnd_raw(window) else {
        return;
    };
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_APPWINDOW,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        };
        let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = (cur | (WS_EX_NOACTIVATE as isize) | (WS_EX_TOOLWINDOW as isize))
            & !(WS_EX_APPWINDOW as isize);
        if next != cur {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            // 样式变更后要 FRAMECHANGED 才让任务栏重新判定归属（否则按钮可能残留到下次显隐）。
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

fn setup_window(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("pet") else {
        ipc::log("pet window missing");
        return;
    };
    let _ = window.set_size(tauri::LogicalSize::new(WIN_W, WIN_H));
    apply_exstyle(&window);
    let cfg = load_config();
    let scale = window.scale_factor().unwrap_or(1.0);
    let w = (WIN_W * scale) as i32;
    let h = (WIN_H * scale) as i32;
    let (mut x, mut y) = default_position(&window);
    // 多显示器恢复（P2）：有 monitor + 归一化坐标时按设备名找回；该屏已断开回主屏右下角默认位。
    let mut restored = false;
    if let (Some(name), Some(fx), Some(fy)) = (
        cfg["monitor"].as_str(),
        cfg["fx"].as_f64(),
        cfg["fy"].as_f64(),
    ) {
        if let Ok(list) = window.available_monitors() {
            if let Some(m) = list.iter().find(|m| m.name().map(|n| n.as_str()) == Some(name)) {
                let mp = m.position();
                let ms = m.size();
                let (rx, ry) = restore_on_monitor(
                    fx,
                    fy,
                    mp.x,
                    mp.y,
                    ms.width as i32,
                    ms.height as i32,
                    w,
                    h,
                );
                x = rx;
                y = ry;
                restored = true;
            }
        }
    }
    // 旧版位置（无 monitor 字段）沿用绝对坐标 + 虚拟屏相交校验；新格式找不到显示器时不拿旧 x,y 兜底。
    if !restored && cfg["monitor"].as_str().is_none() {
    if let (Some(sx), Some(sy)) = (cfg["x"].as_i64(), cfg["y"].as_i64()) {
        let (sx, sy) = (sx as i32, sy as i32);
        // 仅当保存的位置仍与虚拟屏幕相交才采用，避免换屏后窗口落在屏幕外。
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
                SM_YVIRTUALSCREEN,
            };
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if sx + w > vx && sx < vx + vw && sy + h > vy && sy < vy + vh {
                x = sx;
                y = sy;
            }
        }
    }
    }
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    let pass = cfg["passThrough"].as_bool().unwrap_or(false);
    PASS_THROUGH.store(pass, Ordering::SeqCst);
    if pass {
        let _ = window.set_ignore_cursor_events(true);
    }
    // P2：记住上次显隐——上次隐藏则启动只留托盘图标，不闪窗。
    let visible = cfg["visible"].as_bool().unwrap_or(true);
    VISIBLE.store(visible, Ordering::SeqCst);
    // P3：桌面漫步偏好（默认关）与初始方向（由右下角出发先向左走）。
    WALK.store(cfg["walk"].as_bool().unwrap_or(false), Ordering::SeqCst);
    WALK_DIR.store(-1, Ordering::SeqCst);
    // 全屏避让：启动瞬间已在前台全屏里就不闪窗（先判再 show）。
    let (avoid, st) = compute_auto_hide();
    AUTO_HIDDEN.store(avoid, Ordering::SeqCst);
    // 窗口实际状态与让位标记对齐：avoid 时不 show，后面退出全屏才能按并集正确回位。
    WINDOW_HIDDEN.store(avoid, Ordering::SeqCst);
    if visible && !avoid {
        let _ = window.show();
    }
    // 必须在 show 之后：tao 在 show 时重写扩展样式，先贴会被抹掉。
    apply_exstyle(&window);
    ipc::log(&format!(
        "window positioned x={x} y={y} scale={scale} pass={pass} visible={visible} autoHide={avoid} state={st} restored={restored}"
    ));
}

fn setup_tray(app: &tauri::AppHandle) {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;
    // P2 一键显隐：托盘菜单首项「显示桌宠」勾选态即用户偏好（隐藏后托盘仍在，可一键唤回）。
    let visible = user_visible();
    let Ok(show_item) = CheckMenuItem::with_id(app, "toggle_pet", "显示桌宠", true, visible, None::<&str>)
    else {
        ipc::log("tray show item failed");
        return;
    };
    let _ = TRAY_SHOW.set(show_item.clone());
    // P2 大小三档：三个勾选项（互斥），与页面右键菜单 / 设置页同一实现 apply_size。
    let cur_size = PetSize::parse(load_config()["size"].as_str().unwrap_or("large"));
    let mut size_items: Vec<(PetSize, CheckMenuItem<tauri::Wry>)> = Vec::new();
    for (id, label, sz) in [
        ("size_small", "大小：小", PetSize::Small),
        ("size_medium", "大小：中", PetSize::Medium),
        ("size_large", "大小：大", PetSize::Large),
    ] {
        if let Ok(it) = CheckMenuItem::with_id(app, id, label, true, sz == cur_size, None::<&str>) {
            size_items.push((sz, it));
        }
    }
    let _ = TRAY_SIZE.set(size_items);
    let Ok(unlock) = MenuItem::with_id(app, "unlock", "解除位置锁定", true, None::<&str>) else {
        ipc::log("tray menu item failed");
        return;
    };
    let auto = load_config()["autoStart"].as_bool().unwrap_or(false);
    let Ok(auto_item) = CheckMenuItem::with_id(app, "autostart", "开机自启", true, auto, None::<&str>)
    else {
        return;
    };
    // P3 桌面漫步：托盘勾选项（默认关），与右键菜单 / 设置页 / 快捷键同源。
    let walk = load_config()["walk"].as_bool().unwrap_or(false);
    let Ok(walk_item) = CheckMenuItem::with_id(app, "walk", "桌面漫步", true, walk, None::<&str>)
    else {
        return;
    };
    let _ = TRAY_WALK.set(walk_item.clone());
    let Ok(quit) = MenuItem::with_id(app, "quit", "退出桌宠", true, None::<&str>) else {
        return;
    };
    let mut tray_items: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = vec![&show_item];
    if let Some(items) = TRAY_SIZE.get() {
        for (_, it) in items {
            tray_items.push(it);
        }
    }
    tray_items.push(&unlock);
    tray_items.push(&walk_item);
    tray_items.push(&auto_item);
    tray_items.push(&quit);
    let Ok(menu) = Menu::with_items(app, &tray_items) else {
        return;
    };
    let Some(icon) = app.default_window_icon().cloned() else {
        ipc::log("tray icon missing");
        return;
    };
    let built = TrayIconBuilder::with_id("fluxhub-pet-tray")
        .icon(icon)
        .tooltip("FluxHub 桌宠")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "toggle_pet" => {
                let next = !user_visible();
                apply_visible(app, next, "tray");
            }
            "size_small" => {
                apply_size(app, "small", "tray");
            }
            "size_medium" => {
                apply_size(app, "medium", "tray");
            }
            "size_large" => {
                apply_size(app, "large", "tray");
            }
            "unlock" => {
                if let Some(win) = app.get_webview_window("pet") {
                    set_pass_through_window(&win, false);
                    let _ = set_config_bool("passThrough", false);
                    let _ = app.emit(
                        "pet://event",
                        json!({ "name": "sys.passThrough", "data": { "state": false } }),
                    );
                    ipc::log("tray unlock passThrough=false");
                }
            }
            "autostart" => {
                let cur = load_config()["autoStart"].as_bool().unwrap_or(false);
                let _ = set_autostart(!cur);
            }
            "walk" => {
                let next = !load_config()["walk"].as_bool().unwrap_or(false);
                apply_walk(app, next, "tray");
            }
            "quit" => {
                ipc::log("quit from tray");
                app.exit(0);
            }
            _ => {}
        })
        // 托盘左键双击 = 一键切换显隐（左键单击仍不出菜单，右键才出）。
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::DoubleClick { .. } = event {
                apply_visible(tray.app_handle(), !user_visible(), "tray-dblclick");
            }
        })
        .build(app);
    if let Err(e) = built {
        ipc::log(&format!("tray build failed: {e}"));
    }
}

fn main() {
    unsafe {
        let _ = windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    let mname = wide("Local\\FluxHubPet");
    let mtx = unsafe {
        windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, mname.as_ptr())
    };
    let dup = unsafe { windows_sys::Win32::Foundation::GetLastError() == 183 };
    if !mtx.is_null() && dup {
        ipc::log("second instance ignored");
        return;
    }
    ipc::log("start");
    tauri::Builder::default()
        .setup(|app| {
            setup_window(app.handle());
            setup_tray(app.handle());
            ipc::spawn_listener(app.handle().clone());
            ipc::spawn_host_watchdog(app.handle().clone());
            spawn_fullscreen_watch(app.handle().clone());
            spawn_hotkey_toggle(app.handle().clone());
            spawn_walk(app.handle().clone());
            ipc::log("ready");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            pet_init,
            pet_set_hit,
            pet_begin_drag,
            pet_click,
            pet_request,
            pet_talk_start,
            pet_talk_stop,
            pet_set_pass_through,
            pet_set_autostart,
            pet_quit,
            pet_set_voice,
            pet_set_voice_tone,
            pet_set_visible,
            pet_set_size,
            pet_set_bubble,
            pet_set_skin,
            pet_set_accessory,
            pet_set_walk,
            pet_tts_synth,
            pet_log
        ])
        .build(tauri::generate_context!())
        .expect("FluxHubPet runtime failed")
        .run(|_app, _event| {});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_enables_pet_voice() {
        let cfg = default_config();
        assert_eq!(cfg["voice"].as_bool(), Some(true), "桌宠语音默认开");
        assert_eq!(cfg["autoStart"].as_bool(), Some(false), "自启默认关");
        assert_eq!(cfg["passThrough"].as_bool(), Some(false));
        assert_eq!(cfg["enabled"].as_bool(), Some(true));
        assert_eq!(cfg["visible"].as_bool(), Some(true), "桌宠显隐默认显示");
        assert_eq!(cfg["size"].as_str(), Some("large"), "大小默认 large（160 逻辑宽，保持既有观感）");
        assert_eq!(cfg["bubble"].as_bool(), Some(true), "气泡默认开");
        assert_eq!(cfg["skin"].as_str(), Some("classic"), "皮肤默认经典");
        assert_eq!(cfg["walk"].as_bool(), Some(false), "桌面漫步默认关");
        assert_eq!(cfg["accessory"].as_str(), Some("none"), "配饰默认无");
        assert_eq!(cfg["voiceTone"].as_str(), Some("soft"), "音色默认柔和");
    }

    #[test]
    fn voice_tones_contract() {
        assert_eq!(PetVoiceTone::parse("soft").as_str(), "soft");
        assert_eq!(PetVoiceTone::parse("child").as_str(), "child");
        assert_eq!(PetVoiceTone::parse("broadcast").as_str(), "broadcast");
        assert_eq!(PetVoiceTone::parse("bogus").as_str(), "soft", "未知音色回落柔和");
    }

    #[test]
    fn skins_and_walk_step_contract() {
        assert_eq!(PetSkin::parse("classic").as_str(), "classic");
        assert_eq!(PetSkin::parse("peach").as_str(), "peach");
        assert_eq!(PetSkin::parse("grape").as_str(), "grape");
        assert_eq!(PetSkin::parse("ocean").as_str(), "ocean");
        assert_eq!(PetSkin::parse("bogus").as_str(), "classic", "未知皮肤回落经典");
        // 工作区 [0, 1920]，窗宽 300：右边界可停到 1620。
        assert_eq!(walk_step(1700, 1, 2, 300, 0, 1920), (1620, -1), "右侧越界夹回并折返向左");
        assert_eq!(walk_step(0, -1, 2, 300, 0, 1920), (0, 1), "贴左沿折返向右");
        assert_eq!(walk_step(800, -1, 2, 300, 0, 1920), (798, -1), "中间向左走 2px 方向不变");
        assert_eq!(walk_step(800, 1, 2, 300, 0, 1920), (802, 1), "中间向右走 2px 方向不变");
        assert_eq!(walk_step(50, -1, 2, 300, 60, 80), (60, -1), "工作区比窗还窄时贴左沿不动");
    }

    #[test]
    fn accessories_contract() {
        assert_eq!(PetAccessory::parse("none").as_str(), "none");
        assert_eq!(PetAccessory::parse("bow").as_str(), "bow");
        assert_eq!(PetAccessory::parse("crown").as_str(), "crown");
        assert_eq!(PetAccessory::parse("scarf").as_str(), "scarf");
        assert_eq!(PetAccessory::parse("cape").as_str(), "cape");
        assert_eq!(PetAccessory::parse("bogus").as_str(), "none", "未知配饰回落无");
    }

    #[test]
    fn pet_sizes_and_monitor_restore_contract() {
        assert_eq!(PetSize::parse("small").width(), 96.0);
        assert_eq!(PetSize::parse("medium").width(), 128.0);
        assert_eq!(PetSize::parse("mid").width(), 128.0);
        assert_eq!(PetSize::parse("bogus").width(), 160.0);
        assert_eq!(PetSize::parse("small").as_str(), "small");
        assert_eq!(PetSize::parse("bogus").as_str(), "large");
        let a = restore_on_monitor(0.5, 0.25, 1920, 0, 1920, 1080, 300, 340);
        assert_eq!(a, (1920 + 960, 270), "按归一化坐标落回右屏");
        let b = restore_on_monitor(1.0, 1.0, 0, 0, 1920, 1080, 300, 340);
        assert_eq!(b, (1920 - 300, 1080 - 340), "右下角夹到屏内不越界");
        let c = restore_on_monitor(-2.0, 9.0, -2560, 0, 2560, 1440, 300, 340);
        assert_eq!(c, (-2560, 1440 - 340), "左侧副屏 + 越界夹紧");
    }

    #[test]
    fn fullscreen_avoid_only_for_busy_d3d_presentation() {
        assert!(should_avoid(QUNS_BUSY), "全屏应用 → 让位");
        assert!(should_avoid(QUNS_RUNNING_D3D_FULL_SCREEN), "独占全屏 → 让位");
        assert!(should_avoid(QUNS_PRESENTATION_MODE), "演示模式 → 让位");
        for s in [0, 1, 5, 6, 7] {
            assert!(!should_avoid(s), "常规状态 {s} 不让位");
        }
    }

    #[test]
    fn playback_hide_merges_with_fullscreen_avoidance() {
        assert!(!should_hide_window(false, false), "两种让位都没有 → 显示");
        assert!(should_hide_window(true, false), "前台全屏 → 隐藏");
        assert!(should_hide_window(false, true), "内置播放页在放视频 → 隐藏");
        assert!(should_hide_window(true, true), "同时成立 → 隐藏");
    }
}








