//! 桌宠本地 IPC：命名管道 JSON Lines。
//! 收：\\.\pipe\fluxhub-pet-<suffix>；发：\\.\pipe\fluxhub-main-<suffix>。

use crate::pet_pipe::{
    main_pipe_name, pet_pipe_name, spawn_pipe_server, wide, write_pipe_bytes,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::Emitter;
use windows_sys::Win32::Foundation::CloseHandle;

pub const PET_EVENT: &str = "pet://event";

pub fn dirs_data() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("fluxhub")
}

/// 日志上限（与主壳 boot.log 的轮转思路对齐）：超过后轮转为 pet.log.1，只留一份旧日志。
const LOG_MAX_BYTES: u64 = 512 * 1024;

fn rotate_log_if_needed(path: &std::path::Path, max_bytes: u64) {
    let too_big = std::fs::metadata(path).map(|m| m.len() > max_bytes).unwrap_or(false);
    if !too_big {
        return;
    }
    let old = path.with_extension("log.1");
    let _ = std::fs::remove_file(&old);
    let _ = std::fs::rename(path, &old);
}

pub fn log(msg: &str) {
    let dir = dirs_data();
    let _ = std::fs::create_dir_all(&dir);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join("pet.log");
    rotate_log_if_needed(&path, LOG_MAX_BYTES);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(f, "[pet] t={ts} {msg}");
    }
}

fn dispatch(app: &tauri::AppHandle, line: &str) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        log("ipc bad json dropped");
        return;
    };
    let name = v["name"].as_str().unwrap_or("").to_string();
    if name.is_empty() {
        return;
    }
    let data = v.get("data").cloned().unwrap_or(Value::Null);
    // 宿主退出前的告别窗口（v0.7）：先让页面用本机语音念一句告别（隐藏/全屏避让中不发声）。
    if name == "app.exit" {
        if crate::is_visible() {
            log("event name=app.exit (farewell)");
            let _ = app.emit(PET_EVENT, json!({ "name": "app.exit", "data": data }));
        } else {
            log("farewell skipped (hidden)");
        }
        return;
    }
    // 宿主设置页改桌宠项（P2）：size / bubble / passThrough / voice 热更新，不依赖页面显隐。
    if name == "pet.config" {
        log("host config sync");
        crate::apply_host_config(app, &data);
        return;
    }
    // 设置页「归位」（P2）：回主显示器右下角并清多屏记忆。
    if name == "pet.reset_position" {
        crate::reset_position(app);
        return;
    }
    // 宿主退出（RunEvent::Exit 同步发来）：桌宠随软件关闭而关闭；隐藏状态下也照退。
    if name == "pet.quit" {
        log("quit from host");
        app.exit(0);
        return;
    }
    // P2：主程序设置页的显隐切换走管道；由壳直接切窗+记状态，不依赖页面（隐藏时页面可能被节流）。
    if name == "pet.visibility" {
        let visible = data["visible"].as_bool().unwrap_or(true);
        log(&format!("host set visible={visible}"));
        crate::apply_visible(app, visible, "host");
        return;
    }
    // R46：内置播放页在放视频（直播 / 本地文件 / 点播）时让开画面，出画 / 停播自动回位。
    // 与全屏避让同层：不写 pet.json、不动托盘勾选，也不依赖页面（隐藏时页面可能被节流）。
    if name == "sys.playback" {
        let hidden = data["hidden"].as_bool().unwrap_or(false);
        log(&format!("host playback hide={hidden}"));
        crate::apply_playback_hide(app, hidden, "host");
        return;
    }
    // 隐藏期间不再表演（不弹泡、不发声）：事件直接丢弃，唤回后从新事件继续。
    if !crate::is_visible() {
        log(&format!("event skipped (hidden) name={name}"));
        return;
    }
    let chars = data["text"].as_str().map(|t| t.chars().count()).unwrap_or(0);
    log(&format!("event name={name} chars={chars}"));
    let _ = app.emit(PET_EVENT, json!({ "name": name, "data": data }));
}

pub fn spawn_listener(app: tauri::AppHandle) {
    fn log_pipe_error(kind: &str) {
        match kind {
            "create_failed" => log("pipe create failed"),
            _ => log("pipe connect failed"),
        }
    }
    spawn_pipe_server(
        "fluxhub-pet-ipc",
        &pet_pipe_name(),
        move |line| dispatch(&app, line),
        Some(log_pipe_error),
    );
}

/// 宿主存活看门狗（桌宠随软件关闭而关闭的兜底层）：宿主运行期间一直持有单实例互斥量
/// `Local\FluxHubHost`（windows-shell/src/instance.rs），无论正常退出、被强杀还是崩溃，
/// 内核都会释放它。连续 4 次（约 2.8s）查不到就说明宿主已不在，桌宠自行退出——
/// 覆盖宿主 Job 绑定失败、桌宠被单独启动、升级残留旧进程等边缘情况。
pub fn spawn_host_watchdog(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new()
        .name("fluxhub-pet-watch".into())
        .spawn(move || unsafe {
            use windows_sys::Win32::System::Threading::OpenMutexW;
            const SYNCHRONIZE: u32 = 0x0010_0000;
            let name = wide("Local\\FluxHubHost");
            let mut misses = 0u32;
            loop {
                std::thread::sleep(Duration::from_millis(700));
                let h = OpenMutexW(SYNCHRONIZE, 0, name.as_ptr());
                if h.is_null() {
                    misses += 1;
                    if misses >= 4 {
                        log("host gone, exit");
                        app.exit(0);
                        return;
                    }
                } else {
                    CloseHandle(h);
                    misses = 0;
                }
            }
        });
}

/// 写一行 JSON 到宿主管道（调用方自带换行）。
fn send_line(line: &str) -> Result<(), String> {
    write_pipe_bytes(&main_pipe_name(), line.as_bytes()).map_err(|e| {
        // 保留既有错误码口径：宿主未运行叫 main_not_running。
        if e == "pipe_not_running" {
            "main_not_running".into()
        } else {
            e
        }
    })
}

pub fn send_request(cmd: &str) -> Result<(), String> {
    send_line(&format!("{{\"v\":1,\"cmd\":\"{cmd}\"}}\n"))?;
    log(&format!("request sent cmd={cmd}"));
    Ok(())
}

/// P3 对话（v0.11）：带额外字段的请求 —— `{"v":1,"cmd":"talk_start","seq":N}`。
/// `extra` 必须是 JSON 对象；顶层 `v` / `cmd` 不被覆盖。
pub fn send_request_with(cmd: &str, extra: &Value) -> Result<(), String> {
    let mut v = json!({ "v": 1, "cmd": cmd });
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in e {
            if k != "v" && k != "cmd" {
                o.insert(k.clone(), val.clone());
            }
        }
    }
    send_line(&format!("{v}\n"))
}

pub fn spawn_main() -> Result<(), String> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("fluxhub.exe"));
            if let Some(up) = dir.parent() {
                cands.push(up.join("fluxhub.exe"));
            }
        }
    }
    cands.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../windows-shell/target/release/fluxhub.exe"),
    );
    for c in cands {
        if c.exists() {
            std::process::Command::new(&c)
                .spawn()
                .map_err(|e| format!("spawn {c:?}: {e}"))?;
            log(&format!("spawn main {}", c.display()));
            return Ok(());
        }
    }
    Err("fluxhub.exe not found".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pet_pipe::suffix;

    #[test]
    fn suffix_is_stable_16_hex_and_pipe_names_are_distinct() {
        let s = suffix();
        assert_eq!(s.len(), 16, "suffix must be 16 hex chars: {s}");
        assert!(s.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(s, suffix());
        assert!(pet_pipe_name().starts_with("\\\\.\\pipe\\fluxhub-pet-"));
        assert!(main_pipe_name().starts_with("\\\\.\\pipe\\fluxhub-main-"));
        assert_ne!(pet_pipe_name(), main_pipe_name());
    }

    #[test]
    fn log_rotates_when_over_limit_and_keeps_one_old_file() {
        let dir = std::env::temp_dir().join(format!("fluxhub-pet-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pet.log");
        std::fs::write(&path, b"old-log-content-12345").unwrap();
        rotate_log_if_needed(&path, 10);
        assert!(!path.exists(), "超限日志应被移走");
        let old = dir.join("pet.log.1");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "old-log-content-12345");
        // 新文件未超限时不轮转，旧日志保持不变。
        std::fs::write(&path, b"new").unwrap();
        rotate_log_if_needed(&path, 10);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "old-log-content-12345");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
