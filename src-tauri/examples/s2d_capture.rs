//! 真窗口实拍：把 S2-D 洞窗口里的真实像素导出为 PPM。
//!
//! 用法：`cargo run --offline --example s2d_capture -- <media> <out.ppm>`
//! 需要 X 显示（CI 用 Xvfb）。这不是示意图，是 `GetImage` 读回的窗口内容。
use fluxhub::shell::hole::PhysicalRect;
use fluxhub::shell::s2d::{EngineConfig, S2dEngine};
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let media = args.next().ok_or("usage: s2d_capture <media> <out.ppm>")?;
    let out = args.next().ok_or("usage: s2d_capture <media> <out.ppm>")?;

    // 16:9 的「洞」：模拟主区播放位（物理 px）
    let rect = PhysicalRect {
        x: 0,
        y: 0,
        w: 960,
        h: 540,
    };
    let mut engine = S2dEngine::open(rect, EngineConfig::default())?;
    let report = engine.play(&media, 6000)?;

    let (w, h, data) = engine.capture()?;
    let (wu, hu) = (w as usize, h as usize);
    let stride = data.len() / hu.max(1);
    let bpp = (stride / wu.max(1)).max(1);
    let mut rgb = Vec::with_capacity(wu * hu * 3);
    for y in 0..hu {
        for x in 0..wu {
            let i = y * stride + x * bpp;
            if i + 2 >= data.len() {
                break;
            }
            // X11 32bpp 为 BGRX（LSBFirst），PPM 要 RGB
            rgb.push(data[i + 2]);
            rgb.push(data[i + 1]);
            rgb.push(data[i]);
        }
    }
    let mut f = std::fs::File::create(&out)?;
    write!(f, "P6\n{w} {h}\n255\n")?;
    f.write_all(&rgb)?;

    eprintln!(
        "captured {}x{} -> {} | first_frame={}ms vo={:?} hwdec={} fmt={:?} depth={}",
        w,
        h,
        out,
        report.first_frame_ms,
        report.vo_current,
        report.hwdec_current,
        report.video_format,
        report.depth
    );
    Ok(())
}
