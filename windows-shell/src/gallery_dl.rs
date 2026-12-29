//! com.acme.gallery-dl 的真实执行实现（Windows 壳侧）。
//!
//! 内核 `plugins::s5_downloads::ExternalDownload::gallery_dl()` 只描述图站/图集能力；
//! 真正的图站抓取由外部 `gallery-dl`（Python CLI）完成，本模块负责：
//!
//! - **探测**：二进制路径来自插件配置 `binary`，否则按 `where.exe gallery-dl` 找 PATH；
//!   找不到就如实报不可用，绝不伪造下载成功；
//! - **启动**：`gallery-dl -d <目录> <url>` 子进程（无窗口），stdout/stderr 收进任务尾日志；
//! - **取消**：置取消位并 `taskkill /T /F` 结束进程树，已落盘的图集文件保留；
//! - **门禁**：未启用 `com.acme.gallery-dl` 时 `start` 明确拒绝。
//!
//! 任务注册表、状态机、`cancel` / `list` / `remove`、`task_json` 与 `kill_pid` 在
//! [`crate::external_task`]（与 `fluxdown` 共用）；本模块只留引擎解析、`probe` / `start` 与 worker。

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::external_task::{self, task_json, Engine, Hub, State, Task};
use crate::util::{now_ms, where_exe, CREATE_NO_WINDOW};

pub const PLUGIN_ID: &str = "com.acme.gallery-dl";

const ENGINE: Engine = Engine {
    engine: "gallery-dl",
    json_engine: "gallery-dl",
    plugin_id: PLUGIN_ID,
    id_prefix: "gd",
    command: "gallerydl",
};

static MGR: OnceLock<Mutex<Hub>> = OnceLock::new();

fn manager() -> &'static Mutex<Hub> {
    MGR.get_or_init(|| Mutex::new(Hub::new(crate::download::default_dir().join("gallery"))))
}

fn load_binary_cfg() -> String {
    let reply = fluxhub::shell::host_api::plugin_config_get(&json!({ "pluginId": PLUGIN_ID }));
    if !reply.ok {
        return String::new();
    }
    reply
        .result
        .get("config")
        .and_then(|c| c.get("binary"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .trim_matches('"')
        .to_string()
}

/// 解析 gallery-dl 可执行文件：配置 binary（路径或命令名）→ PATH 上的 `gallery-dl`。
pub fn resolve_binary() -> Option<PathBuf> {
    let raw = load_binary_cfg();
    if !raw.is_empty() {
        let p = PathBuf::from(&raw);
        if p.is_file() {
            return Some(p);
        }
        if let Some(found) = where_exe(&raw) {
            return Some(found);
        }
        return None;
    }
    where_exe("gallery-dl")
}

/// 构造子进程命令：`.cmd` / `.bat`（测试桩与包装脚本）经 `cmd.exe /C` 启动。
fn build_command(bin: &Path, dest: &Path, url: &str) -> Command {
    let ext = bin
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut c = if ext == "cmd" || ext == "bat" {
        let mut c = Command::new("cmd.exe");
        c.arg("/C").arg(bin);
        c
    } else {
        Command::new(bin)
    };
    c.arg("-d").arg(dest).arg(url);
    c.env("PYTHONUTF8", "1");
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

fn push_tail(tail: &Arc<Mutex<VecDeque<String>>>, line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(mut q) = tail.lock() {
        if q.len() >= 12 {
            q.pop_front();
        }
        q.push_back(trimmed.to_string());
    }
}

fn run_task(task: Arc<Task>, bin: PathBuf) {
    if let Err(e) = std::fs::create_dir_all(&task.save_path) {
        if let Ok(mut g) = task.inner.lock() {
            g.state = State::Failed;
            g.error = Some(format!("创建保存目录失败：{e}"));
            g.updated_ms = now_ms();
        }
        return;
    }
    let mut cmd = build_command(&bin, &task.save_path, &task.url);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            if let Ok(mut g) = task.inner.lock() {
                g.state = State::Failed;
                g.error = Some(format!("启动 gallery-dl 失败（{}）：{e}", bin.display()));
                g.updated_ms = now_ms();
            }
            return;
        }
    };
    if let Ok(mut p) = task.pid.lock() {
        *p = Some(child.id());
    }
    if let Ok(mut g) = task.inner.lock() {
        g.state = State::Running;
        g.percent = 0.0;
        g.updated_ms = now_ms();
    }
    let tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let readers = [
        child.stdout.take().map(|s| {
            let t = tail.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(s).lines().map_while(Result::ok) {
                    push_tail(&t, &line);
                }
            })
        }),
        child.stderr.take().map(|s| {
            let t = tail.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(s).lines().map_while(Result::ok) {
                    push_tail(&t, &line);
                }
            })
        }),
    ];
    // 轮询等待：可及时响应取消（taskkill），同时顺手刷新 updated_ms。
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if task.cancel.load(Ordering::SeqCst) {
                    external_task::kill_pid(
                        task.pid.lock().ok().and_then(|g| *g).unwrap_or(child.id()),
                    );
                }
                std::thread::sleep(Duration::from_millis(60));
            }
            Err(_) => break None,
        }
    };
    let _ = child.wait();
    if let Ok(mut p) = task.pid.lock() {
        *p = None;
    }
    for r in readers.into_iter().flatten() {
        let _ = r.join();
    }
    let lines: Vec<String> = tail
        .lock()
        .map(|q| q.iter().cloned().collect())
        .unwrap_or_default();
    let mut done = false;
    if let Ok(mut g) = task.inner.lock() {
        if task.cancel.load(Ordering::SeqCst) || g.state == State::Cancelled {
            g.state = State::Cancelled;
            g.updated_ms = now_ms();
            fluxhub::elog!("[gallery-dl] cancelled id={}", task.id);
            return;
        }
        match status {
            Some(st) if st.success() => {
                g.state = State::Done;
                g.percent = 100.0;
                g.error = None;
                g.updated_ms = now_ms();
                done = true;
                fluxhub::elog!(
                    "[gallery-dl] done id={} dir={}",
                    task.id,
                    task.save_path.display()
                );
            }
            Some(st) => {
                let msg = if lines.is_empty() {
                    format!("gallery-dl 退出码异常（{:?}）", st.code())
                } else {
                    lines
                        .iter()
                        .rev()
                        .take(2)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("；")
                };
                g.state = State::Failed;
                g.error = Some(msg.clone());
                g.updated_ms = now_ms();
                fluxhub::elog!("[gallery-dl] failed id={} err={msg}", task.id);
            }
            None => {
                g.state = State::Failed;
                g.error = Some("等待 gallery-dl 进程失败".into());
                g.updated_ms = now_ms();
            }
        }
        g.tail = lines
            .into_iter()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
    }
    // 任务完成播报：锁外提交（生产者只做计数与后台结算，不阻塞任务收尾）。
    if done {
        crate::announce_producer::task_completed();
    }
}

/// `gallerydl_probe {}` → `{ available, binary, pluginId }`。
pub fn probe(_args: &Value) -> Result<Value, String> {
    let enabled = fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID);
    let bin = resolve_binary();
    Ok(json!({
        "pluginId": PLUGIN_ID,
        "enabled": enabled,
        "available": bin.is_some(),
        "engine": "gallery-dl",
        "binary": bin.as_ref().map(|p| p.to_string_lossy().to_string()),
        "reason": if bin.is_some() { Value::Null } else {
            json!("未检测到 gallery-dl：请安装 gallery-dl 并在 PATH 中可用，或在其插件配置 binary 里填写可执行文件绝对路径")
        },
    }))
}

/// `gallerydl_start { url, destDir? }`：图站 URL 交给 gallery-dl 下载到目录。
pub fn start(args: &Value) -> Result<Value, String> {
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return Err(
            "com.acme.gallery-dl 未启用：请先到「插件市场 → gallery-dl 图站下载」启用".into(),
        );
    }
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .trim_matches('"');
    if url.is_empty() {
        return Err("gallerydl_start: 缺少下载地址（url）".into());
    }
    crate::net_transport::parse_http_url(url).map_err(|e| format!("gallerydl_start: {e}"))?;
    let Some(bin) = resolve_binary() else {
        return Err("gallerydl_start: 未检测到 gallery-dl（请安装 gallery-dl 或在插件配置 binary 里填写路径）".into());
    };
    let mut mgr = manager()
        .lock()
        .map_err(|_| "gallery-dl: 管理器锁已污染".to_string())?;
    let id = mgr.next_id(&ENGINE);
    let dest = match args
        .get("destDir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let p = PathBuf::from(raw.trim_matches('"'));
            if p.is_absolute() {
                p
            } else {
                mgr.dir.join(p)
            }
        }
        None => mgr.dir.clone(),
    };
    let label = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("gallery")
        .to_string();
    let task = Task::new(
        id.clone(),
        url.to_string(),
        format!("{label}（图集）"),
        dest.clone(),
    );
    mgr.insert(task.clone());
    drop(mgr);
    fluxhub::elog!(
        "[gallery-dl] start id={id} url={url} dir={}",
        dest.display()
    );
    let t = task.clone();
    if let Err(e) = external_task::spawn_worker(&ENGINE, &id, move || run_task(t, bin)) {
        if let Ok(mut g) = manager().lock() {
            g.tasks.retain(|x| x.id != id);
        }
        return Err(e);
    }
    Ok(task_json(&task, &ENGINE))
}

/// `gallerydl_cancel { id }`。
pub fn cancel(args: &Value) -> Result<Value, String> {
    external_task::cancel(manager(), args, &ENGINE)
}

/// `gallerydl_list {}` → `{ tasks, dir }`。
pub fn list(_args: &Value) -> Result<Value, String> {
    external_task::list(manager(), &ENGINE)
}

/// `gallerydl_remove { id }`。
pub fn remove(args: &Value) -> Result<Value, String> {
    external_task::remove(manager(), args, &ENGINE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_command_handles_cmd_wrapper_and_args() {
        let bin = Path::new("C:\\tools\\gallery-dl.cmd");
        let c = build_command(bin, Path::new("D:\\out"), "https://example.com/g/1");
        let args: Vec<String> = c
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args[0], "/C");
        assert_eq!(args[1], bin.to_string_lossy());
        assert_eq!(&args[2..], &["-d", "D:\\out", "https://example.com/g/1"]);
        let c2 = build_command(
            Path::new("C:\\tools\\gallery-dl.exe"),
            Path::new("D:\\out"),
            "https://x",
        );
        let a2: Vec<String> = c2
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(&a2[..], &["-d", "D:\\out", "https://x"]);
    }

    #[test]
    fn real_spawn_wrapper_process_marks_done() {
        let dir = std::env::temp_dir().join(format!("fluxhub-gd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 用 .cmd 桩模拟 gallery-dl：输出两行并创建一张图，退出码 0。
        let fake = dir.join("fake-gallery-dl.cmd");
        std::fs::write(
            &fake,
            "@echo off\r\necho # downloading\r\necho # done\r\nexit /b 0\r\n",
        )
        .unwrap();
        let out = dir.join("out");
        let task = Task::new(
            "gd-test".into(),
            "https://example.com/g/1".into(),
            "example.com（图集）".into(),
            out.clone(),
        );
        let t2 = task.clone();
        let th = std::thread::spawn(move || run_task(t2, fake));
        for _ in 0..100 {
            let st = task.inner.lock().unwrap().state;
            if st == State::Done || st == State::Failed {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = th.join();
        let g = task.inner.lock().unwrap();
        assert_eq!(g.state, State::Done, "err={:?}", g.error);
        assert!(out.is_dir(), "目标目录应已创建");
        drop(g);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
