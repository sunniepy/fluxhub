//! 真 EGL/OpenGL 后端（Linux）。
//!
//! 为什么不引 crate：项目依赖是封闭集合，EGL 与 libmpv 一样走自写最小 FFI。
//! 为什么用默认 framebuffer（FBO 0）：EGL window surface 直接对应 X11 窗口，
//! mpv render API 画进 FBO 0 后 `eglSwapBuffers` 即可上屏；再自建离屏 FBO 只会
//! 多一次 blit，首帧回读反而更容易读错对象。
//!
//! 两条创建路径：
//! - [`EglGl::for_probe`]：1×1 pbuffer，只回答「上下文到底建不建得起来」。
//!   设备节点存在 ≠ 驱动可用，所以探测必须真的建一次，不能只看 `/dev/dri`。
//! - [`EglGl::new`]：绑定宿主 X11 窗口的 window surface，用于生产注入。

use super::render_api::{GlBindings, OpenGlInitParams};
use crate::seam::render_surface::{FrameTicket, RenderError};
use std::ffi::{c_char, c_void};
use std::marker::PhantomData;

// ── EGL 常量（EGL 1.5 规范）──────────────────────────────────────────
/// `eglGetError()` 的「无错误」值。
const EGL_SUCCESS: u32 = 0x3000;
/// `EGLBoolean` 的成功值（`EGL_TRUE`）。
///
/// **不要**拿它和 `EGL_SUCCESS`（0x3000）混用：`eglInitialize` / `eglBindAPI` /
/// `eglChooseConfig` / `eglMakeCurrent` / `eglQuerySurface` / `eglSwapBuffers`
/// 返回的是 `EGLBoolean`（成功 = 1），只有 `eglGetError` 返回 `EGL_SUCCESS`。
/// 把两者混在一比较，**每一次成功都会被判成失败**——llvmpipe 和真 GPU 都一样。
const EGL_TRUE: u32 = 1;
const EGL_NONE: i32 = 0x3038;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: u32 = 0x0001;
const EGL_WINDOW_BIT: u32 = 0x0004;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_BIT: u32 = 0x0008;
const EGL_RED_SIZE: i32 = 0x3024;
const EGL_GREEN_SIZE: i32 = 0x3023;
const EGL_BLUE_SIZE: i32 = 0x3022;
const EGL_NATIVE_VISUAL_ID: i32 = 0x302E;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_OPENGL_API: u32 = 0x30A2;
const EGL_PLATFORM_X11_EXT: u32 = 0x31D5;

// ── GL 常量 ─────────────────────────────────────────────────────────
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_NO_ERROR: u32 = 0;
const GL_FRAMEBUFFER: u32 = 0x8D40;

// ── EGL FFI：只声明实际用到的符号 ──────────────────────────────────
extern "C" {
    fn XOpenDisplay(display_name: *const c_char) -> *mut c_void;
    fn XCloseDisplay(display: *mut c_void) -> i32;
    fn eglInitialize(display: *mut c_void, major: *mut i32, minor: *mut i32) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(
        display: *mut c_void,
        attrib_list: *const i32,
        configs: *mut *mut c_void,
        config_size: i32,
        num_config: *mut i32,
    ) -> u32;
    fn eglCreatePbufferSurface(
        display: *mut c_void,
        config: *mut c_void,
        attrib_list: *const i32,
    ) -> *mut c_void;
    fn eglCreateWindowSurface(
        display: *mut c_void,
        config: *mut c_void,
        native_window: usize,
        attrib_list: *const i32,
    ) -> *mut c_void;
    fn eglCreateContext(
        display: *mut c_void,
        config: *mut c_void,
        share_context: *mut c_void,
        attrib_list: *const i32,
    ) -> *mut c_void;
    fn eglMakeCurrent(
        display: *mut c_void,
        draw: *mut c_void,
        read: *mut c_void,
        context: *mut c_void,
    ) -> u32;
    fn eglQuerySurface(
        display: *mut c_void,
        surface: *mut c_void,
        attribute: i32,
        value: *mut i32,
    ) -> u32;
    fn eglSwapBuffers(display: *mut c_void, surface: *mut c_void) -> u32;
    fn eglDestroyContext(display: *mut c_void, context: *mut c_void) -> u32;
    fn eglDestroySurface(display: *mut c_void, surface: *mut c_void) -> u32;
    fn eglTerminate(display: *mut c_void) -> u32;
    fn eglGetError() -> i32;
    fn eglGetProcAddress(name: *const c_char) -> *mut c_void;
}

// ── GL 函数指针（默认 framebuffer 只需要这三个）────────────────────
type BindFramebuffer = unsafe extern "C" fn(u32, u32);
type ReadPixels = unsafe extern "C" fn(i32, i32, i32, i32, u32, u32, *mut c_void);
type GetError = unsafe extern "C" fn() -> u32;

/// mpv 通过这个回调取 GL 符号。ctx 故意不用：函数地址由 EGL 全局提供，
/// 不指向 `EglGl` 自身，因此不存在「EglGl 移动后 ctx 悬垂」的坑。
pub unsafe extern "C" fn egl_get_proc_address(
    _ctx: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    unsafe { eglGetProcAddress(name) }
}

/// 生产注入用的 `mpv_opengl_init_params`。
pub fn init_params() -> OpenGlInitParams {
    OpenGlInitParams {
        get_proc_address: Some(egl_get_proc_address),
        get_proc_address_ctx: std::ptr::null_mut(),
        extra_exts: std::ptr::null(),
    }
}

/// 真 EGL 上下文 + GL 函数表。`!Send + !Sync`：GL 上下文只能在一个线程上
/// make current；`S2dEngine` 本来就在专属线程里跑。
pub struct EglGl {
    /// 与 EGL 共用的 X11 Display；同时作为 mpv 的 native display，必须最后释放。
    x11_display: *mut c_void,
    display: *mut c_void,
    context: *mut c_void,
    surface: *mut c_void,
    bind_fbo: BindFramebuffer,
    read_pixels: ReadPixels,
    get_error: GetError,
    present_failed: bool,
    _not_send_sync: PhantomData<*mut ()>,
}

impl EglGl {
    /// 传给 mpv 的 X11 native display；生命周期与 EGL/render context 对齐。
    pub fn x11_display(&self) -> *mut c_void {
        self.x11_display
    }

    /// 真实探测：建 1×1 pbuffer + context + make current，然后立刻 drop。
    /// 失败返回带 EGL 错误码的 `HostGlUnavailable`，绝不把「库在」当「可用」。
    pub fn for_probe() -> Result<Self, RenderError> {
        Self::create(None, None)
    }

    /// 绑定 X11 窗口的生产后端。`native_window` 是 XID（u64），`visual_id`
    /// 必须与窗口创建时继承的 visual 一致，否则 EGL 会以 BAD_MATCH 拒绝。
    pub fn new(native_window: u64, visual_id: u32) -> Result<Self, RenderError> {
        Self::create(Some(native_window), Some(visual_id))
    }

    fn create(native_window: Option<u64>, visual_id: Option<u32>) -> Result<Self, RenderError> {
        unsafe {
            let x11_display = XOpenDisplay(std::ptr::null());
            if x11_display.is_null() {
                return Err(RenderError::HostGlUnavailable(
                    "XOpenDisplay 失败（需要可用 DISPLAY）".into(),
                ));
            }
            let platform_proc = match proc_addr(b"eglGetPlatformDisplayEXT") {
                Ok(p) => p,
                Err(e) => {
                    XCloseDisplay(x11_display);
                    return Err(e);
                }
            };
            let get_platform_display: unsafe extern "C" fn(
                u32,
                *mut c_void,
                *const i32,
            ) -> *mut c_void = std::mem::transmute::<*mut c_void, _>(platform_proc);
            let display =
                get_platform_display(EGL_PLATFORM_X11_EXT, x11_display, [EGL_NONE].as_ptr());
            if display.is_null() {
                XCloseDisplay(x11_display);
                return Err(egl_err("eglGetPlatformDisplayEXT(X11)"));
            }
            let mut major = 0;
            let mut minor = 0;
            if eglInitialize(display, &mut major, &mut minor) != EGL_TRUE {
                eglTerminate(display);
                XCloseDisplay(x11_display);
                return Err(egl_err("eglInitialize"));
            }
            if eglBindAPI(EGL_OPENGL_API) != EGL_TRUE {
                eglTerminate(display);
                XCloseDisplay(x11_display);
                return Err(egl_err("eglBindAPI"));
            }

            let surface_bit = if native_window.is_some() {
                EGL_WINDOW_BIT
            } else {
                EGL_PBUFFER_BIT
            };
            let mut config_attribs = vec![
                EGL_SURFACE_TYPE,
                surface_bit as i32,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_BIT as i32,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                // 不约束 alpha：X11 root visual 通常是 24 位无 alpha，
                // 强制 EGL_ALPHA_SIZE=8 会与 NATIVE_VISUAL_ID 冲突，选不到 config。
            ];
            if let Some(v) = visual_id {
                config_attribs.push(EGL_NATIVE_VISUAL_ID);
                config_attribs.push(v as i32);
            }
            config_attribs.push(EGL_NONE);
            let mut config = std::ptr::null_mut();
            let mut num_config = 0;
            if eglChooseConfig(
                display,
                config_attribs.as_ptr(),
                &mut config,
                1,
                &mut num_config,
            ) != EGL_TRUE
                || num_config == 0
                || config.is_null()
            {
                eglTerminate(display);
                XCloseDisplay(x11_display);
                return Err(egl_err("eglChooseConfig"));
            }

            let surface = match native_window {
                Some(wid) => {
                    eglCreateWindowSurface(display, config, wid as usize, [EGL_NONE].as_ptr())
                }
                None => eglCreatePbufferSurface(
                    display,
                    config,
                    [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE].as_ptr(),
                ),
            };
            if surface.is_null() {
                eglTerminate(display);
                XCloseDisplay(x11_display);
                return Err(egl_err("eglCreateSurface"));
            }

            // 不指定版本：legacy context 兼容 mpv render_gl.h 的最低要求。
            let context =
                eglCreateContext(display, config, std::ptr::null_mut(), [EGL_NONE].as_ptr());
            if context.is_null() {
                eglDestroySurface(display, surface);
                eglTerminate(display);
                XCloseDisplay(x11_display);
                return Err(egl_err("eglCreateContext"));
            }
            if eglMakeCurrent(display, surface, surface, context) != EGL_TRUE {
                eglDestroyContext(display, context);
                eglDestroySurface(display, surface);
                eglTerminate(display);
                XCloseDisplay(x11_display);
                return Err(egl_err("eglMakeCurrent"));
            }

            let loaded = load_gl_procs().map(|(bind_fbo, read_pixels, get_error)| Self {
                x11_display,
                display,
                context,
                surface,
                bind_fbo,
                read_pixels,
                get_error,
                present_failed: false,
                _not_send_sync: PhantomData,
            });
            match loaded {
                Ok(gl) => Ok(gl),
                Err(e) => {
                    eglDestroyContext(display, context);
                    eglDestroySurface(display, surface);
                    eglTerminate(display);
                    XCloseDisplay(x11_display);
                    Err(e)
                }
            }
        }
    }

    fn surface_size(&self) -> Result<(i32, i32), RenderError> {
        let mut w = 0;
        let mut h = 0;
        let ok = unsafe {
            eglQuerySurface(self.display, self.surface, EGL_WIDTH, &mut w) == EGL_TRUE
                && eglQuerySurface(self.display, self.surface, EGL_HEIGHT, &mut h) == EGL_TRUE
        };
        if !ok || w <= 0 || h <= 0 {
            return Err(RenderError::HostGlUnavailable(format!(
                "eglQuerySurface 失败（{w}x{h}）"
            )));
        }
        Ok((w, h))
    }
}

impl GlBindings for EglGl {
    fn context_available(&self) -> bool {
        !self.display.is_null() && !self.context.is_null() && !self.surface.is_null()
    }

    fn framebuffer_size(&self) -> Option<(i32, i32)> {
        self.surface_size().ok()
    }

    fn ensure_fbo(&mut self, _w: i32, _h: i32) -> Result<i32, RenderError> {
        if !self.context_available() {
            return Err(RenderError::HostGlUnavailable("EGL 上下文未创建".into()));
        }
        // 直接画 EGL window surface 的默认 framebuffer。
        unsafe { (self.bind_fbo)(GL_FRAMEBUFFER, 0) };
        Ok(0)
    }

    fn read_back_sparse(&self) -> Result<FrameTicket, RenderError> {
        let (w, h) = self.surface_size()?;
        unsafe { (self.bind_fbo)(GL_FRAMEBUFFER, 0) };
        // 64×36 网格，遇到第一个非黑像素就返回 true。全黑说明 mpv 还没出帧，
        // 返回 false 让 wait_first_pixels 继续等，而不是把「回读成功」当「有画面」。
        let mut pixel = [0u8; 4];
        for gy in 0..36 {
            for gx in 0..64 {
                let x = ((gx * w) / 64).min(w - 1);
                let y = ((gy * h) / 36).min(h - 1);
                unsafe {
                    (self.read_pixels)(
                        x,
                        y,
                        1,
                        1,
                        GL_RGBA,
                        GL_UNSIGNED_BYTE,
                        pixel.as_mut_ptr().cast(),
                    );
                }
                let err = unsafe { (self.get_error)() };
                if err != GL_NO_ERROR {
                    return Err(RenderError::HostGlUnavailable(format!(
                        "glReadPixels 失败：GL error 0x{err:x}"
                    )));
                }
                if pixel[..3].iter().copied().max().unwrap_or(0) > 16 {
                    return Ok(FrameTicket {
                        width: w,
                        height: h,
                        pixels_read_back: true,
                    });
                }
            }
        }
        Ok(FrameTicket {
            width: w,
            height: h,
            pixels_read_back: false,
        })
    }

    fn present(&mut self) {
        if self.context_available() {
            let rc = unsafe { eglSwapBuffers(self.display, self.surface) };
            if rc != EGL_TRUE && !self.present_failed {
                let code = unsafe { eglGetError() };
                crate::elog!("[fluxhub] eglSwapBuffers 失败：EGL error 0x{code:x}");
                self.present_failed = true;
            }
        }
    }

    fn destroy(&mut self) {
        self.destroy_inner();
    }
}

impl EglGl {
    fn destroy_inner(&mut self) {
        unsafe {
            if !self.context.is_null() {
                eglMakeCurrent(
                    self.display,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                eglDestroyContext(self.display, self.context);
                self.context = std::ptr::null_mut();
            }
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
                self.surface = std::ptr::null_mut();
            }
            if !self.display.is_null() {
                eglTerminate(self.display);
                self.display = std::ptr::null_mut();
            }
            // mpv render context 已先于 EglGl 销毁，X11 Display 可安全关闭。
            if !self.x11_display.is_null() {
                XCloseDisplay(self.x11_display);
                self.x11_display = std::ptr::null_mut();
            }
        }
    }
}

impl Drop for EglGl {
    fn drop(&mut self) {
        self.destroy_inner();
    }
}

fn egl_err(op: &str) -> RenderError {
    let code = unsafe { eglGetError() };
    if code == EGL_SUCCESS as i32 {
        // 调用返回失败但错误队列是空的：通常是参数无效（display/surface/context
        // 为空、或不属于当前线程），而不是「成功」。把 0x3000 当错误码打印出去
        // 只会让人以为 EGL 报了个成功值，排障时等于没信息。
        return RenderError::HostGlUnavailable(format!(
            "{op} 返回失败，但 EGL 未给出错误码（display/surface/context 可能无效或不在本线程）"
        ));
    }
    RenderError::HostGlUnavailable(format!("{op} 失败：EGL error 0x{code:x}"))
}

fn load_gl_procs() -> Result<(BindFramebuffer, ReadPixels, GetError), RenderError> {
    // 具体 transmute：泛型 T 没有固定大小，Rust 不允许直接 transmute。
    Ok((
        unsafe {
            std::mem::transmute::<*mut c_void, BindFramebuffer>(proc_addr(b"glBindFramebuffer")?)
        },
        unsafe { std::mem::transmute::<*mut c_void, ReadPixels>(proc_addr(b"glReadPixels")?) },
        unsafe { std::mem::transmute::<*mut c_void, GetError>(proc_addr(b"glGetError")?) },
    ))
}

fn proc_addr(name: &[u8]) -> Result<*mut c_void, RenderError> {
    let cname = std::ffi::CString::new(name)
        .map_err(|_| RenderError::HostGlUnavailable("GL 过程名含 NUL".into()))?;
    let p = unsafe { eglGetProcAddress(cname.as_ptr()) };
    if p.is_null() {
        return Err(RenderError::HostGlUnavailable(format!(
            "{} 未导出",
            String::from_utf8_lossy(name)
        )));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_params_has_no_dangling_user_context() {
        // ctx 传 NULL：回调只用 eglGetProcAddress，不 dereference ctx，
        // 因此调用方栈上的 EglGl 移动/销毁都不会让 mpv 的 ctx 悬垂。
        let p = init_params();
        assert!(p.get_proc_address.is_some());
        assert!(p.get_proc_address_ctx.is_null());
        assert!(p.extra_exts.is_null());
    }

    #[test]
    #[ignore = "需要真实 EGL/GL；本机无 /dev/dri，GPU 机器上 cargo test -- --ignored"]
    fn real_egl_probe_creates_context() {
        let mut gl = EglGl::for_probe().expect("EGL pbuffer 上下文应能创建");
        assert!(gl.context_available());
        assert_eq!(
            gl.framebuffer_size(),
            Some((1, 1)),
            "pbuffer 的真实 drawable 尺寸"
        );
        assert_eq!(
            gl.ensure_fbo(16, 16).unwrap(),
            0,
            "生产后端使用默认 framebuffer"
        );
    }

    #[test]
    #[ignore = "需要真实 EGL/GL；验证 get_proc_address 能取到 mpv 所需的核心符号"]
    fn real_egl_get_proc_address_resolves_core_symbols() {
        let mut gl = EglGl::for_probe().expect("EGL pbuffer 上下文应能创建");
        assert!(gl.context_available());
        for name in [
            b"glBindFramebuffer\0".as_slice(),
            b"glReadPixels\0".as_slice(),
            b"glGetError\0".as_slice(),
        ] {
            let p = unsafe { egl_get_proc_address(std::ptr::null_mut(), name.as_ptr().cast()) };
            assert!(!p.is_null(), "{} 未导出", String::from_utf8_lossy(name));
        }
        gl.destroy();
        assert!(!gl.context_available());
    }
}
