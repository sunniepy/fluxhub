//! S1 内核骨架门禁：Manifest 严格校验 / SlotRegistry 仲裁 / §6 表结构 / 运行时权限。
//!
//! 这四块是「插件可加载、可替换、可卸载」的地基，之前只有 happy path 一层，
//! 这里把规格里可机器判定的否定句（非法 Manifest、越权调用、槽位溢出）逐条钉住。
use fluxhub::kernel::manifest::{self, Manifest, Permission};
use fluxhub::kernel::registry::{Host, Plugin, Registry};
use fluxhub::kernel::slots::{
    SlotContext, SlotContribution, SlotRegistry, CONTROL_ACTION_VISIBLE, OVERFLOW_PANEL_W,
    SINGLE_OCCUPY,
};
use fluxhub::kernel::{KernelError, Storage};
use std::any::Any;

fn m(json: &str) -> Manifest {
    serde_json::from_str(json).unwrap_or_else(|e| panic!("parse manifest: {e}\n{json}"))
}

const BASE: &str = r#"{
  "id": "com.acme.demo",
  "name": "演示",
  "version": "1.0.0",
  "category": "source_provider",
  "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
  "runtime": "builtin",
  "trust_level": "signed",
  "permissions": ["network"],
  "contributes": { "seams": ["source_provider"], "slots": ["source_provider"], "actions": [] }
}"#;

// ---------------------------------------------------------------------------
// ① Manifest：§4.1 每条否定句
// ---------------------------------------------------------------------------

#[test]
fn manifest_id_rules() {
    for bad in [
        "com.acme",
        "com.acme_X.demo",
        "Com.acme.demo",
        "com..demo",
        "com.acme.demo-",
    ] {
        let json = BASE.replace("com.acme.demo", bad);
        let mm = m(&json);
        assert!(manifest::validate(&mm).is_err(), "{bad} 应被拒");
    }
    assert!(manifest::validate(&m(BASE)).is_ok());
    assert!(manifest::valid_plugin_id("com.fluxhub.core.list-single"));
}

#[test]
fn manifest_requires_category_and_lifecycle() {
    let no_cat = BASE.replace("\"category\": \"source_provider\",", "");
    assert!(
        serde_json::from_str::<Manifest>(&no_cat).is_err(),
        "category 必填"
    );
    let no_life = BASE.replace(
        "\"lifecycle\": { \"on_load\": \"init\", \"on_suspend\": \"suspend\", \"on_unload\": \"dispose\" },",
        "",
    );
    assert!(
        serde_json::from_str::<Manifest>(&no_life).is_err(),
        "lifecycle 必填"
    );
    // 钩子名不许空
    let empty_hook = BASE.replace("\"on_unload\": \"dispose\"", "\"on_unload\": \" \"");
    assert!(manifest::validate(&m(&empty_hook)).is_err());
}

#[test]
fn manifest_rejects_tampered_and_bad_entry() {
    let tampered = BASE.replace("\"signed\"", "\"tampered\"");
    assert!(
        manifest::validate(&m(&tampered)).is_err(),
        "tampered 必须拒装"
    );

    let js = BASE
        .replace("\"builtin\"", "\"quickjs\"")
        .replace("\"runtime\": \"quickjs\",", "\"runtime\": \"quickjs\",");
    assert!(
        manifest::validate(&m(&js)).is_err(),
        "quickjs 缺 entry 应拒"
    );

    for bad in ["/usr/bin/evil", "../evil.js", "entry/../../x.js", "C:/x.js"] {
        let json = BASE.replace(
            "\"runtime\": \"builtin\",",
            &format!("\"runtime\": \"builtin\", \"entry\": \"{bad}\","),
        );
        assert!(manifest::validate(&m(&json)).is_err(), "entry {bad} 应拒");
    }
}

#[test]
fn manifest_slot_and_action_rules() {
    let bad_slot = BASE.replace(
        "\"slots\": [\"source_provider\"]",
        "\"slots\": [\"not_a_slot\"]",
    );
    assert!(manifest::validate(&m(&bad_slot)).is_err());

    // 完整对象：priority 0..=200、key 正则
    let over = BASE.replace(
        "\"slots\": [\"source_provider\"]",
        "\"slots\": [{\"slot\": \"view\", \"key\": \"main\", \"priority\": 201}]",
    );
    assert!(manifest::validate(&m(&over)).is_err());
    let bad_key = BASE.replace(
        "\"slots\": [\"source_provider\"]",
        "\"slots\": [{\"slot\": \"view\", \"key\": \"Main View\"}]",
    );
    assert!(manifest::validate(&m(&bad_key)).is_err());
    let ok = BASE.replace(
        "\"slots\": [\"source_provider\"]",
        "\"slots\": [{\"slot\": \"view\", \"key\": \"main.view\", \"priority\": 50, \"component\": \"views/Main.svelte\"}]",
    );
    assert!(manifest::validate(&m(&ok)).is_ok());

    // device slot 必须带 device 权限
    let dev_no_perm = BASE.replace(
        "\"slots\": [\"source_provider\"]",
        "\"slots\": [\"source_provider\", \"device\"]",
    );
    assert!(matches!(
        manifest::validate(&m(&dev_no_perm)),
        Err(KernelError::PermissionDenied(_))
    ));

    // 动作命名空间
    let bad_action = BASE.replace(
        "\"actions\": []",
        "\"actions\": [{\"name\": \"vendor.core.back\", \"handler\": \"h\"}]",
    );
    assert!(manifest::validate(&m(&bad_action)).is_err());
    let good_action = BASE.replace(
        "\"actions\": []",
        "\"actions\": [{\"name\": \"x.acme.demo.ping\", \"handler\": \"com.acme.demo.ping\"}]",
    );
    assert!(manifest::validate(&m(&good_action)).is_ok());
}

#[test]
fn manifest_config_schema_types() {
    let bad = BASE.replace(
        "\"contributes\"",
        "\"config_schema\": {\"properties\": {\"mode\": {\"type\": \"object\"}}}, \"contributes\"",
    );
    assert!(manifest::validate(&m(&bad)).is_err());
    let good = BASE.replace(
        "\"contributes\"",
        "\"config_schema\": {\"properties\": {\"url\": {\"type\": \"string\"}, \"n\": {\"type\": \"number\"}}}, \"contributes\"",
    );
    assert!(manifest::validate(&m(&good)).is_ok());
}

/// 非法 Manifest 安装失败时，注册表条目数不变（原子回滚，§9.7.6）。
#[test]
fn illegal_manifest_leaves_registry_untouched() {
    struct Dummy(Manifest);
    impl Plugin for Dummy {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn on_enable(&mut self, _h: &mut Host) -> Result<(), KernelError> {
            Ok(())
        }
        fn on_disable(&mut self, _h: &mut Host) -> Result<(), KernelError> {
            Ok(())
        }
        fn as_any(&mut self) -> &mut dyn Any {
            self
        }
    }
    let mut reg = Registry::new().unwrap();
    let before = reg.ids().len();
    let bad = BASE.replace(
        "\"slots\": [\"source_provider\"]",
        "\"slots\": [\"not_a_slot\"]",
    );
    let err = reg.load(Box::new(Dummy(m(&bad))));
    assert!(err.is_err());
    assert_eq!(reg.ids().len(), before);
    assert_eq!(
        reg.slots().len("not_a_slot"),
        0,
        "失败的装载不得留下插槽贡献"
    );
}

// ---------------------------------------------------------------------------
// ② SlotRegistry：§4.9.4 仲裁 + §9.7.3 控制条前 5 / 280px 浮层
// ---------------------------------------------------------------------------

#[test]
fn slot_arbitration_is_deterministic() {
    let mut r = SlotRegistry::new();
    r.register(SlotContribution::new("view", "a", "com.b.one").with_priority(9));
    r.register(SlotContribution::new("view", "a", "com.a.two").with_priority(9));
    r.register(SlotContribution::new("view", "b", "com.c.three").with_priority(0));
    let ctx = SlotContext::default();
    let ids: Vec<String> = r
        .resolve("view", &ctx)
        .into_iter()
        .map(|x| x.plugin_id)
        .collect();
    // 同优先级按 id 字典序，不随机
    assert_eq!(ids, vec!["com.a.two", "com.b.one", "com.c.three"]);

    r.pin("view", "com.c.three");
    let ids: Vec<String> = r
        .resolve("view", &ctx)
        .into_iter()
        .map(|x| x.plugin_id)
        .collect();
    assert_eq!(ids[0], "com.c.three", "user_pin>0 最高优先");
}

#[test]
fn single_occupy_takes_first_only() {
    let mut r = SlotRegistry::new();
    for id in ["com.a.x", "com.b.y"] {
        r.register(SlotContribution::new("theme", "a", id));
    }
    assert_eq!(r.resolve("theme", &SlotContext::default()).len(), 1);
    assert!(SINGLE_OCCUPY.contains(&"theme"));
    assert!(SINGLE_OCCUPY.contains(&"device"));
}

#[test]
fn control_action_top5_plus_overflow_panel() {
    let mut r = SlotRegistry::new();
    for i in 0..8 {
        r.register(
            SlotContribution::new("control_action", &format!("k{i}"), "com.p.x")
                .with_priority(8 - i),
        );
    }
    let ctx = SlotContext::default();
    let visible = r.resolve("control_action", &ctx);
    let overflow = r.overflow("control_action", &ctx);
    assert_eq!(visible.len(), CONTROL_ACTION_VISIBLE);
    assert_eq!(overflow.len(), 3);
    assert_eq!(visible[0].key, "k0");
    assert_eq!(overflow[0].key, "k5");
    assert_eq!(OVERFLOW_PANEL_W, 280.0);
    // 主区不重排：可见集合与浮层不重叠
    assert!(visible
        .iter()
        .all(|v| !overflow.iter().any(|o| o.key == v.key)));
}

#[test]
fn slot_when_filters_by_context() {
    let mut r = SlotRegistry::new();
    let mut c = SlotContribution::new("view", "tv", "com.a.x");
    c.when = Some(serde_json::json!({ "inputMode": ["remote", "gamepad"] }));
    r.register(c);
    let mut remote = SlotContext::default();
    remote.input_mode = fluxhub::kernel::InputMode::Remote;
    let mut mouse = SlotContext::default();
    mouse.input_mode = fluxhub::kernel::InputMode::AirMouse;
    assert_eq!(r.resolve("view", &remote).len(), 1);
    assert_eq!(r.resolve("view", &mouse).len(), 0);
}

#[test]
fn slot_unregister_is_exact() {
    let mut r = SlotRegistry::new();
    r.register(SlotContribution::new("view", "a", "com.a.x"));
    r.register(SlotContribution::new("view", "b", "com.a.x"));
    r.register(SlotContribution::new("view", "a", "com.b.y"));
    assert_eq!(r.unregister("view", "com.a.x", Some("a")), 1);
    assert_eq!(r.len("view"), 2);
    assert_eq!(r.unregister_plugin("com.a.x"), 1);
    assert_eq!(r.len("view"), 1);
}

/// 注册表装载后，插槽容器里能按业务层视角解析（组合根只读 resolve）。
#[test]
fn registry_exposes_slots_after_load() {
    let reg = fluxhub::plugins::load_common_plugins().unwrap();
    let theme = reg.slots().resolve("theme", &SlotContext::default());
    assert_eq!(theme.len(), 1, "theme 是单占槽，恒 1");
    assert_eq!(theme[0].plugin_id, "com.fluxhub.core.theme-a");
    let views = reg.slots().resolve("view", &SlotContext::default());
    assert!(views
        .iter()
        .any(|v| v.plugin_id == "com.fluxhub.core.list-single"));
}

// ---------------------------------------------------------------------------
// ③ Storage：§6 十张表 + 迁移 + 两模式卸载
// ---------------------------------------------------------------------------

#[test]
fn storage_schema_matches_spec() {
    let s = Storage::open_in_memory().unwrap();
    let want = [
        "book_progress",
        "download_task",
        "epg",
        "favorite",
        "history",
        "kv",
        "offline_media",
        "plugin_config",
        "source",
        "source_item",
        "translation_cache",
    ];
    let tables = s.tables().unwrap();
    for t in want {
        assert!(tables.contains(&t.to_string()), "缺表 {t}，实际 {tables:?}");
    }
    let idx = s.indexes().unwrap();
    assert!(idx.contains(&"idx_item_source".to_string()));
    assert!(idx.contains(&"idx_epg_time".to_string()));
    assert_eq!(
        s.schema_version().unwrap(),
        fluxhub::kernel::storage::SCHEMA_VERSION
    );
}

#[test]
fn storage_migration_is_idempotent() {
    let mut s = Storage::open_in_memory().unwrap();
    let v1 = s.schema_version().unwrap();
    assert_eq!(s.migrate().unwrap(), v1, "二次迁移不应重复建表/加版本");
}

#[test]
fn storage_source_item_roundtrip_with_xtream_fields() {
    let s = Storage::open_in_memory().unwrap();
    let row = fluxhub::kernel::storage::SourceItemRow {
        source_id: 7,
        title: "CCTV-1".into(),
        media_type: "live".into(),
        url: Some("http://h/1.m3u8".into()),
        thumb: Some("http://h/1.png".into()),
        category: Some("央视".into()),
        need_resolve: true,
        resolve_ref: Some("series:42".into()),
        headers: None,
        meta: Some("{\"hd\":true}".into()),
        epg_id: Some("cctv1".into()),
        xtream_type: Some("live".into()),
        xtream_id: Some("1001".into()),
    };
    s.put_source_item(&row).unwrap();
    let got = s.source_items(7, Some("央视")).unwrap();
    assert_eq!(got.len(), 1);
    assert!(got[0].need_resolve);
    assert_eq!(got[0].xtream_id.as_deref(), Some("1001"));
    assert_eq!(s.count_source_items("live").unwrap(), 1);
}

#[test]
fn storage_epg_unique_key_upserts() {
    let s = Storage::open_in_memory().unwrap();
    s.put_epg("cctv1", Some("CCTV-1"), "新闻联播", None, 100, 200, None)
        .unwrap();
    s.put_epg(
        "cctv1",
        Some("CCTV-1"),
        "新闻联播(改)",
        None,
        100,
        260,
        None,
    )
    .unwrap();
    assert_eq!(
        s.count_epg().unwrap(),
        1,
        "唯一键 (epg_channel_id,start_ts) 应 upsert"
    );
}

#[test]
fn uninstall_two_modes() {
    let mut reg = fluxhub::plugins::load_common_plugins().unwrap();
    let id = "com.acme.translate";
    reg.storage().ns_set(id, "cache:a", "v").unwrap();
    // L2：宿主管的那份参数在 `plugin_config` 表里，与 kv 缓存域是两处落点。
    reg.storage()
        .plugin_config_save(id, r#"{"target":"zh"}"#, 1)
        .unwrap();
    // 模式一：禁用保留文件与配置
    reg.disable(id).unwrap();
    assert_eq!(reg.storage().ns_count(id).unwrap(), 1, "禁用不得清配置");
    assert!(
        reg.storage().plugin_config_load(id).unwrap().is_some(),
        "禁用不得清插件参数"
    );
    reg.enable(id).unwrap();
    assert_eq!(
        reg.storage().ns_get(id, "cache:a").unwrap().as_deref(),
        Some("v")
    );
    // 模式二：彻底删除清该插件独立域（kv 缓存 + plugin_config 两处都要清）
    assert_eq!(reg.uninstall(id).unwrap(), 0, "卸载后该 id 残留必须为 0");
    assert_eq!(reg.storage().ns_count(id).unwrap(), 0);
    assert!(
        reg.storage().plugin_config_load(id).unwrap().is_none(),
        "卸载必须清 plugin_config，否则重装同名插件会读回上一轮参数"
    );
    assert_eq!(
        reg.slots().len("translate_provider"),
        0,
        "卸载必须撤插槽贡献"
    );
}

/// on_unload 逆序 dispose（§4.10.3）：卸载必须触发资源级回收，禁用/启用不得触发。
/// 默认空实现让 20 个 builtin 零改动，这里用覆写计数的插件证明钩子真的接通。
#[test]
fn uninstall_calls_on_unload_but_disable_does_not() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Disposable(Manifest, Arc<AtomicUsize>);
    impl Plugin for Disposable {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn on_enable(&mut self, _h: &mut Host) -> Result<(), KernelError> {
            Ok(())
        }
        fn on_disable(&mut self, _h: &mut Host) -> Result<(), KernelError> {
            Ok(())
        }
        fn on_unload(&mut self, _h: &mut Host) -> Result<(), KernelError> {
            self.1.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn as_any(&mut self) -> &mut dyn Any {
            self
        }
    }

    let counter = Arc::new(AtomicUsize::new(0));
    let mut reg = Registry::new().unwrap();
    reg.load(Box::new(Disposable(m(BASE), counter.clone())))
        .unwrap();
    // 禁用→启用属于可逆停用，不该触发资源回收。
    reg.disable("com.acme.demo").unwrap();
    reg.enable("com.acme.demo").unwrap();
    assert_eq!(counter.load(Ordering::SeqCst), 0, "停用/启用不得 on_unload");
    // 彻底卸载触发且只触发一次。
    assert_eq!(reg.uninstall("com.acme.demo").unwrap(), 0);
    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "卸载必须恰好 on_unload 一次"
    );
}

// ---------------------------------------------------------------------------
// ③b 启用集：停用只影响「下发」，不影响「声明」
// ---------------------------------------------------------------------------

#[test]
fn disabled_plugins_are_listed_and_filtered_out_of_slots() {
    use fluxhub::kernel::slots::SlotContext;

    let mut reg = fluxhub::plugins::load_common_plugins().unwrap();
    let id = "com.fluxhub.core.mpv";
    let ctx = SlotContext::default();

    // 默认全启用：名单空、插槽能取到 core.mpv 的控制条动作。
    assert!(reg.disabled_ids().is_empty());
    let (items, _) = reg.resolve_slot("control_action", &ctx);
    assert!(!items.is_empty(), "默认应有控制条动作");
    assert!(items.iter().all(|i| i.plugin_id == id));

    // 停用：名单记上，下发的插槽里没有它，但**声明还在**（重新启用不必重装）。
    assert!(reg.set_enabled(id, false).unwrap());
    assert_eq!(reg.disabled_ids(), vec![id.to_string()]);
    assert!(!reg.is_enabled(id));
    assert_eq!(
        reg.slots().len("control_action"),
        5,
        "声明必须保留，只过滤下发"
    );
    let (items, overflow) = reg.resolve_slot("control_action", &ctx);
    assert!(items.is_empty(), "停用插件的贡献不许下发");
    assert!(overflow.is_empty());

    // 幂等：再停一次返回 false（没变化），不报错。
    assert!(!reg.set_enabled(id, false).unwrap());

    // 重新启用：插槽回来，名单清空。
    assert!(reg.set_enabled(id, true).unwrap());
    assert!(reg.disabled_ids().is_empty());
    let (items, _) = reg.resolve_slot("control_action", &ctx);
    assert!(!items.is_empty());
}

#[test]
fn playback_driver_is_the_enabled_play_engine_contributor() {
    let mut reg = fluxhub::plugins::load_common_plugins().unwrap();
    // 默认：唯一贡献 play_engine seam 的 core.mpv 就是播放驱动。
    assert_eq!(
        reg.enabled_playback_driver().as_deref(),
        Some("com.fluxhub.core.mpv")
    );
    // 停用：驱动消失——播放链的判据就是它，不是硬编码的插件 id。
    reg.set_enabled("com.fluxhub.core.mpv", false).unwrap();
    assert_eq!(
        reg.enabled_playback_driver(),
        None,
        "停用播放驱动后不该还有驱动"
    );
    // 停一个不贡献 play_engine 的插件：驱动不受影响（判据认 seam，不认任意 id）。
    let mut reg2 = fluxhub::plugins::load_common_plugins().unwrap();
    reg2.set_enabled("com.fluxhub.core.m3u", false).unwrap();
    assert_eq!(
        reg2.enabled_playback_driver().as_deref(),
        Some("com.fluxhub.core.mpv"),
        "停掉非播放插件不应牵连播放驱动"
    );
    // 重新启用恢复。
    reg.set_enabled("com.fluxhub.core.mpv", true).unwrap();
    assert_eq!(
        reg.enabled_playback_driver().as_deref(),
        Some("com.fluxhub.core.mpv")
    );
}

#[test]
fn apply_disabled_ignores_unknown_ids_and_keeps_order_safe() {
    let mut reg = fluxhub::plugins::load_common_plugins().unwrap();
    // 名单里混一个已卸载/拼错的 id：忽略，不让启动失败。
    let applied = reg
        .apply_disabled(&[
            "com.acme.gone".to_string(),
            "com.fluxhub.core.m3u".to_string(),
        ])
        .unwrap();
    assert_eq!(applied, vec!["com.fluxhub.core.m3u".to_string()]);
    assert!(!reg.is_enabled("com.fluxhub.core.m3u"));
    // 重复应用：已经停用的不再报「实际停用」。
    let again = reg
        .apply_disabled(&["com.fluxhub.core.m3u".to_string()])
        .unwrap();
    assert!(again.is_empty(), "重复应用停用名单应为空操作");
}

// ---------------------------------------------------------------------------
// ④ 运行时权限：§4.10.5 未信任只允许 Ping / 声明≠放行
// ---------------------------------------------------------------------------

struct Dummy(Manifest);

impl Plugin for Dummy {
    fn manifest(&self) -> &Manifest {
        &self.0
    }
    fn on_enable(&mut self, _h: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }
    fn on_disable(&mut self, _h: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[test]
fn runtime_permission_gate() {
    let mut reg = Registry::new().unwrap();
    let unsigned = BASE.replace("\"signed\"", "\"unsigned\"");
    reg.load(Box::new(Dummy(m(&unsigned)))).unwrap();

    assert!(reg.authorize("com.acme.demo", "ping", None).is_ok());
    assert!(matches!(
        reg.authorize("com.acme.demo", "parse", None),
        Err(KernelError::PermissionDenied(_))
    ));

    // 禁用后连 ping 都不给
    reg.disable("com.acme.demo").unwrap();
    assert!(reg.authorize("com.acme.demo", "ping", None).is_err());
}

/// 已签名插件按 manifest 声明放行；未声明的权限仍拒（声明≠自动放行）。
#[test]
fn runtime_permission_follows_declaration() {
    let mut reg = Registry::new().unwrap();
    reg.load(Box::new(Dummy(m(BASE)))).unwrap();
    assert!(reg
        .authorize("com.acme.demo", "listen", Some(Permission::Network))
        .is_ok());
    assert!(matches!(
        reg.authorize("com.acme.demo", "read_file", Some(Permission::LocalFile)),
        Err(KernelError::PermissionDenied(_))
    ));
    assert!(reg.authorize("com.acme.demo", "ping", None).is_ok());
}
