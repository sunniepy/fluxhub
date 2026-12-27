//! 本地离线模型服务（llama-server）随宿主自动启停：只拉起 8080 的 Qwen3-4B 单实例。
//!
//! 用户要求「双击桌面图标拉起单模型」：FluxHub 启动时后台检查，若此前没有外部
//! `llama-server.exe` 在跑，就只拉起一个实例（不阻塞主窗显示）：
//! - **8080**：`Qwen3-4B-Instruct-2507-Q5_K_M.gguf`，翻译（`local-hymt3` 通道）与
//!   AI 摘要/EPG/语音语义/桌宠对话等 aux 都由它本机兜底；参数与
//!   `D:\llama.cpp\start-local-translate.ps1` 逐项一致。
//! 之前并行拉起 8081 Hy-MT3-1.8B 的方案已按用户要求撤下（双实例空载占 5.3/6.0 GiB，
//! 给 4K 硬解留不出余量）；模型文件仍在 `D:\llama.cpp\models\`，手动起仍可用。
//! 子进程 `CREATE_NO_WINDOW`、日志落 `%LOCALAPPDATA%\fluxhub\local-translate.log`、放进
//! 宿主 Job（宿主崩溃/被强杀时内核一并回收）；宿主正常退出时 `shutdown()` 先 `kill + wait`。
//! 端口已有外部实例、或启动时检测到外部 `llama-server.exe`（如手动跑过脚本）→ 只跳过、
//! 不接管，退出时也不去杀它。
//!
//! 环境变量覆盖（缺省即上述默认，一般不用动）：
//! - `FLUXHUB_LOCAL_TRANSLATE=0`：关闭自动拉起（仍可手动跑脚本）
//! - `FLUXHUB_LLAMA_SERVER`：可执行文件
//! - `FLUXHUB_LLAMA_MODEL` / `FLUXHUB_LLAMA_PORT` / `FLUXHUB_LLAMA_CTX`：模型/端口/上下文（默认 8080 / 8192）
//! - `FLUXHUB_LLAMA_NGL`：GPU 卸载层数（默认 99；`0` = CPU 模式，等价脚本 `-NoCuda`）
//!
//! 子进程 stdout/stderr 落 `%LOCALAPPDATA%\fluxhub\local-translate.log`，超 4 MiB 轮清。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

pub const DEFAULT_SERVER: &str = r"D:\llama.cpp\bin\llama-server.exe";
pub const DEFAULT_MODEL: &str = r"D:\llama.cpp\models\Qwen3-4B-Instruct-2507-Q5_K_M.gguf";
pub const DEFAULT_PORT: u16 = 8080;
pub const DEFAULT_NGL: u32 = 99;
pub const DEFAULT_CTX: u32 = 8192;

const LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;
const PORT_PROBE_TIMEOUT: Duration = Duration::from_millis(300);

/// 由宿主拉起的 llama-server 子进程（外部已在运行的实例不在此列，退出时绝不误杀）。
static CHILDREN: Mutex<Vec<Child>> = Mutex::new(Vec::new());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub server: PathBuf,
    pub model: PathBuf,
    pub port: u16,
    pub ngl: u32,
    pub ctx: u32,
}

fn env_trim(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn env_u32(name: &str, default: u32) -> u32 {
    env_trim(name)
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(default)
}

/// `FLUXHUB_LOCAL_TRANSLATE` 的关闭值：`0 / false / off / no`（大小写不敏感）。
fn is_disabled_value(v: Option<&str>) -> bool {
    matches!(
        v.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("0") | Some("false") | Some("off") | Some("no")
    )
}

/// 纯函数：环境值 → 启动规格（缺省/非法值回落脚本默认；端口 0 视为非法）。
pub fn spec_from(
    server: Option<&str>,
    model: Option<&str>,
    port: Option<&str>,
    ngl: Option<&str>,
) -> LaunchSpec {
    let port = port
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(DEFAULT_PORT);
    let ngl = ngl
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(DEFAULT_NGL);
    LaunchSpec {
        server: PathBuf::from(server.unwrap_or(DEFAULT_SERVER)),
        model: PathBuf::from(model.unwrap_or(DEFAULT_MODEL)),
        port,
        ngl,
        ctx: DEFAULT_CTX,
    }
}

/// 读进程环境得到本地实例（8080，Qwen3-4B）的启动规格（不含关闭开关判断）。
pub fn resolve() -> LaunchSpec {
    let mut spec = spec_from(
        env_trim("FLUXHUB_LLAMA_SERVER").as_deref(),
        env_trim("FLUXHUB_LLAMA_MODEL").as_deref(),
        env_trim("FLUXHUB_LLAMA_PORT").as_deref(),
        env_trim("FLUXHUB_LLAMA_NGL").as_deref(),
    );
    spec.ctx = env_u32("FLUXHUB_LLAMA_CTX", DEFAULT_CTX);
    spec
}

/// 与 `start-local-translate.ps1` 的 `$args` 逐项一致；`-ngl 0` 时 `-fa off`（CPU 模式）。
pub fn build_args(spec: &LaunchSpec) -> Vec<String> {
    vec![
        "-m".into(),
        spec.model.to_string_lossy().into_owned(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        spec.port.to_string(),
        "-c".into(),
        spec.ctx.to_string(),
        "-ngl".into(),
        spec.ngl.to_string(),
        "-fa".into(),
        if spec.ngl == 0 { "off".into() } else { "on".into() },
        "-ctk".into(),
        "q8_0".into(),
        "-ctv".into(),
        "q8_0".into(),
        "-np".into(),
        "1".into(),
        "--jinja".into(),
        "--temp".into(),
        "0.2".into(),
    ]
}

/// 端口是否已有人监听（TCP 连接即可，300ms 超时；不占 llama-server 的请求路径）。
fn port_in_use(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, PORT_PROBE_TIMEOUT).is_ok()
}

/// 是否已有同名进程在跑（按 exe 名枚举，大小写不敏感）。
/// llama-server 加载模型要几秒、绑定端口在这几秒之后；只看端口会让「脚本手动启动 + 应用自动拉起」
/// 在加载窗口期各起一个（llama-server 开了地址复用，两个一起 bind 同端口会白白多占一份显存）。
#[cfg(windows)]
pub fn process_running(exe_name: &str) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return false;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let end = pe
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..end]);
                if name.eq_ignore_ascii_case(exe_name) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

#[cfg(not(windows))]
pub fn process_running(_exe_name: &str) -> bool {
    false
}

fn log_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("fluxhub")
        .join("local-translate.log")
}

fn open_log() -> std::io::Result<std::fs::File> {
    let p = log_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(md) = std::fs::metadata(&p) {
        if md.len() > LOG_MAX_BYTES {
            let _ = std::fs::remove_file(&p);
        }
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
}

fn missing_reason(spec: &LaunchSpec) -> Option<String> {
    if !Path::new(&spec.server).is_file() {
        return Some(format!("server missing path={}", spec.server.display()));
    }
    if !Path::new(&spec.model).is_file() {
        return Some(format!("model missing path={}", spec.model.display()));
    }
    None
}

/// 列出目录下的 gguf 模型（字典序，确定性）。本机 `D:\llama.cpp\models` 可能同时放了多个
/// 模型（Qwen3-4B / Hy-MT3-1.8B …），默认模型缺失时用它兜底挑一个可用的。
pub fn list_models(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("gguf"))
                    .unwrap_or(false)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    out.sort();
    out
}

/// 未显式指定模型时的解析：默认模型存在就用它；否则取同目录字典序第一个 gguf。
/// 返回 (模型路径, 同目录可用 gguf 列表)。
pub fn pick_model(default_path: &Path, dir: &Path) -> (Option<PathBuf>, Vec<PathBuf>) {
    let all = list_models(dir);
    if default_path.is_file() {
        return (Some(default_path.to_path_buf()), all);
    }
    (all.first().cloned(), all)
}

/// 拉起单个实例：缺文件 / 端口已有监听 → 跳过；成功则记入 `CHILDREN` 并加入宿主 Job。
fn spawn_checked(spec: &LaunchSpec) {
    if let Some(reason) = missing_reason(spec) {
        fluxhub::elog!("[local-translate] skip: {reason}");
        return;
    }
    if port_in_use(spec.port) {
        fluxhub::elog!(
            "[local-translate] 127.0.0.1:{} 已在运行（外部实例：不接管、退出时不停止）",
            spec.port
        );
        return;
    }
    let log = open_log().ok();
    let mut cmd = Command::new(&spec.server);
    cmd.args(build_args(spec))
        .stdin(Stdio::null())
        .stdout(match &log {
            Some(f) => match f.try_clone() {
                Ok(c) => Stdio::from(c),
                Err(_) => Stdio::null(),
            },
            None => Stdio::null(),
        })
        .stderr(match log {
            Some(f) => Stdio::from(f),
            None => Stdio::null(),
        });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::util::CREATE_NO_WINDOW);
    }
    match cmd.spawn() {
        Ok(child) => {
            let pid = child.id();
            fluxhub::elog!(
                "[local-translate] spawned pid={} model={} ngl={} ctx={} port={} log={}",
                pid,
                spec.model.display(),
                spec.ngl,
                spec.ctx,
                spec.port,
                log_path().display()
            );
            crate::pet_ipc::assign_to_job(&child, pid, "local-translate");
            if let Ok(mut g) = CHILDREN.lock() {
                g.push(child);
            }
        }
        Err(e) => {
            fluxhub::elog!(
                "[local-translate] spawn failed server={} err={e}",
                spec.server.display()
            );
        }
    }
}

/// `setup` 后调用：后台线程探端口 → 未运行则拉起 8080 Qwen3-4B 单实例（不阻塞主窗显示）。
pub fn spawn_service() {
    let spawned = std::thread::Builder::new()
        .name("local-translate".into())
        .spawn(|| {
            if is_disabled_value(env_trim("FLUXHUB_LOCAL_TRANSLATE").as_deref()) {
                fluxhub::elog!("[local-translate] auto-start disabled (FLUXHUB_LOCAL_TRANSLATE)");
                return;
            }
            // 启动时已有 llama-server.exe（如手动跑过脚本、模型正在加载端口还没 bind）：
            // 视为外部实例模式，不接管，退出时也不停止。
            if process_running("llama-server.exe") {
                fluxhub::elog!(
                    "[local-translate] 检测到已有 llama-server.exe（外部实例：不接管、退出时不停止），跳过 8080 自动拉起"
                );
                return;
            }
            let mut general = resolve();
            // 环境变量没显式指定模型、且默认路径不存在时，从同目录挑一个可用 gguf（不写死单个文件）。
            if env_trim("FLUXHUB_LLAMA_MODEL").is_none() && !general.model.is_file() {
                if let Some(dir) = general.model.parent() {
                    let (picked, all) = pick_model(&general.model, dir);
                    if let Some(p) = picked {
                        fluxhub::elog!(
                            "[local-translate] 默认模型缺失，改用目录内模型 {}（可用 {} 个）",
                            p.display(),
                            all.len()
                        );
                        general.model = p;
                    }
                }
            }
            spawn_checked(&general);
        });
    if let Err(e) = spawned {
        fluxhub::elog!("[local-translate] spawn thread failed err={e}");
    }
}

/// 宿主退出回调里同步调用：只停自己拉起的子进程（外部手动启动的实例不碰）。
/// Job 的 `KILL_ON_JOB_CLOSE` 仍是强杀/崩溃路径的兜底。
pub fn shutdown() {
    let taken = CHILDREN.lock().ok().map(|mut g| std::mem::take(&mut *g));
    if let Some(children) = taken {
        for mut child in children {
            let pid = child.id();
            match child.kill() {
                Ok(()) => {
                    let _ = child.wait();
                    fluxhub::elog!("[local-translate] stopped pid={pid} (host exit)");
                }
                Err(e) => {
                    fluxhub::elog!("[local-translate] stop pid={pid} err={e}（可能已自行退出）");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_match_start_script_defaults() {
        let spec = spec_from(None, None, None, None);
        assert_eq!(spec.server, PathBuf::from(DEFAULT_SERVER));
        assert_eq!(spec.model, PathBuf::from(DEFAULT_MODEL));
        assert_eq!(spec.port, 8080);
        assert_eq!(spec.ngl, 99);
        assert_eq!(spec.ctx, 8192);
        let args = build_args(&spec);
        assert_eq!(
            args,
            vec![
                "-m",
                DEFAULT_MODEL,
                "--host",
                "127.0.0.1",
                "--port",
                "8080",
                "-c",
                "8192",
                "-ngl",
                "99",
                "-fa",
                "on",
                "-ctk",
                "q8_0",
                "-ctv",
                "q8_0",
                "-np",
                "1",
                "--jinja",
                "--temp",
                "0.2",
            ]
        );
    }

    #[test]
    fn single_model_mode_only_spawns_qwen3_on_8080() {
        // 用户要求双击桌面图标只拉起单模型：源码不再保留 8081 翻译专用实例的自动拉起。
        let src = include_str!("local_translate.rs");
        assert!(src.contains("spawn_checked(&general)"));
        // 拼接检查词，避免断言字符串本身被 include_str! 命中。
        assert!(!src.contains(&format!("resolve{}", "_mt")));
        assert!(!src.contains(&format!("DEFAULT_MT{}", "_PORT")));
        assert!(!src.contains(&format!("local-translate{}", "-mt.log")));
        let spec = resolve();
        assert_eq!(spec.port, 8080);
        assert_eq!(spec.model, PathBuf::from(DEFAULT_MODEL));
    }

    #[test]
    fn cpu_mode_sets_zero_layers_and_flash_attention_off() {
        let spec = spec_from(Some(r"X:\bin\llama-server.exe"), Some(r"X:\m.gguf"), Some("8082"), Some("0"));
        assert_eq!(spec.port, 8082);
        assert_eq!(spec.ngl, 0);
        let args = build_args(&spec);
        let at = |k: &str| {
            args.iter()
                .position(|a| a == k)
                .and_then(|i| args.get(i + 1).cloned())
                .unwrap_or_default()
        };
        assert_eq!(at("-ngl"), "0");
        assert_eq!(at("-fa"), "off");
        assert_eq!(at("-m"), r"X:\m.gguf");
        assert_eq!(at("--port"), "8082");
        assert_eq!(at("-c"), "8192");
    }

    #[test]
    fn invalid_env_values_fall_back_to_defaults() {
        let spec = spec_from(Some(""), Some("  "), Some("0"), Some("not-a-number"));
        // 空字符串/空串路径按显式传入处理（viewport: 环境读入前已过滤空值），
        // 这里只验证端口/层数的非法值回落默认。
        assert_eq!(spec.port, DEFAULT_PORT);
        assert_eq!(spec.ngl, DEFAULT_NGL);
        let spec2 = spec_from(None, None, Some("70000"), Some("-5"));
        assert_eq!(spec2.port, DEFAULT_PORT);
        assert_eq!(spec2.ngl, DEFAULT_NGL);
    }

    #[test]
    fn disabled_values_are_recognised() {
        for v in ["0", "false", "OFF", " no ", "False"] {
            assert!(is_disabled_value(Some(v)), "{v:?} 应视为关闭");
        }
        for v in [None, Some(""), Some("1"), Some("true"), Some("on"), Some("yes")] {
            assert!(!is_disabled_value(v), "{v:?} 不应视为关闭");
        }
    }

    #[test]
    fn picks_default_model_else_first_sorted_gguf() {
        let dir = std::env::temp_dir().join(format!("fluxhub-lt-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b-model.gguf"), b"x").unwrap();
        std::fs::write(dir.join("a-model.gguf"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("C.GGUF"), b"x").unwrap();
        let all = list_models(&dir);
        assert_eq!(
            all.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(),
            vec!["C.GGUF".to_string(), "a-model.gguf".to_string(), "b-model.gguf".to_string()]
        );
        // 传入的默认路径不存在 → 走同目录兜底：字典序第一个（大写 C 排最前）。
        let missing_default = dir.join("zzz-not-here.gguf");
        let (picked, listed) = pick_model(&missing_default, &dir);
        assert_eq!(listed.len(), 3);
        assert_eq!(picked.unwrap().file_name().unwrap().to_string_lossy(), "C.GGUF");
        // 默认路径存在 → 就用默认。
        let real_default = dir.join("b-model.gguf");
        let (picked2, _) = pick_model(&real_default, &dir);
        assert_eq!(picked2.unwrap(), real_default);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_running_sees_child_by_exe_name() {
        assert!(!process_running("fluxhub-definitely-not-a-real-process.exe"));
        let mut cmd = std::process::Command::new("ping");
        cmd.args(["-n", "10", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(crate::util::CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().expect("spawn ping");
        assert!(process_running("ping.exe"));
        assert!(process_running("PING.EXE"));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn port_probe_detects_listener_and_free_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(port_in_use(port));
        drop(l);
        // 端口回收后应立刻判空闲（Windows 上监听 socket 未 listen 时关闭即可释放）。
        assert!(!port_in_use(port));
    }
}
