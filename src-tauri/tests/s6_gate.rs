//! S6 EPG 门禁：去重事务 / 跨零点裁剪 / 三壳命令契约 / 前端 bundle / 全链路。
//!
//! 不启动 GUI：跨语言契约用源码字符串比对，数据流用真实 host_api 命令跑通。
//! 与 `host_contract_gate.rs` 的分工：那里管通用命令表，这里管 S6 新增的 EPG 语义。
use fluxhub::kernel::storage::Storage;
use fluxhub::plugins::epg_xmltv::{clip_to_day, parse_xmltv_time, EpgData, DAY_MS};
use fluxhub::seam::Programme;
use fluxhub::shell::host_api::{self, HostShell};
use serde_json::json;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}: {e}", p.display()))
}

const SAMPLE: &str = r#"<tv>
<channel id="c1"><display-name>频道一</display-name></channel>
<channel id="c2"><display-name>频道二</display-name></channel>
<programme start="20261207230000 +0800" stop="20261208010000 +0800" channel="c1"><title>昨夜</title><desc>跨零点</desc></programme>
<programme start="20261208120000 +0800" stop="20261208130000 +0800" channel="c1"><title>午间</title></programme>
<programme start="20261208233000 +0800" stop="20261209010000 +0800" channel="c2"><title>今夜</title></programme>
<programme start="20261208120000 +0800" stop="20261208130000 +0800" channel="c1"><title>午间修订</title></programme>
</tv>"#;

#[test]
fn s6_gate_dedup_transaction_is_idempotent() {
    let mut data = EpgData::default();
    assert_eq!(data.import(SAMPLE), 4, "解析条数不因重复键减少");
    let rows = data.dedup_rows();
    assert_eq!(
        rows.len(),
        3,
        "同 (频道,start) 必须去重：昨夜/午间修订/今夜"
    );

    let storage = Storage::open_in_memory().unwrap();
    assert_eq!(storage.import_epg_batch(&rows).unwrap(), 3);
    assert_eq!(storage.count_epg().unwrap(), 3);
    // 再导一次：行数不变、标题被最后一次覆盖（与内存 dedup_rows 同语义）。
    assert_eq!(storage.import_epg_batch(&rows).unwrap(), 3);
    assert_eq!(storage.count_epg().unwrap(), 3);
    let hit = storage
        .epg_range(
            parse_xmltv_time("20261208120000 +0800").unwrap(),
            parse_xmltv_time("20261208130000 +0800").unwrap(),
        )
        .unwrap();
    let row = hit.iter().find(|r| r.channel_id == "c1").unwrap();
    assert_eq!(row.title, "午间修订", "后导入的必须覆盖先导入的");
}

#[test]
fn s6_gate_midnight_clip_both_sides_and_geometry() {
    let day = parse_xmltv_time("20261208000000 +0800").unwrap();
    // 用显式构造覆盖三种情况：前跨、日内、后跨。
    let p = |start: i64, stop: i64, title: &str| Programme {
        channel_id: "c1".into(),
        start_ms: start,
        stop_ms: stop,
        title: title.into(),
    };
    let prev = clip_to_day(&p(day - 3_600_000, day + 3_600_000, "昨夜"), day).unwrap();
    assert_eq!(prev.start_ms, day);
    assert_eq!(prev.stop_ms, day + 3_600_000);
    assert!(prev.continues_prev && !prev.continues_next);

    let inside = clip_to_day(&p(day + 7_200_000, day + 10_800_000, "日内"), day).unwrap();
    assert!(!inside.continues_prev && !inside.continues_next);

    let next = clip_to_day(
        &p(day + DAY_MS - 1_800_000, day + DAY_MS + 3_600_000, "今夜"),
        day,
    )
    .unwrap();
    assert_eq!(next.stop_ms, day + DAY_MS);
    assert!(next.continues_next && !next.continues_prev);

    // 坐标换算：节目块 x/width 按秒线性换算，小时格 120px。
    let hour_w = 120.0;
    let x = ((inside.start_ms - day) as f64 / 3_600_000.0) * hour_w;
    let w = ((inside.stop_ms - inside.start_ms) as f64 / 3_600_000.0) * hour_w;
    assert_eq!(x, 240.0);
    assert_eq!(w, 120.0);
}

#[test]
fn s6_gate_midnight_clip_outside_is_dropped() {
    let day = parse_xmltv_time("20261208000000 +0800").unwrap();
    let p = Programme {
        channel_id: "c1".into(),
        start_ms: day - 2 * DAY_MS,
        stop_ms: day - DAY_MS,
        title: "前天".into(),
    };
    assert!(clip_to_day(&p, day).is_none());
    let p2 = Programme {
        start_ms: day + DAY_MS,
        stop_ms: day + 2 * DAY_MS,
        ..p
    };
    assert!(clip_to_day(&p2, day).is_none());
}

#[test]
fn s6_gate_epg_commands_exist_on_every_shell() {
    for cmd in ["epg_import", "epg_query", "epg_channels"] {
        assert!(
            host_api::SHARED_COMMANDS.contains(&cmd),
            "{cmd} 必须进共享命令表"
        );
        for shell in [
            HostShell::LinuxWebKit,
            HostShell::LinuxQt6,
            HostShell::WindowsTauri,
        ] {
            let reply = host_api::dispatch_shared(shell, cmd, &json!({}));
            assert!(reply.is_some(), "{shell:?} 没有接 {cmd}");
        }
    }
    // Qt6/C++ 不允许再定义一份命令表，EPG 也不能例外。
    let cpp = read("qt6-shell/src/host_bridge.cpp");
    assert!(
        !cpp.contains("epg_import"),
        "Qt6 壳不得重复实现 EPG 命令语义"
    );
}

#[test]
fn s6_gate_full_command_chain() {
    // 单测试内顺序执行，避免全局 EPG 运行时的并行竞争。
    let day = parse_xmltv_time("20261208000000 +0800").unwrap();
    let r = host_api::dispatch_shared(
        HostShell::LinuxWebKit,
        "epg_import",
        &json!({ "xml": SAMPLE }),
    )
    .unwrap();
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.result["parsed"], 4);
    assert_eq!(r.result["stored"], 3, "入库必须去重");

    let r = host_api::dispatch_shared(HostShell::LinuxWebKit, "epg_channels", &json!({})).unwrap();
    assert_eq!(r.result["channels"].as_array().unwrap().len(), 2);

    let r = host_api::dispatch_shared(
        HostShell::LinuxWebKit,
        "epg_query",
        &json!({ "day_start_ms": day }),
    )
    .unwrap();
    let items = r.result["programmes"].as_array().unwrap();
    assert_eq!(items.len(), 3, "跨零点两头的节目都要出现在当日网格");
    assert_eq!(items[0]["title"], "昨夜");
    assert_eq!(items[0]["continues_prev"], true);
    assert_eq!(items[2]["title"], "今夜");
    assert_eq!(items[2]["continues_next"], true);
    for item in items {
        let s = item["start_ms"].as_i64().unwrap();
        let e = item["stop_ms"].as_i64().unwrap();
        assert!(s >= day && e <= day + DAY_MS, "裁剪后不得越出网格日");
    }

    // 全量替换：换一份只有一条的 XMLTV，旧节目不残留。
    let r = host_api::dispatch_shared(
        HostShell::LinuxWebKit,
        "epg_import",
        &json!({ "xml": r#"<tv><channel id="c9"><display-name>新</display-name></channel>
<programme start="20261208100000 +0800" stop="20261208110000 +0800" channel="c9"><title>新节目</title></programme></tv>"# }),
    )
    .unwrap();
    assert_eq!(r.result["stored"], 1);
    let r = host_api::dispatch_shared(
        HostShell::LinuxWebKit,
        "epg_query",
        &json!({ "day_start_ms": day }),
    )
    .unwrap();
    let items = r.result["programmes"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["channel_id"], "c9");
}

#[test]
fn s6_gate_frontend_bundle_and_source_contract() {
    let bundle = read("src-tauri/assets/index.html");
    for needle in [
        "EPG 节目单",
        "加载示例节目单",
        "尚无 EPG 数据",
        "continues_next",
    ] {
        assert!(
            bundle.contains(needle),
            "bundle 缺少 EPG 视图标记 `{needle}`"
        );
    }

    let grid = read("src/lib/components/EpgGrid.svelte");
    for needle in [
        "CHANNEL_W = 190",
        "ROW_H = 62",
        "AXIS_H = 40",
        "HOUR_W = 120",
    ] {
        assert!(grid.contains(needle), "EPG 网格令牌缺失 `{needle}`");
    }
    assert!(
        grid.contains("byChannel.get"),
        "节目必须按频道分组，不能全量平铺"
    );
    assert!(grid.contains("continues_next"), "跨零点右缘箭头未接");

    let store = read("src/lib/stores/epgStore.ts");
    for cmd in ["epg_import", "epg_query", "epg_channels"] {
        assert!(store.contains(cmd), "前端 store 未调用 `{cmd}`");
    }
    let demo = read("src/lib/stores/epgDemo.ts");
    assert!(
        demo.contains("programme start="),
        "示例必须是真 XMLTV 文本，不能伪造显示数据"
    );
}
