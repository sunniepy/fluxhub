//! 崩溃上报门禁（S11 收口项 C）。
//!
//! 锁的是「崩溃之后用户还能看到什么、我们还能拿到什么」这几条不能退的不变量：
//! 记录必须能落盘并原样读回、坏文件不能变成 panic、信号记录必须靠心跳补齐、
//! 同一次故障不能反复弹、history 不能无限长、提示文案不能为空。
//!
//! 不装钩子、不发信号——那部分只能在真机上验（见 docs/crash-report.md 的验收段）。

use fluxhub::shell::crash::{
    self, age_text, boot_notice, clear_clean_exit, file_name, has_clean_exit, history_dir,
    history_records, mark_clean_exit, notice_payload, parse_file_name, pending_dir,
    promote_pending, redact, rotate, scan_pending, session_dir, signal_name, signature, summary,
    write_pending, write_session, CommandRing, CrashKind, CrashRecord, SessionSnap,
    DEDUPE_WINDOW_MS, KEEP_RECORDS, RING_CAP, SCHEMA_VERSION, SIGNALS,
};
use std::path::{Path, PathBuf};

const NOW: u64 = 1_790_000_000_000;

fn tmp(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("fluxhub-crash-gate-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

fn signal_record(ms: u64) -> CrashRecord {
    let mut r = CrashRecord::new(CrashKind::Signal, ms, 4242);
    r.signal = Some(11);
    r.signal_name = Some("SIGSEGV".into());
    r.message = "段错误".into();
    r.location = "src-tauri/src/shell/webview.rs:120:9".into();
    r.version = "0.6.0".into();
    r
}

fn session(theme: &str, cmds: &[&str]) -> SessionSnap {
    SessionSnap {
        pid: 4242,
        version: "0.6.0".into(),
        theme: theme.into(),
        started_at_ms: NOW - 90_000,
        last_commands: cmds.iter().map(|s| s.to_string()).collect(),
    }
}

// ── 契约：记录本身 ─────────────────────────────────────────────────────

#[test]
fn record_roundtrips_through_disk_without_losing_fields() {
    let dir = tmp("roundtrip");
    let record = signal_record(NOW);
    let path = write_pending(&dir, &record).expect("写 pending");
    assert!(path.exists());

    let back = crash::read_record(&path).expect("读回");
    assert_eq!(back.schema_version, SCHEMA_VERSION);
    assert_eq!(back.kind, "signal");
    assert_eq!(back.signal, Some(11));
    assert_eq!(back.signal_name.as_deref(), Some("SIGSEGV"));
    assert_eq!(back.pid, 4242);
    assert_eq!(
        back.location, "webview.rs:120:9",
        "读回时位置只保留文件名（脱敏）"
    );
    assert!(path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .ends_with(".json"));
}

#[test]
fn corrupt_or_future_records_are_rejected_not_panicked() {
    let dir = tmp("corrupt");
    let pending = pending_dir(&dir);
    std::fs::create_dir_all(&pending).unwrap();

    // 1) 半截 JSON：崩溃场景的常态（写盘被打断）。
    std::fs::write(
        pending.join("crash-0000000000001-9.json"),
        b"{\"schema_version\":1,",
    )
    .unwrap();
    // 2) 未来版本：不猜字段含义。
    let mut future = signal_record(NOW);
    future.schema_version = SCHEMA_VERSION + 1;
    std::fs::write(
        pending.join("crash-0000000000002-9.json"),
        serde_json::to_vec(&future).unwrap(),
    )
    .unwrap();
    // 3) 空文件。
    std::fs::write(pending.join("crash-0000000000003-9.json"), b"").unwrap();

    assert!(scan_pending(&dir).is_empty(), "坏记录不能进入上报路径");
    // 坏文件不删，改名留线索。
    let left: Vec<String> = std::fs::read_dir(&pending)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        left.iter().filter(|n| n.ends_with(".corrupt")).count(),
        3,
        "{left:?}"
    );
}

#[test]
fn only_fatal_signals_are_hooked() {
    // SIGINT(2)/SIGTERM(15) 是正常关闭信号，接了会把「用户关窗」误报成崩溃。
    assert_eq!(SIGNALS.len(), 4);
    for (sig, name) in SIGNALS {
        assert!(
            ![2, 15, 1].contains(&sig),
            "{name} 是退出信号，不能当崩溃上报"
        );
        assert_eq!(signal_name(sig), name);
        assert!(name.starts_with("SIG"));
    }
    assert_eq!(signal_name(9), "SIG9", "未知信号要能降级不能 panic");
}

// ── 脱敏 ───────────────────────────────────────────────────────────────

#[test]
fn report_text_never_leaks_home_directory() {
    let text = "open /home/amy/私人影库/复仇者联盟.mkv failed; cwd=/home/amy/FluxHub";
    let out = redact(text);
    assert!(!out.contains("/home/amy"), "泄漏了 home 目录：{out}");
    assert!(
        out.contains("复仇者联盟.mkv"),
        "文件名应保留以便定位：{out}"
    );
    assert!(out.chars().count() <= crash::MAX_TEXT + 1);
}

#[test]
fn command_labels_are_redacted_too() {
    // 命令参数里最可能夹带路径，标签必须一起洗。
    let mut ring = CommandRing::default();
    ring.push("play_open(path,/home/amy/a.mkv)");
    let labels = ring.snapshot();
    assert!(!labels[0].contains("/home/amy"), "{labels:?}");
}

#[test]
fn records_are_redacted_again_when_read_back() {
    // 写盘侧已经洗过，但文件可能来自旧版本/手工构造：读的这条出口必须再洗一次。
    let dir = tmp("read-redact");
    let pending = pending_dir(&dir);
    std::fs::create_dir_all(&pending).unwrap();
    let raw = format!(
        r#"{{"schema_version":1,"kind":"panic","occurred_at_ms":{NOW},"pid":1,
            "message":"open /home/amy/私人影库/a.mkv failed",
            "location":"/home/amy/FluxHub/src-tauri/src/shell/flux_field.rs:412:9",
            "last_commands":["play_open(/home/amy/a.mkv)"]}}"#
    );
    std::fs::write(pending.join(file_name(NOW, 1)), raw).unwrap();

    let records = scan_pending(&dir);
    assert_eq!(records.len(), 1);
    let record = &records[0].1;
    assert!(!record.message.contains("/home/amy"), "{}", record.message);
    assert!(
        record.message.contains("a.mkv"),
        "文件名要留着定位：{}",
        record.message
    );
    assert_eq!(record.location, "flux_field.rs:412:9");
    assert!(
        !record.last_commands[0].contains("/home/amy"),
        "{:?}",
        record.last_commands
    );
}

// ── 命令环 ─────────────────────────────────────────────────────────────

#[test]
fn ring_keeps_only_the_last_twenty_and_folds_repeats() {
    let mut ring = CommandRing::default();
    for i in 0..5 {
        ring.push(&format!("focus_move({i})"));
    }
    for _ in 0..7 {
        ring.push("theme_switch");
    }
    let labels = ring.snapshot();
    assert_eq!(labels.last().unwrap(), "theme_switch ×7", "连续重复要折叠");
    assert_eq!(ring.len(), 6, "5 条移动 + 1 条折叠后的主题切换");

    for i in 0..50 {
        ring.push(&format!("cmd{i}"));
    }
    assert_eq!(ring.len(), RING_CAP);
    let labels = ring.snapshot();
    assert_eq!(labels.last().unwrap(), "cmd49", "最新的必须在最后");
    assert!(
        !labels.iter().any(|l| l.contains("focus_move")),
        "旧条目应被挤掉"
    );
}

// ── 名字 / 轮转 ────────────────────────────────────────────────────────

#[test]
fn file_names_are_zero_padded_so_lexical_order_is_time_order() {
    let a = file_name(NOW, 1);
    let b = file_name(NOW + 1, 1);
    assert!(a < b);
    assert_eq!(parse_file_name(&a), Some((NOW, 1)));
    assert_eq!(
        parse_file_name("crash-179000000000-1.json"),
        None,
        "位数不足要拒绝"
    );
}

#[test]
fn rotation_keeps_newest_and_drops_nameless_junk_first() {
    let mut names: Vec<String> = (0..12).map(|i| file_name(NOW + i, 7)).collect();
    names.push("crash-garbage.json".into());
    let (kept, removed) = rotate(&names, KEEP_RECORDS);
    assert_eq!(kept.len(), KEEP_RECORDS);
    assert_eq!(kept[0], file_name(NOW + 11, 7), "最新的排最前");
    assert!(
        removed.contains(&"crash-garbage.json".to_string()),
        "认不出名字的先删"
    );
    assert_eq!(kept.len() + removed.len(), names.len());
}

#[test]
fn history_never_grows_past_the_cap() {
    let dir = tmp("history-cap");
    for i in 0..15 {
        write_pending(&dir, &signal_record(NOW + i)).ok();
    }
    let (newest, _) = promote_pending(&dir, KEEP_RECORDS).expect("应有记录");
    assert_eq!(newest.occurred_at_ms, NOW + 14, "返回的必须是最近一条");
    assert!(scan_pending(&dir).is_empty(), "pending 必须被搬空");
    assert_eq!(history_records(&dir).len(), KEEP_RECORDS);
}

// ── 启动合并 ───────────────────────────────────────────────────────────

#[test]
fn signal_record_is_completed_by_the_session_heartbeat() {
    let dir = tmp("merge");
    // 上次运行的心跳：主题 C、最近 3 条命令。
    write_session(
        &dir,
        &session("C", &["theme_switch", "focus_move", "play_open"]),
    )
    .unwrap();
    // 信号路径写出的残缺记录（occurred_at_ms = 0，由 mtime 回填）。
    let mut partial = CrashRecord::new(CrashKind::Signal, 0, 4242);
    partial.signal = Some(11);
    partial.signal_name = Some("SIGSEGV".into());
    partial.version = "0.6.0".into();
    write_pending(&dir, &partial).unwrap();

    let (record, report, _) = boot_notice(&dir, NOW).expect("应识别出上次崩溃");
    assert_eq!(record.kind, "signal");
    assert_eq!(record.theme, "C", "主题要从心跳补回来");
    assert_eq!(record.last_commands.len(), 3, "命令要从心跳补回来");
    assert!(
        record.occurred_at_ms > 0,
        "occurred_at_ms 必须由 mtime 回填"
    );
    assert!(
        report.exists(),
        "报告应落在 history 里：{}",
        report.display()
    );
    assert_eq!(report.parent().unwrap(), history_dir(&dir));
    // 认过账了，再启动一次不能再弹。
    assert!(
        boot_notice(&dir, NOW + 1).is_none(),
        "同一次崩溃不能重复提示"
    );
}

#[test]
fn missing_record_still_detects_an_unclean_exit_once() {
    let dir = tmp("unclean");
    write_session(&dir, &session("A", &["bridge_ready"])).unwrap();
    let (record, _, _) = boot_notice(&dir, NOW).expect("有被强杀的迹象");
    assert_eq!(record.kind, "unclean_exit");
    assert_eq!(record.version, "0.6.0");
    assert!(boot_notice(&dir, NOW + 1).is_none(), "只报一次");
}

#[test]
fn clean_exit_suppresses_the_notice() {
    let dir = tmp("clean");
    write_session(&dir, &session("B", &[])).unwrap();
    mark_clean_exit(&dir);
    assert!(has_clean_exit(&dir));
    assert!(boot_notice(&dir, NOW).is_none(), "正常关闭不该报崩溃");

    // 新一次启动会先清标记；清完就又能识别异常退出了（这里是同一个目录）。
    clear_clean_exit(&dir);
    write_session(&dir, &session("B", &[])).unwrap();
    assert!(boot_notice(&dir, NOW).is_some());
}

// ── 提示文案 / 事件载荷 ────────────────────────────────────────────────

#[test]
fn summary_reads_like_a_sentence_and_carries_version() {
    let record = signal_record(NOW - 3 * 60_000);
    let text = summary(&record, NOW);
    assert!(text.contains("SIGSEGV"), "{text}");
    assert!(text.contains("v0.6.0"), "{text}");
    assert!(text.contains("3 分钟前"), "{text}");
    assert_eq!(age_text(NOW, NOW), "刚刚");
    assert_eq!(age_text(NOW, NOW - 3 * 3600_000), "3 小时前");
    assert_eq!(age_text(NOW, NOW - 2 * 86_400_000), "2 天前");
}

#[test]
fn notice_payload_is_a_native_event_without_absolute_paths() {
    let record = signal_record(NOW - 60_000);
    let payload = notice_payload(
        &record,
        Path::new("/home/amy/.local/state/fluxhub/crash/history/crash-1-1.json"),
        2,
        NOW,
    );
    assert_eq!(payload["topic"], "crash.notice");
    let body = &payload["payload"];
    assert!(body["summary"].as_str().unwrap().contains("SIGSEGV"));
    assert_eq!(body["signal"], "SIGSEGV");
    assert_eq!(body["similar"], 2);
    let report = body["report"].as_str().unwrap();
    assert!(
        !report.contains('/'),
        "报告只给文件名，别把 home 目录推给界面：{report}"
    );
    assert!(report.starts_with("crash-"));
}

#[test]
fn identical_failures_share_a_signature_and_count_together() {
    let a = signal_record(NOW);
    let mut b = signal_record(NOW + 1000);
    b.pid = 999; // 不同进程
    let mut c = signal_record(NOW + 2000);
    c.message = "另一处段错误".into(); // 不同原因

    let sig = signature(&a);
    assert_eq!(sig, signature(&b), "同信号同位置应视为同一次故障");
    assert_ne!(sig, signature(&c));

    let records = [a, b, c];
    assert_eq!(
        crash::count_similar(&records, &sig, NOW + 3000, DEDUPE_WINDOW_MS),
        2
    );
    assert_eq!(
        crash::count_similar(
            &records,
            &sig,
            NOW + DEDUPE_WINDOW_MS + 10_000,
            DEDUPE_WINDOW_MS
        ),
        0,
        "超过窗口不再算同一批"
    );
}

#[test]
fn session_directory_is_created_lazily_and_state_root_is_stable() {
    let dir = tmp("dirs");
    assert_eq!(session_dir(&dir), dir.join("session"));
    assert!(!session_dir(&dir).exists(), "只算路径不该建目录");
    write_session(&dir, &session("A", &[])).unwrap();
    assert!(session_dir(&dir).join("current.json").exists());
    let root = crash::state_dir();
    assert!(
        root.ends_with("fluxhub"),
        "状态根目录应叫 fluxhub：{}",
        root.display()
    );
}

/// 日志写失败**不是**崩溃：`eprintln!` 在 stderr 断开时 panic，崩溃钩子若照单
/// 全收，用户下次启动就会看到「上次没有正常退出 · 内部断言失败」——一条纯假告警。
/// 2026-12-10 在真机上就是以 `fluxhub_ui 2>&1 | head -1` 复现的（os error 32）。
#[test]
fn logging_failure_panic_is_not_a_crash() {
    use fluxhub::shell::crash_hook::is_logging_panic;

    assert!(is_logging_panic(
        "failed printing to stderr: Broken pipe (os error 32)"
    ));
    assert!(is_logging_panic(
        "failed printing to stdout: Bad file descriptor (os error 9)"
    ));
    // 真崩溃不能被误判成「日志问题」而丢掉记录。
    for real in [
        "assertion `left == right` failed",
        "called `Option::unwrap()` on a `None` value",
        "index out of bounds: the len is 3 but the index is 5",
    ] {
        assert!(!is_logging_panic(real), "真崩溃被误判成日志失败：{real}");
    }
}

/// 启动路径上的日志必须走 `elog!`（写失败静默），不许再用 `eprintln!`/`println!`。
/// 这条是上一条的正面要求：光在钩子里过滤等于「先制造 panic 再假装没发生」。
#[test]
fn startup_logging_never_panics_on_closed_pipes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("读源码目录").flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            // CLI（`fluxhub`）的 stdout 就是它的输出协议（`REPORT xxx=`），
            // 写不出去就该失败退出，属于另一种契约，不在这条门禁的范围内。
            if path.file_name().and_then(|n| n.to_str()) == Some("fluxhub.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            for needle in ["eprintln!(", "println!("] {
                if text.contains(needle) {
                    offenders.push(format!("{}: {needle}", path.display()));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "这些位置还在用会 panic 的打印宏，请改成 crate::elog! / fluxhub::elog!：\n{}",
        offenders.join("\n")
    );
}

/// 日志必须有一份能事后看的副本：桌面图标启动时 stderr 没有任何去处。
///
/// 2026-12-10 排查「双击黑屏」时，Peony 拉起的进程既没有终端也没有日志重定向，
/// 出问题只能靠 `kysec.log` 与截图倒推。`elog!` 因此要同时写
/// `<state_dir>/boot.log`；这条锁接线本身（文件端是否真被调用、是否与崩溃报告
/// 同目录、是否有轮转），具体格式不锁。
#[test]
fn elog_keeps_a_boot_log_for_launches_without_a_terminal() {
    let lib = std::fs::read_to_string("src/lib.rs").expect("读不到 src/lib.rs");
    assert!(
        lib.contains("$crate::logfile::append(&line)"),
        "elog! 必须同时写文件，否则桌面启动失败时一行证据都没有"
    );
    assert!(
        lib.contains("boot.log"),
        "文件端要落在 <state_dir>/boot.log，和崩溃报告放在一起"
    );
    assert!(
        lib.contains("crate::shell::crash::state_dir()"),
        "日志目录要复用 crash::state_dir()，别再编一套路径规则（有 FLUXHUB_STATE_DIR / XDG_STATE_HOME 两档覆盖）"
    );
    assert!(
        lib.contains("MAX_BYTES"),
        "要有大小上限与轮转，否则长期使用会无限增长"
    );
}
