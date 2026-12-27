//! Windows 壳内跨模块共用的平台小工具：只收「多个模块各抄一份」的薄封装。
//!
//! - [`CREATE_NO_WINDOW`]：拉起控制台程序（where.exe / powershell / taskkill / ffmpeg / mpv…）
//!   时不弹控制台黑框的 `CreateProcess` 标志；
//! - [`now_ms`]：Unix 毫秒时间戳（直接转出 `fluxhub::kernel::now_ms`，与内核同一份时钟口径）；
//! - [`where_exe`]：`where.exe <name>` 解析 PATH 上的可执行文件；
//! - [`powershell`]：`powershell.exe -EncodedCommand` 启动器（脚本转 UTF-16LE + Base64，不弹控制台）。

use std::path::PathBuf;
use std::process::{Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// `CREATE_NO_WINDOW`：不弹控制台黑框（仅 Windows 有意义）。
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 当前 Unix 毫秒时间戳（复用内核 `fluxhub::kernel::now_ms`，不在此另抄一份）。
pub use fluxhub::kernel::now_ms;

/// `where.exe <name>` 解析 PATH 上的可执行文件；找不到返回 None。
pub fn where_exe(name: &str) -> Option<PathBuf> {
    let mut cmd = Command::new("where.exe");
    cmd.arg(name);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .to_string();
    let p = PathBuf::from(line);
    p.is_file().then_some(p)
}

/// UTF-16LE 字节（PowerShell `-EncodedCommand` 的入参格式）。
pub fn utf16le(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// 标准 Base64 编码（避免为一条命令引入依赖）。
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(T[(b[0] >> 2) as usize] as char);
        out.push(T[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn encoded_command(script: &str) -> String {
    base64(&utf16le(script))
}

/// 拉起一段 PowerShell 脚本：`-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand`。
///
/// 默认 stdin 静默、stdout 走管道、stderr 静默、不弹控制台；不需要 stdout 的调用方
/// 再链一个 `.stdout(Stdio::null())`。
pub fn powershell(script: &str) -> Command {
    let mut c = Command::new("powershell.exe");
    c.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        &encoded_command(script),
    ]);
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_ms_is_a_unix_millisecond_stamp() {
        // 2023-11 之后的毫秒时间戳一定大于 1.7e12：守住「毫秒、不是秒/微秒」的口径。
        assert!(now_ms() > 1_700_000_000_000, "now_ms 应是 Unix 毫秒时间戳");
    }

    #[test]
    fn powershell_builder_encodes_script_into_args() {
        // 只构造命令、不拉起进程：确认脚本经 UTF-16LE + Base64 走 `-EncodedCommand`。
        let cmd = powershell("Write-Output 'hi'");
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|a| a == "-NoProfile"), "{args:?}");
        assert!(args.iter().any(|a| a == "-NonInteractive"), "{args:?}");
        assert!(args.iter().any(|a| a == "-EncodedCommand"), "{args:?}");
        let expect = encoded_command("Write-Output 'hi'");
        assert_eq!(args.last().map(String::as_str), Some(expect.as_str()));
    }
}
