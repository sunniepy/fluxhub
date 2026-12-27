//! libmpv 安全封装：句柄独占、字符串生命周期闭合、Drop 必销毁。
//!
//! 只暴露壳体需要的动作：设选项 → 初始化 → 观测属性 → 命令 → 读属性 → 等事件。
//! 不做播放列表/轨道管理等上层逻辑（那些属 player 核心插件）。
use super::ffi;
use super::EngineError;
use std::ffi::{CStr, CString};
use std::marker::PhantomData;
use std::os::raw::c_void;
use std::ptr;

/// mpv 句柄。`!Send + !Sync`：mpv 要求同一句柄的事件循环单线程消费，
/// 跨线程共享是最常见的踩坑点，用类型系统直接禁掉。
pub struct Mpv {
    ctx: *mut ffi::MpvHandle,
    _not_send_sync: PhantomData<*mut ()>,
}

/// 一次事件的轻量视图（不持有 mpv 内部指针的生存期）。
#[derive(Debug, Clone, PartialEq)]
pub enum MpvEvent {
    None,
    Shutdown,
    FileLoaded,
    PlaybackRestart,
    VideoReconfig,
    EndFile { reason: i32 },
    PropertyChange { name: String, has_value: bool },
    Other(i32),
}

impl Mpv {
    /// 创建并初始化。`wid` 必须在 initialize 之前设置，否则 vo 不会嵌入。
    pub fn new(wid: Option<u64>, opts: &[(&str, &str)]) -> Result<Self, EngineError> {
        // mpv_create 在非 C 的 LC_NUMERIC 下直接返回 null（zh_CN.UTF-8 中文桌面必踩）。
        // 这是 mpv 的硬约束，与我们的代码无关，但锅会记在「播放器起不来」上。
        ffi::ensure_c_numeric_locale();
        // SAFETY: mpv_create 失败返回 null，已判空。
        let ctx = unsafe { ffi::mpv_create() };
        if ctx.is_null() {
            return Err(EngineError::MpvInit("mpv_create returned null".into()));
        }
        let this = Self {
            ctx,
            _not_send_sync: PhantomData,
        };
        if let Some(w) = wid {
            this.set_option_i64("wid", w as i64)?;
        }
        for (k, v) in opts {
            this.set_option_string(k, v)?;
        }
        // SAFETY: ctx 有效且未初始化（只调用一次）。
        let rc = unsafe { ffi::mpv_initialize(this.ctx) };
        if rc < 0 {
            return Err(EngineError::MpvInit(this.err(rc)));
        }
        Ok(this)
    }

    /// 运行时 client API 版本（高 16 位 major / 低 16 位 minor）。
    pub fn api_version() -> u64 {
        // SAFETY: 无参数、无副作用。
        unsafe { ffi::mpv_client_api_version() }
    }

    /// 裸 mpv 句柄，供 render API 主路径创建 render context。
    /// `pub(crate)` 而非 `pub`：句柄所有权仍归本类型，调用方不得 free，
    /// 只能只读地传给 `mpv_render_context_create`（它内部持有弱引用）。
    pub(crate) fn as_ptr(&self) -> *mut ffi::MpvHandle {
        self.ctx
    }

    fn err(&self, rc: i32) -> String {
        // SAFETY: mpv_error_string 对任意 int 返回静态字符串。
        let p = unsafe { ffi::mpv_error_string(rc) };
        if p.is_null() {
            return format!("mpv error {rc}");
        }
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    fn cstr(s: &str) -> Result<CString, EngineError> {
        CString::new(s).map_err(|_| EngineError::MpvInit(format!("interior NUL in {s:?}")))
    }

    pub fn set_option_string(&self, name: &str, value: &str) -> Result<(), EngineError> {
        let (n, v) = (Self::cstr(name)?, Self::cstr(value)?);
        // SAFETY: ctx 有效；两个 CString 在调用期内存活。
        let rc = unsafe { ffi::mpv_set_option_string(self.ctx, n.as_ptr(), v.as_ptr()) };
        if rc < 0 {
            return Err(EngineError::MpvOption {
                name: name.into(),
                reason: self.err(rc),
            });
        }
        Ok(())
    }

    pub fn set_option_i64(&self, name: &str, value: i64) -> Result<(), EngineError> {
        let n = Self::cstr(name)?;
        let mut v = value;
        // SAFETY: format=INT64 时 data 必须是 *mut i64（mpv 只读）。
        let rc = unsafe {
            ffi::mpv_set_option(
                self.ctx,
                n.as_ptr(),
                ffi::MPV_FORMAT_INT64,
                &mut v as *mut i64 as *mut c_void,
            )
        };
        if rc < 0 {
            return Err(EngineError::MpvOption {
                name: name.into(),
                reason: self.err(rc),
            });
        }
        Ok(())
    }

    pub fn set_property_string(&self, name: &str, value: &str) -> Result<(), EngineError> {
        let (n, v) = (Self::cstr(name)?, Self::cstr(value)?);
        // SAFETY: 同上。
        let rc = unsafe { ffi::mpv_set_property_string(self.ctx, n.as_ptr(), v.as_ptr()) };
        if rc < 0 {
            return Err(EngineError::MpvProp {
                name: name.into(),
                reason: self.err(rc),
            });
        }
        Ok(())
    }

    /// 读字符串属性；不存在/暂无值返回 None（不是错误）。
    pub fn get_property(&self, name: &str) -> Option<String> {
        let n = Self::cstr(name).ok()?;
        // SAFETY: 返回堆分配字符串，必须 mpv_free。
        let p = unsafe { ffi::mpv_get_property_string(self.ctx, n.as_ptr()) };
        if p.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        // SAFETY: p 由 mpv 分配，此处释放一次。
        unsafe { ffi::mpv_free(p as *mut c_void) };
        Some(s)
    }

    /// 执行命令（mpv 命令字符串语法，如 `loadfile "a.mp4"`）。
    pub fn command(&self, cmd: &str) -> Result<(), EngineError> {
        let c = Self::cstr(cmd)?;
        // SAFETY: ctx 有效、c 存活。
        let rc = unsafe { ffi::mpv_command_string(self.ctx, c.as_ptr()) };
        if rc < 0 {
            return Err(EngineError::MpvCommand {
                cmd: cmd.into(),
                reason: self.err(rc),
            });
        }
        Ok(())
    }

    /// 观测字符串属性（后续以 PROPERTY_CHANGE 事件到达）。
    pub fn observe_string(&self, name: &str) -> Result<(), EngineError> {
        let n = Self::cstr(name)?;
        // SAFETY: format=STRING，reply_userdata 用于区分但本封装只用 name。
        let rc =
            unsafe { ffi::mpv_observe_property(self.ctx, 0, n.as_ptr(), ffi::MPV_FORMAT_STRING) };
        if rc < 0 {
            return Err(EngineError::MpvProp {
                name: name.into(),
                reason: self.err(rc),
            });
        }
        Ok(())
    }

    /// 等一个事件，`timeout_secs` 为 0 时非阻塞轮询。
    pub fn wait_event(&self, timeout_secs: f64) -> MpvEvent {
        // SAFETY: ctx 有效；返回指针由 mpv 拥有，只在本次调用后读取。
        let ev = unsafe { ffi::mpv_wait_event(self.ctx, timeout_secs) };
        if ev.is_null() {
            return MpvEvent::None;
        }
        let ev = unsafe { &*ev };
        match ev.event_id {
            ffi::MPV_EVENT_NONE => MpvEvent::None,
            ffi::MPV_EVENT_SHUTDOWN => MpvEvent::Shutdown,
            ffi::MPV_EVENT_FILE_LOADED => MpvEvent::FileLoaded,
            ffi::MPV_EVENT_PLAYBACK_RESTART => MpvEvent::PlaybackRestart,
            ffi::MPV_EVENT_VIDEO_RECONFIG => MpvEvent::VideoReconfig,
            ffi::MPV_EVENT_END_FILE => MpvEvent::EndFile { reason: ev.error },
            ffi::MPV_EVENT_PROPERTY_CHANGE => {
                if ev.data.is_null() {
                    return MpvEvent::PropertyChange {
                        name: String::new(),
                        has_value: false,
                    };
                }
                let prop = unsafe { &*(ev.data as *const ffi::MpvEventProperty) };
                let name = if prop.name.is_null() {
                    String::new()
                } else {
                    unsafe { CStr::from_ptr(prop.name) }
                        .to_string_lossy()
                        .into_owned()
                };
                MpvEvent::PropertyChange {
                    name,
                    has_value: prop.format != ffi::MPV_FORMAT_NONE && !prop.data.is_null(),
                }
            }
            other => MpvEvent::Other(other),
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            // SAFETY: ctx 由 mpv_create 得到、只销毁一次；terminate 会先阻塞到 vo 退出。
            unsafe { ffi::mpv_terminate_destroy(self.ctx) };
            self.ctx = ptr::null_mut();
        }
    }
}
