//! 最小 libmpv FFI（S2-D）。
//!
//! 为什么不直接用 `libmpv2` crate：它依赖 `libmpv2-sys` 的预生成绑定与系统头文件，
//! 本机只有运行时 `libmpv.so.1`（libmpv 1.107.0 / mpv 0.32，实测
//! `mpv_client_api_version() = 1.107`），头文件缺失，且高版本绑定会引用本机
//! 不存在的符号。这里只声明我们真正调用、且已用 `nm -D` 核实存在的 13 个函数。
//!
//! 安全边界：全部 `unsafe`，只在 `mpv.rs` 的安全封装里使用；封装保证
//! ①句柄独占（非 Send/Sync）②字符串生命周期在本模块内闭合 ③Drop 必调 terminate。
use std::ffi::{c_char, c_double, c_int, c_void};

/// `mpv_handle` 是不透明类型。
pub type MpvHandle = c_void;

/// `mpv_render_context` 也是不透明类型（render.h）：调用方只持有指针，
/// 不触碰其内部布局，生命周期完全由 create/free 配对管理。
pub type MpvRenderContext = c_void;

/// `mpv_event`（0.32 布局）。
#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

/// `mpv_event_property`（PROPERTY_CHANGE 的 data 指向它）。
/// `format` 与 `data` 在属性无值时为 0 / null（如切台瞬间）。
#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

// ---- mpv_format ----
pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_INT64: c_int = 4;

// ---- mpv_event_id（0.32 数值，见 client.h）----
pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

extern "C" {
    pub fn mpv_client_api_version() -> u64;
    pub fn mpv_create() -> *mut MpvHandle;
    pub fn mpv_initialize(ctx: *mut MpvHandle) -> c_int;
    pub fn mpv_set_option(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    pub fn mpv_set_option_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    pub fn mpv_set_property_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    pub fn mpv_get_property_string(ctx: *mut MpvHandle, name: *const c_char) -> *mut c_char;
    pub fn mpv_free(data: *mut c_void);
    pub fn mpv_command_string(ctx: *mut MpvHandle, args: *const c_char) -> c_int;
    pub fn mpv_observe_property(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        name: *const c_char,
        format: c_int,
    ) -> c_int;
    pub fn mpv_wait_event(ctx: *mut MpvHandle, timeout: c_double) -> *mut MpvEvent;
    pub fn mpv_terminate_destroy(ctx: *mut MpvHandle);
    /// 未 `mpv_initialize` 的句柄必须用 `mpv_destroy` 释放（不能用 terminate）。
    /// render API 能力探测只 set_option、不 initialize，走这条路。
    pub fn mpv_destroy(ctx: *mut MpvHandle);
    pub fn mpv_error_string(code: c_int) -> *const c_char;

    // ---- render API（规格 D4 主路径）----
    // 这 5 个符号经 `nm -D /lib/aarch64-linux-gnu/libmpv.so.1` 逐个核实存在
    // （libmpv 1.107 / mpv 0.32）。ABI 取自 mpv v0.32.0 官方
    // libmpv/render.h 与 render_gl.h，逐字对齐，不依赖本机缺失的头文件。
    //
    // int mpv_render_context_create(mpv_render_context **res, mpv_handle *mpv,
    //                               mpv_render_param *params);
    pub fn mpv_render_context_create(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut super::render_api::RenderParam,
    ) -> c_int;
    // void mpv_render_context_render(mpv_render_context *ctx, mpv_render_param *params);
    pub fn mpv_render_context_render(
        ctx: *mut MpvRenderContext,
        params: *mut super::render_api::RenderParam,
    );
    // void mpv_render_context_report_swap(mpv_render_context *ctx);
    pub fn mpv_render_context_report_swap(ctx: *mut MpvRenderContext);
    // void mpv_render_context_free(mpv_render_context *ctx);
    pub fn mpv_render_context_free(ctx: *mut MpvRenderContext);
    // void mpv_render_context_set_update_callback(
    //     mpv_render_context *ctx, mpv_render_update_fn callback, void *callback_ctx);
    // update_callback 只置标志、不阻塞（实战文红线②），故用 `unsafe extern "C" fn`。
    pub fn mpv_render_context_set_update_callback(
        ctx: *mut MpvRenderContext,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        callback_ctx: *mut c_void,
    );
}

/// 把 `LC_NUMERIC` 设成 `C`，返回是否成功。
///
/// 为什么必须有这一步：libmpv 的 `mpv_create` 在非 C 的 numeric locale 下**直接返回 null**
/// （stderr 只有一行 `Non-C locale detected. This is not supported.`）。
/// 中文用户在麒麟上默认就是 `LANG=zh_CN.UTF-8`，而 `zh_CN.UTF-8` 的 numeric locale
/// 用逗号作小数点，会让 mpv 解析 `--sub-pos=90.5` 之类的数值出错，所以它拒绝启动。
/// 这是一个进程级、幂等的设置：mpv 官方客户端也这么做。
///
/// 只动 `LC_NUMERIC`，不碰 `LC_MESSAGES`/`LC_TIME`，中文界面与时间格式不受影响。
pub fn ensure_c_numeric_locale() -> bool {
    // SAFETY: setlocale 只读写进程全局 locale 表；参数是静态 NUL 结尾字符串，
    // 返回指针不归我们释放（libc 内部静态存储），这里只判空。
    unsafe { !libc::setlocale(libc::LC_NUMERIC, b"C\0".as_ptr() as *const c_char).is_null() }
}

#[cfg(test)]
mod locale_tests {
    use super::*;

    #[test]
    fn numeric_locale_can_be_forced_and_is_idempotent() {
        // 不能断言「之前一定是非 C」——CI 环境可能已经是 C。
        // 只能断言：调用成功，且连续调用不失败（幂等，可以在每个 mpv 创建前无脑调）。
        assert!(
            ensure_c_numeric_locale(),
            "setlocale(LC_NUMERIC, \"C\") 失败"
        );
        assert!(ensure_c_numeric_locale(), "重复调用必须仍成功");
    }
}
