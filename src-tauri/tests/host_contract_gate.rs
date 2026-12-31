//! 三壳契约门禁：命令名、平台标识、slot 签名必须逐字对齐。
//!
//! 为什么需要它：Linux WebKit / Qt6 / Windows Tauri2 是三份互相看不见的源码。
//! 任何一处改名都不会报错——前端只会拿到 `undefined` 然后静默不工作。
//! 这些断言把「跨语言契约」变成可编译期检查的字符串比对。
//!
//! 本文件只读源码，不启动任何 GUI，也不需要 Qt6/Windows 工具链。
use fluxhub::shell::host_api::{self, HostShell};
use fluxhub::shell::playlist::{from_bytes, MAX_BYTES};
use serde_json::json;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}: {e}", p.display()))
}

fn exists(rel: &str) -> bool {
    root().join(rel).exists()
}

/// 真调一次共享命令。用于把「源码里出现过这个字符串」升级成「这个行为真的成立」。
fn call(name: &str, args: serde_json::Value) -> serde_json::Value {
    let r = host_api::dispatch_shared(HostShell::LinuxWebKit, name, &args)
        .unwrap_or_else(|| panic!("{name} 不在共享命令表里"));
    assert!(r.ok, "{name} 失败：{:?}", r.error);
    r.result
}

/// 把进程级库与注册表隔离到临时目录。
///
/// 不隔离就会读到开发机上真实的停用名单（`kv(app.plugins)`），测试结果随机器漂移。
fn isolate_store(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fluxhub-gate-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::env::set_var("FLUXHUB_DATA_DIR", &dir);
    host_api::storage_shutdown();
    host_api::plugins_shutdown();
    assert!(host_api::storage_init().is_ok(), "临时库应能初始化");
    dir
}

/// 从 `plugin_scan_all` 的数组里按 id 取一项。
fn item_of<'a>(scan: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    scan.as_array()
        .unwrap_or_else(|| panic!("plugin_scan_all 应返回数组：{scan}"))
        .iter()
        .find(|p| p["id"] == id)
        .unwrap_or_else(|| panic!("plugin_scan_all 里没有 {id}：{scan}"))
}

/// 测试用 base64 编码（标准字母表 + `=` 填充）。只为构造入参，不引依赖。
fn base64(bytes: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = ((chunk[0] as u32) << 16) | (b1 << 8) | b2;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// 「央视一套」的 GB18030 字节（与 `playlist.rs` 单测同一个样本，写死以免依赖 iconv 编码）。
const GBK_YANGSHI: &[u8] = &[0xd1, 0xeb, 0xca, 0xd3, 0xd2, 0xbb, 0xcc, 0xd7];

/// 从 `export type Platform = 'a' | 'b'` 里抽出全部单引号字面量。
fn ts_platform_union() -> Vec<String> {
    let src = read("src/lib/bridge/types.ts");
    let line = src
        .lines()
        .find(|l| l.trim_start().starts_with("export type Platform"))
        .expect("types.ts 里应有 export type Platform");
    line.split('\'')
        .skip(1)
        .step_by(2)
        .map(|s| s.trim().to_string())
        .collect()
}

#[test]
fn ts_platform_union_covers_every_native_shell() {
    let union = ts_platform_union();
    for shell in [
        HostShell::LinuxWebKit,
        HostShell::LinuxQt6,
        HostShell::WindowsTauri,
    ] {
        assert!(
            union.iter().any(|p| p == shell.platform()),
            "types.ts 的 Platform 缺少 {}，前端将无法识别该壳",
            shell.platform()
        );
    }
    // browser 是预览模式，不属于原生壳，但必须保留以免预览崩掉。
    assert!(union.iter().any(|p| p == "browser"));
}

#[test]
fn shared_commands_exclude_the_platform_specific_one() {
    // play_open 必须由各壳自己实现；一旦被塞进共享层，就意味着有人在壳里伪造播放。
    assert!(!host_api::SHARED_COMMANDS.contains(&host_api::PLAY_COMMAND));
    assert_eq!(
        host_api::all_commands().len(),
        host_api::SHARED_COMMANDS.len() + 1
    );
    // 卸载侧载插件是三壳共享契约：三端前端都调同一条命令，不能在某个壳里另造卸载器。
    assert!(
        host_api::SHARED_COMMANDS.contains(&"plugin_uninstall"),
        "plugin_uninstall 必须进共享命令表（卸载复用内核零残留语义）"
    );
    assert!(
        host_api::SHARED_COMMANDS.contains(&"epg_clear"),
        "epg_clear 必须进共享命令表（清空节目单要同时作用于三壳内存投影与磁盘）"
    );
    let store = read("src/lib/stores/epgStore.ts");
    assert!(
        store.contains("sendCommand<{ deleted: number }>('epg_clear', {})"),
        "前端清空必须走共享命令 epg_clear，不能自己删 localStorage 伪造空态"
    );
    let grid = read("src/lib/components/EpgGrid.svelte");
    assert!(
        grid.contains("确认清空") && grid.contains("clearEpg()"),
        "清空节目单必须是二次确认 + epg_clear，不允许点选即执行"
    );
}

#[test]
fn plugin_scan_reports_contributions_for_uninstall_impact() {
    // 卸载确认（§578）要列出「影响服务/订阅/插槽」，宿主必须按 manifest 事实下发
    // contributes 的 slots/seams，前端不该自己另写一份清单。
    let src = read("src-tauri/src/shell/host_api.rs");
    assert!(
        src.contains("\"slots\": m.contributes.slots")
            && src.contains("\"seams\": m.contributes.seams"),
        "plugin_scan_all 未下发 contributes slots/seams，卸载确认无法呈现影响面"
    );
}

#[test]
fn windows_shell_exposes_exactly_the_tauri_commands() {
    assert!(exists("windows-shell/src/main.rs"), "Windows 壳入口缺失");
    let src = read("windows-shell/src/main.rs");
    // TS 侧 tauri.ts 调用这三个名字，Tauri 用 fn 名注册命令，必须逐字一致。
    for cmd in ["fn host_info", "fn host_command", "fn set_hit_regions"] {
        assert!(src.contains(cmd), "windows-shell 缺少 `{cmd}`");
    }
    assert!(
        src.contains("HostShell::WindowsTauri"),
        "Windows 壳必须用 windows-tauri 身份调 host_api"
    );
    // 共享命令必须走三壳唯一一份的 dispatch_shared；play_open 属平台面，由 Windows 壳
    // 显式路由到内置播放器（不再用 dispatch_or_unsupported 一刀切返回 unsupported）。
    assert!(
        src.contains("host_api::dispatch_shared"),
        "Windows 壳必须经 dispatch_shared 分发共享命令"
    );
    // 批 1/C4 起 play_open 是一个展开块（先停流与双轨、bump 代次，再调播放器），
    // 因此分两段断言：分支名 + 真正落到 player::play_open，避免只匹配单行写法。
    assert!(
        src.contains("\"play_open\" =>") && src.contains("player::play_open(&app, &args)"),
        "play_open 必须由 Windows 壳显式路由到内置播放器，不能有旁路"
    );
}

#[test]
fn bridge_and_windows_shell_wire_the_three_former_placeholders() {
    let tauri = read("src/lib/bridge/tauri.ts");
    assert!(tauri.contains("invoke<HitRegionsResult>('set_hit_regions'"));
    assert!(tauri.contains("hostOp('native_menu'"));
    assert!(tauri.contains("hostOp('set_subtitle'"));
    assert!(!tauri.contains("[stub]"), "桥里不能再有假成功的 stub");
    assert!(!read("src/lib/bridge/webkit.ts").contains("[stub]"));
    assert!(!read("src/lib/bridge/index.ts").contains("[stub]"));
    let main_rs = read("windows-shell/src/main.rs");
    for needle in [
        "\"native_menu\" =>",
        "\"set_subtitle\" =>",
        "hit_region_host::apply(&app, &args)",
        "subtitle_track_args",
    ] {
        assert!(main_rs.contains(needle), "Windows 壳缺少接线 `{needle}`");
    }
    assert!(exists("windows-shell/src/native_menu.rs"));
    assert!(read("windows-shell/src/native_menu.rs").contains("TrackPopupMenuEx"));
    assert!(read("windows-shell/src/hit_region_host.rs").contains("SetWindowRgn"));
    let api = read("src-tauri/src/shell/host_api.rs");
    assert!(api.contains("pub fn subtitle_track_args"));
    assert!(api.contains("super::hit_regions::parse"));
    let qt = read("qt6-shell/src/host_bridge.cpp");
    assert!(qt.contains("dispatch(QStringLiteral(\"native_menu\")"));
    assert!(qt.contains("dispatch(QStringLiteral(\"set_subtitle\")"));
    // 仍然只有 4 个 Tauri command：新能力都走 host_command / 现有 set_hit_regions。
    let perm = read("windows-shell/permissions/fluxhub.toml");
    assert!(!perm.contains("\"native_menu\"") && !perm.contains("\"set_subtitle\""));
}

#[test]
fn windows_config_points_at_the_same_bundle() {
    let cfg = read("windows-shell/tauri.conf.json");
    assert!(
        cfg.contains("../src-tauri/assets"),
        "Windows 壳必须加载与 Linux 壳同一份 bundle，而不是另建一份前端"
    );
    assert!(
        exists("src-tauri/assets/index.html"),
        "bundle 产物不存在，先 npm run build"
    );
}

#[test]
fn qt_shell_registers_the_object_the_frontend_looks_for() {
    // qwebchannel.ts 里写死了 channel.objects.hostBridge，名字对不上就整条链断。
    let src = read("qt6-shell/src/main.cpp");
    assert!(
        src.contains("hostBridge"),
        "Qt6 壳必须把 QObject 注册成 hostBridge"
    );
    assert!(src.contains("QWebChannel"), "Qt6 壳必须建 QWebChannel");
    assert!(
        src.contains("qwebchannel.js"),
        "必须注入 qwebchannel.js，否则 window.QWebChannel 不存在"
    );

    let h = read("qt6-shell/src/host_bridge.h");
    assert!(
        h.contains("linux-qt") || read("qt6-shell/src/host_bridge.cpp").contains("linux-qt"),
        "Qt6 壳必须用 linux-qt 身份调 host_api"
    );
}

#[test]
fn qt_slots_match_the_ts_interface() {
    // qwebchannel.ts 的 QtObject 声明了这五个 slot；少一个前端就 forever pending。
    let h = read("qt6-shell/src/host_bridge.h");
    for slot in [
        "ready(",
        "setHitRegions(",
        "sendCommand(",
        "nativeMenu(",
        "setSubtitle(",
    ] {
        assert!(h.contains(slot), "Qt6 HostBridge 缺少 slot `{slot}`");
    }
    // 两个信号也要在，否则 onHoleRect / onNativeEvent 永远收不到。
    for sig in ["holeRect", "nativeEvent"] {
        assert!(h.contains(sig), "Qt6 HostBridge 缺少信号 `{sig}`");
    }
}

#[test]
fn qt_shell_goes_through_the_c_abi() {
    let cpp = read("qt6-shell/src/host_bridge.cpp");
    for sym in [
        "fh_host_dispatch",
        "fh_host_free",
        "fh_host_init",
        "fh_host_shutdown",
    ] {
        assert!(cpp.contains(sym), "Qt6 壳必须经 C ABI 调内核，缺少 `{sym}`");
    }
    // 自己再实现一套命令分发 = 第四套语义，必须禁止。
    assert!(
        !cpp.contains("plugin_scan_all"),
        "命令语义应在 Rust host_api，不应在 C++ 里重复实现"
    );
}

#[test]
fn qt_shell_opens_the_persistent_db_before_loading_the_page() {
    // 少了 init，命令会跑在临时库上：界面显示「已保存」，进程一退就没了。
    // 这类漏调不会编译报错，只能靠源码断言。
    let api = read("src-tauri/src/shell/host_api.rs");
    assert!(
        api.contains("pub fn storage_init"),
        "host_api 必须提供 storage_init"
    );
    assert!(
        api.contains("pub fn storage_shutdown"),
        "host_api 必须提供 storage_shutdown"
    );

    let capi = read("src-tauri/src/shell/capi.rs");
    for sym in ["fn fh_host_init", "fn fh_host_shutdown"] {
        assert!(
            capi.contains(sym),
            "capi 必须导出 `{sym}`，否则 Qt6 壳链接不到"
        );
    }

    let main = read("qt6-shell/src/main.cpp");
    let init_at = main
        .find("storageInit()")
        .expect("Qt6 壳必须在启动时调 storageInit()");
    let load_at = main.find("view.load(").expect("main.cpp 应有 view.load(");
    assert!(
        init_at < load_at,
        "storageInit 必须在 view.load 之前，否则首屏命令跑在临时库上"
    );
    assert!(
        main.contains("aboutToQuit") && main.contains("storageShutdown"),
        "退出时必须调 storageShutdown，否则 WAL 留给下次恢复"
    );
}

#[test]
fn qt_shell_links_the_cdylib_that_cargo_produces() {
    let cmake = read("qt6-shell/CMakeLists.txt");
    assert!(
        cmake.contains("libfluxhub.so"),
        "CMake 必须链接 cargo 产出的 cdylib"
    );
    assert!(cmake.contains("WebEngineWidgets"), "Qt6 壳需要 QtWebEngine");

    let cargo = read("src-tauri/Cargo.toml");
    assert!(
        cargo.contains("cdylib"),
        "Cargo.toml 必须产出 cdylib，否则 Qt6 壳链接不到"
    );
}

#[test]
fn windows_shell_does_not_pull_the_linux_backend() {
    let cargo = read("windows-shell/Cargo.toml");
    assert!(
        cargo.contains("default-features = false"),
        "Windows 壳不能拉 platform-linux，否则会引入 x11rb"
    );
    // 主 crate 必须真的把 x11 后端做成 feature，否则上面这句是空话。
    let main_cargo = read("src-tauri/Cargo.toml");
    assert!(
        main_cargo.contains("platform-linux"),
        "主 crate 缺少 platform-linux feature"
    );
    assert!(
        main_cargo.contains("optional = true"),
        "x11rb 必须是可选依赖"
    );
}

#[test]
fn windows_shell_grants_ipc_and_native_event_channel() {
    // Tauri 2 的硬规则：没有任何 capability 匹配窗口 label 时，webview 完全拿不到 IPC。
    // 旧壳只有三个 #[tauri::command]，没有 capabilities/permissions，前端 invoke 全部会被拒。
    let main_rs = read("windows-shell/src/main.rs");
    let perm = read("windows-shell/permissions/fluxhub.toml");
    let cap = read("windows-shell/capabilities/main.json");
    let cfg = read("windows-shell/tauri.conf.json");
    let ts = read("src/lib/bridge/tauri.ts");

    for cmd in [
        "host_info",
        "host_command",
        "set_hit_regions",
        "native_event_probe",
    ] {
        assert!(
            main_rs.contains(&format!("fn {cmd}")),
            "Windows 壳缺少命令 {cmd}"
        );
        assert!(
            perm.contains(&format!("\"{cmd}\"")),
            "权限文件没有放行命令 {cmd}"
        );
    }
    assert!(
        cap.contains("\"core:default\""),
        "capability 必须带上 Tauri 核心默认权限（含事件插件）"
    );
    assert!(
        cap.contains("\"host-commands\""),
        "capability 必须引用应用自有权限"
    );
    assert!(
        cfg.contains("\"label\": \"main\"") && cap.contains("\"main\""),
        "窗口 label 必须显式为 main，且与 capability 的 windows 匹配"
    );

    const EVENT: &str = "fluxhub://native-event";
    assert!(main_rs.contains(EVENT), "后端事件频道名不对");
    assert!(ts.contains(EVENT), "前端事件频道名与后端不一致");
    assert!(
        ts.contains("plugin:event|listen"),
        "Tauri 桥必须订阅真实事件，不能用 CustomEvent 占位"
    );
}

#[test]
fn windows_shell_opens_the_persistent_db_before_building_the_app() {
    // 与 Qt6 同理：漏调 init 不会编译报错，只会静默跑在临时库上——
    // 界面显示「已保存」，进程一退就没了。本机无 MSVC target，
    // 这条源码断言是这颗壳在当前环境里唯一能自动化的保障。
    let src = read("windows-shell/src/main.rs");
    let init_at = src
        .find("host_api::storage_init()")
        .expect("Windows 壳必须在启动时调 storage_init()");
    let build_at = src
        .find("tauri::Builder::default()")
        .expect("main.rs 应有 tauri::Builder::default()");
    assert!(
        init_at < build_at,
        "storage_init 必须在 Builder 之前：前端首帧就会问 settings_get，晚一步会先拿到 ephemeral"
    );
    assert!(
        src.contains("RunEvent::Exit") && src.contains("host_api::storage_shutdown()"),
        "退出时必须调 storage_shutdown，否则 WAL 留给下次恢复"
    );
    // Tauri 命令跑在线程池上，句柄是进程级单例，不能有第二条初始化路径。
    assert!(
        !src.contains("Storage::open("),
        "壳不该自己开库，句柄只能由 host_api::storage_init 持有"
    );
}

#[test]
fn shell_sources_do_not_hardcode_a_second_command_list() {
    // 允许出现具体命令名（作为字符串调用），但不允许再定义一份"命令表"。
    for rel in ["qt6-shell/src/host_bridge.cpp", "windows-shell/src/main.rs"] {
        let src = read(rel);
        assert!(
            !src.contains("const COMMANDS") && !src.contains("COMMANDS: &["),
            "{rel} 里出现了第二份命令表"
        );
    }
    // 命令表的唯一来源。
    let api = read("src-tauri/src/shell/host_api.rs");
    assert!(api.contains("pub const SHARED_COMMANDS"));
    for c in host_api::SHARED_COMMANDS {
        assert!(api.contains(c), "host_api 未声明 {c}");
    }
}

#[test]
fn boot_settings_are_injected_by_the_shell_and_read_by_the_store() {
    // 这两端只靠一个字符串契约相连：壳写 `window.__FLUXHUB_BOOT__`，
    // 前端 `settingsStore.read()` 读它。任何一边改名都不会编译报错，
    // 表现只是「清缓存后又开始闪一下」——正好是最难被发现的退化。
    let api = read("src-tauri/src/shell/host_api.rs");
    assert!(
        api.contains("pub fn boot_settings_script"),
        "host_api 必须提供 boot_settings_script"
    );
    assert!(
        api.contains("__FLUXHUB_BOOT__"),
        "注入的脚本必须写 window.__FLUXHUB_BOOT__"
    );

    let webview = read("src-tauri/src/shell/webview.rs");
    let inject_at = webview
        .find("boot_settings_script()")
        .expect("WebKit 壳必须在加载页面前注入引导设置");
    // 取调用点而不是 `extern "C"` 里的声明：声明在文件开头，按首次出现比大小永远为真。
    // 调用点允许换行排版（当前是多行实参），所以按最后一次出现定位调用而不是匹配单行文本。
    let load_at = webview
        .rfind("fh_show_staged(")
        .expect("webview 应有 fh_show_staged 调用");
    let decl_at = webview
        .find("fn fh_show_staged(")
        .expect("webview 应声明 fh_show_staged");
    assert!(load_at > decl_at, "定位到的必须是调用点而非声明");
    assert!(
        inject_at < load_at,
        "引导设置必须早于 fh_show_staged，否则页面已经开跑了"
    );

    let store = read("src/lib/stores/settingsStore.ts");
    assert!(
        store.contains("__FLUXHUB_BOOT__"),
        "前端 read() 必须消费 window.__FLUXHUB_BOOT__，否则注入白做"
    );
}

/// 启停必须贯穿播放链路：壳在起视频面前问同一份启用集，而不是自己读清单/硬编码。
/// 三壳里只有 WebKit 有真视频面，所以这条盯住它的 play_open 分支；
/// Qt6/Windows 的 play_open 走 unsupported，没有播放可贯穿。
#[test]
fn play_open_consults_the_shared_enabled_set_before_starting_engine() {
    let api = read("src-tauri/src/shell/host_api.rs");
    assert!(
        api.contains("pub fn playback_admission"),
        "宿主必须提供共享播放准入判据，壳不许自己查 manifest"
    );
    assert!(
        api.contains("enabled_playback_driver"),
        "准入判据必须落到内核的已启用驱动查询"
    );

    let webview = read("src-tauri/src/shell/webview.rs");
    // 门禁取「检查点 < 起播点」——只写「调用了」不算，顺序反了等于没拦。
    let check = webview
        .find("playback_admission()")
        .expect("WebKit play_open 必须先问播放准入");
    let open_at = webview
        .find("player_window::open(")
        .expect("WebKit play_open 应有起播调用");
    assert!(
        check < open_at,
        "准入检查必须早于起视频面，否则停用后仍会起引擎"
    );

    // 运行中停用要把已开播的内置播放器一起停掉（两者引擎不是同一实例）。
    let stop = webview
        .find("\"action\": \"stop\"")
        .expect("停用播放驱动时应停掉内置播放器");
    let set_enabled = webview
        .find("name == \"plugin_set_enabled\"")
        .expect("需监听停用命令以联动停播");
    assert!(set_enabled < stop, "停播联动应在停用命令分支里");

    // 逻辑会话与壳读同一份：构造入口 + 仲裁按 enabled 过滤 + 起播拒绝。
    let player = read("src-tauri/src/plugins/player.rs");
    assert!(
        player.contains("with_engine_and_disabled"),
        "逻辑会话须能按启用集构造"
    );
    assert!(
        player.contains("E_PLAY_DRIVER_DISABLED"),
        "停用驱动后起播须明确拒绝"
    );
    assert!(
        player.contains("contributed_actions()"),
        "仲裁只认已启用插件的声明"
    );
}

#[test]
fn bundle_directory_is_shared_by_all_three_shells() {
    // Qt6 用命令行/相对路径找 bundle，WebKit 用 include_str!，Tauri 用 frontendDist。
    // 三者最终都指向 src-tauri/assets/index.html。
    let bundle = Path::new("src-tauri/assets/index.html");
    assert!(root().join(bundle).exists(), "bundle 不存在");

    let webview = read("src-tauri/src/shell/webview.rs");
    assert!(
        webview.contains("assets/index.html"),
        "WebKit 壳应内嵌同一份 bundle"
    );

    let qt = read("qt6-shell/src/main.cpp");
    assert!(
        qt.contains("src-tauri/assets/index.html"),
        "Qt6 壳应默认找同一份 bundle"
    );
}

#[test]
fn playback_denial_is_visible_with_a_path_back_to_settings() {
    // 停用驱动后 play_open 被拒，不能只写进底部日志——用户要看得见原因、
    // 并且有一键回到设置页启用驱动的回退路径。三处钩子缺一不可。

    // 1) [行为] 宿主真的按 manifest 的 `play_engine` seam 下发标记——停用前是这样，
    //    停用后**仍然是**（徽章描述能力归属，不是启用状态）。
    //    这一条原来是 `api.contains("\"playDriver\"")`，只能证明字符串在文件里出现过，
    //    现在改成真调 `plugin_scan_all` 看字段：源码删了字段、或把 seam 判断改坏了，都会红。
    let prev = std::env::var_os("FLUXHUB_DATA_DIR");
    let dir = isolate_store("playback-denial");

    let scan = call("plugin_scan_all", json!({}));
    let mpv = item_of(&scan, "com.fluxhub.core.mpv");
    assert_eq!(
        mpv["playDriver"], true,
        "播放驱动必须带 playDriver 标记：{mpv}"
    );
    // 本机未上架的内置插件也要带索引元数据：permissions / trust / dependsOn / conflictsWith
    // 全部来自 manifest 事实，前端据此画权限/信任/依赖，不再靠前端写死。
    assert!(
        mpv["permissions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|p| p == "system")),
        "scan 必须带 decl permissions：{mpv}"
    );
    assert_eq!(mpv["trust"], "official", "scan 必须带 trust_level：{mpv}");
    assert!(
        mpv["dependsOn"].is_array() && mpv["conflictsWith"].is_array(),
        "scan 必须带依赖/互斥数组：{mpv}"
    );
    // 来源：未装 .fxp 的内置插件 origin=builtin，且显式带 null 的 sha256/size（前端据此区分
    // 「随宿主发行」与「侧载 .fxp」——不能靠 trust=official 猜，官方签名的侧载包也合法）。
    let mpv_obj = mpv.as_object().expect("scan 项是对象");
    assert_eq!(mpv["origin"], "builtin", "内置插件来源应为 builtin：{mpv}");
    assert!(
        mpv_obj.contains_key("sha256") && mpv["sha256"].is_null(),
        "内置插件 sha256 应为显式 null：{mpv}"
    );
    assert!(
        mpv_obj.contains_key("size") && mpv["size"].is_null(),
        "内置插件 size 应为显式 null：{mpv}"
    );
    let non_driver = item_of(&scan, "com.fluxhub.core.m3u");
    assert_eq!(
        non_driver["playDriver"], false,
        "不贡献 play_engine 的插件不该带标记（判据是 seam，不是写死的 id）：{non_driver}"
    );
    let drivers = scan
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["playDriver"] == true)
        .count();
    assert_eq!(drivers, 1, "当前清单里只应有一个播放驱动：{scan}");

    let before = host_api::playback_admission();
    assert!(before.admissible, "默认应可播");
    assert_eq!(
        before.driver.as_deref(),
        Some("com.fluxhub.core.mpv"),
        "准入解析出的驱动要与 scan 的标记一致"
    );

    // 停用 → 准入必须明确拒绝，且原因指得出去哪恢复（用户不能只看到「点了没反应」）。
    call(
        "plugin_set_enabled",
        json!({ "pluginId": "com.fluxhub.core.mpv", "enabled": false }),
    );
    let scan_off = call("plugin_scan_all", json!({}));
    let mpv_off = item_of(&scan_off, "com.fluxhub.core.mpv");
    assert_eq!(
        mpv_off["enabled"], false,
        "停用后 enabled 应为 false：{mpv_off}"
    );
    assert_eq!(
        mpv_off["playDriver"], true,
        "停用后徽章不该消失，否则用户失去「这插件为什么特殊」的线索：{mpv_off}"
    );

    let denied = host_api::playback_admission();
    assert!(!denied.admissible, "停用播放驱动后必须拒绝起播");
    assert_eq!(denied.driver, None, "被拒时不该还声称有驱动");
    let reason = denied.reason.expect("拒绝必须带原因，不能空手失败");
    assert!(
        reason.contains("重新启用播放驱动"),
        "原因要写清恢复路径（设置 → 插件）：{reason}"
    );

    // 恢复：单个开关即回到可播，不需要重启进程。
    call(
        "plugin_set_enabled",
        json!({ "pluginId": "com.fluxhub.core.mpv", "enabled": true }),
    );
    let restored = host_api::playback_admission();
    assert!(restored.admissible, "重新启用后应恢复可播");
    assert_eq!(restored.driver.as_deref(), Some("com.fluxhub.core.mpv"));

    host_api::storage_shutdown();
    host_api::plugins_shutdown();
    match prev {
        Some(v) => std::env::set_var("FLUXHUB_DATA_DIR", v),
        None => std::env::remove_var("FLUXHUB_DATA_DIR"),
    }
    std::fs::remove_dir_all(&dir).ok();

    // 2) 设置页：停用播放驱动前预警（按钮原地两段式确认，不用 window.confirm 以免壳吞模态），
    //    别让用户静默把自己弄到不能播。
    let settings = read("src/lib/components/SettingsView.svelte");
    assert!(
        settings.contains("p.enabled && p.playDriver && pluginConfirm !== p.id"),
        "停用播放驱动前必须先进入两段式确认态"
    );
    assert!(
        settings.contains("再点一次确认停用"),
        "确认态必须把停用后果（所有播放被拒）写清楚"
    );
    assert!(
        settings.contains("p.playDriver"),
        "预警必须由宿主下发的 playDriver 触发"
    );
    assert!(
        settings.contains("播放驱动"),
        "设置页必须给播放驱动那一行加醒目标记"
    );

    // 3) 两个播放入口把失败提到全局提示条，不能只写日志/一行小字。
    let store = read("src/lib/stores/playbackDenied.ts");
    assert!(store.contains("denyPlayback"), "须有全局的播放被拒入口");
    let app = read("src/App.svelte");
    assert!(
        app.contains("PlaybackDeniedNotice") && app.contains("onGoSettings"),
        "调试壳被拒要弹提示条并给回设置页的按钮"
    );
    assert!(
        app.contains("name === 'play_open'") && app.contains("denyPlayback("),
        "调试壳 play_open 失败必须写全局提示"
    );
    let playlist = read("src/lib/components/PlaylistImport.svelte");
    assert!(
        playlist.contains("denyPlayback(reason)"),
        "播放列表起播失败必须写全局提示，不能只留一行小字"
    );
}

#[test]
fn playlist_dragdrop_goes_through_base64_not_a_second_parser() {
    // 拖拽导入的数据通路：File 对象拿不到真路径 → 前端读字节成 base64 →
    // 后端 m3u_import 的 base64 分支解码 → 复用 playlist::from_bytes。
    // 门禁分两段：
    //   ① [行为] 同一份字节走 path 与走 base64 结果必须逐字段一致，且 GBK 由后端判、
    //      上限由字节入口守——这四条都是真调用，不是「源码里出现过某字符串」；
    //   ② [接线] 前端确实走 readAsDataURL + base64 入参（svelte 没有可执行环境，
    //      这一段只能是源码断言，见文末）。

    // ① [行为] 同一份字节，走 path 与走 base64 必须得到完全一样的条目。
    //    这是「没有第二个解析器」唯一能真验的方式：只要有人另写一套解析，
    //    两条通路的标题/分组/id 迟早分叉。
    let text = "#EXTM3U\n#EXTINF:-1 group-title=\"央视\",央视一套\nhttp://example.com/1.m3u8\n\
                #EXTINF:-1 group-title=\"卫视\",湖南卫视\nhttp://example.com/2.m3u8\n";
    let dir = std::env::temp_dir().join(format!("fluxhub-gate-m3u-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("ui.m3u");
    std::fs::write(&file, text.as_bytes()).unwrap();

    let by_path = call("m3u_import", json!({ "path": file.to_string_lossy() }));
    let by_b64 = call(
        "m3u_import",
        json!({ "base64": base64(text.as_bytes()), "fileName": "拖拽.m3u" }),
    );
    assert_eq!(
        by_b64["items"], by_path["items"],
        "base64 通路必须与 path 通路产出同一份条目"
    );
    assert_eq!(by_b64["count"], by_path["count"]);
    assert_eq!(by_b64["encoding"], by_path["encoding"]);
    assert_eq!(by_b64["count"], 2, "两条地址应解析成两个条目：{by_b64}");

    // ② [行为] GBK 字节经 base64 进来，编码判定必须发生在后端。
    //    前端若先读成文本，这里拿到的就是已经乱码的字符串，标题对不上。
    let mut gbk = b"#EXTM3U\n#EXTINF:-1,".to_vec();
    gbk.extend_from_slice(GBK_YANGSHI);
    gbk.extend_from_slice(b"\nhttp://example.com/gbk.m3u8\n");
    let g = call(
        "m3u_import",
        json!({ "base64": base64(&gbk), "fileName": "gbk.m3u" }),
    );
    assert_eq!(g["gbkDetected"], true, "GBK 列表应被后端检出：{g}");
    if g["encoding"] == "gb18030" {
        assert_eq!(
            g["items"][0]["title"], "央视一套",
            "转码后标题不该是乱码：{g}"
        );
    } else {
        // 没有 iconv 的环境：允许降级，但不许静默——必须有 warning。
        assert!(
            g["warning"].is_string(),
            "iconv 不可用时要如实警告，不能静默乱码：{g}"
        );
    }

    // ③ [行为] 非法 base64 要明确失败，不能默默当空文件导进去。
    let bad = host_api::m3u_import(&json!({ "base64": "!!!!", "fileName": "bad.m3u" }));
    assert!(!bad.ok, "非法 base64 必须失败");
    assert!(
        bad.error.unwrap_or_default().contains("base64"),
        "错误要说清是解码失败，而不是「没有可播放地址」"
    );

    // ④ [行为] 上限在字节入口守住：base64 分支绕过了 import_path 的 meta.len() 检查，
    //    只能靠 from_bytes 这道闸（原来这条是断言源码里有那句 if）。
    let oversized = vec![b'a'; MAX_BYTES as usize + 1];
    let e = from_bytes("/tmp/oversized.m3u", &oversized).unwrap_err();
    assert!(e.contains("超过上限"), "超过字节上限必须拒绝：{e}");
    std::fs::remove_dir_all(&dir).ok();

    let ui = read("src/lib/components/PlaylistImport.svelte");
    let format = read("src/lib/format.ts");
    assert!(
        format.contains("readAsDataURL"),
        "共享 readBase64 必须用 readAsDataURL 读字节，不是 readAsText"
    );
    assert!(
        ui.contains("readBase64("),
        "拖拽导入必须经 format.readBase64 读字节"
    );
    assert!(
        ui.contains("ondrop") && ui.contains("ondragover"),
        "须有拖放区事件"
    );
    assert!(
        ui.contains("base64") && ui.contains("fileName"),
        "拖拽导入必须走 base64+fileName 入参"
    );
}

/* ------------------------------------------------------------------ *
 * S5 播放列表工作台（设计定稿 2026-12-16）
 * ------------------------------------------------------------------ */

/// 计算 / 会话态 / 视图三层必须分开：模型可 node 单测，会话态只活一次进程，视图只画。
/// 合成一个 svelte 文件的老做法会让「筛选排序」只能靠手点验证，所以这里钉住拆分与依赖方向。
#[test]
fn playlist_workbench_splits_model_session_and_view() {
    assert!(
        exists("src/lib/stores/playlistModel.ts"),
        "缺少纯模型 playlistModel.ts"
    );
    assert!(
        exists("src/lib/stores/playlistSession.ts"),
        "缺少会话态 playlistSession.ts"
    );

    let model = read("src/lib/stores/playlistModel.ts");
    // 纯函数：不碰 svelte、不碰 DOM、不碰宿主桥——否则 node 里跑不起来。
    for forbidden in [
        "from 'svelte",
        "localStorage",
        "sessionStorage",
        "document.",
        "window.",
        "bridge",
    ] {
        assert!(
            !model.contains(forbidden),
            "playlistModel.ts 必须保持纯计算，不能出现 `{forbidden}`"
        );
    }
    for f in [
        "export function splitTerms",
        "export function filterItems",
        "export function groupHits",
        "export function sortItems",
        "export function buildPlaylistView",
        "export function visibleWindow",
        "export function highlightParts",
    ] {
        assert!(model.contains(f), "playlistModel.ts 缺少 `{f}`");
    }

    let session = read("src/lib/stores/playlistSession.ts");
    assert!(
        session.contains("writable") && session.contains("export const lastPlayed"),
        "「上次」必须是会话级 store（首版不做「在播」、不落盘）"
    );
    assert!(
        session.contains("export const playlistSession")
            && session.contains("export function clearPlaylistSession"),
        "当前列表快照必须落在会话级 store：内置播放页会卸载 shell，组件内 $state 留不住列表"
    );
    for forbidden in ["localStorage", "sessionStorage", "settingsStore", "bridge"] {
        assert!(
            !session.contains(forbidden),
            "playlistSession.ts 不许落盘或走宿主（退出即失是定稿语义），出现了 `{forbidden}`"
        );
    }

    let ui = read("src/lib/components/PlaylistImport.svelte");
    assert!(
        ui.contains("from '../stores/playlistModel'")
            && ui.contains("buildPlaylistView(")
            && ui.contains("visibleWindow("),
        "视图必须经 playlistModel 计算筛选/排序/可见窗口，不许在模板里另写一套"
    );
    assert!(
        ui.contains("from '../stores/playlistSession'")
            && ui.contains("setLastPlayed(")
            && ui.contains("clearLastPlayed("),
        "「上次」只能经 playlistSession 读写，且清空/换源/导入新列表要同步清掉"
    );
    assert!(
        ui.contains("get(playlistSession)")
            && ui.contains("rememberPlaylist(")
            && ui.contains("clearPlaylistSession()"),
        "列表必须在挂载时从会话快照恢复并持续回写，否则 mpv 退出回来播放列表会消失"
    );

    // 定稿保留的门禁字面量（拖拽走 base64 通路、起播被拒走全局提示）。
    // 读字节的 `readAsDataURL` 在批次 3 去重后落在共享 `src/lib/format.ts`（`readBase64`），
    // 组件侧只留调用点，所以组件与共享实现分别断言。
    for s in [
        "base64",
        "fileName",
        "ondrop",
        "ondragover",
        "denyPlayback(reason)",
    ] {
        assert!(
            ui.contains(s),
            "PlaylistImport.svelte 丢失定稿门禁字符串 `{s}`"
        );
    }
    assert!(
        ui.contains("readBase64("),
        "PlaylistImport.svelte 必须经 format.readBase64 读字节"
    );
    assert!(
        read("src/lib/format.ts").contains("readAsDataURL"),
        "format.ts 的 readBase64 必须用 readAsDataURL 读字节"
    );

    // node 侧单测脚本与入口，缺了这条「纯模型可测」就只是句注释。
    assert!(
        exists("scripts/playlist-probe.mjs"),
        "缺少 playlist 单测脚本 scripts/playlist-probe.mjs"
    );
    let pkg = read("package.json");
    assert!(
        pkg.contains("\"probe:playlist\""),
        "package.json 未登记 probe:playlist 脚本"
    );
}

/// 「最近导入」从旧散键 `fluxhub.playlist.recent` 迁进 `settings.v1` 的 `playlist.recents`：
/// 迁移逻辑只在 store 一处，视图只读 store；旧键不许再被视图写。
#[test]
fn playlist_recents_migrate_into_settings_v1_from_the_loose_key() {
    let store = read("src/lib/stores/settingsStore.ts");
    assert!(
        store.contains("playlist: { recents: [] }"),
        "AppSettings 默认值里缺 playlist.recents——老用户读到的就是 undefined"
    );
    assert!(
        store.contains("fluxhub.playlist.recent"),
        "settingsStore 必须认识旧散键，否则升级后最近导入列表凭空消失"
    );
    assert!(
        store.contains("LEGACY_PLAYLIST_RECENTS") && store.contains("cleanRecents("),
        "迁移必须经单一常量与清洗函数（去重/trim/上限 5），不能散落各处"
    );

    let ui = read("src/lib/components/PlaylistImport.svelte");
    assert!(
        ui.contains("$settings.playlist.recents"),
        "视图必须从 settings.v1 读最近列表"
    );
    assert!(
        ui.contains("playlist: { recents:"),
        "写入最近列表必须走 setSettings 的 playlist 分支，才能随设置同步"
    );
    assert!(
        !ui.contains("fluxhub.playlist.recent"),
        "视图不许再直接读写旧散键——迁移只在 settingsStore 一处"
    );
}

/// 解析器停用要「宿主拦截 + 前端内联错误条 + 去启用」三段齐：
/// 宿主只改启用位之前 `m3u_import` 照样能导（与播放驱动的准入不对称），
/// 前端只给「解析器已停用」原文而没有回设置页的按钮，用户就卡死在错误条上。
#[test]
fn m3u_import_admission_is_enforced_and_has_an_inline_way_back() {
    let api = read("src-tauri/src/shell/host_api.rs");
    assert!(
        api.contains("pub fn m3u_admission"),
        "宿主必须提供 m3u 解析准入判据，与 playback_admission 同源"
    );
    assert!(
        api.contains("core_m3u::PLUGIN_ID"),
        "解析器 id 只能取 core_m3u::PLUGIN_ID（与 manifest 同文件），不许在命令层写死字面量"
    );
    assert!(
        api.contains("if let Err(reason) = m3u_admission()"),
        "m3u_import 入口必须真的调准入检查"
    );
    // 顺序：准入检查必须在解析之前，否则停用后仍能导进去。
    let fn_at = api
        .find("pub fn m3u_import(")
        .expect("host_api 应有 m3u_import");
    let body = &api[fn_at..];
    let admit_at = body
        .find("m3u_admission()")
        .expect("m3u_import 函数体里没有准入调用");
    let parse_at = body
        .find("playlist::from_bytes")
        .or_else(|| body.find("playlist::import_path"))
        .expect("m3u_import 应有解析调用");
    assert!(admit_at < parse_at, "准入检查必须早于解析，否则停用拦不住");

    // 宿主原文要指得出去哪恢复。
    assert!(
        api.contains("M3U 解析器已停用") && api.contains("重新启用"),
        "拒绝原因必须写清恢复路径（设置 → 插件）"
    );

    // 市场卡片要提前说清停用后果。
    let market = read("src/lib/components/MarketView.svelte");
    assert!(
        market.contains("停用后无法导入新列表，已导入的仍可播"),
        "core.m3u 卡片缺少停用后果文案"
    );

    // 前端：错误条要识别宿主原文、给「去启用」与「重试」。
    let ui = read("src/lib/components/PlaylistImport.svelte");
    assert!(
        ui.contains("解析器已停用") && ui.contains("onGoPlugins") && ui.contains("retryImport"),
        "导入区必须对解析器停用给出内联错误条 + 去启用 / 重试"
    );
    assert!(
        ui.contains("onGoPlugins?:"),
        "PlaylistImport 必须声明 onGoPlugins 回调，由 App 注入跳转"
    );

    let app = read("src/App.svelte");
    assert!(
        app.contains("async function goSettingsPlugins") && app.contains("'grp-plugin'"),
        "App 必须提供跳到 设置 → 插件 并滚到插件组的入口"
    );
    assert!(
        app.contains("<PlaylistImport onGoPlugins=")
            && app.contains("<PlaybackDeniedNotice onGoSettings="),
        "App 必须把同一个跳转入口同时交给播放列表与全局被拒提示条"
    );
}

/// 设置页「硬解」必须真的接到 mpv 启动参数上：设置里关掉硬解却仍传 `auto-safe`，
/// 用户看到的是「开关点了没变化」。壳侧唯一读端是 `hwdec_arg_of`，这里钉住映射。
#[test]
fn playback_hwdec_setting_maps_to_mpv_arg() {
    assert_eq!(
        host_api::hwdec_arg_of(Some(&json!({ "playback": { "hwdec": "software" } }))),
        "no",
        "设置页选「软件解码」必须翻成 mpv 的 --hwdec=no"
    );
    assert_eq!(
        host_api::hwdec_arg_of(Some(&json!({ "playback": { "hwdec": "auto" } }))),
        "auto-safe"
    );
    // 从未写过设置 / DB 不可用（None）→ 回落 mpv 安全默认值，不阻塞起播。
    assert_eq!(host_api::hwdec_arg_of(None), "auto-safe");
    // 未知值不猜：交回 mpv 的安全策略。
    assert_eq!(
        host_api::hwdec_arg_of(Some(&json!({ "playback": { "hwdec": "vaapi" } }))),
        "auto-safe"
    );
    assert_eq!(host_api::hwdec_arg_of(Some(&json!({}))), "auto-safe");

    // 壳侧接线：内嵌与外置两个启动分支都必须真的调这个读端，且不得留硬编码——
    // 只钉映射不钉接线时，「接线退回 auto-safe」照样门禁全绿，正是缺陷原形态。
    let player = read("windows-shell/src/player.rs");
    assert!(
        player
            .matches("crate::host_api::playback_hwdec_arg()")
            .count()
            >= 2,
        "内嵌 start_mpv 与外置分支都必须用 playback_hwdec_arg() 取硬解设置"
    );
    assert!(
        !player.contains("--hwdec=auto-safe"),
        "壳侧不得保留硬编码 --hwdec=auto-safe，否则设置页「软件解码」点了不生效"
    );
}
