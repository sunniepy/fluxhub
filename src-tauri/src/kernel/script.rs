//! S3-E 脚本插件宿主（QuickJS sandbox，§4.9 三种适配器之一）。
//!
//! 为什么现在就有它：规格把「新增输入只改捕获+策略层」写成了硬规则，但真实世界里
//! 用户会想写「按住 OK 两秒切到 CCTV-5」这种小脚本。没有宿主，这些需求最后都会
//! 变成往内核里加 if。
//!
//! 三条硬约束（不满足就不是 sandbox，只是「能跑 JS」）：
//! 1. **动作白名单**：脚本只能处理 manifest `contributes.actions` 里声明的动作，
//!    未声明的动作调用直接 `E_SCRIPT_NOT_ALLOWED`——否则脚本可以伪造任何动作；
//! 2. **资源上限**：内存 / 栈 / 执行时间都有硬顶。无限循环必须被中断，
//!    而不是把宿主拖死（这是「插件崩溃不影响主播放链」的前提）；
//! 3. **错误是值不是崩**：编译失败/运行异常/超时都返回 `Err`，绝不 panic、不 abort。
// rquickjs 是跨平台依赖（vendored QuickJS，用 cc 编 C 源码）：Linux / Windows(GNU)
// 同一份实现。宿主用同一份内核，不再有「某平台只能降级」的分叉。
use rquickjs::{Context, Function, Runtime};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 资源上限。默认值按「小脚本」定：给 8MB 堆、256KB 栈、100ms。
#[derive(Debug, Clone, Copy)]
pub struct ScriptLimits {
    pub memory_bytes: usize,
    pub stack_bytes: usize,
    pub timeout: Duration,
}

impl Default for ScriptLimits {
    fn default() -> Self {
        Self {
            memory_bytes: 8 * 1024 * 1024,
            stack_bytes: 256 * 1024,
            timeout: Duration::from_millis(100),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptError {
    /// 编译失败（语法错）。
    Compile(String),
    /// 运行期抛异常。
    Runtime(String),
    /// 超时被中断。
    Timeout,
    /// 内存超限。
    OutOfMemory,
    /// 动作未在 manifest 声明。
    NotAllowed(String),
    /// 脚本没定义 `onAction`。
    NoHandler,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Compile(m) => write!(f, "E_SCRIPT_COMPILE: {m}"),
            Self::Runtime(m) => write!(f, "E_SCRIPT_RUNTIME: {m}"),
            Self::Timeout => write!(f, "E_SCRIPT_TIMEOUT"),
            Self::OutOfMemory => write!(f, "E_SCRIPT_OOM"),
            Self::NotAllowed(a) => write!(f, "E_SCRIPT_NOT_ALLOWED: {a}"),
            Self::NoHandler => write!(f, "E_SCRIPT_NO_HANDLER: onAction"),
        }
    }
}

impl std::error::Error for ScriptError {}

/// 一次脚本调用的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptOutcome {
    /// 脚本返回值（`undefined`/无返回 → `None`）。
    pub value: Option<String>,
    /// 脚本里 `log()` 的输出（已限条数，防止刷爆内存）。
    pub logs: Vec<String>,
}

/// 脚本插件实例：源码 + 声明的动作白名单。
#[derive(Debug, Clone)]
pub struct ScriptPlugin {
    pub id: String,
    pub source: String,
    /// 允许动作的 id 列表（manifest `contributes.actions` 的投影）。
    pub allowed_actions: Vec<String>,
}

impl ScriptPlugin {
    pub fn new(id: &str, source: &str, allowed: &[&str]) -> Self {
        Self {
            id: id.to_string(),
            source: source.to_string(),
            allowed_actions: allowed.iter().map(|s| s.to_string()).collect(),
        }
    }

    pub fn allows(&self, action: &str) -> bool {
        self.allowed_actions.iter().any(|a| a == action)
    }
}

const MAX_LOGS: usize = 64;

/// 闭包内能拿到的错误信息。内存用量拿不到（Runtime 已被 ctx 借用），
/// 所以 OOM 判定留到闭包外做——那里 Runtime 已解锁。
enum RawErr {
    Timeout,
    Allocation,
    /// 脚本没定义 `onAction`（与「有异常但取不到 message」必须分开，否则
    /// OOM 会被误报成 NoHandler）。
    NoHandler,
    /// `sentinel` = `catch()` 拿到 Null/undefined（QuickJS 内部 OOM sentinel 的特征，
    /// 实测：撞内存上限时 exception 对象根本不存在）。
    Js {
        msg: Option<String>,
        compile: bool,
        sentinel: bool,
    },
}

fn capture(
    ctx: &rquickjs::Ctx<'_>,
    e: rquickjs::Error,
    interrupted: &AtomicBool,
    compile: bool,
) -> RawErr {
    if interrupted.load(Ordering::SeqCst) {
        return RawErr::Timeout;
    }
    if matches!(e, rquickjs::Error::Allocation) {
        return RawErr::Allocation;
    }
    // `Error::Exception` 不带载荷：异常挂在 context 上，必须 `catch()` 取。
    // OOM 时 QuickJS 抛内部 sentinel，取不到 message —— 留给闭包外用内存用量判。
    let caught = ctx.catch();
    let msg = caught
        .as_exception()
        .and_then(|x| x.message())
        // `throw "boom"` 这种非 Error 抛出：取字符串值，仍然给得出定位信息。
        .or_else(|| caught.as_string().and_then(|s| s.to_string().ok()));
    let sentinel = caught.is_null() || caught.is_undefined();
    RawErr::Js {
        msg,
        compile,
        sentinel,
    }
}

fn finalize(raw: RawErr, rt: &Runtime, limit: usize) -> ScriptError {
    match raw {
        RawErr::Timeout => ScriptError::Timeout,
        RawErr::Allocation => ScriptError::OutOfMemory,
        RawErr::NoHandler => ScriptError::NoHandler,
        RawErr::Js {
            msg,
            compile,
            sentinel,
        } => {
            // OOM 时 QuickJS 抛的是内部 sentinel，`catch()` 拿到的是 Null（实测），
            // 所以只能看用量：贴着上限失败就是 OOM。用 90% 而不是 100%——
            // 实测撞墙时用量是 1,047,688 / 1,048,576，差几个字节就够不上「>=」。
            let near_limit = limit > 0 && rt.memory_usage().malloc_size >= (limit as i64) * 9 / 10;
            let oom = msg
                .as_deref()
                .map(|m| m.contains("out of memory"))
                .unwrap_or(false)
                || (sentinel && limit > 0)
                || near_limit;
            if oom {
                return ScriptError::OutOfMemory;
            }
            let m = msg.unwrap_or_else(|| "Exception generated by QuickJS".to_string());
            if compile {
                ScriptError::Compile(m)
            } else {
                ScriptError::Runtime(m)
            }
        }
    }
}

/// 宿主：每次调用都建一个全新的 Runtime（插件之间不共享全局状态，
/// 也不会有「上次调用留下的变量影响这次」的隐式耦合）。
pub struct ScriptHost {
    limits: ScriptLimits,
}

impl ScriptHost {
    pub fn new(limits: ScriptLimits) -> Self {
        Self { limits }
    }

    pub fn limits(&self) -> ScriptLimits {
        self.limits
    }

    /// 只编译不执行：装载插件时用它做「能不能跑」的前置校验，
    /// 避免第一次按下遥控才发现脚本写错（那时用户已经看到卡住）。
    pub fn compile_only(&self, plugin: &ScriptPlugin) -> Result<(), ScriptError> {
        let rt = Runtime::new().map_err(|e| ScriptError::Runtime(e.to_string()))?;
        let ctx = Context::full(&rt).map_err(|e| ScriptError::Runtime(e.to_string()))?;
        rt.set_memory_limit(self.limits.memory_bytes);
        rt.set_max_stack_size(self.limits.stack_bytes);
        let never = AtomicBool::new(false);
        ctx.with(|ctx| {
            ctx.eval::<(), _>(plugin.source.as_bytes())
                .map_err(|e| capture(&ctx, e, &never, true))?;
            // 只验证「存在且是函数」；不调用（调用是运行期的事）。
            let _f: Function = ctx
                .globals()
                .get("onAction")
                .map_err(|_| RawErr::NoHandler)?;
            Ok(())
        })
        .map_err(|raw| finalize(raw, &rt, self.limits.memory_bytes))
    }

    /// 调用插件的 `onAction(action, payload)`。
    pub fn call(
        &self,
        plugin: &ScriptPlugin,
        action: &str,
        payload: &str,
    ) -> Result<ScriptOutcome, ScriptError> {
        if !plugin.allows(action) {
            return Err(ScriptError::NotAllowed(action.to_string()));
        }

        let interrupted = Arc::new(AtomicBool::new(false));
        let rt = Runtime::new().map_err(|e| ScriptError::Runtime(e.to_string()))?;
        let flag = interrupted.clone();
        rt.set_interrupt_handler(Some(Box::new(move || flag.load(Ordering::SeqCst))));

        let ctx = Context::full(&rt).map_err(|e| ScriptError::Runtime(e.to_string()))?;
        // 限额必须在 context 建好之后再设：context 自身的初始分配也要内存，
        // 先设会把「建 context」本身卡死（上游 big_int_oom 测试同此顺序）。
        rt.set_memory_limit(self.limits.memory_bytes);
        rt.set_max_stack_size(self.limits.stack_bytes);

        // 看门狗：到点置位中断标志，QuickJS 在下一条字节码处抛中断。
        let watchdog_flag = interrupted.clone();
        let timeout = self.limits.timeout;
        let done = Arc::new(AtomicBool::new(false));
        let done_flag = done.clone();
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

        let result = ctx.with(|ctx| -> Result<ScriptOutcome, RawErr> {
            let logs: Arc<std::sync::Mutex<Vec<String>>> =
                Arc::new(std::sync::Mutex::new(Vec::new()));
            let logs_for_host = logs.clone();
            {
                let globals = ctx.globals();
                // 只给一个 log()：没有文件/网络/进程入口。宿主不注册 loader，
                // 因此 `require`/`import` 天然不可用。
                let log_fn = Function::new(ctx.clone(), move |msg: String| {
                    let mut l = logs_for_host.lock().unwrap();
                    if l.len() < MAX_LOGS {
                        l.push(msg);
                    }
                })
                .map_err(|e| RawErr::Js {
                    msg: Some(e.to_string()),
                    compile: false,
                    sentinel: false,
                })?;
                globals.set("log", log_fn).map_err(|e| RawErr::Js {
                    msg: Some(e.to_string()),
                    compile: false,
                    sentinel: false,
                })?;
            }

            ctx.eval::<(), _>(plugin.source.as_bytes())
                .map_err(|e| capture(&ctx, e, &interrupted, true))?;

            let handler: Function = ctx
                .globals()
                .get("onAction")
                .map_err(|_| RawErr::NoHandler)?;

            let out: Option<String> = handler
                .call((action.to_string(), payload.to_string()))
                .map_err(|e| capture(&ctx, e, &interrupted, false))?;

            let logs = logs.lock().unwrap().clone();
            Ok(ScriptOutcome { value: out, logs })
        });

        done.store(true, Ordering::SeqCst);
        let _ = watchdog.join();
        interrupted.store(false, Ordering::SeqCst);
        // 闭包里取不到异常对象时的 fallback：NoHandler 要单独报，不能混成 RuntimeException。
        match result {
            Ok(v) => Ok(v),
            Err(RawErr::NoHandler) => Err(ScriptError::NoHandler),
            Err(raw) => Err(finalize(raw, &rt, self.limits.memory_bytes)),
        }
    }
}
