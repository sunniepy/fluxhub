//! 附着式引擎门禁：视频窗口 reparent 到宿主容器，生命周期与几何都归宿主。
//!
//! 分两层：
//! - **纯逻辑**（不需要显示器）：`NativeParent` 句柄往返、非 X11 句柄拒绝；
//! - **真窗口**（`FLUXHUB_S2D_RUN=1` + `DISPLAY`）：
//!   1. 视频窗口的父窗口确实是宿主容器，而不是 root 的兄弟窗口；
//!   2. 首帧仍以真实非黑像素判定（与旧 S2-D 同一口径）；
//!   3. 本地 (0,0) 换回屏幕坐标后与宿主对齐（错位 ≤4px）；
//!   4. Drop 只销毁视频子窗口，宿主容器仍存活（不越权销毁别人的窗口）。
//!
//! 运行：`just test-s2d`（内部起 Xvfb 并设 FLUXHUB_S2D_RUN=1）。
//! 必须串行：mpv 事件循环与窗口不能并发抢 vo。
use fluxhub::shell::hole::PhysicalRect;
use fluxhub::shell::s2d::{EngineConfig, NativeParent, S2dEngine};

const H264: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../build/media/s2d_h264.mp4");

/// 显式开启：默认 `cargo test` 不跑真窗口门禁。
fn enabled() -> bool {
    if std::env::var("FLUXHUB_S2D_RUN").as_deref() != Ok("1") {
        eprintln!("skip: set FLUXHUB_S2D_RUN=1 to run the real-window attached gate");
        return false;
    }
    if std::env::var("DISPLAY")
        .map(|d| d.is_empty())
        .unwrap_or(true)
    {
        eprintln!("skip: DISPLAY not set (attached gate needs an X server; CI uses Xvfb)");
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

fn config() -> EngineConfig {
    let mut cfg = EngineConfig::default();
    if let Ok(vo) = std::env::var("FLUXHUB_S2D_VO") {
        cfg.vo = vo;
    }
    cfg
}

// ---------------------------------------------------------------------------
// 纯逻辑层：不需要 X server
// ---------------------------------------------------------------------------

#[test]
fn native_parent_roundtrips_x11_xid() {
    // X11 的 XID 是 29 位有效，取一个真实范围的值验证往返不失真。
    let xid = 0x4a0_0001u32;
    let p = NativeParent::x11(xid);
    assert_eq!(p.raw(), xid as u64);
    assert_eq!(p.as_x11().expect("x11 xid must convert"), xid);
}

#[test]
fn native_parent_rejects_non_x11_handle() {
    // 高位有值的 64 位句柄（例如 Windows HWND）不是 X11 XID。
    // X11 后端必须明确拒绝，而不是截断后画到错误的窗口里。
    let p = NativeParent(0x1_0000_0000);
    assert!(
        p.as_x11().is_err(),
        "64-bit handle must not be silently truncated to an XID"
    );
}

// ---------------------------------------------------------------------------
// 真窗口层：需要 X server（Xvfb）
// ---------------------------------------------------------------------------

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt, CreateWindowAux, EventMask, Window, WindowClass};
use x11rb::rust_connection::RustConnection;
use x11rb::COPY_FROM_PARENT;

/// 造一个宿主容器窗口，模拟 GtkSocket 的视频 XID。
///
/// 关键：**先 map 再交出去**——子窗口要进入 VIEWABLE，所有祖先必须已 mapped，
/// 否则 `X11Window::open_attached` 会在 500ms 后如实报错。
fn make_host(conn: &RustConnection, root: Window, w: u16, h: u16) -> Window {
    let win = conn.generate_id().expect("generate host id");
    conn.create_window(
        COPY_FROM_PARENT as u8,
        win,
        root,
        0,
        0,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .background_pixel(0u32)
            .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::EXPOSURE),
    )
    .expect("create host window");
    conn.map_window(win).expect("map host window");
    conn.flush().expect("flush host window");
    win
}

#[test]
fn attached_window_is_child_of_host_and_renders_pixels() {
    if !enabled() {
        return;
    }
    if !std::path::Path::new(H264).exists() {
        eprintln!("skip: test media missing at {H264}");
        return;
    }

    let (conn, screen) = x11rb::connect(None).expect("connect X11");
    let root = conn.setup().roots[screen].root;
    let host = make_host(&conn, root, rect().w as u16, rect().h as u16);

    let mut engine = S2dEngine::open_attached(NativeParent::x11(host), rect(), config())
        .expect("open attached engine");

    // 1) 父子关系：视频窗口必须挂在 host 下，而不是 root 的兄弟窗口。
    assert!(engine.window().is_attached(), "window not in attached mode");
    assert_eq!(
        engine.window().parent_window(),
        host,
        "video window parent is not the host container"
    );
    let tree = conn
        .query_tree(host)
        .expect("query_tree host")
        .reply()
        .expect("query_tree reply");
    assert!(
        tree.children.contains(&(engine.window().wid() as u32)),
        "video window is not a child of host"
    );

    // 2) 真出画：首帧仍以真实非黑像素判定，附着不改渲染口径。
    let report = engine
        .play(H264, 6000)
        .expect("play h264 into attached surface");
    assert!(
        report.first_frame_ok(),
        "first frame {}ms exceeds {}ms budget",
        report.first_frame_ms,
        fluxhub::shell::s2d::FIRST_FRAME_BUDGET_MS
    );
    assert!(
        report.first_frame.non_black_ratio > 0.02,
        "attached surface looks black: {:?}",
        report.first_frame
    );
    assert_eq!(
        (report.actual_rect.w, report.actual_rect.h),
        (rect().w, rect().h),
        "attached video window size differs from requested"
    );

    // 3) 屏幕几何：本地 (0,0) 换回 root 坐标后应与宿主位置一致（错位 ≤4px）。
    let sg = engine.window().screen_geometry().expect("screen geometry");
    assert!(sg.x >= 0 && sg.y >= 0, "screen origin not resolved: {sg:?}");
    assert!(
        report.hole_aligned(),
        "attached surface misaligned by {:.2}px, screen={sg:?}",
        report.misalignment_px
    );

    eprintln!(
        "attached play: {}ms, host=0x{host:x}, win=0x{:x}, screen=({},{} {}x{}), depth={}, luma={:.3}",
        report.first_frame_ms,
        engine.window().wid(),
        sg.x,
        sg.y,
        sg.w,
        sg.h,
        report.depth,
        report.first_frame.mean_luma
    );

    // 生命周期顺序是硬契约：必须先让引擎销毁视频子窗口与 mpv vo，
    // 再销毁宿主容器。反过来（host 先走）会连带销毁 vo 子窗口，
    // engine Drop 时 mpv 去 unmap 一个已消失的窗口 → X BadWindow → Xlib 直接终止进程。
    drop(engine);
    let _ = conn.destroy_window(host);
    let _ = conn.flush();
}

#[test]
fn dropping_attached_engine_keeps_host_alive() {
    if !enabled() {
        return;
    }
    let (conn, screen) = x11rb::connect(None).expect("connect X11");
    let root = conn.setup().roots[screen].root;
    let host = make_host(&conn, root, rect().w as u16, rect().h as u16);

    let wid = {
        let engine = S2dEngine::open_attached(NativeParent::x11(host), rect(), config())
            .expect("open attached engine");
        engine.window().wid() as u32
    }; // Drop 已执行

    // 视频子窗口从 host 子窗口树中消失（零残留）。
    let tree = conn
        .query_tree(host)
        .expect("query_tree host")
        .reply()
        .expect("query_tree reply");
    assert!(
        !tree.children.contains(&wid),
        "video window {wid} leaked under host"
    );

    // 但 host 自己必须还在 root 下：引擎不许越权销毁宿主窗口。
    let root_tree = conn
        .query_tree(root)
        .expect("query_tree root")
        .reply()
        .expect("query_tree reply");
    assert!(
        root_tree.children.contains(&host),
        "engine drop destroyed the host container (must be owned by the shell)"
    );

    let _ = conn.destroy_window(host);
    let _ = conn.flush();
}
