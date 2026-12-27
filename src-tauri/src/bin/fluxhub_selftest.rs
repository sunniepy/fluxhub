//! 跨平台宿主自测：把「三壳共享的命令语义」打成一份**固定形状**的 JSON。
//!
//! 用途：双宿主等价矩阵（`docs/p3-windows-acceptance.md`）不靠 GUI 截图对比，
//! 而是 Linux 跑一次、Windows 跑一次，两份 JSON 做 diff——除 `platform` /
//! `renderer` / `state_dir` / `capabilities` 外必须逐字段相同。
//!
//! 跑法（两个平台同一条命令）：
//! ```text
//! cargo run --offline --no-default-features --bin fluxhub_selftest
//! ```
//!
//! 退出码：0 = 每条检查都符合预期；1 = 至少一条不符，原因打到 stderr。
//! **不伪造**：播放面没实现就如实 `ok:false` 并写原因，不做「看起来成功」的桩。
use fluxhub::shell::crash::state_dir;
use fluxhub::shell::host_api::{self, HostReply, HostShell, PLAY_COMMAND};
use serde_json::{json, Map, Value};
use std::io::Write;

/// 本进程所在平台对应的壳。用编译期常量而不是运行时探测：
/// 拿 Linux 二进制冒充 Windows 结果，正是这类矩阵最容易出的假证据。
const SHELL: HostShell = if cfg!(windows) {
    HostShell::WindowsTauri
} else {
    HostShell::LinuxWebKit
};

/// 检查未知命令用的名字。固定串，方便两边 diff。
const PROBE_COMMAND: &str = "no_such_cmd";

/// 输出 JSON。stdout 是这份工具的**输出协议**，但管道被关（`| head`）时不能 panic：
/// 静默退出 0 是 CLI 的惯例，写不出去也说明了消费方已经不要了。
/// 这也是 `crash_gate` 禁止在 `src/**` 里用 `println!` 的原因。
fn emit(text: &str) {
    let mut out = std::io::stdout().lock();
    if out
        .write_all(text.as_bytes())
        .and_then(|_| out.flush())
        .is_err()
    {
        std::process::exit(0);
    }
}

/// 诊断信息走 stderr，同样不允许 panic。
fn note(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

fn verdict(reply: &HostReply) -> Value {
    json!({ "ok": reply.ok, "error": reply.error })
}

/// 把回复里的对象键名排序后返回：矩阵 diff 要比的是**键集合**，不是顺序。
fn keys_of(reply: &HostReply) -> Vec<String> {
    match reply.result.as_object() {
        Some(map) => {
            let mut keys: Vec<String> = map.into_iter().map(|(k, _)| k.clone()).collect();
            keys.sort();
            keys
        }
        None => Vec::new(),
    }
}

fn main() {
    let info = host_api::host_info(SHELL);

    let scan = host_api::plugin_scan_all();
    let mut ids: Vec<String> = scan
        .result
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();

    let unknown = host_api::dispatch_or_unsupported(SHELL, PROBE_COMMAND, &json!({}));
    let hit = host_api::set_hit_regions(&json!({ "regions": [] }));
    let play = host_api::dispatch_or_unsupported(SHELL, PLAY_COMMAND, &json!({}));

    let mut scan_obj = Map::new();
    scan_obj.insert("ok".into(), json!(scan.ok));
    scan_obj.insert("count".into(), json!(ids.len()));
    scan_obj.insert("ids".into(), json!(ids.clone()));
    if let Some(e) = &scan.error {
        scan_obj.insert("error".into(), json!(e));
    }

    let host_capabilities = json!({
        // unix 侧有信号处理器 + panic hook；Windows 侧没有，必须如实为 false，
        // 矩阵里标「未实现」而不是「通过」。
        "crash_report": cfg!(unix),
        "play": false,
        // selftest 直接调共享纯函数（无主窗口），只能如实报 false；壳入口另走真窗口形状。
        "hit_regions_apply": false,
    });

    let out = json!({
        "version": info.get("version").cloned().unwrap_or(Value::Null),
        "platform": info.get("platform").cloned().unwrap_or(Value::Null),
        "renderer": info.get("renderer").cloned().unwrap_or(Value::Null),
        "svelte": info.get("svelte").cloned().unwrap_or(Value::Null),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "state_dir": state_dir().to_string_lossy(),
        "commands": host_api::all_commands(),
        "capabilities": host_capabilities,
        "plugin_scan_all": Value::Object(scan_obj),
        "unknown_command": { "ok": unknown.ok, "error": unknown.error, "probe": PROBE_COMMAND },
        "hit_regions": { "ok": hit.ok, "keys": keys_of(&hit) },
        "play_open": verdict(&play),
    });

    emit(&format!(
        "{}\n",
        serde_json::to_string_pretty(&out).expect("selftest json")
    ));

    // ── 自检：结构性错误的早发现，值本身由矩阵 diff 判定 ──
    let mut bad: Vec<String> = Vec::new();
    if out["platform"] != SHELL.platform() {
        bad.push(format!(
            "platform={} 与编译期壳 {} 不一致",
            out["platform"],
            SHELL.platform()
        ));
    }
    if out["renderer"] != SHELL.renderer() {
        bad.push(format!(
            "renderer={} 与期望 {} 不一致",
            out["renderer"],
            SHELL.renderer()
        ));
    }
    if !scan.ok || ids.is_empty() {
        bad.push(format!("plugin_scan_all 失败或为空（{:?}）", scan.error));
    }
    if unknown.ok {
        bad.push("未知命令居然返回 ok=true".into());
    } else {
        let expect = format!("unknown command: {PROBE_COMMAND}");
        if unknown.error.as_deref() != Some(expect.as_str()) {
            bad.push(format!("未知命令文案不对：{:?}", unknown.error));
        }
    }
    let expect_hit = ["accepted", "applied", "input_capture", "ok"];
    let hit_keys = keys_of(&hit);
    if hit_keys != expect_hit {
        bad.push(format!(
            "set_hit_regions 键集合 {hit_keys:?} != {expect_hit:?}"
        ));
    }
    if play.ok {
        bad.push("play_open 未实现却回了 ok=true（伪造成功）".into());
    }

    if bad.is_empty() {
        note(&format!(
            "selftest ok: {} / {}",
            SHELL.platform(),
            SHELL.renderer()
        ));
    } else {
        for line in &bad {
            note(&format!("selftest FAIL: {line}"));
        }
        std::process::exit(1);
    }
}
