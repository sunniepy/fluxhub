//! 双宿主等价矩阵的载体门禁（`docs/p3-windows-acceptance.md` §3）。
//!
//! 矩阵不靠截图对比，靠**两份 JSON 的 diff**：Linux 跑一次、Windows 跑一次。
//! 允许不同的只有 `scripts/selftest_diff.py` 里 `ALLOWED` 列出的六条
//! （`arch` / `os` / `platform` / `renderer` / `state_dir` / `capabilities.crash_report`），
//! 其余字段必须逐字段相同。这份测试把「JSON 形状」和「白名单」一起锁死——
//! 形状一变，diff 就失去意义，必须是有意为之。
use serde_json::Value;
use std::process::Command;

fn run() -> (Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fluxhub_selftest"))
        .output()
        .expect("跑不起 fluxhub_selftest");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "selftest 非零退出（{:?}）\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status.code()
    );
    let v: Value = serde_json::from_str(&stdout).expect("stdout 必须是单个 JSON");
    (v, stderr)
}

/// 本进程所在平台应当报出的壳。与 bin 里的编译期选择同源，但这里独立写一遍：
/// 两者不一致就说明有人把 `platform` 写成了常量字符串。
fn expected_platform() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("windows-tauri", "WebView2")
    } else {
        ("linux-webkit", "WebKitGTK")
    }
}

#[test]
fn selftest_reports_the_shared_command_semantics() {
    let (v, stderr) = run();
    let (platform, renderer) = expected_platform();

    assert_eq!(v["platform"], platform);
    assert_eq!(v["renderer"], renderer);
    assert_eq!(v["svelte"], "5");
    assert!(v["version"].as_str().is_some_and(|s| !s.is_empty()));

    // 插件扫描：数量与 id 都要有，空数组不算通过。
    assert_eq!(v["plugin_scan_all"]["ok"], true, "{stderr}");
    let ids = v["plugin_scan_all"]["ids"]
        .as_array()
        .expect("ids 必须是数组");
    assert!(!ids.is_empty(), "插件列表为空");
    assert_eq!(
        v["plugin_scan_all"]["count"].as_u64(),
        Some(ids.len() as u64)
    );

    // 未知命令：必须把名字带回来，且不能和「播放未实现」混成一句话。
    assert_eq!(v["unknown_command"]["ok"], false);
    assert_eq!(
        v["unknown_command"]["error"],
        "unknown command: no_such_cmd"
    );

    // 命中区域：四个键齐全（selftest 走共享纯函数、没有主窗口，applied 如实为 false；
    // Windows/Linux WebKit 壳入口会真正应用窗口形状，不在这里伪造）。
    let keys: Vec<&str> = v["hit_regions"]["keys"]
        .as_array()
        .expect("keys 必须是数组")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(keys, ["accepted", "applied", "input_capture", "ok"]);

    // 播放面：两个平台都未实现，必须 ok=false——「假装成功」是最坏的失败方式。
    assert_eq!(v["play_open"]["ok"], false);
    assert!(
        v["play_open"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("play_open")),
        "播放未实现的原因里要出现 play_open，实际 {:?}",
        v["play_open"]["error"]
    );

    // 命令表与 host_api 单一来源一致（三壳不许各写一份）。
    let reported: Vec<&str> = v["commands"]
        .as_array()
        .expect("commands 必须是数组")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(reported, fluxhub::shell::host_api::all_commands());
}

/// JSON 的顶层字段集合是有契约的：矩阵 diff 只认这些键。
/// 加字段要同时更新 `docs/p3-windows-acceptance.md` 的「可 diff 字段」表。
#[test]
fn selftest_json_shape_is_frozen() {
    let (v, _) = run();
    let mut got: Vec<&str> = v
        .as_object()
        .expect("顶层必须是对象")
        .keys()
        .map(String::as_str)
        .collect();
    got.sort_unstable();
    let mut want = vec![
        "arch",
        "capabilities",
        "commands",
        "hit_regions",
        "os",
        "platform",
        "play_open",
        "plugin_scan_all",
        "renderer",
        "state_dir",
        "svelte",
        "unknown_command",
        "version",
    ];
    want.sort_unstable();
    assert_eq!(
        got, want,
        "顶层字段集合变了：矩阵 diff 的口径随之变化，必须显式确认"
    );

    // 两平台允许不同的只有这四项（各自内部的 `crash_report` 也在白名单里）；
    // `arch` / `os` 同样必然不同，但它们不是「判据」，所以这里只要求非空。
    const HOST_SPECIFIC: [&str; 4] = ["platform", "renderer", "state_dir", "capabilities"];
    for key in &want {
        if HOST_SPECIFIC.contains(key) {
            continue;
        }
        assert!(
            !v[key].is_null(),
            "{key} 不能为空：它是跨平台必须一致的判据"
        );
    }
    assert!(
        v["state_dir"].as_str().is_some_and(|s| !s.is_empty()),
        "state_dir 必须是可读字符串（矩阵里它允许两平台不同，但不能空）"
    );
}

/// 同一台机器连跑两次，字节必须完全相同：矩阵 diff 依赖它。
/// 任何 HashMap 迭代顺序漏进输出，这条就会红。
#[test]
fn selftest_output_is_byte_identical_across_runs() {
    let a = Command::new(env!("CARGO_BIN_EXE_fluxhub_selftest"))
        .output()
        .expect("run 1");
    let b = Command::new(env!("CARGO_BIN_EXE_fluxhub_selftest"))
        .output()
        .expect("run 2");
    assert_eq!(
        String::from_utf8_lossy(&a.stdout),
        String::from_utf8_lossy(&b.stdout),
        "两次输出不同：有非确定性来源（哈希顺序 / 时间戳 / 路径）漏进了 JSON"
    );
}

/// 白名单必须真的能用，而不是写在文档里当摆设。
///
/// 做法：拿本机输伪造一份「Windows 侧」JSON，只改白名单内的六项 → diff 必须 PASS；
/// 再把插件数量改掉 → diff 必须 FAIL。这样两条路径都被走过一遍，
/// 不会出现「ALLOWED 早和 bin 输出脱节、真机第一跑满屏假差异」的情况。
#[test]
fn selftest_diff_whitelist_matches_the_bin_output() {
    let (linux, _) = run();
    let dir = std::env::temp_dir().join(format!("fh-selftest-diff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");

    let mut win = linux.clone();
    for (key, value) in [
        ("arch", Value::from("x86_64")),
        ("os", Value::from("windows")),
        ("platform", Value::from("windows-tauri")),
        ("renderer", Value::from("WebView2")),
        (
            "state_dir",
            Value::from(r"C:\Users\x\AppData\Local\fluxhub"),
        ),
    ] {
        win[key] = value;
    }
    win["capabilities"]["crash_report"] = Value::Bool(false);

    let left = dir.join("linux.json");
    let right = dir.join("windows.json");
    std::fs::write(&left, serde_json::to_string_pretty(&linux).unwrap()).expect("写左侧");
    std::fs::write(&right, serde_json::to_string_pretty(&win).unwrap()).expect("写右侧");

    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src-tauri 的上一级是仓库根")
        .join("scripts/selftest_diff.py");
    let diff = |l: &std::path::Path, r: &std::path::Path| -> (bool, String) {
        let out = Command::new("python3")
            .arg(&script)
            .arg(l)
            .arg(r)
            .output()
            .expect("跑不起 python3 scripts/selftest_diff.py");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };

    let (ok, log) = diff(&left, &right);
    assert!(
        ok,
        "只差白名单六项却判了 FAIL——白名单与 bin 输出形状脱节了：\n{log}"
    );

    // 反向：插件数量是真判据，动了就必须红。
    let mut bad = win.clone();
    let count = bad["plugin_scan_all"]["count"]
        .as_u64()
        .expect("count 是数字");
    bad["plugin_scan_all"]["count"] = Value::from(count.saturating_sub(1));
    let bad_path = dir.join("windows-bad.json");
    std::fs::write(&bad_path, serde_json::to_string_pretty(&bad).unwrap()).expect("写坏样本");
    let (ok, log) = diff(&left, &bad_path);
    assert!(!ok, "插件数量不同却判了 PASS，diff 形同虚设：\n{log}");

    let _ = std::fs::remove_dir_all(&dir);
}
