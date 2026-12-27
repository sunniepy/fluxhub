//! FluxHub 内核 + 12 项常用插件（O8 首批，规格 v0.6 §8.2）。
//!
//! D0「一切可插件化」：内核只保留 7 项无法插拔能力，其余经 Manifest
//! `contributes` + Slot 注入。唯一书面例外：输入来源抢占链（K-008）。
pub mod kernel;
pub mod plugins;
pub mod seam;
pub mod shell;

pub use kernel::*;

/// 写日志失败不能变成 panic。
///
/// `eprintln!` 在 stderr 不可写时 panic：`fluxhub_ui 2>&1 | head -1`（head 退出后
/// 管道断开，os error 32）、启动器把 stderr 关掉，都会触发。而崩溃钩子会把这个
/// panic 记成一次「内部错误」，下次启动就弹「上次没有正常退出」——一条纯属自我
/// 制造的假告警（2026-12-10 真机截图里就是这么弹出来的）。
///
/// `elog!` 与 `eprintln!` 用法完全一致，只是把写失败静默丢弃；同时**再写一份到
/// `<state_dir>/boot.log`**。桌面图标启动时 stderr 没有任何去处（Peony 不接管、
/// 也没终端），那一份文件是唯一能事后回溯「这次启动走到哪一步」的东西——
/// 2026-12-10 排查「双击黑屏」时，就是因为没有它，只能靠 kysec.log 和截图倒推。
#[macro_export]
macro_rules! elog {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let line = format!($($arg)*);
        let _ = writeln!(std::io::stderr(), "{line}");
        $crate::logfile::append(&line);
    }};
}

/// 只落盘一行到 `boot.log`（不带 stderr、不带 `[tag]` 前缀）。
///
/// 与 `elog!` 的文件端共用一个 sink；供只需要留痕、不需要回显到 stderr 的调用点
/// （如播放器状态切换）使用。写失败静默忽略，绝不让日志变成 panic。
pub fn log(line: &str) {
    logfile::append(line);
}

/// `elog!` 的文件端：`<state_dir>/boot.log`，追加写，超过 1MiB 轮转成 `boot.log.1`。
///
/// 只管写，不解析、不脱敏（内容是启动分段与错误信息，不含用户数据）；
/// 打不开就静默降级成「只有 stderr」，任何失败都不向上传播。
pub mod logfile {
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};

    const MAX_BYTES: u64 = 1 << 20;

    static SINK: OnceLock<Mutex<Option<File>>> = OnceLock::new();

    fn path() -> Option<PathBuf> {
        Some(crate::shell::crash::state_dir().join("boot.log"))
    }

    fn open() -> Option<File> {
        let path = path()?;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::metadata(&path)
            .map(|m| m.len() > MAX_BYTES)
            .unwrap_or(false)
        {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()
    }

    /// 追加一行。首次调用时顺带写一条会话分隔，便于在一份文件里区分多次启动。
    pub fn append(line: &str) {
        let sink = SINK.get_or_init(|| {
            let mut file = open();
            if let Some(f) = file.as_mut() {
                let _ = writeln!(f, "\n===== fluxhub start pid={} =====", std::process::id());
            }
            Mutex::new(file)
        });
        if let Ok(mut guard) = sink.lock() {
            if let Some(f) = guard.as_mut() {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}
