//! Windows 壳的点击穿透应用：把共享几何结果写成主窗口的 Win32 窗口 region。
//!
//! Win32 对普通顶层窗口没有独立的「只改输入形状」API（`SetWindowRgn` 同时裁
//! 可见区与命中区）。因此这里的语义是**窗口形状级穿透**：`passthrough` 挖掉
//! 的区域既不再接收鼠标，也不再绘制；四周非客户区（标题栏/边框）始终保留，
//! 避免主窗口连同标题栏一起消失。需要「可见但鼠标穿透」的 DOM 覆盖层不在
//! 该契约内（见 design/windows/player-interaction.md §6 与 OSD D16）。
//!
//! 页面坐标是窗口内容区 CSS 逻辑像素：按窗口 `scale_factor` 换算成设备像素，
//! 再平移到整个窗口坐标（含标题栏偏移）后建立 region。

use fluxhub::shell::hit_regions::{self, CaptureRect};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::{POINT, RECT};
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, HRGN, RGN_OR,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

/// 读取主窗口尺寸/缩放并应用 region。成功才回 `applied: true`。
pub fn apply(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let regions = hit_regions::parse(args)?;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "set_hit_regions: main window unavailable".to_string())?;
    let raw = window
        .hwnd()
        .map_err(|e| format!("set_hit_regions: 拿不到主窗口 HWND：{e}"))?;
    let size = window
        .inner_size()
        .map_err(|e| format!("set_hit_regions: 读取主窗口尺寸失败：{e}"))?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let client_w = size.width as i32;
    let client_h = size.height as i32;
    let capture = hit_regions::capture_rects(client_w, client_h, scale, &regions);
    let full_capture = capture.len() == 1
        && capture[0]
            == CaptureRect {
                x: 0,
                y: 0,
                w: client_w,
                h: client_h,
            };
    let hwnd: windows_sys::Win32::Foundation::HWND = raw.0 as _;
    if full_capture {
        // 空清单/没有实际穿透洞：移除自定义 region，恢复系统默认窗口形状与阴影。
        clear_region(hwnd)?;
    } else {
        apply_region(hwnd, client_w, client_h, &capture)?;
    }
    Ok(json!({
        "ok": true,
        "accepted": regions.len(),
        "applied": true,
        "input_capture": if full_capture { "webview" } else { "window-region" },
    }))
}

/// 把内容区捕获矩形换算到整个窗口坐标，并补齐始终保留的非客户区框架。
pub(crate) fn compose_window_region(
    window_w: i32,
    window_h: i32,
    client_x: i32,
    client_y: i32,
    client_w: i32,
    client_h: i32,
    capture: &[CaptureRect],
) -> Vec<CaptureRect> {
    if window_w <= 0 || window_h <= 0 {
        return Vec::new();
    }
    let ox = client_x.clamp(0, window_w);
    let oy = client_y.clamp(0, window_h);
    let cw = (ox + client_w.max(0)).min(window_w) - ox;
    let ch = (oy + client_h.max(0)).min(window_h) - oy;
    let mut rects = Vec::new();
    // 非客户区：标题栏（顶部整条）、底部整条、左右中段。内容区完全穿透时标题栏仍在。
    if oy > 0 {
        rects.push(CaptureRect {
            x: 0,
            y: 0,
            w: window_w,
            h: oy,
        });
    }
    if ox > 0 && ch > 0 {
        rects.push(CaptureRect {
            x: 0,
            y: oy,
            w: ox,
            h: ch,
        });
    }
    if ox + cw < window_w && ch > 0 {
        rects.push(CaptureRect {
            x: ox + cw,
            y: oy,
            w: window_w - (ox + cw),
            h: ch,
        });
    }
    if oy + ch < window_h {
        rects.push(CaptureRect {
            x: 0,
            y: oy + ch,
            w: window_w,
            h: window_h - (oy + ch),
        });
    }
    for r in capture {
        let x = ox + r.x;
        let y = oy + r.y;
        let w = r.w.min(window_w - x);
        let h = r.h.min(window_h - y);
        if x >= 0 && y >= 0 && w > 0 && h > 0 {
            rects.push(CaptureRect { x, y, w, h });
        }
    }
    rects
}

#[cfg(windows)]
fn clear_region(hwnd: windows_sys::Win32::Foundation::HWND) -> Result<(), String> {
    unsafe {
        // SetWindowRgn(hwnd, NULL, TRUE)：移除自定义区域，恢复系统默认形状/阴影。
        if SetWindowRgn(hwnd, std::ptr::null_mut(), 1) == 0 {
            return Err(format!(
                "set_hit_regions: 清除窗口 region 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
}

#[cfg(windows)]
fn apply_region(
    hwnd: windows_sys::Win32::Foundation::HWND,
    client_w: i32,
    client_h: i32,
    capture: &[CaptureRect],
) -> Result<(), String> {
    unsafe {
        let mut origin = POINT { x: 0, y: 0 };
        if ClientToScreen(hwnd, &mut origin) == 0 {
            return Err(format!(
                "set_hit_regions: ClientToScreen 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let mut window_rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut window_rect) == 0 {
            return Err(format!(
                "set_hit_regions: GetWindowRect 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let win_w = window_rect.right - window_rect.left;
        let win_h = window_rect.bottom - window_rect.top;
        let client_x = origin.x - window_rect.left;
        let client_y = origin.y - window_rect.top;
        let rects = compose_window_region(win_w, win_h, client_x, client_y, client_w, client_h, capture);

        let mut region: HRGN = std::ptr::null_mut();
        for r in &rects {
            let part = CreateRectRgn(r.x, r.y, r.x + r.w, r.y + r.h);
            if part.is_null() {
                continue;
            }
            if region.is_null() {
                region = part;
            } else {
                CombineRgn(region, region, part, RGN_OR);
                DeleteObject(part);
            }
        }
        if region.is_null() {
            // 整窗都要求穿透时仍然给出合法空 region。
            region = CreateRectRgn(0, 0, 0, 0);
        }
        if SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
            return Err(format!(
                "set_hit_regions: SetWindowRgn 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
}

#[cfg(not(windows))]
fn clear_region(_hwnd: *mut std::ffi::c_void) -> Result<(), String> {
    Err("set_hit_regions is not implemented on this platform".to_string())
}

#[cfg(not(windows))]
fn apply_region(
    _hwnd: *mut std::ffi::c_void,
    _client_w: i32,
    _client_h: i32,
    _capture: &[CaptureRect],
) -> Result<(), String> {
    Err("set_hit_regions is not implemented on this platform".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_is_preserved_when_client_is_fully_passthrough() {
        let rects = compose_window_region(800, 600, 8, 32, 784, 560, &[]);
        let area: i64 = rects.iter().map(|r| r.w as i64 * r.h as i64).sum();
        // 800*600 - 784*560 = 480000 - 439040 = 40960
        assert_eq!(area, 40_960);
        assert!(rects.iter().any(|r| r.y == 0 && r.w == 800 && r.h == 32));
    }

    #[test]
    fn client_capture_rects_are_offset_into_window_coordinates() {
        let capture = [CaptureRect {
            x: 10,
            y: 20,
            w: 100,
            h: 50,
        }];
        let rects = compose_window_region(400, 300, 0, 0, 400, 300, &capture);
        assert_eq!(
            rects,
            vec![CaptureRect {
                x: 10,
                y: 20,
                w: 100,
                h: 50
            }]
        );
    }
}