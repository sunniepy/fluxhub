//! 桌宠命名管道协议公共件（宿主 `windows-shell` 与桌宠 `pet-shell` 共用一份）。
//!
//! 两个 crate 各自在主文件里以 `#[path = "../../shared/pet_pipe.rs"] mod pet_pipe;`
//! 引入本文件：管道名后缀/名称与「往管道写一段字节」的 Win32 调用只在这里定义一次，
//! 避免两侧各抄一份后悄悄漂移（后缀算法不一致会直接连不上管道）。

use std::ffi::c_void;

/// `CreateFileW` / `CreateNamedPipeW` 的失败句柄哨兵（-1）。
pub const INVALID: *mut c_void = -1isize as *mut c_void;
/// 单行缓冲上限：两侧都按 4096 字节开管道缓冲，积压超 4 倍按坏行丢弃。
pub const MAX_LINE_BYTES: usize = 4096;

const GENERIC_WRITE: u32 = 0x4000_0000;

/// UTF-16（以 0 结尾）宽字符串，喂给 CreateFileW / CreateNamedPipeW / OpenMutexW 等 Win32 调用。
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 管道名后缀：USERNAME + LOCALAPPDATA 的 DefaultHasher（两侧必须同算法，否则连不上）。
pub fn suffix() -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::env::var("USERNAME").unwrap_or_default().hash(&mut h);
    std::env::var("LOCALAPPDATA")
        .unwrap_or_default()
        .hash(&mut h);
    format!("{:016x}", h.finish())
}

/// 桌宠收请求管道：`\\.\pipe\fluxhub-pet-<suffix>`（宿主 → 桌宠推事件）。
pub fn pet_pipe_name() -> String {
    format!("\\\\.\\pipe\\fluxhub-pet-{}", suffix())
}

/// 宿主收请求管道：`\\.\pipe\fluxhub-main-<suffix>`（桌宠 → 宿主发请求）。
pub fn main_pipe_name() -> String {
    format!("\\\\.\\pipe\\fluxhub-main-{}", suffix())
}

/// 单向写一段字节到命名管道（调用方负责换行与分帧）；管道不存在返回 `pipe_not_running`，
/// 写失败返回 `write_failed`。
pub fn write_pipe_bytes(pipe_name: &str, bytes: &[u8]) -> Result<(), String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, WriteFile, OPEN_EXISTING};
    let name = wide(pipe_name);
    unsafe {
        let h = CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if h == INVALID || h.is_null() {
            return Err("pipe_not_running".into());
        }
        let mut written: u32 = 0;
        let ok = WriteFile(
            h,
            bytes.as_ptr(),
            bytes.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        );
        CloseHandle(h);
        if ok == 0 {
            return Err("write_failed".into());
        }
    }
    Ok(())
}

/// 在后台线程启动命名管道服务端：反复建管道、等待连接、按 `\n` 拆行后回调 `on_line`。
///
/// 宿主 `windows-shell/src/pet_ipc.rs` 与桌宠 `pet-shell/src/ipc.rs` 原先各自抄了一份
/// 建管道 / 读循环 / 拆行 / 超长丢弃逻辑；统一到这里，回调只收非空 UTF-8 文本行。
/// `on_error` 接收 `"create_failed"` / `"connect_failed"` 事件名（两侧可自行决定是否落日志）。
pub fn spawn_pipe_server(
    thread_name: &str,
    pipe_name: &str,
    on_line: impl Fn(&str) + Send + 'static,
    on_error: Option<fn(&str)>,
) {
    let pipe_name = pipe_name.to_string();
    let _ = std::thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || unsafe {
            use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_PIPE_CONNECTED};
            use windows_sys::Win32::Storage::FileSystem::{ReadFile, PIPE_ACCESS_INBOUND};
            use windows_sys::Win32::System::Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
            };
            let name = wide(&pipe_name);
            loop {
                let h = CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    PIPE_UNLIMITED_INSTANCES,
                    MAX_LINE_BYTES as u32,
                    MAX_LINE_BYTES as u32,
                    0,
                    std::ptr::null(),
                );
                if h == INVALID || h.is_null() {
                    if let Some(log) = on_error {
                        log("create_failed");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    continue;
                }
                let connected = ConnectNamedPipe(h, std::ptr::null_mut());
                if connected == 0 && GetLastError() != ERROR_PIPE_CONNECTED {
                    if let Some(log) = on_error {
                        log("connect_failed");
                    }
                    CloseHandle(h);
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    continue;
                }
                let mut buf = [0u8; 1024];
                let mut pending: Vec<u8> = Vec::new();
                loop {
                    let mut n: u32 = 0;
                    let ok = ReadFile(
                        h,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        &mut n,
                        std::ptr::null_mut(),
                    );
                    if ok == 0 || n == 0 {
                        break;
                    }
                    pending.extend_from_slice(&buf[..n as usize]);
                    while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = pending.drain(..=pos).collect();
                        let text = String::from_utf8_lossy(&line).trim().to_string();
                        if !text.is_empty() {
                            on_line(&text);
                        }
                    }
                    if pending.len() > MAX_LINE_BYTES * 4 {
                        pending.clear();
                    }
                }
                DisconnectNamedPipe(h);
                CloseHandle(h);
            }
        });
}