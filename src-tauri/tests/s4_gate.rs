//! S4 源扩容门禁：四类源可切换可解析 + 单/双列 + 单引擎 mpv 选路。
//!
//! 所有网络都走 `StubTransport`/`BoxBridge` 固定应答，测试不联网、不依赖显示。
use fluxhub::kernel::input::feedback::CENTER_TOLERANCE_PX;
use fluxhub::kernel::manifest::validate;
use fluxhub::kernel::storage::Storage;
use fluxhub::plugins::s4_sources::{
    LibreTvSource, XtreamConfig, XtreamSource, SOURCE_SEP, XTREAM_SERIES_MAX_BYTES,
};
use fluxhub::plugins::s4_tvbox::{BoxBridge, BoxSource, DOM_MARKERS};
use fluxhub::seam::source::{
    filter_items, is_direct_playable, needs_resolve, scheme_of, validate_item, HttpRequest,
    HttpResponse, ListRequest, SourceBrand, SourceError, SourceEvent, SourcePage, SourceProvider,
    SourceTransport, TransportError, PLAYABLE_SCHEMES,
};
use fluxhub::seam::{SourceItem, SourceKind};
use fluxhub::shell::engine_select::{plan, EngineId, EngineRegistry};
use fluxhub::shell::s2f::list_layout::*;
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// 传输桩
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Stub {
    map: HashMap<String, String>,
    calls: Vec<String>,
    headers: Vec<Vec<(String, String)>>,
    /// 按调用顺序返回的状态码序列（长度 >1 时逐个弹出，剩 1 个后固定复用）；未配置默认 200。
    statuses: HashMap<String, std::collections::VecDeque<u16>>,
    /// 每个 URL 的响应头（`Retry-After` 等，差异报告 #6）。
    resp_headers: HashMap<String, Vec<(String, String)>>,
}

impl Stub {
    fn new() -> Self {
        Self::default()
    }
    fn with(mut self, url: &str, body: &str) -> Self {
        self.map.insert(url.to_string(), body.to_string());
        self
    }
    fn add(&mut self, url: &str, body: &str) {
        self.map.insert(url.to_string(), body.to_string());
    }
    fn with_header(mut self, url: &str, name: &str, value: &str) -> Self {
        self.resp_headers
            .entry(url.to_string())
            .or_default()
            .push((name.to_string(), value.to_string()));
        self
    }
    fn with_status_seq(mut self, url: &str, seq: &[u16], body: &str) -> Self {
        self.map.insert(url.to_string(), body.to_string());
        self.statuses
            .insert(url.to_string(), seq.iter().copied().collect());
        self
    }
}

impl SourceTransport for Stub {
    fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.calls.push(req.url.clone());
        self.headers.push(req.headers.clone());
        match self.map.get(&req.url) {
            Some(b) => {
                let status = match self.statuses.get_mut(&req.url) {
                    Some(q) if q.len() > 1 => q.pop_front().unwrap_or(200),
                    Some(q) => q.front().copied().unwrap_or(200),
                    None => 200,
                };
                Ok(HttpResponse {
                    status,
                    body: b.clone(),
                    headers: self.resp_headers.get(&req.url).cloned().unwrap_or_default(),
                })
            }
            None => Err(TransportError::Network(format!("stub miss: {}", req.url))),
        }
    }
}

fn item(id: &str, url: &str) -> SourceItem {
    SourceItem {
        id: id.into(),
        kind: SourceKind::Live,
        title: "CCTV-1".into(),
        url: url.into(),
        group: None,
        logo: None,
        need_resolve: false,
    }
}

fn api(action: &str, extra: &str) -> String {
    format!("http://h/player_api.php?username=u&password=p&action={action}{extra}")
}

fn xtream() -> XtreamSource {
    xtream_with_live_ext("ts")
}

fn xtream_with_live_ext(live_ext: &str) -> XtreamSource {
    XtreamSource::new(XtreamConfig {
        base: "http://h".into(),
        username: "u".into(),
        password: "p".into(),
        live_ext: live_ext.into(),
        vod_ext: "mkv".into(),
        series_ext: "mkv".into(),
    })
}

/// 账号信息（`player_api.php` 无 action）：差异报告 #8 起直播列表前会拉一次取 `allowed_output_formats`。
fn account_url() -> String {
    "http://h/player_api.php?username=u&password=p".to_string()
}

fn account_body(formats_json: &str) -> String {
    format!(r#"{{"user_info":{{"auth":1,"status":"Active","allowed_output_formats":{formats_json}}}}}"#)
}

fn stub_xtream_live() -> Stub {
    Stub::new()
        .with(&account_url(), &account_body(r#"["ts","m3u8"]"#))
        .with(&api("get_live_categories", ""), r#"[{"category_id":"1","category_name":"央视"}]"#)
        .with(&api("get_live_streams", ""), r#"[{"stream_id":"101","name":"CCTV-1 综合","stream_icon":"http://logo/1.png","category_id":"1","epg_channel_id":"cctv1"}]"#)
}

/// R2 三类搜索用的三类桩：live + vod + series 各一条都含 "CCTV"。
fn stub_xtream_three() -> Stub {
    Stub::new()
        .with(&account_url(), &account_body(r#"["ts","m3u8"]"#))
        .with(&api("get_live_categories", ""), r#"[{"category_id":"1","category_name":"央视"}]"#)
        .with(&api("get_live_streams", ""), r#"[{"stream_id":"101","name":"CCTV-1 综合","stream_icon":"http://logo/1.png","category_id":"1","epg_channel_id":"cctv1"}]"#)
        .with(&api("get_vod_categories", ""), r#"[{"category_id":"2","category_name":"电影"}]"#)
        .with(&api("get_vod_streams", ""), r#"[{"stream_id":"201","name":"CCTV 纪录电影","container_extension":"mp4","category_id":"2"}]"#)
        .with(&api("get_series_categories", ""), r#"[{"category_id":"3","category_name":"剧集"}]"#)
        .with(&api("get_series", ""), r#"[{"series_id":"301","name":"CCTV 纪录片剧集","cover":"http://p","category_id":"3"}]"#)
}

// ---------------------------------------------------------------------------
// S4-A 缝契约
// ---------------------------------------------------------------------------

#[test]
fn seam_validation_filters_bad_items_without_dropping_batch() {
    let good = item("ch-1", "http://h/a.m3u8");
    let bad_scheme = item("ch-2", "javascript:alert(1)");
    let bad_title = SourceItem {
        title: " ".into(),
        ..item("ch-3", "http://h/b.ts")
    };
    let bad_traversal = item("ch-4", "file:///a/../secret");
    assert!(validate_item(&good).is_ok());
    assert!(validate_item(&bad_scheme).is_err());
    assert!(validate_item(&bad_title).is_err());
    assert!(validate_item(&bad_traversal).is_err());
    let (ok, bad) = filter_items(vec![good.clone(), bad_scheme, bad_title, bad_traversal]);
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].id, "ch-1");
    assert_eq!(bad.len(), 3, "坏条目只丢弃不中断整批");
    assert!(PLAYABLE_SCHEMES.contains(&scheme_of("udp://239.1.1.1").as_str()));
}

#[test]
fn resolve_hint_and_event_payload() {
    let direct = item("a", "http://h/a.m3u8");
    let indirect = item(
        "b",
        "http://h/player_api.php?action=get_series_info&series_id=9",
    );
    assert!(is_direct_playable(&direct.url));
    assert!(!needs_resolve(&direct));
    assert!(needs_resolve(&indirect), "API 地址必须二次解析");
    let forced = SourceItem {
        need_resolve: true,
        ..direct.clone()
    };
    assert!(needs_resolve(&forced));
    let ev = SourceEvent::Loaded {
        plugin: "com.acme.xtream".into(),
        brand: "xtream".into(),
        count: 2,
        elapsed_ms: 41,
    };
    assert_eq!(ev.topic(), "source:loaded");
    assert_eq!(ev.payload()["count"], 2);
    let err = SourceEvent::Error {
        plugin: "x".into(),
        code: "E_SOURCE_AUTH".into(),
        message: "expired".into(),
    };
    assert_eq!(err.topic(), "source:error");
    assert_eq!(SourceError::Auth.code(), "E_SOURCE_AUTH");
}

// ---------------------------------------------------------------------------
// S4-B XTream
// ---------------------------------------------------------------------------

#[test]
fn xtream_auth_failure_is_not_an_empty_success() {
    let mut src = xtream();
    let mut t = Stub::new().with(
        &api("get_live_categories", ""),
        r#"{"user_info":{"auth":0,"status":"Expired"}}"#,
    );
    let err = src.list(&mut t, &ListRequest::default()).unwrap_err();
    assert_eq!(err, SourceError::Auth);
    assert_eq!(err.code(), "E_SOURCE_AUTH");
}

#[test]
fn xtream_live_list_builds_direct_urls_and_keeps_epg_ids() {
    let mut src = xtream();
    let mut t = stub_xtream_live();
    let page = src.list(&mut t, &ListRequest::default()).unwrap();
    assert_eq!(page.items.len(), 1);
    let i = &page.items[0];
    assert_eq!(i.title, "CCTV-1 综合");
    assert_eq!(i.url, "http://h/live/u/p/101.ts", "直播直链按模板拼接");
    assert_eq!(i.group.as_deref(), Some("央视"));
    assert_eq!(i.logo.as_deref(), Some("http://logo/1.png"));
    assert!(!i.need_resolve);
    assert_eq!(
        src.epg_ids.get("xtream-live-101").map(String::as_str),
        Some("cctv1"),
        "EPG 与 XMLTV 共存"
    );
    assert_eq!(i.kind, SourceKind::Live);
    assert!(t.calls.contains(&api("get_live_categories", "")));
    assert!(t.calls.contains(&api("get_live_streams", "")));
}

#[test]
fn xtream_vod_and_series_entries() {
    let mut src = xtream();
    let mut t = Stub::new()
        .with(&api("get_vod_categories", ""), r#"[{"category_id":"2","category_name":"电影"}]"#)
        .with(&api("get_vod_streams", ""), r#"[{"stream_id":"201","name":"电影 A","container_extension":"mp4","category_id":"2"}]"#)
        .with(&api("get_series_categories", ""), r#"[{"category_id":"3","category_name":"剧集"}]"#)
        .with(&api("get_series", ""), r#"[{"series_id":"301","name":"剧集 B","cover":"http://p","category_id":"3"}]"#);
    let vod = src
        .list(
            &mut t,
            &ListRequest {
                category: Some("vod".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(vod.items.len(), 1);
    assert_eq!(
        vod.items[0].url, "http://h/movie/u/p/201.mp4",
        "container_extension 覆盖默认后缀"
    );
    let series = src
        .list(
            &mut t,
            &ListRequest {
                category: Some("series".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(series.items.len(), 1);
    assert!(series.items[0].need_resolve, "剧集必须走 ResolveSeries");
    assert!(series.items[0].url.contains("action=get_series_info"));
}

#[test]
fn xtream_resolve_series_and_first_episode_play_target() {
    let mut src = xtream();
    let info = r#"{"episodes":{"1":[{"id":"502","episode_num":"2","title":"第二集"},{"id":"501","episode_num":"1","title":"第一集"}],"2":[{"id":"601","episode_num":"1","title":"S2E1"}]},"info":{"name":"剧集 B","plot":"剧情"}}"#;
    let mut t = Stub::new().with(&api("get_series_info", "&series_id=301"), info);
    let eps = src.get_episodes(&mut t, "301").unwrap();
    assert_eq!(eps.len(), 3);
    assert_eq!(eps[0].number, 1, "按季+集排序，乱序 JSON 也要归位");
    assert_eq!(eps[0].url, "http://h/series/u/p/501.mkv");
    assert!(!eps[0].need_resolve);
    let meta = serde_json::json!({ "info": { "name": "剧集 B", "plot": "剧情" }, "episodes": { "1": [{}, {}] } });
    assert_eq!(
        src.parse_meta(&meta, "xtream-series-301").episode_count,
        Some(2)
    );

    let entry = SourceItem {
        id: "xtream-series-301".into(),
        kind: SourceKind::Vod,
        title: "剧集 B".into(),
        url: api("get_series_info", "&series_id=301"),
        group: None,
        logo: None,
        need_resolve: true,
    };
    let target = src.resolve_play(&mut t, &entry).unwrap();
    assert_eq!(
        target.url, "http://h/series/u/p/501.mkv",
        "resolve_play 默认落到第一集"
    );
    assert!(target.headers.iter().any(|(k, _)| k == "User-Agent"));
}

#[test]
fn xtream_search_filters_client_side() {
    let mut src = xtream();
    let mut t = stub_xtream_three();
    let hit = src.search(&mut t, "cctv", 1).unwrap();
    let ids: Vec<&str> = hit.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["xtream-live-101", "xtream-vod-201", "xtream-series-301"],
        "R2：三类依次命中（live → vod → series）"
    );
    assert_eq!(hit.total, Some(3));
    assert!(!hit.has_more);
    let miss = src.search(&mut t, "不存在的台", 1).unwrap();
    assert!(miss.items.is_empty());
    assert_eq!(src.get_stream(&mut t, "101").unwrap().id, "xtream-live-101");
}

#[test]
fn xtream_search_dedups_same_id_across_rows() {
    // 同一类别里同 id 重复出现（服务器重复行）只保留一条；跨类别命中数不重复计。
    let mut src = xtream();
    let mut t = Stub::new()
        .with(&api("get_live_categories", ""), r#"[{"category_id":"1","category_name":"央视"}]"#)
        .with(&api("get_live_streams", ""), r#"[]"#)
        .with(&api("get_vod_categories", ""), r#"[{"category_id":"2","category_name":"电影"}]"#)
        .with(&api("get_vod_streams", ""), r#"[{"stream_id":"201","name":"重复片","container_extension":"mp4","category_id":"2"},{"stream_id":"201","name":"重复片","container_extension":"mp4","category_id":"2"}]"#)
        .with(&api("get_series_categories", ""), r#"[{"category_id":"3","category_name":"剧集"}]"#)
        .with(&api("get_series", ""), r#"[]"#);
    let hit = src.search(&mut t, "重复", 1).unwrap();
    assert_eq!(hit.items.len(), 1, "同 id 去重后只剩一条");
    assert_eq!(hit.items[0].id, "xtream-vod-201");
    assert_eq!(hit.total, Some(1));
}

#[test]
fn xtream_search_propagates_any_category_failure() {
    // 任一类别失败整体返回该 Err，不静默降级成「搜不到」。
    let mut src = xtream();
    let mut t = Stub::new()
        .with(&api("get_live_categories", ""), r#"[{"category_id":"1","category_name":"央视"}]"#)
        .with(&api("get_live_streams", ""), r#"[{"stream_id":"101","name":"CCTV-1 综合","category_id":"1"}]"#)
        .with(&api("get_vod_categories", ""), r#"[{"category_id":"2","category_name":"电影"}]"#)
        .with(&api("get_vod_streams", ""), r#"[{"stream_id":"201","name":"CCTV 纪录电影","container_extension":"mp4","category_id":"2"}]"#);
    // 缺 get_series_categories / get_series → 第三类失败
    let err = src.search(&mut t, "cctv", 1).unwrap_err();
    assert!(
        matches!(err, SourceError::Network(_)),
        "缺 series 类别必须返回错误而不是空结果，实际 {err:?}"
    );
}

#[test]
fn xtream_series_meta_uses_series_info_not_vod_info() {
    // P2b：剧集条目（xtream-series-*）的元数据来自 get_series_info（info + episodes），
    // 不能拿 series_id 去调电影接口 get_vod_info。
    let mut src = xtream();
    let mut t = Stub::new().with(
        &api("get_series_info", "&series_id=301"),
        r#"{"info":{"name":"长安剧集","cover":"http://c/301.jpg","plot":"简介","year":"2023","genre":"剧集"},"episodes":{"1":[{"id":"1","episode_num":1,"title":"第1集"},{"id":"2","episode_num":2,"title":"第2集"}]}}"#,
    );
    let m = src.get_meta(&mut t, "xtream-series-301").unwrap();
    assert_eq!(m.title, "长安剧集");
    assert_eq!(m.year.as_deref(), Some("2023"));
    assert_eq!(m.episode_count, Some(2));
    assert!(t.calls.iter().all(|u| u.contains("get_series_info")));
    // 电影条目仍走 get_vod_info（不受影响）
    let mut t2 = Stub::new().with(
        &api("get_vod_info", "&vod_id=201"),
        r#"{"info":{"name":"长安电影","year":"2024"}}"#,
    );
    let mv = src.get_meta(&mut t2, "xtream-vod-201").unwrap();
    assert_eq!(mv.title, "长安电影");
    assert!(t2.calls.iter().all(|u| u.contains("get_vod_info")));
}

#[test]
fn xtream_get_series_oversize_is_rejected_not_silently_truncated() {
    // P2 改进点 ①：get_series 响应超过 XTREAM_SERIES_MAX_BYTES 明确报错（E_SOURCE_PARSE），
    // 不返回空片单冒充成功，也不静默截断成半份片库。
    // 2026-12-26：真实源 3.6 万部剧原始体可达 ~39.35 MB，守卫由 8 MiB 上调到 48 MiB。
    assert_eq!(
        XTREAM_SERIES_MAX_BYTES,
        48 * 1024 * 1024,
        "真实 Xtream 大源 get_series 可到 ~40 MB，上限锁定 48 MiB"
    );
    let mut src = xtream();
    let big = format!("[\"{}\"]", "a".repeat(XTREAM_SERIES_MAX_BYTES));
    assert!(big.len() > XTREAM_SERIES_MAX_BYTES);
    let mut t = Stub::new()
        .with(
            &api("get_series_categories", ""),
            r#"[{"category_id":"3","category_name":"剧集"}]"#,
        )
        .with(&api("get_series", ""), &big);
    let err = src
        .list(
            &mut t,
            &ListRequest {
                category: Some("series".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(
        matches!(err, SourceError::Parse(_)),
        "超限必须是 Parse 错误，实际 {err:?}"
    );
    assert_eq!(err.code(), "E_SOURCE_PARSE");
    let msg = err.to_string();
    assert!(msg.contains("字节上限"), "错误文案要点明字节上限：{msg}");
    // 超限不写缓存：响应恢复正常后同一实例能拿到列表（不被超限结果污染）
    t.add(
        &api("get_series", ""),
        r#"[{"series_id":"301","name":"正常剧集","category_id":"3"}]"#,
    );
    let ok = src
        .list(
            &mut t,
            &ListRequest {
                category: Some("series".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(ok.items.len(), 1);
    assert_eq!(ok.items[0].id, "xtream-series-301");
}

#[test]
fn xtream_list_cache_serves_search_within_ttl_and_refetches_after_expiry() {
    // P2 改进点 ②：一次 search 拉三份列表共 6 次 HTTP（三类各：取分类 + 取列表）；
    // TTL 内再搜、翻页、get_stream 回查都 0 次 HTTP。
    // 首搜 = 6 次（三类各：取分类 + 取列表）+ 1 次账号信息（直播 allowed_output_formats，每源仅一次）
    let mut src = xtream();
    let mut t = stub_xtream_three();
    let a = src.search(&mut t, "cctv", 1).unwrap();
    assert_eq!(t.calls.len(), 7, "首搜：三类各 取分类 + 取列表 + 账号信息 1 次");
    let b = src.search(&mut t, "cctv", 1).unwrap();
    assert_eq!(t.calls.len(), 7, "TTL 内第二次搜索不再发 HTTP");
    assert_eq!(a.items, b.items);
    assert_eq!(a.total, b.total);
    let _ = src.list(&mut t, &ListRequest::default()).unwrap();
    let _ = src.get_stream(&mut t, "101").unwrap();
    assert_eq!(t.calls.len(), 7, "翻页 / get_stream 回查同样命中缓存");

    // 过期后必须重新拉取（TTL 改成 1ms，睡 10ms）；账号信息仍只拉过 1 次
    let mut src2 = xtream();
    src2.list_cache_ttl = std::time::Duration::from_millis(1);
    let mut t2 = stub_xtream_three();
    src2.search(&mut t2, "cctv", 1).unwrap();
    assert_eq!(t2.calls.len(), 7);
    std::thread::sleep(std::time::Duration::from_millis(10));
    src2.search(&mut t2, "cctv", 1).unwrap();
    assert_eq!(t2.calls.len(), 13, "TTL 过期后三类列表各重拉一遍（6 次），账号信息不再重拉");

    // Duration::ZERO = 禁用缓存
    let mut src3 = xtream();
    src3.list_cache_ttl = std::time::Duration::ZERO;
    let mut t3 = stub_xtream_three();
    src3.search(&mut t3, "cctv", 1).unwrap();
    src3.search(&mut t3, "cctv", 1).unwrap();
    assert_eq!(t3.calls.len(), 13, "TTL=0 时每次搜索都重新拉三份列表（6 次），账号信息仍只 1 次");
}

// ---------------------------------------------------------------------------
// Xtream 真实服务端差异（2026-12-26 差异报告 6 项高风险）
// ---------------------------------------------------------------------------

#[test]
fn xtream_auth_string_zero_and_http_401_403_are_auth_errors() {
    let mut src = xtream();
    // 真实面板会把 auth 序列化成字符串："0" / "false" 必须判鉴权失败（旧实现 unwrap_or(1) 会漏判）
    let mut t = Stub::new().with(
        &api("get_live_categories", ""),
        r#"{"user_info":{"auth":"0","status":"Expired"}}"#,
    );
    assert_eq!(
        src.list(&mut t, &ListRequest::default()).unwrap_err(),
        SourceError::Auth
    );
    let mut t = Stub::new().with(
        &api("get_live_categories", ""),
        r#"{"user_info":{"auth":"false","status":"Disabled"}}"#,
    );
    assert_eq!(
        src.list(&mut t, &ListRequest::default()).unwrap_err(),
        SourceError::Auth
    );
    // 字符串 "1" 正常通过
    let mut src_ok = xtream();
    let mut t_ok = Stub::new()
        .with(&api("get_live_categories", ""), r#"[{"category_id":"1","category_name":"央视"}]"#)
        .with(
            &api("get_live_streams", ""),
            r#"{"user_info":{"auth":"1"},"list":[{"stream_id":"101","name":"CCTV-1","category_id":"1"}]}"#,
        );
    let page = src_ok.list(&mut t_ok, &ListRequest::default()).unwrap();
    assert_eq!(page.items.len(), 1);

    // 401 / 403（WAF 挑战 / 账号被封）归 E_SOURCE_AUTH，不再笼统成 Network
    for status in [401u16, 403u16] {
        let mut src2 = xtream();
        let mut t2 = Stub::new().with_status_seq(
            &api("get_live_categories", ""),
            &[status],
            r#"{"error":"unauthorized"}"#,
        );
        let err = src2.list(&mut t2, &ListRequest::default()).unwrap_err();
        assert_eq!(err, SourceError::Auth, "HTTP {status} 应为 Auth");
        assert_eq!(err.code(), "E_SOURCE_AUTH");
    }
}

#[test]
fn xtream_429_is_explicit_rate_limit_without_retry() {
    let mut src = xtream();
    let mut t = Stub::new().with_status_seq(
        &api("get_live_categories", ""),
        &[429],
        r#"{"error":"too many requests"}"#,
    );
    let err = src.list(&mut t, &ListRequest::default()).unwrap_err();
    match &err {
        SourceError::Network(m) => {
            assert!(m.contains("429"), "文案带状态码：{m}");
            assert!(m.contains("限流"), "文案点明限流：{m}");
            assert!(m.contains("稍后重试"), "文案给出可执行动作：{m}");
        }
        other => panic!("429 应为 Network 限流错误，实际 {other:?}"),
    }
    assert_eq!(
        t.calls.iter().filter(|u| u.contains("get_live_categories")).count(),
        1,
        "429 不重试（避免加剧限流）"
    );
}

#[test]
fn xtream_5xx_retries_once_then_succeeds_or_reports_retried() {
    // 第一次 503、第二次 200 → 重试 1 次后正常出结果
    let mut src = xtream();
    let mut t = Stub::new()
        .with_status_seq(
            &api("get_live_categories", ""),
            &[503, 200],
            r#"[{"category_id":"1","category_name":"央视"}]"#,
        )
        .with(
            &api("get_live_streams", ""),
            r#"[{"stream_id":"101","name":"CCTV-1","category_id":"1"}]"#,
        );
    let page = src.list(&mut t, &ListRequest::default()).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(
        t.calls.iter().filter(|u| u.contains("get_live_categories")).count(),
        2,
        "5xx 重试 1 次"
    );

    // 连续 503 → 重试 1 次后返回带「已重试 1 次」的明确错误（不是静默空片单）
    let mut src2 = xtream();
    let mut t2 = Stub::new().with_status_seq(
        &api("get_live_categories", ""),
        &[503, 503, 200],
        r#"{"error":"unavailable"}"#,
    );
    let err = src2.list(&mut t2, &ListRequest::default()).unwrap_err();
    match &err {
        SourceError::Network(m) => {
            assert!(m.contains("503"), "{m}");
            assert!(m.contains("已重试 1 次"), "{m}");
        }
        other => panic!("应为 Network(503)，实际 {other:?}"),
    }
    assert_eq!(
        t2.calls.iter().filter(|u| u.contains("get_live_categories")).count(),
        2,
        "最多重试 1 次，不无限重试"
    );
}

#[test]
fn xtream_resolve_series_accepts_real_world_shapes() {
    let mut src = xtream();
    // 1) 空 episodes（[] / 缺失 / null）→ NotFound（空剧集），不再报 Parse「no episodes map」
    for body in [
        r#"{"episodes":[]}"#,
        r#"{"info":{"name":"空剧"}}"#,
        r#"{"episodes":null}"#,
        r#"{"episodes":{}}"#,
    ] {
        let mut t = Stub::new().with(&api("get_series_info", "&series_id=404"), body);
        let err = src.get_episodes(&mut t, "404").unwrap_err();
        assert!(
            matches!(err, SourceError::NotFound(_)),
            "空剧集应为 NotFound，实际 {err:?}（body={body}）"
        );
    }
    // 2) "0" 季保留第 0 季；非数字季键用集内 season 兜底；非数字集号用数组位置兜底；
    //    单集 container_extension 覆盖默认 mkv
    let info = r#"{"episodes":{"0":[{"id":"900","episode_num":1,"title":"特别篇"}],"specials":[{"id":"901","season":3,"episode_num":"2","title":"花絮"}],"2":[{"id":"201","episode_num":"S02E01","title":"S2 首集","container_extension":"mp4"}]}}"#;
    let mut t = Stub::new().with(&api("get_series_info", "&series_id=501"), info);
    let eps = src.get_episodes(&mut t, "501").unwrap();
    assert_eq!(eps.len(), 3);
    assert_eq!((eps[0].season, eps[0].number), (0, 1), "Specials 保留第 0 季");
    assert_eq!(
        (eps[1].season, eps[1].number),
        (2, 1),
        "非数字 episode_num 用数组内顺序兜底，不再退化成 0"
    );
    assert_eq!(
        eps[1].url, "http://h/series/u/p/201.mp4",
        "单集 container_extension 覆盖默认 series_ext"
    );
    assert_eq!(
        (eps[2].season, eps[2].number),
        (3, 2),
        "非数字季键用集内 season 兜底，不静默归第 1 季"
    );
    assert_eq!(
        eps[2].url, "http://h/series/u/p/901.mkv",
        "缺 container_extension 回落配置 series_ext"
    );
}

#[test]
fn xtream_resolve_series_accepts_indexed_season_arrays() {
    let mut src = xtream();
    // 索引式季数组：[[S1E1, S1E2], [S2E1]]（ProsperoTV #37）
    let info = r#"{"episodes":[[{"id":"11","episode_num":1,"title":"S1E1"},{"id":"12","episode_num":"2","title":"S1E2"}],[{"id":"21","episode_num":1,"title":"S2E1"}]]}"#;
    let mut t = Stub::new().with(&api("get_series_info", "&series_id=601"), info);
    let eps = src.get_episodes(&mut t, "601").unwrap();
    assert_eq!(eps.len(), 3);
    assert_eq!(
        (eps[0].season, eps[0].number, eps[0].url.as_str()),
        (1, 1, "http://h/series/u/p/11.mkv")
    );
    assert_eq!((eps[2].season, eps[2].number), (2, 1));

    // 单集对象数组（无季包装）：season 取集内数字，缺省 1
    let info2 = r#"{"episodes":[{"id":"31","season":"2","episode_num":3,"title":"E3"}]}"#;
    let mut t2 = Stub::new().with(&api("get_series_info", "&series_id=602"), info2);
    let eps2 = src.get_episodes(&mut t2, "602").unwrap();
    assert_eq!((eps2[0].season, eps2[0].number), (2, 3));

    // parse_meta 的 episode_count 同样兼容数组形态
    let meta = serde_json::json!({"info":{"name":"X"},"episodes":[[{},{}],[{}]]});
    assert_eq!(src.parse_meta(&meta, "xtream-series-601").episode_count, Some(3));
}

#[test]
fn xtream_direct_source_prefers_public_direct_and_rejects_private() {
    let mut src = xtream();
    let mut t = Stub::new()
        .with(&api("get_vod_categories", ""), r#"[{"category_id":"2","category_name":"电影"}]"#)
        .with(
            &api("get_vod_streams", ""),
            r#"[
                {"stream_id":"1","name":"公网直链片","category_id":"2","container_extension":"mp4","direct_source":"https://cdn.example.com/stream/1.mp4"},
                {"stream_id":"2","name":"内网直链片","category_id":"2","container_extension":"mp4","direct_source":"http://192.168.1.10:8080/movie/u/p/2.mp4"},
                {"stream_id":"3","name":"非法协议片","category_id":"2","container_extension":"mp4","direct_source":"ftp://cdn.example.com/3.mp4"},
                {"stream_id":"4","name":"普通片","category_id":"2","container_extension":"mkv"}
            ]"#,
        );
    let page = src
        .list(
            &mut t,
            &ListRequest {
                category: Some("vod".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let by_id = |id: &str| page.items.iter().find(|i| i.id == id).unwrap();
    assert_eq!(
        by_id("xtream-vod-1").url,
        "https://cdn.example.com/stream/1.mp4",
        "公网 direct_source 优先采用"
    );
    assert_eq!(
        by_id("xtream-vod-2").url,
        "http://h/movie/u/p/2.mp4",
        "内网 direct_source 被拒并回退自拼模板"
    );
    assert_eq!(
        by_id("xtream-vod-3").url,
        "http://h/movie/u/p/3.mp4",
        "非 http(s) 直链被拒"
    );
    assert_eq!(by_id("xtream-vod-4").url, "http://h/movie/u/p/4.mkv");

    // 剧集单集 direct_source 同样只在公网时生效
    let info = r#"{"episodes":{"1":[{"id":"71","episode_num":1,"direct_source":"https://cdn.example.com/ep/71.mp4"},{"id":"72","episode_num":2,"direct_source":"http://10.0.0.5/ep/72.mp4","container_extension":"mp4"}]}}"#;
    let mut t2 = Stub::new().with(&api("get_series_info", "&series_id=701"), info);
    let eps = src.get_episodes(&mut t2, "701").unwrap();
    assert_eq!(eps[0].url, "https://cdn.example.com/ep/71.mp4");
    assert_eq!(
        eps[1].url, "http://h/series/u/p/72.mp4",
        "内网 direct_source 被拒，回落自拼且用单集扩展名"
    );
}

#[test]
fn xtream_credentials_are_percent_encoded_in_api_and_stream_urls() {
    // 差异报告 #9：账号/密码含 `& # + % / 空格 @` 与中文时，query 与路径段都必须 percent-encode，
    // 否则 `&` 截断 query、`/` 错位路径、`#` 截断 fragment、`%` 引起非法转义。
    let u = "user%26x%3D1";
    let p = "p%40ss%20w%2Frd%2B%23%25%26%E4%B8%AD%E6%96%87";
    let mut src = XtreamSource::new(XtreamConfig {
        base: "http://h/".into(),
        username: "user&x=1".into(),
        password: "p@ss w/rd+#%&中文".into(),
        live_ext: "ts".into(),
        vod_ext: "mkv".into(),
        series_ext: "mkv".into(),
    });

    // 直链模板：用户名、密码都按路径段编码（base 尾斜杠归一）
    assert_eq!(src.live_url("101"), format!("http://h/live/{u}/{p}/101.ts"));
    assert_eq!(
        src.vod_url("201", Some(".MP4")),
        format!("http://h/movie/{u}/{p}/201.mp4")
    );
    assert_eq!(
        src.series_url_with_ext("301", Some("mp4")),
        format!("http://h/series/{u}/{p}/301.mp4")
    );

    // api()：列表请求实际出网的 query 已是编码后的凭据，action 参数完整可解析
    let live_cats = format!(
        "http://h/player_api.php?username={u}&password={p}&action=get_live_categories"
    );
    let live_streams =
        format!("http://h/player_api.php?username={u}&password={p}&action=get_live_streams");
    let mut t = Stub::new()
        .with(&live_cats, r#"[{"category_id":"1","category_name":"央视"}]"#)
        .with(
            &live_streams,
            r#"[{"stream_id":"101","name":"CCTV-1 综合","category_id":"1"}]"#,
        );
    let page = src.list(&mut t, &ListRequest::default()).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(
        page.items[0].url,
        format!("http://h/live/{u}/{p}/101.ts"),
        "列表条目直链同样带编码后的凭据"
    );
    assert!(
        t.calls.contains(&live_cats) && t.calls.contains(&live_streams),
        "实际请求 URL 必须命中编码后的 query：{:?}",
        t.calls
    );
    // 剧集可二次解析入口（series_entry_url）也走编码后的 player_api
    assert_eq!(
        src.series_entry_url("701"),
        format!("http://h/player_api.php?username={u}&password={p}&action=get_series_info&series_id=701")
    );
}

#[test]
fn xtream_live_ext_follows_allowed_output_formats() {
    // 差异报告 #8：直播直链按 user_info.allowed_output_formats 选扩展名（旧实现固定 .ts，仅 m3u8 源全 403）。
    let cats = r#"[{"category_id":"1","category_name":"央视"}]"#;
    let streams = r#"[{"stream_id":"101","name":"CCTV-1","category_id":"1"}]"#;
    for (formats_json, cfg_ext, expected_ext) in [
        (r#"["m3u8"]"#, "ts", "m3u8"),
        (r#"["ts","m3u8"]"#, "m3u8", "ts"), // ts 优先（兼容现状，mpv 播 ts 最稳）
        (r#"["rtmp","m3u8"]"#, "ts", "m3u8"), // 未知格式忽略，剩可播的 m3u8
        (r#"[]"#, "m3u8", "m3u8"),          // 空数组 → 回退配置 live_ext
        (r#"["rtmp"]"#, "ts", "ts"),        // 无可播格式 → 回退配置
        (r#"null"#, "ts", "ts"),            // 非数组 → 回退配置
    ] {
        let mut src = xtream_with_live_ext(cfg_ext);
        let body = format!(
            r#"{{"user_info":{{"auth":1,"allowed_output_formats":{formats_json}}}}}"#
        );
        let mut t = Stub::new()
            .with(&account_url(), &body)
            .with(&api("get_live_categories", ""), cats)
            .with(&api("get_live_streams", ""), streams);
        let page = src.list(&mut t, &ListRequest::default()).unwrap();
        assert_eq!(
            page.items[0].url,
            format!("http://h/live/u/p/101.{expected_ext}"),
            "formats={formats_json} cfg={cfg_ext}"
        );
        assert_eq!(
            t.calls.iter().filter(|u| *u == &account_url()).count(),
            1,
            "账号信息只拉 1 次"
        );
    }

    // 缺 allowed_output_formats 字段 → 回退配置
    let mut src = xtream_with_live_ext("m3u8");
    let mut t = Stub::new()
        .with(&account_url(), r#"{"user_info":{"auth":1}}"#)
        .with(&api("get_live_categories", ""), cats)
        .with(&api("get_live_streams", ""), streams);
    let page = src.list(&mut t, &ListRequest::default()).unwrap();
    assert_eq!(page.items[0].url, "http://h/live/u/p/101.m3u8");
}

#[test]
fn xtream_allowed_formats_failure_falls_back_and_account_info_is_cached() {
    let cats = r#"[{"category_id":"1","category_name":"央视"}]"#;
    let streams = r#"[{"stream_id":"101","name":"CCTV-1","category_id":"1"}]"#;

    // 1) 账号信息请求失败（桩未命中 → 传输 Err）：列表照常，回退配置 live_ext
    let mut src = xtream_with_live_ext("m3u8");
    src.list_cache_ttl = std::time::Duration::ZERO;
    let mut t = Stub::new()
        .with(&api("get_live_categories", ""), cats)
        .with(&api("get_live_streams", ""), streams);
    for _ in 0..2 {
        let page = src.list(&mut t, &ListRequest::default()).unwrap();
        assert_eq!(page.items[0].url, "http://h/live/u/p/101.m3u8");
    }
    assert_eq!(
        t.calls.iter().filter(|u| *u == &account_url()).count(),
        1,
        "账号信息失败也只尝试一次，不重复打扰服务端"
    );

    // 2) 账号信息返回 auth:0 → 不采用其格式，回退配置
    let mut src = xtream_with_live_ext("ts");
    let mut t = Stub::new()
        .with(
            &account_url(),
            r#"{"user_info":{"auth":0,"allowed_output_formats":["m3u8"]}}"#,
        )
        .with(&api("get_live_categories", ""), cats)
        .with(&api("get_live_streams", ""), streams);
    let page = src.list(&mut t, &ListRequest::default()).unwrap();
    assert_eq!(page.items[0].url, "http://h/live/u/p/101.ts");

    // 3) 账号信息非 JSON → 回退配置
    let mut src = xtream_with_live_ext("ts");
    let mut t = Stub::new()
        .with(&account_url(), "<html>oops</html>")
        .with(&api("get_live_categories", ""), cats)
        .with(&api("get_live_streams", ""), streams);
    let page = src.list(&mut t, &ListRequest::default()).unwrap();
    assert_eq!(page.items[0].url, "http://h/live/u/p/101.ts");

    // 4) 公网 direct_source 仍优先于 allowed_output_formats 自拼
    let mut src = xtream();
    let mut t = Stub::new()
        .with(&account_url(), &account_body(r#"["m3u8"]"#))
        .with(&api("get_live_categories", ""), cats)
        .with(
            &api("get_live_streams", ""),
            r#"[
                {"stream_id":"7","name":"直链台","category_id":"1","direct_source":"https://cdn.example.com/live/7.m3u8"},
                {"stream_id":"8","name":"自拼台","category_id":"1"}
            ]"#,
        );
    let page = src.list(&mut t, &ListRequest::default()).unwrap();
    assert_eq!(page.items[0].url, "https://cdn.example.com/live/7.m3u8");
    assert_eq!(page.items[1].url, "http://h/live/u/p/8.m3u8");
}

#[test]
fn xtream_tolerates_utf8_bom_and_n_a_placeholders() {
    // 差异报告 #10：带 BOM 的 JSON 可解析；"N/A" 占位按缺失处理（海报 / EPG / 元数据）。
    let mut src = xtream();
    let mut t = Stub::new()
        .with(&account_url(), &account_body(r#"["ts"]"#))
        .with(
            &api("get_live_categories", ""),
            "\u{feff}[{\"category_id\":\"1\",\"category_name\":\"央视\"}]",
        )
        .with(
            &api("get_live_streams", ""),
            "\u{feff} [{\"stream_id\":\"101\",\"name\":\"CCTV-1\",\"category_id\":\"1\",\"stream_icon\":\"N/A\",\"epg_channel_id\":\"N/A\"},{\"stream_id\":\"102\",\"name\":\"CCTV-2\",\"category_id\":\"1\",\"stream_icon\":\"http://logo/2.png\",\"epg_channel_id\":\"cctv2\"}]",
        );
    let page = src.list(&mut t, &ListRequest::default()).unwrap();
    assert_eq!(page.items.len(), 2, "BOM 响应可解析，\"N/A\" 不丢条目");
    assert_eq!(page.items[0].logo, None, "\"N/A\" 海报按缺失处理");
    assert!(!src.epg_ids.contains_key("xtream-live-101"), "\"N/A\" 不进 EPG 索引");
    assert_eq!(page.items[1].logo.as_deref(), Some("http://logo/2.png"));
    assert_eq!(
        src.epg_ids.get("xtream-live-102").map(String::as_str),
        Some("cctv2")
    );

    // 元数据占位值同样过滤（plot / genre / year / cover），大小写与空白不敏感
    let meta = src.parse_meta(
        &serde_json::json!({"info":{"name":"片","plot":"N/A","genre":"N/A","year":"N/A","cover":"N/A"}}),
        "x",
    );
    assert_eq!(meta.title, "片");
    assert!(meta.plot.is_none() && meta.group.is_none() && meta.year.is_none() && meta.poster.is_none());
    let meta2 = src.parse_meta(&serde_json::json!({"info":{"name":"片","genre":" n/a "}}), "x");
    assert!(meta2.group.is_none());

    // 仅 BOM / 空白响应体 → 明确 Parse("empty body")，不落到 serde_json 行列错
    let mut src2 = xtream();
    let mut t2 = Stub::new().with(&api("get_live_categories", ""), "\u{feff}  \n");
    let err = src2.list(&mut t2, &ListRequest::default()).unwrap_err();
    match err {
        SourceError::Parse(m) => assert!(m.contains("empty body"), "{m}"),
        other => panic!("应为 Parse(empty body)，实际 {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// S4-C TVBox BoxJS 薄壳
// ---------------------------------------------------------------------------

#[test]
fn tvbox_host_api_and_set_result() {
    let src = BoxSource::new(
        r#"
        function home() {
            var d = getJson("http://box/api");
            log("got " + d.ok);
            setResult({list:[{vod_id:"1",vod_name:"测试片",vod_pic:"p"}]});
        }
    "#,
    );
    let mut responses = HashMap::new();
    responses.insert("http://box/api".to_string(), r#"{"ok":true}"#.to_string());
    let bridge = BoxBridge::with_responses(responses);
    let v = src.call("home", &[], &bridge).unwrap();
    assert_eq!(
        v.pointer("/list/0/vod_name").and_then(|x| x.as_str()),
        Some("测试片")
    );
    assert_eq!(bridge.logs(), vec!["got true"]);
    assert_eq!(bridge.calls(), vec!["http://box/api"]);
}

#[test]
fn tvbox_waits_for_async_set_result() {
    let src = BoxSource::new(
        r#"
        function home() {
            Promise.resolve().then(function () {
                setResult({list:[{vod_id:"9",vod_name:"异步片"}]});
            });
        }
    "#,
    );
    let v = src.call("home", &[], &BoxBridge::default()).unwrap();
    assert_eq!(
        v.pointer("/list/0/vod_name").and_then(|x| x.as_str()),
        Some("异步片"),
        "微任务回调里的 setResult 也要等到"
    );
}

#[test]
fn tvbox_entry_alias_compatibility() {
    let src = BoxSource::new(
        "function homeContent() { setResult({list:[{vod_id:'2',vod_name:'别名入口'}]}); }",
    );
    let v = src.call("home", &[], &BoxBridge::default()).unwrap();
    assert_eq!(
        v.pointer("/list/0/vod_id").and_then(|x| x.as_str()),
        Some("2")
    );
    assert!(fluxhub::plugins::s4_tvbox::aliases_of("home").contains(&"homeContent"));
}

#[test]
fn tvbox_dom_markers_are_incompatible() {
    let src = BoxSource::new("function home(){ setResult({list:[document.title]}); }");
    assert!(DOM_MARKERS.iter().any(|m| src.script.contains(m)));
    assert_eq!(
        src.call("home", &[], &BoxBridge::default()),
        Err(SourceError::Incompatible("DOM markers found".into()))
    );
}

#[test]
fn tvbox_no_result_missing_entry_and_timeout_are_values() {
    let no_result = BoxSource::new("function home() { log('nothing'); }");
    assert_eq!(
        no_result.call("home", &[], &BoxBridge::default()),
        Err(SourceError::NoResult)
    );
    let no_entry = BoxSource::new("function unrelated() {}");
    assert!(matches!(
        no_entry.call("home", &[], &BoxBridge::default()),
        Err(SourceError::MissingEntry(_))
    ));
    let spin = BoxSource::new("function home(){ while(true){} }");
    let err = spin.call("home", &[], &BoxBridge::default()).unwrap_err();
    assert!(
        matches!(err, SourceError::Timeout | SourceError::Parse(_)),
        "死循环必须被中断而不是拖死宿主: {err:?}"
    );
}

#[test]
fn tvbox_sandbox_has_no_io_entrance() {
    let src = BoxSource::new(
        r#"
        function home(){ setResult({
            fetchType: typeof fetch, requireType: typeof require,
            documentType: typeof document, reqType: typeof req
        }); }
    "#,
    );
    let v = src.call("home", &[], &BoxBridge::default()).unwrap();
    assert_eq!(v["fetchType"], "undefined", "无 fetch 入口");
    assert_eq!(
        v["requireType"], "undefined",
        "未注册 loader，require 天然不存在"
    );
    assert_eq!(v["documentType"], "undefined", "无 DOM");
    assert_eq!(v["reqType"], "function", "宿主只提供约定的 req");
}

#[test]
fn tvbox_list_and_resolve_play_through_entries() {
    let src = BoxSource::new(
        r#"
        function categoryContent(tid, pg) { setResult({list:[{vod_id:"7",vod_name:"分类片",type_name:"电影"}]}); }
        function playerContent(flag, id) { setResult({url:"http://cdn/" + id + ".m3u8"}); }
    "#,
    );
    let mut s = BoxSource::new(&src.script);
    let mut t = Stub::new();
    let page = s
        .list(
            &mut t,
            &ListRequest {
                category: Some("1".into()),
                page: 1,
                page_size: 50,
            },
        )
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].need_resolve, "BoxJS 列表项不含播放地址");
    assert_eq!(page.items[0].group.as_deref(), Some("电影"));
    let target = s.resolve_play(&mut t, &page.items[0]).unwrap();
    assert_eq!(target.url, "http://cdn/7.m3u8");
}

// ---------------------------------------------------------------------------
// S4-D LibreTV
// ---------------------------------------------------------------------------

#[test]
fn libretv_splits_multi_line_sources() {
    assert_eq!(SOURCE_SEP, "$$$");
    let lines = LibreTvSource::split_sources("第1集$http://a/1.m3u8$$$第2集$http://b/2.m3u8$$$");
    assert_eq!(lines.len(), 2);
    let v = serde_json::json!({ "list": [{ "vod_id": "9", "vod_name": "某片", "vod_play_url": "第1集$http://a/1.m3u8$$$第2集$http://b/2.m3u8" }] });
    let items = LibreTvSource::parse_items(&v, "lt").unwrap();
    assert_eq!(items.len(), 2, "$$$ 拆出两条线路");
    assert_eq!(items[0].url, "http://a/1.m3u8");
    assert_eq!(items[1].url, "http://b/2.m3u8");
    assert!(items[1].id.ends_with("#2"));
    assert!(items[1].title.contains("线路2"));
}

#[test]
fn libretv_token_is_never_cached() {
    assert!(LibreTvSource::has_expiring_token(
        "http://x/a.m3u8?token=abc"
    ));
    assert!(LibreTvSource::has_expiring_token(
        "http://x/a.m3u8?expires=1700000000&sign=zz"
    ));
    assert!(!LibreTvSource::has_expiring_token("http://x/a.m3u8"));
    assert!(!LibreTvSource::cacheable("http://x/a.m3u8?token=abc"));
    assert!(LibreTvSource::cacheable("http://x/a.m3u8"));
}

#[test]
fn libretv_pg_and_page_pagination_are_both_supported() {
    assert_eq!(
        LibreTvSource::page_url("http://x/api?pg=1", 3),
        "http://x/api?pg=3"
    );
    assert_eq!(
        LibreTvSource::page_url("http://x/api?page=1", 3),
        "http://x/api?page=3"
    );
    assert_eq!(
        LibreTvSource::page_url("http://x/api", 2),
        "http://x/api?pg=2"
    );
    let mut src = LibreTvSource::new("http://x/api");
    let mut t = Stub::new().with("http://x/api?pg=2", r#"{"list":[{"vod_id":"1","vod_name":"片 A","vod_play_url":"http://a/1.m3u8"}],"pagecount":5}"#);
    let page = src
        .list(
            &mut t,
            &ListRequest {
                category: None,
                page: 2,
                page_size: 10,
            },
        )
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.total, Some(1), "total 是总条数，pagecount 是页数");
    assert!(page.has_more, "pagecount=5 时第 2 页还有后续");
}

#[test]
fn libretv_expiring_token_forces_fresh_fetch_with_no_store() {
    let base = "http://x/api?token=abc&pg=1";
    let mut src = LibreTvSource::new(base);
    let mut t = Stub::new().with(
        base,
        r#"{"list":[{"vod_id":"1","vod_name":"片 A","vod_play_url":"http://a/1.m3u8?token=abc"}]}"#,
    );
    src.list(
        &mut t,
        &ListRequest {
            page: 1,
            ..Default::default()
        },
    )
    .unwrap();
    src.list(
        &mut t,
        &ListRequest {
            page: 1,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(t.calls.len(), 2, "带时效 token 的结果不得命中缓存");

    let it = item("lt-1", "http://a/1.m3u8?token=abc");
    assert!(
        needs_resolve(&SourceItem {
            need_resolve: false,
            ..it.clone()
        }) == false
    );
    t.add(
        "http://a/1.m3u8?token=abc",
        r#"{"url":"http://cdn/fresh.m3u8"}"#,
    );
    let target = src.resolve_play(&mut t, &it).unwrap();
    assert_eq!(target.url, "http://cdn/fresh.m3u8", "时效 token 必须现取");
    assert!(target
        .headers
        .iter()
        .any(|(k, v)| k == "Cache-Control" && v == "no-store"));
    assert!(t
        .headers
        .last()
        .unwrap()
        .iter()
        .any(|(k, v)| k == "Cache-Control" && v == "no-store"));
}

// ---------------------------------------------------------------------------
// S4-E 单/双列布局
// ---------------------------------------------------------------------------

#[test]
fn layout_card_width_navigation_and_edge_behavior() {
    assert_eq!(gap_for(1920.0), 24.0);
    assert_eq!(gap_for(800.0), 12.0);
    assert_eq!(card_width(1000.0, 16.0), 492.0);
    let mut s = LayoutState::new(ListLayout::Double, 6, 1000.0, 720.0, 80.0);
    assert_eq!(s.row_col(3), (1, 1));
    assert_eq!(
        s.rect_of(3).w,
        card_width(1000.0, gap_for(1000.0)),
        "卡宽用命中断点的 g"
    );
    assert_eq!(s.nav(NavDir::Right), 1, "i=0 右移 → i=1");
    assert_eq!(s.nav(NavDir::Down), 3, "i=1 下移跨行 → i=3");
    assert_eq!(s.nav(NavDir::Down), 5);
    assert_eq!(s.nav(NavDir::Down), 5, "clamp 默认：末行越界 focusId 不变");
    s.set_layout(ListLayout::Double);
    s.edge = EdgeBehavior::Wrap;
    assert_eq!(s.nav(NavDir::Down), 2, "wrap 越界跳回");

    let mut single = LayoutState::new(ListLayout::Single, 4, 1000.0, 720.0, 80.0);
    assert_eq!(single.nav(NavDir::Right), 0, "single 左右不动");
    assert_eq!(single.nav(NavDir::Down), 1, "single 只有 i±1");
    assert_eq!(single.rect_of(1).w, 1000.0);
}

#[test]
fn layout_defaults_by_source_and_persist_restore() {
    assert_eq!(
        ListLayout::default_for(SourceBrand::M3u),
        ListLayout::Single
    );
    assert_eq!(
        ListLayout::default_for(SourceBrand::Xtream),
        ListLayout::Single
    );
    assert_eq!(
        ListLayout::default_for(SourceBrand::Local),
        ListLayout::Double
    );
    assert_eq!(
        ListLayout::default_for(SourceBrand::LibreTv),
        ListLayout::Double
    );
    let storage = Storage::open_in_memory().unwrap();
    let mut s = LayoutState::new(ListLayout::Double, 10, 1000.0, 720.0, 80.0);
    s.set_layout(ListLayout::Single);
    s.persist(&storage).unwrap();
    let restored = LayoutState::restore(&storage, ListLayout::Double, 10, 1000.0, 720.0, 80.0);
    assert_eq!(
        restored.layout,
        ListLayout::Single,
        "state_set key=list.layout 生效"
    );
}

#[test]
fn layout_twenty_steps_keep_focus_center_within_8px() {
    let mut s = LayoutState::new(ListLayout::Double, 40, 1000.0, 720.0, 600.0);
    s.set_content_top(400.0); // 顶栏/搜索区占位，内容从 400px 起
    for _ in 0..20 {
        s.nav(NavDir::Down);
        assert!(
            s.focus_center_offset() <= CENTER_TOLERANCE_PX,
            "偏移 {}px",
            s.focus_center_offset()
        );
    }
    assert_eq!(s.nav_steps, 20);
    assert!(s.within_tolerance());
}

// ---------------------------------------------------------------------------
// S4-F 引擎选路（单引擎 mpv，libVLC 已取消）
// ---------------------------------------------------------------------------

#[test]
fn engine_plan_routes_all_sources_to_mpv() {
    assert_eq!(plan("http://h/a.m3u8").primary, EngineId::Mpv);
    assert_eq!(plan("file:///home/a.mp4").primary, EngineId::Mpv);
    // 长尾协议与老旧容器也走 mpv（FFmpeg 解复用/解码），不再改选 libVLC
    assert_eq!(plan("udp://239.1.1.1:5000").primary, EngineId::Mpv);
    assert_eq!(plan("rtsp://cam/live").primary, EngineId::Mpv);
    assert_eq!(plan("http://h/old.avi").primary, EngineId::Mpv);
    assert_eq!(EngineId::Mpv.as_str(), "mpv");
    assert_eq!(EngineId::Ffmpeg.as_str(), "ffmpeg");
}

#[test]
fn engine_registry_keeps_mpv_and_does_not_fake_fallback() {
    let reg = EngineRegistry::from_system();
    assert_eq!(
        reg.select("udp://239.1.1.1:5000").unwrap().engine,
        EngineId::Mpv
    );
    assert_eq!(reg.select("http://h/a.m3u8").unwrap().engine, EngineId::Mpv);
    assert_eq!(
        reg.select("http://h/old.avi").unwrap().engine,
        EngineId::Mpv
    );
    assert!(
        reg.fallback_chain("http://h/a.m3u8").is_empty(),
        "FFmpeg 只声明不链接，没有降级引擎"
    );
    let _ = SourcePage::empty(1);
}

// ---------------------------------------------------------------------------
// 三类源可切换：注册表 + manifest
// ---------------------------------------------------------------------------

#[test]
fn three_s4_sources_load_and_manifests_validate() {
    let reg = fluxhub::plugins::load_s4_sources().unwrap();
    assert_eq!(reg.ids().len(), 3);
    for id in ["com.acme.xtream", "com.acme.tvbox", "com.acme.libretv"] {
        assert!(reg.ids().contains(&id.to_string()));
    }
    for json in [
        fluxhub::plugins::s4_sources::XTREAM_MANIFEST,
        fluxhub::plugins::s4_sources::LIBRETV_MANIFEST,
        fluxhub::plugins::s4_tvbox::TVBOX_MANIFEST,
    ] {
        let m: fluxhub::kernel::Manifest = serde_json::from_str(json).unwrap();
        validate(&m).unwrap();
        assert_eq!(m.contributes.seams, vec!["source_provider".to_string()]);
        assert_eq!(
            m.permissions,
            vec![fluxhub::kernel::manifest::Permission::Network]
        );
    }
}

// ---------------------------------------------------------------------------
// 差异报告 #6：Retry-After 头（秒数 / HTTP-date）→ 限流冷却 + 5xx 跳过无效重试
// ---------------------------------------------------------------------------

/// 指定 base 的 XtreamSource（冷却表按 host 键，测试各用独立 host，互不污染）。
fn xtream_at(base: &str) -> XtreamSource {
    XtreamSource::new(XtreamConfig {
        base: base.into(),
        username: "u".into(),
        password: "p".into(),
        live_ext: "ts".into(),
        vod_ext: "mkv".into(),
        series_ext: "mkv".into(),
    })
}

fn api_at(base: &str, action: &str) -> String {
    format!("{base}/player_api.php?username=u&password=p&action={action}")
}

#[test]
fn xtream_retry_after_parses_seconds_and_http_date() {
    use fluxhub::plugins::s4_sources::parse_retry_after;
    // delta-seconds（允许首尾空白），超过 600 秒封顶
    assert_eq!(parse_retry_after("30", 0), Some(30));
    assert_eq!(parse_retry_after(" 7 ", 0), Some(7));
    assert_eq!(parse_retry_after("0", 0), Some(0));
    assert_eq!(parse_retry_after("999999", 0), Some(600));
    // HTTP-date（RFC 9110 样例：Sun, 06 Nov 1994 08:49:37 GMT = 784111777）
    assert_eq!(
        parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784111777 - 45),
        Some(45)
    );
    // 已过期的 date → 0（不报错、不冷却）
    assert_eq!(
        parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784111777 + 100),
        Some(0)
    );
    // 太远的 date 同样封顶
    assert_eq!(
        parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784111777 - 999_999),
        Some(600)
    );
    // 解析不了（空 / 非数字 / 非法月份）→ None（回落「请稍后重试」）
    assert_eq!(parse_retry_after("", 0), None);
    assert_eq!(parse_retry_after("soon", 0), None);
    assert_eq!(parse_retry_after("Sun, 06 Foo 1994 08:49:37 GMT", 0), None);
}

#[test]
fn xtream_429_retry_after_cools_down_host_and_blocks_followup_requests() {
    let base = "http://rl429.test";
    let mut src = xtream_at(base);
    let url = api_at(base, "get_live_categories");
    let mut t = Stub::new()
        .with_status_seq(&url, &[429], r#"{"error":"too many requests"}"#)
        .with_header(&url, "Retry-After", "30");
    let err = src.list(&mut t, &ListRequest::default()).unwrap_err();
    match &err {
        SourceError::Network(m) => {
            assert!(m.contains("429"), "文案带状态码：{m}");
            assert!(m.contains("限流"), "文案点明限流：{m}");
            assert!(m.contains("请 30 秒后重试"), "带 Retry-After 的确切等待秒数：{m}");
        }
        other => panic!("429 应为 Network 限流错误，实际 {other:?}"),
    }
    assert_eq!(
        t.calls.iter().filter(|u| u.contains("get_live_categories")).count(),
        1,
        "429 本身不重试"
    );

    // 冷却期内再次请求同一 host（另一 action 也算）：不发网络请求，直接报剩余秒数
    let mut t2 = Stub::new().with(&url, r#"[{"category_id":"1","category_name":"央视"}]"#);
    let err2 = src.list(&mut t2, &ListRequest::default()).unwrap_err();
    match &err2 {
        SourceError::Network(m) => {
            assert!(m.contains("429"), "{m}");
            assert!(m.contains("秒后重试"), "{m}");
            let n: u64 = m
                .split("请 ")
                .nth(1)
                .and_then(|x| x.split(" 秒后重试").next())
                .and_then(|x| x.parse().ok())
                .unwrap_or(0);
            assert!((1..=30).contains(&n), "剩余冷却秒数应在 1..=30：{m}");
        }
        other => panic!("冷却期应为 Network 限流错误，实际 {other:?}"),
    }
    assert!(t2.calls.is_empty(), "冷却期内不再打网络：{:?}", t2.calls);
}

#[test]
fn xtream_5xx_with_long_retry_after_skips_retry_and_short_one_still_retries() {
    // 长 Retry-After（>2s）：服务端明说要等 → 不再 350ms 后立刻重试，直接写冷却并报等待秒数
    let base = "http://rl503.test";
    let mut src = xtream_at(base);
    let url = api_at(base, "get_live_categories");
    let mut t = Stub::new()
        .with_status_seq(&url, &[503, 200], r#"{"error":"busy"}"#)
        .with_header(&url, "Retry-After", "40");
    let err = src.list(&mut t, &ListRequest::default()).unwrap_err();
    match &err {
        SourceError::Network(m) => {
            assert!(m.contains("503"), "{m}");
            assert!(m.contains("请 40 秒后重试"), "{m}");
        }
        other => panic!("应为 Network(503+Retry-After)，实际 {other:?}"),
    }
    assert_eq!(
        t.calls.iter().filter(|u| u.contains("get_live_categories")).count(),
        1,
        "带长 Retry-After 的 5xx 不再即刻重试"
    );
    // 同 host 冷却期内不再发请求
    let mut t2 = Stub::new().with(&url, r#"[{"category_id":"1","category_name":"央视"}]"#);
    let err2 = src.list(&mut t2, &ListRequest::default()).unwrap_err();
    assert!(matches!(err2, SourceError::Network(ref m) if m.contains("秒后重试")));
    assert!(t2.calls.is_empty(), "冷却期内不再打网络：{:?}", t2.calls);

    // 短 Retry-After（≤2s）：仍按原口径等 350ms 重试 1 次，第二次 200 正常出结果
    let base2 = "http://rl503b.test";
    let mut src2 = xtream_at(base2);
    let url2 = api_at(base2, "get_live_categories");
    let mut t3 = Stub::new()
        .with_status_seq(&url2, &[503, 200], r#"[{"category_id":"1","category_name":"央视"}]"#)
        .with_header(&url2, "Retry-After", "1")
        .with(&api_at(base2, "get_live_streams"), r#"[]"#);
    let page = src2.list(&mut t3, &ListRequest::default()).unwrap();
    assert_eq!(page.items.len(), 0);
    assert_eq!(
        t3.calls.iter().filter(|u| u.contains("get_live_categories")).count(),
        2,
        "短 Retry-After 仍重试 1 次"
    );
}
