//! S0 Linux 原生 WebKit 壳。
//!
//! 本机没有 Qt6/Tauri2 开发包，因此用系统 WebKitGTK 运行库完成同一份 Svelte
//! bundle 的加载与 `HostBridge` 往返。C shim 只封装平台 ABI，Rust 侧保留宿主命令
//! 与事件语义；Windows Tauri2 适配器由前端 bridge 预留。
use serde_json::{json, Value};
use std::ffi::{c_char, c_int, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use super::host_api;

unsafe extern "C" {
    fn fh_load() -> c_int;
    fn fh_init() -> c_int;
    fn fh_window_new() -> *mut std::ffi::c_void;
    fn fh_window_title(window: *mut std::ffi::c_void, title: *const c_char);
    fn fh_window_size(window: *mut std::ffi::c_void, width: c_int, height: c_int);
    fn fh_manager_new() -> *mut std::ffi::c_void;
    fn fh_register_handler(manager: *mut std::ffi::c_void, name: *const c_char) -> c_int;
    fn fh_set_callback(
        callback: unsafe extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void),
    );
    fn fh_view_new(manager: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn fh_container_add(window: *mut std::ffi::c_void, view: *mut std::ffi::c_void);
    fn fh_show_all(window: *mut std::ffi::c_void);
    fn fh_widget_realize(window: *mut std::ffi::c_void);
    fn fh_set_view_background(view: *mut std::ffi::c_void);
    fn fh_set_window_background(window: *mut std::ffi::c_void);
    fn fh_show_staged(
        view: *mut std::ffi::c_void,
        window: *mut std::ffi::c_void,
        splash: *const std::ffi::c_char,
        app: *const std::ffi::c_char,
        callback: unsafe extern "C" fn(*mut std::ffi::c_void),
    );
    fn fh_run_javascript(view: *mut std::ffi::c_void, script: *const c_char);
    fn fh_result_string(result: *mut std::ffi::c_void) -> *mut c_char;
    fn fh_free(pointer: *mut std::ffi::c_void);
    fn fh_main();
    fn fh_widget_alloc(widget: *mut std::ffi::c_void, width: *mut c_int, height: *mut c_int);
    fn fh_scale_factor(widget: *mut std::ffi::c_void) -> c_int;
    fn fh_window_input_shape(
        widget: *mut std::ffi::c_void,
        rects: *const c_int,
        count: c_int,
    ) -> c_int;
}

static VIEW: Mutex<Option<usize>> = Mutex::new(None);
/// 主窗口（`GtkWindow*`）。内置播放器要拿它的 XID 做视频子窗口的父窗口，
/// 并在它关闭时先拆掉播放引擎（顺序反了会触发 X BadWindow）。
static MAIN_WINDOW: Mutex<Option<usize>> = Mutex::new(None);
/// 启动时算出的「上次异常退出」提示。等前端桥接好（`__FLUXHUB_EVENT__` 出现）
/// 再推给它，push 完即清空——只弹一次。
static CRASH_NOTICE: Mutex<Option<Value>> = Mutex::new(None);
/// 启动分段的共同起点：第一行 `[boot]` 建立，其余行都相对它计时。
static BOOT_T0: OnceLock<Instant> = OnceLock::new();

/// 启动分段标记。全部同源计时，日志里直接相减就是各段耗时；
/// 只在诊断时看，不影响任何路径（一次 eprintln，冷启动下 <0.1ms）。
fn boot_mark(label: &str) {
    let t0 = *BOOT_T0.get_or_init(Instant::now);
    crate::elog!(
        "[boot] {label} +{:.1}ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
}
static PLAYING: AtomicBool = AtomicBool::new(false);
static SHOWN: AtomicBool = AtomicBool::new(false);

/// WebView 内容就绪（或超时兜底）后由 C shim 回调。窗口此时**已经**由
/// `fh_show_all` 提前映射（见 `run` 内的说明），这里只做 dom-ready 打点、
/// 推崩溃提示，以及 show 的幂等兜底（早退路径没走到时仍有窗口）。
/// `swap` 保证 load-changed 与超时兜底只生效一次。
unsafe extern "C" fn on_view_ready(window: *mut std::ffi::c_void) {
    if SHOWN.swap(true, Ordering::SeqCst) {
        return;
    }
    if window.is_null() {
        return;
    }
    boot_mark("dom-ready");
    crate::elog!("[fluxhub] content ready");
    fh_show_all(window);
    push_crash_notice();
}

/// 把「上次异常退出」推给前端。前端 bridge 是异步初始化的（`__FLUXHUB_EVENT__`
/// 在 `initBridge()` 之后才挂上），所以脚本自带 100ms×40 的轮询等待——比在 Rust
/// 侧猜一个 sleep 更可靠，也不用给 C shim 加定时器能力。
fn push_crash_notice() {
    let Some(notice) = CRASH_NOTICE.lock().unwrap().take() else {
        return;
    };
    let Some(view) = *VIEW.lock().unwrap() else {
        return;
    };
    let payload = notice.to_string();
    let script = format!(
        "(function(){{var n={payload};var t=0;(function f(){{if(window.__FLUXHUB_EVENT__){{window.__FLUXHUB_EVENT__(n);}}else if(++t<40){{setTimeout(f,100);}}}})();}})();"
    );
    match CString::new(script) {
        Ok(script) => {
            unsafe { fh_run_javascript(view as *mut std::ffi::c_void, script.as_ptr()) };
            crate::elog!("[crash] 已推送上次崩溃提示");
        }
        Err(_) => crate::elog!("[crash] 提示文本含 NUL，已丢弃"),
    }
}

unsafe extern "C" fn on_message(_manager: *mut std::ffi::c_void, result: *mut std::ffi::c_void) {
    if result.is_null() {
        return;
    }
    let text = fh_result_string(result);
    if text.is_null() {
        return;
    }
    let raw = CStr::from_ptr(text).to_string_lossy().into_owned();
    fh_free(text.cast());
    let request: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return,
    };
    let id = request
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let name = request.get("name").and_then(Value::as_str).unwrap_or("");
    // 前端报告「DOM 已真正上屏」。只记日志：窗口显示由 C shim 的
    // load-changed FINISHED + 5s 兜底负责，不押在前端回调上（窗口未 map 时
    // rAF 可能被节流，若以此为准会出现点了没反应）。骨架覆盖到这一刻才移除。
    if name == "ui_first_frame" {
        boot_mark("first-paint");
        crate::elog!("[fluxhub] ui first frame painted");
        return;
    }
    let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
    // 前端性能探针：只落 stderr（供 scripts/perf-probe.sh 抓），不进命令分发，
    // 也不回包——它是单向遥测，不能因为宿主忙就阻塞采样侧。
    if name == "perf.report" {
        crate::elog!("[perf] {args}");
        return;
    }
    // 前端启动分段（module eval → mount → 双 rAF 首帧），与 Rust 的 [boot] 行拼成完整时间线。
    if name == "boot.report" {
        crate::elog!("[boot] js {args}");
        return;
    }
    // 当前主题：崩溃报告要能说明「崩在哪个主题下」。主题只活在前端 CSS 变量里，
    // 不经过命令表，所以用单向遥测捎上来（不回包）。
    if name == "theme.report" {
        if let Some(theme) = args.get("theme").and_then(Value::as_str) {
            crate::shell::crash_hook::note_theme(theme);
        }
        return;
    }
    // 崩溃上报：记下「崩溃前最后几条命令」。只记命令名与前 3 个参数名，
    // 参数值可能带路径/账号，一律不进报告。
    crate::shell::crash_hook::note_command(name, &args);
    let (ok, payload) = dispatch(name, &args);
    let response = json!({ "id": id, "ok": ok, "result": payload.0, "error": payload.1 });
    if let Some(view) = VIEW.lock().unwrap().as_ref() {
        let script = CString::new(format!(
            "window.__FLUXHUB_RESPOND__ && window.__FLUXHUB_RESPOND__({response});"
        ))
        .unwrap();
        fh_run_javascript((*view) as *mut std::ffi::c_void, script.as_ptr());
    }
}

/// 把一条事件推给页面（`window.__FLUXHUB_EVENT__`）。
///
/// 内置播放器的状态泵、关闭通知都走这里：事件是单向的，不需要等页面回包，
/// 所以不占用命令通道。页面还没挂好事件回调时静默丢弃（起播请求一定有回包，
/// 页面据此知道结果）。
pub(crate) fn push_event(topic: &str, payload: Value) {
    let Some(view) = *VIEW.lock().unwrap() else {
        return;
    };
    let event = json!({ "topic": topic, "payload": payload });
    let script = format!("window.__FLUXHUB_EVENT__ && window.__FLUXHUB_EVENT__({event});");
    if let Ok(script) = CString::new(script) {
        unsafe { fh_run_javascript(view as *mut std::ffi::c_void, script.as_ptr()) };
    }
}

/// GTK 输入形状应用点击穿透：成功才报 `applied:true`，缺符号/窗口未 realize
/// 时回落到共享兜底口径（`applied:false`、`input_capture:"webview"`）。
fn apply_hit_regions(args: &Value) -> (bool, (Value, Option<String>)) {
    let regions = match super::hit_regions::parse(args) {
        Ok(r) => r,
        Err(e) => return (false, (Value::Null, Some(e))),
    };
    let window = *MAIN_WINDOW.lock().unwrap();
    let view = *VIEW.lock().unwrap();
    let Some(window) = window else {
        return (
            true,
            (
                json!({ "ok": true, "accepted": regions.len(), "applied": false, "input_capture": "webview" }),
                None,
            ),
        );
    };
    let mut w: c_int = 0;
    let mut h: c_int = 0;
    let scale = unsafe { fh_scale_factor(window as *mut std::ffi::c_void) }.max(1) as f64;
    unsafe { fh_widget_alloc(window as *mut std::ffi::c_void, &mut w, &mut h) };
    // fh_widget_alloc 是 GTK 逻辑像素；共享几何求解统一按设备像素（与 Windows 一致）。
    let device_w = (w as f64 * scale).round() as i32;
    let device_h = (h as f64 * scale).round() as i32;
    if device_w <= 0 || device_h <= 0 {
        return (
            true,
            (
                json!({ "ok": true, "accepted": regions.len(), "applied": false, "input_capture": "webview" }),
                None,
            ),
        );
    }
    let capture = super::hit_regions::capture_rects(device_w, device_h, scale, &regions);
    let full_capture = capture.len() == 1
        && capture[0]
            == super::hit_regions::CaptureRect {
                x: 0,
                y: 0,
                w: device_w,
                h: device_h,
            };
    let count = if full_capture {
        -1 // 重置为默认输入形状，撤销之前的自定义裁剪
    } else {
        capture.len() as c_int
    };
    let flat: Vec<c_int> = capture
        .iter()
        .flat_map(|r| [r.x, r.y, r.w, r.h])
        .collect();
    let applied = unsafe {
        fh_window_input_shape(window as *mut std::ffi::c_void, flat.as_ptr(), count) != 0
    };
    if let Some(view) = view {
        // WebView 通常有自己的 GdkWindow；不一起改的话，洞里仍由它截走点击。
        let _ = unsafe {
            fh_window_input_shape(view as *mut std::ffi::c_void, flat.as_ptr(), count)
        };
    }
    if !applied {
        return (
            true,
            (
                json!({ "ok": true, "accepted": regions.len(), "applied": false, "input_capture": "webview" }),
                None,
            ),
        );
    }
    (
        true,
        (
            json!({
                "ok": true,
                "accepted": regions.len(),
                "applied": true,
                "input_capture": if full_capture { "webview" } else { "input-shape" },
            }),
            None,
        ),
    )
}

fn dispatch(name: &str, args: &Value) -> (bool, (Value, Option<String>)) {
    if name == "set_hit_regions" {
        return apply_hit_regions(args);
    }
    if name == "set_subtitle" {
        let track = match host_api::subtitle_track_args(args) {
            Ok(v) => v,
            Err(e) => return (false, (Value::Null, Some(e))),
        };
        return match super::player_window::command(&track) {
            Ok(_) => (
                true,
                (
                    json!({
                        "ok": true,
                        "index": args.get("index").and_then(Value::as_i64).unwrap_or(0),
                    }),
                    None,
                ),
            ),
            Err(e) => (false, (Value::Null, Some(e))),
        };
    }
    if name == "native_menu" {
        return (
            false,
            (
                Value::Null,
                Some("native_menu is not implemented by this shell".into()),
            ),
        );
    }
    // 语义统一走 host_api：三个壳共用同一份命令表，避免各写一套。
    if let Some(reply) = host_api::dispatch_shared(host_api::HostShell::LinuxWebKit, name, args) {
        // 启停贯穿播放链路：运行中把播放驱动停用，要连带停掉内置播放器。
        // 否则「停用了 core.mpv」界面灰了按钮，视频却照旧在放——正是要修的退化。
        // 判据与起播同一份（playback_admission），不另造口径。
        if reply.ok
            && name == "plugin_set_enabled"
            && super::player_window::is_open()
            && !host_api::playback_admission().admissible
        {
            let _ = super::player_window::command(&json!({ "action": "stop" }));
        }
        return (reply.ok, (reply.result, reply.error));
    }
    if name == host_api::PLAY_COMMAND {
        // 播放准入：起视频面前先问进程级启用集。停用了播放驱动就必须明确拒绝，
        // 不能「界面灰了一条按钮、引擎照旧起」——这条让启停真正贯穿播放链路。
        // 判据与逻辑会话（PlayerSession::playback_admissible）同源，都读那份注册表。
        let admission = host_api::playback_admission();
        if !admission.admissible {
            let reason = admission.reason.unwrap_or_else(|| "播放引擎已停用".into());
            crate::elog!("[player] 播放被拒：{reason}");
            return (false, (Value::Null, Some(reason)));
        }
        let driver = admission.driver.unwrap_or_default();
        let component = admission
            .component
            .unwrap_or_else(|| "core.player.view".into());

        // R3（点播 P2a）：请求头透传只在 Windows 壳实现（mpv `--http-header-fields` + 中继 `-headers`）。
        // 本壳无法透传时必须明确拒绝起播：不得静默丢 headers 用裸 UA 拉流，把 403 说成源坏。
        let has_headers = match args.get("headers") {
            None | Some(Value::Null) => false,
            Some(Value::Array(a)) => !a.is_empty(),
            Some(_) => true,
        };
        if has_headers {
            return (
                false,
                (
                    Value::Null,
                    Some("当前壳不支持播放请求头（headers），已拒绝起播".into()),
                ),
            );
        }

        let path = args
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        // 内置 / 外置由页面显式选择（开关在播放列表与播放页上），壳不替用户猜：
        // 同一台机器上两种形态都有用——内置便于「边看边选」，外置便于多屏/全屏独占。
        let embedded = args
            .get("embedded")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if embedded {
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("FluxHub 播放");
            // 续播起播位（vod 设计 §3.5 / D9）：整数毫秒，缺省 / ≤0 视为从头（Linux 壳同轮支持）。
            let start_ms = args
                .get("start_ms")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);
            let media = if path.is_empty() {
                sample_media()
            } else {
                PathBuf::from(&path)
            };
            let source = media.to_string_lossy().to_string();
            let Some(window) = *MAIN_WINDOW.lock().unwrap() else {
                return (
                    false,
                    (Value::Null, Some("宿主窗口尚未就绪，无法内置播放".into())),
                );
            };
            return match super::player_window::open(
                window as *mut std::ffi::c_void,
                title,
                &source,
                start_ms,
            ) {
                Ok(info) => {
                    // 视图归属来自准入时解析出的那份贡献：与「能不能播」同源、同一份启用集。
                    // 组件名由 manifest 声明（core.mpv 的 `{slot:view,key:player}`），
                    // 不在壳里硬编码；取不到回落内置实现并留日志，不因清单问题整块失败。
                    let component = if component.is_empty() {
                        crate::elog!(
                            "[player] view 插槽里没有 key=player 的贡献，回落 core.player.view"
                        );
                        "core.player.view".to_string()
                    } else {
                        component
                    };
                    push_event(
                        "player:opened",
                        json!({
                            "title": title,
                            "url": source,
                            "embedded": true,
                            "component": component,
                            "plugin": driver,
                        }),
                    );
                    (true, (info, None))
                }
                Err(error) => (false, (Value::Null, Some(error))),
            };
        }
        if PLAYING.swap(true, Ordering::SeqCst) {
            return (false, (Value::Null, Some("player already running".into())));
        }
        std::thread::spawn(move || {
            if let Err(e) = play_sample(&path) {
                crate::elog!("FluxHub player: {e}");
            }
            PLAYING.store(false, Ordering::SeqCst);
        });
        return (true, (json!({ "started": true, "mode": "external" }), None));
    }
    // 内置播放器的控制条命令：与 `play_open` 一样是壳层命令（要碰真窗口）。
    if name == "player_cmd" {
        return match super::player_window::command(args) {
            Ok(value) => (true, (value, None)),
            Err(error) => (false, (Value::Null, Some(error))),
        };
    }
    if name == "player_area" {
        return match super::player_window::set_area(args) {
            Ok(value) => (true, (value, None)),
            Err(error) => (false, (Value::Null, Some(error))),
        };
    }
    if name == "player_state" {
        // 诊断入口：页面刷新/重挂载后可以主动拉一次当前状态，不必等下一个 100ms 快照。
        return (true, (super::player_window::info(), None));
    }
    (
        false,
        (Value::Null, Some(format!("unknown command: {name}"))),
    )
}

fn play_sample(path: &str) -> Result<(), String> {
    use crate::shell::hole::PhysicalRect;
    use crate::shell::s2d::{is_playable_source, player_engine_config, S2dEngine};
    // 与 `fluxhub` 启动器共用同一处判据：webview 里点「播放示例」传进来的也可能是 URL。
    let media = if path.is_empty() {
        sample_media()
    } else {
        PathBuf::from(path)
    };
    if !is_playable_source(&media.to_string_lossy()) {
        return Err(format!("media not found: {}", media.display()));
    }
    let (sw, sh) = screen_size();
    let w = ((sw as f64 * 0.72) as i32).clamp(640, 1280);
    let h = ((w as f64 * 9.0 / 16.0) as i32).clamp(360, 720);
    let rect = PhysicalRect {
        x: (sw - w) / 2,
        y: (sh - h) / 2,
        w,
        h,
    };
    let mut cfg = player_engine_config();
    cfg.title = "FluxHub Player".into();
    let mut engine = S2dEngine::open(rect, cfg).map_err(|e| e.to_string())?;
    engine
        .loadfile_now(&media.to_string_lossy())
        .map_err(|e| e.to_string())?;
    while engine.window().alive() {
        let _ = engine.next_event(0.05);
    }
    let _ = engine.stop();
    Ok(())
}

fn sample_media() -> PathBuf {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("../build/media/s2e_av.mp4"));
            candidates.push(dir.join("../../build/media/s2e_av.mp4"));
        }
    }
    candidates.push(PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../build/media/s2e_av.mp4"
    )));
    candidates
        .into_iter()
        .find(|p| p.exists())
        .unwrap_or_default()
}

fn screen_size() -> (i32, i32) {
    use x11rb::connection::Connection;
    match x11rb::connect(None) {
        Ok((conn, n)) => {
            let s = &conn.setup().roots[n];
            (s.width_in_pixels as i32, s.height_in_pixels as i32)
        }
        Err(_) => (1280, 720),
    }
}

/// 启动原生 WebKit 窗口；关窗后 `gtk_main` 返回。
pub fn run() -> Result<(), String> {
    boot_mark("start");
    // 崩溃上报钩子要尽早装：装完才有 panic hook 与信号处理器，晚于 GTK 初始化
    // 就可能漏掉「启动阶段崩」这种最常见的情形。返回的是上次的崩溃提示，
    // 等窗口显示、前端桥接好之后再推（见 push_crash_notice）。
    if let Some(notice) = crate::shell::crash_hook::install() {
        *CRASH_NOTICE.lock().unwrap() = Some(notice);
    }
    // 默认**总是**关掉 WebKit 合成器（软件直绘），与有没有 GPU 无关。
    //
    // 为什么不再按 /dev/dri 判断（2026-12-10 第二次更正）：本机 hisi-dpu 上，
    // 开合成时 WebKit 会报告 first-paint 已发生（`ui first frame painted`），
    // 但**新帧永远不会提交上屏**——真机截图里窗口停在启动屏不动，冷启动时
    // 连启动屏都提交不上去，就是一片底色近黑的空窗（用户报的「黑屏」）。
    // 而关合成时同一份代码 0.7–0.8s 出窗、1.2s 出界面，稳定可重现。
    // 也就是说在这条驱动/WebKitGTK 组合上，「有 GPU」并不等于「合成器可用」，
    // 用它当开关只会让开发机（看不到 /dev/dri）与实际会话走两条不同的渲染路径，
    // 验收因此长期失真。
    //
    // 代价与边界：软件绘制放弃 GPU 合成分担，滚动/动画由 CPU 画；对 1120×760
    // 这种体量的界面实测无影响（首帧反而快 0.8s）。要回到合成路径做对比或将来
    // 换到合成器正常的机器，设 FLUXHUB_COMPOSITING=1 即可。
    // 必须在 gtk_init / WebView 创建之前设，WebKit 只在此刻读环境。
    if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none()
        && std::env::var_os("FLUXHUB_COMPOSITING").is_none()
    {
        std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
        boot_mark(if std::path::Path::new("/dev/dri").exists() {
            "software-paint"
        } else {
            "software-paint-no-dri"
        });
    }
    let html = include_str!("../../assets/index.html");
    // 第一段加载的启动屏：约 1KB、无脚本，一帧即可绘制。见 fh_show_staged 的说明。
    let splash = include_str!("../../assets/splash.html");
    // 性能探针开关：只有 FLUXHUB_PERF=1 才注入，日常启动与截图链路不受采样影响。
    let mut html = if std::env::var("FLUXHUB_PERF").is_ok() {
        html.replacen(
            "</head>",
            "<script>window.__FH_PERF_AUTO=true</script></head>",
            1,
        )
    } else {
        html.to_string()
    };
    unsafe {
        if fh_load() != 0 {
            return Err("WebKitGTK 运行库不可用".into());
        }
        boot_mark("webkit-lib");
        if fh_init() == 0 {
            return Err("GTK 初始化失败（需要可用的 DISPLAY/WAYLAND_DISPLAY）".into());
        }
        boot_mark("gtk-init");
        crate::elog!("[fluxhub] gtk ready");
        // L1 持久库在这里开，而不是等第一条命令惰性打开：前端第一帧就可能发
        // `settings_get`，那时才建目录 + 跑迁移会把建目录的 IO 记账到首帧预算里。
        // 失败不阻断启动（`storage_init` 已回退内存库），只是这次运行不落盘。
        if let Err(problem) = host_api::storage_init() {
            crate::elog!("[storage] 本次运行不落盘：{problem}");
        }
        boot_mark("storage");
        // 首帧引导：把库里的设置注进 <head>，让第一帧就用对的主题。
        // 少了这一步，「清缓存/换壳」之后会先画默认主题、等对账回来再翻一次
        // （真机实测 0.6s 的「先黑一下再变白」）。前端只在 localStorage 为空时才用它。
        if let Some(script) = host_api::boot_settings_script() {
            html = html.replacen("</head>", &format!("{script}</head>"), 1);
        }
        let window = fh_window_new();
        if window.is_null() {
            return Err("创建 GTK 窗口失败".into());
        }
        *MAIN_WINDOW.lock().unwrap() = Some(window as usize);
        let title = CString::new("FluxHub").unwrap();
        fh_window_title(window, title.as_ptr());
        // 窗口尺寸按规格断点算（§7.2：桌面/电视 ≥1280 才走「顶栏 56 + 左 Rail 150 + 主区 +
        // 底栏 76」这一套骨架）。早先写死 1120×760，正好落在规格的「1024–1279 平板横屏」带里，
        // 却渲染的是桌面单骨架——时间轴右栏被切、左右留白失衡都由此而来。
        // 屏不够大时（小笔电/远程会话）留边距后回落，仍保证 ≥960×600 可用。
        let (sw, sh) = screen_size();
        let w = if sw >= 1280 + 40 {
            1280
        } else {
            (sw - 40).max(960)
        };
        let h = if sh >= 800 + 80 {
            800
        } else {
            (sh - 80).max(600)
        };
        fh_window_size(window, w, h);
        let manager = fh_manager_new();
        let handler = CString::new("fluxhub").unwrap();
        fh_register_handler(manager, handler.as_ptr());
        fh_set_callback(on_message);
        boot_mark("window");
        crate::elog!("[fluxhub] window ready");
        let view = fh_view_new(manager);
        if view.is_null() {
            return Err("创建 WebKitWebView 失败".into());
        }
        *VIEW.lock().unwrap() = Some(view as usize);
        // 原生底色先刷深：HTML 还没绘制的那段时间会露出 GtkWindow + WebView
        // 两层默认纯白，这正是「空白窗」。两层都设成与加载屏一致的 #0F141C，
        // 覆盖窗口 show 到 WebView 首帧之间的整段空窗期（真机截图逐帧核实）。
        fh_set_window_background(window);
        fh_set_view_background(view);
        fh_container_add(window, view);
        // 先 realize：建立 GdkWindow 让 WebView 能异步加载，但不 map/显示窗口。
        // 不 realize 时 WebView 不会发起加载，load-changed 永远不来，只能等超时兜底。
        fh_widget_realize(window);
        let content = CString::new(html).unwrap();
        let splash_c = CString::new(splash).unwrap();
        boot_mark("view");
        crate::elog!("[fluxhub] view ready");
        // 两段加载（顺序即用户看到的东西）：
        //   1) 先 load 1KB 启动屏并立刻 map 窗口 —— 双击后一帧内出现品牌启动屏；
        //   2) 启动屏落一帧后再换真页面，真页面 FINISHED 时回调 on_view_ready。
        // 旧实现要等真页面 FINISHED 才 show，实测真机 3.16–5.00s（换新二进制后
        // 首跑 5.19s + map 到可见再 1.1s），这段「桌面上什么都没有」就是用户口中的
        // 「桌面不能打开」；而先 show 空 WebView 又会露半透明窗（空缓冲被合成器
        // 当透明窗画），所以必须让启动屏先画出来。
        fh_show_staged(
            view,
            window,
            splash_c.as_ptr(),
            content.as_ptr(),
            on_view_ready,
        );
        boot_mark("splash");
        // 幂等兜底：C 侧已 show 过，这里保证「主路径一定 map 过窗口」这条不变量显式可见。
        fh_show_all(window);
        boot_mark("window-shown");
        crate::elog!("[fluxhub] entering event loop");
        fh_main();
        crate::elog!("[fluxhub] event loop exited");
        // 主窗口已经销毁：先拆播放引擎（它会 Unmap 自己的 vo 子窗口），
        // 再清窗口指针。顺序反了会让 mpv 在已消失的父窗口上收尾 → X BadWindow。
        super::player_window::shutdown();
        *MAIN_WINDOW.lock().unwrap() = None;
        // 走到这里说明用户正常关窗：打标记，下次启动不会把这次当成异常退出。
        crate::shell::crash_hook::mark_clean_exit();
        *VIEW.lock().unwrap() = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_info_reports_native_shell() {
        let (ok, (value, error)) = dispatch("host_info", &json!({}));
        assert!(ok);
        assert!(error.is_none());
        assert_eq!(value["platform"], "linux-webkit");
        assert_eq!(value["svelte"], "5");
    }

    #[test]
    fn plugin_scan_returns_real_common_registry() {
        let (ok, (value, error)) = dispatch("plugin_scan_all", &json!({}));
        assert!(ok, "{error:?}");
        let items = value.as_array().unwrap();
        assert!(items.iter().any(|p| p["id"] == "com.fluxhub.core.mpv"));

        // 与装载清单逐一对齐，而不是钉死数量：新增插件不该让这条门禁变红，
        // 但「scan 少给/多给/丢插件」必须被抓到。
        let mut scanned: Vec<String> = items
            .iter()
            .map(|p| p["id"].as_str().unwrap_or_default().to_string())
            .collect();
        scanned.sort();
        let mut loaded: Vec<String> = crate::plugins::load_host_plugins()
            .expect("加载宿主运行集")
            .manifests()
            .iter()
            .map(|m| m.id.clone())
            .collect();
        loaded.sort();
        assert_eq!(scanned, loaded, "scan 回包必须与内置插件装载清单一致");
    }

    #[test]
    fn unknown_command_names_itself() {
        // 与 host_api::dispatch_or_unsupported 同一口径：未知命令要把名字带回去。
        let (ok, (_, error)) = dispatch("does_not_exist", &json!({}));
        assert!(!ok);
        assert_eq!(error.as_deref(), Some("unknown command: does_not_exist"));
    }

    #[test]
    fn svelte_bundle_is_embedded_and_has_native_bridge() {
        let bundle = include_str!("../../assets/index.html");
        assert!(bundle.contains("FluxHub"));
        assert!(bundle.contains("messageHandlers"));
        assert!(bundle.contains("linux-webkit"));
        assert!(bundle.len() > 20_000);
    }

    #[test]
    fn system_webkit_library_is_loadable() {
        unsafe {
            assert_eq!(fh_load(), 0, "WebKitGTK runtime unavailable");
        }
    }
}
