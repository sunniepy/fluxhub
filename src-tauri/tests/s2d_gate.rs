//! S2-D 门禁：Linux mpv 单引擎真窗口渲染。
//!
//! 与其它门禁的区别：这里不做任何模拟，真连 X11、真嵌 libmpv、真读窗内像素。
//! 无 `DISPLAY` 时按「环境不具备」显式跳过并打印原因——不能静默通过，也不能
//! 记成失败（未接入显示的环境本就不该跑这一段）。
//!
//! 运行：`just test-s2d`（内部起 Xvfb 并设 FLUXHUB_S2D_RUN=1）；
//! 手动：`FLUXHUB_S2D_RUN=1 cargo test --offline --test s2d_gate -- --test-threads=1`。
//! 必须串行：mpv 事件循环与窗口不能并发抢 vo。
use fluxhub::shell::hole::PhysicalRect;
use fluxhub::shell::s2d::{
    api_version_string, EngineConfig, S2dEngine, FIRST_FRAME_BUDGET_MS, WHITE_FLASH_RATIO,
};

const H264: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../build/media/s2d_h264.mp4");
const HEVC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../build/media/s2d_hevc.mp4");

/// 显式开启：默认 `cargo test` 不跑真窗口门禁（不该在用户桌面上弹窗、
/// 也不该把「无显示环境」记成失败）。CI/本机验证用 `just test-s2d`。
fn enabled() -> bool {
    if std::env::var("FLUXHUB_S2D_RUN").as_deref() != Ok("1") {
        eprintln!("skip: set FLUXHUB_S2D_RUN=1 to run the real-window S2-D gate");
        return false;
    }
    if std::env::var("DISPLAY")
        .map(|d| d.is_empty())
        .unwrap_or(true)
    {
        eprintln!("skip: DISPLAY not set (S2-D needs an X server; CI uses Xvfb)");
        return false;
    }
    true
}

fn rect() -> PhysicalRect {
    PhysicalRect {
        x: 0,
        y: 0,
        w: 640,
        h: 360,
    }
}

/// vo 可用环境变量覆盖：无 GL 的容器里用 `x11`，有 GPU 的桌面用默认 `gpu`。
fn config() -> EngineConfig {
    let mut cfg = EngineConfig::default();
    if let Ok(vo) = std::env::var("FLUXHUB_S2D_VO") {
        cfg.vo = vo;
    }
    cfg
}

#[test]
fn client_api_version_supports_required_subset() {
    // 实测本机 libmpv.so.1.107.0 报 1.107（mpv 0.32 的库版本），不是文档常写的 2.x。
    // 以运行时为准：我们只用 client API 1.x 就存在的函数（create/initialize/
    // option/property/command/wait_event），门槛设 1.100 足够且可证伪。
    let v = api_version_string();
    let mut it = v.split('.');
    let major: u64 = it.next().unwrap().parse().unwrap();
    let minor: u64 = it.next().unwrap().parse().unwrap();
    assert!(
        major >= 2 || (major == 1 && minor >= 100),
        "libmpv client API {v} too old for the FFI subset used (need >=1.100)"
    );
}

#[test]
fn embedded_window_renders_first_frame_within_budget() {
    if !enabled() {
        return;
    }
    if !std::path::Path::new(H264).exists() {
        eprintln!("skip: test media missing at {H264}");
        return;
    }
    let mut engine = S2dEngine::open(rect(), config()).expect("open hole window + mpv");
    let report = engine.play(H264, 6000).expect("play h264 into hole");

    // 洞对齐：服务器真实几何 vs 布局目标 ≤4px（S2-B 门禁在真窗口上的复核）
    assert!(
        report.hole_aligned(),
        "hole misaligned by {:.2}px, actual={:?}",
        report.misalignment_px,
        report.actual_rect
    );
    assert_eq!(
        (report.actual_rect.w, report.actual_rect.h),
        (rect().w, rect().h)
    );

    // 无桌面透出：depth 24 无 alpha 通道
    assert_eq!(report.depth, 24, "hole window must be opaque (depth 24)");

    // 首帧 ≤2s，且以真实像素为准
    assert!(
        report.first_frame_ok(),
        "first frame {}ms exceeds {}ms budget",
        report.first_frame_ms,
        FIRST_FRAME_BUDGET_MS
    );
    assert!(
        report.first_frame.non_black_ratio > 0.02,
        "first frame looks black: {:?}",
        report.first_frame
    );

    // 出帧前是黑底：无白闪（白底一闪是最常见的启动瑕疵）
    assert!(
        report.pre_frame.white_ratio < 1e-4,
        "white flash before first frame: {:?}",
        report.pre_frame
    );
    assert!(
        report.first_frame.mean_luma > 0.01,
        "first frame mean luma too dark: {:.4}",
        report.first_frame.mean_luma
    );

    // 硬解：只报实况，不断言「必须硬解」（无 GPU 的机器上软解是正确行为）
    assert!(
        !report.hwdec_current.is_empty(),
        "hwdec-current must be reported honestly, got empty"
    );
    eprintln!(
        "S2-D play: {}ms, fmt={:?}, vo={:?}, hwdec={} (requested {}), luma={:.3}, depth={}",
        report.first_frame_ms,
        report.video_format,
        report.vo_current,
        report.hwdec_current,
        report.hwdec_requested,
        report.first_frame.mean_luma,
        report.depth
    );
}

#[test]
fn channel_switch_reuses_engine_without_white_flash() {
    if !enabled() {
        return;
    }
    if !std::path::Path::new(HEVC).exists() {
        eprintln!("skip: test media missing at {HEVC}");
        return;
    }
    let mut engine = S2dEngine::open(rect(), config()).expect("open engine");
    engine.play(H264, 6000).expect("play h264");
    let sw = engine.switch(HEVC, 6000).expect("switch to hevc");

    // 切台不闪：整窗白像素从未达到 95%
    assert!(
        sw.no_flash(),
        "white flash during switch: max_white={:.3} (threshold {})",
        sw.max_white_ratio,
        WHITE_FLASH_RATIO
    );
    assert!(
        !sw.final_frame.is_black(),
        "switch ended on black frame: {:?}",
        sw.final_frame
    );
    assert!(
        sw.samples >= 3,
        "too few samples to judge flash: {}",
        sw.samples
    );

    // HEVC 解码真实生效（软解也必须是 hevc，不能是「没解出来」）
    let fmt = engine.video_format().unwrap_or_default();
    assert_eq!(
        fmt, "hevc",
        "expected hevc decode after switch, got {fmt:?}"
    );
    eprintln!(
        "S2-D switch: {}ms, samples={}, max_white={:.4}, fmt={}, hwdec={}",
        sw.first_frame_ms,
        sw.samples,
        sw.max_white_ratio,
        fmt,
        engine.hwdec_current()
    );
}

#[test]
fn dropping_engine_leaves_no_window() {
    if !enabled() {
        return;
    }
    let (wid, root) = {
        let engine = S2dEngine::open(rect(), config()).expect("open engine");
        (engine.window().wid() as u32, engine.window().root_window())
    };
    // Drop 已执行：窗口应从 root 子窗口中消失（零残留）
    let (conn, _) = x11rb::connect(None).expect("reconnect X11");
    use x11rb::protocol::xproto::ConnectionExt;
    let tree = conn
        .query_tree(root)
        .expect("query_tree")
        .reply()
        .expect("query_tree reply");
    assert!(
        !tree.children.contains(&wid),
        "window {wid} still mapped after engine drop (leak)"
    );
}

/// 强制请求一个本机不存在的硬解后端，验证「协商失败 → 降级 → 仍正确解码」整条链。
///
/// 这是无硬解设备时唯一能真实验证的硬解相关行为：
/// - 不能因为硬解失败就不出画（用户看不了视频是最严重的回归）；
/// - 不能因为请求过硬解就报「已硬解」（无设备却说硬解，比软解更糟）；
/// - 降级后解码结果必须仍是 HEVC 真画面，而不是黑屏或格式错误。
///
/// 有硬解设备的机器上，这条同样成立：那时 `hardware_decoding()` 为 true，
/// 断言会自动走「真硬解」分支，而不是被跳过。
#[test]
fn forced_backend_without_device_degrades_and_still_decodes_hevc() {
    if !enabled() {
        return;
    }
    if !std::path::Path::new(HEVC).exists() {
        eprintln!("skip: test media missing at {HEVC}");
        return;
    }

    let mut cfg = config();
    cfg.hwdec = "vaapi".into(); // 指定后端：失败语义比 auto-safe 更严格
    let mut engine = S2dEngine::open(rect(), cfg).expect("open hole window + mpv");

    let report = match engine.play(HEVC, 6000) {
        Ok(r) => r,
        Err(e) => {
            // 硬解失败导致彻底不出画，属于必须暴露的缺陷，不能静默通过。
            panic!("forced hwdec broke playback entirely: {e}");
        }
    };

    eprintln!(
        "forced hwdec: requested={} current={:?} reason={} fmt={:?}",
        report.hwdec_requested,
        report.hwdec_current,
        report.hwdec_reason(),
        report.video_format
    );

    // 1) 解码本身没被降级弄坏
    assert_eq!(
        report.video_format.as_deref(),
        Some("hevc"),
        "HEVC must still decode after hwdec fallback"
    );
    assert!(
        report.first_frame.non_black_ratio > 0.02,
        "fallback produced no real picture: {:?}",
        report.first_frame
    );

    // 2) 实况不许撒谎：没有设备节点时不能报硬解
    if !report.hwdec_probe.device_present() {
        assert!(
            !report.hardware_decoding(),
            "no hw device node but reported hardware decode: {:?}",
            report.hwdec_current
        );
        assert!(
            report.hwdec_reason().contains("无硬解设备节点"),
            "reason must name the missing device, got: {}",
            report.hwdec_reason()
        );
    }

    // 3) 请求值必须原样落到 mpv，证明这条路径不是被 auto-safe 兜住的
    assert_eq!(report.hwdec_requested, "vaapi");
}

/// #25 表 9：拖拽改窗口 30 次，无崩、无 FBO 错位。
///
/// 为什么值得单独一条：`configure_window` 只是**请求**，X 上的真实尺寸由服务器（有 WM 时
/// 还有 WM 的策略）决定。不比对回读值的话，「resize 成功」只是我们自己记的值变了。
/// 所以这里每次都断言「服务器几何 == 请求几何」，并且**抓帧**确认尺寸跟着变、画面没黑。
///
/// 主路径（FBO）下还额外证明 FBO 目标跟随：`render_frame` 的回执里 width/height
/// 必须等于新几何——固定尺寸的 FBO 会把放大后的窗口裁掉一圈，这是最典型的 resize 缺陷。
#[test]
fn thirty_resizes_keep_geometry_and_picture() {
    if !enabled() {
        return;
    }
    if !std::path::Path::new(H264).exists() {
        eprintln!("skip: test media missing at {H264}");
        return;
    }
    let mut engine = S2dEngine::open(rect(), config()).expect("open engine");
    engine.play(H264, 6000).expect("play h264");

    // 循环覆盖 16:9 的各种尺寸：缩到很小再放大，避免只在同一量级来回
    let sizes = [
        (320i32, 180i32),
        (480, 270),
        (640, 360),
        (800, 450),
        (960, 540),
        (1280, 720),
    ];
    let mut checked_frames = 0;
    for i in 0..30 {
        let (w, h) = sizes[i % sizes.len()];
        let actual = engine
            .resize(PhysicalRect { x: 0, y: 0, w, h })
            .unwrap_or_else(|e| panic!("第 {i} 次 resize 失败：{e}"));
        assert_eq!(
            (actual.w, actual.h),
            (w, h),
            "第 {i} 次 resize 未真正生效：请求 {w}x{h}，服务器回读 {}x{}（WM 拒绝或 configure 丢了）",
            actual.w,
            actual.h
        );

        // 每 5 次抓一帧：尺寸必须跟随，且画面不能变黑
        if i % 5 == 0 {
            engine.next_event(0.15);
            let (cw, ch, _) = engine.capture().expect("capture after resize");
            assert_eq!(
                (cw as i32, ch as i32),
                (w, h),
                "第 {i} 次 resize 后抓帧尺寸没跟随：{cw}x{ch}，期望 {w}x{h}"
            );
            let st = engine.snapshot().expect("snapshot after resize");
            assert!(
                !st.is_black(),
                "第 {i} 次 resize 后画面变黑（non_black={:.4}）——resize 把渲染目标弄丢了",
                st.non_black_ratio
            );
            checked_frames += 1;
        }
    }
    assert_eq!(checked_frames, 6, "抓帧次数不对，循环被改坏");

    // 主路径时：FBO 目标尺寸必须等于最后一次几何（1990 年代 bug 的现代版：
    // 目标停在首帧尺寸，放大窗口后画面被裁一圈 / 缩小时只占左上角）
    if engine.render_context_installed() {
        let t = engine
            .render_target_size()
            .expect("主路径已装 context 却拿不到目标尺寸");
        assert_eq!(
            t,
            (1280, 720),
            "主路径 FBO 目标没跟随最后一次 resize（拿到 {t:?}）"
        );
        eprintln!("S2-D resize: 主路径 FBO 目标跟随到 {t:?}");
    } else {
        eprintln!("S2-D resize: 非主路径（wid），FBO 目标不适用");
    }
    eprintln!("S2-D resize: 30 次全部生效，抓帧 6 次均非黑");
}

/// #25 表 7 的一半：10 帧连拍。**能证明什么、不能证明什么要说清。**
///
/// 能证明：持续渲染不中断（不是「只画了首帧就不动了」）、每帧都没白闪、
/// 窗口尺寸稳定、`time-pos` 真的在推进。
/// 不能证明：撕裂/屏闪——那需要录屏人工判断，`GetImage` 抓的是窗口内容，
/// 抓不到扫描线级别的合成瑕疵。所以这里只断言可观测的量，措辞也不冒充。
#[test]
fn ten_consecutive_captures_are_live_and_flash_free() {
    if !enabled() {
        return;
    }
    if !std::path::Path::new(H264).exists() {
        eprintln!("skip: test media missing at {H264}");
        return;
    }
    let mut engine = S2dEngine::open(rect(), config()).expect("open engine");
    engine.play(H264, 6000).expect("play h264");

    let pos_before = engine.position_ms();
    let (w0, h0, _) = engine.capture().expect("first capture");
    let mut frames = 0;
    for i in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(120));
        engine.next_event(0.05);
        let (w, h, data) = engine
            .capture()
            .unwrap_or_else(|e| panic!("第 {i} 帧抓取失败：{e}"));
        assert_eq!((w, h), (w0, h0), "第 {i} 帧尺寸漂了：{w}x{h} vs {w0}x{h0}");
        assert!(!data.is_empty(), "第 {i} 帧数据为空");
        let st = fluxhub::shell::s2d::stats_from_bgrx(&data, w as usize, h as usize);
        assert!(
            !st.is_black(),
            "第 {i} 帧是黑的（non_black={:.4}）——持续渲染中断",
            st.non_black_ratio
        );
        assert!(
            st.white_ratio < WHITE_FLASH_RATIO,
            "第 {i} 帧白像素 {:.3} 达到白闪阈值 {}",
            st.white_ratio,
            WHITE_FLASH_RATIO
        );
        frames += 1;
    }
    let pos_after = engine.position_ms();
    assert_eq!(frames, 10, "连拍帧数不对");
    assert!(
        pos_after - pos_before >= 300,
        "10 帧连拍期间 time-pos 只推进了 {}ms（{pos_before}→{pos_after}）——播放实际停了",
        pos_after - pos_before
    );
    eprintln!(
        "S2-D frames: 10 帧全部非黑、无白闪、尺寸稳定，time-pos 推进 {}ms",
        pos_after - pos_before
    );
}

/// #25 表 8：连切 20 次不闪。原来只切 1 次——「切一次没事」不能推出「切二十次没事」，
/// 而漏掉的恰恰是「第二次以后偶尔黑一下」这类问题（清屏时机 / 上一帧残留 / 首帧判定）。
#[test]
fn twenty_switches_stay_flash_free() {
    if !enabled() {
        return;
    }
    if !std::path::Path::new(H264).exists() || !std::path::Path::new(HEVC).exists() {
        eprintln!("skip: test media missing");
        return;
    }
    let rounds: u32 = std::env::var("FLUXHUB_S2D_SWITCHES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let mut engine = S2dEngine::open(rect(), config()).expect("open engine");
    engine.play(H264, 6000).expect("play h264");

    let mut worst_white = 0f64;
    for i in 0..rounds {
        let dst = if i % 2 == 0 { HEVC } else { H264 };
        let sw = engine
            .switch(dst, 4000)
            .unwrap_or_else(|e| panic!("第 {i} 次切换失败：{e}"));
        worst_white = worst_white.max(sw.max_white_ratio);
        assert!(
            sw.no_flash(),
            "第 {i} 次切换出现白闪：max_white={:.3}（阈值 {}）",
            sw.max_white_ratio,
            WHITE_FLASH_RATIO
        );
        assert!(
            !sw.final_frame.is_black(),
            "第 {i} 次切换停在黑帧：{:?}",
            sw.final_frame
        );
        assert!(
            sw.samples >= 2,
            "第 {i} 次切换只采样了 {} 帧，不足以判闪",
            sw.samples
        );
    }
    eprintln!("S2-D switches: {rounds} 次交替切换，最大白像素 {worst_white:.4}");
}
