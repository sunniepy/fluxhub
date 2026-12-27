//! L1 设置持久化的跨进程验证夹具（**不是产品代码**，只在验收时跑）。
//!
//! 为什么需要它：`settings_get` / `settings_set` 走的是三壳共享的
//! `host_api::dispatch_shared`，但前端目前还没有调用点（设置页属 P1）。
//! 没有前端入口就无法证明「写进去 → 换一个进程还能读出来」。这个 example
//! 用与壳完全相同的入口（同一条命令、同一份路径解析、同一个单例）跑两个进程，
//! 一个进程写、另一个进程读——这正是「落盘」的定义。
//!
//! 用法：
//!   FLUXHUB_DATA_DIR=/tmp/fh-l1 cargo run --offline --example host_settings -- path
//!   FLUXHUB_DATA_DIR=/tmp/fh-l1 cargo run --offline --example host_settings -- \
//!       set '{"v":1,"appearance":{"theme":"B"}}'
//!   FLUXHUB_DATA_DIR=/tmp/fh-l1 cargo run --offline --example host_settings -- get
use fluxhub::shell::host_api::{self, HostShell};
use serde_json::{json, Value};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("path");

    // 与壳启动时同一条路径：显式打开持久库（失败会打印原因并降级临时库）。
    match host_api::storage_init() {
        Ok(path) => println!("db={}", path.display()),
        Err(problem) => println!("db=<ephemeral> problem={problem}"),
    }

    let reply = match cmd {
        "set" => {
            let text = args.get(1).cloned().unwrap_or_else(|| "{}".into());
            let settings: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("settings 不是合法 JSON：{e}");
                    std::process::exit(2);
                }
            };
            host_api::dispatch_shared(
                HostShell::LinuxWebKit,
                "settings_set",
                &json!({ "settings": settings }),
            )
        }
        "get" => host_api::dispatch_shared(HostShell::LinuxWebKit, "settings_get", &json!({})),
        "path" => None,
        other => {
            eprintln!("未知子命令：{other}（可用 path / set <json> / get）");
            std::process::exit(2);
        }
    };

    if let Some(reply) = reply {
        println!("{}", reply.to_json());
        if !reply.ok {
            std::process::exit(1);
        }
    }
}
