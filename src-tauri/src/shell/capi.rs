//! 给非 Rust 壳用的 C ABI（Qt6 C++）。
//!
//! 为什么需要：Qt6 壳是 C++，不能直接调 Rust 类型。但它必须和 WebKit/Tauri2
//! 壳回答**同一套命令**，所以只暴露一个薄入口，进去就是 [`host_api`]。
//!
//! 约定：
//! - 入参出参都是 JSON 文本，跨语言不再定义第二套结构；
//! - 返回的 `char*` 由本库分配，调用方**必须**用 [`fh_host_free`] 释放；
//! - 任何空指针都不 panic（`extern "C"` 里 panic 是未定义行为），返回错误 JSON。
use super::host_api::{self, HostReply, HostShell};
use serde_json::{json, Value};
use std::ffi::{c_char, CStr, CString};
use std::ptr;

/// 读取 C 字符串。空指针 → `None`，非法 UTF-8 用 lossy 转换保住可用性。
unsafe fn cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    Some(
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// JSON 文本 → 由本库分配的 C 字符串。含 NUL 的文本会退化成错误 JSON。
fn into_c(value: &Value) -> *mut c_char {
    match CString::new(value.to_string()) {
        Ok(c) => c.into_raw(),
        Err(_) => CString::new("{\"ok\":false,\"result\":null,\"error\":\"invalid utf8\"}")
            .map(|c| c.into_raw())
            .unwrap_or(ptr::null_mut()),
    }
}

/// 分发一条宿主命令。
///
/// `shell` ∈ `linux-webkit` / `linux-qt` / `windows-tauri`；
/// `args_json` 为 `{}` 或具体参数；返回 `{ok, result, error}`。
///
/// # Safety
/// 三个指针要么为空，要么指向以 NUL 结尾的合法 C 字符串。
#[no_mangle]
pub unsafe extern "C" fn fh_host_dispatch(
    shell: *const c_char,
    name: *const c_char,
    args_json: *const c_char,
) -> *mut c_char {
    let reply = match (unsafe { cstr(shell) }, unsafe { cstr(name) }) {
        (Some(shell), Some(name)) => {
            let args = unsafe { cstr(args_json) }
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .unwrap_or_else(|| json!({}));
            match HostShell::parse(&shell) {
                Some(sh) => host_api::dispatch_or_unsupported(sh, &name, &args),
                None => HostReply::err(format!("unknown shell: {shell}")),
            }
        }
        (None, _) => HostReply::err("shell is null"),
        (_, None) => HostReply::err("command name is null"),
    };
    into_c(&reply.to_json())
}

/// 命令表，供 C++ 侧自检/生成 slot，避免 C++ 里硬编码一份然后漂移。
#[no_mangle]
pub extern "C" fn fh_host_commands() -> *mut c_char {
    into_c(&json!(host_api::all_commands()))
}

/// 壳启动时调一次：打开持久库（`<data_dir>/fluxhub.db`）。
///
/// 为什么是独立符号、而不是一条共享命令 `storage_open`：
/// 打开库是**生命周期**，不是用户动作。WebKit 壳在 `run()` 里、Windows 壳在 Tauri
/// `setup` 里做的都是同一件事；Qt 壳若改走 `dispatch("storage_open")`，三个壳里
/// 就它一个把启动副作用塞进命令通道 —— 查「库为什么没落盘」要多绕一层，
/// 而且命令侧一旦能开库，单测就又会往真实用户目录写（那是 L1 之前的坑）。
///
/// 返回 `{shell, storage, path?, problem?}`：
/// - `ok: true` 表示**这次调用成功**，不代表落盘成功；
/// - `storage: "persistent"` 才是真落盘，`"ephemeral"` 时 C++ 侧必须提示用户
///   「本次不保存」，不能假装成功（与 `settings_set` 的回包口径一致）。
///
/// # Safety
/// `shell` 要么为空，要么指向以 NUL 结尾的合法 C 字符串。
#[no_mangle]
pub unsafe extern "C" fn fh_host_init(shell: *const c_char) -> *mut c_char {
    let shell_id = unsafe { cstr(shell) }.unwrap_or_else(|| "unknown".into());
    let reply = match HostShell::parse(&shell_id) {
        None => HostReply::err(format!("unknown shell: {shell_id}")),
        Some(sh) => match host_api::storage_init() {
            Ok(path) => HostReply::ok(json!({
                "shell": sh.platform(),
                "storage": "persistent",
                "path": path.display().to_string(),
            })),
            // 降级不算「调用失败」：库仍可用（内存），只是活不过进程。
            Err(reason) => HostReply::ok(json!({
                "shell": sh.platform(),
                "storage": "ephemeral",
                "path": Value::Null,
                "problem": reason,
            })),
        },
    };
    into_c(&reply.to_json())
}

/// 壳退出前调一次：关库，让 SQLite 把 WAL 收尾（checkpoint + 删 `-wal`/`-shm`）。
///
/// 不调也不会坏（进程退出时一样会收尾，只是留下 WAL 等下次恢复），所以壳可以省略；
/// 但「干净退出」是诊断的一部分，Qt 壳在 `aboutToQuit` 上调一次成本为零。
#[no_mangle]
pub extern "C" fn fh_host_shutdown() -> *mut c_char {
    let closed = host_api::storage_shutdown();
    into_c(&HostReply::ok(json!({ "closed": closed })).to_json())
}

/// 释放 [`fh_host_dispatch`] / [`fh_host_commands`] 返回的字符串。
///
/// # Safety
/// `s` 必须是本库返回且尚未释放的指针；重复释放是未定义行为。
#[no_mangle]
pub unsafe extern "C" fn fh_host_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(shell: &str, name: &str, args: &str) -> Value {
        let sh = CString::new(shell).unwrap();
        let nm = CString::new(name).unwrap();
        let ar = CString::new(args).unwrap();
        let out = unsafe { fh_host_dispatch(sh.as_ptr(), nm.as_ptr(), ar.as_ptr()) };
        assert!(!out.is_null(), "dispatch 不能返回空指针");
        let text = unsafe { CStr::from_ptr(out) }
            .to_string_lossy()
            .into_owned();
        unsafe { fh_host_free(out) };
        serde_json::from_str(&text).expect("must be valid JSON")
    }

    #[test]
    fn qt_shell_reports_its_own_platform() {
        let v = call("linux-qt", "host_info", "{}");
        assert_eq!(v["ok"], true);
        assert_eq!(v["result"]["platform"], "linux-qt");
        assert_eq!(v["result"]["renderer"], "QtWebEngine");
    }

    #[test]
    fn ping_round_trips_through_c_abi() {
        let v = call("linux-qt", "ping", "{}");
        assert_eq!(v["ok"], true);
        assert_eq!(v["result"], "pong");
    }

    #[test]
    fn unknown_shell_is_rejected_not_guessed() {
        let v = call("qt6", "ping", "{}");
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("unknown shell"));
    }

    #[test]
    fn null_inputs_do_not_crash() {
        let out = unsafe { fh_host_dispatch(ptr::null(), ptr::null(), ptr::null()) };
        assert!(!out.is_null());
        unsafe { fh_host_free(out) };
    }

    #[test]
    fn command_list_matches_host_api() {
        let out = fh_host_commands();
        let text = unsafe { CStr::from_ptr(out) }
            .to_string_lossy()
            .into_owned();
        unsafe { fh_host_free(out) };
        let v: Value = serde_json::from_str(&text).unwrap();
        let names: Vec<&str> = v
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(names, host_api::all_commands());
    }

    #[test]
    fn play_open_is_explicitly_pending_not_unsupported() {
        let v = call("linux-qt", "play_open", "{}");
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("play_open"));
    }

    // ---- L1：Qt 壳的生命周期符号（init / shutdown）----
    //
    // 这两条是 C++ 侧唯一会踩到的两个新符号，所以测试也要走**同一对符号**，
    // 而不是直接调 Rust 函数——否则测的是另一条路径。

    fn call_init(shell: &str) -> Value {
        let sh = CString::new(shell).unwrap();
        let out = unsafe { fh_host_init(sh.as_ptr()) };
        let text = unsafe { CStr::from_ptr(out) }
            .to_string_lossy()
            .into_owned();
        unsafe { fh_host_free(out) };
        serde_json::from_str(&text).unwrap()
    }

    fn call_shutdown() -> Value {
        let out = fh_host_shutdown();
        let text = unsafe { CStr::from_ptr(out) }
            .to_string_lossy()
            .into_owned();
        unsafe { fh_host_free(out) };
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn init_and_shutdown_round_trip_through_the_c_abi() {
        // 改 FLUXHUB_DATA_DIR 是进程级副作用，必须与 storage 那边、EPG 命令测试串行。
        let _env = crate::kernel::storage::test_env::lock();
        // 从「没有库」开始：单例是进程级的，别的前序测试可能留了一个指向别的临时目录的句柄。
        call_shutdown();
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-capi-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::env::set_var("FLUXHUB_DATA_DIR", &dir);

        // 第一次 init：必须真的落盘，且路径就在注入目录下。
        let v = call_init("linux-qt");
        assert_eq!(v["ok"], true, "init 自身不该失败：{v}");
        assert_eq!(v["result"]["storage"], "persistent");
        assert_eq!(v["result"]["shell"], "linux-qt");
        assert!(v["result"]["path"]
            .as_str()
            .unwrap()
            .starts_with(dir.to_str().unwrap()));

        // 幂等：再调一次不能换库、不能报错。
        let again = call_init("linux-qt");
        assert_eq!(again["result"]["path"], v["result"]["path"]);

        // 写一条设置，回包要说 persistent。
        let w = call(
            "linux-qt",
            "settings_set",
            r#"{"settings":{"v":1,"appearance":{"theme":"B"}}}"#,
        );
        assert_eq!(w["ok"], true, "settings_set 失败：{w}");
        assert_eq!(w["result"]["storage"], "persistent");

        // 关库 → 之后的命令仍可用，但必须明说 ephemeral（不能假装还连着磁盘）。
        assert_eq!(call_shutdown()["result"]["closed"], true);
        // 幂等：紧接着再关一次，没有句柄就返回 false（不能报错）。
        assert_eq!(call_shutdown()["result"]["closed"], false);
        let g = call("linux-qt", "settings_get", "{}");
        assert_eq!(g["ok"], true);
        assert_eq!(g["result"]["storage"], "ephemeral");
        assert!(
            g["result"]["problem"]
                .as_str()
                .unwrap_or("")
                .contains("storage_init"),
            "降级要说清原因，不能只给一句 ephemeral：{g}"
        );
        assert!(
            g["result"]["settings"].is_null(),
            "临时库不该读到最后一次落盘的值"
        );

        // 同进程重开（Qt 关窗不退出进程的场景）：必须回到持久库并读回数据。
        let reopen = call_init("linux-qt");
        assert_eq!(
            reopen["result"]["storage"], "persistent",
            "关库后重开必须能升级回持久库"
        );
        let g2 = call("linux-qt", "settings_get", "{}");
        assert_eq!(g2["result"]["storage"], "persistent");
        assert_eq!(
            g2["result"]["settings"]["v"], 1,
            "重启后必须读回上次写的设置"
        );
        assert_eq!(g2["result"]["settings"]["appearance"]["theme"], "B");

        call_shutdown();
        std::env::remove_var("FLUXHUB_DATA_DIR");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn init_rejects_unknown_shell_instead_of_opening_a_db() {
        let _env = crate::kernel::storage::test_env::lock();
        let dir = std::env::temp_dir().join(format!(
            "fluxhub-capi-bad-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::env::set_var("FLUXHUB_DATA_DIR", &dir);
        let v = call_init("qt6");
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("unknown shell"));
        assert!(
            !dir.exists(),
            "壳名不认就不能建目录/建库，否则等于替别人开了库"
        );
        std::env::remove_var("FLUXHUB_DATA_DIR");
    }
}
