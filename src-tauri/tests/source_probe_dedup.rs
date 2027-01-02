//! 直播源爬取契约与行为测试（master §4/§5/§6/§8/§11）。
//!
//! 覆盖：
//! - URL 归一 / 频道键 / 内容嗅探 / 时延分档 / host 缓存键 / SSRF 门禁；
//! - `discover`：8 类输入里的 m3u 直入 + subscribe_json 展开、dismissed/blockHosts/私网剔除、
//!   失败记 errors 不中断；
//! - `probe_one`：200/206 通过、错误页嗅探拒绝、4xx 拒绝；
//! - `refresh`：多源同频道去重择优（验效通过的线路胜出）、host 级探活缓存、
//!   v4/v6 配额、发布/不发布判定、三级提醒（L2 全失败 / L1 部分失败且存在独有频道 / L0 静默）、
//!   `notified` 防重复、冻结源跳过、进度阶段序列；
//! - `should_refresh_on_start` 五条规则；`clear_notified` / `dismiss_url`；
//! - `validate_config` 上限与正则校验、配置往返（camelCase + health snake + v1 迁移标记）；
//! - 事件契约：`source:progress` / `source:alert` 的 topic 与 payload；
//! - 共享命令表：7 条内核命令在 `SHARED_COMMANDS`，2 条联网命令不在（壳侧实现）。
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use fluxhub::kernel::fxhash;
use fluxhub::plugins::source_iptv::*;
use fluxhub::seam::source::{
    HttpRequest, HttpResponse, SourceEvent, SourceTransport, TransportError,
};
use fluxhub::seam::SourceKind;
use serde_json::json;

// ---------------------------------------------------------------------------
// 桩 transport：按 URL 精确路由；未路由的请求一律 404（避免测试偷偷联网/误通过）
// ---------------------------------------------------------------------------

struct Stub {
    routes: HashMap<String, (u16, String)>,
    calls: Vec<String>,
}

impl Stub {
    fn new() -> Self {
        Self {
            routes: HashMap::new(),
            calls: Vec::new(),
        }
    }

    fn ok(mut self, url: &str, status: u16, body: &str) -> Self {
        self.routes
            .insert(url.to_string(), (status, body.to_string()));
        self
    }

    fn ok200(self, url: &str, body: &str) -> Self {
        self.ok(url, 200, body)
    }
}

impl SourceTransport for Stub {
    fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.calls.push(req.url.clone());
        match self.routes.get(&req.url) {
            Some((status, body)) => Ok(HttpResponse {
                status: *status,
                body: body.clone(),
                headers: Vec::new(),
            }),
            None => Ok(HttpResponse {
                status: 404,
                body: String::new(),
                headers: Vec::new(),
            }),
        }
    }
}

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn source(id: &str, url: &str) -> SourceEntry {
    SourceEntry {
        id: id.into(),
        url: url.into(),
        kind: "m3u".into(),
        priority: 0,
        enabled: true,
        whitelist: false,
    }
}

fn m3u_line(tvg: &str, name: &str, group: &str, url: &str) -> String {
    let mut attrs = String::new();
    if !tvg.is_empty() {
        attrs.push_str(&format!(" tvg-id=\"{tvg}\""));
    }
    if !group.is_empty() {
        attrs.push_str(&format!(" group-title=\"{group}\""));
    }
    format!("#EXTINF:-1{attrs},{name}\n{url}\n")
}

fn m3u(entries: &[String]) -> String {
    let mut s = String::from("#EXTM3U\n");
    for e in entries {
        s.push_str(e);
    }
    s
}

// ---------------------------------------------------------------------------
// URL 归一 / 频道键 / 嗅探 / 分档 / host 键 / SSRF
// ---------------------------------------------------------------------------

#[test]
fn normalize_url_applies_nine_rules_without_touching_path_slashes() {
    let raw = "  HTTPS://Example.COM:443/Live/A.m3u8?b=2&utm_source=x&a=1#frag  ";
    assert_eq!(
        normalize_url(raw),
        "https://example.com/Live/A.m3u8?a=1&b=2",
        "scheme/host 小写、去默认端口、去 fragment、去跟踪参数、query 排序"
    );
    // 百分号大写（路径里的 %2f → %2F）
    assert_eq!(
        normalize_url("http://h.example/%2fplay?x=%2f"),
        "http://h.example/%2Fplay?x=%2F"
    );
    // 默认端口按 scheme 分别处理：http:80 去掉，https 的 :80 不算默认端口
    assert_eq!(normalize_url("http://h.example:80/a"), "http://h.example/a");
    assert_eq!(
        normalize_url("https://h.example:80/a"),
        "https://h.example:80/a"
    );
    // 不去尾斜杠
    assert_eq!(normalize_url("http://h.example/a/"), "http://h.example/a/");
    // 非 URL 原样返回（只 trim）
    assert_eq!(normalize_url("  just-a-name  "), "just-a-name");
}

#[test]
fn channel_key_prefers_tvg_id_and_ignores_synthetic_m3u_ids() {
    assert_eq!(channel_key("cctv1", "CCTV-1"), "tvg:cctv1");
    assert_eq!(channel_key("", "CCTV 1"), "name:cctv1");
    assert_eq!(channel_key("m3u-abc123", " 湖南 卫视 "), "name:湖南卫视");
    assert_eq!(canon_title("CCTV-1 综合"), "cctv-1综合");
}

#[test]
fn sniff_content_flags_error_pages_and_placeholders_but_not_m3u() {
    let drops = vec!["无信号".to_string()];
    assert_eq!(
        sniff_content("#EXTM3U\n#EXTINF:-1,a\nhttp://x/a\n", &drops),
        ContentHint::M3u
    );
    assert_eq!(
        sniff_content("<html><body>404 Not Found</body></html>", &drops),
        ContentHint::HtmlError
    );
    assert_eq!(
        sniff_content("<!DOCTYPE html><body>hi", &drops),
        ContentHint::HtmlError
    );
    assert_eq!(
        sniff_content("<tv><channel id=\"a\"/></tv>", &drops),
        ContentHint::Xmltv
    );
    assert_eq!(
        sniff_content("#EXTINF:-1,无信号\nhttp://x/b\n", &drops),
        ContentHint::Placeholder
    );
    assert_eq!(
        sniff_content("plain text,1\nhttp://x/c\n", &drops),
        ContentHint::Unknown
    );
    // 只看前 512 字符：错误页字样在后半段不误杀
    let mut long = "x".repeat(600);
    long.push_str("<html>404 not found</html>");
    assert_ne!(sniff_content(&long, &drops), ContentHint::HtmlError);
}

#[test]
fn latency_tier_uses_two_thresholds() {
    let tiers = [500u64, 2000];
    assert_eq!(latency_tier(0, &tiers), LatencyTier::Fast);
    assert_eq!(latency_tier(499, &tiers), LatencyTier::Fast);
    assert_eq!(latency_tier(500, &tiers), LatencyTier::Normal);
    assert_eq!(latency_tier(1999, &tiers), LatencyTier::Normal);
    assert_eq!(latency_tier(2000, &tiers), LatencyTier::Slow);
    assert!(LatencyTier::Fast.rank() < LatencyTier::Normal.rank());
    assert!(LatencyTier::Normal.rank() < LatencyTier::Slow.rank());
}

#[test]
fn host_key_keeps_only_non_default_ports_and_detects_v6() {
    assert_eq!(
        host_key("https://Video.Example.com/a.m3u8"),
        "video.example.com"
    );
    assert_eq!(
        host_key("https://video.example.com:443/a.m3u8"),
        "video.example.com"
    );
    assert_eq!(
        host_key("http://video.example.com:8080/a.m3u8"),
        "video.example.com:8080"
    );
    assert_eq!(host_key("http://[2001:db8::1]:8080/a"), "2001:db8::1:8080");
    assert!(is_v6_url("http://[2001:db8::1]:8080/a"));
    assert!(!is_v6_url("http://video.example.com/a"));
}

#[test]
fn ssrf_gate_blocks_private_userinfo_and_bad_schemes() {
    assert!(is_public_url("https://live.example.com/a.m3u", false).is_ok());
    for bad in [
        "file:///etc/passwd",
        "ftp://live.example.com/a",
        "http://localhost/a.m3u",
        "http://127.0.0.1/a.m3u",
        "http://10.0.0.5/a.m3u",
        "http://192.168.1.2/a.m3u",
        "http://169.254.169.254/latest/meta-data",
        "http://[::1]/a.m3u",
        "http://user:pass@live.example.com/a.m3u",
        "live.example.com/a.m3u",
    ] {
        assert!(is_public_url(bad, false).is_err(), "应拒绝：{bad}");
    }
    // 显式 allow_private（调试/局域网自建源）放行私网
    assert!(is_public_url("http://192.168.1.2/a.m3u", true).is_ok());
}

// ---------------------------------------------------------------------------
// TXT / 别名
// ---------------------------------------------------------------------------

#[test]
fn parse_txt_list_handles_genre_groups_and_skips_non_http_lines() {
    let text = "央视,#genre#\nCCTV-1,http://a.example/1.m3u8\nCCTV-5,http://a.example/5.m3u8\n\n# 注释\n坏行没有逗号\nBAD,rtmp://a.example/live\n卫视,#genre#\n湖南卫视,https://b.example/hn.m3u8\n";
    let items = parse_txt_list(text);
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].title, "CCTV-1");
    assert_eq!(items[0].group.as_deref(), Some("央视"));
    assert_eq!(items[0].kind, SourceKind::Live);
    assert_eq!(items[2].title, "湖南卫视");
    assert_eq!(items[2].group.as_deref(), Some("卫视"));
    assert!(items.iter().all(|i| i.url.starts_with("http")));
}

#[test]
fn alias_applies_regex_then_exact_map() {
    let mut cfg = SourceConfig::default();
    cfg.alias_regex = vec![r"CCTV[- ]?(\d+)=>央视$1".to_string()];
    cfg.aliases
        .insert("央视5".to_string(), "CCTV-5 体育".to_string());
    assert_eq!(apply_alias("CCTV-5", &cfg), "CCTV-5 体育");
    assert_eq!(apply_alias("CCTV 1", &cfg), "央视1");
    assert_eq!(apply_alias("湖南卫视", &cfg), "湖南卫视");
}

// ---------------------------------------------------------------------------
// discover
// ---------------------------------------------------------------------------

#[test]
fn discover_expands_subscription_filters_bad_sources_and_records_errors() {
    let feed = json!({
        "liveSources": [
            {"url": "http://good.example/x.m3u", "name": "好源"},
            "http://127.0.0.1/priv.m3u",
            "http://blocked.example/b.m3u",
            "http://good.example/x.m3u",
            "http://good.example/y.txt"
        ]
    })
    .to_string();
    let stub = Stub::new().ok200("http://sub.example/feed.json", &feed).ok(
        "http://bad.example/feed.json",
        500,
        "",
    );

    let mut cfg = SourceConfig::default();
    cfg.block_hosts = vec!["blocked.example".into()];
    cfg.dismissed = vec![normalize_url("http://disc.example/d.m3u")];
    cfg.discovery = vec![
        DiscoveryEntry {
            id: "d1".into(),
            kind: "m3u".into(),
            url: "http://live.example/l.m3u".into(),
            enabled: true,
            extract_rules: vec![],
        },
        DiscoveryEntry {
            id: "d2".into(),
            kind: "m3u".into(),
            url: "http://off.example/o.m3u".into(),
            enabled: false,
            extract_rules: vec![],
        },
        DiscoveryEntry {
            id: "d3".into(),
            kind: "m3u".into(),
            url: "http://disc.example/d.m3u".into(),
            enabled: true,
            extract_rules: vec![],
        },
        DiscoveryEntry {
            id: "d4".into(),
            kind: "subscribe_json".into(),
            url: "http://sub.example/feed.json".into(),
            enabled: true,
            extract_rules: vec![],
        },
        DiscoveryEntry {
            id: "d5".into(),
            kind: "subscribe_json".into(),
            url: "http://bad.example/feed.json".into(),
            enabled: true,
            extract_rules: vec![],
        },
        DiscoveryEntry {
            id: "d6".into(),
            kind: "m3u".into(),
            url: "http://127.0.0.1/local.m3u".into(),
            enabled: true,
            extract_rules: vec![],
        },
    ];

    let mut t = stub;
    let res = discover(&mut t, &cfg);
    let urls: Vec<&str> = res.candidates.iter().map(|c| c.url.as_str()).collect();
    assert_eq!(
        urls,
        vec![
            "http://live.example/l.m3u",
            "http://good.example/x.m3u",
            "http://good.example/y.txt"
        ],
        "只留公开/未屏蔽/未 dismissed/去重后的候选"
    );
    // 直入 m3u 与订阅子源都按 high 且默认勾选；txt 子源 kind 跟随后缀
    assert!(res.candidates[0].selected && res.candidates[0].trust == "high");
    assert!(res.candidates[1].selected && res.candidates[1].trust == "high");
    assert_eq!(res.candidates[2].kind, "txt");
    // 失败不中断：d5 的错误进 errors
    assert_eq!(res.errors.len(), 1, "errors={:?}", res.errors);
    assert!(
        res.errors[0].contains("d5") && res.errors[0].contains("HTTP 500"),
        "{:?}",
        res.errors
    );
    assert!(res.candidates.len() <= cfg.limits.max_per_discover as usize);
}

#[test]
fn discover_respects_max_per_discover_cap() {
    let mut cfg = SourceConfig::default();
    cfg.limits.max_per_discover = 2;
    for i in 0..5 {
        cfg.discovery.push(DiscoveryEntry {
            id: format!("d{i}"),
            kind: "m3u".into(),
            url: format!("http://s{i}.example/l.m3u"),
            enabled: true,
            extract_rules: vec![],
        });
    }
    let mut t = Stub::new();
    let res = discover(&mut t, &cfg);
    assert_eq!(res.candidates.len(), 2);
}

// ---------------------------------------------------------------------------
// probe_one
// ---------------------------------------------------------------------------

#[test]
fn probe_accepts_200_and_206_and_rejects_error_pages_and_fail_codes() {
    let cfg = SourceConfig::default();
    let mut t = Stub::new()
        .ok("http://good.example/a.m3u8", 206, "#EXTM3U\n")
        .ok(
            "http://good.example/b.m3u8",
            200,
            "#EXTM3U\n#EXTINF:-1,x\nhttp://x/1\n",
        )
        .ok(
            "http://html.example/a.m3u8",
            200,
            "<html><body>404 Not Found</body></html>",
        )
        .ok("http://gone.example/a.m3u8", 404, "")
        .ok("http://err.example/a.m3u8", 503, "");

    let ok206 = probe_one(&mut t, "http://good.example/a.m3u8", &cfg);
    assert!(ok206.passed, "206（Range 合法响应）应通过");
    assert_eq!(ok206.code, None);
    assert!(probe_one(&mut t, "http://good.example/b.m3u8", &cfg).passed);

    let html = probe_one(&mut t, "http://html.example/a.m3u8", &cfg);
    assert!(!html.passed);
    assert_eq!(
        html.code.as_deref(),
        Some("E_SOURCE_PARSE"),
        "错误页被内容嗅探拒收"
    );

    let gone = probe_one(&mut t, "http://gone.example/a.m3u8", &cfg);
    assert!(!gone.passed);
    assert_eq!(gone.code.as_deref(), Some("E_SOURCE_NETWORK"));

    let err = probe_one(&mut t, "http://err.example/a.m3u8", &cfg);
    assert!(!err.passed);
    assert_eq!(err.code.as_deref(), Some("E_SOURCE_NETWORK"));
}

#[test]
fn probe_skips_content_sniff_when_disabled() {
    let mut cfg = SourceConfig::default();
    cfg.probe.content_sniff = false;
    let mut t = Stub::new().ok(
        "http://html.example/a.m3u8",
        200,
        "<html>404 Not Found</html>",
    );
    assert!(probe_one(&mut t, "http://html.example/a.m3u8", &cfg).passed);
}

// ---------------------------------------------------------------------------
// refresh
// ---------------------------------------------------------------------------

fn collect_events(out: &mut Vec<SourceEvent>) -> impl FnMut(&SourceEvent) + '_ {
    move |ev: &SourceEvent| out.push(ev.clone())
}

#[test]
fn refresh_dedups_same_channel_prefers_probe_passed_line_and_caches_probe_by_host() {
    let a = m3u(&[
        m3u_line("cctv1", "CCTV-1", "央视", "http://dead.example/1.m3u8"),
        m3u_line("", "湖南卫视", "", "http://dead.example/2.m3u8"),
    ]);
    let b = m3u(&[
        m3u_line("cctv1", "CCTV-1", "央视", "http://good.example/1.m3u8"),
        m3u_line("", "湖南卫视", "", "http://good.example/2.m3u8"),
    ]);
    let mut t = Stub::new()
        .ok200("http://src-a.example/a.m3u", &a)
        .ok200("http://src-b.example/b.m3u", &b)
        // 探活（带 Range）与服务端实拉在同一 URL 上；这里按 URL 区分：dead 503、good 206
        .ok("http://dead.example/1.m3u8", 503, "")
        .ok("http://dead.example/2.m3u8", 503, "")
        .ok("http://good.example/1.m3u8", 206, "#EXTM3U\n")
        .ok("http://good.example/2.m3u8", 206, "#EXTM3U\n");

    let mut cfg = SourceConfig::default();
    cfg.sources = vec![
        source("s-a", "http://src-a.example/a.m3u"),
        source("s-b", "http://src-b.example/b.m3u"),
    ];

    let mut events: Vec<SourceEvent> = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    let rep = &outcome.report;

    assert_eq!(rep.fetched, 2);
    assert_eq!(rep.failed, 0);
    assert_eq!(rep.probed, 4, "两个频道 × 两条线路都进验效");
    assert_eq!(rep.probe_passed, 2, "只有 good 的线路通过");
    assert_eq!(rep.content_rejected, 2);
    assert_eq!(rep.items, 2, "去重后每个频道只剩验效通过的 1 条");
    assert_eq!(rep.groups, 2, "央视 + 未分组");
    assert_eq!(rep.per_source_only, 2, "两条保留线路分别只来自一个源");
    assert!(rep.published, "有可用条目即发布");
    assert!(outcome
        .m3u
        .as_deref()
        .unwrap_or("")
        .contains("http://good.example/1.m3u8"));
    assert!(
        !outcome
            .m3u
            .as_deref()
            .unwrap_or("")
            .contains("dead.example"),
        "失败线路不进发布列表"
    );
    assert!(rep.playlist.is_some(), "发布时附播放列表");

    // host 级探活缓存：同 host 的第二个频道不重复打网络
    let dead_calls = t
        .calls
        .iter()
        .filter(|u| u.contains("dead.example"))
        .count();
    let good_calls = t
        .calls
        .iter()
        .filter(|u| u.contains("good.example"))
        .count();
    assert_eq!(
        dead_calls, 1,
        "host 级缓存命中，dead.example 只探一次；calls={:?}",
        t.calls
    );
    assert_eq!(
        good_calls, 1,
        "host 级缓存命中，good.example 只探一次；calls={:?}",
        t.calls
    );

    // 进度阶段序列：fetch → probe → merge → overlay → publish
    let stages: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            SourceEvent::Progress { stage, .. } => Some(stage.clone()),
            _ => None,
        })
        .collect();
    for want in ["fetch", "probe", "merge", "overlay", "publish"] {
        assert!(
            stages.iter().any(|s| s == want),
            "缺少阶段 {want}：{stages:?}"
        );
    }
    let first_probe = stages.iter().position(|s| s == "probe").unwrap();
    let first_merge = stages.iter().position(|s| s == "merge").unwrap();
    let last_fetch = stages.iter().rposition(|s| s == "fetch").unwrap();
    assert!(
        last_fetch < first_probe && first_probe < first_merge,
        "阶段顺序错：{stages:?}"
    );
    // 成功刷新不提醒
    assert!(!events
        .iter()
        .any(|e| matches!(e, SourceEvent::Alert { .. })));
    // 健康记录：成功推进 last_success_t 且不置 notified
    assert_eq!(cfg.health.len(), 2);
    assert!(cfg
        .health
        .iter()
        .all(|h| h.s == 0 && h.n == 0 && h.notified == 0 && h.last_success_t > 0));
}

#[test]
fn refresh_all_failed_emits_l2_once_and_never_publishes() {
    let mut t = Stub::new().ok("http://dead.example/a.m3u", 503, "");
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![source("s1", "http://dead.example/a.m3u")];
    // 让 first fail 不进入 frozen（默认 frozen_after=3），才能在同一测试里跑第二轮验 notified 去重
    cfg.probe.frozen_after = 5;

    let mut events: Vec<SourceEvent> = Vec::new();
    let first = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    assert_eq!(first.report.failed, 1);
    assert_eq!(first.report.items, 0);
    assert!(!first.report.published, "全失败不发布");
    assert!(first.m3u.is_none());
    assert!(first.report.playlist.is_none());
    let alerts: Vec<(u8, Vec<String>)> = events
        .iter()
        .filter_map(|e| match e {
            SourceEvent::Alert {
                level, source_ids, ..
            } => Some((*level, source_ids.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].0, 2, "全失败是 L2");
    assert_eq!(alerts[0].1, vec!["http://dead.example/a.m3u".to_string()]);
    let h = &cfg.health[0];
    assert_eq!(h.s, 1, "连续失败 1 次 → suspect");
    assert_eq!(h.n, 1);
    assert_eq!(h.notified, 2, "L2 已提醒位落盘");

    // 第二轮：还失败，但 notified 已置 → 不再重复发 source:alert
    events.clear();
    let second = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    assert_eq!(second.report.failed, 1);
    assert!(!second.report.published);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SourceEvent::Alert { .. })),
        "notified 防重复失败"
    );
    assert_eq!(cfg.health[0].n, 2);
    assert_eq!(cfg.health[0].notified, 2);

    // 第三轮：累计到 frozen_after=5？先补跑到 5：用更低的 frozen_after 验证冻结跳过
    cfg.probe.frozen_after = 3;
    cfg.health[0].n = 3;
    cfg.health[0].s = 2;
    cfg.health[0].t = now_s();
    let calls_before = t.calls.len();
    let third = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    assert_eq!(third.report.frozen, 1, "冻结期内直接跳过");
    assert_eq!(t.calls.len(), calls_before, "冻结源不发任何网络请求");
    assert!(!third.report.published);
}

#[test]
fn refresh_partial_failure_with_unique_channel_emits_l1_and_still_publishes() {
    let good = m3u(&[m3u_line(
        "cctv1",
        "CCTV-1",
        "央视",
        "http://ok.example/1.m3u8",
    )]);
    let mut t = Stub::new()
        .ok200("http://src-ok.example/a.m3u", &good)
        .ok("http://src-dead.example/b.m3u", 500, "")
        .ok("http://ok.example/1.m3u8", 206, "#EXTM3U\n");
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![
        source("s-ok", "http://src-ok.example/a.m3u"),
        source("s-dead", "http://src-dead.example/b.m3u"),
    ];

    let mut events: Vec<SourceEvent> = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    assert_eq!(outcome.report.failed, 1);
    assert_eq!(outcome.report.items, 1);
    assert_eq!(outcome.report.per_source_only, 1);
    assert!(outcome.report.published, "部分失败但仍有条目 → 发布");

    let alert = events.iter().find_map(|e| match e {
        SourceEvent::Alert {
            level, source_ids, ..
        } => Some((*level, source_ids.clone())),
        _ => None,
    });
    let (level, ids) = alert.expect("应发 L1 提醒");
    assert_eq!(level, 1);
    assert_eq!(ids, vec!["http://src-dead.example/b.m3u".to_string()]);

    let dead_h = cfg
        .health
        .iter()
        .find(|h| h.h == fxhash(&normalize_url("http://src-dead.example/b.m3u")))
        .expect("失败源应有健康条目");
    assert_eq!(dead_h.notified, 1);
    assert_eq!(dead_h.s, 1);
    let ok_h = cfg
        .health
        .iter()
        .find(|h| h.h == fxhash(&normalize_url("http://src-ok.example/a.m3u")))
        .expect("成功源应有健康条目");
    assert_eq!(ok_h.notified, 0);
    assert_eq!(ok_h.last_success_t, now_s().max(ok_h.last_success_t));
    assert!(ok_h.last_success_t > 0);
}

#[test]
fn refresh_partial_failure_without_unique_channel_is_silent() {
    let body = m3u(&[m3u_line(
        "cctv1",
        "CCTV-1",
        "央视",
        "http://ok.example/1.m3u8",
    )]);
    let mut t = Stub::new()
        .ok200("http://src-a.example/a.m3u", &body)
        .ok200("http://src-b.example/b.m3u", &body)
        .ok("http://src-c.example/c.m3u", 502, "")
        .ok("http://ok.example/1.m3u8", 206, "#EXTM3U\n");
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![
        source("s-a", "http://src-a.example/a.m3u"),
        source("s-b", "http://src-b.example/b.m3u"),
        source("s-c", "http://src-c.example/c.m3u"),
    ];
    let mut events: Vec<SourceEvent> = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    assert_eq!(outcome.report.failed, 1);
    assert_eq!(outcome.report.items, 2, "两源同频道各留一条（keepMaxV4=3）");
    assert_eq!(
        outcome.report.per_source_only, 0,
        "每频道都有多源，不是独有频道"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SourceEvent::Alert { .. })),
        "L0 静默"
    );
    let dead_h = cfg
        .health
        .iter()
        .find(|h| h.h == fxhash(&normalize_url("http://src-c.example/c.m3u")))
        .unwrap();
    assert_eq!(dead_h.notified, 0);
    assert_eq!(dead_h.n, 1);
}

#[test]
fn refresh_respects_v4_and_v6_quotas_per_channel() {
    let mut entries = Vec::new();
    // 同一频道 4 条 IPv4 + 2 条 IPv6 线路（全部验效通过）
    for i in 0..4 {
        entries.push(m3u_line(
            "cctv1",
            "CCTV-1",
            "央视",
            &format!("http://v4-{i}.example/{i}.m3u8"),
        ));
    }
    entries.push(m3u_line(
        "cctv1",
        "CCTV-1",
        "央视",
        "http://[2001:db8::1]:8080/a.m3u8",
    ));
    entries.push(m3u_line(
        "cctv1",
        "CCTV-1",
        "央视",
        "http://[2001:db8::2]:8080/b.m3u8",
    ));
    let body = m3u(&entries);
    let mut t = Stub::new().ok200("http://src.example/a.m3u", &body);
    for i in 0..4 {
        t = t.ok(&format!("http://v4-{i}.example/{i}.m3u8"), 206, "#EXTM3U\n");
    }
    t = t
        .ok("http://[2001:db8::1]:8080/a.m3u8", 206, "#EXTM3U\n")
        .ok("http://[2001:db8::2]:8080/b.m3u8", 206, "#EXTM3U\n");

    let mut cfg = SourceConfig::default();
    cfg.sources = vec![source("s1", "http://src.example/a.m3u")];
    cfg.normalize.keep_max_v4 = 3;
    cfg.normalize.keep_max_v6 = 1;
    cfg.probe.per_channel_max = 10;

    let mut events = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    assert_eq!(outcome.report.items, 4, "v4 留 3 + v6 留 1");
    let m3u_out = outcome.m3u.unwrap_or_default();
    assert_eq!(m3u_out.matches("v4-").count(), 3);
    assert_eq!(m3u_out.matches("2001:db8").count(), 1);
}

#[test]
fn refresh_selected_urls_become_sources_with_dedup_and_txt_kind() {
    let list = "央视,#genre#\nCCTV-1,http://ok.example/1.m3u8\n";
    let mut t = Stub::new().ok200("http://pick.example/list.txt", list).ok(
        "http://ok.example/1.m3u8",
        206,
        "#EXTM3U\n",
    );
    let mut cfg = SourceConfig::default();
    let picked = vec![
        "http://pick.example/list.txt".to_string(),
        "http://pick.example/list.txt/".to_string(),
        "  ".to_string(),
    ];
    let mut events = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, Some(&picked), &mut Default::default(), &mut emit)
    };
    // 两条非空 URL 归一后不同（尾斜杠不去），但仅有一条能 200 → 另一条 404 记失败
    assert_eq!(cfg.sources.len(), 2);
    assert!(
        cfg.sources.iter().any(|s| s.kind == "txt"),
        "按后缀识别 txt"
    );
    assert_eq!(outcome.report.fetched, 1);
    assert_eq!(outcome.report.failed, 1);
    assert_eq!(outcome.report.items, 1);
}

#[test]
fn refresh_honors_channel_edits_rename_hide_pin() {
    let body = m3u(&[
        m3u_line("cctv1", "CCTV-1", "央视", "http://ok.example/1.m3u8"),
        m3u_line("hide", "购物频道", "广告", "http://ok.example/2.m3u8"),
    ]);
    let mut t = Stub::new()
        .ok200("http://src.example/a.m3u", &body)
        .ok("http://ok.example/1.m3u8", 206, "#EXTM3U\n")
        .ok("http://ok.example/2.m3u8", 206, "#EXTM3U\n");
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![source("s1", "http://src.example/a.m3u")];
    cfg.channel_edits = vec![
        ChannelEdit {
            key: "tvg:cctv1".into(),
            renamed: Some("央视一套".into()),
            hidden: false,
            pinned: true,
            group: Some("综合".into()),
        },
        ChannelEdit {
            key: "tvg:hide".into(),
            renamed: None,
            hidden: true,
            pinned: false,
            group: None,
        },
    ];
    let mut events = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    assert_eq!(outcome.report.hidden_by_edits, 1);
    assert_eq!(outcome.report.items, 1, "被隐藏的频道不进发布");
    let out = outcome.m3u.unwrap_or_default();
    assert!(out.contains("央视一套"), "改名生效：{out}");
    assert!(out.contains("group-title=\"综合\""), "改分组生效：{out}");
    assert!(!out.contains("购物频道"));
}

// ---------------------------------------------------------------------------
// 启动刷新 / 提醒确认 / dismiss
// ---------------------------------------------------------------------------

#[test]
fn should_refresh_on_start_follows_five_rules_in_order() {
    let now = 1_000_000u64;
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![source("s1", "http://a.example/a.m3u")];
    cfg.refresh_on_start = false;
    assert!(!should_refresh_on_start(&cfg, now), "① 开关默认关 → 不允许");

    cfg.refresh_on_start = true;
    cfg.sources.clear();
    cfg.discovery.clear();
    assert!(!should_refresh_on_start(&cfg, now), "② 没有启用源 → 不允许");

    cfg.sources = vec![source("s1", "http://a.example/a.m3u")];
    assert!(
        should_refresh_on_start(&cfg, now),
        "③ 无健康记录（从未成功）→ 允许"
    );

    cfg.health = vec![HealthEntry {
        h: 1,
        s: 0,
        n: 0,
        t: now,
        last_success_t: now - 100,
        notified: 0,
    }];
    cfg.refresh_on_start_ttl_ms = 43_200_000; // 12h
    assert!(
        !should_refresh_on_start(&cfg, now),
        "④ 距上次成功 100s < TTL → 跳过"
    );

    cfg.health[0].last_success_t = now - 43_200; // 正好 TTL 边界（秒）
    assert!(should_refresh_on_start(&cfg, now), "⑤ 超过 TTL → 允许");

    // 只读 last_success_t：t/notified 的变化不影响判定（成功才推进）
    cfg.health[0].last_success_t = now - 10;
    cfg.health[0].notified = 2;
    cfg.health[0].s = 2;
    assert!(
        !should_refresh_on_start(&cfg, now),
        "失败/提醒位不推进启动刷新"
    );

    // 只有 enabled 的发现源也算「有源」
    cfg.sources.clear();
    cfg.discovery = vec![DiscoveryEntry {
        id: "d1".into(),
        kind: "m3u".into(),
        url: "http://a.example/a.m3u".into(),
        enabled: true,
        extract_rules: vec![],
    }];
    cfg.health.clear();
    assert!(should_refresh_on_start(&cfg, now));
    cfg.discovery[0].enabled = false;
    assert!(!should_refresh_on_start(&cfg, now), "停用的发现源不算");
}

#[test]
fn clear_notified_can_target_one_source_or_all() {
    let u1 = "http://a.example/a.m3u";
    let u2 = "http://b.example/b.m3u";
    let mut cfg = SourceConfig::default();
    cfg.health = vec![
        HealthEntry {
            h: fxhash(&normalize_url(u1)),
            s: 1,
            n: 1,
            t: 1,
            last_success_t: 0,
            notified: 1,
        },
        HealthEntry {
            h: fxhash(&normalize_url(u2)),
            s: 2,
            n: 5,
            t: 2,
            last_success_t: 0,
            notified: 2,
        },
    ];
    assert_eq!(clear_notified(&mut cfg, Some(u1)), 1);
    assert_eq!(cfg.health[0].notified, 0);
    assert_eq!(cfg.health[1].notified, 2, "只清指定源");
    assert_eq!(clear_notified(&mut cfg, None), 1);
    assert_eq!(cfg.health[1].notified, 0);
    assert_eq!(clear_notified(&mut cfg, None), 0, "已清空再清返回 0");
}

#[test]
fn dismiss_url_is_normalized_and_idempotent() {
    let mut cfg = SourceConfig::default();
    assert!(dismiss_url(&mut cfg, "http://D.example/x.m3u#frag"));
    assert_eq!(cfg.dismissed, vec!["http://d.example/x.m3u".to_string()]);
    assert!(
        !dismiss_url(&mut cfg, "http://d.example/x.m3u"),
        "重复 dismiss 不新增"
    );
    assert_eq!(cfg.dismissed.len(), 1);
}

// ---------------------------------------------------------------------------
// 配置校验 / 往返 / 事件与命令契约
// ---------------------------------------------------------------------------

#[test]
fn validate_config_rejects_bad_ranges_bad_regex_and_oversize() {
    let mut cfg = SourceConfig::default();
    assert!(validate_config(&cfg).is_ok(), "默认配置必须合法");

    cfg.normalize.keep_max_v4 = 0;
    assert!(validate_config(&cfg).unwrap_err().contains("keepMaxV4"));
    cfg.normalize.keep_max_v4 = 3;

    cfg.probe.per_channel_max = 21;
    assert!(validate_config(&cfg).unwrap_err().contains("perChannelMax"));
    cfg.probe.per_channel_max = 5;

    cfg.probe.fail_codes = vec![99];
    assert!(validate_config(&cfg).unwrap_err().contains("failCodes"));
    cfg.probe.fail_codes = vec![403];

    let mut s = source("s1", "http://a.example/a.m3u");
    s.priority = 101;
    cfg.sources = vec![s];
    assert!(validate_config(&cfg).unwrap_err().contains("priority"));
    cfg.sources.clear();

    cfg.alias_regex = vec!["(unclosed".into()];
    assert!(validate_config(&cfg).unwrap_err().contains("正则"));
    cfg.alias_regex = vec![r"^CCTV[- ]?(\d+)=>(央视$1)".into()];
    assert!(
        validate_config(&cfg).is_ok(),
        "pattern=>replacement 写法应通过校验"
    );

    // 32 KiB 上限：大量别名触发
    let mut big = SourceConfig::default();
    for i in 0..600 {
        big.aliases.insert(
            format!("频道别名键-超长测试条目-{i}-占位"),
            format!("映射到的目标频道名称-超长测试-{i}-占位"),
        );
    }
    let err = validate_and_serialize(&big).unwrap_err();
    assert!(err.contains("上限"), "{err}");
    let (text, bytes) = validate_and_serialize(&cfg).unwrap();
    assert_eq!(bytes, text.len());
    assert!(bytes <= CONFIG_MAX_BYTES);
}

#[test]
fn config_roundtrip_uses_camel_case_and_health_snake_fields() {
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![source("s1", "http://a.example/a.m3u")];
    cfg.health = vec![HealthEntry {
        h: 42,
        s: 1,
        n: 2,
        t: 100,
        last_success_t: 90,
        notified: 1,
    }];
    let (text, _) = validate_and_serialize(&cfg).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["refreshOnStart"], json!(false), "默认关");
    assert_eq!(v["refreshOnStartTtlMs"], json!(43_200_000));
    assert_eq!(v["normalize"]["keepMaxV4"], json!(3));
    assert_eq!(v["limits"]["maxPerDiscover"], json!(100));
    assert_eq!(v["sources"][0]["priority"], json!(0));
    let h = &v["health"][0];
    assert_eq!(
        h["last_success_t"],
        json!(90),
        "health 字段保持 snake（schema 原文）"
    );
    assert!(h.get("lastSuccessT").is_none());
    assert_eq!(h["notified"], json!(1));

    let (back, migrated) = parse_config_json(&v).unwrap();
    assert!(!migrated);
    assert_eq!(back.health, cfg.health);
    assert_eq!(back.sources, cfg.sources);
    assert_eq!(back, cfg, "config_to_json → parse_config_json 应无损往返");
}

#[test]
fn parse_config_json_marks_v1_as_migrated_and_fills_defaults() {
    let old = json!({
        "version": 1,
        "sources": [{"id": "s1", "url": "http://a.example/a.m3u"}],
        "health": [{"h": 7, "s": 1, "n": 1, "t": 10}]
    });
    let (cfg, migrated) = parse_config_json(&old).unwrap();
    assert!(migrated, "缺 refreshOnStart / health.notified 视为旧版");
    assert_eq!(cfg.refresh_on_start, false, "启动刷新默认关");
    assert_eq!(cfg.refresh_on_start_ttl_ms, 43_200_000);
    assert_eq!(cfg.sources[0].kind, "m3u", "缺省 kind");
    assert!(cfg.sources[0].enabled, "缺省 enabled=true");
    assert_eq!(cfg.health[0].last_success_t, 0);
    assert_eq!(cfg.health[0].notified, 0);
    assert_eq!(cfg.probe.level, "L1");
    assert_eq!(cfg.probe.concurrency, 4);
    assert_eq!(cfg.limits.timeout_ms, 15_000);

    // 新版全字段 → migrated=false
    let fresh = config_to_json(&SourceConfig::default());
    let (_cfg, migrated) = parse_config_json(&fresh).unwrap();
    assert!(!migrated);
}

#[test]
fn source_events_expose_progress_and_alert_topics_and_flat_payloads() {
    let p = SourceEvent::Progress {
        plugin: PLUGIN_ID.into(),
        stage: "probe".into(),
        done: 2,
        total: 5,
    };
    assert_eq!(p.topic(), "source:progress");
    assert_eq!(p.payload()["stage"], json!("probe"));
    assert_eq!(p.payload()["done"], json!(2));
    assert_eq!(p.payload()["total"], json!(5));

    let a = SourceEvent::Alert {
        plugin: PLUGIN_ID.into(),
        level: 2,
        source_ids: vec!["http://a.example/a.m3u".into()],
    };
    assert_eq!(a.topic(), "source:alert");
    assert_eq!(a.payload()["level"], json!(2));
    assert_eq!(a.payload()["sourceIds"][0], json!("http://a.example/a.m3u"));
    assert_eq!(a.payload()["plugin"], json!(PLUGIN_ID));
}

#[test]
fn seven_kernel_source_commands_are_shared_and_the_two_network_ones_are_shell_side() {
    use fluxhub::shell::host_api::SHARED_COMMANDS;
    for cmd in [
        "source_config_get",
        "source_config_set",
        "source_candidate_dismiss",
        "source_rollback",
        "source_refresh_pause",
        "source_refresh_resume",
        "source_alert_ack",
    ] {
        assert!(SHARED_COMMANDS.contains(&cmd), "内核共享命令缺少 {cmd}");
    }
    for cmd in ["source_discover", "source_refresh"] {
        assert!(
            !SHARED_COMMANDS.contains(&cmd),
            "{cmd} 必须由壳侧注入 transport 实现，不能进共享表"
        );
    }
}

// ---------------------------------------------------------------------------
// R68：Relay 目录 JSON（`/sub/catalog.json`）作为可导入源
//
// 背景：中枢 `/sub/catalog.json` 下发 `alt_urls`（全量备选线路）、`status`、`score`，
// 而 m3u 出口每条频道被 `RELAY_SUB_MAX_LINKS_PER_CHANNEL` 截到 3 行。客户端此前只认
// m3u / txt，catalog 根本无法导入；且 UI 把源登记成 `m3u`，JSON 被当 m3u 解析 → 0 条。
// ---------------------------------------------------------------------------

#[test]
fn discover_accepts_catalog_kind_as_direct_candidate() {
    // catalog 与 m3u / txt 同属「直入候选」：discover 只登记地址，解析在 refresh 里按 kind 分派。
    // 不补这个分支，discover 会把它当未知 kind 报错，发现源这条路就断了。
    let mut cfg = SourceConfig::default();
    cfg.discovery = vec![DiscoveryEntry {
        id: "d-cat".into(),
        kind: "catalog".into(),
        url: "http://relay.example/sub/catalog.json?key=k".into(),
        enabled: true,
        extract_rules: vec![],
    }];
    let mut t = Stub::new();
    let res = discover(&mut t, &cfg);
    assert!(
        !res.errors.iter().any(|e| e.contains("未知 kind")),
        "catalog 不应被当成未知 kind：{:?}",
        res.errors
    );
    assert_eq!(res.candidates.len(), 1, "{:?}", res.candidates);
    assert_eq!(res.candidates[0].kind, "catalog", "候选必须保留 catalog 类型，采纳后才走 JSON 解析");
    assert!(t.calls.is_empty(), "直入候选不应先去拉内容");
}

const RELAY_CATALOG: &str = r#"{"app":"FluxHub Relay","count":2,"items":[
{"id":"rh:综合演示1|演示频道","title":"综合演示1","group":"演示频道","logo":"http://l.example/1.png","url":"http://a.example/1","alt_urls":["http://b.example/1","http://a.example/1"],"hint_kind":"live","score":0.9,"status":"ok","source_id":"src-demo"},
{"id":"rh:影视演示2|演示频道","title":"影视演示2","group":"演示频道","url":"http://a.example/2","alt_urls":[],"hint_kind":"live","score":0.8,"status":"bad","source_id":"src-demo"}]}"#;

#[test]
fn catalog_json_expands_alt_urls_into_same_id_lines() {
    let items = parse_catalog_json(RELAY_CATALOG);
    assert_eq!(
        items.len(),
        3,
        "2 条主线路 + 1 条备选（与主地址重复的那条被去重）: {items:?}"
    );
    assert!(
        items.iter().all(|i| i.kind == SourceKind::Live),
        "这两条 hint_kind 都是 live → 仍是 Live（v2.19 起类型由 hint_kind 决定，不再一律写死 Live）"
    );
    let first: Vec<_> = items
        .iter()
        .filter(|i| i.id == "rh:综合演示1|演示频道")
        .collect();
    assert_eq!(first.len(), 2, "主地址与备选必须同 id，才归并成一个频道");
    assert_eq!(first[0].url, "http://a.example/1");
    assert_eq!(first[1].url, "http://b.example/1");
    assert_eq!(first[0].title, "综合演示1");
    assert_eq!(first[0].group.as_deref(), Some("演示频道"));
    assert_eq!(first[0].logo.as_deref(), Some("http://l.example/1.png"));
    assert!(!first[0].need_resolve);
    assert_eq!(
        items
            .iter()
            .filter(|i| i.id == "rh:影视演示2|演示频道")
            .count(),
        1,
        "无 alt_urls 的只有一条"
    );
}

#[test]
fn catalog_and_m3u_paths_yield_the_same_channel_identity() {
    // 同一个中枢频道：走 catalog 与走 m3u 必须拿到同一个 id 与同一个归并键，
    // 否则屏蔽 / 改名 / 收藏 / 进度会按导入路径分裂成两套。
    let body = m3u(&[m3u_line(
        "rh:综合演示1|演示频道",
        "综合演示1",
        "演示频道",
        "http://a.example/1",
    )]);
    let from_m3u = fluxhub::plugins::core_m3u::parse_m3u(&body);
    let from_cat = parse_catalog_json(RELAY_CATALOG);
    assert_eq!(from_m3u[0].id, from_cat[0].id, "两路径条目 id 必须同键");
    assert_eq!(
        channel_key(&from_m3u[0].id, &from_m3u[0].title),
        channel_key(&from_cat[0].id, &from_cat[0].title),
        "归并键也必须一致"
    );
}

#[test]
fn catalog_json_tolerates_missing_id_and_bad_payload() {
    let no_id = r#"{"items":[{"title":"T","url":"http://a.example/9"}]}"#;
    let a = parse_catalog_json(no_id);
    let b = parse_catalog_json(no_id);
    assert_eq!(a.len(), 1);
    assert!(
        a[0].id.starts_with("m3u-"),
        "缺 id 按 m3u 同规则回落哈希：{}",
        a[0].id
    );
    assert_eq!(a[0].id, b[0].id, "同一线路两次解析必须同 id");
    assert!(parse_catalog_json("not json").is_empty());
    assert!(parse_catalog_json(r#"{"items":null}"#).is_empty());
    assert!(parse_catalog_json("{}").is_empty());
    assert!(
        parse_catalog_json(r#"{"items":[{"id":"x"}]}"#).is_empty(),
        "没有 url 的条目跳过，不产出空地址频道"
    );
}

/// v2.19：catalog 的 `hint_kind` 决定条目类型，`epg` 整条不进清单。
///
/// 在此之前这两条约束都不成立：类型一律写死 `Live`，于是音乐流被当成直播信号
/// 套上断流恢复逻辑；节目单 `.xml` 地址则变成"点开就播一段 XML"的假频道。
#[test]
fn catalog_json_kind_follows_hint_kind_and_drops_epg() {
    let doc = r#"{"items":[
{"id":"rh:音乐|音乐","title":"音乐","url":"http://a/m.flac","hint_kind":"music"},
{"id":"rh:电影|点播","title":"电影","url":"http://a/v.mp4","alt_urls":["http://b/v.mp4"],"hint_kind":"vod"},
{"id":"rh:节目单|元数据","title":"节目单","url":"http://a/e.xml","hint_kind":"epg"},
{"id":"rh:不明|其它","title":"不明","url":"http://a/o.m3u8","hint_kind":"other"},
{"id":"rh:没声明|其它","title":"没声明","url":"http://a/n.m3u8"}]}"#;
    let items = parse_catalog_json(doc);
    let seen: Vec<(&str, &str)> = items
        .iter()
        .map(|i| (i.id.as_str(), i.kind.as_str()))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("rh:音乐|音乐", "vod"),
            ("rh:电影|点播", "vod"),
            ("rh:电影|点播", "vod"),
            ("rh:不明|其它", "live"),
            ("rh:没声明|其它", "live"),
        ],
        "music / vod → vod，epg 丢弃，other 与缺省 → live"
    );
    // 备选线路跟随主线路：同一频道的主备不能分成两套类型。
    let movie: Vec<_> = items.iter().filter(|i| i.id == "rh:电影|点播").collect();
    assert_eq!(movie.len(), 2, "主地址 + 备选地址");
    assert!(movie.iter().all(|i| i.kind == SourceKind::Vod));
    // epg 的地址一条都不能漏进来。
    assert!(
        !items.iter().any(|i| i.url.ends_with("e.xml")),
        "节目单地址不得进入源清单: {items:?}"
    );
}

#[test]
fn refresh_accepts_catalog_kind_source_and_merges_lines_into_channels() {
    // 锁死 R68 修的断层：源 kind 为 catalog 时必须真的走 JSON 解析。
    // 以前源被登记成 m3u，JSON 文本进 parse_m3u → 0 条，等于白导。
    let url = "http://relay.example/sub/catalog.json?key=k";
    let mut t = Stub::new()
        .ok200(url, RELAY_CATALOG)
        .ok("http://a.example/1", 206, "#EXTM3U\n")
        .ok("http://b.example/1", 206, "#EXTM3U\n")
        .ok("http://a.example/2", 206, "#EXTM3U\n");
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![SourceEntry {
        kind: "catalog".into(),
        ..source("s-cat", url)
    }];

    let mut events: Vec<SourceEvent> = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    let rep = &outcome.report;

    assert_eq!(rep.fetched, 1, "源应拉到并解析成功：{rep:?}");
    assert_eq!(rep.failed, 0, "catalog 源不应报解析失败");
    assert_eq!(rep.probed, 3, "3 条线路（1 主 + 1 备 + 1 主）都进验效：{rep:?}");
    assert_eq!(rep.probe_passed, 3, "三条线路都通过验效：{rep:?}");
    // `items` 是**保留线路数**，不是频道数：三条线路都通过，就都留着。
    assert_eq!(rep.items, 3, "{rep:?}");
    assert_eq!(rep.groups, 1, "两个频道同属一个分组：{rep:?}");
    assert!(rep.published, "有可用条目即发布");

    // 关键：同一个频道 id 在结果里出现两条线路 → `alt_urls` 真的进来了，
    // 并且按中枢给的同一把键归并到同一频道名下（不是两个平行频道）。
    let pl = rep.playlist.as_ref().expect("发布时附播放列表");
    let arr = pl
        .get("items")
        .and_then(|v| v.as_array())
        .expect("playlist.items");
    let c1 = arr
        .iter()
        .filter(|i| i["id"] == json!("rh:综合演示1|演示频道"))
        .count();
    let c2 = arr
        .iter()
        .filter(|i| i["id"] == json!("rh:影视演示2|演示频道"))
        .count();
    assert_eq!(c1, 2, "第一频道 = 主线路 + 备选线路共 2 条：{arr:?}");
    assert_eq!(c2, 1, "无 alt_urls 的频道只有 1 条：{arr:?}");
}

/// v2.19：类型必须穿过 refresh 的「合并 → 重拼 M3U → 重新解析 → to_json」整段。
///
/// 只测入口 `parse_catalog_json` 是不够的：这条链上有四处都会把 kind 丢掉
/// （`NormLine`、`Merged`、重拼的 M3U、`Playlist::to_json`）。任何一处漏了，
/// 前端拿到的条目就还是看不出类型，前面几层白做。
#[test]
fn refresh_publishes_kind_into_m3u_and_playlist() {
    let url = "http://relay.example/sub/catalog.json?key=k";
    let body = r#"{"items":[
{"id":"rh:音乐台|音乐","title":"音乐台","group":"音乐","url":"http://a.example/m1.flac","hint_kind":"music","status":"ok"},
{"id":"rh:电影|点播","title":"电影","group":"点播","url":"http://a.example/v1.mp4","hint_kind":"vod","status":"ok"},
{"id":"rh:节目单|元数据","title":"节目单","group":"元数据","url":"http://a.example/e.xml","hint_kind":"epg","status":"ok"}]}"#;
    let mut t = Stub::new()
        .ok200(url, body)
        .ok("http://a.example/m1.flac", 206, "")
        .ok("http://a.example/v1.mp4", 206, "");
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![SourceEntry {
        kind: "catalog".into(),
        ..source("s-cat", url)
    }];

    let mut events: Vec<SourceEvent> = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    let rep = &outcome.report;
    // 三条线路进清单（epg 那条在解析层就被丢掉了，所以不是 3 条频道）。
    assert_eq!(rep.items, 2, "epg 条目不得进入发布物：{rep:?}");

    // ① 重拼出的 M3U 必须带类型——否则下一步 `from_bytes` 重新解析时又回落成直播。
    let m3u = outcome.m3u.as_ref().expect("发布时应有 M3U 文本");
    assert!(
        m3u.contains("fluxhub-kind=\"vod\""),
        "重拼的 M3U 应保留类型: {m3u}"
    );
    assert!(
        !m3u.contains("e.xml"),
        "节目单地址不得出现在发布物里: {m3u}"
    );

    // ② 最终回给前端的播放列表条目也要带 kind（这一层是 to_json）。
    let pl = rep.playlist.as_ref().expect("发布时附播放列表");
    let arr = pl
        .get("items")
        .and_then(|v| v.as_array())
        .expect("playlist.items");
    assert_eq!(arr.len(), 2, "{arr:?}");
    assert!(
        arr.iter().all(|i| i["kind"] == json!("vod")),
        "音乐与电影都应落成 vod（不是 live）: {arr:?}"
    );
}

#[test]
fn catalog_hints_map_known_status_only() {
    let h = parse_catalog_hints(RELAY_CATALOG);
    assert_eq!(h.len(), 2, "两个频道各一条结论：{h:?}");
    assert_eq!(h["rh:综合演示1|演示频道"], 0, "ok → 0");
    assert_eq!(h["rh:影视演示2|演示频道"], 2, "bad → 2");

    // 只有 ok / pending / bad 三态被承认。别的状态一律当"中枢没意见"——
    // 缺失绝不能默认成 ok，那会把"没表态"读成"表态说好"。
    assert!(
        parse_catalog_hints(
            r#"{"items":[{"id":"rh:x|g","url":"http://x.example/1","status":"weird"}]}"#
        )
        .is_empty(),
        "未知状态不插入"
    );
    assert!(
        parse_catalog_hints(r#"{"items":[{"id":"rh:x|g","url":"http://x.example/1"}]}"#).is_empty(),
        "缺 status 不插入"
    );
    assert!(
        parse_catalog_hints(r#"{"items":[{"id":"rh:x|g","status":"bad"}]}"#).is_empty(),
        "缺 url 的条目不成立"
    );

    // 缺 id 时的回落规则必须与 parse_catalog_json 完全一致，否则 hint 挂不到任何线路上。
    let no_id = r#"{"items":[{"url":"http://z.example/1","status":"bad"}]}"#;
    let items = parse_catalog_json(no_id);
    let hints = parse_catalog_hints(no_id);
    assert_eq!(items.len(), 1);
    assert_eq!(
        hints.get(&items[0].id),
        Some(&2),
        "回落 id 必须同键：{items:?} {hints:?}"
    );
}

#[test]
fn refresh_reports_relay_hints_without_touching_liveness() {
    // R70：中枢的 status 只作诊断进报告，**不参与去留**。
    // 探活失败的线路该丢还是丢；中枢说 bad、本机探活通过的线路必须照常保留并留痕。
    let url = "http://relay.example/sub/catalog.json?key=k";
    let mut t = Stub::new()
        .ok200(url, RELAY_CATALOG)
        .ok("http://a.example/1", 206, "#EXTM3U\n")
        .ok("http://b.example/1", 206, "#EXTM3U\n")
        .ok("http://a.example/2", 206, "#EXTM3U\n");
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![SourceEntry {
        kind: "catalog".into(),
        ..source("s-cat", url)
    }];

    let mut events: Vec<SourceEvent> = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    let rep = &outcome.report;

    assert_eq!(rep.relay_hinted, 3, "3 条线路都拿到了中枢结论：{rep:?}");
    assert_eq!(rep.relay_bad, 1, "只有「影视演示2」被判坏：{rep:?}");
    assert_eq!(
        rep.relay_beats_hint, 1,
        "它本机探活通过 → 中枢那台的判断在本机不成立：{rep:?}"
    );
    assert_eq!(
        rep.items, 3,
        "中枢说坏不删线路，本机实测说了算：{rep:?}"
    );
}

#[test]
fn m3u_source_never_invents_relay_hints() {
    // m3u 出口没有线路级结论，不得凭空造一份出来。
    let url = "http://plain.example/list.m3u";
    let body = m3u(&[m3u_line("cctv1", "CCTV1", "央视", "http://p.example/1")]);
    let mut t = Stub::new()
        .ok200(url, &body)
        .ok("http://p.example/1", 206, "#EXTM3U\n");
    let mut cfg = SourceConfig::default();
    cfg.sources = vec![source("s-m3u", url)];

    let mut events: Vec<SourceEvent> = Vec::new();
    let outcome = {
        let mut emit = collect_events(&mut events);
        refresh(&mut t, &mut cfg, None, &mut Default::default(), &mut emit)
    };
    let rep = &outcome.report;
    assert_eq!(rep.relay_hinted, 0, "m3u 源不该有中枢结论：{rep:?}");
    assert_eq!(rep.relay_bad, 0, "{rep:?}");
    assert_eq!(rep.relay_beats_hint, 0, "{rep:?}");
}
