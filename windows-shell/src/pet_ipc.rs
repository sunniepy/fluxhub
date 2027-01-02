//! 桌宠（`fluxhub-pet.exe`）的宿主侧 IPC。
//!
//! 设计稿 `design/windows/desktop-pet.md` §3：命名管道 JSON Lines，
//! 桌宠 → 宿主 `\\.\pipe\fluxhub-main-<suffix>`（`{"v":1,"cmd":"show_main"}`）收请求；
//! 宿主 → 桌宠 `\\.\pipe\fluxhub-pet-<suffix>`（`{"v":1,"name":"…","data":{…}}`）推事件。
//! 这里只做三件事：拉起桌宠、收请求（显隐/设置）、非阻塞推事件；桌宠不在线时全部静默丢弃。

use crate::pet_pipe::{
    main_pipe_name, pet_pipe_name, spawn_pipe_server, write_pipe_bytes,
};
use serde_json::{json, Value};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- 宿主 → 桌宠（事件）

static TX: OnceLock<Mutex<Option<Sender<String>>>> = OnceLock::new();

/// 非阻塞通知：只入内存队列，由后台线程连接桌宠管道写出；桌宠未运行直接丢弃。
pub fn notify(name: &str, data: Value) {
    let mut data = data;
    // 单条 ≤ 4KB：超长时只截短文本字段，不传文件路径/识别原文。
    if let Some(obj) = data.as_object_mut() {
        if let Some(Value::String(t)) = obj.get_mut("text") {
            if t.chars().count() > 200 {
                *t = t.chars().take(200).collect::<String>() + "…";
            }
        }
    }
    let line = json!({ "v": 1, "name": name, "data": data }).to_string();
    let guard = TX.get_or_init(|| Mutex::new(spawn_writer()));
    if let Ok(g) = guard.lock() {
        if let Some(tx) = g.as_ref() {
            let _ = tx.send(line);
        }
    }
}

fn spawn_writer() -> Option<Sender<String>> {
    let (tx, rx) = mpsc::channel::<String>();
    let spawned = std::thread::Builder::new()
        .name("fluxhub-pet-notify".into())
        .spawn(move || {
            let mut last_miss = Instant::now() - Duration::from_secs(60);
            for line in rx {
                let mut buf = line.into_bytes();
                buf.push(b'\n');
                if write_pipe_bytes(&pet_pipe_name(), &buf).is_err() {
                    // 节流告警：桌宠不在线是常态，最多每 60s 记一次。
                    if last_miss.elapsed() >= Duration::from_secs(60) {
                        last_miss = Instant::now();
                        fluxhub::elog!("[pet] notify skipped (pet offline)");
                    }
                }
            }
        })
        .is_ok();
    if spawned {
        Some(tx)
    } else {
        None
    }
}

// ---------------------------------------------------------------- 桌宠 → 宿主（请求）

fn show_main(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn hide_main(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
}

fn toggle_main(app: &tauri::AppHandle) {
    use tauri::Manager;
    let Some(w) = app.get_webview_window("main") else {
        return;
    };
    // 设计稿 §5：主窗口隐藏则唤起并前置，可见（且未最小化）则隐藏；不要求当前持有焦点。
    let visible = w.is_visible().unwrap_or(false);
    let minimized = w.is_minimized().unwrap_or(false);
    if visible && !minimized {
        let _ = w.hide();
    } else {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn dispatch(app: &tauri::AppHandle, line: &str) {
    use tauri::Manager;
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        fluxhub::elog!("[pet] ipc bad json dropped");
        return;
    };
    let cmd = v["cmd"].as_str().unwrap_or("");
    fluxhub::elog!("[pet] ipc cmd={cmd}");
    match cmd {
        "show_main" => show_main(app),
        "hide_main" => hide_main(app),
        "toggle_main" => toggle_main(app),
        "open_settings" => {
            show_main(app);
            crate::engine::emit(app, "pet:cmd", json!({ "cmd": "open_settings", "view": "settings" }));
        }
        // 桌宠启动后主动拉一次主窗口前台态（P2 前台抑制）：只靠 Focused 事件会漏掉「桌宠起晚」的初始态。
        "sync_state" => {
            let focused = app
                .get_webview_window("main")
                .map(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false))
                .unwrap_or(false);
            let _ = send_now("app.visibility", json!({ "visible": focused }));
            // 同时补发一次当前任务态：隐藏/唤回期间 task.progress 边沿事件被丢弃，靠这次同步对齐 busy。
            let (n, pct) = task_snapshot();
            notify(
                "task.progress",
                json!({ "running": n > 0, "percent": pct, "count": n }),
            );
            // 播放让位只在边沿发；桌宠重启时可能正处在播放中，这里补发一次当前状态。
            let _ = send_now("sys.playback", json!({ "hidden": playback_active() }));
        }
        // P3 对话（v0.11）：按住果果说话 —— 起录 / 结束走宿主 ASR 链路，结果由 `talk.reply`
        // 或 `talk.error` 回推（带 seq，旧轮回包在桌宠页被丢弃）。
        "talk_start" => crate::pet_talk::on_start(app, &v),
        "talk_stop" => crate::pet_talk::on_stop(app, &v),
        _ => {}
    }
}

// ---------------------------------------------------------------- 播放让位（R46）

/// 内置播放页是否正在放视频（直播 / 本地文件 / 点播）。只做边沿去重与桌宠重启补发，不落盘。
static PLAYBACK_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 宿主 → 桌宠：让开播放画面（`hidden=true`）/ 回位（`false`）。
///
/// 走非阻塞 `notify`：停播是从 UI 线程的命令路径触发的，这里绝不能等一次管道连接；
/// 状态没变就不发——视频轨格式反复变化不该反复推同一条事件。
pub fn playback_hide(hidden: bool) {
    if PLAYBACK_ACTIVE.swap(hidden, Ordering::SeqCst) == hidden {
        return;
    }
    notify("sys.playback", json!({ "hidden": hidden }));
    if hidden {
        // 用户开始看视频：唤醒常听立刻让麦，播放期间不录音、不插嘴。
        crate::pet_wake::stand_down();
    }
    fluxhub::elog!("[pet] playback hide={hidden}");
}

/// 当前是否处于播放让位：桌宠唤醒常听据此停麦（用户正看电视时不插嘴）。
pub fn playback_active() -> bool {
    PLAYBACK_ACTIVE.load(Ordering::SeqCst)
}

/// 在后台线程建宿主管道服务端；只在 `setup` 里调一次。
pub fn spawn_listener(app: tauri::AppHandle) {
    spawn_pipe_server(
        "fluxhub-main-ipc",
        &main_pipe_name(),
        move |line| dispatch(&app, line),
        None,
    );
}

// ---------------------------------------------------------------- 拉起桌宠

fn exe_candidates() -> Vec<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("FLUXHUB_PET_EXE") {
        if !p.is_empty() {
            cands.push(PathBuf::from(p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // 安装版：资源在 <install>/tools/pet/；开发版：与主 exe 同目录或
            // windows-shell/target/release/../../../pet-shell/target/release/。
            cands.push(dir.join("tools").join("pet").join("fluxhub-pet.exe"));
            cands.push(dir.join("fluxhub-pet.exe"));
            cands.push(
                dir.join("..")
                    .join("..")
                    .join("..")
                    .join("pet-shell")
                    .join("target")
                    .join("release")
                    .join("fluxhub-pet.exe"),
            );
            cands.push(dir.join("..").join("pet-shell").join("target").join("release").join("fluxhub-pet.exe"));
        }
    }
    cands
}

// ---------------------------------------------------------------- 生命周期（随宿主退出而关闭）

/// 宿主 Job：`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`。宿主进程不论正常退出、被 taskkill 还是崩溃，
/// 内核关闭最后一个 Job 句柄时把桌宠、随宿主拉起的本地翻译服务一并终止——不依赖退出回调能否跑到。
static PET_JOB: AtomicIsize = AtomicIsize::new(0);

fn ensure_job() -> isize {
    let cur = PET_JOB.load(Ordering::SeqCst);
    if cur != 0 {
        return cur;
    }
    unsafe {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            windows_sys::Win32::Foundation::CloseHandle(job);
            return 0;
        }
        PET_JOB.store(job as isize, Ordering::SeqCst);
        job as isize
    }
}

/// 把刚拉起的子进程放进宿主 Job：宿主一死（含强杀/崩溃）随之被内核终止。
/// `tag` 只用于日志前缀（`pet` / `local-translate`，各模块共用同一个 Job）。
pub(crate) fn assign_to_job(child: &std::process::Child, pid: u32, tag: &str) {
    assign_to_job_inner(child, pid, tag, true);
}

/// 安静版：高频子进程（如每一轮唤醒都起的录音 ffmpeg）成功时不记日志，失败仍告警。
pub(crate) fn assign_to_job_quiet(child: &std::process::Child, pid: u32, tag: &str) {
    assign_to_job_inner(child, pid, tag, false);
}

fn assign_to_job_inner(child: &std::process::Child, pid: u32, tag: &str, verbose: bool) {
    use std::os::windows::io::AsRawHandle;
    let job = ensure_job();
    if job == 0 {
        fluxhub::elog!(
            "[{tag}] job create failed err={}",
            std::io::Error::last_os_error()
        );
        return;
    }
    let ok = unsafe {
        windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(
            job as *mut c_void,
            child.as_raw_handle() as *mut c_void,
        )
    };
    if ok == 0 {
        fluxhub::elog!(
            "[{tag}] job assign failed pid={pid} err={}",
            std::io::Error::last_os_error()
        );
    } else if verbose {
        fluxhub::elog!("[{tag}] job assigned pid={pid} kill-on-host-exit");
    }
}

/// 宿主退出回调里同步调用：直接写一行 `pet.quit` 让桌宠自己优雅退出并落日志；
/// 没写过也没关系——进程结束后的 Job 关闭会强杀兜底（桌宠看门狗为第三层）。
pub fn shutdown() {
    let line = "{\"v\":1,\"name\":\"pet.quit\"}\n";
    if write_pipe_bytes(&pet_pipe_name(), line.as_bytes()).is_ok() {
        fluxhub::elog!("[pet] quit notified (host exit)");
    }
}

/// `setup` 后调用：桌宠 exe 存在就拉起（生命周期随宿主：入 Job + 退出发 quit + 看门狗兜底）。
pub fn spawn_pet() {
    if let Ok(v) = std::env::var("FLUXHUB_PET") {
        if v == "0" {
            fluxhub::elog!("[pet] spawn skipped (FLUXHUB_PET=0)");
            return;
        }
    }
    let cands = exe_candidates();
    let mut seen: Vec<PathBuf> = Vec::new();
    for c in cands {
        if seen.iter().any(|s| s == &c) {
            continue;
        }
        seen.push(c.clone());
        if !c.exists() {
            continue;
        }
        // 桌宠自身是 windows 子系统（release）；这里再加 CREATE_NO_WINDOW，
        // 开发版（debug 仍为控制台子系统）被拉起时也不会闪出黑窗。
        let mut cmd = std::process::Command::new(&c);
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        match cmd.spawn() {
            Ok(child) => {
                fluxhub::elog!("[pet] spawned pid={} path={}", child.id(), c.display());
                assign_to_job(&child, child.id(), "pet");
            }
            Err(e) => {
                fluxhub::elog!("[pet] spawn failed path={} err={e}", c.display());
            }
        }
        return;
    }
    fluxhub::elog!("[pet] exe not installed, skip spawn");
}

// ---------------------------------------------------------------- 退出告别（v0.7 启动/退出声音回应）

/// 宿主退出前留给桌宠告别语音的窗口（毫秒）：覆盖短句起播延迟 + 约 1.9s 语音（真机实测 6 字短句约 1.8s）。
pub const FAREWELL_MS: u64 = 3000;

fn sound_from_text(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("voice").and_then(Value::as_bool))
        .unwrap_or(true)
}

/// 主窗关闭 → 宿主真正退出之前调用：先同步写 `app.exit` 让桌宠念一句告别，再等语音播完。
/// 返回实际等待毫秒：桌宠离线 / 用户隐藏 / 已静音时不等，退出不受拖累。
pub fn farewell() -> u64 {
    let text = std::fs::read_to_string(pet_config_path()).unwrap_or_default();
    if !visible_from_text(&text) || !sound_from_text(&text) {
        return 0;
    }
    if !send_now("app.exit", json!({ "graceMs": FAREWELL_MS })) {
        return 0;
    }
    std::thread::sleep(Duration::from_millis(FAREWELL_MS));
    FAREWELL_MS
}

// ---------------------------------------------------------------- 任务进度巡检（P2 busy 态）

/// 三引擎在跑任务数与平均进度：`*_list` 只读内存任务表，轮询成本可忽略。
pub fn task_snapshot() -> (u32, u32) {
    let mut running = 0u32;
    let mut sum = 0.0f64;
    for r in [
        crate::download::list(&json!({})),
        crate::fluxdown::list(&json!({})),
        crate::gallery_dl::list(&json!({})),
    ] {
        let Ok(v) = r else { continue };
        let Some(tasks) = v.get("tasks").and_then(Value::as_array) else { continue };
        for t in tasks {
            if t.get("state").and_then(Value::as_str) != Some("running") {
                continue;
            }
            running += 1;
            sum += t
                .get("percent")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 100.0);
        }
    }
    let pct = if running > 0 { (sum / running as f64).round() as u32 } else { 0 };
    (running, pct)
}

/// 任务进度巡检（约 900ms）：有任务在跑 / 进度变化 / 全部结束时通知桌宠 `task.progress`。
pub fn spawn_task_watch() {
    let _ = std::thread::Builder::new()
        .name("fluxhub-pet-tasks".into())
        .spawn(move || {
            let mut last_running = false;
            let mut last_pct = u32::MAX;
            loop {
                std::thread::sleep(Duration::from_millis(900));
                let (n, pct) = task_snapshot();
                let running = n > 0;
                if running != last_running || (running && pct != last_pct) {
                    notify(
                        "task.progress",
                        json!({ "running": running, "percent": pct, "count": n }),
                    );
                    last_running = running;
                    last_pct = pct;
                }
            }
        });
}

// ---------------------------------------------------------------- 显隐（P2）

/// 桌宠配置文件（与 `pet-shell/src/ipc.rs::dirs_data` 同落点）：`%LOCALAPPDATA%/fluxhub/pet.json`。
fn pet_config_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("fluxhub").join("pet.json")
}

/// 从 pet.json 文本解显隐：缺字段 / 坏 JSON 一律按显示（与桌宠 `default_config` 的 `visible: true` 一致）。
fn visible_from_text(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("visible").and_then(Value::as_bool))
        .unwrap_or(true)
}

/// 把显隐并入现有 pet.json（保留位置/语音/自启等其他字段；坏文件按空对象重起）。
fn merge_visible_text(text: &str, visible: bool) -> String {
    let mut cfg = serde_json::from_str::<Value>(text)
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    if let Some(obj) = cfg.as_object_mut() {
        obj.insert("visible".into(), json!(visible));
    }
    cfg.to_string()
}

/// 上次显隐（设置页开关的只读真值）。
pub fn read_visible() -> bool {
    std::fs::read_to_string(pet_config_path())
        .map(|t| visible_from_text(&t))
        .unwrap_or(true)
}

fn write_visible(visible: bool) {
    let text = std::fs::read_to_string(pet_config_path()).unwrap_or_default();
    let next = merge_visible_text(&text, visible);
    let path = pet_config_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, next);
}

fn pet_installed() -> bool {
    exe_candidates().iter().any(|c| c.exists())
}

/// 同步写一条事件到桌宠管道（不排队）：成功返回 true；桌宠未运行返回 false。
/// 只给显隐这类需要立刻知道「要不要拉起桌宠」的命令用，普通事件仍走非阻塞 `notify`。
pub fn send_now(name: &str, data: Value) -> bool {
    let line = json!({ "v": 1, "name": name, "data": data }).to_string();
    let mut buf = line.into_bytes();
    buf.push(b'\n');
    write_pipe_bytes(&pet_pipe_name(), &buf).is_ok()
}

/// 设置页只读视图：`visible` 取 pet.json（上次状态），`installed` 表示桌宠 exe 是否存在。
pub fn visibility() -> Value {
    json!({ "visible": read_visible(), "installed": pet_installed() })
}

/// pet.json 原始对象（缺文件 / 坏 JSON 按空对象，与桌宠 `load_config` 的容错一致）。
fn pet_config_value() -> Value {
    serde_json::from_str::<Value>(&std::fs::read_to_string(pet_config_path()).unwrap_or_default())
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}))
}

fn cfg_bool(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn normalize_size(raw: &str) -> &'static str {
    match raw {
        "small" => "small",
        "medium" | "mid" => "medium",
        _ => "large",
    }
}

/// 皮肤白名单（P3，与桌宠 `PetSkin::parse` 同步）：未知值回落 classic。
fn normalize_skin(raw: &str) -> &'static str {
    match raw {
        "peach" => "peach",
        "grape" => "grape",
        "ocean" => "ocean",
        _ => "classic",
    }
}

/// 配饰白名单（P3 第二批，与桌宠 `PetAccessory::parse` 同步）：未知值回落 none。
fn normalize_accessory(raw: &str) -> &'static str {
    match raw {
        "bow" => "bow",
        "crown" => "crown",
        "scarf" => "scarf",
        "cape" => "cape",
        _ => "none",
    }
}

/// 音色白名单（v0.10 / R68，与桌宠 `PetVoiceTone::parse` 同步）：soft 柔声（默认）/ child 儿童 / broadcast 播音；未知值回落柔和。
fn normalize_voice_tone(raw: &str) -> &'static str {
    match raw {
        "child" => "child",
        "broadcast" => "broadcast",
        _ => "soft",
    }
}

/// 设置页「桌宠」完整只读视图（P2 余项）：显隐 + 大小 + 气泡 + 穿透 + 语音 + 位置记忆；P3 加皮肤 + 漫步 + 配饰。
pub fn settings() -> Value {
    let cfg = pet_config_value();
    json!({
        "installed": pet_installed(),
        "visible": cfg_bool(&cfg, "visible", true),
        "size": normalize_size(cfg.get("size").and_then(Value::as_str).unwrap_or("large")),
        "bubble": cfg_bool(&cfg, "bubble", true),
        "passThrough": cfg_bool(&cfg, "passThrough", false),
        "voice": cfg_bool(&cfg, "voice", true),
        "voiceTone": normalize_voice_tone(cfg.get("voiceTone").and_then(Value::as_str).unwrap_or("soft")),
        "skin": normalize_skin(cfg.get("skin").and_then(Value::as_str).unwrap_or("classic")),
        "accessory": normalize_accessory(cfg.get("accessory").and_then(Value::as_str).unwrap_or("none")),
        "walk": cfg_bool(&cfg, "walk", false),
        "monitor": cfg.get("monitor").and_then(Value::as_str).unwrap_or(""),
    })
}

/// 设置页写入（P2 余项）：只写传入的键；visible 走既有 `set_visibility`（含离线拉起），
/// 其余经 `pet.config` 热同步给在线桌宠（离线时只落盘，下次启动生效）。
pub fn set_settings(args: &Value) -> Value {
    let mut cfg = pet_config_value();
    let mut pushed = serde_json::Map::new();
    for key in ["size", "bubble", "passThrough", "voice", "voiceTone", "skin", "accessory", "walk"] {
        let Some(v) = args.get(key) else { continue };
        let val = match key {
            "size" => json!(normalize_size(v.as_str().unwrap_or("large"))),
            "skin" => json!(normalize_skin(v.as_str().unwrap_or("classic"))),
            "accessory" => json!(normalize_accessory(v.as_str().unwrap_or("none"))),
            "voiceTone" => json!(normalize_voice_tone(v.as_str().unwrap_or("soft"))),
            "walk" => json!(v.as_bool().unwrap_or(false)),
            _ => json!(v.as_bool().unwrap_or(true)),
        };
        cfg[key] = val.clone();
        pushed.insert(key.to_string(), val);
    }
    if let Some(vis) = args.get("visible").and_then(Value::as_bool) {
        if let Some(o) = cfg.as_object_mut() {
            o.insert("visible".into(), json!(vis));
        }
    }
    if let Some(dir) = pet_config_path().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(pet_config_path(), cfg.to_string());
    if !pushed.is_empty() {
        let delivered = send_now("pet.config", Value::Object(pushed));
        fluxhub::elog!("[pet] config pushed delivered={delivered}");
    }
    if let Some(vis) = args.get("visible").and_then(Value::as_bool) {
        let _ = set_visibility(&json!({ "visible": vis }));
    }
    // 设置页「试听当前音色」：把刚写入的音色连同 pet.preview 推给在线桌宠念一句样例。
    let mut previewed = false;
    if args.get("preview").and_then(Value::as_bool).unwrap_or(false) {
        let tone = normalize_voice_tone(cfg.get("voiceTone").and_then(Value::as_str).unwrap_or("soft"));
        previewed = send_now("pet.preview", json!({ "tone": tone }));
        fluxhub::elog!("[pet] preview tone={tone} delivered={previewed}");
    }
    let mut out = settings();
    if previewed {
        out["previewed"] = json!(true);
    }
    out
}

/// 设置页「归位到主屏右下角」（P2 位置）：通知在线桌宠清多屏记忆回默认位；离线时返回 ok=false。
pub fn reset_position() -> Value {
    let delivered = send_now("pet.reset_position", json!({}));
    fluxhub::elog!("[pet] reset_position delivered={delivered}");
    json!({ "ok": delivered })
}

/// 设置页开关（P2）：先写 pet.json 记住状态 → 同步通知桌宠切窗；桌宠没运行且要显示时拉起它。
pub fn set_visibility(args: &Value) -> Value {
    let visible = args.get("visible").and_then(Value::as_bool).unwrap_or(true);
    write_visible(visible);
    let delivered = send_now("pet.visibility", json!({ "visible": visible }));
    if visible && !delivered {
        spawn_pet();
    }
    fluxhub::elog!("[pet] visibility={visible} delivered={delivered}");
    json!({ "visible": visible, "installed": pet_installed() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_state_roundtrips_and_preserves_other_fields() {
        assert!(visible_from_text(""), "缺文件按显示");
        assert!(visible_from_text("not json"));
        assert!(visible_from_text("{\"voice\":false}"));
        assert!(!visible_from_text("{\"visible\":false}"));
        let merged = merge_visible_text("{\"x\":12,\"voice\":false}", false);
        let v: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(v["visible"], json!(false));
        assert_eq!(v["voice"], json!(false));
        assert_eq!(v["x"], json!(12));
        let merged2 = merge_visible_text("not json", true);
        assert_eq!(serde_json::from_str::<Value>(&merged2).unwrap()["visible"], json!(true));
    }

    #[test]
    fn pet_settings_sanitize_values_and_sound_defaults() {
        assert_eq!(normalize_size("small"), "small");
        assert_eq!(normalize_size("mid"), "medium");
        assert_eq!(normalize_size("huge"), "large");
        assert_eq!(normalize_skin("classic"), "classic");
        assert_eq!(normalize_skin("peach"), "peach");
        assert_eq!(normalize_skin("ocean"), "ocean");
        assert_eq!(normalize_skin("neon"), "classic", "未知皮肤回落经典");
        assert_eq!(normalize_accessory("none"), "none");
        assert_eq!(normalize_accessory("bow"), "bow");
        assert_eq!(normalize_accessory("crown"), "crown");
        assert_eq!(normalize_accessory("scarf"), "scarf");
        assert_eq!(normalize_accessory("cape"), "cape");
        assert_eq!(normalize_accessory("hat"), "none", "未知配饰回落无");
        assert_eq!(normalize_voice_tone("soft"), "soft");
        assert_eq!(normalize_voice_tone("child"), "child");
        assert_eq!(normalize_voice_tone("broadcast"), "broadcast");
        assert_eq!(normalize_voice_tone("robot"), "soft", "未知音色回落柔和");
        assert!(sound_from_text(""), "缺 voice 字段按发声");
        assert!(sound_from_text("{\"voice\":true}"));
        assert!(!sound_from_text("{\"voice\":false}"), "静音时不等待告别");
        let (n, pct) = task_snapshot();
        assert!(pct <= 100 && n < 10_000, "任务快照取值有界");
    }

    #[test]
    fn suffix_matches_pet_side_contract() {
        use crate::pet_pipe::suffix;
        let s = suffix();
        assert_eq!(s.len(), 16);
        assert!(s.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(s, suffix());
        assert!(main_pipe_name().starts_with("\\\\.\\pipe\\fluxhub-main-"));
        assert!(pet_pipe_name().starts_with("\\\\.\\pipe\\fluxhub-pet-"));
    }
}
