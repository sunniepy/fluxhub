//! S3-E 门禁：脚本插件宿主（QuickJS sandbox）。
//!
//! 验收的是**约束**，不是「能跑 JS」：
//! - 声明过的动作才允许处理（未声明 → `E_SCRIPT_NOT_ALLOWED`）；
//! - 无限循环必须被中断（`E_SCRIPT_TIMEOUT`），不能拖死宿主；
//! - 内存超限报 `E_SCRIPT_OOM`；
//! - 语法错/未定义 onAction 都是**错误值**，不 panic；
//! - 脚本之间不共享全局状态（每次调用新 Runtime）。
use fluxhub::kernel::script::{ScriptError, ScriptHost, ScriptLimits, ScriptPlugin};
use std::time::{Duration, Instant};

fn host() -> ScriptHost {
    ScriptHost::new(ScriptLimits {
        memory_bytes: 4 * 1024 * 1024,
        stack_bytes: 256 * 1024,
        timeout: Duration::from_millis(150),
    })
}

fn plugin(src: &str, allowed: &[&str]) -> ScriptPlugin {
    ScriptPlugin::new("com.acme.script.demo", src, allowed)
}

#[test]
fn script_handles_declared_action_and_returns_value() {
    let src = r#"
      globalThis.onAction = function (action, payload) {
        log("got " + action);
        return "handled:" + payload;
      };
    "#;
    let p = plugin(src, &["x.acme.script.demo.ping"]);
    let out = host()
        .call(&p, "x.acme.script.demo.ping", "42")
        .expect("call");
    assert_eq!(out.value.as_deref(), Some("handled:42"));
    assert_eq!(out.logs, vec!["got x.acme.script.demo.ping".to_string()]);
}

#[test]
fn undeclared_action_is_rejected_before_running() {
    // 脚本本身"什么都能干"，但白名单先一步拦住：这是防伪造动作的唯一把门处。
    let src = r#"globalThis.onAction = function () { return "pwned"; };"#;
    let p = plugin(src, &["x.acme.script.demo.ping"]);
    let err = host().call(&p, "confirm", "{}").expect_err("must reject");
    assert_eq!(err, ScriptError::NotAllowed("confirm".into()));
}

#[test]
fn infinite_loop_is_interrupted_not_hung() {
    let src = r#"globalThis.onAction = function () { while (true) {} };"#;
    let p = plugin(src, &["x.acme.script.demo.spin"]);
    let t0 = Instant::now();
    let err = host()
        .call(&p, "x.acme.script.demo.spin", "{}")
        .expect_err("timeout");
    let took = t0.elapsed();
    assert_eq!(
        err,
        ScriptError::Timeout,
        "无限循环必须报超时，而不是返回某个值"
    );
    assert!(
        took < Duration::from_millis(2_000),
        "中断要真的生效，实测 {took:?}"
    );
}

#[test]
fn memory_limit_is_enforced() {
    // 一次分配 1MB 的块，4MB 上限下第 5 次就会撞墙（小对象循环会先被 GC 拖成超时，
    // 那样验的是超时而不是内存上限）。
    let src = r#"
      globalThis.onAction = function () {
        var keep = [];
        for (var i = 0; i < 500000; i++) keep.push({ i: i, s: "chunk-" + i });
        return "done";
      };
    "#;
    let p = plugin(src, &["x.acme.script.demo.hog"]);
    let h = ScriptHost::new(ScriptLimits {
        memory_bytes: 1024 * 1024,
        stack_bytes: 256 * 1024,
        timeout: Duration::from_millis(2_000),
    });
    let err = h.call(&p, "x.acme.script.demo.hog", "{}").expect_err("oom");
    assert_eq!(
        err,
        ScriptError::OutOfMemory,
        "1MB 上限下分配几十万对象必须报 OOM"
    );
}

#[test]
fn syntax_error_is_a_value_not_a_panic() {
    let p = plugin(
        "globalThis.onAction = function ( { ",
        &["x.acme.script.demo.ping"],
    );
    match host().call(&p, "x.acme.script.demo.ping", "{}") {
        Err(ScriptError::Compile(m)) => assert!(!m.is_empty()),
        other => panic!("语法错必须报 Compile，got {other:?}"),
    }
}

#[test]
fn missing_handler_is_reported() {
    let p = plugin(
        "globalThis.somethingElse = 1;",
        &["x.acme.script.demo.ping"],
    );
    assert_eq!(
        host()
            .call(&p, "x.acme.script.demo.ping", "{}")
            .unwrap_err(),
        ScriptError::NoHandler
    );
}

#[test]
fn runtime_exception_is_caught() {
    let src = r#"globalThis.onAction = function () { throw new Error("boom"); };"#;
    let p = plugin(src, &["x.acme.script.demo.ping"]);
    match host().call(&p, "x.acme.script.demo.ping", "{}") {
        Err(ScriptError::Runtime(m)) => assert!(m.contains("boom"), "错误信息要能定位: {m}"),
        other => panic!("异常必须报 Runtime，got {other:?}"),
    }
}

#[test]
fn no_ambient_io_entry_points() {
    // 宿主不注册 loader：require / process / 文件 API 都不存在。
    let src = r#"
      globalThis.onAction = function () {
        return [typeof require, typeof process, typeof Deno, typeof fetch].join(",");
      };
    "#;
    let p = plugin(src, &["x.acme.script.demo.probe"]);
    let out = host()
        .call(&p, "x.acme.script.demo.probe", "{}")
        .expect("call");
    assert_eq!(
        out.value.as_deref(),
        Some("undefined,undefined,undefined,undefined"),
        "沙箱里不该出现任何 IO 入口"
    );
}

#[test]
fn globals_do_not_leak_between_calls() {
    let src = r#"
      globalThis.onAction = function () {
        if (typeof globalThis.counter === "undefined") globalThis.counter = 0;
        globalThis.counter++;
        return String(globalThis.counter);
      };
    "#;
    let p = plugin(src, &["x.acme.script.demo.ping"]);
    let h = host();
    let a = h.call(&p, "x.acme.script.demo.ping", "{}").expect("1");
    let b = h.call(&p, "x.acme.script.demo.ping", "{}").expect("2");
    assert_eq!(a.value.as_deref(), Some("1"));
    assert_eq!(
        b.value.as_deref(),
        Some("1"),
        "每次调用都是新 Runtime，全局状态不得跨调用残留"
    );
}

#[test]
fn bundle_reports_its_limits() {
    let l = ScriptLimits::default();
    assert!(l.memory_bytes >= 1024 * 1024);
    assert!(l.timeout <= Duration::from_millis(500));
    assert_eq!(host().limits().memory_bytes, 4 * 1024 * 1024);
}
