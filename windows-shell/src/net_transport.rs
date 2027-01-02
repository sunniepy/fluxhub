//! 网络出口：`net_transport` **双入口**（master §3.2 硬约束，不可合并）。
//!
//! | 入口 | 函数 | 服务 | 载荷 |
//! | --- | --- | --- | --- |
//! | ① 字节下载 | [`download_bytes`] | EPG 地址导入（`epg_fetch`） | 原始 `Vec<u8>`（保留 gzip `1f 8b` 魔数，交内核解压） |
//! | ② 文本入口 | [`WinHttpTransport`]（`SourceTransport`） | 直播源爬取 / 发现 / 探活 | `HttpResponse{status, body:String}` |
//!
//! 为什么分家：gzip 字节若经 `body:String` 的 UTF-8 转换会破坏 `1f 8b` 魔数，
//! 内核 `epg_import_bytes` 解压失败 → 51zmt 断链。文本入口在读字节后按魔数识别
//! gzip 并在此处解压成文本（限输出上限），**绝不让压缩字节进入 `body:String`**。
//!
//! 两入口共用 WinHTTP 底座（系统 Schannel TLS + 系统代理）与 [`request_once`]
//! （`AUTOMATIC_PROXY`、`REDIRECT_POLICY_NEVER`、超时四元组）。重定向一律手动逐跳
//! （≤5 跳），**每一跳**都过 SSRF 校验（`source_iptv::is_public_url`）——首跳是公网
//! 不能保证后续跳还是公网。字节入口保留 `epg_fetch` 的 `status==200` 才放行与
//! 原始 `Vec<u8>` 返回值（gzip 魔数不破坏），超时四元组 `(6000,10000,10000,20000)`。

use std::ffi::c_void;
use std::io::Read;
use std::time::{Duration, Instant};

use crate::pet_pipe::wide;
use fluxhub::plugins::source_iptv;
use fluxhub::plugins::vodhub;
use fluxhub::seam::source::{
    HttpMethod, HttpRequest, HttpResponse, SourceTransport, TransportError,
};
use serde_json::{json, Value};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, INTERNET_DEFAULT_HTTPS_PORT, INTERNET_DEFAULT_HTTP_PORT,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_CONNECT_TIMEOUT,
    WINHTTP_OPTION_RECEIVE_TIMEOUT, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_OPTION_RESOLVE_TIMEOUT,
    WINHTTP_OPTION_SEND_TIMEOUT, WINHTTP_QUERY_CUSTOM, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
};

/// EPG 字节入口上限：与内核 `epg_import_bytes` 的原始载荷上限同值（32 MiB）。
pub const EPG_MAX_DOWNLOAD: usize = 32 * 1024 * 1024;
/// 爬取文本入口上限（`playlist::from_bytes` 的 16 MiB）。
pub const CRAWL_MAX_TEXT: usize = 16 * 1024 * 1024;
/// 点播源聚合（vodhub）读体上限：真实 Xtream `get_series` 原始响应可达 ~40 MB
/// （gzip 后 ~9.4 MB，2026-12-26 差异报告 #2），16 MiB 爬取上限会误伤；
/// 仅 vodhub 专用传输实例用它，其它爬取入口仍受 [`CRAWL_MAX_TEXT`] 约束。
pub const VODHUB_MAX_TEXT: usize = 56 * 1024 * 1024;
/// 手动跟随重定向的最大跳数（每一跳都重新校验 SSRF）。
const MAX_REDIRECTS: usize = 5;

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// F10 残余：跨线程取消被取消请求时的统一错误串（结果被 watchdog 丢弃，仅归入 `Other`）。
const CANCELLED_ERR: &str = "翻译请求已被截止时间取消（跨线程关闭 WinHTTP 句柄）";

/// F10 残余：应用层 watchdog 到期后的跨线程取消令牌（仅 `post_json_deadline*` 使用）。
///
/// 实测（`net_transport` 单测）：WinHTTP 同步模式下 `WinHttpSetTimeouts` 拦不住
/// `WinHttpSendRequest` / `WinHttpReceiveResponse`，但**另一线程对请求句柄调用
/// `WinHttpCloseHandle`** 能立即打断阻塞中的同步调用（返回 12017 OPERATION_CANCELLED
/// 或 6 INVALID_HANDLE，`WinHttpCloseHandle` 自身 ≤1ms 返回，对端收到 RST）。
/// 状态机保证句柄只被关闭一次：
/// `Idle → Armed(h) → Idle`（工作线程正常关闭）或 `Cancelled`（取消方接管关闭所有权，
/// 工作线程不再触碰/关闭该句柄；之后任何新请求不得再发起）。
struct CancelToken {
    state: std::sync::Mutex<CancelState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelState {
    Idle,
    /// 工作线程已登记当前在途请求句柄（以 `usize` 跨线程共享）。
    Armed(usize),
    /// watchdog 已取消：附带的句柄已由取消方接管关闭；之后不得再发起新请求。
    Cancelled,
}

impl CancelToken {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(CancelState::Idle),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CancelState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 工作线程：登记在途请求句柄。返回 false 表示令牌已取消（放弃本次请求并自行关闭句柄）。
    fn attach(&self, handle: *mut c_void) -> bool {
        let mut st = self.lock();
        match *st {
            CancelState::Cancelled => false,
            _ => {
                *st = CancelState::Armed(handle as usize);
                true
            }
        }
    }

    /// 工作线程：注销登记。返回 true 表示所有权已归取消方（句柄已被/将被取消方关闭，
    /// 工作线程不得再关闭它）；false 表示仍归工作线程关闭。
    fn detach(&self) -> bool {
        let mut st = self.lock();
        if matches!(*st, CancelState::Cancelled) {
            true
        } else {
            *st = CancelState::Idle;
            false
        }
    }

    /// 是否已被取消（工作线程在每个会阻塞或使用句柄的 WinHTTP 调用前检查）。
    fn is_cancelled(&self) -> bool {
        matches!(*self.lock(), CancelState::Cancelled)
    }

    /// 取消并取走已登记的句柄所有权（状态转 `Cancelled`）；`Idle` 也转 `Cancelled` 但不返回句柄。
    fn take_armed(&self) -> Option<*mut c_void> {
        let mut st = self.lock();
        match std::mem::replace(&mut *st, CancelState::Cancelled) {
            CancelState::Armed(h) => Some(h as *mut c_void),
            CancelState::Idle => None,
            CancelState::Cancelled => {
                *st = CancelState::Cancelled;
                None
            }
        }
    }

    /// watchdog：取消在途请求。若句柄已登记则关闭它（跨线程打断阻塞中的同步 WinHTTP 调用），
    /// 返回是否确实关闭了句柄。
    fn cancel(&self) -> bool {
        match self.take_armed() {
            Some(h) => {
                unsafe { WinHttpCloseHandle(h) };
                true
            }
            None => false,
        }
    }
}

/// F10：请求句柄守卫。Drop 时若取消方已接管所有权则不再关闭（避免二次关闭）；
/// 每次调用 WinHTTP 前用 [`RequestGuard::stopped`] 确认未被取消（句柄未被关闭）。
struct RequestGuard<'a> {
    ptr: *mut c_void,
    cancel: Option<&'a CancelToken>,
}

impl RequestGuard<'_> {
    fn stopped(&self) -> bool {
        self.cancel.is_some_and(|c| c.is_cancelled())
    }
}

impl Drop for RequestGuard<'_> {
    fn drop(&mut self) {
        let owner_took = self.cancel.is_some_and(|c| c.detach());
        if !owner_took && !self.ptr.is_null() {
            unsafe { WinHttpCloseHandle(self.ptr) };
        }
    }
}

fn strip_prefix_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    s.get(..p.len())
        .filter(|head| head.eq_ignore_ascii_case(p))
        .map(|_| &s[p.len()..])
}

/// 解析后的目标地址。只收 http/https 绝对地址，路径缺省为 `/`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpUrl {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// 明确拒绝其它 scheme、空主机、非法端口、userinfo 与 IPv6 字面量。
pub fn parse_http_url(raw: &str) -> Result<HttpUrl, String> {
    let s = raw.trim();
    let (secure, rest) = if let Some(r) = strip_prefix_ci(s, "https://") {
        (true, r)
    } else if let Some(r) = strip_prefix_ci(s, "http://") {
        (false, r)
    } else {
        return Err("地址需以 http:// 或 https:// 开头".into());
    };
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err("地址缺少主机名".into());
    }
    if authority.contains('@') {
        return Err("地址不支持 user@host 形式".into());
    }
    if authority.starts_with('[') {
        return Err("地址暂不支持 IPv6 字面量，请用域名或 IPv4".into());
    }
    let default_port = if secure {
        INTERNET_DEFAULT_HTTPS_PORT
    } else {
        INTERNET_DEFAULT_HTTP_PORT
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => {
            let port: u16 = p
                .parse()
                .ok()
                .filter(|v| *v != 0)
                .ok_or_else(|| format!("地址端口不合法：{p}"))?;
            (h, port)
        }
        None => (authority, default_port),
    };
    if host.is_empty() {
        return Err("地址缺少主机名".into());
    }
    if host.chars().any(|c| c.is_whitespace())
        || path.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("地址里不能有空白或控制字符".into());
    }
    let path = if path.is_empty() { "/" } else { path };
    Ok(HttpUrl {
        secure,
        host: host.to_string(),
        port,
        path: path.to_string(),
    })
}

fn win_err(what: &str) -> String {
    let code = unsafe { GetLastError() };
    format!("{what}失败（WinHTTP 错误 {code}）")
}

fn query_status(req: *mut c_void) -> Result<u32, String> {
    let mut status: u32 = 0;
    let mut len: u32 = 4;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(win_err("读取 HTTP 状态码"));
    }
    Ok(status)
}

fn query_location(req: *mut c_void) -> Option<String> {
    let mut len: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_LOCATION,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
        );
    }
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2) + 2];
    let mut len2 = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_LOCATION,
            std::ptr::null(),
            buf.as_mut_ptr() as *mut c_void,
            &mut len2,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let n = (len2 as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    let s = s.trim_matches('\0').trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// 按名字取任意响应头（`WINHTTP_QUERY_CUSTOM`）：`Retry-After` / `Content-Encoding`
/// 等非固定枚举的头都走这里；不存在返回 `None`。
fn query_header(req: *mut c_void, name: &str) -> Option<String> {
    let name_w = wide(name);
    let mut len: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_CUSTOM,
            name_w.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
        );
    }
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2) + 2];
    let mut len2 = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_CUSTOM,
            name_w.as_ptr(),
            buf.as_mut_ptr() as *mut c_void,
            &mut len2,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let n = (len2 as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    let s = s.trim_matches('\0').trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn resolve_redirect(base: &HttpUrl, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let scheme = if base.secure { "https" } else { "http" };
    if let Some(rest) = loc.strip_prefix("//") {
        return format!("{scheme}://{rest}");
    }
    let default_port = (base.secure && base.port == 443) || (!base.secure && base.port == 80);
    let host_port = if default_port {
        base.host.clone()
    } else {
        format!("{}:{}", base.host, base.port)
    };
    if loc.starts_with('/') {
        format!("{scheme}://{host_port}{loc}")
    } else {
        let dir = base.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        format!("{scheme}://{host_port}{dir}/{loc}")
    }
}

/// WinHTTP 超时四元组 `(resolve, connect, send, receive)` ms 的会话级设置。
///
/// 壳体所有 WinHTTP 入口（`request_once_cancellable` / [`stream_get`]）统一走
/// [`set_session_timeouts`] + [`set_request_timeouts`]，不再各写一套超时语义。
unsafe fn set_session_timeouts(session: *mut c_void, timeouts: (i32, i32, i32, i32)) {
    WinHttpSetTimeouts(session, timeouts.0, timeouts.1, timeouts.2, timeouts.3);
}

/// 请求级超时设置：`WinHttpSetTimeouts` 再设一遍 + 四个 `WINHTTP_OPTION_*_TIMEOUT`。
///
/// 批 1.5 实测：`WinHttpSetTimeouts` 只作用于 session 时，receive 超时不会传给
/// `WinHttpReceiveResponse`（慢后端仍等满 2.5s），因此必须在 request handle 上再设一遍。
unsafe fn set_request_timeouts(req: *mut c_void, timeouts: (i32, i32, i32, i32)) {
    WinHttpSetTimeouts(req, timeouts.0, timeouts.1, timeouts.2, timeouts.3);
    for (opt, ms) in [
        (WINHTTP_OPTION_RESOLVE_TIMEOUT, timeouts.0),
        (WINHTTP_OPTION_CONNECT_TIMEOUT, timeouts.1),
        (WINHTTP_OPTION_SEND_TIMEOUT, timeouts.2),
        (WINHTTP_OPTION_RECEIVE_TIMEOUT, timeouts.3),
    ] {
        let ok = WinHttpSetOption(req, opt, &ms as *const i32 as *const c_void, 4);
        let _ = ok;
    }
}

/// 统一重定向语义：禁用 WinHTTP 自动跳转，由调用方手动逐跳（每跳复检 SSRF）。
///
/// 为什么不让 WinHTTP 自动跳：`REDIRECT_POLICY_ALWAYS` 在库内部完成跳转，请求前那次
/// `is_public_url` 只看得到首跳；首跳公网地址回 302 到 `127.0.0.1` / 内网时校验就等于
/// 被绕过（字节入口与文本入口都是手动逐跳 + 每跳复检，流式入口同样对齐）。
unsafe fn disable_auto_redirect(req: *mut c_void) -> Result<(), String> {
    let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    if WinHttpSetOption(
        req,
        WINHTTP_OPTION_REDIRECT_POLICY,
        &policy as *const u32 as *const c_void,
        4,
    ) == 0
    {
        return Err(win_err("设置重定向策略"));
    }
    Ok(())
}

/// 一次请求的原始结果（不跟随重定向）。`retry_after` / `content_encoding` 是
/// 差异报告 #6 / #7 新读的两个响应头：前者给内核做限流冷却（`HttpResponse::headers`），
/// 后者决定 br / zstd 体怎么解（brotli 没有魔数，只能看头）。
struct RawResp {
    status: u32,
    location: Option<String>,
    retry_after: Option<String>,
    content_encoding: Option<String>,
    body: Vec<u8>,
}

/// 一次请求（不跟随重定向）。返回 `(status, location, body)`。
///
/// `timeouts = (resolve, connect, send, receive)`，`headers` 是额外的请求头
/// （`Range` / `User-Agent` 等），`post_body` 为 POST 正文。
#[allow(clippy::too_many_arguments)]
fn request_once(
    u: &HttpUrl,
    user_agent: &str,
    method: HttpMethod,
    headers: &[(String, String)],
    post_body: Option<&str>,
    timeouts: (i32, i32, i32, i32),
    max_bytes: usize,
) -> Result<(u32, Option<String>, Vec<u8>), String> {
    let r = request_once_cancellable(
        u, user_agent, method, headers, post_body, timeouts, max_bytes, None,
    )?;
    Ok((r.status, r.location, r.body))
}

/// 同 [`request_once`]，但保留 `Retry-After` / `Content-Encoding` 两个响应头
/// （源码爬取入口 [`WinHttpTransport::fetch`] 用；EPG / 翻译 / 播报等入口仍走 `request_once`）。
#[allow(clippy::too_many_arguments)]
fn request_once_meta(
    u: &HttpUrl,
    user_agent: &str,
    method: HttpMethod,
    headers: &[(String, String)],
    post_body: Option<&str>,
    timeouts: (i32, i32, i32, i32),
    max_bytes: usize,
) -> Result<RawResp, String> {
    request_once_cancellable(
        u, user_agent, method, headers, post_body, timeouts, max_bytes, None,
    )
}

/// 同 [`request_once`]，但可通过 `cancel` 由另一线程关闭在途请求句柄、
/// 立即打断阻塞中的同步 WinHTTP 调用（F10 残余，配合 `post_json_deadline*` watchdog）。
#[allow(clippy::too_many_arguments)]
fn request_once_cancellable(
    u: &HttpUrl,
    user_agent: &str,
    method: HttpMethod,
    headers: &[(String, String)],
    post_body: Option<&str>,
    timeouts: (i32, i32, i32, i32),
    max_bytes: usize,
    cancel: Option<&CancelToken>,
) -> Result<RawResp, String> {
    let agent = wide(user_agent);
    let host_w = wide(&u.host);
    let verb_s = match method {
        HttpMethod::Get => "GET",
        HttpMethod::Post => "POST",
    };
    let verb = wide(verb_s);
    let path_w = wide(&u.path);
    unsafe {
        if cancel.is_some_and(|c| c.is_cancelled()) {
            return Err(CANCELLED_ERR.into());
        }
        let session = WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if session.is_null() {
            return Err(win_err("打开 WinHTTP 会话"));
        }
        let session = Handle(session);
        set_session_timeouts(session.0, timeouts);

        let connect = WinHttpConnect(session.0, host_w.as_ptr(), u.port, 0);
        if connect.is_null() {
            return Err(win_err("连接主机"));
        }
        let connect = Handle(connect);

        let flags = if u.secure { WINHTTP_FLAG_SECURE } else { 0 };
        let req_raw = WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            flags,
        );
        if req_raw.is_null() {
            return Err(win_err("创建请求"));
        }
        if let Some(tok) = cancel {
            if !tok.attach(req_raw) {
                // watchdog 已先到期（令牌已 Cancelled）：自行关闭句柄，不再发起请求。
                WinHttpCloseHandle(req_raw);
                return Err(CANCELLED_ERR.into());
            }
        }
        // 句柄所有权守卫：正常路径由本线程关闭；被取消时由 watchdog 线程关闭（Drop 不再二次关闭）。
        let req = RequestGuard {
            ptr: req_raw,
            cancel,
        };
        if req.stopped() {
            return Err(CANCELLED_ERR.into());
        }
        set_request_timeouts(req.ptr, timeouts);
        // 手动跟随重定向：每一跳都能重新做 SSRF 校验（先禁用 WinHTTP 自动跳转）。
        disable_auto_redirect(req.ptr)?;

        for (k, v) in headers {
            let hdr = wide(&format!("{k}: {v}"));
            // WINHTTP_ADDREQ_FLAG_ADD (0x20000000) | WINHTTP_ADDREQ_FLAG_REPLACE (0x80000000)
            WinHttpAddRequestHeaders(req.ptr, hdr.as_ptr(), u32::MAX, 0xa000_0000);
        }

        if req.stopped() {
            return Err(CANCELLED_ERR.into());
        }
        match post_body {
            Some(body) => {
                if WinHttpSendRequest(
                    req.ptr,
                    std::ptr::null(),
                    0,
                    body.as_ptr() as *const c_void,
                    body.len() as u32,
                    body.len() as u32,
                    0,
                ) == 0
                {
                    return Err(win_err("发送请求"));
                }
            }
            None => {
                if WinHttpSendRequest(req.ptr, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) == 0
                {
                    return Err(win_err("发送请求"));
                }
            }
        }
        if req.stopped() {
            return Err(CANCELLED_ERR.into());
        }
        if WinHttpReceiveResponse(req.ptr, std::ptr::null_mut()) == 0 {
            return Err(if req.stopped() {
                CANCELLED_ERR.into()
            } else {
                win_err("接收响应")
            });
        }
        if req.stopped() {
            return Err(CANCELLED_ERR.into());
        }

        let status = query_status(req.ptr)?;
        if req.stopped() {
            return Err(CANCELLED_ERR.into());
        }
        let location = query_location(req.ptr);
        // 差异报告 #6 / #7：限流冷却与压缩解码要用的两个响应头（没有就 None）。
        let retry_after = query_header(req.ptr, "Retry-After");
        let content_encoding = query_header(req.ptr, "Content-Encoding");

        let mut out: Vec<u8> = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            if req.stopped() {
                return Err(CANCELLED_ERR.into());
            }
            let mut got: u32 = 0;
            if WinHttpReadData(
                req.ptr,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut got,
            ) == 0
            {
                return Err(if req.stopped() {
                    CANCELLED_ERR.into()
                } else {
                    win_err("读取响应数据")
                });
            }
            if got == 0 {
                break;
            }
            if out.len() + got as usize > max_bytes {
                return Err(format!("响应超过 {} MiB 上限", max_bytes / (1024 * 1024)));
            }
            out.extend_from_slice(&buf[..got as usize]);
        }
        Ok(RawResp {
            status,
            location,
            retry_after,
            content_encoding,
            body: out,
        })
    }
}

// ---------------------------------------------------------------------------
// 入口 ①：EPG 字节下载（手动逐跳重定向，每跳复检 SSRF）
// ---------------------------------------------------------------------------

/// 手动逐跳重定向（≤5 跳），**每一跳**先过 SSRF 校验再发请求，返回最终 200 的原始字节。
///
/// 为什么不让 WinHTTP 自动跳：`REDIRECT_POLICY_ALWAYS` 在库内部完成跳转，请求前那次
/// `is_public_url` 只看得到首跳；首跳公网地址回 302 到 `127.0.0.1` / 内网时校验就等于
/// 被绕过（同文件文本入口本就是手动逐跳 + 每跳复检，这里对齐它）。
/// 抽成纯函数（`fetch_once` 注入）是为了把「公网 → 302 内网」这条路径变成可离线单测的用例。
/// 逐跳抓取：私网准入交给调用方——EPG/爬取走 `download_bytes`（`false` 保持 SSRF 底线），
/// 用户自己填写的订阅地址可传 `true`（局域网 IPTV 源）。
fn fetch_following_with<F>(url: &str, allow_private: bool, mut fetch_once: F) -> Result<Vec<u8>, String>
where
    F: FnMut(&HttpUrl) -> Result<(u32, Option<String>, Vec<u8>), String>,
{
    let mut current = url.to_string();
    for hop in 0..=MAX_REDIRECTS {
        source_iptv::is_public_url(&current, allow_private)?;
        let u = parse_http_url(&current)?;
        let (status, location, body) = fetch_once(&u)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECTS {
                return Err("重定向次数过多".into());
            }
            let Some(loc) = location else {
                return Err(format!("HTTP {status} 缺少 Location"));
            };
            current = resolve_redirect(&u, &loc);
            continue;
        }
        if status != 200 {
            return Err(format!("地址返回 HTTP {status}（需要 200）"));
        }
        return Ok(body);
    }
    Err("重定向次数过多".into())
}

/// EPG 地址导入用：同步 GET 下载（手动逐跳、每跳复检 SSRF、≤5 跳）→ 原始字节。
///
/// 保留 `epg_fetch::download` 的既有行为：`AUTOMATIC_PROXY`、超时
/// `(6000,10000,10000,20000)`、`status==200` 才放行、返回 `Vec<u8>`（gzip 魔数不破坏）。
pub fn download_bytes(url: &str, user_agent: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    download_bytes_with(url, user_agent, max_bytes, false)
}

/// 与 [`download_bytes`] 同实现，允许调用方放行私网地址（用户自己填写的播放列表订阅地址）。
pub fn download_bytes_with(
    url: &str,
    user_agent: &str,
    max_bytes: usize,
    allow_private: bool,
) -> Result<Vec<u8>, String> {
    fetch_following_with(url, allow_private, |u| {
        request_once(
            u,
            user_agent,
            HttpMethod::Get,
            &[],
            None,
            (6000, 10000, 10000, 20000),
            max_bytes,
        )
    })
}

// ---------------------------------------------------------------------------
// 入口 ③：原始字节流式 GET（直链下载 `download.rs` 专用）
// ---------------------------------------------------------------------------

/// [`stream_get`] 的暂停/取消动作（由调用方 `poll` 回调返回）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamAction {
    Pause,
    Cancel,
}

/// [`stream_get`] 的最终响应头（重定向已由传输层逐跳处理完）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamHead {
    pub status: u32,
    /// 响应 `Content-Length`；chunked 或缺失时为 `None`。
    pub content_length: Option<u64>,
    /// 响应 `Content-Range` 原始值（206/416 解析留给调用方）。
    pub content_range: Option<String>,
}

/// [`stream_get`] 的响应头处理结果（`on_head` 回调返回）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadAction {
    /// 继续读取响应体，逐块交给 `on_chunk`。
    Read,
    /// 响应头已足够判定结束（如 416 续传范围已满），不读体直接按成功结束。
    Done,
}

/// [`stream_get`] 成功结束的方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamOutcome {
    /// 响应体已读至 EOF。
    BodyEof,
    /// `on_head` 返回 [`HeadAction::Done`]，未读取响应体。
    HeadDone,
}

/// [`stream_get`] 的停止/失败原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamError {
    /// 调用方 `poll` 主动暂停/取消（不是故障）。
    Stopped(StreamAction),
    /// 传输层失败（WinHTTP/SSRF/重定向）或调用方回调报错。
    Failed(String),
}

/// 原始字节流式 GET（直链下载专用，入口 ③）。
///
/// 与入口 ①② 共用同一套 WinHTTP 底座语义：`AUTOMATIC_PROXY`、会话+请求级超时四元组
/// （[`set_session_timeouts`] + [`set_request_timeouts`]）、`REDIRECT_POLICY_NEVER` +
/// 手动逐跳（≤[`MAX_REDIRECTS`] 跳，每跳复检 `is_public_url(current, allow_private)`）、
/// 系统 Schannel TLS。但它既不像 `download_bytes` 全量缓冲进 `Vec<u8>`，也不像文本入口
/// 走 `body:String`/`decode_body`：响应体按块原样交给 `on_chunk`（调用方直接写盘），
/// **不解压、不设总量上限、二进制安全**；也不发 `Accept-Encoding`（协商压缩会改落盘字节并
/// 破坏 Range 偏移）。
///
/// - `poll`：每次发起请求前、每块 `WinHttpReadData` 前调用；返回 `Some` 即停止（暂停/取消
///   由调用方决定，保留已落盘内容）；
/// - `on_head`：非重定向响应头到达时调用；`Ok(Read)` 读体、`Ok(Done)` 不读体按成功结束、
///   `Err(文案)` 直接失败（调用方的状态码分流与错误文案原样保留）；
/// - `on_chunk`：每块原始字节；`Err(文案)` 中止（如写盘失败）。
///
/// 直链允许私网（局域网 NAS），由调用方传 `allow_private=true`；EPG / 爬取入口保持各自
/// 既有策略，不要拿本入口替代它们（master §3.2 双入口载荷语义不可合并）。
pub fn stream_get<P, H, C>(
    url: &str,
    user_agent: &str,
    allow_private: bool,
    headers: &[(String, String)],
    timeouts: (i32, i32, i32, i32),
    mut poll: P,
    mut on_head: H,
    mut on_chunk: C,
) -> Result<StreamOutcome, StreamError>
where
    P: FnMut() -> Option<StreamAction>,
    H: FnMut(&StreamHead) -> Result<HeadAction, String>,
    C: FnMut(&[u8]) -> Result<(), String>,
{
    let mut current = url.to_string();
    for hop in 0..=MAX_REDIRECTS {
        if let Some(action) = poll() {
            return Err(StreamError::Stopped(action));
        }
        source_iptv::is_public_url(&current, allow_private).map_err(StreamError::Failed)?;
        let u = parse_http_url(&current).map_err(StreamError::Failed)?;
        let agent = wide(user_agent);
        let host_w = wide(&u.host);
        let path_w = wide(&u.path);
        let verb = wide("GET");
        unsafe {
            let session = WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            );
            if session.is_null() {
                return Err(StreamError::Failed(win_err("打开 WinHTTP 会话")));
            }
            let session = Handle(session);
            set_session_timeouts(session.0, timeouts);

            let connect = WinHttpConnect(session.0, host_w.as_ptr(), u.port, 0);
            if connect.is_null() {
                return Err(StreamError::Failed(win_err("连接主机")));
            }
            let connect = Handle(connect);

            let flags = if u.secure { WINHTTP_FLAG_SECURE } else { 0 };
            let req = WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                flags,
            );
            if req.is_null() {
                return Err(StreamError::Failed(win_err("创建请求")));
            }
            let req = Handle(req);
            set_request_timeouts(req.0, timeouts);
            disable_auto_redirect(req.0).map_err(StreamError::Failed)?;

            for (k, v) in headers {
                let hdr = wide(&format!("{k}: {v}"));
                WinHttpAddRequestHeaders(req.0, hdr.as_ptr(), u32::MAX, 0xa000_0000);
            }
            if WinHttpSendRequest(req.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) == 0 {
                return Err(StreamError::Failed(win_err("发送请求")));
            }
            if WinHttpReceiveResponse(req.0, std::ptr::null_mut()) == 0 {
                return Err(StreamError::Failed(win_err("接收响应")));
            }
            let status = query_status(req.0).map_err(StreamError::Failed)?;
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let Some(loc) = query_location(req.0) else {
                    return Err(StreamError::Failed(format!("HTTP {status} 缺少 Location")));
                };
                if hop == MAX_REDIRECTS {
                    return Err(StreamError::Failed("重定向次数过多".into()));
                }
                current = resolve_redirect(&u, &loc);
                continue;
            }
            let head = StreamHead {
                status,
                content_length: query_header(req.0, "Content-Length")
                    .and_then(|v| v.parse::<u64>().ok()),
                content_range: query_header(req.0, "Content-Range"),
            };
            match on_head(&head).map_err(StreamError::Failed)? {
                HeadAction::Done => return Ok(StreamOutcome::HeadDone),
                HeadAction::Read => {}
            }
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                if let Some(action) = poll() {
                    return Err(StreamError::Stopped(action));
                }
                let mut got: u32 = 0;
                if WinHttpReadData(
                    req.0,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    &mut got,
                ) == 0
                {
                    return Err(StreamError::Failed(win_err("读取响应数据")));
                }
                if got == 0 {
                    break;
                }
                on_chunk(&buf[..got as usize]).map_err(StreamError::Failed)?;
            }
            return Ok(StreamOutcome::BodyEof);
        }
    }
    Err(StreamError::Failed("重定向次数过多".into()))
}

/// 通用 JSON POST（在线翻译等用户显式配置的端点用）。
///
/// - 只接受 http/https；`allow_private=false` 时逐跳过 SSRF 公网校验（与爬取同一把尺）；
/// - 手动跟随 ≤5 跳重定向（307/308 保留 POST，301/302/303 按浏览器语义转 GET）；
/// - 只返回 2xx 的响应正文（UTF-8 宽松解码），非 2xx 带回状态码与正文前 200 字；
/// - 同步阻塞，调用方在 Tauri async command 的工作线程上跑，不占 UI 线程。
/// 在线翻译等「可配超时」请求的默认 WinHTTP 超时四元组 `(resolve, connect, send, receive)` ms。
/// 与历史 `post_json` 行为逐字一致，改这个值会同时影响默认路径。
pub const DEFAULT_JSON_TIMEOUTS: (i32, i32, i32, i32) = (6000, 8000, 8000, 20000);

/// 结构化 HTTP 错误：调度层要按类型决定「重试 / 立即熔断 / 换通道」，字符串做不到。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// 连接被拒 / DNS 失败 / SSRF 拦截 / URL 不合法（F7：本机连接被拒约 2.0s 才失败，须立即熔断）
    Connect(String),
    /// WinHTTP 12002 超时（F3：偶发长停顿，唯一值得重试的错误类型）
    Timeout(String),
    /// F13：在途 watchdog 已达上限，本地资源饱和而非后端故障（不重试、不计熔断）
    Busy(String),
    /// 非 2xx 响应（429 计入熔断、5xx 直接换通道）
    Http { status: u32, body: String },
    /// 其余（重定向异常、响应超上限等）
    Other(String),
}

impl HttpError {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_retryable(&self) -> bool {
        matches!(self, HttpError::Timeout(_))
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn status(&self) -> Option<u32> {
        match self {
            HttpError::Http { status, .. } => Some(*status),
            _ => None,
        }
    }
    /// D7 / F16：`Busy` 携带的任务归属，供 `translation_status` / 单测归因。
    /// 老格式消息（无 `task=`）返回 `None`，调用方按 `mt` 兜底。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn busy_task(&self) -> Option<&str> {
        match self {
            HttpError::Busy(m) => m
                .rsplit_once("task=")
                .map(|(_, t)| t.trim_end_matches(['）', ')', ' '])),
            _ => None,
        }
    }
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Connect(m) => write!(f, "{m}"),
            HttpError::Timeout(m) => write!(f, "{m}"),
            HttpError::Busy(m) => write!(f, "{m}"),
            HttpError::Http { status, body } => {
                if body.is_empty() {
                    write!(f, "HTTP {status}")
                } else {
                    write!(f, "HTTP {status}：{body}")
                }
            }
            HttpError::Other(m) => write!(f, "{m}"),
        }
    }
}

/// 把 `request_once` 的 WinHTTP 错误串归类。错误码见 `win_err`：`…失败（WinHTTP 错误 12002）`。
fn classify_http_error(raw: String) -> HttpError {
    let code = raw
        .rsplit_once("WinHTTP 错误 ")
        .and_then(|(_, tail)| tail.trim_end_matches(['）', ')']).parse::<u32>().ok());
    match code {
        Some(12002) => HttpError::Timeout(raw),
        // 12004 内部错误 / 12007 名称未解析 / 12029 无法连接 / 12030 连接中断
        Some(12007 | 12029 | 12030 | 12004) => HttpError::Connect(raw),
        _ => HttpError::Other(raw),
    }
}

/// 通用 JSON POST（在线翻译等用户显式配置的端点用），沿用历史默认超时。
///
/// - 只接受 http/https；`allow_private=false` 时逐跳过 SSRF 公网校验（与爬取同一把尺）；
/// - 手动跟随 ≤5 跳重定向（307/308 保留 POST，301/302/303 按浏览器语义转 GET）；
/// - 只返回 2xx 的响应正文（UTF-8 宽松解码），非 2xx 带回状态码与正文前 200 字；
/// - 同步阻塞，调用方在 Tauri async command 的工作线程上跑，不占 UI 线程。
#[allow(dead_code)] // 批 1.5 后默认路径走 post_json_deadline；保留兼容入口供其它命令直接调用
pub fn post_json(
    url: &str,
    bearer: Option<&str>,
    body: Option<&str>,
    user_agent: &str,
    allow_private: bool,
    max_bytes: usize,
) -> Result<String, String> {
    post_json_timed(
        url,
        bearer,
        body,
        user_agent,
        allow_private,
        max_bytes,
        DEFAULT_JSON_TIMEOUTS,
    )
    .map_err(|e| e.to_string())
}

/// 批 1.5：`post_json` 的可配超时 + 结构化错误版本（调度层用）。
/// `timeouts = (resolve, connect, send, receive)` ms；`scene_timeouts()` 可把场景超时换算成四元组。
/// 默认路径完全不变，`post_json` 只是本函数的一层薄封装。
/// 把 `ai_guard` 的结构化门禁错误折成本模块的 `HttpError::Other`（不重试、不熔断）。
fn ai_guard_http_error(e: crate::ai_guard::GuardError) -> HttpError {
    use crate::ai_guard::GuardError;
    match e {
        GuardError::CloudDisabled => HttpError::Other(crate::ai_guard::ERR_CLOUD_DISABLED.into()),
        GuardError::DailyCap => HttpError::Other(crate::ai_guard::ERR_DAILY_CAP.into()),
        GuardError::UsageUnavailable(reason) => HttpError::Other(format!(
            "{}: {reason}",
            crate::ai_guard::ERR_USAGE_UNAVAILABLE
        )),
    }
}

pub fn post_json_timed(
    url: &str,
    bearer: Option<&str>,
    body: Option<&str>,
    user_agent: &str,
    allow_private: bool,
    max_bytes: usize,
    timeouts: (i32, i32, i32, i32),
) -> Result<String, HttpError> {
    post_json_timed_cancellable(
        url,
        bearer,
        body,
        user_agent,
        allow_private,
        max_bytes,
        timeouts,
        None,
        None,
    )
}

/// `post_json_timed` 的计费版本：`usage_task` 非空时，只在真正发出 HTTP 动作前扣当日账。
#[allow(clippy::too_many_arguments)]
fn post_json_timed_with_usage(
    url: &str,
    bearer: Option<&str>,
    body: Option<&str>,
    user_agent: &str,
    allow_private: bool,
    max_bytes: usize,
    timeouts: (i32, i32, i32, i32),
    usage_task: Option<&str>,
) -> Result<String, HttpError> {
    post_json_timed_cancellable(
        url,
        bearer,
        body,
        user_agent,
        allow_private,
        max_bytes,
        timeouts,
        None,
        usage_task,
    )
}

/// 逐跳出口门禁：SSRF → URL 解析 → 云端 AI 开关 → 日账（仅 AI 入口生效）。
///
/// `cloud_enabled()` 只在入口查过一次会让「首跳回环 + `allow_private=true` → 302 到公网」
/// 绕过开关与日账，因此每一跳都重查 [`crate::ai_guard::outbound_allowed`]。
/// `charged` 记录本次请求是否已真正扣过账：首跳回环未扣账时，公网跳仍须扣一次；
/// 扣过一次后后续重定向跳不再重复扣。
fn hop_preflight(
    current: &str,
    allow_private: bool,
    usage_task: Option<&str>,
    charged: &mut bool,
) -> Result<HttpUrl, HttpError> {
    if !allow_private {
        source_iptv::is_public_url(current, false).map_err(HttpError::Connect)?;
    }
    let u = parse_http_url(current).map_err(HttpError::Connect)?;
    if let Some(task) = usage_task {
        // 与 `post_json_deadline_task` 入口保持一致：测试构建下专用标签模拟开关已开，
        // 不翻转全局设置真值；其余任务按真实 `cloud_enabled()`（fail-closed）。
        #[cfg(test)]
        let gate_open = if task == crate::ai_guard::TEST_USAGE_TASK {
            crate::ai_guard::outbound_allowed_with(current, allow_private, true)
        } else {
            crate::ai_guard::outbound_allowed(current, allow_private)
        };
        #[cfg(not(test))]
        let gate_open = crate::ai_guard::outbound_allowed(current, allow_private);
        if !gate_open {
            return Err(HttpError::Other(crate::ai_guard::ERR_CLOUD_DISABLED.into()));
        }
        // P1-1：日账只在 acquire / SSRF / URL 解析 / 开关全部通过、真正发出 HTTP 动作之前扣。
        // Busy、地址被拒、解析失败、缓存命中都到不了这里；同一次请求只扣一次。
        if !*charged {
            *charged =
                crate::ai_guard::try_consume_charged(task, current).map_err(ai_guard_http_error)?;
        }
    }
    Ok(u)
}

/// 同 [`post_json_timed`]，可选取消令牌（F10 残余：deadline watchdog 超时后取消在途请求）。
#[allow(clippy::too_many_arguments)]
fn post_json_timed_cancellable(
    url: &str,
    bearer: Option<&str>,
    body: Option<&str>,
    user_agent: &str,
    allow_private: bool,
    max_bytes: usize,
    timeouts: (i32, i32, i32, i32),
    cancel: Option<&CancelToken>,
    usage_task: Option<&str>,
) -> Result<String, HttpError> {
    let initial_host = crate::ai_guard::endpoint_host(url);
    let mut charged = false;
    let mut current = url.to_string();
    let mut method = if body.is_some() {
        HttpMethod::Post
    } else {
        HttpMethod::Get
    };
    let mut payload: Option<String> = body.map(str::to_string);
    for hop in 0..=MAX_REDIRECTS {
        if cancel.is_some_and(|c| c.is_cancelled()) {
            return Err(HttpError::Other(CANCELLED_ERR.into()));
        }
        let u = hop_preflight(&current, allow_private, usage_task, &mut charged)?;
        let mut headers: Vec<(String, String)> = Vec::new();
        if payload.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        if let Some(tok) = bearer.filter(|t| !t.trim().is_empty()) {
            // AI 入口 302 跨 host 时不沿用首跳 Bearer，避免凭据泄露给跳转目标；
            // 非 AI 入口（usage_task 为空）保持历史重定向语义不变。
            let same_host = crate::ai_guard::endpoint_host(&current)
                .eq_ignore_ascii_case(&initial_host);
            if usage_task.is_none() || same_host {
                headers.push(("Authorization".into(), format!("Bearer {}", tok.trim())));
            }
        }
        let raw_resp = request_once_cancellable(
            &u,
            user_agent,
            method,
            &headers,
            payload.as_deref(),
            timeouts,
            max_bytes,
            cancel,
        )
        .map_err(classify_http_error)?;
        let (status, location, out) = (raw_resp.status, raw_resp.location, raw_resp.body);
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECTS {
                return Err(HttpError::Other("重定向次数过多".into()));
            }
            let Some(loc) = location else {
                return Err(HttpError::Other(format!("HTTP {status} 缺少 Location")));
            };
            if matches!(status, 301..=303) {
                method = HttpMethod::Get;
                payload = None;
            }
            current = resolve_redirect(&u, &loc);
            continue;
        }
        let text = String::from_utf8_lossy(&out).to_string();
        if !(200..300).contains(&status) {
            let snippet: String = text.chars().take(200).collect();
            return Err(HttpError::Http {
                status,
                body: snippet,
            });
        }
        return Ok(text);
    }
    Err(HttpError::Other("重定向次数过多".into()))
}

/// 在途 watchdog 线程上限：超时后 watchdog 会取消在途请求，但取消与线程退出仍有毫秒级
/// 时间差，超过上限直接判 Busy，防止直播路径每句超时时线程堆积。
///
/// D7 / F16：**按任务分桶**。原先单一全局 8 路会被任何新增 AI 辅助任务（EPG 整理、
/// 语义意图、摘要）挤满，导致直播译文被判 Busy 而直接换通道 / degraded。固定两桶：
/// `mt` 8 路（翻译主路径，默认）、`ai_aux` 2 路（辅助任务），互不抢占；未知 task
/// 一律归一到 `mt`，保持旧调用语义不变。Busy 消息带 `task=` 供归因。
pub const TASK_MT: &str = "mt";
pub const TASK_AI_AUX: &str = "ai_aux";
pub const MT_MAX_INFLIGHT: usize = 8;
pub const AI_AUX_MAX_INFLIGHT: usize = 2;
/// 兼容既有观测口径（默认 mt 桶上限）。
pub const DEADLINE_MAX_INFLIGHT: usize = MT_MAX_INFLIGHT;

static MT_INFLIGHT: AtomicUsize = AtomicUsize::new(0);
static AI_AUX_INFLIGHT: AtomicUsize = AtomicUsize::new(0);
#[cfg(test)]
static TEST_INFLIGHT: AtomicUsize = AtomicUsize::new(0);

use std::sync::atomic::{AtomicUsize, Ordering};

fn task_bucket(task: &str) -> (&'static AtomicUsize, usize, &'static str) {
    #[cfg(test)]
    if task == crate::ai_guard::TEST_USAGE_TASK {
        return (&TEST_INFLIGHT, MT_MAX_INFLIGHT, TASK_MT);
    }
    if task == TASK_AI_AUX {
        (&AI_AUX_INFLIGHT, AI_AUX_MAX_INFLIGHT, TASK_AI_AUX)
    } else {
        (&MT_INFLIGHT, MT_MAX_INFLIGHT, TASK_MT)
    }
}

/// 释放时自动归还配额；生产把它 move 进工作线程，**线程真正结束**才归还。
/// F10 残余修复后 watchdog 超时会跨线程关闭句柄，工作线程立即退出 → 配额随之归还。
#[derive(Debug)]
struct InflightGuard(&'static AtomicUsize);

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 纯策略入口：单测可直接验证分桶与 Busy 归因，不发任何网络请求。
fn acquire(task: &str) -> Result<InflightGuard, HttpError> {
    let (bucket, max, canon) = task_bucket(task);
    loop {
        let cur = bucket.load(Ordering::SeqCst);
        if cur >= max {
            return Err(HttpError::Busy(format!(
                "在途请求已达 {max} 路上限（task={canon}）"
            )));
        }
        // CAS 递增避免「检查 + fetch_add」之间的窗口把桶打穿。
        if bucket
            .compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return Ok(InflightGuard(bucket));
        }
    }
}

/// F13 观测口径：`translation_status` 暴露在途数（默认 mt 桶），便于确认 Busy 来源。
pub fn deadline_inflight() -> usize {
    deadline_inflight_task(TASK_MT)
}
pub fn deadline_inflight_task(task: &str) -> usize {
    task_bucket(task).0.load(Ordering::SeqCst)
}
pub fn deadline_max_inflight() -> usize {
    DEADLINE_MAX_INFLIGHT
}
#[cfg_attr(not(test), allow(dead_code))]
pub fn deadline_max_inflight_task(task: &str) -> usize {
    task_bucket(task).1
}

/// D7 / 候选 B：各桶在途与上限，供 `ai_status` 汇聚视图读取。
pub fn deadline_inflight_snapshot() -> Value {
    json!({
        "mt": deadline_inflight_task(TASK_MT),
        "ai_aux": deadline_inflight_task(TASK_AI_AUX),
    })
}
pub fn deadline_max_snapshot() -> Value {
    json!({ "mt": MT_MAX_INFLIGHT, "ai_aux": AI_AUX_MAX_INFLIGHT })
}

/// 批 1.5 / F10：带**应用层 deadline** 的 POST。
///
/// 实测（`translate_online::tests::timed_remote_slow_reply_is_timeout`）：WinHTTP 同步模式下
/// `WinHttpSetTimeouts` 与 `WINHTTP_OPTION_RECEIVE_TIMEOUT` 都拦不住 `WinHttpReceiveResponse`
/// （2.5s 慢后端仍等满响应），因此场景超时必须由调用方 watchdog 保证：主线程
/// `recv_timeout(receive_ms)`，超时返回 `HttpError::Timeout`，工作线程的结果丢弃；
/// 同时 watchdog 用 `CancelToken::cancel()` 跨线程关闭在途请求句柄，立即打断阻塞调用并让
/// 工作线程退出归还配额（F10 残余已收口）。
/// `receive_ms=0` 表示沿用默认 20s（同步直调，不建线程）。
/// deadline 超时后的归因（F7）：本机 loopback 端点用 bind 探测「有无监听」，无监听判 `Connect` 立即熔断，
/// 否则才是真 `Timeout`（唯一可重试类型）。避免把「连接被拒 ~2.0s」误判成超时而重试一次。
fn deadline_error(url: &str, receive_ms: u32) -> HttpError {
    let msg = format!("翻译请求超过 {receive_ms}ms 未完成（应用层 deadline）");
    if let Ok(u) = parse_http_url(url) {
        if let Ok(ip) = u.host.parse::<std::net::IpAddr>() {
            // 只对 loopback 做「端口有没有人听」判定：bind 成功 = 无人监听 = 立即熔断。
            // 不发起真实连接，避免与并行单测里的回环 mock server 串扰。
            if ip.is_loopback()
                && std::net::TcpListener::bind(std::net::SocketAddr::new(ip, u.port)).is_ok()
            {
                return HttpError::Connect(format!("{msg}；目标端口无监听（立即熔断）"));
            }
        }
    }
    HttpError::Timeout(msg)
}

/// AI 请求入口（`mt` 桶）：开关与日账门禁在 `post_json_deadline_task` 统一执行。
pub fn post_json_deadline(
    url: &str,
    bearer: Option<&str>,
    body: Option<&str>,
    user_agent: &str,
    allow_private: bool,
    max_bytes: usize,
    receive_ms: u32,
) -> Result<String, HttpError> {
    post_json_deadline_task(
        url,
        bearer,
        body,
        user_agent,
        allow_private,
        max_bytes,
        receive_ms,
        TASK_MT,
    )
}

/// D7：显式任务标签的版本。翻译主路径用默认 `post_json_deadline`（`mt` 桶），
/// 新增 AI 辅助能力必须传 `ai_aux`，其饱和只产生 `Busy(task=ai_aux)`，不挤占译文。
pub fn post_json_deadline_task(
    url: &str,
    bearer: Option<&str>,
    body: Option<&str>,
    user_agent: &str,
    allow_private: bool,
    max_bytes: usize,
    receive_ms: u32,
    task: &str,
) -> Result<String, HttpError> {
    // 第二道闸的**开关判定**留在入口（fail-closed）；额度消费放到真正发出之前，
    // 见 `post_json_timed_cancellable` 的 `usage_task`。非 AI 联网不走本入口。
    // 仅测试构建：专用任务标签模拟「开关已开」，不翻转全局设置真值。
    #[cfg(test)]
    let gate_open = if task == crate::ai_guard::TEST_USAGE_TASK {
        crate::ai_guard::outbound_allowed_with(url, allow_private, true)
    } else {
        crate::ai_guard::outbound_allowed(url, allow_private)
    };
    #[cfg(not(test))]
    let gate_open = crate::ai_guard::outbound_allowed(url, allow_private);
    if !gate_open {
        return Err(HttpError::Other(crate::ai_guard::ERR_CLOUD_DISABLED.into()));
    }
    use std::sync::{mpsc, Arc};
    if receive_ms == 0 {
        return post_json_timed_with_usage(
            url,
            bearer,
            body,
            user_agent,
            allow_private,
            max_bytes,
            DEFAULT_JSON_TIMEOUTS,
            Some(task),
        );
    }
    let guard = acquire(task)?;
    let ts = scene_timeouts(receive_ms);
    let owned = (
        url.to_string(),
        bearer.map(str::to_string),
        body.map(str::to_string),
        user_agent.to_string(),
        task.to_string(),
    );
    let cancel = Arc::new(CancelToken::new());
    let cancel_worker = Arc::clone(&cancel);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _guard = guard; // 工作线程结束才归还配额（watchdog 取消后立即退出归还）
        let (u, b, p, ua, budget_task) = owned;
        let _ = tx.send(post_json_timed_cancellable(
            &u,
            b.as_deref(),
            p.as_deref(),
            &ua,
            allow_private,
            max_bytes,
            ts,
            Some(cancel_worker.as_ref()),
            Some(budget_task.as_str()),
        ));
    });
    match rx.recv_timeout(std::time::Duration::from_millis(receive_ms as u64)) {
        Ok(r) => r,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            // F10 残余：跨线程关闭在途请求句柄 → 阻塞中的同步 WinHTTP 调用立即返回，
            // 工作线程随即退出并 Drop `InflightGuard` 归还配额（不等 WinHTTP 自身超时）。
            let _ = cancel.cancel();
            Err(deadline_error(url, receive_ms))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(HttpError::Other("翻译工作线程提前退出".into()))
        }
    }
}

/// 场景接收超时（ms）→ WinHTTP 四元组：resolve/send 沿用默认，connect 不超过场景值（下限 8s 默认）。
pub fn scene_timeouts(receive_ms: u32) -> (i32, i32, i32, i32) {
    if receive_ms == 0 {
        return DEFAULT_JSON_TIMEOUTS;
    }
    let r = receive_ms.clamp(1000, 60000) as i32;
    (
        DEFAULT_JSON_TIMEOUTS.0,
        DEFAULT_JSON_TIMEOUTS.1.min(r),
        DEFAULT_JSON_TIMEOUTS.2,
        r,
    )
}

// ---------------------------------------------------------------------------
// 入口 ②：爬取文本入口（`SourceTransport`）
// ---------------------------------------------------------------------------

/// 爬取用传输：`SourceTransport::fetch` 的 WinHTTP 实现。
///
/// - 请求前 SSRF 校验（`allow_private` 来自 `SourceConfig.allowPrivate`）；
/// - 重定向手动跟随（最多 5 跳），**每一跳**重新校验 SSRF；
/// - 响应 200..299 返回 `status`；其余返回非 2xx 状态供内核判定失败；
/// - gzip 魔数 `1f 8b` 在此按魔数解压成文本（输出上限 `max_text_bytes`），
///   文本以 `from_utf8_lossy` 进 `body:String`——压缩字节绝不进 `body`。
pub struct WinHttpTransport {
    allow_private: bool,
    user_agent: String,
    timeout_ms: u64,
    max_text_bytes: usize,
}

impl WinHttpTransport {
    pub fn new(
        allow_private: bool,
        user_agent: &str,
        timeout_ms: u64,
        max_text_bytes: usize,
    ) -> Self {
        Self {
            allow_private,
            user_agent: user_agent.to_string(),
            timeout_ms: timeout_ms.max(3_000),
            max_text_bytes: max_text_bytes.min(VODHUB_MAX_TEXT),
        }
    }
}

fn gunzip_limited(bytes: &[u8], max: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut dec = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes)).take(max as u64 + 1);
    dec.read_to_end(&mut out)
        .map_err(|e| format!("gzip 解压失败：{e}"))?;
    if out.len() > max {
        return Err(format!("解压后超过 {} MiB 上限", max / (1024 * 1024)));
    }
    Ok(out)
}

/// zstd 帧魔数 `28 B5 2F FD`（差异报告 #7）：真收到 zstd 时按帧解码（纯 Rust `ruzstd`，
/// 不引 C 库；多帧串流由 `StreamingDecoder` 逐个解）。
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

fn unzstd_limited(bytes: &[u8], max: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut dec = ruzstd::decoding::StreamingDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("zstd 解压失败：{e}"))?
        .take(max as u64 + 1);
    dec.read_to_end(&mut out)
        .map_err(|e| format!("zstd 解压失败：{e}"))?;
    if out.len() > max {
        return Err(format!("解压后超过 {} MiB 上限", max / (1024 * 1024)));
    }
    Ok(out)
}

/// brotli 流没有魔数，只能按 `Content-Encoding: br` 判定后解码（纯 Rust）。
fn brotli_limited(bytes: &[u8], max: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut dec = brotli_decompressor::Decompressor::new(std::io::Cursor::new(bytes), 4096)
        .take(max as u64 + 1);
    dec.read_to_end(&mut out)
        .map_err(|e| format!("brotli 解压失败：{e}"))?;
    if out.len() > max {
        return Err(format!("解压后超过 {} MiB 上限", max / (1024 * 1024)));
    }
    Ok(out)
}

/// 只在有魔数可认时解码：gzip `1f 8b` → gunzip；zstd `28 B5 2F FD` → unzstd；其余原样。
/// brotli 无魔数，必须走 [`decode_body`]（带 `Content-Encoding`）。
#[cfg(test)]
fn decode_text_bytes(raw: Vec<u8>, max: usize) -> Result<Vec<u8>, String> {
    if raw.starts_with(&[0x1f, 0x8b]) {
        gunzip_limited(&raw, max)
    } else if raw.starts_with(&ZSTD_MAGIC) {
        unzstd_limited(&raw, max)
    } else {
        Ok(raw)
    }
}

/// 带 `Content-Encoding` 的响应体解码（差异报告 #7，传输层真实路径）：
/// 1. 魔数优先——gzip（`1f 8b`）/ zstd（`28 B5 2F FD`），不管头怎么写都按真实字节解；
/// 2. 头里声明 `br`（brotli 无魔数，只能看头）→ brotli 解压；
/// 3. 头里声明 `zstd` 但无魔数（非标准/截断）→ 也交给 zstd 解码给明确错误；
/// 4. 其余（无编码 / `identity` / 错标的 `gzip` 但体未压）→ 原样返回，与历史行为一致。
/// `gzip` / `br` / `zstd` 三种解压输出上限都是 `max`（解压炸弹在这里被截断报错）。
fn decode_body(
    raw: Vec<u8>,
    content_encoding: Option<&str>,
    max: usize,
) -> Result<Vec<u8>, String> {
    if raw.starts_with(&[0x1f, 0x8b]) {
        return gunzip_limited(&raw, max);
    }
    if raw.starts_with(&ZSTD_MAGIC) {
        return unzstd_limited(&raw, max);
    }
    let enc = content_encoding.unwrap_or("").to_ascii_lowercase();
    let has = |t: &str| enc.split(',').any(|p| p.trim() == t);
    if has("br") {
        return brotli_limited(&raw, max);
    }
    if has("zstd") {
        return unzstd_limited(&raw, max);
    }
    Ok(raw)
}

impl SourceTransport for WinHttpTransport {
    fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let mut url = req.url.clone();
        let receive_ms = self.timeout_ms.min(i32::MAX as u64) as i32;
        let timeouts = (6000i32, 10000i32, 10000i32, receive_ms.max(1000));
        let mut headers: Vec<(String, String)> = req.headers.clone();
        if !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("User-Agent"))
        {
            headers.push(("User-Agent".into(), self.user_agent.clone()));
        }
        // 差异报告 #7：协商 gzip / br / zstd（三种都能解：gzip/zstd 按魔数，br 按响应头
        // `Content-Encoding`）；不发则部分源可能回未压缩的大响应，或忽略协商硬回 br/zstd。
        // 调用方自带该头时不覆盖。
        if !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("Accept-Encoding"))
        {
            headers.push(("Accept-Encoding".into(), "gzip, br, zstd".into()));
        }
        let body = req.body.as_deref();
        for hop in 0..=MAX_REDIRECTS {
            source_iptv::is_public_url(&url, self.allow_private)
                .map_err(TransportError::Network)?;
            let u = parse_http_url(&url).map_err(TransportError::Network)?;
            let raw_resp = request_once_meta(
                &u,
                &self.user_agent,
                req.method,
                &headers,
                body,
                timeouts,
                self.max_text_bytes.max(1),
            )
            .map_err(TransportError::Network)?;
            let status = raw_resp.status;
            let location = raw_resp.location;
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if hop == MAX_REDIRECTS {
                    return Err(TransportError::Network("重定向次数过多".into()));
                }
                let Some(loc) = location else {
                    return Err(TransportError::Network(format!(
                        "HTTP {status} 缺少 Location"
                    )));
                };
                url = resolve_redirect(&u, &loc);
                continue;
            }
            let text_bytes = decode_body(
                raw_resp.body,
                raw_resp.content_encoding.as_deref(),
                self.max_text_bytes,
            )
            .map_err(TransportError::Network)?;
            let text = String::from_utf8_lossy(&text_bytes).into_owned();
            let mut out_headers: Vec<(String, String)> = Vec::new();
            if let Some(ce) = raw_resp.content_encoding {
                out_headers.push(("content-encoding".into(), ce));
            }
            if let Some(ra) = raw_resp.retry_after {
                out_headers.push(("retry-after".into(), ra));
            }
            return Ok(HttpResponse {
                status: status as u16,
                body: text,
                headers: out_headers,
            });
        }
        Err(TransportError::Network("重定向次数过多".into()))
    }
}

// ---------------------------------------------------------------------------
// 壳侧两条联网命令（source_discover / source_refresh）：注入 transport 后调用内核
// ---------------------------------------------------------------------------

fn plugin_id_of(args: &Value) -> String {
    args.get("pluginId")
        .and_then(Value::as_str)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(source_iptv::PLUGIN_ID)
        .to_string()
}

/// `source_discover{pluginId}` → `{candidates[], dismissed[], epgHints[], errors[]}`。
pub fn source_discover(args: &Value) -> Result<Value, String> {
    let pid = plugin_id_of(args);
    let (cfg, _found, _migrated) = fluxhub::shell::host_api::source_config_load(&pid)?;
    let mut transport = WinHttpTransport::new(
        cfg.allow_private,
        &cfg.limits.user_agent,
        cfg.limits.timeout_ms,
        CRAWL_MAX_TEXT,
    );
    let res = source_iptv::discover(&mut transport, &cfg);
    fluxhub::elog!(
        "[source] discover plugin={pid} candidates={} errors={}",
        res.candidates.len(),
        res.errors.len()
    );
    Ok(serde_json::to_value(res).unwrap_or(Value::Null))
}

/// R66：M3U 的「线路数」与「频道数」是两个数，不能混着一个字段报。
///
/// 中枢出口对同一频道可以给多行（`RELAY_SUB_MAX_LINKS_PER_CHANNEL`，缺省 3），
/// 客户端内核（`source_iptv::channel_key`）按 `tvg-id` 把这些行合并成**一个频道多线路**。
/// 所以探测摘要只报 `#EXTINF` 行数，会让用户看到「3 个频道」而列表里只有 1 个。
/// 这里按「唯一 `tvg-id` 值」算频道数；没有 `tvg-id` 的行会退化成按标题建键，
/// 因此每行各算一个频道（同时记 `no_id`，便于提示源缺少 tvg-id）。
#[derive(Debug, Default, PartialEq, Eq)]
struct M3uCount {
    lines: usize,
    channels: usize,
    no_id: usize,
}

fn count_m3u_channels(body: &str) -> M3uCount {
    let mut st = M3uCount::default();
    let mut ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for line in body.lines() {
        let t = line.trim_start();
        if !t.starts_with("#EXTINF") {
            continue;
        }
        st.lines += 1;
        match extinf_tvg_id(t) {
            Some(id) => {
                ids.insert(id);
            }
            None => {
                st.no_id += 1;
            }
        }
    }
    st.channels = ids.len() + st.no_id;
    st
}

/// 从一条 `#EXTINF` 行里取 `tvg-id="..."` 的值；空值或没写都算「无 id」。
fn extinf_tvg_id(line: &str) -> Option<String> {
    let at = line.find("tvg-id=")?;
    let rest = &line[at + "tvg-id=".len()..];
    let rest = rest.trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        // 少数源写成 tvg-id=abc（不带引号）：取到逗号或空白为止。
        let v: String = rest
            .chars()
            .take_while(|c| *c != ',' && !c.is_whitespace())
            .collect();
        return (!v.is_empty()).then_some(v);
    }
    let body = &rest[1..];
    let end = body.find(quote)?;
    let v = body[..end].trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// R65：`/sub/catalog.json` 的结构化统计。
#[derive(Debug, Default, PartialEq, Eq)]
struct CatalogStats {
    channels: usize,
    live: usize,
    with_alt: usize,
    status_ok: usize,
}

/// 解析 Relay 目录 JSON（`{app,version,count,items:[CatalogEntry…]}`）并统计。
///
/// 只读条目里**已经存在**的字段（`hint_kind` / `alt_urls` / `status`），不假设枚举取值：
/// 状态分布按原样归集，出现新状态也不会漏计。没有 `items` 数组即视为不是目录格式，返回 None。
fn parse_catalog_stats(
    body: &str,
) -> Option<(CatalogStats, std::collections::BTreeMap<String, usize>)> {
    let v: Value = serde_json::from_str(body).ok()?;
    let items = v.get("items")?.as_array()?;
    let mut st = CatalogStats::default();
    let mut dist: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for it in items {
        st.channels += 1;
        if it.get("hint_kind").and_then(Value::as_str) == Some("live") {
            st.live += 1;
        }
        if it
            .get("alt_urls")
            .and_then(Value::as_array)
            .map(|a| !a.is_empty())
            .unwrap_or(false)
        {
            st.with_alt += 1;
        }
        let status = it
            .get("status")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        if status == "ok" {
            st.status_ok += 1;
        }
        *dist.entry(status).or_insert(0) += 1;
    }
    Some((st, dist))
}

/// R59 `source_relay_probe{url, allowPrivate?}` → `{ok, online, status, channels, elapsedMs, error?}`。
///
/// 对 Relay 输出 M3U 做一次真实 GET（System WinHTTP）：200 且以 `#EXTM3U` 开头 → 在线并返回
/// 频道数；401/403/404 等给出可读原因；网络不可达 / 超时返回 `online:false` 而非抛异常。
/// 地址含订阅密钥，**日志绝不打印完整 URL**。
pub fn source_relay_probe(args: &Value) -> Result<Value, String> {
    let url = arg_str_required(args, "url", "source_relay_probe")?;
    let allow_private = args
        .get("allowPrivate")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // R65：`format` 决定按 M3U 文本还是按目录 JSON 口径解析（默认 m3u，保持 R59 行为）。
    let want_catalog = matches!(
        args.get("format")
            .and_then(Value::as_str)
            .unwrap_or("m3u")
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "catalog" | "json"
    );
    let fmt = if want_catalog { "catalog" } else { "m3u" };
    let mut transport = WinHttpTransport::new(
        allow_private,
        "FluxHub/0.6 (+source-manager)",
        8_000,
        4 * 1024 * 1024,
    );
    let started = Instant::now();
    let reply = match transport.fetch(&HttpRequest::get(url)) {
        Ok(resp) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            if resp.status == 200 {
                let body = resp.body.trim_start_matches('\u{feff}').trim_start();
                if want_catalog {
                    // R65：目录口径——拿到 items 就统计频道 / 直播 / 带备选 / 状态分布，
                    // 让前端不必自己再解析一遍 JSON，也不丢 Relay 已经算好的 score·status·alt_urls。
                    match parse_catalog_stats(body) {
                        Some((st, dist)) => json!({
                            "ok": true,
                            "online": true,
                            "status": 200,
                            "format": "catalog",
                            "channels": st.channels,
                            "liveChannels": st.live,
                            "withAltChannels": st.with_alt,
                            "statusDist": dist,
                            "elapsedMs": elapsed_ms,
                        }),
                        None => json!({
                            "ok": true,
                            "online": false,
                            "status": 200,
                            "format": "catalog",
                            "channels": 0,
                            "elapsedMs": elapsed_ms,
                            "error": "中枢返回 200 但不是目录 JSON（缺少 items 数组），请确认地址是 Relay 的 /sub/catalog.json",
                        }),
                    }
                } else if body.starts_with("#EXTM3U") {
                    let st = count_m3u_channels(body);
                    json!({
                        "ok": true,
                        "online": true,
                        "status": 200,
                        "format": "m3u",
                        // `channels` 是唯一频道数（导入后的列表条数），`lines` 是线路数（同频道可多行）。
                        "channels": st.channels,
                        "lines": st.lines,
                        "noTvgId": st.no_id,
                        "elapsedMs": elapsed_ms,
                    })
                } else {
                    json!({
                        "ok": true,
                        "online": false,
                        "status": 200,
                        "format": "m3u",
                        "channels": 0,
                        "elapsedMs": elapsed_ms,
                        "error": "中枢返回 200 但不是 M3U（缺少 #EXTM3U），请确认地址是 Relay 中枢",
                    })
                }
            } else {
                let reason = match resp.status {
                    401 => "订阅密钥无效、已吊销或已过期",
                    403 => "无权访问该订阅",
                    404 => "中枢未提供 /sub/m3u（地址可能不是 Relay 中枢）",
                    429 => "中枢限流，请稍后再试",
                    _ => "中枢返回异常状态",
                };
                json!({
                    "ok": true,
                    "online": false,
                    "status": resp.status,
                    "format": fmt,
                    "channels": 0,
                    "elapsedMs": elapsed_ms,
                    "error": format!("HTTP {}：{reason}", resp.status),
                })
            }
        }
        Err(TransportError::Http(code)) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            json!({
                "ok": true,
                "online": false,
                "status": code,
                "channels": 0,
                "elapsedMs": elapsed_ms,
                "error": format!("HTTP {code}"),
            })
        }
        Err(TransportError::Timeout) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            json!({
                "ok": true,
                "online": false,
                "status": 0,
                "channels": 0,
                "elapsedMs": elapsed_ms,
                "error": "连接中枢超时（8 秒）",
            })
        }
        Err(TransportError::Network(msg)) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            json!({
                "ok": true,
                "online": false,
                "status": 0,
                "channels": 0,
                "elapsedMs": elapsed_ms,
                "error": msg,
            })
        }
    };
    fluxhub::elog!(
        "[source] relay_probe format={} online={} status={} channels={} live={} withAlt={} elapsedMs={}",
        fmt,
        reply.get("online").and_then(Value::as_bool).unwrap_or(false),
        reply.get("status").and_then(Value::as_u64).unwrap_or(0),
        reply.get("channels").and_then(Value::as_u64).unwrap_or(0),
        reply.get("liveChannels").and_then(Value::as_u64).unwrap_or(0),
        reply.get("withAltChannels").and_then(Value::as_u64).unwrap_or(0),
        reply.get("elapsedMs").and_then(Value::as_u64).unwrap_or(0)
    );
    Ok(reply)
}

/// `source_refresh{pluginId, selectedUrls?}` → `RefreshReport`（含 `playlist`）。
///
/// 刷新完成后：写回配置（health/notified/sources）、原子写「好快照」、经 `emit`
/// 向前端发 `source:progress` / `source:alert`（统一 `NativeEvent` 通道）。
pub fn source_refresh<F: FnMut(&fluxhub::seam::source::SourceEvent)>(
    args: &Value,
    mut emit: F,
) -> Result<Value, String> {
    let pid = plugin_id_of(args);
    let selected: Option<Vec<String>> =
        args.get("selectedUrls").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        });
    let (mut cfg, _found, _migrated) = fluxhub::shell::host_api::source_config_load(&pid)?;
    fluxhub::shell::host_api::source_set_paused(false);
    let mut transport = WinHttpTransport::new(
        cfg.allow_private,
        &cfg.limits.user_agent,
        cfg.limits.timeout_ms,
        CRAWL_MAX_TEXT,
    );
    fluxhub::elog!(
        "[source] refresh start plugin={pid} sources={} selected={}",
        cfg.sources.len(),
        selected.as_ref().map(|v| v.len()).unwrap_or(0)
    );
    // master §6.2：刷新开始写「未完成」标记，进程崩溃留下，下次启动提示回滚；
    // 正常走到这里结束则清除。标记读写纯文件 I/O，失败只记日志不影响主流程。
    fluxhub::shell::host_api::source_pending_mark();
    // R85：增量快照是 in/out 参数（不挂配置，见 `source_iptv::refresh` 的 doc）。
    // 读不出来就当没有 —— 那只会让这次走全量，不会少一个频道。
    let mut memo = fluxhub::shell::host_api::source_catalog_memo_load();
    let outcome =
        source_iptv::refresh(&mut transport, &mut cfg, selected.as_deref(), &mut memo, &mut |ev| {
            emit(ev)
        });
    fluxhub::shell::host_api::source_config_store_raw(&pid, &cfg)?;
    if let Err(e) = fluxhub::shell::host_api::source_catalog_memo_save(&memo) {
        // 写不进去只影响下次能否走增量，不影响本次刷新的结果。
        fluxhub::elog!("[source] 写目录增量快照失败：{e}");
    }
    if let Some(m3u) = &outcome.m3u {
        if let Err(e) = fluxhub::shell::host_api::source_snapshot_write(m3u) {
            fluxhub::elog!("[source] 写快照失败：{e}");
        }
    }
    fluxhub::elog!(
        "[source] refresh done plugin={pid} fetched={} failed={} items={} published={} elapsedMs={}",
        outcome.report.fetched,
        outcome.report.failed,
        outcome.report.items,
        outcome.report.published,
        outcome.report.elapsed_ms
    );
    fluxhub::shell::host_api::source_pending_clear();
    Ok(serde_json::to_value(&outcome.report).unwrap_or(Value::Null))
}

// ---------------------------------------------------------------------------
// 点播源（com.acme.vodhub）7 条联网命令（P2b）：壳侧注入 WinHTTP，共享层零改动
// ---------------------------------------------------------------------------

/// 进程内片库投影 + 源适配器实例（不落盘；配置变更后自动重建适配器并失效旧片库条目）。
static VOD_HUB: std::sync::Mutex<Option<vodhub::VodHub>> = std::sync::Mutex::new(None);

fn vodhub_check_plugin_id(args: &Value) -> Result<(), String> {
    if let Some(pid) = args.get("pluginId").and_then(Value::as_str) {
        let pid = pid.trim();
        if !pid.is_empty() && pid != vodhub::PLUGIN_ID {
            return Err(format!(
                "点播源插件 id 必须是 {}，实际 {pid}",
                vodhub::PLUGIN_ID
            ));
        }
    }
    Ok(())
}

/// 读 `plugin_config(com.acme.vodhub)` → 校验（≤32 KiB / 品牌 / 范围 / 正则）→ 配置。
/// 未配过按内置默认；坏配置整份拒收，不带病运行。
fn vodhub_config_load() -> Result<vodhub::VodHubConfig, String> {
    let reply = fluxhub::shell::host_api::plugin_config_get(&json!({
        "pluginId": vodhub::PLUGIN_ID,
    }));
    if !reply.ok {
        return Err(reply
            .error
            .unwrap_or_else(|| "读取点播源配置失败".into()));
    }
    let raw = reply.result.get("config").cloned().unwrap_or(Value::Null);
    if raw.is_null() {
        return Ok(vodhub::VodHubConfig::default());
    }
    vodhub::parse_config(&raw).map_err(|e| format!("E_SOURCE_CONFIG: {e}"))
}

fn vodhub_transport(cfg: &vodhub::VodHubConfig) -> WinHttpTransport {
    // 合规底线：默认拒绝内网/保留地址（allow_private=false，配置不提供开关）。
    WinHttpTransport::new(
        false,
        &cfg.limits.user_agent,
        cfg.probe.timeout_ms,
        VODHUB_MAX_TEXT,
    )
}

/// 加锁取聚合宿主：配置指纹变了就重建适配器并清掉已改址/删除源的片库条目。
fn vodhub_with<R>(
    f: impl FnOnce(&mut vodhub::VodHub, &mut dyn SourceTransport) -> Result<R, String>,
) -> Result<R, String> {
    let cfg = vodhub_config_load()?;
    let mut t = vodhub_transport(&cfg);
    let mut guard = VOD_HUB
        .lock()
        .map_err(|_| "vodhub 状态锁已污染".to_string())?;
    match guard.as_mut() {
        Some(h) => {
            if h.cfg != cfg {
                h.apply_config(cfg);
            }
        }
        None => *guard = Some(vodhub::VodHub::new(cfg)),
    }
    let hub = guard
        .as_mut()
        .ok_or_else(|| "vodhub 状态未初始化".to_string())?;
    f(hub, &mut t)
}

fn arg_str_opt(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let s = s.trim();
            Ok(if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            })
        }
        Some(_) => Err(format!("{key} 必须是字符串")),
    }
}

fn arg_str_required(args: &Value, key: &str, cmd: &str) -> Result<String, String> {
    arg_str_opt(args, key)?.ok_or_else(|| format!("{cmd}: 缺少 {key}"))
}

fn arg_page(args: &Value) -> u32 {
    args.get("page")
        .and_then(Value::as_u64)
        .map(|p| p.max(1).min(u32::MAX as u64) as u32)
        .unwrap_or(1)
}

fn arg_str_list(args: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => {
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                match x.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => return Err(format!("{key} 必须是字符串数组")),
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!("{key} 必须是字符串数组")),
    }
}

fn vod_err(e: &fluxhub::seam::source::SourceError) -> String {
    e.to_string()
}

/// `source_vod_discover{pluginId}` → `{candidates[], dismissed[], errors[]}`（只读发现、不入库）。
pub fn source_vod_discover(args: &Value) -> Result<Value, String> {
    vodhub_check_plugin_id(args)?;
    let cfg = vodhub_config_load()?;
    let mut t = vodhub_transport(&cfg);
    let rep = vodhub::discover(&mut t, &cfg);
    fluxhub::elog!(
        "[vodhub] discover candidates={} errors={}",
        rep.candidates.len(),
        rep.errors.len()
    );
    Ok(serde_json::to_value(rep).unwrap_or(Value::Null))
}

/// 探活分片并发执行：每片（≤ `probe.concurrency`）内每源一个独立 transport。
pub(crate) fn vodhub_probe_run(
    cfg: &vodhub::VodHubConfig,
    selected: Option<&[String]>,
) -> vodhub::ProbeReport {
    let start = Instant::now();
    let sample = cfg.probe.sample_size;
    let mut order_len = 0usize;
    let mut slots: Vec<Option<vodhub::VodProbe>> = Vec::new();
    let mut jobs: Vec<(usize, &vodhub::VodSourceEntry)> = Vec::new();
    match selected {
        None => {
            for e in cfg.sources.iter().filter(|s| s.enabled) {
                let idx = order_len;
                order_len += 1;
                slots.push(None);
                jobs.push((idx, e));
            }
        }
        Some(ids) => {
            for id in ids {
                let idx = order_len;
                order_len += 1;
                match cfg.sources.iter().find(|s| &s.id == id) {
                    Some(e) => {
                        slots.push(None);
                        jobs.push((idx, e));
                    }
                    None => slots.push(Some(vodhub::probe_missing(id))),
                }
            }
        }
    }
    let conc = cfg.probe.concurrency.clamp(1, 16) as usize;
    let interval = Duration::from_millis(cfg.probe.interval_ms);
    for (ci, chunk) in jobs.chunks(conc).enumerate() {
        if ci > 0 && !interval.is_zero() {
            std::thread::sleep(interval);
        }
        let ua = cfg.limits.user_agent.clone();
        let timeout = cfg.probe.timeout_ms;
        let results: Vec<(usize, vodhub::VodProbe)> = std::thread::scope(|sc| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(idx, e)| {
                    let idx = *idx;
                    let e = *e;
                    let ua = ua.clone();
                    sc.spawn(move || {
                        let mut t = WinHttpTransport::new(false, &ua, timeout, VODHUB_MAX_TEXT);
                        (idx, vodhub::probe_one(e, &mut t, sample))
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().ok())
                .collect()
        });
        for (idx, p) in results {
            slots[idx] = Some(p);
        }
    }
    let probes: Vec<vodhub::VodProbe> = slots.into_iter().flatten().collect();
    vodhub::ProbeReport {
        probes,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

/// `source_vod_probe{pluginId, selectedIds?}` → `{probes[], elapsedMs}`（探活只读，不动片库）。
pub fn source_vod_probe(args: &Value) -> Result<Value, String> {
    vodhub_check_plugin_id(args)?;
    let selected = arg_str_list(args, "selectedIds")?;
    let cfg = vodhub_config_load()?;
    let rep = vodhub_probe_run(&cfg, selected.as_deref());
    let ok = rep.probes.iter().filter(|p| p.ok).count();
    fluxhub::elog!(
        "[vodhub] probe probes={} ok={} elapsedMs={}",
        rep.probes.len(),
        ok,
        rep.elapsed_ms
    );
    Ok(serde_json::to_value(rep).unwrap_or(Value::Null))
}

/// `source_vod_commit{pluginId, selectedIds}` → `{committed, libraries, failed[], elapsedMs}`。
pub fn source_vod_commit(args: &Value) -> Result<Value, String> {
    vodhub_check_plugin_id(args)?;
    let ids = arg_str_list(args, "selectedIds")?
        .ok_or_else(|| "source_vod_commit: 缺少 selectedIds".to_string())?;
    let rep = vodhub_with(|hub, t| Ok(hub.commit(t, &ids)))?;
    fluxhub::elog!(
        "[vodhub] commit committed={} failed={} library={}",
        rep.committed,
        rep.failed.len(),
        rep.libraries.sources.len()
    );
    Ok(serde_json::to_value(rep).unwrap_or(Value::Null))
}

/// `source_vod_list{pluginId, sourceId?, category?, page}` → `SourcePage` JSON（条目带 sourceId）。
pub fn source_vod_list(args: &Value) -> Result<Value, String> {
    vodhub_check_plugin_id(args)?;
    let sid = arg_str_opt(args, "sourceId")?;
    let cat = arg_str_opt(args, "category")?;
    let page = arg_page(args);
    let v = vodhub_with(|hub, t| {
        hub.list(t, sid.as_deref(), cat.as_deref(), page)
            .map_err(|e| vod_err(&e))
    })?;
    let n = v
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    fluxhub::elog!(
        "[vodhub] list source={} page={} items={n}",
        sid.as_deref().unwrap_or("-"),
        page
    );
    Ok(v)
}

/// `source_vod_search{pluginId, kw, page}` → `SourcePage` JSON（跨源条目带 sourceId；单源失败进 errors）。
pub fn source_vod_search(args: &Value) -> Result<Value, String> {
    vodhub_check_plugin_id(args)?;
    let kw = arg_str_required(args, "kw", "source_vod_search")?;
    let page = arg_page(args);
    let v = vodhub_with(|hub, t| hub.search(t, &kw, page).map_err(|e| vod_err(&e)))?;
    let n = v
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    let errs = v
        .get("errors")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    fluxhub::elog!("[vodhub] search page={page} items={n} errors={errs}");
    Ok(v)
}

/// `source_vod_detail{pluginId, sourceId, id}` → `{meta, episodes[]}`（分集按季、集有序）。
pub fn source_vod_detail(args: &Value) -> Result<Value, String> {
    vodhub_check_plugin_id(args)?;
    let sid = arg_str_required(args, "sourceId", "source_vod_detail")?;
    let id = arg_str_required(args, "id", "source_vod_detail")?;
    let v = vodhub_with(|hub, t| hub.detail(t, &sid, &id).map_err(|e| vod_err(&e)))?;
    let eps = v
        .get("episodes")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    fluxhub::elog!("[vodhub] detail source={sid} episodes={eps}");
    Ok(v)
}

/// `source_vod_resolve{pluginId, sourceId, target}` → `PlayTarget {url, headers}`（R4 判别 `target.type`）。
pub fn source_vod_resolve(args: &Value) -> Result<Value, String> {
    vodhub_check_plugin_id(args)?;
    let sid = arg_str_required(args, "sourceId", "source_vod_resolve")?;
    let target = args
        .get("target")
        .cloned()
        .ok_or_else(|| "source_vod_resolve: 缺少 target".to_string())?;
    let v = vodhub_with(|hub, t| hub.resolve(t, &sid, &target).map_err(|e| vod_err(&e)))?;
    let headers = v
        .get("headers")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    fluxhub::elog!("[vodhub] resolve source={sid} headers={headers}");
    Ok(v)
}

// ---------------------------------------------------------------------------
// 入口 ③：直播入口预解析（轮询池 / 301-302 跳转）
// ---------------------------------------------------------------------------

/// 直播入口解析的重试次数。轮询池约 1/4 命中好节点，4 次尝试仍未命中就放弃，
/// 回退原 URL 让 mpv 按原样处理（不因为预解析把本来能播的地址弄坏）。
pub const LIVE_RESOLVE_ATTEMPTS: usize = 4;
/// 单次入口解析的总预算：4 次尝试合计不超过 8 秒，避免起播被长时间卡住。
pub const LIVE_RESOLVE_BUDGET: Duration = Duration::from_secs(8);

/// 响应正文是否像 HLS 播放列表。只认第一行 `#EXTM3U`，容忍 UTF-8 BOM 与前后空白。
/// 坏节点常返回 200 的 HTML/JSON 错误页，不能因为「状态码 200」就把坏地址交给 mpv。
fn looks_like_m3u8(body: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&body[..body.len().min(512)]);
    head.trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with("#EXTM3U")
}

/// 直播入口预解析的纯内核：对轮询入口做有界重试，返回首个「最终 200 且正文是
/// 播放列表」的落地地址。每次尝试都从**原始入口**重新走一遍跳转链（轮询池每次
/// 会落到不同节点），每一跳都过 SSRF 校验；只有整条链走到 200 + `#EXTM3U` 才算成功。
///
/// `fetch` 注入为 `FnMut(&HttpUrl) -> Result<(status, location, body), String>`，
/// 便于离线单测「首跳 302 → 坏节点 404 → 重试 → 好节点 200」与私网跳转拒绝。
pub fn resolve_live_entry_with<F>(
    url: &str,
    allow_private: bool,
    attempts: usize,
    budget: Duration,
    fetch: F,
) -> Result<String, String>
where
    F: FnMut(&HttpUrl) -> Result<(u32, Option<String>, Vec<u8>), String>,
{
    resolve_live_entry_with_abort(url, allow_private, attempts, budget, fetch, &|| false)
}

/// `resolve_live_entry_with` 的可中止版本：每次尝试与每跳前问一次 `abort`，
/// 起播被取消时立即返回，不继续消耗剩余的 8 秒预算。
fn resolve_live_entry_with_abort<F>(
    url: &str,
    allow_private: bool,
    attempts: usize,
    budget: Duration,
    mut fetch: F,
    abort: &dyn Fn() -> bool,
) -> Result<String, String>
where
    F: FnMut(&HttpUrl) -> Result<(u32, Option<String>, Vec<u8>), String>,
{
    let started = Instant::now();
    let mut last_error = String::new();
    for attempt in 1..=attempts.max(1) {
        if abort() {
            return Err("起播已取消".into());
        }
        if attempt > 1 && started.elapsed() >= budget {
            return Err(format!("直播入口解析超过 {}ms 预算", budget.as_millis()));
        }
        let mut current = url.to_string();
        let mut hop_error = None;
        for hop in 0..=MAX_REDIRECTS {
            if abort() {
                return Err("起播已取消".into());
            }
            source_iptv::is_public_url(&current, allow_private)
                .map_err(|e| format!("地址不合法：{e}"))?;
            let u = match parse_http_url(&current) {
                Ok(u) => u,
                Err(e) => {
                    hop_error = Some(e);
                    break;
                }
            };
            let (status, location, body) = match fetch(&u) {
                Ok(v) => v,
                Err(e) => {
                    hop_error = Some(e);
                    break;
                }
            };
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if hop == MAX_REDIRECTS {
                    hop_error = Some("重定向次数过多".into());
                    break;
                }
                let Some(loc) = location else {
                    hop_error = Some(format!("HTTP {status} 缺少 Location"));
                    break;
                };
                current = resolve_redirect(&u, &loc);
                continue;
            }
            if status != 200 {
                hop_error = Some(format!("HTTP {status}"));
                break;
            }
            if !looks_like_m3u8(&body) {
                hop_error = Some("响应不是 HLS 播放列表（缺少 #EXTM3U）".into());
                break;
            }
            return Ok(current);
        }
        last_error = hop_error.unwrap_or_else(|| "重定向次数过多".into());
    }
    Err(format!(
        "直播入口解析失败（尝试 {} 次，{}）：{}",
        attempts.max(1),
        last_error,
        "均未拿到有效播放列表"
    ))
}

/// 起播前预解析：读源配置（SSRF 白名单 / UA）后按有界重试解析入口。
/// 只解析 http(s) 地址；失败返回 Err，由调用方回退原 URL，不破坏本来就正常的源。
pub fn resolve_live_entry(url: &str) -> Result<String, String> {
    let (cfg, _, _) = fluxhub::shell::host_api::source_config_load(source_iptv::PLUGIN_ID)?;
    let user_agent = cfg.limits.user_agent.clone();
    resolve_live_entry_with(
        url,
        cfg.allow_private,
        LIVE_RESOLVE_ATTEMPTS,
        LIVE_RESOLVE_BUDGET,
        |u| {
            request_once(
                u,
                &user_agent,
                HttpMethod::Get,
                &[],
                None,
                (2000, 3000, 3000, 4000),
                256 * 1024,
            )
        },
    )
}

/// 同 `resolve_live_entry`，但允许注入中止判定（`play_open` 的取消失败检查）：
/// 每次尝试 / 每跳前问一次 `abort`，被取消立即收手，不让起播多等满 8 秒预算。
pub fn resolve_live_entry_abortable<A>(url: &str, abort: A) -> Result<String, String>
where
    A: Fn() -> bool,
{
    if abort() {
        return Err("起播已取消".into());
    }
    let (cfg, _, _) = fluxhub::shell::host_api::source_config_load(source_iptv::PLUGIN_ID)?;
    let user_agent = cfg.limits.user_agent.clone();
    resolve_live_entry_with_abort(
        url,
        cfg.allow_private,
        LIVE_RESOLVE_ATTEMPTS,
        LIVE_RESOLVE_BUDGET,
        |u| {
            request_once(
                u,
                &user_agent,
                HttpMethod::Get,
                &[],
                None,
                (2000, 3000, 3000, 4000),
                256 * 1024,
            )
        },
        &abort,
    )
}

/// `live_resolve{url}` → `{ url, resolved, changed }`。
///
/// 纯诊断/预解析命令：只用 WinHTTP 按短超时解析入口，不写任何配置、不碰播放状态。
/// 前端在起播前调用它，把轮询池入口换成真实落地地址；失败就回退原 URL，继续原流程。
pub fn live_resolve(args: &Value) -> Result<Value, String> {
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "缺少 url".to_string())?;
    let resolved = resolve_live_entry(url)?;
    Ok(json!({
        "url": url,
        "resolved": resolved,
        "changed": resolved != url,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本地回环 mock HTTP 服务：每次连接读一个请求交给 `handler` 生成完整响应字节；
    /// 测试结束置 `done` 后 join（最多 6s 兜底）。供流式入口真实 WinHTTP 单测复用。
    fn spawn_http_mock<F>(
        handler: F,
    ) -> (
        String,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    )
    where
        F: Fn(&str) -> Vec<u8> + Send + 'static,
    {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地回环端口");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let done_srv = Arc::clone(&done);
        let handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(6);
            while !done_srv.load(Ordering::SeqCst) && Instant::now() < deadline {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let resp = handler(&req);
                let _ = stream.write_all(&resp);
                let _ = stream.flush();
            }
        });
        (format!("http://127.0.0.1:{port}"), done, handle)
    }

    /// 流式入口（入口 ③）：相对 Location 解析沿用下载侧既有口径（原 download.rs 单测迁入）。
    #[test]
    fn stream_redirect_resolution_preserves_download_semantics() {
        let r = |base: &str, loc: &str| resolve_redirect(&parse_http_url(base).unwrap(), loc);
        assert_eq!(r("https://a/b/c", "https://z/y"), "https://z/y");
        assert_eq!(r("https://a/b/c?x=1", "/root"), "https://a/root");
        assert_eq!(r("http://h:8080/dir/f", "g.bin"), "http://h:8080/dir/g.bin");
        assert_eq!(r("https://a/b", "//cdn.x/y"), "https://cdn.x/y");
    }

    /// 流式入口真实 WinHTTP：跟随相对 302，每一跳都带调用方头，最终 206 的
    /// Content-Length/Content-Range 进 `StreamHead`，原始字节逐块原样交给 `on_chunk`。
    #[test]
    fn stream_get_follows_redirect_and_passes_headers_each_hop() {
        use std::sync::{Arc, Mutex};
        use std::sync::atomic::Ordering;

        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_srv = Arc::clone(&seen);
        let body = vec![0x1f, 0x8b, 0x08, 0x00, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47];
        let body_srv = body.clone();
        let (base, done, handle) = spawn_http_mock(move |req| {
            seen_srv.lock().unwrap().push(req.to_string());
            if req.starts_with("GET /redirect ") {
                b"HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec()
            } else {
                let mut resp = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 10-19/100\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body_srv.len()
                )
                .into_bytes();
                resp.extend_from_slice(&body_srv);
                resp
            }
        });
        let headers = vec![
            ("Accept".to_string(), "*/*".to_string()),
            ("Range".to_string(), "bytes=10-".to_string()),
        ];
        let mut out = Vec::new();
        let mut head_seen: Option<StreamHead> = None;
        let outcome = stream_get(
            &format!("{base}/redirect"),
            "FluxHub-Test/1.0",
            true,
            &headers,
            (2000, 3000, 3000, 4000),
            || None,
            |head| {
                head_seen = Some(head.clone());
                Ok(HeadAction::Read)
            },
            |chunk| {
                out.extend_from_slice(chunk);
                Ok(())
            },
        );
        done.store(true, Ordering::SeqCst);
        let _ = handle.join();

        assert_eq!(outcome, Ok(StreamOutcome::BodyEof));
        let head = head_seen.expect("应收到最终响应头");
        assert_eq!(head.status, 206);
        assert_eq!(head.content_range.as_deref(), Some("bytes 10-19/100"));
        assert_eq!(head.content_length, Some(body.len() as u64));
        assert_eq!(out, body, "原始字节必须原样交给调用方（不解压）");
        let reqs = seen.lock().unwrap();
        assert_eq!(reqs.len(), 2, "应跟随一次相对跳转：{reqs:?}");
        assert!(
            reqs.iter()
                .all(|r| r.to_ascii_lowercase().contains("range: bytes=10-")),
            "每一跳都应带调用方 Range 头：{reqs:?}"
        );
    }

    /// 流式入口边界：SSRF 门禁（allow_private=false 零请求）、`HeadAction::Done` 不读体、
    /// 中途取消保留已交给调用方的块。
    #[test]
    fn stream_get_head_done_pause_and_private_gate() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        // 1) 私网门禁：allow_private=false 时在发请求前就拒绝。
        let err = stream_get(
            "http://127.0.0.1:9/secret",
            "FluxHub-Test/1.0",
            false,
            &[],
            (1000, 1000, 1000, 1000),
            || None,
            |_| Ok(HeadAction::Read),
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(
            matches!(err, StreamError::Failed(ref m) if m.contains("拒绝")),
            "err={err:?}"
        );

        // 2) on_head=Done：不读响应体，按成功结束（对应 416 续传范围已满）。
        let (base, done, handle) = spawn_http_mock(|_req| {
            let mut resp = b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */100\r\nContent-Length: 12\r\nConnection: close\r\n\r\n"
                .to_vec();
            resp.extend_from_slice(b"ignored-body");
            resp
        });
        let mut chunks = 0;
        let mut head_status = 0;
        let out = stream_get(
            &format!("{base}/f"),
            "FluxHub-Test/1.0",
            true,
            &[],
            (2000, 3000, 3000, 4000),
            || None,
            |head| {
                head_status = head.status;
                Ok(HeadAction::Done)
            },
            |_| {
                chunks += 1;
                Ok(())
            },
        );
        done.store(true, Ordering::SeqCst);
        let _ = handle.join();
        assert_eq!(out, Ok(StreamOutcome::HeadDone));
        assert_eq!(head_status, 416);
        assert_eq!(chunks, 0, "HeadDone 后不应再读响应体");

        // 3) 回调轮询到取消：返回 Stopped(Cancel)，已收到的块仍交给调用方写盘。
        let (base, done, handle) = spawn_http_mock(|_req| {
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec()
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_chunk = Arc::clone(&cancel);
        let mut got = Vec::new();
        let out = stream_get(
            &format!("{base}/f"),
            "FluxHub-Test/1.0",
            true,
            &[],
            (2000, 3000, 3000, 4000),
            || cancel.load(Ordering::SeqCst).then_some(StreamAction::Cancel),
            |_| Ok(HeadAction::Read),
            |chunk| {
                got.extend_from_slice(chunk);
                cancel_chunk.store(true, Ordering::SeqCst);
                Ok(())
            },
        );
        done.store(true, Ordering::SeqCst);
        let _ = handle.join();
        assert_eq!(out, Err(StreamError::Stopped(StreamAction::Cancel)));
        assert_eq!(got, b"hello", "取消前已收到的块仍应交给调用方");
    }

    #[test]
    fn download_bytes_rejects_redirect_to_private_host() {
        let mut calls = 0;
        let err = fetch_following_with("http://example.com/epg.xml.gz", false, |_u| {
            calls += 1;
            Ok((
                302,
                Some("http://127.0.0.1:18765/secret".to_string()),
                Vec::new(),
            ))
        })
        .unwrap_err();
        // 首跳发出一次；跳转目标在发请求之前就被 SSRF 门禁拒掉——这正是原来
        // `REDIRECT_POLICY_ALWAYS` 自动跟随时会漏掉的路径。
        assert_eq!(calls, 1, "私网跳转目标绝不能被请求");
        assert!(err.contains("拒绝访问本机/内网地址"), "err = {err}");
    }

    #[test]
    fn download_bytes_follows_public_redirect_then_returns_raw_bytes() {
        let gz = vec![0x1f, 0x8b, 0x08, 0x00, 0x42];
        let mut hops: Vec<String> = Vec::new();
        let got = fetch_following_with("http://epg.example.com/e1.xml.gz", false, |u| {
            hops.push(format!(
                "{}://{}:{}{}",
                if u.secure { "https" } else { "http" },
                u.host,
                u.port,
                u.path
            ));
            if hops.len() == 1 {
                Ok((
                    301,
                    Some("https://cdn.example.com/e1.xml.gz".to_string()),
                    Vec::new(),
                ))
            } else {
                Ok((200, None, gz.clone()))
            }
        })
        .unwrap();
        assert_eq!(hops.len(), 2, "301 后应再请求一次：{hops:?}");
        assert_eq!(hops[1], "https://cdn.example.com:443/e1.xml.gz");
        assert_eq!(got, gz, "必须原样返回字节（gzip 魔数不破坏）");
    }

    #[test]
    fn download_bytes_requires_200() {
        let err = fetch_following_with("http://epg.example.com/e1.xml.gz", false, |_u| {
            Ok((404, None, Vec::new()))
        })
        .unwrap_err();
        assert!(err.contains("需要 200"), "err = {err}");
    }

    /// 差异报告 #7 用的小夹具（与 `{\"ok\":true}` 等价的压缩字节，固定常量不依赖外部工具）：
    /// `ZSTD_FIXTURE` = zstd 帧（20 B，魔数 `28 b5 2f fd` 开头）；
    /// `BROTLI_FIXTURE` = brotli 流（15 B，无魔数，只能按 `Content-Encoding: br` 判）。
    const ZSTD_FIXTURE: [u8; 20] = [
        0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x0b, 0x59, 0x00, 0x00, 0x7b, 0x22, 0x6f, 0x6b, 0x22, 0x3a,
        0x74, 0x72, 0x75, 0x65, 0x7d,
    ];
    const BROTLI_FIXTURE: [u8; 15] = [
        0x0b, 0x05, 0x80, 0x7b, 0x22, 0x6f, 0x6b, 0x22, 0x3a, 0x74, 0x72, 0x75, 0x65, 0x7d, 0x03,
    ];

    #[test]
    fn decode_text_bytes_handles_gzip_zstd_and_passes_plain() {
        use std::io::Write as _;
        // gzip 魔数 → 正常解压
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(b"{\"ok\":true}").unwrap();
        let gz = enc.finish().unwrap();
        assert_eq!(decode_text_bytes(gz, 1024).unwrap(), b"{\"ok\":true}");
        // zstd 魔数 → 正常解压（#7 前是「明确报错」，现在真解）
        assert_eq!(
            decode_text_bytes(ZSTD_FIXTURE.to_vec(), 1024).unwrap(),
            b"{\"ok\":true}"
        );
        // 未压缩 JSON 原样返回
        assert_eq!(decode_text_bytes(b"[1,2]".to_vec(), 1024).unwrap(), b"[1,2]");
        // 魔数是 zstd 但内容截断/损坏 → 明确 zstd 错误，不落入 lossy 乱码再报 JSON 解析失败
        let err = decode_text_bytes(vec![0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x01], 1024).unwrap_err();
        assert!(err.contains("zstd"), "err = {err}");
        // 解压后超上限仍拒绝（gzip / zstd 都守）
        let mut big = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        big.write_all(&vec![b'x'; 4096]).unwrap();
        let big = big.finish().unwrap();
        assert!(decode_text_bytes(big, 1024).unwrap_err().contains("上限"));
        assert!(decode_text_bytes(ZSTD_FIXTURE.to_vec(), 8)
            .unwrap_err()
            .contains("上限"));
    }

    #[test]
    fn decode_body_reads_content_encoding_for_brotli_and_limits() {
        // brotli 无魔数：只有头里声明 br 才解（大小写 / 多 token / 带空白都认）
        assert_eq!(
            decode_body(BROTLI_FIXTURE.to_vec(), Some("br"), 1024).unwrap(),
            b"{\"ok\":true}"
        );
        assert_eq!(
            decode_body(BROTLI_FIXTURE.to_vec(), Some("gzip, BR"), 1024).unwrap(),
            b"{\"ok\":true}"
        );
        // 没有头（或 identity）→ 原样返回，不瞎猜（brotli 无魔数可判）
        assert_eq!(
            decode_body(BROTLI_FIXTURE.to_vec(), None, 1024).unwrap(),
            BROTLI_FIXTURE.to_vec()
        );
        assert_eq!(
            decode_body(b"[1,2]".to_vec(), Some("identity"), 1024).unwrap(),
            b"[1,2]"
        );
        // 魔数优先于头：gzip 体被错标 br 仍按 gzip 解
        use std::io::Write as _;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(b"{\"ok\":true}").unwrap();
        let gz = enc.finish().unwrap();
        assert_eq!(
            decode_body(gz, Some("br"), 1024).unwrap(),
            b"{\"ok\":true}"
        );
        // 头声明 br 但体损坏 → 明确错误（不静默落成乱码）
        let err = decode_body(vec![0xff, 0xff, 0xff], Some("br"), 1024).unwrap_err();
        assert!(err.contains("brotli"), "err = {err}");
        // 解压后超上限 → 拒绝（brotli / zstd 同守）
        assert!(decode_body(BROTLI_FIXTURE.to_vec(), Some("br"), 8)
            .unwrap_err()
            .contains("上限"));
        assert!(decode_body(ZSTD_FIXTURE.to_vec(), Some("zstd"), 8)
            .unwrap_err()
            .contains("上限"));
    }

    #[test]
    fn live_resolve_retries_pool_until_good_node() {
        // 轮询池：第 1 轮跳到坏节点 404，第 2 轮跳到好节点 200 + 播放列表。
        // 每次尝试都从原始入口重新走链，落地地址按请求目标区分（含端口与 token 查询串）。
        let good = "http://192.187.123.50:82/live/cctv6.m3u8?jsbt=token123";
        let mut calls = 0;
        let resolved = resolve_live_entry_with(
            "http://192.151.150.154/live/cctv6hd.m3u8",
            false,
            LIVE_RESOLVE_ATTEMPTS,
            LIVE_RESOLVE_BUDGET,
            |u| {
                calls += 1;
                let target = format!(
                    "{}://{}:{}{}",
                    if u.secure { "https" } else { "http" },
                    u.host,
                    u.port,
                    u.path
                );
                if target == good {
                    return Ok((200, None, b"#EXTM3U\n#EXT-X-VERSION:3\n".to_vec()));
                }
                Ok((302, Some(good.to_string()), Vec::new()))
            },
        )
        .unwrap();
        assert_eq!(
            resolved, good,
            "必须返回好节点的绝对落地地址（含端口与 token）"
        );
        assert_eq!(calls, 2, "入口一次 + 落地一次即成功");
    }

    #[test]
    fn live_resolve_retries_a_bad_node_then_succeeds() {
        // 入口第一次跳到 404 的坏节点（相对 Location），重试后跳到好节点。
        let mut calls = 0;
        let resolved = resolve_live_entry_with(
            "http://pool.example.com/live/x.m3u8",
            false,
            LIVE_RESOLVE_ATTEMPTS,
            LIVE_RESOLVE_BUDGET,
            |_u| {
                calls += 1;
                match calls {
                    1 => Ok((302, Some("/live/dead.m3u8".into()), Vec::new())),
                    2 => Ok((404, None, Vec::new())),
                    3 => Ok((
                        302,
                        Some("http://cdn.example.com/live/real.m3u8".into()),
                        Vec::new(),
                    )),
                    _ => Ok((200, None, b"#EXTM3U\n".to_vec())),
                }
            },
        )
        .unwrap();
        assert_eq!(calls, 4);
        assert_eq!(resolved, "http://cdn.example.com/live/real.m3u8");
    }

    #[test]
    fn live_resolve_rejects_200_html_error_page() {
        let err = resolve_live_entry_with(
            "http://pool.example.com/live/x.m3u8",
            false,
            1,
            LIVE_RESOLVE_BUDGET,
            |_u| Ok((200, None, b"<html>not found</html>".to_vec())),
        )
        .unwrap_err();
        assert!(err.contains("不是 HLS 播放列表"), "err = {err}");
    }

    #[test]
    fn live_resolve_refuses_redirect_to_private_host() {
        let mut calls = 0;
        resolve_live_entry_with(
            "http://pool.example.com/live/x.m3u8",
            false,
            LIVE_RESOLVE_ATTEMPTS,
            LIVE_RESOLVE_BUDGET,
            |_u| {
                calls += 1;
                Ok((
                    302,
                    Some("http://127.0.0.1:8766/secret.m3u8".into()),
                    Vec::new(),
                ))
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1, "私网跳转目标绝不能被请求");
    }

    /// 真机网络集成验证（生产同一条 WinHttp 路径）：
    /// 本地起一个模拟 301/302 轮询池的 HTTP 服务，入口第一次跳到坏节点(404)、
    /// 第二次跳到好节点(200 + HLS 列表)；注入真实 `request_once` 给
    /// `resolve_live_entry_with`，证明「轮询 → 坏节点 → 重试 → 好节点 →
    /// 返回绝对落地地址」整条链在真实网络栈下成立。
    /// `allow_private=true` 仅用于放行 127.0.0.1 回环，不改变解析器逻辑本身。
    #[test]
    fn live_resolve_real_winhttp_local_pool_roundtrip() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地回环端口");
        let port = listener.local_addr().unwrap().port();
        let entry_hits = Arc::new(AtomicUsize::new(0));
        let hits = entry_hits.clone();
        let done = Arc::new(AtomicBool::new(false));
        let done_srv = done.clone();

        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(6);
            while !done_srv.load(Ordering::SeqCst) && Instant::now() < deadline {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .to_string();

                let response = match path.as_str() {
                    "/live/pool.m3u8" => {
                        let n = hits.fetch_add(1, Ordering::SeqCst) + 1;
                        let target = if n == 1 { "bad" } else { "good" };
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/live/{target}.m3u8\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                    }
                    "/live/bad.m3u8" => {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    }
                    "/live/good.m3u8" => {
                        let body =
                            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:10\n#EXTINF:10.0,\nseg0.ts\n";
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    }
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string(),
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let entry = format!("http://127.0.0.1:{port}/live/pool.m3u8");
        let ua = "FluxHub-Verify/1.0";
        // 注入真实 request_once —— 与 play_open / player_cmd load 生产路径同一条 WinHttp 网络栈。
        let resolved = resolve_live_entry_with(
            &entry,
            true, // 仅测试放行回环；生产走公网，allow_private 保持 false
            LIVE_RESOLVE_ATTEMPTS,
            LIVE_RESOLVE_BUDGET,
            |u| {
                request_once(
                    u,
                    ua,
                    HttpMethod::Get,
                    &[],
                    None,
                    (2000, 3000, 3000, 4000),
                    256 * 1024,
                )
            },
        )
        .expect("真实 WinHttp 预解析应成功解析轮询池");

        done.store(true, Ordering::SeqCst);
        let _ = server.join();

        assert_eq!(
            resolved,
            format!("http://127.0.0.1:{port}/live/good.m3u8"),
            "必须返回好节点的绝对落地地址（含端口），而不是入口或坏节点"
        );
        assert_eq!(
            entry_hits.load(Ordering::SeqCst),
            2,
            "入口应被轮询两次：第一次落坏节点、第二次落好节点"
        );
    }

    /// 批 1.5：WinHTTP 错误码 → 结构化类型（超时才可重试，连接失败立即熔断）。
    #[test]
    fn classify_http_error_groups_by_win32_code() {
        let t = classify_http_error("接收响应失败（WinHTTP 错误 12002）".into());
        assert!(matches!(&t, HttpError::Timeout(_)));
        assert!(t.is_retryable());
        for code in [12007u32, 12029, 12030, 12004] {
            let c = classify_http_error(format!("连接主机失败（WinHTTP 错误 {code}）"));
            assert!(matches!(c, HttpError::Connect(_)), "code {code}");
            assert!(!c.is_retryable());
        }
        let o = classify_http_error("读取响应数据失败（WinHTTP 错误 87）".into());
        assert!(matches!(o, HttpError::Other(_)));
        let h = HttpError::Http {
            status: 429,
            body: "rate".into(),
        };
        assert_eq!(h.status(), Some(429));
        assert_eq!(h.to_string(), "HTTP 429：rate");
    }

    #[test]
    fn scene_timeouts_keep_receive_and_clamp_connect() {
        assert_eq!(scene_timeouts(0), DEFAULT_JSON_TIMEOUTS);
        assert_eq!(scene_timeouts(1200), (6000, 1200, 8000, 1200));
        assert_eq!(scene_timeouts(30000), (6000, 8000, 8000, 30000));
        assert_eq!(scene_timeouts(999999).3, 60000);
    }

    #[test]
    fn d7_task_buckets_are_isolated_and_busy_carries_task() {
        // 用相对增量断言：本模块另有真机/回环测试会并发占用 mt 桶。
        let before_aux = deadline_inflight_task(TASK_AI_AUX);
        let before_mt = deadline_inflight_task(TASK_MT);
        let a = acquire(TASK_AI_AUX).unwrap();
        let b = acquire(TASK_AI_AUX).unwrap();
        assert_eq!(deadline_inflight_task(TASK_AI_AUX), before_aux + 2);
        let busy = acquire(TASK_AI_AUX).unwrap_err();
        assert_eq!(busy.busy_task(), Some("ai_aux"), "Busy 带 task 归属（F16）");
        assert!(!busy.is_retryable(), "D3 语义不变：Busy 不重试");
        // ai_aux 两路饱和时，mt 桶仍可正常取配额 → 直播译文不被辅助任务挤成 degraded。
        let c = acquire(TASK_MT).unwrap();
        // 其它回环测试可能并发占 mt 桶，用下界断言「仍取得到配额」即可。
        assert!(
            deadline_inflight_task(TASK_MT) >= before_mt + 1,
            "ai_aux 饱和不挤占 mt 桶"
        );
        assert_eq!(deadline_max_inflight_task(TASK_AI_AUX), 2);
        assert_eq!(deadline_max_inflight_task(TASK_MT), 8);
        assert_eq!(deadline_max_inflight(), 8);
        drop(a);
        drop(b);
        drop(c);
        assert_eq!(
            deadline_inflight_task(TASK_AI_AUX),
            before_aux,
            "Drop 归还配额"
        );
        // mt 桶可能被并行的回环测试占用，只断言本测试的配额已归还。
        assert!(deadline_inflight_task(TASK_MT) <= before_mt + 1);
    }

    #[test]
    fn d7_unknown_task_normalizes_to_mt_and_snapshot_is_readable() {
        let g = acquire("unknown").unwrap();
        assert_eq!(deadline_max_inflight_task("unknown"), 8);
        assert_eq!(deadline_inflight(), deadline_inflight_task(TASK_MT));
        let snap = deadline_inflight_snapshot();
        assert!(snap["mt"].is_number() && snap["ai_aux"].is_number());
        assert_eq!(deadline_max_snapshot()["ai_aux"], 2);
        drop(g);
        // 老格式 / 测试注入的 Busy 无 task=，调用方按 mt 兜底。
        assert_eq!(HttpError::Busy("cap".into()).busy_task(), None);
        assert_eq!(
            HttpError::Busy("在途请求已达 2 路上限（task=ai_aux）".into()).busy_task(),
            Some("ai_aux")
        );
    }

    #[test]
    fn looks_like_m3u8_handles_bom_and_rejects_json() {
        assert!(looks_like_m3u8("\u{feff}  #EXTM3U\n".as_bytes()));
        assert!(!looks_like_m3u8(b"{\"error\":\"gone\"}"));
    }

    /// F10 残余：跨线程取消令牌的所有权状态机（句柄只被关闭一次、取消粘性）。
    #[test]
    fn f10_cancel_token_state_machine_hands_off_handle_ownership_once() {
        let fake = 0x10 as *mut c_void;
        // 正常路径：attach → detach 归还工作线程；此后 cancel 拿不到句柄、只把令牌置为粘性取消。
        let t = CancelToken::new();
        assert!(t.attach(fake));
        assert!(!t.is_cancelled());
        assert!(!t.detach(), "未取消时句柄仍归工作线程关闭");
        assert!(!t.cancel(), "已 detach 后取消不应再关句柄");
        assert!(t.is_cancelled(), "取消是粘性的：之后不得再发新请求");
        assert!(!t.attach(fake), "Cancelled 后 attach 必须失败");
        assert!(t.take_armed().is_none());
        // 取消先到（Idle → Cancelled）：不持有句柄，之后 attach 失败。
        let t = CancelToken::new();
        assert!(!t.cancel());
        assert!(!t.attach(fake));
        // 取消接管（Armed → Cancelled）：句柄只被取走一次；工作线程 detach 得知所有权已转移。
        let t = CancelToken::new();
        assert!(t.attach(fake));
        assert_eq!(t.take_armed(), Some(fake));
        assert!(t.detach(), "所有权已归取消方，工作线程不得再关闭");
        assert!(t.take_armed().is_none(), "句柄只能被取走一次（不双关）");
        assert!(!t.attach(fake));
    }

    /// F10 残余端到端验证：慢后端阻塞同步 WinHTTP 调用时，watchdog 超时跨线程关闭请求句柄，
    /// 工作线程立即退出归还 `ai_aux` 在途配额（不再等 WinHTTP 自身 20s 超时）。
    /// 覆盖两个阻塞点：① 响应头未回（Send/Receive 阻塞）；② 响应体读一半卡住（WinHttpReadData 阻塞）。
    #[test]
    fn f10_deadline_watchdog_cancels_stalled_request_and_releases_ai_aux_slot() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        fn wait_released(before: usize) -> bool {
            let deadline = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < deadline {
                if deadline_inflight_task(TASK_AI_AUX) <= before {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            deadline_inflight_task(TASK_AI_AUX) <= before
        }

        // 对端被取消断开的确认（mpsc 回传耗时）；确认后 server 线程再持有 listener 1.2s，
        // 避免单连接测试服务器提前释放监听端口 → 被 `deadline_error` 的 loopback bind 误判无监听。
        // ---- 阶段 ①：只有请求到达、不回任何响应（阻塞在同步发送/接收） ----
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (gap_tx, gap_rx) = mpsc::channel::<Duration>();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            s.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
            let t0 = Instant::now();
            let mut brief = [0u8; 32];
            let gap = loop {
                match s.read(&mut brief) {
                    Ok(0) => break t0.elapsed(),
                    Ok(_) => continue,
                    Err(_) => break t0.elapsed(),
                }
            };
            let _ = gap_tx.send(gap);
            std::thread::sleep(Duration::from_millis(1200));
        });
        let before = deadline_inflight_task(TASK_AI_AUX);
        let url = format!("http://127.0.0.1:{port}/slow");
        let t0 = Instant::now();
        let r = post_json_deadline_task(
            &url,
            None,
            None,
            "FluxHub-F10Verify/1.0",
            true,
            4096,
            300,
            TASK_AI_AUX,
        );
        let elapsed = t0.elapsed();
        assert!(
            matches!(r, Err(HttpError::Timeout(_))),
            "应在 deadline 判 Timeout：{r:?}"
        );
        assert!(
            elapsed < Duration::from_millis(2000),
            "watchdog 应按期返回，实际 {elapsed:?}"
        );
        assert!(
            wait_released(before),
            "取消耗时后工作线程应立即归还 ai_aux 配额（不等 WinHTTP 超时）"
        );
        let srv_gap = gap_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("对端应感知连接被断开");
        assert!(
            srv_gap < Duration::from_millis(2000),
            "取消应尽快断开连接，对端实际等 {srv_gap:?}"
        );

        // ---- 阶段 ②：响应头 + 部分正文已到，剩余正文永久卡住（阻塞在 WinHttpReadData） ----
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (gap_tx, gap_rx) = mpsc::channel::<Duration>();
        let srv2 = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\n\r\nabc")
                .unwrap();
            s.flush().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
            let t0 = Instant::now();
            let mut brief = [0u8; 32];
            let gap = loop {
                match s.read(&mut brief) {
                    Ok(0) => break t0.elapsed(),
                    Ok(_) => continue,
                    Err(_) => break t0.elapsed(),
                }
            };
            let _ = gap_tx.send(gap);
            std::thread::sleep(Duration::from_millis(1200));
        });
        let before = deadline_inflight_task(TASK_AI_AUX);
        let url = format!("http://127.0.0.1:{port}/partial");
        let t0 = Instant::now();
        let r = post_json_deadline_task(
            &url,
            None,
            None,
            "FluxHub-F10Verify/1.0",
            true,
            4096,
            300,
            TASK_AI_AUX,
        );
        let elapsed = t0.elapsed();
        assert!(
            matches!(r, Err(HttpError::Timeout(_))),
            "读体阻塞同样按 deadline 判 Timeout：{r:?}"
        );
        assert!(
            elapsed < Duration::from_millis(2000),
            "watchdog 应按期返回，实际 {elapsed:?}"
        );
        assert!(
            wait_released(before),
            "读体阻塞被取消后也应立即归还 ai_aux 配额"
        );
        let srv_gap = gap_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("对端应感知连接被断开");
        assert!(
            srv_gap < Duration::from_millis(2000),
            "取消应尽快断开连接，对端实际等 {srv_gap:?}"
        );
        srv.join().expect("server 线程正常结束");
        srv2.join().expect("server 线程正常结束");
    }

    /// F10 残余竞态压测：工作线程在请求各阶段（连接前/发送/收头/读体/解析）被另一线程随机
    /// 时刻关闭请求句柄（0–25ms），检查不崩溃、不卡死、worker 均迅速返回。
    /// 轮数可用环境变量 `F10_STRESS_N` 覆盖（默认 30；发版前手动跑过 300 轮）。
    #[test]
    fn f10_cancel_close_race_stress() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let mut max_worker_ms = 0u128;
        let n_rounds: u64 = std::env::var("F10_STRESS_N")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30);
        for i in 0..n_rounds {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let mut seed = i
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            seed ^= seed >> 33;
            seed = seed.wrapping_mul(0xff51afd7ed558ccd);
            seed ^= seed >> 33;
            let srv_delay = Duration::from_millis((seed % 12) as u64);
            let cancel_delay = Duration::from_micros(((seed >> 8) % 25_000) as u64);
            let srv = std::thread::spawn(move || {
                // 取消可能发生在连接建立前：非阻塞 accept 限时，避免测试自己死等。
                listener.set_nonblocking(true).unwrap();
                let deadline = Instant::now() + Duration::from_millis(1500);
                let mut conn = None;
                while Instant::now() < deadline {
                    match listener.accept() {
                        Ok((s, _)) => {
                            conn = Some(s);
                            break;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(_) => break,
                    }
                }
                if let Some(mut s) = conn {
                    s.set_nonblocking(false).ok();
                    let _ = s.set_read_timeout(Some(Duration::from_millis(400)));
                    let _ = s.set_write_timeout(Some(Duration::from_millis(400)));
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf);
                    if !srv_delay.is_zero() {
                        std::thread::sleep(srv_delay);
                    }
                    let _ = s.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    );
                    let _ = s.flush();
                }
            });
            let (tx, rx) = mpsc::channel::<usize>();
            let worker = std::thread::spawn(move || unsafe {
                let agent = wide("FluxHub-F10Stress/1.0");
                let host = wide("127.0.0.1");
                let verb = wide("GET");
                let path = wide("/race");
                let session = WinHttpOpen(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                );
                if session.is_null() {
                    return 0u128;
                }
                let connect = WinHttpConnect(session, host.as_ptr(), port, 0);
                if connect.is_null() {
                    WinHttpCloseHandle(session);
                    return 0u128;
                }
                let req = WinHttpOpenRequest(
                    connect,
                    verb.as_ptr(),
                    path.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                );
                if req.is_null() {
                    WinHttpCloseHandle(connect);
                    WinHttpCloseHandle(session);
                    return 0u128;
                }
                WinHttpSetTimeouts(req, 2000, 3000, 3000, 3000);
                let _ = tx.send(req as usize);
                let t0 = Instant::now();
                let sent = WinHttpSendRequest(req, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0);
                if sent != 0 && WinHttpReceiveResponse(req, std::ptr::null_mut()) != 0 {
                    let mut code: u32 = 0;
                    let mut len: u32 = 4;
                    let q = WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        std::ptr::null(),
                        &mut code as *mut u32 as *mut c_void,
                        &mut len,
                        std::ptr::null_mut(),
                    );
                    if q != 0 {
                        let mut out = Vec::new();
                        let mut buf = [0u8; 1024];
                        loop {
                            let mut got = 0u32;
                            let ok = WinHttpReadData(
                                req,
                                buf.as_mut_ptr() as *mut c_void,
                                buf.len() as u32,
                                &mut got,
                            );
                            if ok == 0 || got == 0 {
                                break;
                            }
                            out.extend_from_slice(&buf[..got as usize]);
                            if out.len() >= 1024 {
                                break;
                            }
                        }
                    }
                }
                // req 由关闭方关闭（主线程），worker 只关 session/connect，避免双关。
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                t0.elapsed().as_millis()
            });
            let req = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("worker 应已创建请求");
            std::thread::sleep(cancel_delay);
            let closed = unsafe { WinHttpCloseHandle(req as *mut c_void) };
            assert!(closed != 0, "第 {i} 轮 WinHttpCloseHandle 应成功");
            let worker_ms = worker.join().expect("worker 线程不得崩溃");
            let _ = srv.join();
            assert!(
                worker_ms < 1500,
                "第 {i} 轮关闭句柄后 worker 应迅速返回，实际 {worker_ms}ms"
            );
            max_worker_ms = max_worker_ms.max(worker_ms);
        }
        eprintln!("F10 stress {n_rounds} rounds ok, max_worker_ms={max_worker_ms}");
    }

    // ---- P1-1：日账只在真正发出之前扣，拒绝/Busy/缓存命中不虚耗 ----
    static USAGE_CALLS: AtomicUsize = AtomicUsize::new(0);
    const USAGE_TASK: &str = crate::ai_guard::TEST_USAGE_TASK;
    type TestConsumeFn = crate::ai_guard::TestConsumeFn;

    fn counting_consume(_task: &str, _endpoint: &str) -> Result<bool, crate::ai_guard::GuardError> {
        USAGE_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }

    /// 锁守卫作为字段：Drop::drop 里先清钩子，之后字段才析构、锁才释放，
    /// 杜绝「前一个用例清钩子」落在下一个用例中途。
    #[allow(dead_code)] // 字段只用于持有锁，Drop 里不需要读它
    struct UsageHooks(std::sync::MutexGuard<'static, ()>);
    impl Drop for UsageHooks {
        fn drop(&mut self) {
            crate::ai_guard::set_test_consume(None);
        }
    }
    fn usage_hooks(consume: Option<TestConsumeFn>) -> UsageHooks {
        let serial = crate::ai_guard::CLOUD_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        USAGE_CALLS.store(0, Ordering::SeqCst);
        crate::ai_guard::set_test_consume(consume);
        UsageHooks(serial)
    }

    /// 回环 mock server：每轮回一个最短 200 响应，返回实际收到的连接数。
    fn usage_mock_server(rounds: usize) -> (u16, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            for _ in 0..rounds {
                let Ok((mut s, _)) = listener.accept() else { break };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let body = "{\"ok\":true}";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
            }
        });
        (port, handle)
    }

    #[test]
    fn usage_is_charged_exactly_once_only_before_real_http_send() {
        let _hooks = usage_hooks(Some(counting_consume));
        let (port, srv) = usage_mock_server(2);
        let url = format!("http://127.0.0.1:{port}/v1");
        // 同步路径（receive_ms=0）与 watchdog 路径都只在发送前 +1。
        for ms in [0, 1200] {
            let out = post_json_deadline_task(
                &url,
                None,
                Some("{}"),
                "FluxHub-Usage/1.0",
                true,
                4096,
                ms,
                USAGE_TASK,
            );
            assert!(out.is_ok(), "ms={ms}：{out:?}");
        }
        let _ = srv.join();
        assert_eq!(USAGE_CALLS.load(Ordering::SeqCst), 2, "正常外发每次 +1");
    }

    #[test]
    fn busy_ssrf_and_bad_url_never_charge_usage() {
        let _hooks = usage_hooks(Some(counting_consume));
        // ① URL 解析失败（allow_private=true 跳过 SSRF）。
        let e = post_json_deadline_task(
            "not-a-url",
            None,
            Some("{}"),
            "ua",
            true,
            4096,
            0,
            USAGE_TASK,
        )
        .unwrap_err();
        assert!(matches!(e, HttpError::Connect(_)), "解析失败：{e:?}");
        // ② SSRF 拒绝私网端点。
        let e = post_json_deadline_task(
            "http://127.0.0.1:8080/v1",
            None,
            Some("{}"),
            "ua",
            false,
            4096,
            0,
            USAGE_TASK,
        )
        .unwrap_err();
        assert!(matches!(e, HttpError::Connect(_)), "SSRF 拒绝：{e:?}");
        // ③ 在途桶满 → Busy（acquire 在扣账之前）。
        let guards: Vec<_> = (0..MT_MAX_INFLIGHT)
            .map(|_| acquire(USAGE_TASK).unwrap())
            .collect();
        let e = post_json_deadline_task(
            "http://127.0.0.1:8080/v1",
            None,
            Some("{}"),
            "ua",
            true,
            4096,
            1000,
            USAGE_TASK,
        )
        .unwrap_err();
        assert!(matches!(e, HttpError::Busy(_)), "Busy：{e:?}");
        drop(guards);
        assert_eq!(USAGE_CALLS.load(Ordering::SeqCst), 0, "拒绝/Busy 一律不扣账");
    }

    #[test]
    fn daily_cap_blocks_before_http_and_cache_hit_never_spend_budget() {
        let _hooks = usage_hooks(Some(counting_consume));
        // ① 超限：扣账在发送前返回 DailyCap，不应出现任何 WinHTTP 连接错误。
        fn cap_consume(_t: &str, _e: &str) -> Result<bool, crate::ai_guard::GuardError> {
            USAGE_CALLS.fetch_add(1, Ordering::SeqCst);
            Err(crate::ai_guard::GuardError::DailyCap)
        }
        crate::ai_guard::set_test_consume(Some(cap_consume));
        let url = "http://127.0.0.1:1/v1"; // 端口 1 无监听：若真发出必然是 Connect 错误
        let err = post_json_deadline_task(url, None, Some("{}"), "ua", true, 4096, 0, USAGE_TASK)
            .unwrap_err();
        assert_eq!(err.to_string(), "daily-cap", "超限必须在 HTTP 发送之前拦截");
        assert_eq!(USAGE_CALLS.load(Ordering::SeqCst), 1);

        // ② 缓存命中在 `ai_derived.rs:284` 短路，不进 HTTP 入口，绝不扣账。
        USAGE_CALLS.store(0, Ordering::SeqCst);
        crate::ai_guard::set_test_consume(Some(counting_consume));
        let cfg = crate::translate_online::CloudCfg {
            provider: "openai".into(),
            endpoint: url.into(),
            api_key: String::new(),
            model: "test".into(),
            allow_private: true,
        };
        let prompt_key = "p0-usage-cache-hit";
        // P1：本地回环（候选 C / local_only）结果的缓存键标签是 `ai-derived-local`，
        // 与在线档 `ai-derived` 分开——本地结果绝不写进在线键。
        let key = crate::backend_router::cache_key_task(
            "summary",
            prompt_key,
            "ai",
            "ai",
            crate::backend_router::AUX_KEY_LOCAL,
            &cfg,
        );
        assert!(crate::backend_router::prod().cache_store(key, "缓存摘要".into()));
        let out = crate::ai_derived::infer_cached_with_cfg(
            &cfg,
            "summary",
            prompt_key,
            "s",
            "u",
            1000,
            crate::live_state::current_gen(),
        );
        assert!(matches!(out, crate::ai_derived::InferOutcome::Hit(_)), "{out:?}");
        assert_eq!(USAGE_CALLS.load(Ordering::SeqCst), 0, "缓存命中不扣账");
    }

    /// 多跳 302 mock server：前 `redirects` 轮回 Location（模板里 PORT 替换为实际端口），
    /// 最后一轮回 200；记录每轮收到的请求首行与 Authorization 头。
    /// 绑 `0.0.0.0` 让 `127.0.0.2` / `127.0.0.3` 这类「非回环（ai_guard 口径）」
    /// 目标也能落到本机，从而无需真实公网即可验证逐跳开关、日账与 Bearer 行为。
    fn redirect_mock_server(
        location_template: &str,
        redirects: usize,
        expect_conns: usize,
    ) -> (u16, std::thread::JoinHandle<Vec<(String, String)>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let loc = location_template.replace("PORT", &port.to_string());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for n in 0..expect_conns {
                let Ok((mut s, _)) = listener.accept() else { break };
                let mut req = String::new();
                let mut buf = [0u8; 1024];
                for _ in 0..4 {
                    let read = s.read(&mut buf).unwrap_or(0);
                    if read == 0 { break; }
                    req.push_str(&String::from_utf8_lossy(&buf[..read]));
                    if req.contains("\r\n\r\n") { break; }
                }
                let first_line = req.lines().next().unwrap_or("").to_string();
                let auth = req
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                    .map(|l| l.to_string())
                    .unwrap_or_default();
                seen.push((first_line, auth));
                let resp = if n < redirects {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                } else {
                    let body = "{\"ok\":true}";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = s.write_all(resp.as_bytes());
            }
            seen
        });
        (port, handle)
    }

    #[test]
    fn redirect_to_public_is_blocked_when_cloud_off_with_zero_external_send() {
        let _hooks = usage_hooks(Some(counting_consume));
        // 公网不可达地址：若第二跳真发出，错误会是 Connect/Timeout 而非 cloud-ai-disabled。
        let (port, srv) = redirect_mock_server("http://93.184.216.34:9/v1", 1, 1);
        let url = format!("http://127.0.0.1:{port}/v1");
        // 非 TEST_USAGE_TASK 走真实 cloud_enabled()（单测进程默认 false）。
        let err = post_json_deadline_task(
            &url, Some("secret-token"), Some("{}"), "ua", true, 4096, 0, "mt",
        )
        .unwrap_err();
        assert_eq!(err.to_string(), crate::ai_guard::ERR_CLOUD_DISABLED, "{err}");
        let seen = srv.join().unwrap();
        assert_eq!(seen.len(), 1, "只有首跳回环到达本地服务，公网跳零外发");
        assert_eq!(USAGE_CALLS.load(Ordering::SeqCst), 0, "被拒不扣账");
    }

    #[test]
    fn redirect_to_non_loopback_charges_once_and_drops_bearer_cross_host() {
        // 模拟生产口径：回环不扣账，非回环（127.0.0.2/127.0.0.3）扣一次。
        fn loopback_free_consume(
            _task: &str,
            endpoint: &str,
        ) -> Result<bool, crate::ai_guard::GuardError> {
            if crate::ai_guard::is_loopback(endpoint) {
                return Ok(false);
            }
            USAGE_CALLS.fetch_add(1, Ordering::SeqCst);
            Ok(true)
        }
        let _hooks = usage_hooks(Some(loopback_free_consume));
        let (port, srv) =
            redirect_mock_server("http://127.0.0.2:PORT/v1/public", 2, 3);
        let url = format!("http://127.0.0.1:{port}/v1");
        let out = post_json_deadline_task(
            &url, Some("secret-token"), Some("{}"), "ua", true, 4096, 0, USAGE_TASK,
        );
        assert!(out.is_ok(), "{out:?}");
        let seen = srv.join().unwrap();
        assert_eq!(seen.len(), 3, "首跳回环 + 两跳非回环共 3 次请求");
        assert!(seen[0].1.contains("Bearer secret-token"), "首跳携带 Bearer");
        assert!(seen[1].1.is_empty(), "跨 host 302 不得携带首跳 Bearer");
        assert!(seen[2].1.is_empty(), "后续跨 host 跳同样不得携带 Bearer");
        assert_eq!(USAGE_CALLS.load(Ordering::SeqCst), 1, "公网跳扣一次，后续跳不重复扣");
    }

    #[test]
    fn redirect_hop_preflight_enforces_ssrf_on_private_target() {
        // 302 到私网目标：逐跳 SSRF 门禁拒在发请求之前（首跳公网可过，私网跳转过不了）。
        let mut charged = false;
        let u = hop_preflight("http://public.example.com/v1", false, None, &mut charged).unwrap();
        assert_eq!(u.host, "public.example.com");
        let err =
            hop_preflight("http://127.0.0.1:8080/secret", false, None, &mut charged).unwrap_err();
        assert!(matches!(err, HttpError::Connect(_)), "{err:?}");
        assert!(err.to_string().contains("拒绝访问本机/内网地址"), "{err}");
        assert!(!charged);
    }

    #[test]
    fn relay_probe_counts_extinf_and_validates_input() {
        let m3u = "#EXTM3U\n#EXTINF:-1 tvg-id=\"c1\" group-title=\"央视\",CCTV-1\nhttp://a/1\n  #EXTINF:-1,CCTV-2\nhttp://a/2\n";
        let st = count_m3u_channels(m3u);
        assert_eq!(st.lines, 2, "缩进的 #EXTINF 也要算一行");
        assert_eq!(st.no_id, 1, "没写 tvg-id 的那行计为无 id");
        assert_eq!(st.channels, 2, "有 id 的 1 个 + 无 id 的 1 个");
        assert_eq!(count_m3u_channels("#EXTM3U\n").lines, 0);
        let err = source_relay_probe(&json!({})).unwrap_err();
        assert!(err.contains("缺少 url"), "{err}");
    }

    /// R66：中枢对同一频道可给多行（缺省上限 3），客户端内核按 `tvg-id` 合并成一个频道。
    /// 探测摘要必须按「唯一 tvg-id」报频道数，否则用户看到 3 个、列表里只有 1 个。
    #[test]
    fn m3u_channel_count_merges_relay_multi_line_per_channel() {
        // 取 Relay `/sub/m3u` 真实形态：同频道三行、tvg-id 是稳定键 `rh:…`。
        let body = "\u{feff}#EXTM3U\n\
                    #EXTINF:-1 tvg-id=\"rh:综合频道|央视\" tvg-logo=\"\" group-title=\"央视\",综合频道\nhttp://a/1.m3u8\n\
                    #EXTINF:-1 tvg-id=\"rh:综合频道|央视\" tvg-logo=\"\" group-title=\"央视\",综合频道\nhttp://b/1.m3u8\n\
                    #EXTINF:-1 tvg-id=\"rh:综合频道|央视\" tvg-logo=\"\" group-title=\"央视\",综合频道\nhttp://c/1.m3u8\n\
                    #EXTINF:-1 tvg-id=\"rh:卫视|卫视\" group-title=\"卫视\",卫视\nhttp://d/1.m3u8\n";
        let st = count_m3u_channels(body);
        assert_eq!(st.lines, 4, "行数仍是 4");
        assert_eq!(st.channels, 2, "唯一 tvg-id 只有 2 个，导入后列表就是 2 条");
        assert_eq!(st.no_id, 0);

        // 无 tvg-id 的源：每行退化成按标题建键，各算一个频道；并单独报 noTvgId 便于提示。
        let bare = "#EXTM3U\n#EXTINF:-1,甲\nhttp://a/1\n#EXTINF:-1,乙\nhttp://a/2\n";
        let st = count_m3u_channels(bare);
        assert_eq!((st.lines, st.channels, st.no_id), (2, 2, 2));

        // 无引号写法的 tvg-id 也要取到值（少数源如此）。
        let unquoted = "#EXTM3U\n#EXTINF:-1 tvg-id=c9 group-title=\"x\",台\nhttp://a/1\n";
        assert_eq!(extinf_tvg_id("#EXTINF:-1 tvg-id=c9 group-title=\"x\",台").as_deref(), Some("c9"));
        assert_eq!(count_m3u_channels(unquoted).channels, 1);
        // 空值算「无 id」，不能把两个空 tvg-id 的行合并成一个频道。
        let empty = "#EXTM3U\n#EXTINF:-1 tvg-id=\"\" ,甲\nhttp://a/1\n#EXTINF:-1 tvg-id=\"\",乙\nhttp://a/2\n";
        let st = count_m3u_channels(empty);
        assert_eq!((st.channels, st.no_id), (2, 2));
    }

    #[test]
    fn catalog_stats_reads_existing_fields_only() {
        // 取 Relay `/sub/catalog.json` 真实结构：{app,version,count,items:[CatalogEntry…]}。
        let body = r#"{
  "app": "FluxHub Relay",
  "version": "0.1.0",
  "count": 3,
  "items": [
    {"id":"rh:cctv-1|央视","title":"CCTV-1","group":"央视","url":"http://a/1",
     "alt_urls":["http://a/2"],"hint_kind":"live","score":0.9,"status":"ok","source_id":"s1"},
    {"id":"rh:cctv-2|央视","title":"CCTV-2","group":"央视","url":"http://a/3",
     "hint_kind":"live","score":0.5,"status":"pending","source_id":"s1"},
    {"id":"rh:电影|点播","title":"电影","group":"点播","url":"http://a/4",
     "hint_kind":"movie","score":0.4,"status":"bad","source_id":"s2"}
  ]
}"#;
        let (st, dist) = parse_catalog_stats(body).expect("应能解析目录");
        assert_eq!(st.channels, 3);
        assert_eq!(st.live, 2, "只按 hint_kind=live 计直播");
        assert_eq!(st.with_alt, 1, "只有 alt_urls 非空的条目算带备选");
        assert_eq!(st.status_ok, 1);
        assert_eq!(dist.get("ok"), Some(&1));
        assert_eq!(dist.get("pending"), Some(&1));
        assert_eq!(dist.get("bad"), Some(&1));

        // 缺 items / 非 JSON / 空数组的边界。
        assert!(parse_catalog_stats(r#"{"app":"FluxHub Relay"}"#).is_none());
        assert!(parse_catalog_stats("not json").is_none());
        let (empty, dist) = parse_catalog_stats(r#"{"items":[]}"#).unwrap();
        assert_eq!(empty.channels, 0);
        assert!(dist.is_empty());

        // 状态缺失归入 unknown，且不影响其它统计。
        let (miss, dist) =
            parse_catalog_stats(r#"{"items":[{"hint_kind":"live","status":""}]}"#).unwrap();
        assert_eq!(miss.channels, 1);
        assert_eq!(dist.get("unknown"), Some(&1));
    }

    /// 真机联调（`#[ignore]`）：对着真实 Relay 实例跑一遍两条订阅出口，
    /// 证明「客户端真的能把中枢发的东西读进来」，而不只是单测里的假报文。
    ///
    /// 用法：先起中枢实例，再设 `FLUXHUB_E2E_RELAY=http://127.0.0.1:18787`
    /// 与 `FLUXHUB_E2E_KEY=<签发到的订阅 key>`，然后
    /// `cargo test relay_e2e_live -- --ignored --nocapture`。
    #[test]
    #[ignore = "真机联调：需要运行中的 Relay 实例与已签发的订阅 key"]
    fn relay_e2e_live_m3u_and_catalog_agree() {
        let base = match std::env::var("FLUXHUB_E2E_RELAY") {
            Ok(v) if !v.trim().is_empty() => v.trim().trim_end_matches('/').to_string(),
            _ => return,
        };
        let key = match std::env::var("FLUXHUB_E2E_KEY") {
            Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
            _ => return,
        };

        let m = source_relay_probe(&json!({
            "url": format!("{base}/sub/m3u?key={key}"),
            "allowPrivate": true,
        }))
        .expect("m3u 探测不应报错");
        assert_eq!(m["online"], true, "m3u 出口未在线: {m}");
        assert_eq!(m["format"], "m3u");
        let m3u_channels = m["channels"].as_u64().unwrap_or(0);
        assert!(m3u_channels >= 1, "m3u 出口频道数应 ≥1，实际 {m3u_channels}");

        let c = source_relay_probe(&json!({
            "url": format!("{base}/sub/catalog.json?key={key}"),
            "allowPrivate": true,
            "format": "catalog",
        }))
        .expect("catalog 探测不应报错");
        assert_eq!(c["online"], true, "catalog 出口未在线: {c}");
        assert_eq!(c["format"], "catalog");
        // 两条出口各自独立生成的清单，频道数必须一致；不一致就是两端口径又裂了。
        assert_eq!(
            c["channels"].as_u64().unwrap_or(0),
            m3u_channels,
            "m3u 与 catalog 频道数不一致: {m} vs {c}"
        );
        assert!(c["statusDist"].is_object(), "statusDist 应是对象: {c}");
        println!("m3u={m}\ncatalog={c}");

        // ---- R76：不只比「频道数」，比「同一个频道在两条出口是不是同一件事」----
        //
        // 上面那条断言只能证明两边条数相等：两条出口各自错成同一个样子时它照样绿。
        // 这里拉原始文本，用客户端**真正的**解析器各建一份 id → 线路 的映射再对账。
        // 真机才跑（`#[ignore]` + 环境变量），所以不会拖慢常规回归。
        let m3u_text = String::from_utf8(
            download_bytes_with(&format!("{base}/sub/m3u?key={key}"), "FluxHub/1.0", 8 << 20, true)
                .expect("下载 /sub/m3u 失败"),
        )
        .expect("m3u 不是 UTF-8");
        let m3u_items = fluxhub::plugins::core_m3u::parse_m3u(&m3u_text);
        assert!(!m3u_items.is_empty(), "客户端解析器从 m3u 里一个条目都没读出来");

        let cat_text = String::from_utf8(
            download_bytes_with(
                &format!("{base}/sub/catalog.json?key={key}"),
                "FluxHub/1.0",
                16 << 20,
                true,
            )
            .expect("下载 /sub/catalog.json 失败"),
        )
        .expect("catalog 不是 UTF-8");
        let cat: serde_json::Value = serde_json::from_str(&cat_text).expect("catalog 不是 JSON");
        let cat_items = cat["items"].as_array().expect("catalog 缺 items 数组");

        // ① 身份键集合必须逐字相等（R65/R67 的落地口径：tvg-id == catalog id）。
        let mut m3u_ids: Vec<&str> = m3u_items.iter().map(|i| i.id.as_str()).collect();
        m3u_ids.sort_unstable();
        m3u_ids.dedup();
        let mut cat_ids: Vec<&str> = cat_items
            .iter()
            .filter_map(|e| e["id"].as_str())
            .collect();
        cat_ids.sort_unstable();
        cat_ids.dedup();
        assert_eq!(
            m3u_ids, cat_ids,
            "m3u 的 tvg-id 集合与 catalog 的 id 集合不一致\nm3u={m3u_ids:?}\ncatalog={cat_ids:?}"
        );

        // ② 流类型同键同值（R72）：中枢把 kind 归一后写两边，客户端两个解析器读出来必须一致。
        for e in cat_items {
            let Some(id) = e["id"].as_str() else { continue };
            let want = e["hint_kind"].as_str().unwrap_or("");
            let expect = fluxhub::seam::SourceKind::from_hint(want);
            let got: Vec<Option<&str>> = m3u_items
                .iter()
                .filter(|i| i.id == id)
                .map(|i| Some(i.kind.as_str()))
                .collect();
            match expect {
                // `epg` 不是可播内容：m3u 侧整条不出现（R72 的口径），catalog 侧照写类型。
                None => assert!(
                    got.is_empty(),
                    "{id} 的 hint_kind={want:?} 不该进可播清单，m3u 侧却读出了 {got:?}"
                ),
                Some(k) => {
                    assert!(!got.is_empty(), "{id} 在 catalog 里有、m3u 里没有");
                    let k = k.as_str();
                    assert!(
                        got.iter().all(|g| *g == Some(k)),
                        "{id} 的 hint_kind={want:?}（归一成 {k}）与 m3u 的 fluxhub-kind 不一致: {got:?}"
                    );
                }
            }
        }

        // ③ 选优一致（R74a）：catalog 的主地址应等于 m3u 里该频道的第一条。
        // 两边都按 `line_rank` 排，主地址若不等，说明有一侧还在按入库顺序。
        for e in cat_items {
            let Some(id) = e["id"].as_str() else { continue };
            let Some(main) = e["url"].as_str() else { continue };
            let first = m3u_items.iter().find(|i| i.id == id).map(|i| i.url.as_str());
            assert_eq!(
                first,
                Some(main),
                "{id} 两边的主地址不一致（catalog 选了 {main}，m3u 第一条是 {first:?}）"
            );
        }

        // ③b 线路序列是「前缀关系」（R79）。两个出口对同一频道给几条线是**刻意不同**的：
        // catalog 全给（条目带 status/score，消费者能自己挑），m3u 受
        // RELAY_SUB_MAX_LINKS_PER_CHANNEL 收敛（缺省 3，且 m3u 出口不带任何诊断，只能靠顺序）。
        // 条数可以不同，但 m3u 必须是 catalog 线路序列的前缀——否则同一份订阅走 catalog
        // 导入和走 m3u 导入会拿到不同的主地址和不同的备线集合。
        for e in cat_items {
            let Some(id) = e["id"].as_str() else { continue };
            let mut cat_lines: Vec<&str> = Vec::new();
            if let Some(u) = e["url"].as_str() {
                if !u.is_empty() {
                    cat_lines.push(u);
                }
            }
            for u in e["alt_urls"].as_array().into_iter().flatten() {
                if let Some(s) = u.as_str() {
                    cat_lines.push(s);
                }
            }
            let m3u_lines: Vec<&str> = m3u_items
                .iter()
                .filter(|i| i.id == id)
                .map(|i| i.url.as_str())
                .collect();
            // 不可播类型（epg）在 m3u 侧整条不出现，那种情况归 ② 管。
            if m3u_lines.is_empty() {
                continue;
            }
            assert!(
                m3u_lines.len() <= cat_lines.len(),
                "{id} 的 m3u 线路比 catalog 还多（catalog {cat_lines:?}，m3u {m3u_lines:?}）"
            );
            assert_eq!(
                m3u_lines.as_slice(),
                &cat_lines[..m3u_lines.len()],
                "{id} 的 m3u 线路不是 catalog 线路的前缀（catalog {cat_lines:?}，m3u {m3u_lines:?}）"
            );
            if cat_lines.len() > m3u_lines.len() {
                println!(
                    "  收敛 {id}：catalog {} 条 → m3u {} 条（上限收敛，前缀保持）",
                    cat_lines.len(),
                    m3u_lines.len()
                );
            }
        }

        // ④ 节目单的 <channel id> 必须是同一把键（R67），否则客户端按 id 挂不上节目。
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let epg_text = String::from_utf8(
            download_bytes_with(
                &format!(
                    "{base}/sub/epg.xml?bind=1&key={key}&since={}&until={}",
                    now.saturating_sub(7 * 86_400),
                    now + 7 * 86_400
                ),
                "FluxHub/1.0",
                32 << 20,
                true,
            )
            .expect("下载 /sub/epg.xml 失败"),
        )
        .expect("epg 不是 UTF-8");
        let epg_ids: Vec<&str> = epg_text
            .split("<channel id=\"")
            .skip(1)
            .filter_map(|s| s.split('"').next())
            .collect();
        for id in &epg_ids {
            assert!(
                m3u_ids.contains(id),
                "EPG 里的 <channel id=\"{id}\"> 不在 m3u 的 tvg-id 集合里，客户端按 id 挂不上节目"
            );
        }
        println!(
            "R76 衔接对账：频道 {} 个 / m3u 条目 {} 条 / EPG channel {} 个，键·类型·主地址·节目单全部一致",
            m3u_ids.len(),
            m3u_items.len(),
            epg_ids.len()
        );
        // 诚实标注覆盖强度：demo 库每个台只有一条线路时，「主地址选优一致」这条是恒真，
        // 真正检验它需要多线路库（中枢侧 R74a 的 4 条单测覆盖了选优本身）。
        let multi_line = cat_items
            .iter()
            .filter(|e| e["alt_urls"].as_array().map(|a| !a.is_empty()).unwrap_or(false))
            .count();
        if multi_line == 0 {
            println!(
                "R76 注意：本库每个频道只有 1 条线路，「主地址选优一致」本轮未被真正检验（选优逻辑由中枢 stats_tests 覆盖）"
            );
        } else {
            println!("R76 多线路频道 {multi_line} 个，「主地址选优一致」已实际检验");
            // 多线路时把每条线路的 url / status / score 打出来：出口不带"各线路的 status"，
            // 所以"选优是否真的把好线排第一"只能靠人工判读这份输出（多线路 fixture 见 R77）。
            for e in cat_items {
                let id = e["id"].as_str().unwrap_or("");
                let alts = e["alt_urls"].as_array().map(|a| a.len()).unwrap_or(0);
                if alts == 0 {
                    continue;
                }
                println!(
                    "  多线路 {id}：主 {} / status={} / score={} / 备 {alts} 条",
                    e["url"].as_str().unwrap_or(""),
                    e["status"].as_str().unwrap_or(""),
                    e["score"]
                );
                for it in m3u_items.iter().filter(|i| i.id == id) {
                    println!("    m3u 线路 {}（kind={}）", it.url, it.kind.as_str());
                }
            }
        }

        // ⑤ 目录增量（R85）：客户端得能读懂 v1 协议，且「已是最新」时必须保住清单。
        //
        // 这条不经过 refresh，直接用客户端自己的 `catalog_sync` 解析器对真实中枢：
        // 传输层的接线由 `sync_catalog` 的单元口径保证，这里守的是**协议理解**。
        let v1_text = String::from_utf8(
            download_bytes_with(
                &format!("{base}/api/v1/catalog?key={key}&since=0"),
                "FluxHub/1.0",
                16 << 20,
                true,
            )
            .expect("下载 /api/v1/catalog?since=0 失败"),
        )
        .expect("v1 目录不是 UTF-8");
        let mut snap = fluxhub::plugins::catalog_sync::CatalogSnapshot::default();
        let d0 = fluxhub::plugins::catalog_sync::parse_delta(&v1_text)
            .expect("客户端读不出 v1 目录协议（protocol/rev/index）");
        assert!(d0.full, "since=0 必须回整包，实际 full={}", d0.full);
        assert!(d0.rev > 0, "整包里必须带版本号，否则下次没法要增量");
        fluxhub::plugins::catalog_sync::patch(&mut snap, &d0);
        let lines0 = snap.lines.len();
        assert!(lines0 >= 1, "整包打出的快照一条线路都没有");
        let want_max: usize = cat_items
            .iter()
            .map(|e| 1 + e["alt_urls"].as_array().map(|a| a.len()).unwrap_or(0))
            .sum();
        assert!(
            lines0 <= want_max,
            "快照线路数 {lines0} 超过 catalog 展开数 {want_max}"
        );

        // 再问一次「我这个 rev 有没有新的」：中枢应回 up_to_date，客户端**不得清空**清单。
        let v1b_text = String::from_utf8(
            download_bytes_with(
                &format!("{base}/api/v1/catalog?key={key}&since={}", d0.rev),
                "FluxHub/1.0",
                16 << 20,
                true,
            )
            .expect("下载增量目录失败"),
        )
        .expect("增量目录不是 UTF-8");
        let d1 = fluxhub::plugins::catalog_sync::parse_delta(&v1b_text)
            .expect("客户端读不出增量响应");
        assert!(!d1.full, "同一版本追问却回了整包，说明 since 没被识别");
        assert!(d1.up_to_date, "无内容变化时应回 up_to_date: {d1:?}");
        fluxhub::plugins::catalog_sync::patch(&mut snap, &d1);
        assert_eq!(
            snap.lines.len(),
            lines0,
            "up_to_date 把清单清空了——这是最坏的一种「增量」，用户会以为频道全没了"
        );
        assert_eq!(snap.rev, d0.rev, "无变化时版本号不该动");
        println!(
            "R85 目录增量：rev={} 线路 {} 条，追问 up_to_date 后仍 {} 条（协议与快照都保住了）",
            d0.rev,
            lines0,
            snap.lines.len()
        );

        // 错 key 必须落到可读原因，而不是「在线 0 频道」误导用户去查网络。
        let bad = source_relay_probe(&json!({
            "url": format!("{base}/sub/m3u?key=definitely-wrong"),
            "allowPrivate": true,
        }))
        .expect("错 key 探测不应 panic");
        assert_eq!(bad["online"], false, "错 key 不应被判在线: {bad}");
        assert_eq!(bad["status"], 401);
        assert!(
            bad["error"].as_str().unwrap_or("").contains("订阅密钥"),
            "错 key 的提示应指向密钥而非网络: {bad}"
        );
    }

    /// 联调 · 阶段一（`#[ignore]`）：以 `since=0` 打底，把快照落到文件，供阶段二续用。
    ///
    /// 为什么拆成两个阶段：要验「中枢撤掉一条线路 → 客户端算出哪条地址成了死链」，
    /// 中途必须改中枢的库并重启实例，而一个测试进程没法重启另一个进程。
    /// 于是把它切成「打底」与「对账」两个测试，中间由脚本改库重启；
    /// 两段共用 `FLUXHUB_E2E_SNAP` 指向的快照文件。
    ///
    /// 环境变量：`FLUXHUB_E2E_RELAY` / `FLUXHUB_E2E_KEY` / `FLUXHUB_E2E_SNAP`（可选，缺省用临时目录）。
    #[test]
    #[ignore = "真机联调：需要运行中的 Relay 实例（阶段一，打底）"]
    fn relay_e2e_catalog_stage1_snapshot_baseline() {
        let base = match std::env::var("FLUXHUB_E2E_RELAY") {
            Ok(v) if !v.trim().is_empty() => v.trim().trim_end_matches('/').to_string(),
            _ => return,
        };
        let key = match std::env::var("FLUXHUB_E2E_KEY") {
            Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
            _ => return,
        };
        let path = e2e_snap_path();

        let text = String::from_utf8(
            download_bytes_with(
                &format!("{base}/api/v1/catalog?key={key}&since=0"),
                "FluxHub/1.0",
                16 << 20,
                true,
            )
            .expect("下载 /api/v1/catalog?since=0 失败"),
        )
        .expect("v1 目录不是 UTF-8");
        let d = fluxhub::plugins::catalog_sync::parse_delta(&text)
            .expect("客户端读不出 v1 目录协议");
        assert!(d.full, "since=0 必须回整包");
        let mut snap = fluxhub::plugins::catalog_sync::CatalogSnapshot::default();
        let rep = fluxhub::plugins::catalog_sync::patch(&mut snap, &d);
        assert!(!rep.overflow, "整包替换不该被判超限");
        snap.base = fluxhub::plugins::catalog_sync::base_url(&format!("{base}/sub/catalog.json?key={key}"))
            .expect("端点派生失败");
        let json = serde_json::to_string_pretty(&snap).expect("快照序列化失败");
        std::fs::write(&path, json).expect("写快照文件失败");
        println!(
            "R89 阶段一：rev={} 线路 {} 条，快照已落 {}",
            snap.rev,
            snap.lines.len(),
            path.display()
        );
    }

    /// 联调 · 阶段二（`#[ignore]`）：读阶段一的快照，以它的 `rev` 要增量，
    /// 断言客户端算出了「哪些线路离开了清单」「哪些频道整组下线」。
    ///
    /// 环境变量：`FLUXHUB_E2E_EXPECT_REMOVED`（可选，期望出现在 `removed` 里的地址子串；
    /// 不给则只要求 `removed` 非空）、`FLUXHUB_E2E_EXPECT_DELETED`（可选，整组下线数；
    /// 缩线必须给 0）、`FLUXHUB_E2E_EXPECT_NOT_REMOVED`（可选，逗号分隔的地址子串，
    /// 这些「换了主人但没死」的地址不许出现在 `removed` 里）。
    #[test]
    #[ignore = "真机联调：需要运行中的 Relay 实例（阶段二，对账）"]
    fn relay_e2e_catalog_stage2_reports_removed_lines() {
        let base = match std::env::var("FLUXHUB_E2E_RELAY") {
            Ok(v) if !v.trim().is_empty() => v.trim().trim_end_matches('/').to_string(),
            _ => return,
        };
        let key = match std::env::var("FLUXHUB_E2E_KEY") {
            Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
            _ => return,
        };
        let path = e2e_snap_path();
        let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("读不到阶段一的快照 {}: {e}（先跑阶段一）", path.display())
        });
        let mut snap: fluxhub::plugins::catalog_sync::CatalogSnapshot =
            serde_json::from_str(&raw).expect("快照文件不是 CatalogSnapshot 的序列化形状");
        let before_lines = snap.lines.len();
        let before_rev = snap.rev;
        assert!(before_rev > 0, "阶段一的快照没有版本号");

        let text = String::from_utf8(
            download_bytes_with(
                &format!("{base}/api/v1/catalog?key={key}&since={before_rev}"),
                "FluxHub/1.0",
                16 << 20,
                true,
            )
            .expect("下载增量目录失败"),
        )
        .expect("增量目录不是 UTF-8");
        let d = fluxhub::plugins::catalog_sync::parse_delta(&text).expect("客户端读不出增量响应");
        assert!(!d.full, "带着旧 rev 去问却回了整包，这个回合验不了下线");
        assert!(
            !d.up_to_date,
            "中枢说没变化就没有下线可报——先确认库真的被改过、实例也重启过"
        );
        let rep = fluxhub::plugins::catalog_sync::patch(&mut snap, &d);

        assert!(
            !rep.removed.is_empty(),
            "补丁算不出任何下线地址（deleted={} upserted={}，前 {} 条后 {} 条）",
            rep.deleted,
            rep.upserted,
            before_lines,
            snap.lines.len()
        );
        if let Ok(want) = std::env::var("FLUXHUB_E2E_EXPECT_REMOVED") {
            let want = want.trim();
            if !want.is_empty() {
                assert!(
                    rep.removed.iter().any(|u| u.contains(want)),
                    "期望下线地址含 {want:?}，实际 {:?}",
                    rep.removed
                );
            }
        }
        // 仍在清单里的地址不能出现在 removed 里——否则用户点「清理」会删掉还在用的收藏。
        let alive: std::collections::HashSet<&str> =
            snap.lines.iter().map(|l| l.url.as_str()).collect();
        for u in &rep.removed {
            assert!(
                !alive.contains(u.as_str()),
                "报为下线的地址 {u} 其实还在清单里"
            );
        }
        // 撤法的两种形态要能分辨：整组下线（频道没了）会 `deleted ≥ 1`；
        // 只是线路缩水（频道还在、少一条线）必须 `deleted = 0`。
        // 混成一谈的后果很具体：界面把「这台撤了一条备线」说成「这台没了」，
        // 用户会去收藏里删掉一台其实还在播的频道。
        if let Ok(want) = std::env::var("FLUXHUB_E2E_EXPECT_DELETED") {
            if let Ok(n) = want.trim().parse::<usize>() {
                assert_eq!(
                    rep.deleted, n,
                    "整组下线数不符（期望 {n}，实际 {}；缩线应不产生 deleted）",
                    rep.deleted
                );
            }
        }
        // 反向：被中枢「挪给另一台」的地址不许报成下线。上面那句通用循环也能抓到这种错，
        // 但它抓到时报的是「这个地址还在清单里」——看不出场景意图，也不好判断是该改实现
        // 还是该改 fixture。这条断言本身就是场景说明：A 少了一条线、地址换了主人，
        // 用户收藏它照样能播，报下线就是在教用户删掉一个还能用的收藏。
        if let Ok(want) = std::env::var("FLUXHUB_E2E_EXPECT_NOT_REMOVED") {
            for piece in want.split(',') {
                let piece = piece.trim();
                if piece.is_empty() {
                    continue;
                }
                assert!(
                    !rep.removed.iter().any(|u| u.contains(piece)),
                    "地址 {piece:?} 是挪给别的频道了（没死），不该报成下线；实际 {:?}",
                    rep.removed
                );
            }
        }
        println!(
            "R89 阶段二：rev {} → {}，线路 {} → {} 条，下线 {} 条（deleted={} upserted={}）：{:?}",
            before_rev,
            snap.rev,
            before_lines,
            snap.lines.len(),
            rep.removed.len(),
            rep.deleted,
            rep.upserted,
            rep.removed
        );
    }

    /// 两阶段共用的快照文件路径。缺省放临时目录——联调件不该写进用户的真实配置。
    fn e2e_snap_path() -> std::path::PathBuf {
        match std::env::var("FLUXHUB_E2E_SNAP") {
            Ok(v) if !v.trim().is_empty() => std::path::PathBuf::from(v.trim()),
            _ => std::env::temp_dir().join("fluxhub-e2e-catalog-snapshot.json"),
        }
    }
}
