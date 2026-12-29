//! 下载引擎公共任务层（Windows 壳侧）：`fluxdown`、`gallery_dl` 与 `download` 共用的任务生命周期。
//!
//! 三个模块都只是「探引擎 / 校验 → 建任务 → 起子进程或线程干活 → 取消 / 列表 / 移除」，差别在
//! 引擎解析、参数与进度来源；任务注册表、状态机、JSON 序列化与进程树终止完全同构，放这里唯一一份。
//! 直链下载（`download`）另外用到 `Paused` 状态、暂停标志、撤销窗口（`graveyard` / `undo_deadline`）
//! 与速度采样，这些字段在共享结构里取并集，其它引擎保持零值不用。
//!
//! - 每个模块各自持有 `static MGR: OnceLock<Mutex<Hub>>` 与一份 [`Engine`] 描述：序号前缀
//!   （`fx-` / `gd-` / `dl-`）、默认目录、日志与错误串前缀因此天然隔离，不存在跨引擎共享单例；
//! - 不收 `probe` / `start` 的 JSON 形状，也不收 worker：引擎能不能用、参数怎么拼仍归模块；
//! - 仅 `fluxdown` / `gallery_dl` 走 [`cancel`] 的通用路径（置取消位、置状态 → 取 pid →
//!   **释放管理器锁** → `kill_pid`）；`download` 的取消要保留半截文件 5s 可撤销，在模块里自己实现。

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::process::Stdio;

use crate::util::now_ms;
#[cfg(windows)]
use crate::util::CREATE_NO_WINDOW;

/// 引擎静态元数据：区分日志/错误串前缀与任务 id 命名空间。
#[derive(Debug, Clone, Copy)]
pub struct Engine {
    /// 引擎标识：`"fluxdown"` / `"gallery-dl"` / `"download"`（管理器锁错误串与日志前缀）。
    pub engine: &'static str,
    /// `task_json` 的 `engine` 字段（前端引擎路由名：`fluxdown` / `gallery-dl` / `direct`）。
    /// 直链的日志前缀叫 `download`，但前端面板里它叫 `direct`，所以单独一个字段。
    pub json_engine: &'static str,
    /// 插件 id：写进 `task_json` 的 `pluginId`。
    pub plugin_id: &'static str,
    /// 任务 id 前缀：`"fx"` / `"gd"` / `"dl"`（线程名也沿用它）。
    pub id_prefix: &'static str,
    /// 命令名前缀：`"fluxdown"` / `"gallerydl"` / `"download"`（`_start` / `_cancel` / `_remove` 的错误串）。
    pub command: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    /// 仅 `download` 用：暂停（保留已落盘的半截文件，继续时 Range 续传）。
    Paused,
    Done,
    Failed,
    Cancelled,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Running => "running",
            State::Paused => "paused",
            State::Done => "done",
            State::Failed => "failed",
            State::Cancelled => "cancelled",
        }
    }
}

/// 任务可变状态（三引擎字段的并集）：fluxdown / download 写 bytes/speed（download 还写 percent），
/// gallery-dl 写 tail；未用到的字段保持零值，`task_json` 输出口径与合并前一致。
pub struct TaskInner {
    pub state: State,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub percent: f32,
    pub speed_bps: u64,
    pub error: Option<String>,
    pub tail: Vec<String>,
    pub created_ms: u64,
    pub updated_ms: u64,
}

pub struct Task {
    pub id: String,
    pub url: String,
    pub file_name: String,
    /// fluxdown / download 是落盘文件路径，gallery-dl 是目标目录；`task_json` 里都进 `savePath`。
    pub save_path: PathBuf,
    pub pid: Mutex<Option<u32>>,
    pub cancel: AtomicBool,
    /// 仅 `download` 用：暂停标志（worker 每块检查）。
    pub pause: AtomicBool,
    /// 仅 `download` 用：worker 是否仍在跑（暂停/撤销/继续前等旧线程退出）。
    pub worker: AtomicBool,
    /// 仅 `download` 用：取消撤销截止时刻（进入 5s 撤销窗口时写）；`None` = 不在窗口内。
    pub undo_deadline: Mutex<Option<Instant>>,
    /// 仅 `download` 用：速度采样 `(上次时刻, 上次字节数)`。
    pub sample: Mutex<(Instant, u64)>,
    pub inner: Mutex<TaskInner>,
}

impl Task {
    /// 新建 `Queued` 任务；`created_ms` 与 `updated_ms` 取同一时刻。
    pub fn new(id: String, url: String, file_name: String, save_path: PathBuf) -> Arc<Self> {
        let created = now_ms();
        Arc::new(Task {
            id,
            url,
            file_name,
            save_path,
            pid: Mutex::new(None),
            cancel: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            worker: AtomicBool::new(false),
            undo_deadline: Mutex::new(None),
            sample: Mutex::new((Instant::now(), 0)),
            inner: Mutex::new(TaskInner {
                state: State::Queued,
                bytes_done: 0,
                bytes_total: 0,
                percent: 0.0,
                speed_bps: 0,
                error: None,
                tail: Vec::new(),
                created_ms: created,
                updated_ms: created,
            }),
        })
    }

    /// 置状态并同时刷新 `updated_ms`（`download` 的状态机用它；fluxdown / gallery-dl 仍直接写 `inner`）。
    pub fn set_state(&self, s: State) {
        if let Ok(mut g) = self.inner.lock() {
            g.state = s;
            g.updated_ms = now_ms();
        }
    }

    /// 读当前状态（状态锁污染时退回 `Failed`）。
    pub fn state(&self) -> State {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).state
    }

    /// 设置 / 清除错误串。
    pub fn set_error(&self, e: Option<String>) {
        if let Ok(mut g) = self.inner.lock() {
            g.error = e;
        }
    }
}

/// 单个引擎的任务注册表；由模块各自的 `OnceLock<Mutex<Hub>>` 持有。
pub struct Hub {
    pub tasks: Vec<Arc<Task>>,
    /// 已取消任务的撤销窗口队列（仅 `download` 用；与 `tasks` 里 state=Cancelled 的条目对应）。
    pub graveyard: VecDeque<(String, Instant)>,
    seq: u64,
    pub dir: PathBuf,
}

impl Hub {
    pub fn new(dir: PathBuf) -> Self {
        Hub {
            tasks: Vec::new(),
            graveyard: VecDeque::new(),
            seq: 0,
            dir,
        }
    }

    /// 分配下一个任务 id：`{prefix}-{:04}`，只增不回退（移除任务后不复用）。
    pub fn next_id(&mut self, eng: &Engine) -> String {
        self.seq += 1;
        format!("{}-{:04}", eng.id_prefix, self.seq)
    }

    /// 任务入表（`Task::new` 之后调用）。
    pub fn insert(&mut self, task: Arc<Task>) {
        self.tasks.push(task);
    }

    /// 按 id 找任务（`download` 的暂停/继续/撤销与测试用）。
    pub fn find(&self, id: &str) -> Option<&Arc<Task>> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// 当前任务占用的落盘路径（交 [`unique_save_path`] 做同名避让）。
    pub fn reserved_paths(&self) -> Vec<PathBuf> {
        self.tasks.iter().map(|t| t.save_path.clone()).collect()
    }
}

/// 落盘路径去重：磁盘已存在或已被其它任务占用时追加 `-1`、`-2`…，避免同名下载并发写同一文件或覆盖旧文件。
///
/// - 带扩展名保留扩展名（`a.mp4` → `a-1.mp4`），无扩展名直接追加（`stream-1`）；
/// - Windows 文件系统大小写不敏感，这里按小写路径比较；
/// - `reserved` 含全部任务（含已结束），任务被移除或文件被删后原路径才可复用。
pub fn unique_save_path(path: PathBuf, reserved: &[PathBuf]) -> PathBuf {
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let taken = |p: &Path| p.exists() || reserved.iter().any(|r| key(r) == key(p));
    if !taken(&path) {
        return path;
    }
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_string);
    for n in 1..10_000u32 {
        let name = match &ext {
            Some(ext) => format!("{stem}-{n}.{ext}"),
            None => format!("{stem}-{n}"),
        };
        let cand = parent.join(name);
        if !taken(&cand) {
            return cand;
        }
    }
    path
}

/// 任务的对外 JSON（15 个键，三引擎同形）。
///
/// `undoRemainingMs` 由 `Task::undo_deadline` 现算：只有 `download` 在取消后会写这个期限，
/// 其它引擎恒为 `None` → 0（与合并前一致）。
pub fn task_json(t: &Task, eng: &Engine) -> Value {
    let inner = t.inner.lock().ok();
    let (state, bytes_done, bytes_total, percent, speed_bps, error, created_ms, updated_ms) =
        match inner.as_deref() {
            Some(x) => (
                x.state,
                x.bytes_done,
                x.bytes_total,
                x.percent,
                x.speed_bps,
                x.error.clone(),
                x.created_ms,
                x.updated_ms,
            ),
            None => (
                State::Failed,
                0,
                0,
                0.0,
                0,
                Some("任务状态锁已污染".into()),
                0,
                0,
            ),
        };
    let undo_ms = t
        .undo_deadline
        .lock()
        .ok()
        .and_then(|g| *g)
        .map(|at| at.saturating_duration_since(Instant::now()).as_millis() as u64)
        .unwrap_or(0);
    json!({
        "id": t.id,
        "engine": eng.json_engine,
        "pluginId": eng.plugin_id,
        "url": t.url,
        "fileName": t.file_name,
        "savePath": t.save_path.to_string_lossy(),
        "state": state.as_str(),
        "bytesDone": bytes_done,
        "bytesTotal": bytes_total,
        "percent": percent,
        "speedBps": if state == State::Running { speed_bps } else { 0 },
        "error": error,
        "undoRemainingMs": undo_ms,
        "createdMs": created_ms,
        "updatedMs": updated_ms,
    })
}

/// 从参数里取任务 id：`{what}: 缺少任务 id`。
pub fn task_id(args: &Value, what: &str) -> Result<String, String> {
    args.get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("{what}: 缺少任务 id"))
}

/// `{command}_cancel { id }`：取消在途任务并结束进程树（半截输出由 worker 清理）。
pub fn cancel(mgr: &'static Mutex<Hub>, args: &Value, eng: &Engine) -> Result<Value, String> {
    let id = task_id(args, &format!("{}_cancel", eng.command))?;
    let hub = mgr
        .lock()
        .map_err(|_| format!("{}: 管理器锁已污染", eng.engine))?;
    let Some(task) = hub.find(&id).cloned() else {
        return Err(format!("{}_cancel: 任务不存在：{id}", eng.command));
    };
    let state = task.inner.lock().map(|g| g.state).unwrap_or(State::Failed);
    match state {
        State::Queued | State::Running => {
            task.cancel.store(true, Ordering::SeqCst);
            if let Ok(mut g) = task.inner.lock() {
                g.state = State::Cancelled;
                g.updated_ms = now_ms();
            }
            let pid = task.pid.lock().ok().and_then(|g| *g);
            drop(hub);
            if let Some(pid) = pid {
                kill_pid(pid);
            }
            fluxhub::elog!("[{}] cancel id={id}", eng.engine);
            Ok(task_json(&task, eng))
        }
        State::Cancelled => Ok(task_json(&task, eng)),
        other => Err(format!(
            "{}_cancel: 任务状态为 {}，无法取消",
            eng.command,
            other.as_str()
        )),
    }
}

/// `{command}_list {}` → `{ tasks, dir }`。
pub fn list(mgr: &'static Mutex<Hub>, eng: &Engine) -> Result<Value, String> {
    let mgr = mgr
        .lock()
        .map_err(|_| format!("{}: 管理器锁已污染", eng.engine))?;
    let tasks: Vec<Value> = mgr.tasks.iter().map(|t| task_json(t, eng)).collect();
    Ok(json!({ "tasks": tasks, "dir": mgr.dir.to_string_lossy() }))
}

/// `{command}_remove { id }`：移除已结束任务记录（不删文件）。
pub fn remove(mgr: &'static Mutex<Hub>, args: &Value, eng: &Engine) -> Result<Value, String> {
    let mut mgr = mgr
        .lock()
        .map_err(|_| format!("{}: 管理器锁已污染", eng.engine))?;
    remove_in(&mut mgr, args, eng)
}

/// [`remove`] 的「已持锁」版本：供 `download` 先 reap 掉过期的撤销窗口任务再调用。
pub fn remove_in(hub: &mut Hub, args: &Value, eng: &Engine) -> Result<Value, String> {
    let id = task_id(args, &format!("{}_remove", eng.command))?;
    let Some(pos) = hub.tasks.iter().position(|t| t.id == id) else {
        return Err(format!("{}_remove: 任务不存在：{id}", eng.command));
    };
    let state = hub.tasks[pos]
        .inner
        .lock()
        .map(|g| g.state)
        .unwrap_or(State::Failed);
    if matches!(state, State::Queued | State::Running | State::Paused) {
        return Err(format!("{}_remove: 任务仍在进行，请先取消", eng.command));
    }
    hub.tasks.remove(pos);
    Ok(json!({ "removed": id }))
}

/// 结束进程树：Windows 走 `taskkill /T /F`（无窗口），其它平台 `kill -9`。
#[cfg(windows)]
pub fn kill_pid(pid: u32) {
    let mut c = Command::new("taskkill.exe");
    c.args(["/PID", &pid.to_string(), "/T", "/F"]);
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c.creation_flags(CREATE_NO_WINDOW);
    let _ = c.status();
}

#[cfg(not(windows))]
pub fn kill_pid(pid: u32) {
    let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
}

/// 起工作线程：线程名沿用 `{prefix}-{id}`（前缀与 id 各带一次，如 `fx-fx-0001`），
/// 失败映射成 `{command}_start: 启动工作线程失败：{e}`。
pub fn spawn_worker(
    eng: &Engine,
    id: &str,
    f: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name(format!("{}-{id}", eng.id_prefix))
        .spawn(f)
        .map(|_| ())
        .map_err(|e| format!("{}_start: 启动工作线程失败：{e}", eng.command))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    const TEST_ENGINE: Engine = Engine {
        engine: "demo",
        json_engine: "demo",
        plugin_id: "com.acme.demo",
        id_prefix: "dm",
        command: "demox",
    };

    #[test]
    fn hub_ids_increase_monotonically_and_survive_removal() {
        let mut hub = Hub::new(PathBuf::from("."));
        assert_eq!(hub.next_id(&TEST_ENGINE), "dm-0001");
        assert_eq!(hub.next_id(&TEST_ENGINE), "dm-0002");
        let task = Task::new("dm-0002".into(), "u".into(), "f".into(), PathBuf::from("p"));
        hub.insert(task);
        assert_eq!(hub.tasks.len(), 1);
        hub.tasks.clear();
        assert_eq!(hub.next_id(&TEST_ENGINE), "dm-0003", "移除任务后序号不回退");
    }

    #[test]
    fn cancel_and_remove_follow_state_rules() {
        static MGR: OnceLock<Mutex<Hub>> = OnceLock::new();
        MGR.get_or_init(|| Mutex::new(Hub::new(PathBuf::from("."))));
        let id = {
            let mut hub = MGR.get().unwrap().lock().unwrap();
            let id = hub.next_id(&TEST_ENGINE);
            let task = Task::new(
                id.clone(),
                "http://h/x".into(),
                "x".into(),
                PathBuf::from("x"),
            );
            hub.insert(task);
            id
        };
        let err = remove(MGR.get().unwrap(), &json!({ "id": id }), &TEST_ENGINE).unwrap_err();
        assert!(err.starts_with("demox_remove: 任务仍在进行"), "{err}");

        let out = cancel(MGR.get().unwrap(), &json!({ "id": id }), &TEST_ENGINE).unwrap();
        assert_eq!(out["id"], id.as_str());
        assert_eq!(out["state"], "cancelled");
        assert_eq!(out["engine"], "demo");
        assert_eq!(out["pluginId"], "com.acme.demo");

        let out = remove(MGR.get().unwrap(), &json!({ "id": id }), &TEST_ENGINE).unwrap();
        assert_eq!(out["removed"], id.as_str());

        let err = cancel(MGR.get().unwrap(), &json!({ "id": id }), &TEST_ENGINE).unwrap_err();
        assert!(err.contains("任务不存在"), "{err}");
    }

    #[test]
    fn unique_save_path_avoids_existing_and_reserved_paths() {
        let dir = std::env::temp_dir().join(format!("fluxhub-uniq-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let a = dir.join("a.mp4");
        std::fs::write(&a, b"old").unwrap();
        assert_eq!(
            unique_save_path(dir.join("b.mp4"), &[]),
            dir.join("b.mp4"),
            "无冲突保持原名"
        );
        assert_eq!(
            unique_save_path(a.clone(), &[]),
            dir.join("a-1.mp4"),
            "磁盘已有同名文件时追加 -1"
        );

        // 预留路径（未落盘的在途任务）也要避开；匹配不区分大小写
        let reserved = vec![dir.join("b.mp4"), dir.join("C.MP4")];
        assert_eq!(
            unique_save_path(dir.join("b.mp4"), &reserved),
            dir.join("b-1.mp4")
        );
        assert_eq!(
            unique_save_path(dir.join("c.mp4"), &reserved),
            dir.join("c-1.mp4")
        );

        // 同时撞上已有文件与预留路径时继续递增
        std::fs::write(dir.join("a-1.mp4"), b"old").unwrap();
        let reserved2 = vec![dir.join("a.mp4")];
        assert_eq!(
            unique_save_path(a.clone(), &reserved2),
            dir.join("a-2.mp4")
        );
        assert_eq!(
            unique_save_path(dir.join("stream"), &[dir.join("stream")]),
            dir.join("stream-1"),
            "无扩展名保留无扩展名格式"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paused_task_is_active_and_undo_deadline_is_serialized() {
        // 直链下载（download）并入后新增的两处共享口径：Paused 拒删、undoRemainingMs 现算。
        let mut hub = Hub::new(PathBuf::from("."));
        let task = Task::new("dm-0001".into(), "u".into(), "f".into(), PathBuf::from("p"));
        hub.insert(task.clone());
        task.set_state(State::Paused);
        assert_eq!(task.state(), State::Paused);
        assert_eq!(task_json(&task, &TEST_ENGINE)["state"], "paused");
        assert_eq!(
            task_json(&task, &TEST_ENGINE)["undoRemainingMs"],
            0,
            "无撤销期限恒为 0"
        );
        *task.undo_deadline.lock().unwrap() =
            Some(Instant::now() + std::time::Duration::from_secs(5));
        let ms = task_json(&task, &TEST_ENGINE)["undoRemainingMs"]
            .as_u64()
            .unwrap();
        assert!(ms > 0 && ms <= 5000, "{ms}");
        let err = remove_in(&mut hub, &json!({ "id": "dm-0001" }), &TEST_ENGINE).unwrap_err();
        assert!(err.starts_with("demox_remove: 任务仍在进行"), "{err}");
    }
}
