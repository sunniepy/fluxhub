//! S8/MPV 重写门禁：render API → FBO 主路径（规格 D4 / §7.5 / 设计 PDF 20.3）。
//!
//! 验收句：
//! - 主路径是 render API + 独立 surface，两层不共 surface（R8），`vo=libmpv` 且不带 wid；
//! - 能力不齐时**显式降级 wid 并携带可读原因**，不谎报、不静默黑屏；
//! - render context 生命周期遵守实战文四条红线；
//! - 契约层不出现 X11/GL 具体类型（D0）；
//! - 本机（无 `/dev/dri`）运行时必然降级，既有 425 个测试行为不变。
use fluxhub::seam::render_surface::{
    select_backend, FboTarget, RenderBackend, RenderCapability, RenderDegradeReason, RenderError,
    RenderPolicy, RenderSurface, MIN_RENDER_API_VERSION,
};
use fluxhub::shell::s2d::render_api::{
    capability_of, gl_context_available_with, param_type, probe_host_facts, try_vo_libmpv,
    FrameParams, GlBindings, HostRenderFacts, Lifecycle, NoGl, OpenGlFbo, RenderApiSurface,
    EMBEDDED_MPV_OPTIONS, RENDER_API_TYPE_OPENGL_C,
};
use fluxhub::shell::s2d::EngineConfig;
use fluxhub::shell::s2d::Mpv;

fn full_cap() -> RenderCapability {
    RenderCapability {
        client_api_version: MIN_RENDER_API_VERSION,
        render_symbols_present: true,
        gl_context_available: true,
        vo_libmpv_accepted: true,
    }
}

// ---------------------------------------------------------------------------
// 1. 规格 D4 主路径
// ---------------------------------------------------------------------------

#[test]
fn primary_path_is_render_api_fbo_with_vo_libmpv_and_no_wid() {
    let p = select_backend(full_cap(), RenderPolicy::PreferRenderApi);
    assert!(p.uses_render_api(), "能力齐备必须走规格 D4 主路径");
    assert_eq!(p.degrade, None);
    assert_eq!(p.selected, RenderBackend::RenderApiFbo);
    assert!(p.selected.needs_host_gl());

    assert!(
        EMBEDDED_MPV_OPTIONS.contains(&("vo", "libmpv")),
        "嵌入模式必须 vo=libmpv"
    );
    assert!(
        EMBEDDED_MPV_OPTIONS.contains(&("force-window", "no")),
        "不能弹独立 mpv 窗"
    );
    assert!(
        !EMBEDDED_MPV_OPTIONS.iter().any(|(k, _)| *k == "wid"),
        "主路径不许把窗口句柄交给 vo"
    );
}

#[test]
fn two_surfaces_never_shared_on_either_backend() {
    // R8：QWebEngineView 与 libmpv GPU 上下文冲突 → 两层分层、不共 surface。
    assert!(!RenderBackend::RenderApiFbo.shares_ui_surface());
    assert!(!RenderBackend::WidEmbedded.shares_ui_surface());
}

#[test]
fn render_params_shape_is_valid_and_terminated() {
    let t = FboTarget {
        fbo: 1,
        w: 1920,
        h: 1080,
        internal_format: 0,
        flip_y: true,
    };
    let mut fp = FrameParams::new(&t);
    let ps = fp.as_params();
    assert_eq!(ps.first().unwrap().kind, param_type::API_TYPE);
    assert!(ps.iter().any(|p| p.kind == param_type::OPENGL_FBO));
    assert_eq!(
        ps.last().unwrap().kind,
        param_type::INVALID,
        "render.h 参数数组必须以 INVALID 终止"
    );
}

#[test]
fn api_type_param_is_a_nul_terminated_c_string() {
    // 真机黑屏常见原因：API_TYPE 传了裸 &str，缺 \0，mpv 按 C 字符串读过界。
    assert_eq!(
        *RENDER_API_TYPE_OPENGL_C.last().unwrap(),
        0,
        "API_TYPE 必须 NUL 结尾"
    );
    let mut fp = FrameParams::new(&FboTarget {
        fbo: 1,
        w: 64,
        h: 36,
        internal_format: 0,
        flip_y: false,
    });
    let ps = fp.as_params();
    let api = ps.iter().find(|p| p.kind == param_type::API_TYPE).unwrap();
    let read = unsafe { std::ffi::CStr::from_ptr(api.data as *const std::ffi::c_char) };
    assert_eq!(read.to_str().unwrap(), "opengl");
}

#[test]
fn opengl_fbo_param_uses_mpv_abi_layout_not_seam_target() {
    // 回归门禁：OPENGL_FBO 的 data 必须指向 4×i32 的 mpv_opengl_fbo，
    // 不能是 5 字段的 seam FboTarget（历史上这里传错过，靠字段巧合才没崩）。
    let t = FboTarget {
        fbo: 9,
        w: 1280,
        h: 720,
        internal_format: 0x8058,
        flip_y: true,
    };
    let mut fp = FrameParams::new(&t);
    let ps = fp.as_params();
    let fbo_param = ps
        .iter()
        .find(|p| p.kind == param_type::OPENGL_FBO)
        .unwrap();
    assert_eq!(
        std::mem::size_of::<OpenGlFbo>(),
        16,
        "mpv_opengl_fbo 是 4 个 int"
    );
    let words = unsafe { *(fbo_param.data as *const [i32; 4]) };
    assert_eq!(words, [9, 1280, 720, 0x8058], "GL_RGBA8 逐字回传");
    assert_eq!(fp.abi_words(), words);
}

#[test]
fn frame_params_are_self_contained_no_dangling_backing_store() {
    // 自持块的意义：指针指向 FrameParams 自己的字段，函数返回后仍然有效
    // （老写法 `fn render_params_for(&OpenGlFbo) -> Vec<RenderParam>` 把指针交给
    // 调用方却不带生命周期，属于安全 API 里的悬垂隐患）。
    let t = FboTarget {
        fbo: 3,
        w: 320,
        h: 180,
        internal_format: 0,
        flip_y: false,
    };
    let words = {
        let mut fp = FrameParams::new(&t);
        let ps = fp.as_params();
        let fbo_param = ps
            .iter()
            .find(|p| p.kind == param_type::OPENGL_FBO)
            .unwrap();
        unsafe { *(fbo_param.data as *const [i32; 4]) }
    };
    assert_eq!(
        words,
        [3, 320, 180, 0],
        "参数块自带存储，拷出的值不依赖任何临时量"
    );
}

// ---------------------------------------------------------------------------
// 2. 能力探测：不谎报
// ---------------------------------------------------------------------------

#[test]
fn degrade_chain_reports_first_real_cause_in_order() {
    // 判据顺序：策略 → 版本 → 符号 → vo=libmpv → GL。逐一把能力打掉，
    // 断言命中的是**第一个**真实原因，而不是糊成一句「不可用」。
    let forced = select_backend(full_cap(), RenderPolicy::ForceWid);
    assert_eq!(forced.degrade, Some(RenderDegradeReason::ExplicitWidPolicy));

    let mut c = full_cap();
    c.client_api_version = MIN_RENDER_API_VERSION - 1;
    assert_eq!(
        select_backend(c, RenderPolicy::PreferRenderApi).degrade,
        Some(RenderDegradeReason::ClientApiTooOld)
    );

    let mut c = full_cap();
    c.render_symbols_present = false;
    assert_eq!(
        select_backend(c, RenderPolicy::PreferRenderApi).degrade,
        Some(RenderDegradeReason::RenderSymbolsMissing)
    );

    let mut c = full_cap();
    c.vo_libmpv_accepted = false;
    assert_eq!(
        select_backend(c, RenderPolicy::PreferRenderApi).degrade,
        Some(RenderDegradeReason::VoLibmpvUnsupported)
    );

    let mut c = full_cap();
    c.gl_context_available = false;
    assert_eq!(
        select_backend(c, RenderPolicy::PreferRenderApi).degrade,
        Some(RenderDegradeReason::NoGlContext)
    );
}

#[test]
fn forced_wid_never_rewrites_capability_facts() {
    // 能力齐备但策略强制回退：事实必须原样保留，不许把「有 GL」改写成「不可用」。
    let cap = full_cap();
    let p = select_backend(cap.clone(), RenderPolicy::ForceWid);
    assert_eq!(p.capability, cap);
    assert!(p.capability.gl_context_available);
    assert!(p.capability.render_symbols_present);
    assert!(!p.uses_render_api());
}

#[test]
fn degrade_summary_is_readable_and_never_empty() {
    let mut c = full_cap();
    c.gl_context_available = false;
    let p = select_backend(c, RenderPolicy::PreferRenderApi);
    assert!(
        p.summary().contains("FBO 不可用"),
        "降级原因必须可读：{}",
        p.summary()
    );
}

// ---------------------------------------------------------------------------
// 3. 本机事实 → 必然降级（这是 425 测试零回归的根据）
// ---------------------------------------------------------------------------

#[test]
fn local_host_without_gl_degrades_to_wid_as_designed() {
    // 本机无 /dev/dri：GL 上下文不可用 → 无论 mpv 是否接受 vo=libmpv 都要降级。
    let facts = HostRenderFacts {
        client_api_version: MIN_RENDER_API_VERSION,
        render_symbols_present: true,
        gl_context_available: false,
        vo_libmpv_accepted: true,
    };
    let p = select_backend(capability_of(&facts), RenderPolicy::PreferRenderApi);
    assert_eq!(p.selected, RenderBackend::WidEmbedded);
    assert_eq!(p.degrade, Some(RenderDegradeReason::NoGlContext));
}

#[test]
fn gl_probe_only_reports_node_presence_not_availability() {
    assert!(!gl_context_available_with(vec![
        "/definitely/not/here".to_string()
    ]));
    // 传一个确实存在的路径，探测应返回 true（但语义仍只是「节点在」）。
    assert!(gl_context_available_with(vec!["/dev/null".to_string()]));
}

#[test]
fn probe_host_facts_never_claims_gl_on_this_machine() {
    // 本机无 /dev/dri：这是环境事实，不是代码缺陷。探测必须如实为 false。
    let f = probe_host_facts(MIN_RENDER_API_VERSION, true);
    assert!(!f.gl_context_available, "本机无 /dev/dri，不许谎报 GL 可用");
    let p = select_backend(capability_of(&f), RenderPolicy::PreferRenderApi);
    assert_eq!(p.selected, RenderBackend::WidEmbedded);
}

#[test]
fn try_vo_libmpv_is_a_real_probe_not_a_guess() {
    // 真 mpv 句柄试设；本机 0.32 可能接受也可能拒绝，两次调用结论必须一致（确定性）。
    let a = try_vo_libmpv();
    let b = try_vo_libmpv();
    assert_eq!(a, b, "能力探测必须确定性，不能一次 true 一次 false");
}

// ---------------------------------------------------------------------------
// 4. render context 生命周期四条红线
// ---------------------------------------------------------------------------

#[test]
fn red_line_1_draw_before_install_rejected() {
    let mut s = RenderApiSurface::new(NoGl);
    let t = FboTarget {
        fbo: 1,
        w: 640,
        h: 360,
        internal_format: 0,
        flip_y: true,
    };
    // NoGl 根本装不上，draw 必须先被 ContextNotInstalled 挡掉，而不是「画好了」。
    assert_eq!(s.render_frame(&t), Err(RenderError::ContextNotInstalled));
}

#[test]
fn no_gl_install_refuses_to_lie() {
    let mut s = RenderApiSurface::new(NoGl);
    assert!(matches!(
        s.install(),
        Err(RenderError::HostGlUnavailable(_))
    ));
    assert_eq!(s.state(), Lifecycle::NotInstalled);
}

#[test]
fn red_line_3_close_is_synchronous_and_reattachable() {
    // 用可注入的假 GL 覆盖主路径全链路（不碰真 GL）。
    let mut s = RenderApiSurface::new(FakeGl {
        available: true,
        ..Default::default()
    });
    assert_eq!(s.state(), Lifecycle::NotInstalled);
    s.install().unwrap();
    assert_eq!(s.state(), Lifecycle::Installed);
    let t = FboTarget {
        fbo: 7,
        w: 640,
        h: 360,
        internal_format: 0,
        flip_y: true,
    };
    let ticket = s.render_frame(&t).unwrap();
    assert!(ticket.pixels_read_back, "首帧必须真的有像素回读，不是自报");
    assert!(!s.callback_blocked(), "红线②：update_callback 不得阻塞绘制");
    s.close();
    assert_eq!(s.state(), Lifecycle::Closed);
    assert!(s.install().is_ok(), "同步拆完后必须允许下一次 attach");
}

#[test]
fn invalid_fbo_target_rejected_even_when_installed() {
    let mut s = RenderApiSurface::new(FakeGl {
        available: true,
        ..Default::default()
    });
    s.install().unwrap();
    let bad = FboTarget {
        fbo: 0,
        w: 0,
        h: 360,
        internal_format: 0,
        flip_y: true,
    };
    assert!(matches!(
        s.render_frame(&bad),
        Err(RenderError::InvalidTarget(_))
    ));
}

// ---------------------------------------------------------------------------
// 5. EngineConfig 契约：默认策略、本机降级、既有字段不受影响
// ---------------------------------------------------------------------------

#[test]
fn default_engine_config_prefers_render_api_but_keeps_legacy_fields() {
    let c = EngineConfig::default();
    assert_eq!(c.render_policy, RenderPolicy::PreferRenderApi);
    assert_eq!(c.vo, "gpu,x11", "既有 vo 默认不变");
    assert_eq!(c.hwdec, "auto-safe", "既有 hwdec 默认不变");
    assert!(!c.audio, "既有 audio 默认不变");
}

#[test]
fn force_wid_policy_is_honored_by_engine_config() {
    let mut c = EngineConfig::default();
    c.render_policy = RenderPolicy::ForceWid;
    assert_eq!(c.render_policy, RenderPolicy::ForceWid);
}

// ---------------------------------------------------------------------------
// 6. D0：契约层不含平台类型（源码扫描，沿用 s7/s6 门禁风格）
// ---------------------------------------------------------------------------

#[test]
fn seam_contract_has_no_platform_types() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/seam/render_surface.rs"
    ))
    .expect("读取 seam 契约源码");
    // 判据取**代码符号**而非裸词：注释里引用规格写明 "libmpv render API" 是允许的，
    // 但出现平台导入/类型/FFI 调用/常量定义就是 D0 违规。
    for banned in [
        "use x11rb",
        "X11Window",
        "mpv_create(",
        "mpv_render_context_create(",
        "gl::",
        "GdkWindow",
        "EGLDisplay",
        "pub const EMBEDDED_MPV_OPTIONS",
        "fn ensure_fbo",
        "fn read_back_sparse",
    ] {
        assert!(
            !src.contains(banned),
            "契约层不得出现平台类型/实现：{banned}（D0）"
        );
    }
}

#[test]
fn embedded_options_are_declared_in_platform_layer_not_in_seam() {
    // 具体 vo 值/选项常量属于 shell::s2d，seam 只定义形状。
    let seam = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/seam/render_surface.rs"
    ))
    .unwrap();
    assert!(
        !seam.contains("(\"vo\", \"libmpv\")"),
        "契约层不得定义具体 vo 选项常量"
    );
    assert!(
        !seam.contains("pub const EMBEDDED_MPV_OPTIONS"),
        "选项常量须由平台层提供"
    );
    assert!(EMBEDDED_MPV_OPTIONS
        .iter()
        .any(|(k, v)| *k == "vo" && *v == "libmpv"));
}

// ---------------------------------------------------------------------------
// 门禁内用的假 GL（能力齐备但不碰真 GL）
// ---------------------------------------------------------------------------
#[derive(Default)]
struct FakeGl {
    available: bool,
    #[allow(dead_code)]
    destroyed: bool,
}
impl GlBindings for FakeGl {
    fn context_available(&self) -> bool {
        self.available
    }
    fn ensure_fbo(&mut self, _w: i32, _h: i32) -> Result<i32, RenderError> {
        Ok(7)
    }
    fn read_back_sparse(&self) -> Result<fluxhub::seam::render_surface::FrameTicket, RenderError> {
        Ok(fluxhub::seam::render_surface::FrameTicket {
            width: 64,
            height: 36,
            pixels_read_back: true,
        })
    }
    fn destroy(&mut self) {
        self.destroyed = true;
    }
}

// ---------------------------------------------------------------------------
// 7. 真 render context 调用链：生产入口不谎报
// ---------------------------------------------------------------------------

#[test]
fn install_with_context_null_mpv_is_rejected_not_faked() {
    use fluxhub::shell::s2d::render_api::render_params_for_init;
    let mut s = RenderApiSurface::new(FakeGl {
        available: true,
        ..Default::default()
    });
    let mut params = render_params_for_init(std::ptr::null_mut());
    let r = s.install_with_context(std::ptr::null_mut(), &mut params);
    assert!(
        matches!(r, Err(RenderError::HostGlUnavailable(_))),
        "无 GL 句柄必须明确拒绝"
    );
    assert!(!s.has_render_context(), "不得假装装了 context");
    assert_eq!(s.state(), Lifecycle::NotInstalled);
}

#[test]
fn engine_attach_render_backend_is_gated_by_routing_decision() {
    // 源码级契约：engine 只在选路为 RenderApiFbo 时才允许注入 GL 后端；
    // wid 降级路径注入必须显式拒绝。本机无 /dev/dri → 恒为降级 → 拒绝。
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/shell/s2d/engine.rs"
    ))
    .unwrap();
    assert!(
        src.contains("pub fn attach_render_backend"),
        "engine 必须提供主路径注入入口"
    );
    assert!(
        src.contains("render_probe.uses_render_api()"),
        "注入前必须检查选路结论"
    );
    assert!(
        src.contains("选路已降级 wid，拒绝安装 render context"),
        "降级路径必须显式拒绝，不得静默建 context"
    );
    // 主路径首帧必须走 render API 回读，而非窗内像素（主路径 mpv 不自建窗口）。
    assert!(
        src.contains("render_frame(&target)"),
        "主路径必须真的调 render_frame"
    );
    assert!(
        src.contains("pixels_read_back"),
        "首帧判定必须用 FBO 回读事实"
    );
}

#[test]
fn render_context_drop_order_precedes_mpv() {
    // 字段声明顺序 = drop 顺序：render_surface 必须声明在 mpv 之前，
    // 保证 mpv_render_context_free 先于 mpv_terminate_destroy。
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/shell/s2d/engine.rs"
    ))
    .unwrap();
    let struct_body = src
        .split("pub struct S2dEngine {")
        .nth(1)
        .and_then(|s| s.split('}').next())
        .expect("找到 S2dEngine 结构体");
    let surface_at = struct_body
        .find("render_surface")
        .expect("render_surface 字段");
    let mpv_at = struct_body.find("mpv: Mpv").expect("mpv 字段");
    assert!(
        surface_at < mpv_at,
        "render_surface 必须先于 mpv 声明（drop 顺序）"
    );
}

#[test]
fn route_decision_is_always_logged() {
    // 真机排障的唯一证据：选路结论必须在创建 mpv 时落 stderr。
    // 没有这行日志，「主路径生效」与「静默降级 wid」在真机上无法区分。
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/shell/s2d/engine.rs"
    ))
    .unwrap();
    assert!(
        src.contains("[fluxhub] render route:"),
        "创建引擎时必须打印选路结论（summary + 四项能力事实）"
    );
    assert!(
        src.contains("probe.capability.client_api_version")
            && src.contains("probe.capability.render_symbols_present")
            && src.contains("probe.capability.gl_context_available")
            && src.contains("probe.capability.vo_libmpv_accepted"),
        "选路日志必须带全四项能力事实，否则无法审计降级原因"
    );
}

#[test]
fn egl_boolean_is_not_compared_against_egl_success() {
    // 实战踩过的致命 bug：`eglInitialize` 等返回 EGLBoolean（成功 = EGL_TRUE = 1），
    // 却拿它和 EGL_SUCCESS（0x3000）比较 → 每次成功都判成失败 → 恒降级 wid → 黑屏。
    // 这个门禁把「类型混用」钉死在源码层：只要 EGLBoolean 函数和 EGL_SUCCESS 出现在同一行就报错。
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/shell/s2d/gl_egl.rs");
    let src = std::fs::read_to_string(path).unwrap();

    const EGL_BOOLEAN_FNS: [&str; 8] = [
        "eglInitialize",
        "eglBindAPI",
        "eglChooseConfig",
        "eglMakeCurrent",
        "eglQuerySurface",
        "eglSwapBuffers",
        "eglSwapInterval",
        "eglReleaseThread",
    ];
    for (no, line) in src.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        if !code.contains("EGL_SUCCESS") {
            continue;
        }
        if let Some(f) = EGL_BOOLEAN_FNS.iter().find(|f| code.contains(**f)) {
            panic!(
                "gl_egl.rs:{} 把 `{}` 的 EGLBoolean 返回值与 EGL_SUCCESS 比较了；\
                 成功值应为 EGL_TRUE(1)：{}",
                no + 1,
                f,
                line.trim()
            );
        }
    }

    assert!(
        src.contains("const EGL_TRUE: u32 = 1;"),
        "EGL_TRUE 必须定义为 1（EGLBoolean 成功值）"
    );
    assert!(
        src.contains("eglGetError") && src.contains("EGL_SUCCESS"),
        "eglGetError 的返回值才用 EGL_SUCCESS 判定，这段诊断不能被删掉"
    );
}

#[test]
#[ignore = "需要真实 GPU + EGL；在 GPU 机器上 cargo test --test render_api_gate -- --ignored"]
fn main_path_selected_on_gpu_host() {
    // 只验「探测 → 选路」，不开窗口、不出画；画面验收仍由 verify-gpu.sh 负责。
    let facts = probe_host_facts(Mpv::api_version() as u32, try_vo_libmpv());
    assert!(
        facts.gl_context_available,
        "有 GPU 的机器上 EGL pbuffer 上下文应能创建；失败看 stderr 的 EGL error"
    );
    let probe = select_backend(capability_of(&facts), RenderPolicy::PreferRenderApi);
    assert!(
        probe.uses_render_api(),
        "能力齐备时必须选 render API 主路径"
    );
    assert_eq!(probe.degrade, None, "主路径不应携带降级原因");
}
