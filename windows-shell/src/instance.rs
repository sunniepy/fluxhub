//! 单实例守卫：桌面快捷方式重复点击时，不新开第二个进程/窗口，而是把已有主窗口唤回前台。
//!
//! 背景（用户报「桌面快捷方式打不开」「快捷方式没反应，已多次」）：点快捷方式时若 FluxHub 已在运行
//! （可能被桌宠/托盘隐藏或最小化，或已经成了无主窗的残留进程），旧行为要么再起一个完整宿主进程
//! （第二个窗口不一定出现在最前，还会重复初始化存储与桌宠），要么找不到主窗就静默退出 = 没反应。
//!
//! 这里用会话级命名互斥量认领唯一实例，并保证**任何情况下点快捷方式都有结果**：
//! 1. 旧实例正常（主窗可见/最小化/隐藏）→ 找到主窗，还原 + 显示 + 前置（`AttachThreadInput` 解前台锁）；
//! 2. 旧实例刚被拉起、主窗还没建出来（连点快捷方式/启动竞态）→ 等主窗出现（最多 [`WAIT_MAIN_MS`]）再唤回；
//! 3. 旧实例已无主窗（例如主窗被销毁但进程没退的残留态）→ 结束旧宿主进程（同名 exe，含其桌宠随 Job 退出），
//!    由本次启动接管互斥量并正常起一个可见主窗（自愈，不再「点了没反应」）。

use std::ffi::c_void;

use crate::pet_pipe::wide;

const MUTEX_NAME: &str = "Local\\FluxHubHost";
const MAIN_CLASS: &str = "Tauri Window";
const MAIN_TITLE: &str = "FluxHub";
/// 等旧实例主窗出现的最长时间（覆盖连点快捷方式的启动竞态）。
pub const WAIT_MAIN_MS: u64 = 2500;
const POLL_MS: u64 = 100;

/// 返回 `true`：本进程是唯一实例，继续启动；`false`：已有实例且已请求唤醒，本进程应退出。
pub fn claim() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name = wide(MUTEX_NAME);
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        // 句柄故意持有到进程结束（进程退出由系统释放）；为空按认领成功处理，不挡启动。
        if h.is_null() {
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // 已有实例：等它主窗出现（正常实例通常立刻找到；刚拉起时兜住启动竞态）→ 唤回并退出。
            if let Some(hwnd) = wait_main_window(WAIT_MAIN_MS) {
                wake_existing(hwnd);
                return false;
            }
            // 等不到主窗 = 旧宿主是「无主窗残留」→ 结束它，由本次启动接管重新起可见主窗。
            if reclaim_from_stale() {
                fluxhub::elog!("[instance] 自愈：已结束无主窗旧实例，本次启动接管");
                return true;
            }
            fluxhub::elog!(
                "[instance] 已有实例运行且暂无主窗口（等待 {WAIT_MAIN_MS}ms），本次退出"
            );
            return false;
        }
    }
    true
}

fn find_main_window() -> *mut c_void {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let cls = wide(MAIN_CLASS);
    let title = wide(MAIN_TITLE);
    unsafe { FindWindowW(cls.as_ptr(), title.as_ptr()) }
}

fn wait_main_window(ms: u64) -> Option<*mut c_void> {
    let start = std::time::Instant::now();
    loop {
        let h = find_main_window();
        if !h.is_null() {
            return Some(h);
        }
        if start.elapsed().as_millis() as u64 >= ms {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(POLL_MS));
    }
}

/// 已有实例在跑：最小化就还原，被隐藏就显示，并尽量前置到前台（不抢前台锁失败时至少可见）。
fn wake_existing(hwnd: *mut c_void) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};

    unsafe {
        let iconic = IsIconic(hwnd) != 0;
        let visible = IsWindowVisible(hwnd) != 0;
        if iconic {
            ShowWindow(hwnd, SW_RESTORE);
        } else if !visible {
            ShowWindow(hwnd, SW_SHOW);
        }
        // 前台锁：把当前线程输入队列临时挂到前台线程/目标窗口线程上再前置，
        // 否则后台进程的 SetForegroundWindow 常被系统拒绝（任务栏闪一下但窗口不进来）。
        let cur = GetCurrentThreadId();
        let fg = GetForegroundWindow();
        let fg_tid = if fg.is_null() {
            0
        } else {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        };
        let tgt_tid = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        let attach_fg = fg_tid != 0 && fg_tid != cur;
        let attach_tgt = tgt_tid != 0 && tgt_tid != cur && tgt_tid != fg_tid;
        if attach_fg {
            AttachThreadInput(cur, fg_tid, 1);
        }
        if attach_tgt {
            AttachThreadInput(cur, tgt_tid, 1);
        }
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if attach_fg {
            AttachThreadInput(cur, fg_tid, 0);
        }
        if attach_tgt {
            AttachThreadInput(cur, tgt_tid, 0);
        }
        fluxhub::elog!(
            "[instance] 已有实例，唤起主窗口 hwnd={:p} iconic={iconic} visible={visible}",
            hwnd
        );
    }
}

/// 枚举同名 exe 的其他宿主进程（只可能是残留的旧实例；本进程除外）。
fn sibling_host_pids() -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let me = std::process::id();
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_lowercase()))
        .unwrap_or_else(|| "fluxhub.exe".into());
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            if e.th32ProcessID != me {
                let n = e
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase();
                if name == exe {
                    out.push(e.th32ProcessID);
                }
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

fn terminate(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_TERMINATE,
    };
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return false;
        }
        let ok = TerminateProcess(h, 1) != 0;
        if ok {
            WaitForSingleObject(h, 1500);
        }
        CloseHandle(h);
        ok
    }
}

/// 旧宿主已无主窗（残留进程）：结束它，让本次启动接管。
fn reclaim_from_stale() -> bool {
    let pids = sibling_host_pids();
    let mut killed = 0usize;
    for pid in pids {
        if terminate(pid) {
            killed += 1;
            fluxhub::elog!("[instance] 结束无主窗旧宿主 pid={pid}");
        }
    }
    killed > 0
}
