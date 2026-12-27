//! S5 门禁：下载选路/任务映射/三 provider/权限/离线库/巡检/分级事件双队列。
//!
//! 全部走固定应答桩与内存 SQLite，不联网、不起进程、不碰真实磁盘。
use fluxhub::kernel::event_bus::{classify_topic, EventBus, EventPriority, QueueStats};
use fluxhub::kernel::manifest::{validate, Permission, TrustLevel};
use fluxhub::kernel::registry::Registry;
use fluxhub::kernel::storage::{
    DownloadTaskRow, FileProbe, InspectionReport, SizeMismatch, Storage,
};
use fluxhub::kernel::Plugin;
use fluxhub::kernel::{KernelError, OfflineMediaRow};
use fluxhub::plugins::s5_downloads::{
    ExternalDownload, FLUXDOWN_BINARY, GALLERY_BINARY, MDM_BINARY,
};
use fluxhub::seam::download::{
    select_brand, DownloadBrand, DownloadCommand, DownloadError, DownloadEvent, DownloadProvider,
    DownloadReply, DownloadRequest, DownloadTransport, NoopTransport, Probe, TaskMap, TaskSnapshot,
};
use fluxhub::seam::TaskState;
use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// 桩
// ---------------------------------------------------------------------------

#[derive(Default)]
struct EngineStub {
    available: Vec<String>,
    spawned: Vec<(String, Vec<String>)>,
    pid: u32,
}

impl EngineStub {
    fn with(binaries: &[&str]) -> Self {
        Self {
            available: binaries.iter().map(|s| s.to_string()).collect(),
            spawned: Vec::new(),
            pid: 1000,
        }
    }
}

impl DownloadTransport for EngineStub {
    fn execute(&mut self, cmd: &DownloadCommand) -> Result<DownloadReply, DownloadError> {
        match cmd {
            DownloadCommand::Probe { binary } => {
                Ok(DownloadReply::Probe(if self.available.contains(binary) {
                    Probe::available("gate-1.0")
                } else {
                    Probe::missing()
                }))
            }
            DownloadCommand::Spawn { program, args } => {
                self.spawned.push((program.clone(), args.clone()));
                self.pid += 1;
                Ok(DownloadReply::Spawned { pid: self.pid })
            }
            DownloadCommand::Head { .. } => Ok(DownloadReply::Head {
                status: 200,
                content_length: Some(4096),
            }),
        }
    }
}

struct ProbeStub {
    files: HashMap<String, u64>,
}

impl ProbeStub {
    fn new(files: &[(&str, u64)]) -> Self {
        Self {
            files: files.iter().map(|(p, s)| (p.to_string(), *s)).collect(),
        }
    }
}

impl FileProbe for ProbeStub {
    fn exists(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }
    fn size(&self, path: &str) -> Option<u64> {
        self.files.get(path).copied()
    }
}

// ---------------------------------------------------------------------------
// 1. 选路（URL → 引擎）
// ---------------------------------------------------------------------------

#[test]
fn gate_1_routing_priorities() {
    // 图站优先：图站 CDN 上的 mp4 不能被 MDM 抢走
    assert_eq!(
        select_brand("https://twitter.com/u/status/1/video.mp4"),
        DownloadBrand::GalleryDl
    );
    assert_eq!(
        select_brand("https://i.pixiv.net/img/a.png"),
        DownloadBrand::GalleryDl
    );
    // HLS / 种子 → FluxDown；查询串不能干扰后缀判断
    assert_eq!(
        select_brand("https://cdn.example.com/live.m3u8?token=abc"),
        DownloadBrand::FluxDown
    );
    assert_eq!(
        select_brand("https://cdn.example.com/hls/seg.ts"),
        DownloadBrand::FluxDown
    );
    assert_eq!(
        select_brand("magnet:?xt=urn:btih:abc"),
        DownloadBrand::FluxDown
    );
    assert_eq!(
        select_brand("https://x/film.torrent"),
        DownloadBrand::FluxDown
    );
    // 其余直链 → MDM；含图站域名子串的普通域名不误伤
    assert_eq!(
        select_brand("https://cdn.example.com/movie.mp4"),
        DownloadBrand::Mdm
    );
    assert_eq!(
        select_brand("https://examplex.com/a.mp4"),
        DownloadBrand::Mdm
    );
}

// ---------------------------------------------------------------------------
// 2. 任务映射（主 task_id ↔ 插件内部 ID）
// ---------------------------------------------------------------------------

#[test]
fn gate_2_task_map_roundtrip_and_isolation() {
    let mut map = TaskMap::new();
    let a = map.allocate("com.acme.mdm", "dl-0001");
    let b = map.allocate("com.acme.fluxdown", "dl-0001");
    assert_eq!(a, "fh-0001");
    assert_eq!(b, "fh-0002");
    // 同内部 ID、不同插件必须可区分
    assert_eq!(map.resolve(&a), Some(("com.acme.mdm", "dl-0001")));
    assert_eq!(map.resolve(&b), Some(("com.acme.fluxdown", "dl-0001")));
    assert_eq!(
        map.master_of("com.acme.fluxdown", "dl-0001"),
        Some(b.as_str())
    );
    // 进度事件载荷带主 id 与内部 id，消费者不需要知道映射细节
    let event = DownloadEvent::Progress {
        master: a.clone(),
        plugin: "com.acme.mdm".into(),
        brand: DownloadBrand::Mdm,
        task: TaskSnapshot {
            inner_id: "dl-0001".into(),
            state: TaskState::Running,
            percent: 12.5,
            speed_bps: 2048,
            error: None,
        },
    };
    let payload = event.payload();
    assert_eq!(payload["taskId"], a);
    assert_eq!(payload["innerId"], "dl-0001");
    assert_eq!(payload["engine"], "mdm");
    assert_eq!(payload["state"], "running");
    assert!(
        payload.get("Progress").is_none(),
        "载荷必须扁平，无枚举外标签"
    );
    assert!(map.remove(&a).is_some());
    assert_eq!(map.len(), 1);
}

// ---------------------------------------------------------------------------
// 3. 三 provider：能力探测、状态机、不伪造执行
// ---------------------------------------------------------------------------

#[test]
fn gate_3_missing_binary_never_fakes_success() {
    let mut stub = EngineStub::with(&[]);
    let mut providers: Vec<Box<dyn DownloadProvider>> = vec![
        Box::new(ExternalDownload::mdm()),
        Box::new(ExternalDownload::fluxdown()),
        Box::new(ExternalDownload::gallery_dl()),
    ];
    let req = DownloadRequest::new("https://x/a.mp4", "/tmp/a.mp4");
    for p in &mut providers {
        assert_eq!(
            p.ping(&mut stub).unwrap_err().code(),
            "E_DOWNLOAD_NO_ENGINE"
        );
        assert_eq!(
            p.submit(&mut stub, &req).unwrap_err().code(),
            "E_DOWNLOAD_NO_ENGINE"
        );
        assert!(p.list().is_empty(), "探测失败不得留下幽灵任务");
    }
    // NoopTransport 同样不伪造
    let mut noop = NoopTransport;
    match noop
        .execute(&DownloadCommand::Probe { binary: "x".into() })
        .unwrap()
    {
        DownloadReply::Probe(p) => assert!(!p.available),
        _ => panic!("probe 必须返回 Probe"),
    }
}

#[test]
fn gate_3_provider_state_machine_and_headers() {
    let mut stub = EngineStub::with(&[MDM_BINARY, FLUXDOWN_BINARY, GALLERY_BINARY]);
    let mut p = ExternalDownload::mdm();
    assert_eq!(p.ping(&mut stub).unwrap(), Probe::available("gate-1.0"));

    let req = DownloadRequest::new("https://x/a.mp4", "/tmp/a.mp4")
        .with_title("A")
        .with_header("Cookie", "sid=abc")
        .with_header("Authorization", "Bearer t")
        .with_total_size(4096);
    let id = p.submit(&mut stub, &req).expect("engine available");
    assert!(id.starts_with("mdm-"));
    assert_eq!(p.list().len(), 1);

    let (program, args) = &stub.spawned[0];
    assert_eq!(program, MDM_BINARY);
    assert!(args.contains(&"https://x/a.mp4".to_string()));
    assert!(args.contains(&"--output".to_string()));
    assert!(args.contains(&"/tmp/a.mp4".to_string()));
    assert!(args.iter().any(|a| a.contains("sid=abc")));
    assert!(args.iter().any(|a| a.contains("Bearer t")));

    // 只有 Running 接受进度；100% 自动 Done；取消后不再接受进度
    assert!(p.pause(&id).is_ok());
    assert_eq!(p.list()[0].state, TaskState::Paused);
    assert!(!p.update_progress(&id, 50.0, 100, None));
    assert!(p.resume(&id).is_ok());
    assert!(p.update_progress(&id, 60.0, 2048, None));
    assert_eq!(p.list()[0].percent, 60.0);
    assert_eq!(p.list()[0].speed_bps, 2048);
    assert!(p.update_progress(&id, 100.0, 0, None));
    assert_eq!(p.list()[0].state, TaskState::Done);
    assert!(p.cancel(&id).is_ok());
    assert_eq!(p.list()[0].state, TaskState::Cancelled);
}

// ---------------------------------------------------------------------------
// 4. 权限（manifest 校验 + Registry::authorize）
// ---------------------------------------------------------------------------

#[test]
fn gate_4_manifests_and_runtime_authorization() {
    let mut reg = Registry::new().unwrap();
    for plugin in [
        ExternalDownload::mdm(),
        ExternalDownload::fluxdown(),
        ExternalDownload::gallery_dl(),
    ] {
        let m = plugin.manifest();
        validate(m).unwrap_or_else(|e| panic!("{} manifest invalid: {e}", m.id));
        assert_eq!(m.category.as_str(), "download_provider");
        assert!(m.permissions.contains(&Permission::Network));
        assert!(m.permissions.contains(&Permission::LocalFile));
        assert_eq!(m.trust_level, TrustLevel::Signed);
        // 保持禁用，先验证未启用时任何方法都被拒
        reg.load_with(Box::new(plugin), false).unwrap();
    }
    assert_eq!(reg.manifests().len(), 3);

    let id = "com.acme.mdm";
    // 未启用时任何方法都拒绝
    assert!(matches!(
        reg.authorize(id, "submit", Some(Permission::Network)),
        Err(KernelError::PermissionDenied(_))
    ));
    reg.enable(id).unwrap();
    assert!(reg
        .authorize(id, "submit", Some(Permission::Network))
        .is_ok());
    assert!(reg
        .authorize(id, "submit", Some(Permission::LocalFile))
        .is_ok());
    // 声明 ≠ 放行：未声明的权限必须拒绝
    assert!(matches!(
        reg.authorize(id, "submit", Some(Permission::Device)),
        Err(KernelError::PermissionDenied(_))
    ));
    assert!(matches!(
        reg.authorize("com.no.such.plugin", "ping", None),
        Err(KernelError::PluginNotFound(_))
    ));
}

// ---------------------------------------------------------------------------
// 5. 离线库与巡检（内存 SQLite + 固定文件桩）
// ---------------------------------------------------------------------------

#[test]
fn gate_5_download_task_to_library_and_inspection() {
    let mut storage = Storage::open_in_memory().unwrap();
    storage.migrate().unwrap();

    let mut task = DownloadTaskRow::new("fh-0001", "com.acme.mdm");
    task.title = "A".into();
    task.url = "https://x/a.mp4".into();
    task.headers = Some(r#"{"Cookie":"sid=abc"}"#.into());
    task.save_path = "/lib/a.mp4".into();
    task.total_size = Some(4096);
    task.status = "running".into();
    storage.put_download_task(&task).unwrap();
    assert!(storage.download_task("fh-0001").unwrap().is_some());
    // schema 的 status 只有 pending/running/paused/error 四态；完成不是第五态，
    // 而是通过 complete_download 直接把任务移入离线库。
    assert!(storage
        .update_download_progress("fh-0001", 4096, 0.0, "running", None)
        .unwrap());

    // 完成：同事务内 task → offline_media，headers 随任务持久化
    let stored = storage.download_task("fh-0001").unwrap().unwrap();
    assert_eq!(stored.headers.as_deref(), Some(r#"{"Cookie":"sid=abc"}"#));
    assert_eq!(stored.downloaded, 4096);
    let id = storage
        .complete_download("fh-0001", "/lib/a.mp4", Some(r#"{"bytes":4096}"#))
        .unwrap();
    assert!(
        storage.download_task("fh-0001").unwrap().is_none(),
        "完成后任务应移出"
    );
    let medias = storage.offline_medias().unwrap();
    assert_eq!(medias.len(), 1);
    assert_eq!(medias[0].id, id);
    assert_eq!(medias[0].expected_bytes(), Some(4096));

    // 巡检：缺失 / 大小不符 / 孤儿三种情况一并覆盖
    let mut orphan = OfflineMediaRow {
        id: 0,
        task_uuid: "fh-0002".into(),
        source_id: None,
        source_item_id: Some(9999),
        title: "orphan".into(),
        thumb: None,
        local_path: "/lib/orphan.mp4".into(),
        meta: Some(r#"{"bytes":100}"#.into()),
        created_at: 0,
    };
    orphan.id = storage.put_offline_media(&orphan).unwrap();
    let probe = ProbeStub::new(&[
        ("/lib/a.mp4", 2048),     // 存在但大小不符
        ("/lib/orphan.mp4", 100), // 大小正确，但源条目不存在 → 孤儿
    ]);
    let report: InspectionReport = storage.inspect_offline(&probe).unwrap();
    assert_eq!(report.checked, 2);
    assert_eq!(
        report.size_mismatch,
        vec![SizeMismatch {
            path: "/lib/a.mp4".into(),
            expected: 4096,
            actual: 2048
        }]
    );
    assert!(report.missing.is_empty());
    assert_eq!(report.orphans.len(), 1);
    assert!(report.orphans[0].contains("9999"));

    // 文件消失后再次巡检 → missing
    let empty = ProbeStub::new(&[]);
    let report = storage.inspect_offline(&empty).unwrap();
    assert_eq!(report.missing.len(), 2);
}

// ---------------------------------------------------------------------------
// 6. 分级事件双队列
// ---------------------------------------------------------------------------

#[test]
fn gate_6_classification_and_synchronous_high() {
    assert_eq!(classify_topic("play_engine:state"), EventPriority::High);
    assert_eq!(classify_topic("player:volume"), EventPriority::High);
    assert_eq!(classify_topic("input:action"), EventPriority::High);
    assert_eq!(classify_topic("subtitle:translated"), EventPriority::High);
    for topic in [
        "download:progress",
        "download:error",
        "tts:done",
        "translate:result",
        "log:line",
        "cache:evict",
        "epg:loaded",
        "plugin:log",
    ] {
        assert_eq!(classify_topic(topic), EventPriority::Low, "{topic}");
    }
    assert_eq!(classify_topic("unknown:topic"), EventPriority::High);

    let bus = EventBus::new();
    let rx = bus.take_receiver().unwrap();
    bus.emit(
        "com.fluxhub.core.mpv",
        "play_engine:first_frame",
        serde_json::json!({}),
    );
    let e = rx.try_recv().expect("高优必须同步可见");
    assert_eq!(e.priority, EventPriority::High);
    let stats: QueueStats = bus.stats();
    assert_eq!(stats.high_emitted, 1);
    assert_eq!(stats.low_emitted, 0);
}

#[test]
fn gate_6_low_queue_isolated_and_auditable() {
    let bus = EventBus::new();
    let rx: Receiver<_> = bus.take_receiver().unwrap();
    for i in 0..200 {
        bus.emit(
            "com.acme.mdm",
            "download:progress",
            serde_json::json!({ "i": i }),
        );
    }
    // 注意：并行测试中 worker 可能已转发部分批次，不能断言主通道为空。
    // 隔离的正确证据是计数审计：发射数与转发数守恒，且未发射任何高优。
    let stats = bus.stats();
    assert_eq!(stats.low_emitted, 200);
    assert_eq!(stats.low_forwarded + stats.low_pending, 200);
    assert_eq!(stats.high_emitted, 0);

    // 高优插入后必须有限时间内可达；同一循环累计低优，避免把先到的低优丢掉。
    bus.emit(
        "com.fluxhub.core.mpv",
        "player:channel",
        serde_json::json!({ "id": "A" }),
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let (mut high_seen, mut low_seen) = (0, 0);
    while Instant::now() < deadline && (high_seen < 1 || low_seen < 200) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(e) if e.topic == "player:channel" => {
                assert_eq!(e.priority, EventPriority::High);
                high_seen += 1;
            }
            Ok(e) if e.topic == "download:progress" => {
                assert_eq!(e.priority, EventPriority::Low);
                low_seen += 1;
            }
            Ok(_) => continue,
            Err(_) => continue,
        }
    }
    assert_eq!(high_seen, 1, "高优不能被低优洪泛阻塞");
    assert_eq!(low_seen, 200, "低优事件必须全部可达");
    let stats = bus.stats();
    assert_eq!(stats.high_emitted, 1);
    assert_eq!(stats.low_emitted, 200);
    assert_eq!(stats.low_forwarded, 200);
    assert_eq!(stats.low_pending, 0);
}

#[test]
fn gate_6_explicit_priority_override() {
    let bus = EventBus::new();
    let rx = bus.take_receiver().unwrap();
    bus.emit_priority("p", "tts:done", serde_json::json!({}), EventPriority::High);
    let e = rx.try_recv().unwrap();
    assert_eq!(e.priority, EventPriority::High);
    assert_eq!(bus.stats().high_emitted, 1);
    assert_eq!(bus.stats().low_emitted, 0);
}
