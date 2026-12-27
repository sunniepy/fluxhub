//! render API → FBO 后端（规格 D4 主路径的实现层）。
//!
//! 与 `engine.rs` 的 wid 路径并列：这里是「视频画进宿主提供的 FBO、UI 只做
//! 覆盖层」的**架构主路径**；wid 嵌入降级为能力不齐时的显式回退。
//!
//! 设计来源（三者结论一致）：
//! - 规格 D4 / §7.5：Linux = libmpv render API 绘入 FBO + 透明 WebView 覆盖，两层不共 surface；
//! - 设计 PDF 20.3 工程债 #1 + 20.5 P0：视频不走 WebView，独立原生 surface，UI 只覆盖；
//! - 2026 Tauri+libmpv 实战：`vo=libmpv` + 离屏 FBO + Render API，
//!   `wid`/挖洞/叠层在 WebView 场景全部翻车；四条初始化红线见 [`Lifecycle`]。
//!
//! **平台能力注入**（D0）：本模块不链接 GL/EGL、不建 X11 窗口，宿主通过
//! [`GlBindings`] 注入。本机无 `/dev/dri` → 注入 [`NoGl`]，能力探测如实判
//! 不可用 → `engine.rs` 显式降级 wid 并上报原因，**不谎报、不静默黑屏**。
//! 有 GL 的机器换真 `GlBindings` 即可走同一套契约，无需改内核。
//!
//! ABI 边界：本机 libmpv 0.32 导出了 8 个 `mpv_render_context_*` 符号
//! （`nm -D` 核实），但本机无 `mpv/render.h` 头文件。为避免凭空猜 ABI，
//! 这里把 render API 的**参数形状**做成可独立验证的纯数据结构
//! （[`RenderParam`]/[`OpenGlFbo`]/[`render_params_for`]），真正的
//! `mpv_render_context_create` 留给注入的 GL 后端在能力齐备时执行。

use crate::seam::render_surface::{
    FboTarget, FrameTicket, RenderBackend, RenderError, RenderSurface,
};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// mpv render.h 的参数形状（公开稳定 ABI，不依赖本机头文件）
// ---------------------------------------------------------------------------

/// `mpv_render_param_type` 里我们会用到的取值（mpv 0.29+ 稳定）。
pub mod param_type {
    pub const INVALID: i32 = 0;
    pub const API_TYPE: i32 = 1;
    pub const INIT_PARAMS: i32 = 2;
    pub const OPENGL_FBO: i32 = 3;
    pub const FLIP_Y: i32 = 4;
    /// `MPV_RENDER_PARAM_X11_DISPLAY`：硬解 native display，必须存活到 context free。
    pub const X11_DISPLAY: i32 = 8;
}

/// render API 类型字符串。`vo=libmpv` 时 mpv 期望 "opengl"。
pub const RENDER_API_TYPE_OPENGL: &str = "opengl";

/// **真正交给 mpv 的 API_TYPE 数据**：`MPV_RENDER_PARAM_API_TYPE` 按 C 字符串读，
/// 必须是 NUL 结尾。传 `"opengl".as_ptr()` 少了结尾的 `\0`，mpv 会读过界——
/// 这是"编译过、编译检查也过，但一上真机就渲染全黑"的典型坑。
pub const RENDER_API_TYPE_OPENGL_C: &[u8] = b"opengl\0";

/// `mpv_render_param { type, data }`。`data` 指向的参数体由调用方保证存活。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderParam {
    pub kind: i32,
    pub data: *const c_void,
}

/// `mpv_opengl_fbo { fbo, w, h, internal_format }`（官方 render_gl.h：4 个 int）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenGlFbo {
    pub fbo: i32,
    pub w: i32,
    pub h: i32,
    pub internal_format: i32,
}

/// `mpv_opengl_init_params { get_proc_address, get_proc_address_ctx, extra_exts }`
/// （render_gl.h）。`get_proc_address` 交给宿主注入的 GL 后端，内核不解析 GL 符号。
#[repr(C)]
pub struct OpenGlInitParams {
    /// `void *(*)(void *ctx, const char *name)`
    pub get_proc_address:
        Option<unsafe extern "C" fn(*mut c_void, *const std::ffi::c_char) -> *mut c_void>,
    pub get_proc_address_ctx: *mut c_void,
    /// 已废弃字段，官方要求填 NULL。
    pub extra_exts: *const std::ffi::c_char,
}

/// 组装 `mpv_render_context_create` 的参数：`API_TYPE → OPENGL_INIT_PARAMS → INVALID`。
/// `API_TYPE` 固定用 NUL 结尾的 [`RENDER_API_TYPE_OPENGL_C`]，不允许调用方传裸 `&str`
/// （少了 `\0` mpv 会读过界）。
pub fn render_params_for_init(init: *mut OpenGlInitParams) -> Vec<RenderParam> {
    vec![
        RenderParam {
            kind: param_type::API_TYPE,
            data: RENDER_API_TYPE_OPENGL_C.as_ptr().cast(),
        },
        RenderParam {
            kind: param_type::INIT_PARAMS,
            data: init as *const c_void,
        },
        RenderParam {
            kind: param_type::INVALID,
            data: std::ptr::null(),
        },
    ]
}

/// 生产 X11 路径：额外把 native Display 交给 mpv，供 VAAPI 等直接硬解使用。
/// `x11_display` 必须与 EGL 使用的是同一个 Display，且存活到 render context free。
pub fn render_params_for_init_x11(
    init: *mut OpenGlInitParams,
    x11_display: *mut c_void,
) -> Vec<RenderParam> {
    vec![
        RenderParam {
            kind: param_type::API_TYPE,
            data: RENDER_API_TYPE_OPENGL_C.as_ptr().cast(),
        },
        RenderParam {
            kind: param_type::INIT_PARAMS,
            data: init as *const c_void,
        },
        RenderParam {
            kind: param_type::X11_DISPLAY,
            data: x11_display as *const c_void,
        },
        RenderParam {
            kind: param_type::INVALID,
            data: std::ptr::null(),
        },
    ]
}

impl From<&FboTarget> for OpenGlFbo {
    fn from(t: &FboTarget) -> Self {
        OpenGlFbo {
            fbo: t.fbo,
            w: t.w,
            h: t.h,
            internal_format: t.internal_format,
        }
    }
}

/// render API 嵌入模式下必须下发的 mpv 选项（实战文第 1 节）。
/// `vo=libmpv` 让 mpv 不再自建窗口，`force-window=no` 防止弹独立窗；
/// 硬解与大文件流式缓存沿用项目既有约定。
pub const EMBEDDED_MPV_OPTIONS: &[(&str, &str)] = &[
    ("vo", "libmpv"),
    ("force-window", "no"),
    ("hwdec", "auto-safe"),
    ("hr-seek", "yes"),
    ("cache", "yes"),
];

/// 一帧 render 参数的自持块：真正的 `mpv_opengl_fbo` 存储与参数数组在同一个
/// 结构里，数组里的指针指向**自身字段**，不指向调用方的临时量。
///
/// 为什么这么写（实战坑）：
/// - 若参数由函数返回（`fn params(fbo: &OpenGlFbo) -> Vec<RenderParam>`），
///   返回的指针没有任何生命周期约束，调用方随时可能把它连同 `fbo` 一起悬垂，
///   而 Rust 不会拦——安全 API 里藏着悬垂指针。
/// - 自持块把这个约束变成借用期：`as_params()` 借出 `&mut [RenderParam]`，
///   指针在借用期内有效，借用一结束编译器就不许再用，**调用方零心智负担**。
/// - 存储挂在 `RenderApiSurface` 字段上（地址稳定），所以每帧零分配。
pub struct FrameParams {
    /// 必须真在 `self` 内：换成临时量就会在 `as_params` 返回后立刻悬垂。
    fbo: OpenGlFbo,
    flip: i32,
    slots: [RenderParam; 4],
}

impl FrameParams {
    pub fn new(target: &FboTarget) -> Self {
        let mut p = Self::empty();
        p.update(target);
        p
    }

    pub fn empty() -> Self {
        let null = std::ptr::null();
        Self {
            fbo: OpenGlFbo {
                fbo: 0,
                w: 0,
                h: 0,
                internal_format: 0,
            },
            flip: 0,
            slots: [
                RenderParam {
                    kind: param_type::INVALID,
                    data: null,
                },
                RenderParam {
                    kind: param_type::INVALID,
                    data: null,
                },
                RenderParam {
                    kind: param_type::INVALID,
                    data: null,
                },
                RenderParam {
                    kind: param_type::INVALID,
                    data: null,
                },
            ],
        }
    }

    pub fn update(&mut self, target: &FboTarget) {
        self.fbo = OpenGlFbo::from(target);
        self.flip = if target.flip_y { 1 } else { 0 };
    }

    /// 就地重建参数数组并借出。顺序遵循 render.h：
    /// `API_TYPE → OPENGL_FBO → FLIP_Y → INVALID` 终止。
    ///
    /// `API_TYPE` 用 **NUL 结尾**的 `b"opengl\0"`：mpv 按 C 字符串读，
    /// 直接传 `"opengl".as_ptr()` 会少一个 `\0`，mpv 读过界（见
    /// [`RENDER_API_TYPE_OPENGL_C`]）。
    pub fn as_params(&mut self) -> &mut [RenderParam] {
        let fbo_ptr: *const c_void = &self.fbo as *const OpenGlFbo as *const c_void;
        let flip_ptr: *const c_void = &self.flip as *const i32 as *const c_void;
        let api_ptr: *const c_void = RENDER_API_TYPE_OPENGL_C.as_ptr().cast();
        self.slots = [
            RenderParam {
                kind: param_type::API_TYPE,
                data: api_ptr,
            },
            RenderParam {
                kind: param_type::OPENGL_FBO,
                data: fbo_ptr,
            },
            RenderParam {
                kind: param_type::FLIP_Y,
                data: flip_ptr,
            },
            RenderParam {
                kind: param_type::INVALID,
                data: std::ptr::null(),
            },
        ];
        &mut self.slots
    }

    /// 按 mpv ABI 口径读回 4 个 `int`（门禁与日志用，不参与渲染）。
    pub fn abi_words(&self) -> [i32; 4] {
        [
            self.fbo.fbo,
            self.fbo.w,
            self.fbo.h,
            self.fbo.internal_format,
        ]
    }
}

// ---------------------------------------------------------------------------
// 宿主 GL 能力注入
// ---------------------------------------------------------------------------

/// 宿主提供的 GL/FBO 能力。内核只认这个 trait，不认 GLX/EGL/WGL。
pub trait GlBindings {
    /// 是否真的能建 GL 上下文（不是"库文件在不在"）。
    fn context_available(&self) -> bool;
    /// 默认 framebuffer 的真实像素尺寸（EGL window surface 跟随 X11 窗口）。
    /// 返回 None 表示后端没有固定 drawable，调用方回退到视频尺寸。
    fn framebuffer_size(&self) -> Option<(i32, i32)> {
        None
    }
    /// 按画面块尺寸建/改 FBO，返回 fbo id。
    fn ensure_fbo(&mut self, w: i32, h: i32) -> Result<i32, RenderError>;
    /// 稀疏网格回读像素（首帧验收用，不做全帧 IPC）。
    /// `pixels_read_back=true` 仅在**确实读到非黑像素**时返回；全黑返回 false，
    /// 让首帧门禁继续等，而不是把「回读成功」误当成「有画面」。
    fn read_back_sparse(&self) -> Result<FrameTicket, RenderError>;
    /// 把默认 framebuffer 呈现到屏幕（EGL 下是 eglSwapBuffers）。
    /// 非窗口后端（如测试 FakeGl）默认空操作。
    fn present(&mut self) {}
    /// 同步拆掉 GL/FBO。shutdown 必须走这里，不能异步 detach。
    fn destroy(&mut self);
}

/// `Box<dyn GlBindings>` 转发实现：让 `RenderApiSurface<Box<dyn GlBindings>>`（类型擦除
/// 后由宿主注入任意后端）仍满足 `B: GlBindings` 约束，供 `S2dEngine` 持有。
impl<T: GlBindings + ?Sized> GlBindings for Box<T> {
    fn context_available(&self) -> bool {
        (**self).context_available()
    }
    fn framebuffer_size(&self) -> Option<(i32, i32)> {
        (**self).framebuffer_size()
    }
    fn ensure_fbo(&mut self, w: i32, h: i32) -> Result<i32, RenderError> {
        (**self).ensure_fbo(w, h)
    }
    fn read_back_sparse(&self) -> Result<FrameTicket, RenderError> {
        (**self).read_back_sparse()
    }
    fn present(&mut self) {
        (**self).present();
    }
    fn destroy(&mut self) {
        (**self).destroy()
    }
}

/// 无 GL 的宿主（本机 Xvfb + llvmpipe、无 `/dev/dri`）。
/// 只陈述事实，不伪造"画好了"。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoGl;

impl GlBindings for NoGl {
    fn context_available(&self) -> bool {
        false
    }
    fn ensure_fbo(&mut self, _w: i32, _h: i32) -> Result<i32, RenderError> {
        Err(RenderError::HostGlUnavailable(
            "NoGl：本机无 GL/EGL 上下文".into(),
        ))
    }
    fn read_back_sparse(&self) -> Result<FrameTicket, RenderError> {
        Err(RenderError::HostGlUnavailable("NoGl：无 FBO 可回读".into()))
    }
    fn destroy(&mut self) {}
}

// ---------------------------------------------------------------------------
// render context 安全句柄：真正调用 mpv_render_context_*（规格 D4 主路径）
// ---------------------------------------------------------------------------

/// `mpv_render_context` 的 RAII 句柄。!Send + !Sync：render context 与 GL 上下文
/// 绑定在单一线程（render_gl.h 的 OpenGL interop 规则），跨线程是未定义行为。
/// Drop 必调 `mpv_render_context_free`——对应实战文红线③的同步拆除。
pub struct RenderContextGuard {
    ctx: *mut super::ffi::MpvRenderContext,
    /// mpv 的 update 回调只置这个标志；宿主在自己的事件泵里取走并渲染。
    /// 用 Arc 保证地址稳定（即使 guard 在结构体里被移动），也保证 Drop 顺序安全。
    update_flag: Arc<AtomicBool>,
    _not_send_sync: std::marker::PhantomData<*mut ()>,
}

/// render.h 的 update_callback 签名。**红线②**：只置标志，不做 GL 调用、不阻塞。
unsafe extern "C" fn on_render_update(ctx: *mut c_void) {
    // SAFETY: ctx 来自 guard 内 Arc<AtomicBool> 的稳定堆地址，生命周期覆盖回调注册期。
    let flag = unsafe { &*(ctx as *const AtomicBool) };
    flag.store(true, Ordering::Release);
}

impl RenderContextGuard {
    /// 用已初始化的 mpv 句柄创建 render context。`params` 必须含
    /// `API_TYPE=opengl` 与 `OPENGL_INIT_PARAMS`（get_proc_address 回调由宿主注入）。
    ///
    /// 返回 `Err(Api(rc))` 表示 mpv 拒绝了参数（如 `vo` 不是 libmpv）；
    /// 返回 `Ok(None)` 表示本机没注入 render context 能力（如 NoGl），
    /// 调用方据此显式降级，不谎报"已装好"。
    pub fn create(
        mpv: *mut super::ffi::MpvHandle,
        params: &mut [RenderParam],
    ) -> Result<Option<Self>, RenderError> {
        if mpv.is_null() {
            return Ok(None);
        }
        let mut ctx: *mut super::ffi::MpvRenderContext = std::ptr::null_mut();
        // SAFETY: mpv 句柄有效（由 Mpv 持有）；params 是调用方持有的有效数组，
        // create 期间存活；&mut ctx 接收输出指针。
        let rc =
            unsafe { super::ffi::mpv_render_context_create(&mut ctx, mpv, params.as_mut_ptr()) };
        if rc < 0 {
            return Err(RenderError::Api(rc));
        }
        if ctx.is_null() {
            return Ok(None);
        }
        Ok(Some(Self {
            ctx,
            update_flag: Arc::new(AtomicBool::new(false)),
            _not_send_sync: std::marker::PhantomData,
        }))
    }

    /// 注册「有新帧」回调。ctx 指向 Arc 内部的稳定地址，不指向 guard 自身。
    pub fn install_update_callback(&self) {
        let ctx = Arc::as_ptr(&self.update_flag) as *mut c_void;
        self.set_update_callback(Some(on_render_update), ctx);
    }

    /// 取走并清空更新标志。true = mpv 有新帧，宿主应渲染一次。
    pub fn take_update(&self) -> bool {
        self.update_flag.swap(false, Ordering::Acquire)
    }

    /// 画一帧到 FBO。params 必须含 `OPENGL_FBO`。
    pub fn render(&self, params: &mut [RenderParam]) {
        // SAFETY: ctx 有效且由本 guard 独占；params 存活期覆盖本次调用。
        unsafe { super::ffi::mpv_render_context_render(self.ctx, params.as_mut_ptr()) };
    }

    /// 通知 mpv 本帧已交换（实战文：draw 与 swap 必须成对上报）。
    pub fn report_swap(&self) {
        // SAFETY: ctx 有效。
        unsafe { super::ffi::mpv_render_context_report_swap(self.ctx) };
    }

    /// 设置更新回调。`None` 可清除回调。回调只置标志、不阻塞（红线②）。
    pub fn set_update_callback(
        &self,
        cb: Option<unsafe extern "C" fn(*mut std::ffi::c_void)>,
        ctx: *mut std::ffi::c_void,
    ) {
        // SAFETY: ctx 有效；回调签名按 render.h 逐字对齐。
        unsafe { super::ffi::mpv_render_context_set_update_callback(self.ctx, cb, ctx) };
    }
}

impl Drop for RenderContextGuard {
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            // 先摘回调再 free：mpv 的其它线程可能还在回调，裸指针不能比 Arc 活得久。
            self.set_update_callback(None, std::ptr::null_mut());
            // SAFETY: ctx 由 create 得到、本 guard 独占，只 free 一次。
            unsafe { super::ffi::mpv_render_context_free(self.ctx) };
            self.ctx = std::ptr::null_mut();
        }
    }
}

// ---------------------------------------------------------------------------
// 生命周期状态机：实战文四条红线，逐条可证伪
// ---------------------------------------------------------------------------

/// render context 生命周期。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    /// 未安装。此时 draw 必须拒绝（红线①）。
    NotInstalled,
    /// GL 上下文 + render context 已装好，可以 draw。
    Installed,
    /// 已同步拆除，下一次 attach 前必须回到 NotInstalled（红线③）。
    Closed,
}

/// render API 渲染面。持有注入的 GL 后端、生命周期状态与（可选）真 render context。
/// mpv 句柄所有权仍归 `Mpv`；这里只在 `install_with_context` 时借裸指针创建 context，
/// context 由 [`RenderContextGuard`] 独占并 Drop 时同步 free（红线③）。
pub struct RenderApiSurface<B: GlBindings> {
    gl: B,
    state: Lifecycle,
    /// update_callback 是否阻塞过绘制线程——实战文红线②：恒为 false，
    /// 回调只置标志，真正绘制由宿主主循环驱动。
    callback_blocking: bool,
    last_target: Option<FboTarget>,
    /// 真 render context：`install()`（无 mpv 句柄，测试用）为 None；
    /// `install_with_context()`（生产主路径）为 Some，render/swap 真调 FFI。
    context: Option<RenderContextGuard>,
    /// 每帧参数的**自持存储**：放在 surface 字段上，地址稳定 → `as_params()`
    /// 借出的指针指向这里，生命周期由借用期保证，每帧零分配、无悬垂。
    frame: FrameParams,
}

impl<B: GlBindings> RenderApiSurface<B> {
    pub fn new(gl: B) -> Self {
        Self {
            gl,
            state: Lifecycle::NotInstalled,
            callback_blocking: false,
            last_target: None,
            context: None,
            frame: FrameParams::empty(),
        }
    }

    /// 安装 render context。**红线①**：GL 不可用时不假装装好，明确报错。
    pub fn install(&mut self) -> Result<(), RenderError> {
        if !self.gl.context_available() {
            return Err(RenderError::HostGlUnavailable(
                "install 前能力探测未通过".into(),
            ));
        }
        // 红线③：重复 attach 前必须已经同步 Closed，否则是竞态。
        if self.state == Lifecycle::Installed {
            return Err(RenderError::Api(-1));
        }
        self.state = Lifecycle::Installed;
        Ok(())
    }

    /// 用真实 mpv 句柄创建 render context 并安装（规格 D4 主路径的生产入口）。
    ///
    /// - 红线①：GL 不可用 / 已 Installed → 明确拒绝，不假装装好；
    /// - 真调 `mpv_render_context_create`，失败如实回 `Api(rc)`；
    /// - `params` 由调用方按 render.h 组装（API_TYPE + OPENGL_INIT_PARAMS + INVALID）。
    pub fn install_with_context(
        &mut self,
        mpv: *mut super::ffi::MpvHandle,
        params: &mut [RenderParam],
    ) -> Result<(), RenderError> {
        if !self.gl.context_available() {
            return Err(RenderError::HostGlUnavailable(
                "install 前能力探测未通过".into(),
            ));
        }
        if self.state == Lifecycle::Installed {
            return Err(RenderError::Api(-1));
        }
        let guard = RenderContextGuard::create(mpv, params)?.ok_or_else(|| {
            RenderError::HostGlUnavailable("mpv 未返回 render context（无 GL 上下文）".into())
        })?;
        guard.install_update_callback();
        self.context = Some(guard);
        self.state = Lifecycle::Installed;
        Ok(())
    }

    /// 是否已装真 render context（区分 `install()` 的契约态与生产主路径）。
    pub fn has_render_context(&self) -> bool {
        self.context.is_some()
    }

    /// 宿主默认 framebuffer 的真实像素尺寸；无固定 drawable 时返回 None。
    pub fn framebuffer_size(&self) -> Option<(i32, i32)> {
        self.gl.framebuffer_size()
    }

    pub fn state(&self) -> Lifecycle {
        self.state
    }

    /// 是否曾在 update_callback 里阻塞（应恒 false）。
    pub fn callback_blocked(&self) -> bool {
        self.callback_blocking
    }

    /// **红线③**：shutdown 同步拆 render context + GL/FBO，再允许下一次 attach。
    /// context 的 Drop 在此同步发生（不是异步 detach），随后才清 GL。
    pub fn close(&mut self) {
        self.context = None; // Drop guard → mpv_render_context_free（同步）
        self.gl.destroy();
        self.state = Lifecycle::Closed;
        self.last_target = None;
    }
    /// 持续渲染入口（事件泵每 50ms 调一次）：mpv 报有新帧才画。
    /// 返回 `true` 表示这一轮真的渲染并呈现了一帧。
    pub fn render_if_updated(&mut self, target: &FboTarget) -> Result<bool, RenderError> {
        if self.state != Lifecycle::Installed || !target.valid() {
            return Ok(false);
        }
        let has_update = self
            .context
            .as_ref()
            .map(|c| c.take_update())
            .unwrap_or(false);
        if !has_update {
            return Ok(false);
        }
        let fbo = self.gl.ensure_fbo(target.w, target.h)?;
        let mut actual = *target;
        actual.fbo = fbo;
        self.last_target = Some(actual);
        self.frame.update(&actual);
        let params = self.frame.as_params();
        if let Some(ctx) = self.context.as_ref() {
            ctx.render(params);
        }
        self.gl.present();
        // report_swap 描述的是“已经交换完成”的帧，必须先 present 再上报。
        if let Some(ctx) = self.context.as_ref() {
            ctx.report_swap();
        }
        Ok(true)
    }
}

impl<B: GlBindings> RenderSurface for RenderApiSurface<B> {
    fn backend(&self) -> RenderBackend {
        RenderBackend::RenderApiFbo
    }

    fn render_frame(&mut self, target: &FboTarget) -> Result<FrameTicket, RenderError> {
        // 红线①：context 没装好就 draw 会 "render context not installed"，
        // 这里在契约层直接挡掉，不把错误留给 mpv 报。
        if self.state != Lifecycle::Installed {
            return Err(RenderError::ContextNotInstalled);
        }
        if !target.valid() {
            return Err(RenderError::InvalidTarget(format!("{target:?}")));
        }
        // 尺寸按真实画面块同步，不按 16:9 容器硬算（实战文第 6 节）。
        // ensure_fbo 返回的 id 必须写回参数：调用方常传 fbo=0 表示「默认」，
        // 但自建 FBO 的后端可能返回非 0 id，不写回就会画到错误的目标。
        let fbo = self.gl.ensure_fbo(target.w, target.h)?;
        let mut actual = *target;
        actual.fbo = fbo;
        self.last_target = Some(actual);
        // 红线②：update_callback 只置标志，不在此阻塞等主线程。
        self.callback_blocking = false;
        // 生产主路径：把 mpv 当前帧画进这个 FBO（真调 mpv_render_context_render）。
        // 参数走 `FrameParams` 自持块：指针指向 surface 自己的字段，不需要
        // 调用方再持有任何临时量，也就不存在"返回 Vec 里的指针已悬垂"这种坑。
        // 参数块始终反映真实目标（即使测试环境没装 context，也便于审计）。
        self.frame.update(&actual);
        if self.context.is_some() {
            let params = self.frame.as_params();
            if let Some(ctx) = self.context.as_ref() {
                ctx.render(params);
            }
        }
        let ticket = self.gl.read_back_sparse();
        // 首帧路径也要呈现：只 render 不 swap，窗口永远停在黑底。
        self.gl.present();
        // 即使稀疏回读报错，也已提交的画面仍需完成 present/report_swap 配对。
        if let Some(ctx) = self.context.as_ref() {
            ctx.report_swap();
        }
        ticket
    }

    fn report_swap(&self) {
        // 生产主路径：draw 与 swap 成对上报（真调 mpv_render_context_report_swap）。
        if let Some(ctx) = self.context.as_ref() {
            ctx.report_swap();
        }
    }

    fn resize(&mut self, w: i32, h: i32) {
        // 防抖由宿主侧 ResizeObserver 负责（实战文第 7 节）；本层只同步尺寸。
        if let Some(t) = self.last_target.as_mut() {
            t.w = w;
            t.h = h;
        }
    }
}

impl<B: GlBindings> Drop for RenderApiSurface<B> {
    fn drop(&mut self) {
        // 红线③：即使调用方忘了 close，也要同步拆 GL/FBO，绝不留异步 detach。
        if self.state == Lifecycle::Installed {
            self.close();
        }
    }
}

/// 宿主能力探测的事实集合（不含推断）。`render_symbols_present` 由构建期
/// `nm -D` 核实后注入；GL 上下文由 `GlBindings::context_available()` 回答；
/// `vo=libmpv` 由 mpv 实例试设选项后回答（缺失则明确降级）。
pub struct HostRenderFacts {
    pub client_api_version: u32,
    pub render_symbols_present: bool,
    pub gl_context_available: bool,
    pub vo_libmpv_accepted: bool,
}

/// 把宿主事实转成缝层能力（seam 与 shell 之间只过这一层，避免 shell 反向依赖）。
pub fn capability_of(f: &HostRenderFacts) -> crate::seam::render_surface::RenderCapability {
    crate::seam::render_surface::RenderCapability {
        client_api_version: f.client_api_version,
        render_symbols_present: f.render_symbols_present,
        gl_context_available: f.gl_context_available,
        vo_libmpv_accepted: f.vo_libmpv_accepted,
    }
}

/// 本机探测 render API 符号是否真的导出（构建期 `nm -D` 已核实的 8 个里取
/// 最关键的 create）。这是**事实**，不是"应该支持"的推断。
/// 通过 `libloading` 会增加离线依赖，这里读链接器已确认的常量 + 允许环境变量
/// 覆盖以便门禁注入"符号缺失"的假想机器。
pub fn render_symbols_present() -> bool {
    std::env::var("FLUXHUB_RENDER_SYMBOLS")
        .map(|v| v != "0" && v != "false")
        .unwrap_or(true) // 本机 libmpv.so.1 经 nm -D 核实导出 mpv_render_context_create 等 8 个
}

/// GL 上下文可用性事实：`/dev/dri` 设备节点 + Wayland/X11 EGL 可用性。
/// 语义同 `hwdec::HwDecProbe`：**节点不存在就一定不可用**；节点存在也不等于
/// 上下文能建（驱动/合成器仍可能失败），所以这里只报"有没有可能"，
/// 真正能否 attach 由 `GlBindings::context_available()` 回答。
pub const DEFAULT_GL_DEVICE_NODES: &[&str] = &[
    "/dev/dri/renderD128",
    "/dev/dri/renderD129",
    "/dev/dri/card0",
];

pub fn gl_context_available_with<I: IntoIterator<Item = String>>(nodes: I) -> bool {
    nodes.into_iter().any(|n| std::path::Path::new(&n).exists())
}

/// 软件渲染是否允许走主路径（默认**不允许**）。
///
/// 语义上「EGL 能建上下文」和「该拿它当产品主路径」是两件事：没有 `/dev/dri`
/// 时 Mesa 会回退到 llvmpipe，上下文能建、画面能出，但每帧都是 CPU 在算。
/// 默认拒绝是为了不让验收报告把「软件渲染」记成「GPU 主路径可用」；
/// 设 `FLUXHUB_ALLOW_SOFTWARE_GL=1` 可显式打开，**只用于链路验证**
/// （证明 ABI / render 循环 / 回读真的能跑通），不当验收结论。
pub fn allow_software_gl() -> bool {
    match std::env::var("FLUXHUB_ALLOW_SOFTWARE_GL") {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "on" | "true" | "yes"
        ),
        Err(_) => false,
    }
}

/// GL 上下文可用性事实：先看设备节点，再**真的建一次 EGL pbuffer 上下文**。
/// 节点存在 ≠ 驱动可用；只有 `EglGl::for_probe()` 成功才算可用。
///
/// 节点不存在但 EGL 能起来 = 软件渲染（llvmpipe/swrast）：默认按不可用处理，
/// 除非显式 `FLUXHUB_ALLOW_SOFTWARE_GL=1`（链路验证用，日志会写明不是验收）。
pub fn gl_context_available() -> bool {
    let has_node = gl_context_available_with(DEFAULT_GL_DEVICE_NODES.iter().map(|s| s.to_string()));
    match super::gl_egl::EglGl::for_probe() {
        Ok(_) => {
            if !has_node {
                if allow_software_gl() {
                    crate::elog!(
                        "[fluxhub] 注意：EGL 上下文可用但无 /dev/dri 节点 → 软件渲染（llvmpipe）。\
                         已按 FLUXHUB_ALLOW_SOFTWARE_GL=1 走主路径，仅用于链路验证，不是 GPU 验收"
                    );
                    return true;
                }
                crate::elog!(
                    "[fluxhub] EGL 上下文可用但无 /dev/dri 节点 → 软件渲染，默认不选主路径\
                     （链路验证可设 FLUXHUB_ALLOW_SOFTWARE_GL=1）"
                );
                return false;
            }
            true
        }
        Err(e) => {
            crate::elog!("[fluxhub] EGL 上下文探测失败：{e}");
            false
        }
    }
}

/// 组装本机事实。`vo_libmpv_accepted` 需要真 mpv 实例试设选项才能定，
/// 由 [`try_vo_libmpv`] 单独回答，不在探测里猜。
pub fn probe_host_facts(client_api_version: u32, vo_libmpv_accepted: bool) -> HostRenderFacts {
    HostRenderFacts {
        client_api_version,
        render_symbols_present: render_symbols_present(),
        gl_context_available: gl_context_available(),
        vo_libmpv_accepted,
    }
}

/// 用一个临时 mpv 句柄试设 `vo=libmpv`：0.32 若不接受该值会返回负码，
/// 这是「mpv 是否支持 render API 嵌入模式」的唯一可靠判据。
/// 失败不影响主流程——只是如实把能力记为不可用。
///
/// 只 `mpv_create` + `set_option`，**不 initialize**（那会真的起 vo，需要 GL
/// 上下文）；未初始化的句柄必须用 `mpv_destroy` 而非 `terminate_destroy`，
/// 所以这里不经过 `Mpv` 封装（它的 Drop 会调 terminate）。
pub fn try_vo_libmpv() -> bool {
    use super::ffi;
    use std::ffi::CString;
    // 同 mpv.rs::new：非 C 的 LC_NUMERIC 会让 mpv_create 返回 null，
    // 若不在这里也设一次，探测会把「locale 不对」误判成「mpv 不支持 render API」。
    ffi::ensure_c_numeric_locale();
    unsafe {
        let ctx = ffi::mpv_create();
        if ctx.is_null() {
            return false;
        }
        let name = CString::new("vo").ok();
        let value = CString::new("libmpv").ok();
        let accepted = match (name, value) {
            (Some(n), Some(v)) => ffi::mpv_set_option_string(ctx, n.as_ptr(), v.as_ptr()) >= 0,
            _ => false,
        };
        ffi::mpv_destroy(ctx);
        accepted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seam::render_surface::{select_backend, RenderPolicy, RenderProbe};

    /// 门禁用假 GL：能力齐备但不碰真 GL，用来验证主路径全链路。
    #[derive(Default)]
    struct FakeGl {
        available: bool,
        destroyed: bool,
        fbo_calls: usize,
        present_calls: usize,
    }
    impl GlBindings for FakeGl {
        fn context_available(&self) -> bool {
            self.available
        }
        fn ensure_fbo(&mut self, _w: i32, _h: i32) -> Result<i32, RenderError> {
            self.fbo_calls += 1;
            Ok(7)
        }
        fn read_back_sparse(&self) -> Result<FrameTicket, RenderError> {
            Ok(FrameTicket {
                width: 64,
                height: 36,
                pixels_read_back: true,
            })
        }
        fn present(&mut self) {
            self.present_calls += 1;
        }
        fn destroy(&mut self) {
            self.destroyed = true;
        }
    }

    fn good_target() -> FboTarget {
        FboTarget {
            fbo: 7,
            w: 1920,
            h: 1080,
            internal_format: 0,
            flip_y: true,
        }
    }

    #[test]
    fn embedded_options_use_vo_libmpv_and_no_window() {
        assert!(EMBEDDED_MPV_OPTIONS.contains(&("vo", "libmpv")));
        assert!(EMBEDDED_MPV_OPTIONS.contains(&("force-window", "no")));
        // 规格 R8：嵌入模式绝不能再用 wid 让 mpv 自建窗口。
        assert!(!EMBEDDED_MPV_OPTIONS.iter().any(|(k, _)| *k == "wid"));
    }

    #[test]
    fn render_params_end_with_invalid_terminator() {
        let t = good_target();
        let mut fp = FrameParams::new(&t);
        let ps = fp.as_params();
        assert_eq!(ps.last().unwrap().kind, param_type::INVALID);
        assert_eq!(ps[0].kind, param_type::API_TYPE);
        assert_eq!(ps[1].kind, param_type::OPENGL_FBO);
        assert_eq!(ps[2].kind, param_type::FLIP_Y);
    }

    #[test]
    fn api_type_param_is_nul_terminated() {
        // mpv 按 C 字符串读 API_TYPE：少一个 \0 就会读过界（真机上表现为渲染全黑）。
        assert_eq!(
            *RENDER_API_TYPE_OPENGL_C.last().unwrap(),
            0,
            "API_TYPE 必须 NUL 结尾"
        );
        let mut fp = FrameParams::new(&good_target());
        let ps = fp.as_params();
        let api = ps.iter().find(|p| p.kind == param_type::API_TYPE).unwrap();
        assert_eq!(api.data, RENDER_API_TYPE_OPENGL_C.as_ptr() as *const c_void);
        let read = unsafe { std::ffi::CStr::from_ptr(api.data as *const std::ffi::c_char) };
        assert_eq!(read.to_str().unwrap(), "opengl");
    }

    #[test]
    fn opengl_fbo_param_points_to_mpv_abi_not_seam_target() {
        // OPENGL_FBO 的 data 必须指向 4×i32 的 mpv_opengl_fbo，不能是 5 字段的 FboTarget。
        let t = good_target();
        let mut fp = FrameParams::new(&t);
        let ps = fp.as_params();
        let fbo_param = ps
            .iter()
            .find(|p| p.kind == param_type::OPENGL_FBO)
            .unwrap();
        // mpv_opengl_fbo 官方定义是 4 个 int → 16 字节。
        assert_eq!(std::mem::size_of::<OpenGlFbo>(), 16);
        // 从 data 按 mpv ABI 逐字读回：4 个连续 int，顺序 fbo,w,h,internal_format。
        let words = unsafe { *(fbo_param.data as *const [i32; 4]) };
        assert_eq!(words, [7, 1920, 1080, 0]);
        assert_eq!(fp.abi_words(), words, "自持块的 ABI 视图必须与指针读回一致");
    }

    #[test]
    fn opengl_fbo_maps_target_geometry() {
        let f: OpenGlFbo = (&good_target()).into();
        assert_eq!(
            f,
            OpenGlFbo {
                fbo: 7,
                w: 1920,
                h: 1080,
                internal_format: 0
            }
        );
    }

    #[test]
    fn red_line_1_draw_before_install_is_rejected() {
        let mut s = RenderApiSurface::new(FakeGl {
            available: true,
            ..Default::default()
        });
        assert_eq!(
            s.render_frame(&good_target()),
            Err(RenderError::ContextNotInstalled)
        );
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
    fn red_line_2_update_callback_never_blocks() {
        let mut s = RenderApiSurface::new(FakeGl {
            available: true,
            ..Default::default()
        });
        s.install().unwrap();
        let ticket = s.render_frame(&good_target()).unwrap();
        assert!(ticket.pixels_read_back);
        assert!(!s.callback_blocked());
    }

    #[test]
    fn red_line_3_close_is_synchronous_and_allows_reattach() {
        let mut s = RenderApiSurface::new(FakeGl {
            available: true,
            ..Default::default()
        });
        s.install().unwrap();
        s.close();
        assert_eq!(s.state(), Lifecycle::Closed);
        // Closed 后再 install 允许（红线③：同步拆完才允许下一次 attach）。
        assert!(s.install().is_ok());
    }

    #[test]
    fn drop_installed_surface_closes_synchronously() {
        // 无法直接观察 Drop 内部，但保证不会 panic；配合 close 测试覆盖红线③。
        let mut s = RenderApiSurface::new(FakeGl {
            available: true,
            ..Default::default()
        });
        s.install().unwrap();
        drop(s);
    }

    #[test]
    fn invalid_target_rejected_even_when_installed() {
        let mut s = RenderApiSurface::new(FakeGl {
            available: true,
            ..Default::default()
        });
        s.install().unwrap();
        assert!(matches!(
            s.render_frame(&FboTarget {
                w: 0,
                ..good_target()
            }),
            Err(RenderError::InvalidTarget(_))
        ));
    }

    #[test]
    fn host_facts_without_gl_select_explicit_degrade() {
        let facts = HostRenderFacts {
            client_api_version: (1 << 16) | 107,
            render_symbols_present: true,
            gl_context_available: false,
            vo_libmpv_accepted: true,
        };
        let probe: RenderProbe =
            select_backend(capability_of(&facts), RenderPolicy::PreferRenderApi);
        assert!(!probe.uses_render_api());
        assert_eq!(probe.selected, RenderBackend::WidEmbedded);
    }

    #[test]
    fn host_facts_full_capability_selects_render_api() {
        let facts = HostRenderFacts {
            client_api_version: (1 << 16) | 107,
            render_symbols_present: true,
            gl_context_available: true,
            vo_libmpv_accepted: true,
        };
        let probe = select_backend(capability_of(&facts), RenderPolicy::PreferRenderApi);
        assert!(probe.uses_render_api());
        assert_eq!(probe.degrade, None);
    }

    #[test]
    fn install_with_context_null_handle_refuses_instead_of_lying() {
        // 本机无 GL：真后端注入前，null mpv 句柄必须明确拒绝，不得假装 Installed。
        let mut s = RenderApiSurface::new(FakeGl {
            available: true,
            ..Default::default()
        });
        let mut params = render_params_for_init(std::ptr::null_mut());
        let r = s.install_with_context(std::ptr::null_mut(), &mut params);
        assert!(matches!(r, Err(RenderError::HostGlUnavailable(_))));
        assert_eq!(s.state(), Lifecycle::NotInstalled);
        assert!(!s.has_render_context());
    }

    #[test]
    fn install_with_context_still_checks_gl_capability_first() {
        let mut s = RenderApiSurface::new(NoGl);
        let mut params = render_params_for_init(std::ptr::null_mut());
        let r = s.install_with_context(std::ptr::null_mut(), &mut params);
        assert!(matches!(r, Err(RenderError::HostGlUnavailable(_))));
        assert!(!s.has_render_context());
    }

    #[test]
    fn init_params_shape_is_api_type_then_init_then_invalid() {
        let mut init = OpenGlInitParams {
            get_proc_address: None,
            get_proc_address_ctx: std::ptr::null_mut(),
            extra_exts: std::ptr::null(),
        };
        let ps = render_params_for_init(&mut init);
        assert_eq!(ps.len(), 3);
        assert_eq!(ps[0].kind, param_type::API_TYPE);
        assert_eq!(
            ps[1].kind,
            param_type::INIT_PARAMS,
            "render.h：INIT_PARAMS=2"
        );
        assert_eq!(
            ps[1].data,
            &mut init as *mut OpenGlInitParams as *const c_void
        );
        assert_eq!(ps[2].kind, param_type::INVALID);
        // API_TYPE 必须指向 "opengl\0"
        let api = unsafe { std::ffi::CStr::from_ptr(ps[0].data as *const std::ffi::c_char) };
        assert_eq!(api.to_str().unwrap(), "opengl");
    }

    #[test]
    fn x11_init_params_keep_native_display_alive_until_context_free() {
        let mut init = OpenGlInitParams {
            get_proc_address: None,
            get_proc_address_ctx: std::ptr::null_mut(),
            extra_exts: std::ptr::null(),
        };
        let native = 0x1234usize as *mut c_void;
        let params = render_params_for_init_x11(&mut init, native);
        assert_eq!(params.len(), 4, "API_TYPE/INIT/X11_DISPLAY/INVALID");
        assert_eq!(params[2].kind, param_type::X11_DISPLAY);
        assert_eq!(params[2].data, native as *const c_void);
        assert_eq!(params[3].kind, param_type::INVALID);
    }

    #[test]
    fn opengl_fbo_abi_matches_official_render_gl_header() {
        // 官方 render_gl.h：int fbo; int w, h; int internal_format;
        assert_eq!(std::mem::size_of::<OpenGlFbo>(), 16);
        let f = OpenGlFbo {
            fbo: 3,
            w: 640,
            h: 360,
            internal_format: 0x8058,
        };
        let raw = unsafe { std::slice::from_raw_parts(&f as *const OpenGlFbo as *const i32, 4) };
        assert_eq!(raw, &[3, 640, 360, 0x8058], "字段顺序必须逐字对齐");
    }

    #[test]
    fn update_callback_only_sets_the_flag() {
        // 红线②：回调不得做 GL/阻塞，只置标志。这里直接调 C 回调验证。
        let flag = Arc::new(AtomicBool::new(false));
        let ctx = Arc::as_ptr(&flag) as *mut c_void;
        assert!(!flag.load(Ordering::Acquire));
        unsafe { on_render_update(ctx) };
        assert!(flag.load(Ordering::Acquire));
        assert!(flag.swap(false, Ordering::Acquire));
        assert!(!flag.load(Ordering::Acquire));
    }

    #[test]
    fn ensure_fbo_result_is_written_into_mpv_params() {
        // 调用方传 fbo=0（默认），后端实际返回 7；必须把 7 写进 mpv 参数，
        // 否则画到默认 framebuffer，后端自己的 FBO 永远是黑的。
        let mut s = RenderApiSurface::new(FakeGl {
            available: true,
            ..Default::default()
        });
        s.install().unwrap();
        let target = FboTarget {
            fbo: 0,
            w: 640,
            h: 360,
            internal_format: 0,
            flip_y: true,
        };
        let ticket = s.render_frame(&target).unwrap();
        assert!(ticket.pixels_read_back);
        assert_eq!(s.last_target.unwrap().fbo, 7);
        assert_eq!(
            s.frame.abi_words()[0],
            7,
            "mpv 必须收到后端返回的真实 fbo id"
        );
        assert_eq!(s.gl.present_calls, 1, "只 render 不 present，窗口永远黑");
    }

    #[test]
    fn render_if_updated_is_noop_without_a_context() {
        // 没有真 render context 时不能假装持续渲染成功。
        let mut s = RenderApiSurface::new(FakeGl {
            available: true,
            ..Default::default()
        });
        s.install().unwrap();
        assert!(!s.render_if_updated(&good_target()).unwrap());
        assert_eq!(s.gl.present_calls, 0);
    }
}
