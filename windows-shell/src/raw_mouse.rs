//! G23 Pro 飞鼠（空鼠）的 Raw Input 接入（Windows 壳侧）。
//!
//! 背景：G23 Pro 的 2.4G 接收器（`VID_4842&PID_0001`）与 BLE 模式各有一个标准鼠标
//! 集合，系统会照常移动光标——这部分不需要我们做。但飞鼠滚轮（数据 ±120）和右键
//! 若不接管，就只是普通滚动/右键菜单，落不到遥控键表（airmouse：滚轮=音量、
//! 右键=菜单、中键=设备级）。
//!
//! 做法：注册一个只收鼠标 usage（0x01/0x02）的 Raw Input 隐藏窗口（`RIDEV_INPUTSINK`，
//! 因为隐藏窗口永远不会是前台），在 `WM_INPUT` 里按设备路径过滤：
//! - `VID_4842`（2.4G 接收器）或 `VID&011D ... C081`（BLE G23 PRO）才处理；
//! - 物理鼠标/触控板一律忽略，避免误伤；
//! - 仅 FluxHub 前台时转发成 `remote:key`（`AudioVolumeUp/Down`、`ContextMenu`），
//!   与键盘钩子走同一条前端 `input_key` 翻译与 OSD 通道。
//!
//! 边界：位移（dx/dy）交给系统移动光标，这里不重复注入；左键点击是普通点击。
//! 不吞系统事件（Raw Input 只读），所以滚轮同时也会让页面滚动一下——先接受，
//! 后续若确认页面滚动干扰明显，再在前端对滚轮做一次去重。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tauri::AppHandle;

use crate::input_common::{emit_key, own_window_is_foreground};
use crate::pet_pipe::wide;

use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RIDI_DEVICENAME, RID_INPUT, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
    TranslateMessage, RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP, RI_MOUSE_WHEEL,
    WM_INPUT, WNDCLASSW,
};

static APP: OnceLock<AppHandle> = OnceLock::new();

/// 设备路径是否属于 G23 Pro（2.4G 接收器或 BLE HID 接口）。
pub fn is_g23_mouse_name(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    u.contains("VID_4842")
        || (u.contains("VID&011D") && u.contains("C081"))
        || (u.contains("PID&C081") && u.contains("HID"))
}

/// hDevice → 是否 G23（设备名查一次缓存；热路径每帧都会问）。
fn device_is_g23(hdevice: HANDLE) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<isize, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = hdevice as isize;
    if let Ok(g) = cache.lock() {
        if let Some(v) = g.get(&key) {
            return *v;
        }
    }
    let name = unsafe { raw_device_name(hdevice) }.unwrap_or_default();
    let hit = is_g23_mouse_name(&name);
    if let Ok(mut g) = cache.lock() {
        g.insert(key, hit);
    }
    if !name.is_empty() {
        fluxhub::elog!("[raw-mouse] device={} g23={hit} name={name}", key);
    }
    hit
}

unsafe fn raw_device_name(hdevice: HANDLE) -> Option<String> {
    let mut chars: u32 = 0;
    let r = GetRawInputDeviceInfoW(hdevice, RIDI_DEVICENAME, std::ptr::null_mut(), &mut chars);
    if r == u32::MAX || chars == 0 {
        return None;
    }
    let mut buf = vec![0u16; chars as usize + 1];
    let mut size = buf.len() as u32;
    let r = GetRawInputDeviceInfoW(
        hdevice,
        RIDI_DEVICENAME,
        buf.as_mut_ptr() as *mut std::ffi::c_void,
        &mut size,
    );
    if r == u32::MAX || r == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

unsafe fn handle_input(hri: *mut std::ffi::c_void) {
    let hdr = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    let mut size: u32 = 0;
    let n = GetRawInputData(hri, RID_INPUT, std::ptr::null_mut(), &mut size, hdr);
    if n == u32::MAX || size == 0 {
        return;
    }
    let mut buf = vec![0u8; size as usize];
    let got = GetRawInputData(
        hri,
        RID_INPUT,
        buf.as_mut_ptr() as *mut std::ffi::c_void,
        &mut size,
        hdr,
    );
    if got == u32::MAX || (got as usize) < std::mem::size_of::<RAWINPUT>() {
        return;
    }
    let raw = &*(buf.as_ptr() as *const RAWINPUT);
    if raw.header.dwType != RIM_TYPEMOUSE {
        return;
    }
    if !device_is_g23(raw.header.hDevice) {
        return;
    }
    if !own_window_is_foreground() {
        return;
    }
    let m = raw.data.mouse;
    let btn = m.Anonymous.Anonymous;
    let flags = btn.usButtonFlags as u32;
    if flags & RI_MOUSE_WHEEL != 0 {
        let delta = btn.usButtonData as i16;
        if delta > 0 {
            emit_key(APP.get(), "AudioVolumeUp", None);
        } else if delta < 0 {
            emit_key(APP.get(), "AudioVolumeDown", None);
        }
    }
    if flags & RI_MOUSE_RIGHT_BUTTON_DOWN != 0 {
        emit_key(APP.get(), "ContextMenu", Some("down"));
    }
    if flags & RI_MOUSE_RIGHT_BUTTON_UP != 0 {
        emit_key(APP.get(), "ContextMenu", Some("up"));
    }
    // 中键：设备级（无内核动作），不转发。
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_INPUT {
        handle_input(lp as *mut std::ffi::c_void);
        return 0;
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// 在独立线程里建隐藏窗口并注册 Raw Input。
pub fn install(app: AppHandle) {
    if APP.set(app).is_err() {
        return; // 幂等
    }
    std::thread::Builder::new()
        .name("fluxhub-raw-mouse".into())
        .spawn(|| unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            let cls = wide("FluxHubRawMouse");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                cls.as_ptr(),
                cls.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                fluxhub::elog!(
                    "[raw-mouse] 隐藏窗口创建失败 err={}",
                    std::io::Error::last_os_error()
                );
                return;
            }
            let rid = RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02, // 鼠标
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            };
            if RegisterRawInputDevices(&rid, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) == 0 {
                fluxhub::elog!(
                    "[raw-mouse] Raw Input 注册失败 err={}",
                    std::io::Error::last_os_error()
                );
                return;
            }
            fluxhub::elog!(
                "[raw-mouse] G23 飞鼠 Raw Input 已安装（仅前台生效：滚轮=音量 / 右键=菜单）"
            );
            let mut msg: std::mem::MaybeUninit<windows_sys::Win32::UI::WindowsAndMessaging::MSG> =
                std::mem::MaybeUninit::uninit();
            loop {
                let r = GetMessageW(msg.as_mut_ptr(), std::ptr::null_mut(), 0, 0);
                if r <= 0 {
                    break;
                }
                let msg = msg.assume_init_mut();
                TranslateMessage(msg);
                DispatchMessageW(msg);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_name_filter_accepts_g23_and_rejects_ordinary_mice() {
        assert!(is_g23_mouse_name(
            r"\\?\hid#vid_4842&pid_0001&mi_03#8&719578f&0&0000#{378de44c-56ef-11d1-bc8c-00a0c91405dd}"
        ));
        assert!(is_g23_mouse_name(
            r"\\?\hid#vid&011d&pid&c081&col02#1&2d3f4e5&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}"
        ));
        assert!(!is_g23_mouse_name(
            r"\\?\hid#vid_046d&pid_c548&mi_01&col01#9&1abb0cbb&0&0000#{378de44c-56ef-11d1-bc8c-00a0c91405dd}"
        ));
    }
}
