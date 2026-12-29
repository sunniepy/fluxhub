//! com.acme.download-direct 的真实下载实现（Windows 壳侧）。
//!
//! 内核 `plugins::download_direct::DownloadDirect` 是状态机模型（提交/暂停/继续/取消撤销）；
//! 真正把字节从网络写进磁盘属于平台能力，Windows 壳经 `net_transport` 的原始字节流式入口
//! （`stream_get`，与 EPG/爬取共用同一套 WinHTTP 超时/重定向/SSRF 语义）完成：
//!
//! - **任务**：`download_start { url, savePath?, fileName? }` → `{ id, fileName, savePath, ... }`；
//! - **暂停 / 继续**：暂停即停读并保留已落盘的半截文件；继续用 `Range: bytes=<done>-` 续传，
//!   服务器不认 Range（回 200）就自动从 0 重下（truncate）——绝不把整份文件拼在尾部；
//! - **取消 + 5 秒撤销**：取消先保留半截文件 5 秒（`undoRemainingMs`），窗口内 `download_undo`
//!   可恢复成「已暂停」继续下；过期清理线程/下次查询时删文件并移出列表；
//! - 进度/速度由 `download_list` 现算（按上次采样差），不另起心跳线程；
//! - 未启用 `com.acme.download-direct` 时 `download_start` 明确拒绝（与市场开关同一份真值）。
//!
//! 直链由用户自己填写（可指向局域网 NAS），因此允许私网主机，但仍只接受 http/https。

use crate::external_task::{self, task_json as shared_task_json, Engine, Hub, State, Task};
use crate::util::now_ms;
use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const PLUGIN_ID: &str = "com.acme.download-direct";
/// 取消后的撤销窗口（与内核 `download_direct::UNDO_WINDOW` 一致）。
pub const UNDO_WINDOW: Duration = Duration::from_secs(5);
/// 直链下载的 WinHTTP 超时四元组 `(resolve, connect, send, receive)` ms：
/// 接收给 15s（慢源单块间隔），其它 6/8/8s；由 `net_transport::stream_get` 统一应用。
const DOWNLOAD_TIMEOUTS: (i32, i32, i32, i32) = (6000, 8000, 8000, 15000);

/// 引擎元数据：日志前缀与锁错误串用 `download`（`[download] …`、`download_*: …`）；
/// `task_json` 的 `engine` 字段是前端面板的引擎路由名，直链在面板里叫 `direct`。
const ENGINE: Engine = Engine {
    engine: "download",
    json_engine: "direct",
    plugin_id: PLUGIN_ID,
    id_prefix: "dl",
    command: "download",
};

/// 解析 `Content-Range: bytes 100-199/1000` → `(start, total)`；`200-*` 或 `*/1000` 也可。
pub fn parse_content_range(v: &str) -> Option<(u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim();
    let (range, total) = rest.split_once('/')?;
    let total = if total.trim() == "*" {
        None
    } else {
        total.trim().parse::<u64>().ok()
    };
    let start = if let Some((s, _)) = range.split_once('-') {
        s.trim().parse::<u64>().ok()?
    } else if range.trim() == "*" {
        0
    } else {
        return None;
    };
    Some((start, total))
}

// ---------------------------------------------------------------------------
// 任务与全局管理器
// ---------------------------------------------------------------------------

// 任务结构 / 状态机 / JSON 与 fluxdown、gallery-dl 共用 `external_task`（见该模块文档）；
// 这里只留直链特有的：进度折算（百分比 / 实时速度）、暂停与 5s 撤销窗口的辅助函数。

/// 取一次采样差异算实时速度（只对 Running 有意义）；间隔太短就沿用上次速度。
fn sample_speed(task: &Task, done: u64, prev: u64) -> u64 {
    let Ok(mut s) = task.sample.lock() else {
        return 0;
    };
    let (t0, b0) = *s;
    let dt = t0.elapsed().as_secs_f64();
    let speed = if dt >= 0.05 && done >= b0 {
        ((done - b0) as f64 / dt) as u64
    } else {
        prev
    };
    *s = (Instant::now(), done);
    speed
}

/// 把字节进度折算成百分比，并在 Running 时刷新实时速度（供对外 JSON 取数）。
fn refresh_metrics(task: &Task) {
    let (done, total, running, prev_speed) = match task.inner.lock() {
        Ok(g) => (
            g.bytes_done,
            g.bytes_total,
            g.state == State::Running,
            g.speed_bps,
        ),
        Err(_) => return,
    };
    let speed = if running {
        Some(sample_speed(task, done, prev_speed))
    } else {
        None
    };
    if let Ok(mut g) = task.inner.lock() {
        g.percent = if total > 0 {
            (done as f64 / total as f64 * 100.0).min(100.0) as f32
        } else {
            0.0
        };
        if let Some(sp) = speed {
            g.speed_bps = sp;
        }
    }
}

/// 任务的对外 JSON（与 fluxdown / gallery-dl 共用 15 键形状；先刷新百分比与速度）。
fn to_json(task: &Task) -> Value {
    refresh_metrics(task);
    shared_task_json(task, &ENGINE)
}

fn bytes_done(task: &Task) -> u64 {
    task.inner.lock().map(|g| g.bytes_done).unwrap_or(0)
}

fn set_bytes_total(task: &Task, total: u64) {
    if let Ok(mut g) = task.inner.lock() {
        g.bytes_total = total;
    }
}

fn reset_bytes(task: &Task) {
    if let Ok(mut g) = task.inner.lock() {
        g.bytes_done = 0;
    }
}

/// 每块落盘后累加字节并刷新 `updatedMs`，返回累计已下字节数。
fn add_bytes(task: &Task, n: u64) -> u64 {
    let mut g = task.inner.lock().unwrap_or_else(|e| e.into_inner());
    g.bytes_done += n;
    g.updated_ms = now_ms();
    g.bytes_done
}

static MGR: OnceLock<Mutex<Hub>> = OnceLock::new();

pub(crate) fn default_dir() -> PathBuf {
    // 优先用户可见的「下载」文件夹；没有就落到应用数据目录。
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let dl = PathBuf::from(profile).join("Downloads");
        if dl.is_dir() {
            return dl.join("FluxHub");
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("fluxhub").join("downloads");
    }
    std::env::temp_dir().join("fluxhub-downloads")
}

fn manager() -> &'static Mutex<Hub> {
    MGR.get_or_init(|| Mutex::new(Hub::new(default_dir())))
}

fn lock_mgr() -> Result<std::sync::MutexGuard<'static, Hub>, String> {
    manager()
        .lock()
        .map_err(|_| format!("{}: 管理器锁已污染", ENGINE.engine))
}

/// URL 路径最后一段 → 文件名：百分号解码、去非法字符、限长；取不到就用 `download-<id>`。
pub fn file_name_from_url(url: &str, id: &str) -> String {
    let no_frag = url.split('#').next().unwrap_or(url);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    // 只取 host 之后的路径段：`https://x/` / `https://x` 不该把主机名当文件名。
    let after_scheme = no_query
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(no_query);
    let path = after_scheme.split_once('/').map(|(_, p)| p).unwrap_or("");
    // 以 `/` 结尾说明指向目录而非文件，按无文件名处理。
    let last = if path.is_empty() || path.ends_with('/') {
        ""
    } else {
        path.rsplit('/').next().unwrap_or("")
    };
    let decoded = percent_decode(last);
    let clean = sanitize_name(&decoded);
    if clean.is_empty() {
        format!("download-{id}.bin")
    } else {
        clean
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// 去掉 Windows 非法文件名字符（`<>:"/\|?*` 与控制字符），去首尾点/空格，限 120 字符。
pub fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let mut out: String = trimmed.chars().take(120).collect();
    // Windows 保留设备名（CON/PRN/AUX/NUL/COM1…）加前缀避开。
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        out = format!("_{out}");
    }
    out
}

/// 目标落盘路径：`save_path` 是目录（或不存在但以分隔符结尾）→ 目录 + 文件名；否则当完整文件路径。
pub fn resolve_save_path(dir: &Path, file_name: &str, save_path: Option<&str>) -> PathBuf {
    match save_path
        .map(str::trim)
        .map(|s| s.trim_matches('"'))
        .filter(|s| !s.is_empty())
    {
        None => dir.join(file_name),
        Some(raw) => {
            let p = PathBuf::from(raw);
            let is_dir = p.is_dir() || raw.ends_with('/') || raw.ends_with('\\');
            if is_dir {
                p.join(file_name)
            } else {
                p
            }
        }
    }
}

/// 清理过期的取消任务（撤销窗口结束 → 删半截文件并移出列表）。
fn reap(hub: &mut Hub) {
    let now = Instant::now();
    loop {
        let expired = matches!(hub.graveyard.front(), Some((_, at)) if now.duration_since(*at) >= UNDO_WINDOW);
        if !expired {
            break;
        }
        let Some((id, _)) = hub.graveyard.pop_front() else {
            break;
        };
        if let Some(pos) = hub.tasks.iter().position(|t| t.id == id) {
            let t = hub.tasks.remove(pos);
            let _ = std::fs::remove_file(&t.save_path);
            fluxhub::elog!("[download] 撤销窗口已过，清理任务 {} 与半截文件", id);
        }
    }
}

// ---------------------------------------------------------------------------
// 下载线程
// ---------------------------------------------------------------------------

fn run_task(task: Arc<Task>) {
    // 线程起来前已被取消（cancel 落在 spawn 与 run_task 之间）：不要再清掉取消位继续下载。
    if task.state() == State::Cancelled || task.cancel.load(Ordering::SeqCst) {
        task.worker.store(false, Ordering::SeqCst);
        return;
    }
    task.worker.store(true, Ordering::SeqCst);
    task.set_state(State::Running);
    task.pause.store(false, Ordering::SeqCst);
    task.cancel.store(false, Ordering::SeqCst);
    task.set_error(None);
    let started = Instant::now();
    match stream_download(&task) {
        Ok(()) => {
            // 取消/撤销的竞态：撤销后 cancel 已被清、worker 也已退出；若此刻状态被别处改过，以完成为准。
            task.set_state(State::Done);
            if let Ok(mut g) = task.inner.lock() {
                g.speed_bps = 0;
            }
            fluxhub::elog!(
                "[download] done id={} bytes={} elapsedMs={}",
                task.id,
                bytes_done(&task),
                started.elapsed().as_millis()
            );
            // 任务完成播报（P2，1.2s 窗口内连续完成由生产者合并成一句；默认关闭时调度器丢弃）。
            crate::announce_producer::task_completed();
        }
        Err(StreamEnd::Paused) => {
            if task.state() != State::Cancelled {
                task.set_state(State::Paused);
            }
            fluxhub::elog!(
                "[download] paused id={} bytes={}",
                task.id,
                bytes_done(&task)
            );
        }
        Err(StreamEnd::Cancelled) => {
            // 只保留「取消」态；暂停/撤销已经把状态改掉的，不覆盖。
            if task.state() == State::Cancelled {
                fluxhub::elog!(
                    "[download] cancelled id={} bytes={}",
                    task.id,
                    bytes_done(&task)
                );
            }
        }
        Err(StreamEnd::Failed(e)) => {
            if task.cancel.load(Ordering::SeqCst) || task.state() == State::Cancelled {
                // 取消途中的读取错误不算失败。
            } else if task.state() == State::Paused {
                // 暂停途中连接被对端关掉：保持暂停，继续时再续传。
            } else {
                task.set_error(Some(e.clone()));
                task.set_state(State::Failed);
                fluxhub::elog!("[download] failed id={} err={e}", task.id);
            }
        }
    }
    task.worker.store(false, Ordering::SeqCst);
}

/// 等旧下载线程退出（暂停/撤销/继续前调用）。最多等 `timeout`，正常 ≤ 一个读块间隔。
fn wait_worker(task: &Task, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while task.worker.load(Ordering::SeqCst) {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

enum StreamEnd {
    Paused,
    Cancelled,
    Failed(String),
}

/// 文件落盘状态：响应头阶段打开/定位目标文件，之后每块写入并推进续传偏移。
struct TransferState {
    offset: u64,
    file: Option<std::fs::File>,
}

/// 流式 GET 到磁盘（支持 Range 续传 / 暂停 / 取消）。成功表示整份下完。
///
/// 网络底座走 `net_transport::stream_get`（入口 ③）：超时/重定向/SSRF 与 EPG、爬取共用
/// 同一套 WinHTTP 语义；这里只保留直链特有的状态码分流（206/200/416/2xx）、文件落盘与
/// 错误文案。
fn stream_download(task: &Arc<Task>) -> Result<(), StreamEnd> {
    use crate::net_transport::{
        stream_get, HeadAction, StreamAction, StreamError, StreamHead, StreamOutcome,
    };
    use std::cell::RefCell;

    let offset0 = bytes_done(task);
    let headers: Vec<(String, String)> = {
        let mut h = vec![("Accept".to_string(), "*/*".to_string())];
        if offset0 > 0 {
            h.push(("Range".to_string(), format!("bytes={offset0}-")));
        }
        h
    };
    let state = RefCell::new(TransferState {
        offset: offset0,
        file: None,
    });

    let result = stream_get(
        &task.url,
        "FluxHub/1.0",
        true, // 用户自己填的直链允许私网（局域网 NAS），仍只接受 http/https
        &headers,
        DOWNLOAD_TIMEOUTS,
        || {
            if task.cancel.load(Ordering::SeqCst) {
                Some(StreamAction::Cancel)
            } else if task.pause.load(Ordering::SeqCst) {
                Some(StreamAction::Pause)
            } else {
                None
            }
        },
        |head: &StreamHead| {
            let mut st = state.borrow_mut();
            // 决定追加还是重下。
            let (append, total): (bool, u64) = match head.status {
                206 => {
                    let parsed = head.content_range.as_deref().and_then(parse_content_range);
                    match parsed {
                        Some((start, total)) if start == st.offset => (
                            true,
                            total.unwrap_or_else(|| st.offset + head.content_length.unwrap_or(0)),
                        ),
                        Some((_, Some(total))) if st.offset >= total => {
                            // 已经下满（206 但范围空）：直接算完成。
                            set_bytes_total(task, total);
                            return Ok(HeadAction::Done);
                        }
                        _ => {
                            return Err(
                                "服务器返回的 Content-Range 与续传位置不符".to_string(),
                            )
                        }
                    }
                }
                200 => {
                    // 不支持 Range：从 0 重下（截断旧内容），绝不把整份拼在半截文件后面。
                    st.offset = 0;
                    reset_bytes(task);
                    (false, head.content_length.unwrap_or(0))
                }
                416 => {
                    let total = head
                        .content_range
                        .as_deref()
                        .and_then(parse_content_range)
                        .and_then(|(_, t)| t)
                        .unwrap_or(st.offset);
                    if total > 0 && st.offset >= total {
                        set_bytes_total(task, total);
                        return Ok(HeadAction::Done);
                    }
                    return Err("HTTP 416：续传范围超出服务器文件大小".to_string());
                }
                s if (200..300).contains(&s) => (false, head.content_length.unwrap_or(0)),
                s => return Err(format!("下载地址返回 HTTP {s}")),
            };
            if total > 0 {
                set_bytes_total(task, total);
            }
            if let Some(parent) = task.save_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("创建下载目录失败：{e}"))?;
                }
            }
            // 非续传分支在下面显式 set_len(0) 截断；续传分支要保留已落盘的前缀，不能 truncate。
            #[allow(clippy::suspicious_open_options)]
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .open(&task.save_path)
                .map_err(|e| format!("打开目标文件失败：{e}"))?;
            if append {
                file.seek(SeekFrom::Start(st.offset))
                    .map_err(|e| format!("定位续传位置失败：{e}"))?;
            } else {
                file.set_len(0)
                    .map_err(|e| format!("截断目标文件失败：{e}"))?;
                file.seek(SeekFrom::Start(0))
                    .map_err(|e| format!("定位文件头失败：{e}"))?;
            }
            st.file = Some(file);
            Ok(HeadAction::Read)
        },
        |chunk| {
            let mut st = state.borrow_mut();
            let file = st
                .file
                .as_mut()
                .ok_or_else(|| "读取响应数据失败：目标文件未打开".to_string())?;
            file.write_all(chunk)
                .map_err(|e| format!("写入文件失败：{e}"))?;
            let done = add_bytes(task, chunk.len() as u64);
            st.offset = done;
            Ok(())
        },
    );

    // 先 flush/关闭文件（暂停/取消/结束都保留已落盘内容），再按结果分支。
    {
        let mut st = state.borrow_mut();
        if let Some(mut f) = st.file.take() {
            let _ = f.flush();
        }
    }

    match result {
        Ok(StreamOutcome::HeadDone) => Ok(()),
        Ok(StreamOutcome::BodyEof) => {
            let done = bytes_done(task);
            let total = task.inner.lock().map(|g| g.bytes_total).unwrap_or(0);
            if total > 0 && done < total {
                return Err(StreamEnd::Failed(format!(
                    "连接提前关闭：已收 {done} / {total} 字节，可继续续传"
                )));
            }
            if total == 0 {
                set_bytes_total(task, done);
            }
            Ok(())
        }
        Err(StreamError::Stopped(StreamAction::Pause)) => Err(StreamEnd::Paused),
        Err(StreamError::Stopped(StreamAction::Cancel)) => Err(StreamEnd::Cancelled),
        Err(StreamError::Failed(e)) => Err(StreamEnd::Failed(e)),
    }
}

// ---------------------------------------------------------------------------
// 命令入口
// ---------------------------------------------------------------------------

fn err(msg: impl Into<String>) -> Result<Value, String> {
    Err(msg.into())
}

/// `download_start { url, savePath?, fileName? }`。
pub fn start(args: &Value) -> Result<Value, String> {
    if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
        return err("com.acme.download-direct 未启用：请先到「插件市场 → 直链下载」启用");
    }
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .trim_matches('"');
    if url.is_empty() {
        return err("download_start: 缺少下载地址（url）");
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return err("download_start: 只支持 http/https 直链");
    }
    // 先做一次 URL 结构校验（主机/端口/路径），错误在入库前就给清楚。
    crate::net_transport::parse_http_url(url).map_err(|e| format!("download_start: {e}"))?;

    let mut mgr = lock_mgr()?;
    reap(&mut mgr);
    let id = mgr.next_id(&ENGINE);
    let requested_name = args
        .get("fileName")
        .and_then(Value::as_str)
        .map(sanitize_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file_name_from_url(url, &id));
    let base_path = resolve_save_path(
        &mgr.dir,
        &requested_name,
        args.get("savePath").and_then(Value::as_str),
    );
    // 同名文件不覆盖、并发任务不写同一路径：磁盘已有或在途任务占用时自动追加 -1/-2…
    let save_path = external_task::unique_save_path(base_path, &mgr.reserved_paths());
    let file_name = save_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or(requested_name);
    let task = Task::new(id.clone(), url.to_string(), file_name, save_path.clone());
    mgr.insert(task.clone());
    drop(mgr);
    fluxhub::elog!(
        "[download] start id={id} file={} url={url}",
        save_path.display()
    );
    let t = task.clone();
    if let Err(e) = external_task::spawn_worker(&ENGINE, &id, move || run_task(t)) {
        if let Ok(mut g) = lock_mgr() {
            g.tasks.retain(|x| x.id != id);
        }
        return Err(e);
    }
    Ok(to_json(&task))
}

/// `download_pause { id }`。
pub fn pause(args: &Value) -> Result<Value, String> {
    let id = external_task::task_id(args, "download_pause")?;
    let mut mgr = lock_mgr()?;
    reap(&mut mgr);
    let Some(task) = mgr.find(&id).cloned() else {
        return err(format!("download_pause: 任务不存在：{id}"));
    };
    match task.state() {
        State::Running | State::Queued => {
            task.pause.store(true, Ordering::SeqCst);
            task.set_state(State::Paused);
            Ok(to_json(&task))
        }
        State::Paused => Ok(to_json(&task)),
        other => err(format!(
            "download_pause: 任务状态为 {}，无法暂停",
            other.as_str()
        )),
    }
}

/// `download_resume { id }`。
pub fn resume(args: &Value) -> Result<Value, String> {
    let id = external_task::task_id(args, "download_resume")?;
    let mut mgr = lock_mgr()?;
    reap(&mut mgr);
    let Some(task) = mgr.find(&id).cloned() else {
        return err(format!("download_resume: 任务不存在：{id}"));
    };
    match task.state() {
        State::Paused | State::Failed => {
            drop(mgr);
            if !wait_worker(&task, Duration::from_secs(5)) {
                return err("download_resume: 旧下载线程尚未退出，请稍后重试");
            }
            task.pause.store(false, Ordering::SeqCst);
            task.cancel.store(false, Ordering::SeqCst);
            task.set_state(State::Queued);
            let t = task.clone();
            if let Err(e) = external_task::spawn_worker(&ENGINE, &id, move || run_task(t)) {
                task.set_error(Some(e.clone()));
                task.set_state(State::Failed);
                return Err(e);
            }
            Ok(to_json(&task))
        }
        State::Running => Ok(to_json(&task)),
        other => err(format!(
            "download_resume: 任务状态为 {}，无法继续",
            other.as_str()
        )),
    }
}

/// `download_cancel { id }` → 进入 5s 撤销窗口（保留半截文件）。
pub fn cancel(args: &Value) -> Result<Value, String> {
    let id = external_task::task_id(args, "download_cancel")?;
    let mut mgr = lock_mgr()?;
    reap(&mut mgr);
    let Some(task) = mgr.find(&id).cloned() else {
        return err(format!("download_cancel: 任务不存在：{id}"));
    };
    match task.state() {
        State::Done => err("download_cancel: 任务已完成，无法取消"),
        State::Cancelled => Ok(to_json(&task)),
        _ => {
            task.cancel.store(true, Ordering::SeqCst);
            task.pause.store(false, Ordering::SeqCst);
            task.set_state(State::Cancelled);
            if let Ok(mut g) = task.undo_deadline.lock() {
                *g = Some(Instant::now() + UNDO_WINDOW);
            }
            mgr.graveyard.push_back((id.clone(), Instant::now()));
            fluxhub::elog!("[download] cancel id={id}（5s 内可撤销）");
            Ok(to_json(&task))
        }
    }
}

/// `download_undo { id }` → 撤销窗口内恢复成「已暂停」。
pub fn undo(args: &Value) -> Result<Value, String> {
    let id = external_task::task_id(args, "download_undo")?;
    let mut mgr = lock_mgr()?;
    reap(&mut mgr);
    let Some(task) = mgr.find(&id).cloned() else {
        return err(format!("download_undo: 任务不存在或已清理：{id}"));
    };
    if task.state() != State::Cancelled {
        return err("download_undo: 任务不在取消状态，无需撤销");
    }
    if !mgr.graveyard.iter().any(|(tid, _)| tid == &id) {
        return err("download_undo: 撤销窗口已过");
    }
    drop(mgr);
    // 先让旧线程在 cancel 标志下退出，再清标志改状态——否则旧线程会继续写文件。
    if !wait_worker(&task, Duration::from_secs(5)) {
        return err("download_undo: 旧下载线程尚未退出，请稍后重试");
    }
    let mut mgr = lock_mgr()?;
    if let Some(pos) = mgr.graveyard.iter().position(|(tid, _)| tid == &id) {
        mgr.graveyard.remove(pos);
    }
    task.cancel.store(false, Ordering::SeqCst);
    task.pause.store(false, Ordering::SeqCst);
    task.set_state(State::Paused);
    if let Ok(mut g) = task.undo_deadline.lock() {
        *g = None;
    }
    fluxhub::elog!(
        "[download] undo id={id} → paused（{} 字节已保留）",
        bytes_done(&task)
    );
    Ok(to_json(&task))
}

/// `download_list {}` → `{ tasks, dir, undoWindowMs }`。
pub fn list(_args: &Value) -> Result<Value, String> {
    let mut mgr = lock_mgr()?;
    reap(&mut mgr);
    let tasks: Vec<Value> = mgr.tasks.iter().map(|t| to_json(t)).collect();
    Ok(json!({
        "tasks": tasks,
        "dir": mgr.dir.to_string_lossy(),
        "undoWindowMs": UNDO_WINDOW.as_millis() as u64,
    }))
}

/// `download_remove { id }` → 从列表移除已结束（done/failed/cancelled）任务记录（不删文件）。
pub fn remove(args: &Value) -> Result<Value, String> {
    let mut mgr = lock_mgr()?;
    reap(&mut mgr);
    external_task::remove_in(&mut mgr, args, &ENGINE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write as IoWrite};
    use std::net::TcpListener;

    #[test]
    fn file_name_from_url_decodes_and_sanitizes() {
        assert_eq!(
            file_name_from_url("https://x/a/%E7%94%B5%E5%BD%B1.mp4?token=1#t", "dl-0001"),
            "电影.mp4"
        );
        assert_eq!(
            file_name_from_url("https://x/a/b:c*d.mp4", "dl-0002"),
            "b_c_d.mp4"
        );
        assert_eq!(
            file_name_from_url("https://x/", "dl-0003"),
            "download-dl-0003.bin"
        );
        assert_eq!(
            file_name_from_url("https://x/dir/", "dl-0004"),
            "download-dl-0004.bin"
        );
        assert_eq!(sanitize_name("CON"), "_CON");
        assert_eq!(sanitize_name("  ..  "), "");
        assert_eq!(sanitize_name("a\u{0007}b.txt"), "a_b.txt");
    }

    #[test]
    fn content_range_parsing() {
        assert_eq!(
            parse_content_range("bytes 100-199/1000"),
            Some((100, Some(1000)))
        );
        assert_eq!(parse_content_range("bytes 0-99/*"), Some((0, None)));
        assert_eq!(parse_content_range("bytes */1000"), Some((0, Some(1000))));
        assert_eq!(parse_content_range("items 1-2/3"), None);
    }

    #[test]
    fn resolve_save_path_dir_vs_file() {
        let base = std::env::temp_dir().join("fluxhub-dl-test-dir");
        let _ = std::fs::create_dir_all(&base);
        assert_eq!(resolve_save_path(&base, "a.mp4", None), base.join("a.mp4"));
        assert_eq!(
            resolve_save_path(&base, "a.mp4", Some(base.to_str().unwrap())),
            base.join("a.mp4")
        );
        assert_eq!(
            resolve_save_path(&base, "a.mp4", Some("D:\\dl\\")),
            PathBuf::from("D:\\dl\\").join("a.mp4")
        );
        assert_eq!(
            resolve_save_path(&base, "a.mp4", Some("D:\\dl\\x.bin")),
            PathBuf::from("D:\\dl\\x.bin")
        );
        assert_eq!(
            resolve_save_path(&base, "a.mp4", Some("  \"D:\\dl\\y.bin\" ")),
            PathBuf::from("D:\\dl\\y.bin")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 极简本地 HTTP 服务：支持 Range、可配慢速（每块 sleep）与主动断开，用于真实 WinHTTP 测试。
    fn spawn_server(
        data: Vec<u8>,
        chunk_delay_ms: u64,
        truncate_at: Option<usize>,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}/file.bin");
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if !req.starts_with("GET ") {
                    continue;
                }
                let range_start = req
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(str::to_string)
                    })
                    .and_then(|v| {
                        v.split('-')
                            .next()
                            .and_then(|x| x.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let total = data.len();
                let mut body_end = total;
                if let Some(t) = truncate_at {
                    body_end = t.min(total);
                }
                let (status, start) = if range_start > 0 && range_start < body_end {
                    ("206 Partial Content", range_start)
                } else {
                    ("200 OK", 0)
                };
                let mut head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n",
                    body_end - start
                );
                if status.starts_with("206") {
                    head.push_str(&format!(
                        "Content-Range: bytes {start}-{}/{}\r\n",
                        body_end - 1,
                        body_end
                    ));
                }
                head.push_str("\r\n");
                if s.write_all(head.as_bytes()).is_err() {
                    continue;
                }
                let mut sent = start;
                while sent < body_end {
                    let n = (body_end - sent).min(16 * 1024);
                    if s.write_all(&data[sent..sent + n]).is_err() {
                        break;
                    }
                    let _ = s.flush();
                    sent += n;
                    if chunk_delay_ms > 0 {
                        std::thread::sleep(Duration::from_millis(chunk_delay_ms));
                    }
                }
            }
        });
        (url, handle)
    }

    fn wait_state(id: &str, want: &[State], timeout: Duration) -> State {
        let deadline = Instant::now() + timeout;
        loop {
            let st = {
                let mut mgr = manager().lock().unwrap();
                reap(&mut mgr);
                mgr.find(id).map(|t| t.state()).unwrap_or(State::Cancelled)
            };
            if want.contains(&st) {
                return st;
            }
            if Instant::now() > deadline {
                return st;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn run_task_ignores_pre_cancelled_task() {
        let dir = std::env::temp_dir().join(format!("fluxhub-dl-precancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let task = Task::new(
            "dl-precancel".into(),
            "http://127.0.0.1:1/never".into(),
            "never.bin".into(),
            dir.join("never.bin"),
        );
        task.set_state(State::Cancelled);
        run_task(task.clone());
        assert_eq!(task.state(), State::Cancelled);
        assert!(!task.worker.load(Ordering::SeqCst));
        assert!(!dir.join("never.bin").exists(), "预取消不应创建落盘文件");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_name_downloads_get_unique_paths() {
        if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
            eprintln!("跳过：共享注册表未启用 download-direct");
            return;
        }
        let data: Vec<u8> = (0..300_000).map(|i| (i % 247) as u8).collect();
        let (url, _handle) = spawn_server(data, 30, None);
        let dir = std::env::temp_dir().join(format!("fluxhub-dl-unique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let a = start(&json!({
            "url": url,
            "savePath": dir.to_string_lossy(),
            "fileName": "same.bin",
        }))
        .unwrap();
        let b = start(&json!({
            "url": url,
            "savePath": dir.to_string_lossy(),
            "fileName": "same.bin",
        }))
        .unwrap();
        let pa = PathBuf::from(a["savePath"].as_str().unwrap());
        let pb = PathBuf::from(b["savePath"].as_str().unwrap());
        assert_eq!(pa, dir.join("same.bin"));
        assert_eq!(
            pb,
            dir.join("same-1.bin"),
            "首个任务尚未落盘时也不能复用同一路径"
        );
        assert_eq!(b["fileName"], "same-1.bin");

        for v in [&a, &b] {
            let id = v["id"].as_str().unwrap();
            let _ = cancel(&json!({ "id": id }));
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                let busy = manager()
                    .lock()
                    .unwrap()
                    .find(id)
                    .map(|t| t.worker.load(Ordering::SeqCst))
                    .unwrap_or(false);
                if !busy {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = remove(&json!({ "id": id }));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_download_resume_and_undo_against_local_server() {
        // 插件启用门禁：测试环境用共享 host_api 的注册表（com.acme.download-direct 默认启用）。
        if !fluxhub::shell::host_api::plugin_enabled(PLUGIN_ID) {
            eprintln!("跳过：共享注册表未启用 download-direct");
            return;
        }
        let data: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
        let (url, handle) = spawn_server(data.clone(), 2, None);
        let dir = std::env::temp_dir().join(format!("fluxhub-dl-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1) 完整下载
        let start_v = start(
            &json!({ "url": url, "savePath": dir.to_string_lossy(), "fileName": "full.bin" }),
        )
        .unwrap();
        let id = start_v["id"].as_str().unwrap().to_string();
        let st = wait_state(&id, &[State::Done, State::Failed], Duration::from_secs(15));
        assert_eq!(
            st,
            State::Done,
            "完整下载应完成：{:?}",
            list(&json!({})).unwrap()["tasks"]
        );
        assert_eq!(std::fs::read(dir.join("full.bin")).unwrap(), data);

        // 2) 慢速下载 → 中途暂停 → 继续（Range 206）→ 完成
        let (slow_url, _h2) = spawn_server(data.clone(), 25, None);
        let v = start(&json!({ "url": slow_url, "savePath": dir.to_string_lossy(), "fileName": "resume.bin" })).unwrap();
        let id2 = v["id"].as_str().unwrap().to_string();
        // 等写了一点再暂停
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let done = manager()
                .lock()
                .unwrap()
                .find(&id2)
                .unwrap()
                .inner
                .lock()
                .unwrap()
                .bytes_done;
            if done > 0 || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let p = pause(&json!({ "id": id2 })).unwrap();
        assert_eq!(p["state"], "paused");
        let st = wait_state(
            &id2,
            &[State::Paused, State::Done, State::Failed],
            Duration::from_secs(5),
        );
        assert!(matches!(st, State::Paused | State::Done), "{st:?}");
        let r = resume(&json!({ "id": id2 })).unwrap();
        assert!(
            r["state"] == "queued" || r["state"] == "running" || r["state"] == "paused",
            "{r}"
        );
        let st = wait_state(&id2, &[State::Done, State::Failed], Duration::from_secs(20));
        assert_eq!(
            st,
            State::Done,
            "续传应完成：{:?}",
            list(&json!({})).unwrap()["tasks"]
        );
        assert_eq!(
            std::fs::read(dir.join("resume.bin")).unwrap(),
            data,
            "续传文件字节必须与源一致"
        );

        // 3) 取消 → 撤销 → 继续 → 完成（慢速大文件，保证取消时还没下完）
        let big: Vec<u8> = (0..800_000).map(|i| (i % 249) as u8).collect();
        let (slow2, _h3) = spawn_server(big.clone(), 20, None);
        let v = start(
            &json!({ "url": slow2, "savePath": dir.to_string_lossy(), "fileName": "undo.bin" }),
        )
        .unwrap();
        let id3 = v["id"].as_str().unwrap().to_string();
        std::thread::sleep(Duration::from_millis(150));
        let c = cancel(&json!({ "id": id3 })).unwrap();
        assert_eq!(c["state"], "cancelled");
        assert!(c["undoRemainingMs"].as_u64().unwrap() > 0);
        let u = undo(&json!({ "id": id3 })).unwrap();
        assert_eq!(u["state"], "paused");
        resume(&json!({ "id": id3 })).unwrap();
        let st = wait_state(&id3, &[State::Done, State::Failed], Duration::from_secs(30));
        assert_eq!(st, State::Done, "撤销后继续应完成");
        assert_eq!(std::fs::read(dir.join("undo.bin")).unwrap(), big);

        // 4) 服务器中途断开（保存半截文件）→ Failed → resume 续传补齐
        let (short_url, _h4) = spawn_server(data.clone(), 1, Some(70_000));
        let v = start(&json!({ "url": short_url, "savePath": dir.to_string_lossy(), "fileName": "short.bin" })).unwrap();
        let id4 = v["id"].as_str().unwrap().to_string();
        // 第一次连接只给 70000 字节就 EOF（Content-Length 也是 70000），视为完成 70000；
        // 再用 resume 不应报错（已 Done）。这条主要验证短响应不挂死。
        let st = wait_state(&id4, &[State::Done, State::Failed], Duration::from_secs(10));
        assert!(matches!(st, State::Done | State::Failed), "{st:?}");

        drop(handle);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
