//! S4-C TVBox 薄壳：用 QuickJS 执行 BoxJS，模拟宿主 API，等 `setResult` 异步回调。
//!
//! 与 `kernel::script::ScriptHost` 的区别：那边是「动作插件」宿主（只给 log + onAction），
//! 这边是「源插件」宿主，必须提供 TVBox 生态约定的 `getJson/post/req/setResult/log`，
//! 且不认脚本返回值 —— TVBox 脚本用 `setResult(...)` 交卷，还常放在 Promise 回调里。
//! 沙箱口径一致：不注册 loader、没有 DOM、内存/栈/时间三限额 + 中断看门狗。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::kernel::script::ScriptLimits;
use crate::seam::source::{
    filter_items, Episode, HttpMethod, HttpRequest, HttpResponse, ListRequest, PlayTarget,
    SourceBrand, SourceError, SourcePage, SourceProvider, SourceTransport, TransportError,
};
use crate::seam::{SourceItem, SourceKind};
// rquickjs 跨平台（vendored QuickJS）：Windows 壳与 Linux 壳共用同一份 BoxJS 执行路径。
use rquickjs::{Context, Function, Runtime};
use serde_json::Value;
use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const TVBOX_MANIFEST: &str = include_str!("../../../plugins/acme.tvbox/flux.plugin.json");

/// 出现这些标记说明脚本依赖 DOM / 浏览器环境，薄壳不兼容（§4.10.1）。
pub const DOM_MARKERS: &[&str] = &[
    "document.",
    "window.",
    "DOMParser",
    "XMLHttpRequest",
    "localStorage",
    "navigator.",
];

pub fn has_dom_markers(src: &str) -> bool {
    DOM_MARKERS.iter().any(|m| src.contains(m))
}

/// 入口别名兼容：同一能力在不同 BoxJS 里叫法不同，按顺序找第一个存在的函数。
pub const ENTRY_ALIASES: &[(&str, &[&str])] = &[
    ("home", &["home", "homeContent", "homeVod", "首页"]),
    ("category", &["categoryContent", "cateContent", "category"]),
    ("detail", &["detailContent", "detail"]),
    ("search", &["searchContent", "search"]),
    ("play", &["playerContent", "playContent", "player"]),
];

pub fn aliases_of(canonical: &str) -> &'static [&'static str] {
    ENTRY_ALIASES
        .iter()
        .find(|(k, _)| *k == canonical)
        .map(|(_, a)| *a)
        .unwrap_or(&[])
}

const PRELUDE: &str = r#"
var __boxResult = null;
function setResult(v) { __boxResult = (typeof v === 'string') ? v : JSON.stringify(v); }
function log(m) { __host_log(String(m)); }
function getJson(u, h) { return JSON.parse(__host_getJson(String(u), JSON.stringify(h || {}))); }
function post(u, b, h) { return __host_post(String(u), String(b || ''), JSON.stringify(h || {})); }
function req(u, o) { return __host_req(String(u), JSON.stringify(o || {})); }
"#;

/// 宿主桥：脚本的所有 IO 都落到这里，测试用固定应答，壳体可换成带权限的 HTTP 实现。
///
/// `live=true` 时 `lookup` 不再查固定应答表，而是把请求交给当前线程借入的
/// [`SourceTransport`]（壳侧 WinHTTP 注入）——这是 TVBox 真联网的路径；
/// 传输借用只在 [`BoxSource`] 的同步调用期间经 [`LiveNetGuard`] 生效。
#[derive(Debug, Default)]
pub struct BridgeState {
    pub responses: HashMap<String, String>,
    pub calls: Vec<String>,
    pub result: Option<String>,
    pub logs: Vec<String>,
    pub live: bool,
}

thread_local! {
    /// 当前线程正在执行的 BoxJS 调用可用的传输（裸指针，仅 `LiveNetGuard` 生命周期内非空）。
    static LIVE_TRANSPORT: std::cell::Cell<*mut ()> = const { std::cell::Cell::new(std::ptr::null_mut()) };
}

/// 传输借用槽：TLS 只存指向它的 **定长** 指针，解引用时还原 fat pointer。
struct NetSlot<'a> {
    ptr: *mut (dyn SourceTransport + 'a),
}

/// 同步调用期间把 `SourceTransport` 借给宿主桥的 RAII 守卫（Drop 恢复上一层）。
struct LiveNetGuard<'a> {
    prev: *mut (),
    _slot: Box<NetSlot<'a>>,
}

impl<'a> LiveNetGuard<'a> {
    fn enter(t: &'a mut dyn SourceTransport) -> Self {
        let slot = Box::new(NetSlot {
            ptr: t as *mut (dyn SourceTransport + 'a),
        });
        let p = &*slot as *const NetSlot<'a> as *mut ();
        let prev = LIVE_TRANSPORT.with(|c| c.replace(p));
        Self {
            prev,
            _slot: slot,
        }
    }
}

impl Drop for LiveNetGuard<'_> {
    fn drop(&mut self) {
        LIVE_TRANSPORT.with(|c| c.set(self.prev));
    }
}

/// 通过当前线程的 live 传输发一次请求；无传输 / 传输失败返回 `None`（脚本拿到 `{}`）。
fn live_fetch(
    url: &str,
    method: HttpMethod,
    body: Option<&str>,
    headers: &[(String, String)],
) -> Option<String> {
    LIVE_TRANSPORT.with(|c| {
        let p = c.get();
        if p.is_null() {
            return None;
        }
        // SAFETY: 指针由 `LiveNetGuard::enter` 在同一个同步 JS 调用栈内写入并保持有效
        // （`_slot` 是守卫持有的 `Box`，Drop 时一并释放）；只在当前线程访问，调用期间不会
        // 重入（QuickJS 单线程、`SourceProvider` 同步）。
        let slot = unsafe { &mut *(p as *mut NetSlot<'static>) };
        let t = unsafe { &mut *slot.ptr };
        let mut req = match method {
            HttpMethod::Get => HttpRequest::get(url),
            HttpMethod::Post => HttpRequest::post(url, body.unwrap_or("")),
        };
        if !headers.is_empty() {
            req.headers = headers.to_vec();
        }
        match t.fetch(&req) {
            Ok(resp) if (200..300).contains(&resp.status) => Some(resp.body),
            _ => None,
        }
    })
}

fn parse_headers_json(raw: &str) -> Vec<(String, String)> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(obj) = v.as_object() else {
        return Vec::new();
    };
    obj.iter()
        .filter_map(|(k, val)| val.as_str().map(|s| (k.clone(), s.to_string())))
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct BoxBridge {
    pub state: Rc<RefCell<BridgeState>>,
}

impl BoxBridge {
    pub fn with_responses(responses: HashMap<String, String>) -> Self {
        Self {
            state: Rc::new(RefCell::new(BridgeState {
                responses,
                ..BridgeState::default()
            })),
        }
    }

    /// 真联网桥：`getJson/post/req` 走当前线程借入的 `SourceTransport`。
    pub fn live() -> Self {
        Self {
            state: Rc::new(RefCell::new(BridgeState {
                live: true,
                ..BridgeState::default()
            })),
        }
    }

    pub fn calls(&self) -> Vec<String> {
        self.state.borrow().calls.clone()
    }

    pub fn logs(&self) -> Vec<String> {
        self.state.borrow().logs.clone()
    }

    fn lookup(url: &str, state: &Rc<RefCell<BridgeState>>) -> String {
        let live = {
            let mut s = state.borrow_mut();
            s.calls.push(url.to_string());
            if !s.live {
                return s.responses.get(url).cloned().unwrap_or_else(|| "{}".into());
            }
            true
        };
        debug_assert!(live);
        live_fetch(url, HttpMethod::Get, None, &[]).unwrap_or_else(|| "{}".into())
    }

    fn lookup_post(
        url: &str,
        body: &str,
        headers: &str,
        state: &Rc<RefCell<BridgeState>>,
    ) -> String {
        let live = {
            let mut s = state.borrow_mut();
            s.calls.push(url.to_string());
            if !s.live {
                return s.responses.get(url).cloned().unwrap_or_else(|| "{}".into());
            }
            true
        };
        debug_assert!(live);
        let hs = parse_headers_json(headers);
        live_fetch(url, HttpMethod::Post, Some(body), &hs).unwrap_or_else(|| "{}".into())
    }
}

impl SourceTransport for BoxBridge {
    fn fetch(&mut self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        Ok(HttpResponse::ok(Self::lookup(&req.url, &self.state)))
    }
}

pub struct BoxSource {
    manifest: Manifest,
    pub script: String,
    pub limits: ScriptLimits,
}

impl BoxSource {
    pub fn new(script: &str) -> Self {
        Self {
            manifest: serde_json::from_str(TVBOX_MANIFEST).expect("tvbox manifest"),
            script: script.to_string(),
            limits: ScriptLimits::default(),
        }
    }

    /// 执行一次入口调用，返回 `setResult` 交出的 JSON。
    pub fn call(
        &self,
        canonical_entry: &str,
        args: &[&str],
        bridge: &BoxBridge,
    ) -> Result<Value, SourceError> {
        if has_dom_markers(&self.script) {
            return Err(SourceError::Incompatible("DOM markers found".into()));
        }
        let interrupted = Arc::new(AtomicBool::new(false));
        let rt = Runtime::new().map_err(|e| SourceError::Parse(e.to_string()))?;
        let flag = interrupted.clone();
        rt.set_interrupt_handler(Some(Box::new(move || flag.load(Ordering::SeqCst))));
        let ctx = Context::full(&rt).map_err(|e| SourceError::Parse(e.to_string()))?;
        rt.set_memory_limit(self.limits.memory_bytes);
        rt.set_max_stack_size(self.limits.stack_bytes);

        let done = Arc::new(AtomicBool::new(false));
        let done_flag = done.clone();
        let watchdog_flag = interrupted.clone();
        let timeout = self.limits.timeout;
        let watchdog = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while start.elapsed() < timeout {
                if done_flag.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            if !done_flag.load(Ordering::SeqCst) {
                watchdog_flag.store(true, Ordering::SeqCst);
            }
        });

        let result: Result<Value, SourceError> = ctx.with(|ctx| -> Result<Value, SourceError> {
            // —— 注册五个宿主函数（闭包只捕获 Rc，不捕获 Ctx）——
            let st = bridge.state.clone();
            let log_fn = Function::new(ctx.clone(), move |m: String| {
                st.borrow_mut().logs.push(m);
            })
            .map_err(|e| SourceError::Parse(e.to_string()))?;
            ctx.globals()
                .set("__host_log", log_fn)
                .map_err(|e| SourceError::Parse(e.to_string()))?;

            let st = bridge.state.clone();
            let get_fn = Function::new(ctx.clone(), move |u: String, h: String| -> String {
                if h.trim() == "" || h.trim() == "{}" {
                    BoxBridge::lookup(&u, &st)
                } else {
                    let hs = parse_headers_json(&h);
                    let live = { let mut s = st.borrow_mut(); s.calls.push(u.clone()); s.live };
                    if live {
                        live_fetch(&u, HttpMethod::Get, None, &hs).unwrap_or_else(|| "{}".into())
                    } else {
                        st.borrow().responses.get(&u).cloned().unwrap_or_else(|| "{}".into())
                    }
                }
            })
            .map_err(|e| SourceError::Parse(e.to_string()))?;
            ctx.globals()
                .set("__host_getJson", get_fn)
                .map_err(|e| SourceError::Parse(e.to_string()))?;

            let st = bridge.state.clone();
            let post_fn = Function::new(
                ctx.clone(),
                move |u: String, b: String, h: String| -> String { BoxBridge::lookup_post(&u, &b, &h, &st) },
            )
            .map_err(|e| SourceError::Parse(e.to_string()))?;
            ctx.globals()
                .set("__host_post", post_fn)
                .map_err(|e| SourceError::Parse(e.to_string()))?;

            let st = bridge.state.clone();
            let req_fn = Function::new(ctx.clone(), move |u: String, _o: String| -> String {
                BoxBridge::lookup(&u, &st)
            })
            .map_err(|e| SourceError::Parse(e.to_string()))?;
            ctx.globals()
                .set("__host_req", req_fn)
                .map_err(|e| SourceError::Parse(e.to_string()))?;

            let st = bridge.state.clone();
            let set_fn = Function::new(ctx.clone(), move |v: String| {
                st.borrow_mut().result = Some(v);
            })
            .map_err(|e| SourceError::Parse(e.to_string()))?;
            ctx.globals()
                .set("__host_setResult", set_fn)
                .map_err(|e| SourceError::Parse(e.to_string()))?;

            // —— 编译 prelude + 脚本 ——
            let mut source = String::from(PRELUDE);
            source.push('\n');
            source.push_str(&self.script);
            ctx.eval::<(), _>(source.as_bytes()).map_err(|e| {
                if interrupted.load(Ordering::SeqCst) {
                    SourceError::Timeout
                } else {
                    SourceError::Parse(format!("boxjs compile: {e}"))
                }
            })?;

            // —— 入口别名兼容 ——
            let entry = aliases_of(canonical_entry)
                .iter()
                .find(|a| ctx.globals().get::<_, Function>(**a).is_ok())
                .copied()
                .ok_or_else(|| SourceError::MissingEntry(canonical_entry.to_string()))?;

            let quoted: Vec<String> = args
                .iter()
                .map(|a| serde_json::to_string(a).unwrap_or_else(|_| "\"\"".into()))
                .collect();
            let expr = format!("{}({})", entry, quoted.join(","));
            ctx.eval::<(), _>(expr.as_bytes()).map_err(|e| {
                if interrupted.load(Ordering::SeqCst) {
                    SourceError::Timeout
                } else {
                    SourceError::Parse(format!("boxjs {entry}: {e}"))
                }
            })?;

            // —— 等 setResult 异步回调：把 Promise 微任务队列跑完 ——
            ctx.drain_jobs()
                .map_err(|_| SourceError::Parse("boxjs jobs failed".into()))?;
            let raw: Option<String> = ctx
                .eval("__boxResult")
                .map_err(|e| SourceError::Parse(format!("boxjs result: {e}")))?;
            let raw = raw.ok_or(SourceError::NoResult)?;
            serde_json::from_str(&raw)
                .map_err(|e| SourceError::Parse(format!("setResult not JSON: {e}")))
        });

        done.store(true, Ordering::SeqCst);
        let _ = watchdog.join();
        interrupted.store(false, Ordering::SeqCst);
        result
    }

    fn items_from(&self, v: &Value) -> Result<Vec<SourceItem>, SourceError> {
        let arr = v
            .get("list")
            .and_then(|x| x.as_array())
            .ok_or_else(|| SourceError::Parse("boxjs: no list".into()))?;
        let mut out = Vec::new();
        for (i, o) in arr.iter().enumerate() {
            let id = o
                .get("vod_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let title = o
                .get("vod_name")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if title.is_empty() {
                continue;
            }
            let base = if id.is_empty() {
                format!("box-{i}")
            } else {
                id
            };
            out.push(SourceItem {
                id: format!("tvbox-{base}"),
                kind: SourceKind::Vod,
                title,
                // BoxJS 的列表项不含播放地址，必须走 playerContent 二次解析。
                url: format!("http://box.local/detail/{base}"),
                group: o
                    .get("type_name")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                logo: o
                    .get("vod_pic")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                need_resolve: true,
            });
        }
        Ok(out)
    }
}

impl SourceProvider for BoxSource {
    fn id(&self) -> &str {
        "com.acme.tvbox"
    }
    fn brand(&self) -> SourceBrand {
        SourceBrand::TvBox
    }

    fn list(
        &mut self,
        t: &mut dyn SourceTransport,
        req: &ListRequest,
    ) -> Result<SourcePage, SourceError> {
        let bridge = BoxBridge::live();
        let _net = LiveNetGuard::enter(t);
        let entry = if req.category.is_some() {
            "category"
        } else {
            "home"
        };
        let tid = req.category.clone().unwrap_or_default();
        let pg = req.page.to_string();
        let args: Vec<&str> = if req.category.is_some() {
            vec![tid.as_str(), pg.as_str()]
        } else {
            vec![]
        };
        let v = self.call(entry, &args, &bridge)?;
        let (items, _) = filter_items(self.items_from(&v)?);
        Ok(SourcePage {
            items,
            page: req.page,
            has_more: false,
            total: Some(items_count(&v)),
        })
    }

    fn search(
        &mut self,
        t: &mut dyn SourceTransport,
        kw: &str,
        page: u32,
    ) -> Result<SourcePage, SourceError> {
        let bridge = BoxBridge::live();
        let _net = LiveNetGuard::enter(t);
        let pg = page.to_string();
        let v = self.call("search", &[kw, &pg], &bridge)?;
        let (items, _) = filter_items(self.items_from(&v)?);
        Ok(SourcePage {
            items: items.clone(),
            page,
            has_more: false,
            total: Some(items.len() as u64),
        })
    }

    fn get_episodes(
        &mut self,
        t: &mut dyn SourceTransport,
        series_id: &str,
    ) -> Result<Vec<Episode>, SourceError> {
        let bridge = BoxBridge::live();
        let _net = LiveNetGuard::enter(t);
        let v = self.call("detail", &[series_id], &bridge)?;
        let arr = v
            .pointer("/list/0/vod_play_url")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let mut out = Vec::new();
        for (i, seg) in arr.split("$$$").enumerate() {
            let url = seg.rsplit('$').next().unwrap_or(seg).trim();
            if url.is_empty() {
                continue;
            }
            out.push(Episode {
                id: format!("{series_id}-ep{}", i + 1),
                series_id: series_id.to_string(),
                title: format!("第 {} 集", i + 1),
                season: 1,
                number: (i + 1) as u32,
                url: url.to_string(),
                need_resolve: false,
            });
        }
        Ok(out)
    }

    fn resolve_play(
        &mut self,
        t: &mut dyn SourceTransport,
        item: &SourceItem,
    ) -> Result<PlayTarget, SourceError> {
        let bridge = BoxBridge::live();
        let _net = LiveNetGuard::enter(t);
        let id = item.id.strip_prefix("tvbox-").unwrap_or(&item.id);
        let v = self.call("play", &["", id], &bridge)?;
        let url = v
            .get("url")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if url.is_empty() {
            return Err(SourceError::NotFound(id.to_string()));
        }
        Ok(PlayTarget::direct(url))
    }
}

fn items_count(v: &Value) -> u64 {
    v.get("list")
        .and_then(|x| x.as_array())
        .map(|a| a.len() as u64)
        .unwrap_or(0)
}

impl Plugin for BoxSource {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            self.id(),
            "source_provider:ready",
            serde_json::json!({ "brand": "tvbox" }),
        );
        Ok(())
    }
    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}
