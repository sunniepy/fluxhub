//! panic hook 的真装真崩验收（S11 收口项 C）。
//!
//! 这个文件**只有一个测试**，故意的：`install()` 是进程级一次性动作（会改写全局
//! panic hook 与 `FLUXHUB_STATE_DIR`），并行跑会互相踩。要加用例就在同一个测试里加断言。
//!
//! 信号路径不在这里验——往测试进程发 SIGSEGV 会把测试框架一起打死，
//! 那条路径在真机上用 `kill -SEGV` 验（docs/crash-report.md 有验收命令）。

use fluxhub::shell::{crash, crash_hook};

#[test]
fn panic_hook_writes_a_pending_record_with_location_and_context() {
    let dir = std::env::temp_dir().join(format!("fluxhub-crash-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("FLUXHUB_STATE_DIR", &dir);

    // install() 之后 panic hook 与信号处理器都在本进程生效。
    crash_hook::install();
    assert!(crash_hook::is_installed());
    // 记几条命令：崩溃报告要能说明「用户当时在干什么」。
    crash_hook::note_command(
        "play_open",
        &serde_json::json!({ "path": "/home/amy/secret/movie.mkv" }),
    );
    crash_hook::note_command("theme_switch", &serde_json::json!({ "theme": "C" }));

    let outcome =
        std::panic::catch_unwind(|| panic!("boom while opening /home/amy/secret/movie.mkv"));
    assert!(
        outcome.is_err(),
        "panic 必须继续向上传播（hook 不能吞掉它）"
    );

    let pending = crash::scan_pending(&dir);
    assert_eq!(pending.len(), 1, "一次 panic 只应留下一条记录");
    let record = &pending[0].1;

    assert_eq!(record.kind, "panic");
    assert!(record.message.contains("boom"), "{}", record.message);
    assert!(
        !record.message.contains("/home/amy"),
        "消息里的路径必须脱敏：{}",
        record.message
    );
    assert!(
        record.location.contains("crash_hook_gate"),
        "location 要指向真正的 panic 现场：{}",
        record.location
    );
    assert_eq!(record.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(record.theme, "C", "命令参数里的主题要进报告");
    assert_eq!(record.last_commands.len(), 2);
    assert!(
        !record.last_commands.iter().any(|c| c.contains("/home/amy")),
        "{:?}",
        record.last_commands
    );

    // 正常终止信号必须与致命信号不相交：SIGTERM 被当崩溃处理的话，
    // 每次注销会话/停服务都会在下一次启动弹一条假的「上次没有正常退出」。
    let graceful = crash_hook::graceful_signals();
    assert_eq!(graceful, vec![15, 2, 1], "SIGTERM/SIGINT/SIGHUP");
    let fatal = crash_hook::installed_signals();
    assert!(
        fatal.iter().all(|s| !graceful.contains(s)),
        "两类信号不得重叠：{fatal:?}"
    );
}
