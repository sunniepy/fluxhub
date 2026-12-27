//! P2b 点播源聚合门禁：`plugins/vodhub.rs` 的配置校验、发现、探活、入库、浏览、详情、解析。
//!
//! 所有网络都走 `Stub` 固定应答，测试不联网；旧稿 §9 用例表逐条落到本文件。
use fluxhub::plugins::vodhub::{
    config_to_json, describe_source, discover, episode_key, episode_to_item, parse_config,
    probe_one, series_key, source_key, validate_config, CommitReport, VodHub, VodHubConfig,
    VodProbe, VodSourceEntry, CONFIG_MAX_BYTES, CONFIG_VERSION, DEFAULT_CMS_RULE, PLUGIN_ID,
};
use fluxhub::seam::source::{
    Episode, HttpRequest, HttpResponse, PlayTarget, SourceMeta, SourceTransport, TransportError,
};
use fluxhub::seam::{SourceItem, SourceKind};
use serde_json::{json, Value};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// 传输桩
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Stub {
    map: HashMap<String, String>,
    calls: Vec<String>,
    headers: Vec<Vec<(String, String)>>,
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
}

impl SourceTransport for Stub {
    fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.calls.push(req.url.clone());
        self.headers.push(req.headers.clone());
        match self.map.get(&req.url) {
            Some(b) => Ok(HttpResponse::ok(b.clone())),
            None => Err(TransportError::Network(format!("stub miss: {}", req.url))),
        }
    }
}

fn api(action: &str, extra: &str) -> String {
    format!("http://x/player_api.php?username=u&password=p&action={action}{extra}")
}

fn src_xtream(id: &str, base: &str) -> VodSourceEntry {
    VodSourceEntry {
        id: id.into(),
        brand: "xtream".into(),
        base_url: base.into(),
        username: "u".into(),
        password: "p".into(),
        script: String::new(),
        label: String::new(),
        priority: 0,
        enabled: true,
    }
}

fn src_libretv(id: &str, base: &str) -> VodSourceEntry {
    VodSourceEntry {
        id: id.into(),
        brand: "libretv".into(),
        base_url: base.into(),
        username: String::new(),
        password: String::new(),
        script: String::new(),
        label: String::new(),
        priority: 0,
        enabled: true,
    }
}

fn src_tvbox(id: &str) -> VodSourceEntry {
    VodSourceEntry {
        id: id.into(),
        brand: "tvbox".into(),
        base_url: "http://t/box.json".into(),
        username: String::new(),
        password: String::new(),
        script: String::new(),
        label: String::new(),
        priority: 0,
        enabled: true,
    }
}

/// TVBox 源带 BoxJS 脚本（静态结果，不联网）：用于验证 QuickJS 路径已接进 vodhub。
fn src_tvbox_script(id: &str, script: &str) -> VodSourceEntry {
    VodSourceEntry {
        script: script.into(),
        ..src_tvbox(id)
    }
}

/// 测试默认把探活间隔置 0（避免 200ms 默认值拖慢单测）。
fn cfg_with(sources: Vec<VodSourceEntry>) -> VodHubConfig {
    let mut c = VodHubConfig::default();
    c.probe.interval_ms = 0;
    c.sources = sources;
    c
}

fn stub_xtream() -> Stub {
    Stub::new()
        .with(
            &api("get_live_categories", ""),
            r#"[{"category_id":"1","category_name":"央视"}]"#,
        )
        .with(
            &api("get_live_streams", ""),
            r#"[{"stream_id":"101","name":"CCTV-1 综合","stream_icon":"http://logo/1.png","category_id":"1","epg_channel_id":"cctv1"}]"#,
        )
        .with(
            &api("get_vod_categories", ""),
            r#"[{"category_id":"2","category_name":"电影"}]"#,
        )
        .with(
            &api("get_vod_streams", ""),
            r#"[{"stream_id":"201","name":"CCTV 纪录电影","container_extension":"mp4","category_id":"2"},{"stream_id":"202","name":"其他电影","container_extension":"mp4","category_id":"2"}]"#,
        )
        .with(
            &api("get_series_categories", ""),
            r#"[{"category_id":"3","category_name":"剧集"}]"#,
        )
        .with(
            &api("get_series", ""),
            r#"[{"series_id":"301","name":"CCTV 纪录片剧集","cover":"http://p","category_id":"3"}]"#,
        )
        .with(
            &api("get_series_info", "&series_id=301"),
            r#"{"info":{"name":"CCTV 纪录片剧集","cover":"http://cover/s301.jpg","plot":"简介","genre":"纪录片","year":"2024"},"episodes":{"2":[{"id":"301202","episode_num":2,"title":"第2集"},{"id":"301201","episode_num":1,"title":"第1集"}],"1":[{"id":"301102","episode_num":2,"title":"第2集"},{"id":"301101","episode_num":1,"title":"第1集"}]}}"#,
        )
        .with(
            &api("get_vod_info", "&vod_id=201"),
            r#"{"info":{"name":"CCTV 纪录电影","cover":"http://cover/v201.jpg","plot":"简介","year":"2024","genre":"电影"}}"#,
        )
}

fn stub_libretv() -> Stub {
    Stub::new().with(
        "http://l/api.php/provide/vod?pg=1",
        r#"{"code":1,"pagecount":1,"total":2,"list":[{"vod_id":1,"vod_name":"CCTV 电影","vod_play_url":"正片$http://cdn/1.mp4","type_name":"电影","vod_pic":"http://pic/1.jpg"},{"vod_id":2,"vod_name":"普通电影","vod_play_url":"http://cdn/2.mp4","type_name":"电影"}]}"#,
    )
}

// ---------------------------------------------------------------------------
// 配置 schema 与校验（vod.md §5.4）
// ---------------------------------------------------------------------------

#[test]
fn config_defaults_parse_and_validation_rejects_bad_values() {
    // 空对象 → 全默认（内置默认配置）
    let def = parse_config(&json!({})).unwrap();
    assert_eq!(def.version, CONFIG_VERSION);
    assert_eq!(def.probe.sample_size, 12);
    assert_eq!(def.probe.concurrency, 4);
    assert_eq!(def.probe.interval_ms, 200);
    assert_eq!(def.probe.timeout_ms, 15_000);
    assert!(!def.dedup.merge_by_title, "跨源合并默认关闭");
    assert_eq!(def.limits.max_bytes_per_source, 33_554_432);
    assert_eq!(def.limits.user_agent, "FluxHub/0.6");

    // 合法配置可解析并可序列化往返
    let raw = json!({
        "sources": [{"id":"x1","brand":"xtream","baseUrl":"http://x:8080","username":"u","password":"p","priority":10,"enabled":true}],
        "discovery": [{"id":"sub","kind":"subscribe_json","url":"https://d/sources.json","enabled":true}],
        "dismissed": ["xtream|http://old"],
        "probe": {"enabled": true, "sampleSize": 8, "concurrency": 4, "intervalMs": 0, "timeoutMs": 15000},
        "dedup": {"mergeByTitle": false},
        "limits": {"maxBytesPerSource": 1048576, "userAgent": "FluxHub/0.6"}
    });
    let cfg = parse_config(&raw).unwrap();
    assert_eq!(cfg.sources.len(), 1);
    assert_eq!(parse_config(&config_to_json(&cfg)).unwrap(), cfg);

    // 校验：品牌 / 范围 / 正则 / 大小，逐条拒收
    let mut bad = cfg_with(vec![VodSourceEntry {
        brand: "foo".into(),
        ..src_xtream("x1", "http://x")
    }]);
    assert!(validate_config(&bad).unwrap_err().contains("brand"));

    bad = cfg_with(vec![VodSourceEntry {
        priority: 101,
        ..src_xtream("x1", "http://x")
    }]);
    assert!(validate_config(&bad).unwrap_err().contains("priority"));

    bad = cfg_with(vec![VodSourceEntry {
        base_url: "ftp://x".into(),
        ..src_xtream("x1", "http://x")
    }]);
    assert!(validate_config(&bad).unwrap_err().contains("baseUrl"));

    bad = cfg_with(vec![src_xtream("x1", "http://x"), src_xtream("x1", "http://y")]);
    assert!(validate_config(&bad).unwrap_err().contains("重复"));

    for (fld, val) in [
        ("sampleSize", json!(0)),
        ("sampleSize", json!(101)),
        ("concurrency", json!(0)),
        ("concurrency", json!(17)),
        ("intervalMs", json!(5001)),
        ("timeoutMs", json!(1000)),
    ] {
        let mut v = serde_json::to_value(VodHubConfig::default()).unwrap();
        v["probe"][fld] = val;
        let c: VodHubConfig = serde_json::from_value(v).unwrap();
        assert!(
            validate_config(&c).is_err(),
            "probe.{fld} 非法值必须拒收"
        );
    }

    // 正则非法整份拒收
    let mut c = cfg_with(vec![]);
    c.discovery.push(fluxhub::plugins::vodhub::VodDiscoveryEntry {
        id: "cms".into(),
        kind: "cms_home".into(),
        url: "http://cms/".into(),
        enabled: true,
        extract_rules: vec!["(".into()],
    });
    assert!(validate_config(&c).unwrap_err().contains("正则"));

    // 序列化超 32 KiB 拒收
    let mut c = cfg_with(vec![]);
    for i in 0..400 {
        c.sources.push(VodSourceEntry {
            id: format!("s{i}"),
            label: "x".repeat(80),
            ..src_xtream(&format!("s{i}"), "http://e")
        });
    }
    assert!(config_to_json(&c).to_string().len() > CONFIG_MAX_BYTES);
    let msg = validate_config(&c).unwrap_err();
    assert!(msg.contains("上限"), "{msg}");

    // 非对象拒收
    assert!(parse_config(&json!([])).is_err());
}

#[test]
fn keys_follow_series_episode_format_and_source_key_is_normalized() {
    assert_eq!(series_key("x1", "xtream-vod-201"), "x1::xtream-vod-201");
    assert_eq!(
        episode_key("x1::xtream-series-301", 2, 7),
        "x1::xtream-series-301::S2E7"
    );
    // 源键：品牌小写 + normalize_url（scheme/host 小写、去默认端口、query 排序）
    assert_eq!(
        source_key("XTREAM", "HTTP://Example.COM:80/api?b=2&a=1"),
        "xtream|http://example.com/api?a=1&b=2"
    );
    assert_ne!(
        source_key("xtream", "http://a"),
        source_key("libretv", "http://a"),
        "不同品牌同址不视为同源"
    );
    // 日志摘要不含账号密码
    let s = describe_source(&src_xtream("x1", "http://u:p@secret-host:8080"));
    assert!(!s.contains("password"));
    assert!(!s.contains("username"));
}

// ---------------------------------------------------------------------------
// 发现（旧稿 §9：订阅 JSON 去重 / dismissed 跳过 / CMS 页提取 / 幂等）
// ---------------------------------------------------------------------------

#[test]
fn discover_subscribe_json_dedupes_skips_dismissed_and_is_idempotent() {
    let mut cfg = cfg_with(vec![src_xtream("x0", "http://existing")]);
    cfg.discovery.push(fluxhub::plugins::vodhub::VodDiscoveryEntry {
        id: "sub".into(),
        kind: "subscribe_json".into(),
        url: "http://disc/sources.json".into(),
        enabled: true,
        extract_rules: vec![],
    });
    cfg.dismissed = vec![source_key("libretv", "http://l/api.php/provide/vod")];
    let body = r#"[
        {"brand":"xtream","baseUrl":"http://X2:8080","username":"u2","password":"p2"},
        {"brand":"xtream","baseUrl":"http://x2:8080"},
        {"brand":"libretv","baseUrl":"http://l/api.php/provide/vod","label":"L"},
        {"brand":"libretv","baseUrl":"http://l2/api.php/provide/vod","label":"L2"},
        {"brand":"tvbox","url":"http://t/box.json"},
        {"brand":"existing","baseUrl":"http://existing"},
        {"brand":"weird","baseUrl":"http://w"},
        {"brand":"xtream","baseUrl":"ftp://nope"}
    ]"#;
    let mut t = Stub::new().with("http://disc/sources.json", body);
    let a = discover(&mut t, &cfg);
    assert_eq!(a.candidates.len(), 3, "候选：x2（去重后 1 条）、l2、tvbox");
    let keys: Vec<&str> = a.candidates.iter().map(|c| c.key.as_str()).collect();
    assert_eq!(keys[0], source_key("xtream", "http://x2:8080"));
    assert_eq!(a.candidates[0].brand, "xtream");
    assert_eq!(a.candidates[0].username, "u2");
    assert!(keys.contains(&source_key("libretv", "http://l2/api.php/provide/vod").as_str()));
    assert!(keys.contains(&source_key("tvbox", "http://t/box.json").as_str()));
    assert!(
        !keys.contains(&source_key("libretv", "http://l/api.php/provide/vod").as_str()),
        "dismissed 的源不再出现"
    );
    assert_eq!(a.dismissed, cfg.dismissed);
    // 幂等：连点两次候选清单一致
    let b = discover(&mut t, &cfg);
    assert_eq!(a.candidates, b.candidates);

    // 发现失败带错误条目而不是伪造空成功
    let mut t2 = Stub::new();
    let c = discover(&mut t2, &cfg);
    assert!(c.candidates.is_empty());
    assert_eq!(c.errors.len(), 1);
    assert_eq!(c.errors[0].entry_id, "sub");
    assert_eq!(c.errors[0].code, "E_SOURCE_NETWORK");
}

#[test]
fn discover_cms_home_extracts_vod_api_with_default_and_custom_rules() {
    let html = r#"<html><a href="https://cms1.example/api.php/provide/vod">api</a>
        <script>var u="https://cms1.example/api.php/provide/vod";</script>
        <a href="http://cms2.example:9000/custom/vodapi.php">other</a></html>"#;
    let mut cfg = cfg_with(vec![]);
    cfg.discovery.push(fluxhub::plugins::vodhub::VodDiscoveryEntry {
        id: "cms".into(),
        kind: "cms_home".into(),
        url: "http://cms/".into(),
        enabled: true,
        extract_rules: vec![],
    });
    let mut t = Stub::new().with("http://cms/", html);
    let rep = discover(&mut t, &cfg);
    assert_eq!(rep.candidates.len(), 1, "同一地址出现两次只留一条");
    assert_eq!(rep.candidates[0].brand, "libretv");
    assert_eq!(
        rep.candidates[0].base_url,
        "https://cms1.example/api.php/provide/vod"
    );
    assert_eq!(rep.candidates[0].from, "cms");
    // 默认规则就是文档里那条
    assert!(DEFAULT_CMS_RULE.contains("provide/vod"));

    // 自定义规则提取第二站点
    cfg.discovery[0].extract_rules =
        vec![r#"http://cms2\.example:9000/custom/vodapi\.php"#.into()];
    let rep2 = discover(&mut t, &cfg);
    assert_eq!(rep2.candidates.len(), 1);
    assert_eq!(
        rep2.candidates[0].base_url,
        "http://cms2.example:9000/custom/vodapi.php"
    );

    // 未经校验的坏正则：发现器报错条目，不 panic 也不伪造候选
    cfg.discovery[0].extract_rules = vec!["(".into()];
    let rep3 = discover(&mut t, &cfg);
    assert!(rep3.candidates.is_empty());
    assert_eq!(rep3.errors.len(), 1);
    assert_eq!(rep3.errors[0].code, "E_SOURCE_PARSE");
}

// ---------------------------------------------------------------------------
// 探活（旧稿 §9：Xtream / LibreTV 探活、TVBox 降级、空列表不算成功）
// ---------------------------------------------------------------------------

#[test]
fn probe_xtream_ok_tvbox_incompatible_and_empty_list_is_no_result() {
    let mut cfg = cfg_with(vec![
        src_xtream("x1", "http://x"),
        src_libretv("l1", "http://l/api.php/provide/vod"),
        src_tvbox("tv"),
        src_xtream("empty", "http://empty"),
    ]);
    cfg.probe.sample_size = 8;
    let mut t = stub_xtream().with(
        "http://l/api.php/provide/vod?pg=1",
        r#"{"code":1,"pagecount":1,"total":1,"list":[{"vod_id":2,"vod_name":"普通电影","vod_play_url":"http://cdn/2.mp4","type_name":"电影"}]}"#,
    );
    // empty 源的 live 分类/列表均为空数组
    t.add(
        "http://empty/player_api.php?username=u&password=p&action=get_live_categories",
        "[]",
    );
    t.add(
        "http://empty/player_api.php?username=u&password=p&action=get_live_streams",
        "[]",
    );
    let mut hub = VodHub::new(cfg);
    let rep = hub.probe(&mut t, None);
    assert_eq!(rep.probes.len(), 4);
    let by = |id: &str| rep.probes.iter().find(|p| p.id == id).unwrap();

    let x = by("x1");
    assert!(x.ok, "xtream 探活应成功：{x:?}");
    assert_eq!(x.sample_count, 1);
    assert_eq!(x.categories, vec!["央视"]);
    assert!(x.code.is_none());

    let l = by("l1");
    assert!(l.ok, "libretv 探活应成功：{l:?}");
    assert_eq!(l.sample_count, 1);
    assert_eq!(l.categories, vec!["电影"]);

    let tv = by("tv");
    assert!(!tv.ok);
    assert_eq!(tv.code.as_deref(), Some("E_SOURCE_INCOMPATIBLE"));
    assert!(tv.message.as_deref().unwrap_or("").contains("TVBox"));

    let e = by("empty");
    assert!(!e.ok, "空列表不能算成功");
    assert_eq!(e.code.as_deref(), Some("E_SOURCE_NO_RESULT"));

    // 单选未知 id → E_SOURCE_NOT_FOUND 条目
    let one = hub.probe(&mut t, Some(&["nope".to_string()]));
    assert_eq!(one.probes.len(), 1);
    assert_eq!(one.probes[0].code.as_deref(), Some("E_SOURCE_NOT_FOUND"));

    // 单源探活函数（壳侧并发分片用）：与 hub 同口径
    let mut t2 = stub_xtream();
    let p = probe_one(&src_xtream("x1", "http://x"), &mut t2, 12);
    assert!(p.ok);
    assert!(p.latency_ms <= 5_000);
}

// ---------------------------------------------------------------------------
// 入库与片库（旧稿 §9：坏源保护 / 全失败保护 / 幂等 / 配置变更失效）
// ---------------------------------------------------------------------------

#[test]
fn commit_good_source_survives_bad_source_and_all_fail_keeps_library() {
    let cfg = cfg_with(vec![
        src_xtream("x1", "http://x"),
        src_xtream("x2", "http://bad"),
        src_tvbox("tv"),
    ]);
    let mut hub = VodHub::new(cfg);
    let mut t = stub_xtream();
    let rep: CommitReport = hub.commit(&mut t, &["x1".into(), "x2".into(), "tv".into()]);
    assert_eq!(rep.committed, 1, "只有 x1 成功入库");
    assert_eq!(rep.libraries.sources.len(), 1);
    assert_eq!(rep.libraries.sources[0].id, "x1");
    assert_eq!(rep.libraries.sources[0].brand, "xtream");
    assert_eq!(rep.libraries.sources[0].categories, vec!["央视"]);
    assert!(rep.libraries.sources[0].item_count >= 1);
    assert_eq!(rep.libraries.active_source_id.as_deref(), Some("x1"));
    assert_eq!(rep.failed.len(), 2);
    assert_eq!(
        rep.failed.iter().find(|f| f.id == "x2").unwrap().code,
        "E_SOURCE_NETWORK"
    );
    assert_eq!(
        rep.failed.iter().find(|f| f.id == "tv").unwrap().code,
        "E_SOURCE_INCOMPATIBLE"
    );

    // 全失败：当前片库不变（x1 仍在），并且不报成功
    let all_bad = hub.commit(&mut t, &["x2".into(), "tv".into()]);
    assert_eq!(all_bad.committed, 0);
    assert_eq!(all_bad.libraries.sources.len(), 1);
    assert_eq!(all_bad.libraries.sources[0].id, "x1");

    // 重复提交同一源幂等：仍一条
    let again = hub.commit(&mut t, &["x1".into(), "x1".into()]);
    assert_eq!(again.committed, 1);
    assert_eq!(again.libraries.sources.len(), 1);

    // 配置改址后片库条目失效（避免陈旧投影指向旧源）
    let mut cfg2 = cfg_with(vec![src_xtream("x1", "http://x-changed")]);
    cfg2.probe.interval_ms = 0;
    hub.apply_config(cfg2);
    assert!(hub.library.sources.is_empty());
    assert!(hub.library.active_source_id.is_none());
}

// ---------------------------------------------------------------------------
// 分类导航 / 跨源搜索（旧稿 §9：分类导航、跨源带 sourceId、跨源不误合）
// ---------------------------------------------------------------------------

#[test]
fn list_navigates_categories_and_xtream_defaults_to_vod() {
    let cfg = cfg_with(vec![
        src_xtream("x1", "http://x"),
        src_libretv("l1", "http://l/api.php/provide/vod"),
    ]);
    let mut hub = VodHub::new(cfg);
    let mut t = stub_xtream();
    t.add(
        "http://l/api.php/provide/vod?pg=1",
        r#"{"code":1,"pagecount":5,"total":250,"list":[{"vod_id":1,"vod_name":"CCTV 电影","vod_play_url":"http://cdn/1.mp4","type_name":"电影"}]}"#,
    );
    t.add(
        "http://l/api.php/provide/vod?pg=2",
        r#"{"code":1,"pagecount":5,"total":250,"list":[{"vod_id":3,"vod_name":"第二页电影","vod_play_url":"http://cdn/3.mp4","type_name":"电影"}]}"#,
    );
    hub.commit(&mut t, &["x1".into(), "l1".into()]);

    // Xtream 省略 category → vod（电影）而不是 live；条目带 sourceId
    let page = hub.list(&mut t, Some("x1"), None, 1).unwrap();
    assert_eq!(page["sourceId"], "x1");
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert_eq!(page["items"][0]["title"], "CCTV 纪录电影");
    assert_eq!(page["items"][0]["sourceId"], "x1");
    assert_eq!(page["items"][0]["kind"], "vod");
    assert!(page["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["kind"] == "vod"));

    // 传 category = "series" → 剧集总表，needResolve = true
    let series = hub.list(&mut t, Some("x1"), Some("series"), 1).unwrap();
    assert_eq!(series["items"][0]["id"], "xtream-series-301");
    assert_eq!(series["items"][0]["needResolve"], true);

    // sourceId 省略 → 片库首个源；LibreTV 分页透传 page
    let auto = hub.list(&mut t, None, None, 1).unwrap();
    assert_eq!(auto["sourceId"], "x1");
    let lib_page = hub.list(&mut t, Some("l1"), None, 2).unwrap();
    assert_eq!(lib_page["sourceId"], "l1");
    assert_eq!(lib_page["hasMore"], true);
    assert_eq!(lib_page["items"][0]["title"], "第二页电影");

    // 未知源
    let err = hub.list(&mut t, Some("nope"), None, 1).unwrap_err();
    assert_eq!(err.code(), "E_SOURCE_NOT_FOUND");
}

#[test]
fn search_two_sources_carries_source_id_and_does_not_merge() {
    let cfg = cfg_with(vec![
        src_xtream("x1", "http://x"),
        src_libretv("l1", "http://l/api.php/provide/vod"),
    ]);
    let mut hub = VodHub::new(cfg);
    let mut t = stub_xtream();
    t.add(
        "http://l/api.php/provide/vod?pg=1",
        r#"{"code":1,"pagecount":1,"total":2,"list":[{"vod_id":1,"vod_name":"CCTV 电影","vod_play_url":"http://cdn/1.mp4","type_name":"电影"},{"vod_id":2,"vod_name":"普通电影","vod_play_url":"http://cdn/2.mp4","type_name":"电影"}]}"#,
    );
    hub.commit(&mut t, &["x1".into(), "l1".into()]);
    let hit = hub.search(&mut t, "CCTV", 1).unwrap();
    let items = hit["items"].as_array().unwrap();
    // x1：live + vod + series 各命中 1 条；l1：当前页命中 1 条
    assert_eq!(items.len(), 4, "四类命中：{items:?}");
    assert!(items.iter().all(|i| !i["sourceId"].as_str().unwrap().is_empty()));
    assert_eq!(items[0]["sourceId"], "x1");
    let x_hits = items.iter().filter(|i| i["sourceId"] == "x1").count();
    let l_hits = items.iter().filter(|i| i["sourceId"] == "l1").count();
    assert_eq!((x_hits, l_hits), (3, 1));
    // 跨源不误合：两源各自的「CCTV …」条目都在，没有合并成一条
    assert_eq!(hit["total"], 4);
    assert!(hit["errors"].as_array().unwrap().is_empty());

    // 空 kw 拒收
    assert!(hub.search(&mut t, "   ", 1).is_err());
}

#[test]
fn search_partial_failure_reports_errors_and_all_fail_returns_err() {
    // 片库为空时退回配置源；坏源（无桩应答）全部失败 → Err
    let mut hub = VodHub::new(cfg_with(vec![src_xtream("bad", "http://bad")]));
    let mut t = Stub::new();
    let err = hub.search(&mut t, "CCTV", 1).unwrap_err();
    assert_eq!(err.code(), "E_SOURCE_NETWORK");

    // 一好一坏（片库为空 → 退回配置源）：好源结果照常返回，坏源进 errors
    let cfg = cfg_with(vec![
        src_xtream("x1", "http://x"),
        src_xtream("bad", "http://bad"),
    ]);
    let mut hub = VodHub::new(cfg);
    let mut t = stub_xtream();
    let hit = hub.search(&mut t, "CCTV", 1).unwrap();
    assert_eq!(hit["items"].as_array().unwrap().len(), 3);
    let errs = hit["errors"].as_array().unwrap();
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0]["sourceId"], "bad");
    assert_eq!(errs[0]["code"], "E_SOURCE_NETWORK");
}

// ---------------------------------------------------------------------------
// 详情 + 分集（旧稿 §9：meta 完整、episodes 按 (season,number) 有序）
// ---------------------------------------------------------------------------

#[test]
fn detail_series_returns_meta_and_sorted_episodes_and_movie_has_none() {
    let mut hub = VodHub::new(cfg_with(vec![src_xtream("x1", "http://x")]));
    let mut t = stub_xtream();
    hub.commit(&mut t, &["x1".into()]);

    let d = hub.detail(&mut t, "x1", "xtream-series-301").unwrap();
    assert_eq!(d["meta"]["title"], "CCTV 纪录片剧集");
    assert_eq!(d["meta"]["id"], "xtream-series-301");
    assert_eq!(d["meta"]["year"], "2024");
    assert_eq!(d["meta"]["episodeCount"], 4);
    let eps = d["episodes"].as_array().unwrap();
    assert_eq!(eps.len(), 4);
    let order: Vec<(u64, u64)> = eps
        .iter()
        .map(|e| (e["season"].as_u64().unwrap(), e["number"].as_u64().unwrap()))
        .collect();
    assert_eq!(order, vec![(1, 1), (1, 2), (2, 1), (2, 2)], "按季、集有序");
    assert_eq!(eps[0]["id"], "301101");
    assert_eq!(eps[0]["series_id"], "301");
    assert_eq!(eps[0]["url"], "http://x/series/u/p/301101.mkv");

    // 电影条目：meta 走 get_vod_info，无分集
    let m = hub.detail(&mut t, "x1", "xtream-vod-201").unwrap();
    assert_eq!(m["meta"]["title"], "CCTV 纪录电影");
    assert_eq!(m["meta"]["year"], "2024");
    assert!(m["episodes"].as_array().unwrap().is_empty());

    // 未知源 / 空 id
    assert_eq!(
        hub.detail(&mut t, "nope", "x").unwrap_err().code(),
        "E_SOURCE_NOT_FOUND"
    );
    assert_eq!(
        hub.detail(&mut t, "x1", "  ").unwrap_err().code(),
        "E_SOURCE_PARSE"
    );
}

#[test]
fn detail_libretv_falls_back_to_list_item_meta() {
    let mut hub = VodHub::new(cfg_with(vec![src_libretv(
        "l1",
        "http://l/api.php/provide/vod",
    )]));
    let mut t = stub_libretv();
    hub.commit(&mut t, &["l1".into()]);
    let d = hub.detail(&mut t, "l1", "1").unwrap();
    assert_eq!(d["meta"]["title"], "CCTV 电影");
    assert_eq!(d["meta"]["poster"], "http://pic/1.jpg");
    assert!(d["episodes"].as_array().unwrap().is_empty());
    // 列表页里没有的 id → NotFound（不伪造 meta）
    let err = hub.detail(&mut t, "l1", "999").unwrap_err();
    assert_eq!(err.code(), "E_SOURCE_NOT_FOUND");
}

// ---------------------------------------------------------------------------
// 播放解析（旧稿 §9：need_resolve 解析、时效 token 现取、R4 episode 适配）
// ---------------------------------------------------------------------------

#[test]
fn resolve_episode_target_and_series_item_need_resolve() {
    let mut hub = VodHub::new(cfg_with(vec![src_xtream("x1", "http://x")]));
    let mut t = stub_xtream();
    hub.commit(&mut t, &["x1".into()]);

    // R4：target.type = episode → episode_to_item → resolve_play
    let target = json!({
        "type": "episode",
        "episode": {
            "id": "301101", "series_id": "301", "title": "第1集",
            "season": 1, "number": 1,
            "url": "http://x/series/u/p/301101.mkv", "need_resolve": false
        },
        "seriesId": "301",
        "title": "CCTV 纪录片剧集 · 第1集"
    });
    let pt = hub.resolve(&mut t, "x1", &target).unwrap();
    assert_eq!(pt["url"], "http://x/series/u/p/301101.mkv");
    assert_eq!(pt["headers"][0][0], "User-Agent");
    assert_eq!(pt["headers"][0][1], "FluxHub/0.7");

    // episode_to_item 适配纯函数
    let ep = Episode {
        id: "e1".into(),
        series_id: "s1".into(),
        title: "第1集".into(),
        season: 1,
        number: 1,
        url: "http://cdn/e1.mkv".into(),
        need_resolve: true,
    };
    let it = episode_to_item(&ep, "s1", "剧名 · 第1集");
    assert_eq!(it.id, "e1");
    assert_eq!(it.kind, SourceKind::Vod);
    assert_eq!(it.title, "剧名 · 第1集");
    assert!(it.need_resolve);
    // 空标题回退分集标题
    assert_eq!(episode_to_item(&ep, "s1", "  ").title, "第1集");

    // target.type = item，need_resolve=true 的剧集总表条目 → 取首集真实地址
    let item_target = json!({
        "type": "item",
        "item": {
            "id": "xtream-series-301", "kind": "vod", "title": "CCTV 纪录片剧集",
            "url": "http://x/player_api.php?action=get_series_info&series_id=301",
            "needResolve": true
        }
    });
    let pt2 = hub.resolve(&mut t, "x1", &item_target).unwrap();
    assert_eq!(pt2["url"], "http://x/series/u/p/301101.mkv");

    // 目标形状非法：缺 type / 非法 type / 缺 item / 不可播放 scheme
    assert!(hub.resolve(&mut t, "x1", &json!({})).is_err());
    let bad_type = hub
        .resolve(&mut t, "x1", &json!({"type": "series"}))
        .unwrap_err();
    assert_eq!(bad_type.code(), "E_SOURCE_PARSE");
    let no_item = hub
        .resolve(&mut t, "x1", &json!({"type": "item"}))
        .unwrap_err();
    assert_eq!(no_item.code(), "E_SOURCE_PARSE");
    let bad_scheme = hub
        .resolve(
            &mut t,
            "x1",
            &json!({"type": "item", "item": {"id":"a","title":"t","url":"javascript:alert(1)"}}),
        )
        .unwrap_err();
    assert_eq!(bad_scheme.code(), "E_SOURCE_PARSE");
    // 未知源
    assert_eq!(
        hub.resolve(&mut t, "nope", &target).unwrap_err().code(),
        "E_SOURCE_NOT_FOUND"
    );
}

#[test]
fn resolve_libretv_expiring_token_refetches_with_no_store() {
    let mut hub = VodHub::new(cfg_with(vec![src_libretv(
        "l1",
        "http://l/api.php/provide/vod",
    )]));
    let mut t = stub_libretv();
    t.add(
        "http://play/item?token=abc123",
        r#"{"url":"http://fresh.example/stream.mp4"}"#,
    );
    let target = json!({
        "type": "item",
        "item": {"id":"1","kind":"vod","title":"CCTV 电影","url":"http://play/item?token=abc123","needResolve":false}
    });
    let pt = hub.resolve(&mut t, "l1", &target).unwrap();
    assert_eq!(
        pt["url"], "http://fresh.example/stream.mp4",
        "时效 token 地址必须现取新鲜直链"
    );
    assert_eq!(pt["headers"][0][0], "Cache-Control");
    assert_eq!(pt["headers"][0][1], "no-store");
    let idx = t
        .calls
        .iter()
        .position(|u| u == "http://play/item?token=abc123")
        .expect("必须真的重取一次");
    assert!(
        t.headers[idx]
            .iter()
            .any(|(k, v)| k == "Cache-Control" && v == "no-store"),
        "现取请求必须带 Cache-Control: no-store"
    );
}

// ---------------------------------------------------------------------------
// 编译期使用检查：seam 类型未改动（SourceItem / Episode / PlayTarget 字段齐备）
// ---------------------------------------------------------------------------

#[test]
fn seam_types_used_by_vodhub_stay_contract_compatible() {
    let ep = Episode {
        id: "e".into(),
        series_id: "s".into(),
        title: "t".into(),
        season: 1,
        number: 1,
        url: "http://u".into(),
        need_resolve: false,
    };
    let item = episode_to_item(&ep, "s", "t");
    let _ = SourceItem { ..item };
    let _pt = PlayTarget::direct("http://u");
    let _m = SourceMeta {
        id: "i".into(),
        title: "t".into(),
        plot: None,
        year: None,
        poster: None,
        group: None,
        episode_count: None,
    };
    let _: VodProbe = probe_one(&src_tvbox("tv"), &mut Stub::new(), 1);
    assert_eq!(PLUGIN_ID, "com.acme.vodhub");
    // 静默未用导入告警：仅此处引用一次 Value 类型别名
    let _v: Value = json!({});
}

// ---------------------------------------------------------------------------
// TVBox（QuickJS / BoxJS）：脚本进 build_provider，探活/列表/搜索/详情/播放全链
// ---------------------------------------------------------------------------

const TVBOX_DEMO_JS: &str = r#"
function home() {
  setResult({ list: [
    { vod_id: 'd1', vod_name: '示例影片', type_name: '演示' },
    { vod_id: 'd2', vod_name: '第二部', type_name: '演示' }
  ] });
}
function detailContent(id) {
  setResult({ list: [{ vod_id: id, vod_name: '示例影片', vod_play_url: '正片$https://cdn.example/demo.m3u8' }] });
}
function searchContent(wd) {
  setResult({ list: wd.indexOf('示例') >= 0 ? [{ vod_id: 'd1', vod_name: '示例影片', type_name: '演示' }] : [] });
}
function playerContent() { setResult({ url: 'https://cdn.example/demo.m3u8' }); }
"#;

#[test]
fn tvbox_script_source_runs_through_quickjs_in_vodhub() {
    let mut t = Stub::new();
    t.add("http://t/box.json", "{}");
    let entry = src_tvbox_script("tv", TVBOX_DEMO_JS);
    // 探活：BoxSource 经内核 QuickJS 执行 home → 2 条
    let p = probe_one(&entry, &mut t, 12);
    assert!(p.ok, "tvbox 探活应成功：{p:?}");
    assert_eq!(p.sample_count, 2);
    assert_eq!(p.categories, vec!["演示"]);

    // 入库后列表/搜索/详情/播放解析：全部走 BoxJS 入口
    let cfg = cfg_with(vec![entry]);
    let mut hub = VodHub::new(cfg);
    let rep = hub.commit(&mut t, &["tv".into()]);
    assert_eq!(rep.committed, 1, "tvbox 源应入库：{:?}", rep.failed);
    let page = hub.list(&mut t, Some("tv"), None, 1).unwrap();
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["title"], "示例影片");
    assert_eq!(items[0]["needResolve"], true);
    let hit = hub.search(&mut t, "示例", 1).unwrap();
    assert_eq!(hit["items"].as_array().unwrap().len(), 1);
    let sid = items[0]["id"].as_str().unwrap().to_string();
    let d = hub.detail(&mut t, "tv", &sid).unwrap();
    let eps = d["episodes"].as_array().unwrap();
    assert_eq!(eps.len(), 1, "分集应来自 detailContent 的 vod_play_url");
    assert_eq!(eps[0]["url"], "https://cdn.example/demo.m3u8");
    let target = json!({"type": "episode", "episode": eps[0], "seriesId": sid, "title": "演示"});
    let pt = hub.resolve(&mut t, "tv", &target).unwrap();
    assert_eq!(pt["url"], "https://cdn.example/demo.m3u8");
}

#[test]
fn tvbox_without_script_is_explicitly_incompatible() {
    let p = probe_one(&src_tvbox("tv"), &mut Stub::new(), 1);
    assert!(!p.ok);
    assert_eq!(p.code.as_deref(), Some("E_SOURCE_INCOMPATIBLE"));
    assert!(p.message.as_deref().unwrap_or("").contains("BoxJS"));
}
