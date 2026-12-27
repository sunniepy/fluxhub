//! `fluxhub` 启动器：开一个真窗口，用 S2-D 引擎播一段媒体。
//!
//! 定位：S0 壳体尚未落地前的**最小可启动入口**——桌面快捷方式/启动菜单指向它，
//! 双击能出画面，而不是指向一个不存在的二进制。UI 壳体接上后，入口换成
//! `host_bridge` 驱动的正式界面，`.desktop` 的 `Exec` 不用改。
//!
//! 用法：
//!   fluxhub [media]                        # 默认 build/media/s2e_av.mp4
//!   fluxhub https://host/x.m3u8            # 网络源直接给 URL（IPTV 场景的主要用法）
//!   FLUXHUB_MEDIA=... fluxhub
//!   FLUXHUB_REPORT=1 fluxhub [media]       # 额外打印 PlayReport（验收取证用）
//!   FLUXHUB_REPORT=1 FLUXHUB_REPORT_SECS=60 fluxhub   # 播 60s 后再报 dropped_frames
//!   FLUXHUB_AUDIO=1 fluxhub [media]        # 打开音频输出（默认关；S9 验声卡用）
//!
//! 关窗即退出（窗口从 root 子窗口树消失）；不留后台进程、不留窗口。
use fluxhub::shell::hole::PhysicalRect;
// 「什么算可播放的源」只有一处判据：URL 与本地文件都在 `is_playable_source` 里判，
// 启动器不再自己维护一份前缀表（两份必然会漂）。
use fluxhub::shell::s2d::{is_playable_source, player_engine_config, PlayReport, S2dEngine};

fn default_media() -> String {
    // 二进制可能被拷到 ~/.local/bin，因此按「可执行文件位置 → 源码树」两跳找素材。
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("../build/media/s2e_av.mp4"));
            candidates.push(dir.join("../../build/media/s2e_av.mp4"));
        }
    }
    candidates.push(std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../build/media/s2e_av.mp4"
    )));
    for c in &candidates {
        if c.exists() {
            return c.to_string_lossy().to_string();
        }
    }
    String::new()
}

fn screen_size() -> (i32, i32) {
    use x11rb::connection::Connection;
    match x11rb::connect(None) {
        Ok((conn, n)) => {
            let s = &conn.setup().roots[n];
            (s.width_in_pixels as i32, s.height_in_pixels as i32)
        }
        Err(_) => (1280, 720),
    }
}

fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name).as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

/// 选路事实单独打一段。失败时也要有——真机上「为什么黑」只能靠这段定位，
/// 光看 `FirstFrameTimeout` 分不清是解码坏了还是 GL 后端没注入。
fn print_probe(engine: &S2dEngine) {
    let p = engine.render_probe();
    println!("REPORT render_route={}", p.summary());
    // 这两个字段失败时也要有：判读「走了哪条路」只看它们，
    // 不看 summary 的中文文案（文案会改，字段不会）。
    println!("REPORT render_backend={}", p.selected.as_str());
    println!(
        "REPORT render_degrade={}",
        p.degrade
            .as_ref()
            .map(|d| d.label())
            .unwrap_or_else(|| "none".into())
    );
    println!("REPORT client_api={}", p.capability.client_api_version);
    println!(
        "REPORT render_symbols={}",
        p.capability.render_symbols_present
    );
    println!("REPORT gl_context={}", p.capability.gl_context_available);
    println!("REPORT vo_libmpv={}", p.capability.vo_libmpv_accepted);
    println!(
        "REPORT context_installed={}",
        engine.render_context_installed()
    );
    // 音频实况：`ao_current` 是 mpv 已生效的后端（不是请求值），没开音频或开着但还没
    // 起会话时为 none。S9 验「麒麟能不能出声」只看这个字段，不听人描述。
    println!(
        "REPORT ao_current={}",
        engine.ao_current().unwrap_or_else(|| "none".into())
    );
    println!(
        "REPORT audio_codec={}",
        engine.audio_codec().unwrap_or_else(|| "none".into())
    );
    // 窗口身份与「请求矩形 vs 实际矩形」：真机上按名字/pid 未必搜得到窗口
    // （WM 收进 frame 后 `xprop`/`xdotool search` 都可能空），验收要能直接
    // 用这个 XID 去 `xwininfo`；两个矩形不等就是 WM 没听位置提示。
    let req = engine.window().requested_rect();
    println!("REPORT window_id=0x{:x}", engine.window().id());
    println!(
        "REPORT window_requested={}x{}+{}+{}",
        req.w, req.h, req.x, req.y
    );
    if let Ok(a) = engine.window().absolute_rect() {
        println!("REPORT window_absolute={}x{}+{}+{}", a.w, a.h, a.x, a.y);
    }
}

/// 把 `PlayReport` 打成 `key=value`，一个字段一行。
///
/// 为什么用裸文本而不是 JSON：验收时是 `grep`/`awk` 判读，不引 serde 依赖，
/// 也不用为验收临时给 struct 加 derive。字段名与 `PlayReport` 字段一一对应。
fn print_report(r: &PlayReport) {
    println!("REPORT render_backend={}", r.render_backend.as_str());
    println!(
        "REPORT render_degrade={}",
        r.render_degrade
            .as_ref()
            .map(|d| d.label())
            .unwrap_or_else(|| "none".into())
    );
    println!("REPORT first_frame_ms={}", r.first_frame_ms);
    // 主路径下 non_black_ratio 是「回读成功」标志位（恒 1.0），不是像素统计。
    // 出画的真凭据只有截图/录屏；这里如打印出来，别拿它当「确实有画面」的证据。
    println!(
        "REPORT first_frame_non_black={:.4}",
        r.first_frame.non_black_ratio
    );
    println!("REPORT first_frame_white={:.6}", r.first_frame.white_ratio);
    println!("REPORT pre_frame_white={:.6}", r.pre_frame.white_ratio);
    println!("REPORT misalignment_px={:.2}", r.misalignment_px);
    println!("REPORT depth={}", r.depth);
    println!("REPORT hwdec_requested={}", r.hwdec_requested);
    println!(
        "REPORT hwdec_current={}",
        if r.hwdec_current.is_empty() {
            "none"
        } else {
            &r.hwdec_current
        }
    );
    println!(
        "REPORT vo_current={}",
        r.vo_current.as_deref().unwrap_or("none")
    );
    println!(
        "REPORT video_format={}",
        r.video_format.as_deref().unwrap_or("none")
    );
    match r.video_size {
        Some((w, h)) => println!("REPORT video_size={w}x{h}"),
        None => println!("REPORT video_size=none"),
    }
    match r.dropped_frames {
        Some(n) => println!("REPORT dropped_frames={n}"),
        None => println!("REPORT dropped_frames=none"),
    }
    println!("REPORT api_version={}", r.api_version);
}

fn main() {
    let media = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("FLUXHUB_MEDIA").ok())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(default_media);

    let (sw, sh) = screen_size();
    // 摆放：按**鼠标所在那块显示器**居中，不是按整屏并集。
    // 双屏并排时并集是「左屏+右屏」，按它居中会把窗口正好劈在接缝上——
    // 这是摆放策略问题，不是渲染问题（像素读回来是完整的，用户看到的是裂开的两半）。
    let area = fluxhub::shell::s2d::monitor::pointer_monitor().unwrap_or(PhysicalRect {
        x: 0,
        y: 0,
        w: sw,
        h: sh,
    });
    let w = ((area.w as f64 * 0.8) as i32).clamp(640, 1600);
    let h = ((w as f64 * 9.0 / 16.0) as i32).clamp(360, 900);
    let rect = fluxhub::shell::s2d::monitor::center_in(area, w, h);

    let mut cfg = player_engine_config();
    cfg.title = "FluxHub".into();
    // 音频默认关（headless 验收不需要出声，也避免在没有声卡的机器上多一条失败路径）。
    // `FLUXHUB_AUDIO=1` 显式打开，用于 S9 验「麒麟上声卡能不能真的出声」：
    // 打开后 `ao_current` 会回读 mpv 实际选中的后端（pulse / alsa / null …）。
    cfg.audio = env_flag("FLUXHUB_AUDIO");
    let mut engine = match S2dEngine::open(rect, cfg) {
        Ok(e) => e,
        Err(e) => {
            fluxhub::elog!("FluxHub 启动失败：{e}");
            std::process::exit(2);
        }
    };

    // 本地文件与网络源必须分开判：对 `http://…` 做 `Path::exists()` 永远是 false，
    // 合法源会被误判成「没有可播放的媒体」（真实 m3u8 验收就卡在这里）。
    if !is_playable_source(&media) {
        fluxhub::elog!(
            "没有可播放的媒体：{}（用 fluxhub <文件|http(s)/rtsp/rtmp/udp URL> 指定）",
            if media.is_empty() { "(空)" } else { &media }
        );
        if env_flag("FLUXHUB_REPORT") {
            print_probe(&engine);
        }
        // 报完错必须直接退：落进下面的事件泵后，窗口只要活着就永远不返回，
        // 调用方（脚本 / 桌面双击）看到的是「卡死」，而不是「参数不对」。
        let _ = engine.stop();
        std::process::exit(2);
    }

    if env_flag("FLUXHUB_REPORT") {
        // 验收模式：走 `play()` 才能拿到首帧耗时/硬解/丢帧这些数值。
        // 默认路径仍是 `loadfile_now`（不阻塞、行为一字不改）。
        match engine.play(&media, 20_000) {
            Ok(report) => {
                println!("FluxHub 播放中：{media}");
                print_probe(&engine);
                print_report(&report);
                // 丢帧要播够时间才有意义：`FLUXHUB_REPORT_SECS=60` 采样一次。
                let secs: u64 = std::env::var("FLUXHUB_REPORT_SECS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                if secs > 0 {
                    let t0 = std::time::Instant::now();
                    while t0.elapsed().as_secs() < secs && engine.window().alive() {
                        // 必须继续抽事件，否则 mpv 事件队列满会阻塞解码。
                        let _ = engine.next_event(0.05);
                    }
                    println!(
                        "REPORT dropped_frames_after_{secs}s={}",
                        engine.dropped_frames()
                    );
                    println!("REPORT hwdec_current_after_{secs}s={}", {
                        let h = engine.hwdec_current();
                        if h.is_empty() {
                            "none".to_string()
                        } else {
                            h
                        }
                    });
                    // 音频后端在播够时间后再看一次：起播瞬间 ao 可能还在握手，
                    // 播 N 秒后仍是 none 才是真的没声音。
                    println!(
                        "REPORT ao_current_after_{secs}s={}",
                        engine.ao_current().unwrap_or_else(|| "none".into())
                    );
                    // audio-pts 是音频时钟：>0 才说明样本真的被 ao 消费了，
                    // 只看到 `ao_current=pulse` 不足以证明「有声」。
                    match engine.audio_pts() {
                        Some(t) => println!("REPORT audio_pts_after_{secs}s={t:.3}"),
                        None => println!("REPORT audio_pts_after_{secs}s=none"),
                    }
                }
            }
            Err(e) => {
                // 失败也要把选路事实打全：真机黑屏时这是唯一能区分
                // 「解码坏了」与「主路径选中但没注入 GL」的证据。
                fluxhub::elog!("播放失败 {media}: {e}");
                print_probe(&engine);
                let _ = engine.stop();
                std::process::exit(3);
            }
        }
    } else if let Err(e) = engine.loadfile_now(&media) {
        fluxhub::elog!("加载失败 {media}: {e}");
        let _ = engine.stop();
        std::process::exit(3);
    } else {
        println!("FluxHub 播放中：{media}");
    }

    // 事件泵兼窗口存活检查：关窗即退，不驻留。
    while engine.window().alive() {
        let _ = engine.next_event(0.05);
    }
    let _ = engine.stop();
}
