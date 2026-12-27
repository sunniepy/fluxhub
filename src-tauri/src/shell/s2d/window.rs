//! X11 洞窗口：按物理矩形开窗、黑底、同步尺寸、读取窗内真实像素。
//!
//! 职责边界：**只做窗口与像素**，不做布局计算（几何来自 `shell::hole` 的
//! `to_physical`，本模块不重复算 DPI）。取像素走 `GetImage`，测的是「屏幕上
//! 实际是什么」，而不是播放器自报状态——首帧/白闪这类验收必须看真像素。
use super::EngineError;
use crate::shell::hole::{misalignment_px, PhysicalRect};
use x11rb::connection::Connection;
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt, CreateWindowAux, EventMask, ImageFormat, MapState,
    PropMode, StackMode, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;
use x11rb::COPY_FROM_PARENT;

/// 回读像素遇 `BadMatch`（窗口瞬时不可视图）时的重试上限。
/// 每次重试最多等 `CAPTURE_WAIT_VIEWABLE_MS` + 5ms，总上限约 1.1s——
/// 足够跨过 WM 的 reparent，又不至于把真失败拖成「卡住」。
const CAPTURE_RETRIES: u32 = 20;
const CAPTURE_WAIT_VIEWABLE_MS: u64 = 50;

/// 错位容忍：4px 以内算「摆对了」（S2-B 门禁口径），也用作「窗口已落定」的判据。
const SETTLE_TOLERANCE_PX: f64 = 4.0;

/// 是不是「窗口此刻不可视图」那一类 X 错误（`GetImage` 对不可视图窗口报 `BadMatch`）。
fn is_bad_match(e: &x11rb::errors::ReplyError) -> bool {
    matches!(
        e,
        x11rb::errors::ReplyError::X11Error(err)
            if err.error_kind == x11rb::protocol::ErrorKind::Match
    )
}

/// 窗口身份：`WM_CLASS` 的 instance / class 两段。
///
/// class 取**二进制 basename**（`fluxhub`），与 `.desktop` 的 `StartupWMClass`
/// 同一口径——两条名字不一致时任务栏会把窗口当另一个程序。
const WINDOW_INSTANCE: &str = "fluxhub";
const WINDOW_CLASS: &str = "fluxhub";

/// map 之前写身份：`WM_CLASS` + `_NET_WM_PID`。
///
/// 缺 `WM_CLASS` 的窗口在任务栏/窗口列表里是「未知程序」；缺 `_NET_WM_PID`
/// 则 `xdotool search --pid` / 崩溃上报都没法把窗口和进程对上（真机实测两者都缺）。
fn set_identity(conn: &RustConnection, win: Window) -> Result<(), EngineError> {
    let wm_class = format!("{WINDOW_INSTANCE}\0{WINDOW_CLASS}");
    conn.change_property8(
        PropMode::REPLACE,
        win,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        wm_class.as_bytes(),
    )
    .map_err(|e| EngineError::X11(format!("change WM_CLASS: {e}")))?;
    let pid_atom = conn
        .intern_atom(false, b"_NET_WM_PID")
        .map_err(|e| EngineError::X11(format!("intern _NET_WM_PID: {e}")))?
        .reply()
        .map_err(|e| EngineError::X11(format!("intern _NET_WM_PID reply: {e}")))?
        .atom;
    conn.change_property32(
        PropMode::REPLACE,
        win,
        pid_atom,
        AtomEnum::CARDINAL,
        &[std::process::id()],
    )
    .map_err(|e| EngineError::X11(format!("change _NET_WM_PID: {e}")))?;
    Ok(())
}

/// map 之前写 `WM_NORMAL_HINTS`：把「位置由程序指定」这件事显式告诉 WM。
///
/// 不写这一条，ICCCM 里窗口就是「没指定位置」，WM 完全可以按自己的策略摆放。
/// 真机 :0（ukwm）实测：同一份二进制、同一个请求矩形 (640,510,1600,900)，窗口被
/// 摆到 x≈1458，`misalignment_px=818.35`；补上 `USPosition|PPosition` 后回到 0.00。
/// Xvfb 没有 WM，写不写都 0.00——所以这缺陷只有在真桌面上才看得见。
fn set_placement_hints(
    conn: &RustConnection,
    win: Window,
    rect: &PhysicalRect,
    with_position: bool,
) -> Result<(), EngineError> {
    let spec = WmSizeHintsSpecification::UserSpecified;
    let hints = WmSizeHints {
        position: with_position.then_some((spec, rect.x, rect.y)),
        size: Some((spec, rect.w.max(1), rect.h.max(1))),
        ..Default::default()
    };
    hints
        .set_normal_hints(conn, win)
        .map_err(|e| EngineError::X11(format!("set WM_NORMAL_HINTS: {e}")))?;
    Ok(())
}

/// 窗内像素统计（用于首帧非黑、白闪判定）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameStats {
    pub pixels: u64,
    /// 非黑像素占比（max(r,g,b) > 16）。
    pub non_black_ratio: f64,
    /// 纯白像素占比（min(r,g,b) > 240）：白闪的客观指标。
    pub white_ratio: f64,
    /// 平均亮度 0..1。
    pub mean_luma: f64,
}

impl FrameStats {
    /// 空窗（未出帧）判定：几乎全黑即视为无内容。
    pub fn is_black(&self) -> bool {
        self.non_black_ratio < 0.002
    }
}

pub struct X11Window {
    conn: RustConnection,
    root: Window,
    /// 实际父窗口：旧模式 = `root`；附着模式 = 宿主容器（GtkSocket / Qt widget）。
    /// `alive()` / 残留检查都以它为准，不能假设父窗口永远是 root。
    parent: Window,
    win: Window,
    /// 附着模式：窗口 reparent 到宿主容器、用容器本地坐标、Drop 只销毁自建窗口。
    attached: bool,
    /// 位置是否由本模块决定。`open`（root 子窗口）与 `open_child`（宿主容器内指定
    /// 偏移的子窗口）为 true；`open_attached`（GtkSocket/Qt 整块容器）为 false——
    /// 那种情况下位置归宿主布局，我们只管尺寸。
    positioned: bool,
    /// 请求的屏幕矩形（布局目标）。附着模式下用它和 `screen_geometry()` 比错位。
    rect: PhysicalRect,
    depth: u8,
    /// 创建窗口时继承的 root visual。EGL window surface 必须选同一个 visual，
    /// 否则 eglCreateWindowSurface 会以 EGL_BAD_MATCH 拒绝。
    root_visual: u32,
    destroyed: bool,
}

impl X11Window {
    /// 按物理矩形开窗并 map。background_pixel=0（黑）——先铺黑底再映射，
    /// 避免「白底一闪」；这是 S2-D「切台不闪」的窗口侧前提。
    pub fn open(
        rect: PhysicalRect,
        title: &str,
        event_mask: EventMask,
    ) -> Result<Self, EngineError> {
        Self::open_inner(rect, None, true, title, event_mask)
    }

    /// 附着模式：把视频窗口挂到宿主提供的原生容器里。
    ///
    /// 与 `open` 的差异只有三处，渲染和像素读取完全一致：
    /// - 父窗口从 `root` 换成 `parent`（GtkSocket / Qt widget 的 XID）；
    /// - 创建坐标改成容器本地 `(0, 0)`——窗口移动、多显示器原点、DPI 都交给宿主，
    ///   从设计上消除「布局矩形与原生窗口各自换算」的错位来源；
    /// - `Drop` 只销毁自建窗口，**不销毁 `parent`**（那是宿主的，生命周期归宿主）。
    ///
    /// 前置条件：`parent` 必须已 realize 并 map，否则子窗口进不了 VIEWABLE，
    /// 这里会在 500ms 后如实报错，不会假装成功。
    pub fn open_attached(
        parent: Window,
        rect: PhysicalRect,
        title: &str,
        event_mask: EventMask,
    ) -> Result<Self, EngineError> {
        Self::open_inner(rect, Some(parent), false, title, event_mask)
    }

    /// 内嵌模式：在宿主容器的**指定偏移**处开一个子窗口（页面里的视频区）。
    ///
    /// 与 `open_attached` 的唯一差异是位置由我们决定：`rect.x/y` 是相对宿主
    /// 客户区的偏移。主窗口的 WebView 铺满整个客户区，播放器要嵌在「视频区」
    /// 那一块时，就必须能指定偏移，否则只能贴 (0,0) 盖住整页。
    ///
    /// 子窗口天然叠在宿主自身绘制内容之上（X11：子窗口永远在父窗口内容之上），
    /// 因此不需要给主窗口开透明洞；这里再显式 raise 一次，把「后建的兄弟窗口
    /// 盖住它」这种情形也排掉（WebKit 若为视图另建了 GdkWindow，两者就是兄弟）。
    pub fn open_child(
        parent: Window,
        rect: PhysicalRect,
        title: &str,
        event_mask: EventMask,
    ) -> Result<Self, EngineError> {
        Self::open_inner(rect, Some(parent), true, title, event_mask)
    }

    fn open_inner(
        rect: PhysicalRect,
        attach: Option<Window>,
        positioned: bool,
        title: &str,
        event_mask: EventMask,
    ) -> Result<Self, EngineError> {
        let (conn, screen_num) =
            x11rb::connect(None).map_err(|e| EngineError::X11(format!("connect: {e}")))?;
        let root = conn.setup().roots[screen_num].root;
        let root_visual = conn.setup().roots[screen_num].root_visual;
        let win = conn
            .generate_id()
            .map_err(|e| EngineError::X11(format!("gen id: {e}")))?;
        // parent + 创建坐标一起决定坐标系：
        // - 旧模式：parent=root，坐标=屏幕绝对（布局结算的物理矩形）；
        // - 附着模式：parent=宿主容器，坐标=容器本地原点。
        let (parent, x, y, attached) = match attach {
            None => (root, rect.x, rect.y, false),
            Some(p) => (
                p,
                if positioned { rect.x } else { 0 },
                if positioned { rect.y } else { 0 },
                true,
            ),
        };
        let aux = CreateWindowAux::new()
            .background_pixel(0u32)
            .event_mask(event_mask | EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY);
        // depth 用 COPY_FROM_PARENT（继承），不硬编码 24：
        // ARGB 宿主容器下子窗口会是 32 位，硬编码会让合成结果错位。
        conn.create_window(
            COPY_FROM_PARENT as u8,
            win,
            parent,
            x as i16,
            y as i16,
            rect.w.max(1) as u16,
            rect.h.max(1) as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &aux,
        )
        .map_err(|e| EngineError::X11(format!("create_window: {e}")))?;
        // **身份与位置提示必须在 map 之前写**：WM 是在处理 MapRequest 时读
        // `WM_NORMAL_HINTS` 决定摆哪儿、读 `WM_CLASS`/`_NET_WM_PID` 决定算哪个程序。
        // map 之后再写就晚了——真机 :0（ukwm）实测：只写 WM_NAME 时窗口被 WM 按
        // 自己的规则摆到别处，请求矩形与实际矩形差 **818.35px**（错位判据直接爆表），
        // 而 Xvfb 上没有 WM，错位恒为 0.00px，所以这个缺陷在 CI 里根本照不出来。
        set_identity(&conn, win)?;
        // 附着模式：坐标是宿主容器本地 (0,0)，位置由宿主布局决定，别再向 WM 提要求。
        set_placement_hints(&conn, win, &rect, !attached)?;
        conn.map_window(win)
            .map_err(|e| EngineError::X11(format!("map: {e}")))?;
        // 内嵌子窗口要显式抬到兄弟窗口之上：WebKit 若为视图另建了 GdkWindow，
        // 两者就是同一个父窗口下的兄弟，map 顺序不保证谁在上（实测有的组合里
        // 后建的窗口反而被先建的盖住）。raise 是幂等的，失败也不影响出画。
        if attached {
            let _ =
                conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        }
        conn.flush()
            .map_err(|e| EngineError::X11(format!("flush: {e}")))?;

        let mut this = Self {
            conn,
            root,
            parent,
            win,
            attached,
            positioned,
            rect,
            depth: 24,
            root_visual,
            destroyed: false,
        };
        this.wait_viewable(500)?;
        // depth 取服务器真实值：depth 24/32 决定 alpha 与像素步长，不能猜。
        this.depth = this.query_depth()?;
        this.set_title(title)?;
        Ok(this)
    }

    /// 写 WM_NAME / _NET_WM_NAME（任务栏与窗口列表要看得见名字）。
    pub fn set_title(&self, title: &str) -> Result<(), EngineError> {
        let wm_name = self
            .conn
            .intern_atom(false, b"WM_NAME")
            .map_err(|e| EngineError::X11(format!("intern WM_NAME: {e}")))?
            .reply()
            .map_err(|e| EngineError::X11(format!("intern WM_NAME reply: {e}")))?
            .atom;
        let net_name = self
            .conn
            .intern_atom(false, b"_NET_WM_NAME")
            .map_err(|e| EngineError::X11(format!("intern _NET_WM_NAME: {e}")))?
            .reply()
            .map_err(|e| EngineError::X11(format!("intern _NET_WM_NAME reply: {e}")))?
            .atom;
        let utf8 = self
            .conn
            .intern_atom(false, b"UTF8_STRING")
            .map_err(|e| EngineError::X11(format!("intern UTF8_STRING: {e}")))?
            .reply()
            .map_err(|e| EngineError::X11(format!("intern UTF8_STRING reply: {e}")))?
            .atom;
        self.conn
            .change_property8(
                x11rb::protocol::xproto::PropMode::REPLACE,
                self.win,
                wm_name,
                x11rb::protocol::xproto::AtomEnum::STRING,
                title.as_bytes(),
            )
            .map_err(|e| EngineError::X11(format!("change WM_NAME: {e}")))?;
        self.conn
            .change_property8(
                x11rb::protocol::xproto::PropMode::REPLACE,
                self.win,
                net_name,
                utf8,
                title.as_bytes(),
            )
            .map_err(|e| EngineError::X11(format!("change _NET_WM_NAME: {e}")))?;
        self.conn
            .flush()
            .map_err(|e| EngineError::X11(format!("flush: {e}")))
    }

    /// 窗口是否还挂在父窗口下（用户关窗 → 宿主进程据此退出）。
    ///
    /// 用 `self.parent` 而不是 `root`：附着模式下窗口是宿主容器的子窗口，
    /// 在 root 的直接子窗口里本来就找不到它。
    pub fn alive(&self) -> bool {
        // **不能只看「还在 parent 的直接子窗口里」**：有 WM 的桌面上窗口会被
        // reparent 进 frame，那一刻它就不再是 root 的直接子窗口，但窗口活得好好的。
        // 真机 :0（ukwm）实测：按直接子窗口判，窗口一被收进 frame 就判成「已关闭」，
        // 播放器随即自行退出（mpv 0.3s 就被拆掉）。正确判据是窗口自己的 map 状态。
        match self.conn.get_window_attributes(self.win).map(|c| c.reply()) {
            Ok(Ok(attrs)) => attrs.map_state != MapState::UNMAPPED,
            _ => Self::still_mapped(&self.conn, self.parent, self.win),
        }
    }

    /// 窗口在屏幕上的绝对矩形（含 WM 装饰后的位置）。
    ///
    /// 验收要的是「屏幕上到底在哪」：`geometry()` 的 x/y 在 reparent 后是相对 frame 的，
    /// 读出来是 (0,0)，会被误当成「窗口跑到了左上角」。
    pub fn absolute_rect(&self) -> Result<PhysicalRect, EngineError> {
        self.screen_geometry()
    }

    /// 自建窗口的 XID。验收/排障必须能把它打出来：`xwininfo`/`xprop` 要按 id 查，
    /// 而窗口一旦被 WM 收进 frame，按名字/pid 都未必搜得到（真机实测）。
    pub fn id(&self) -> Window {
        self.win
    }

    fn query_depth(&self) -> Result<u8, EngineError> {
        let g = self
            .conn
            .get_geometry(self.win)
            .map_err(|e| EngineError::X11(format!("get_geometry: {e}")))?
            .reply()
            .map_err(|e| EngineError::X11(format!("get_geometry reply: {e}")))?;
        Ok(g.depth)
    }

    /// 窗口 id（喂给 mpv 的 `wid`）。
    pub fn wid(&self) -> u64 {
        self.win as u64
    }

    /// EGL window surface 选 config 时必须匹配的 X11 visual id。
    pub fn visual_id(&self) -> u32 {
        self.root_visual
    }

    pub fn root_window(&self) -> Window {
        self.root
    }

    /// 实际父窗口（旧模式是 root，附着模式是宿主容器）。
    pub fn parent_window(&self) -> Window {
        self.parent
    }

    /// 是否处在附着模式。
    pub fn is_attached(&self) -> bool {
        self.attached
    }

    /// 请求的物理矩形（布局给出的目标）。
    pub fn requested_rect(&self) -> PhysicalRect {
        self.rect
    }

    /// X 服务器上的真实几何（验证「洞对齐」不能只看自己记的值）。
    pub fn geometry(&self) -> Result<PhysicalRect, EngineError> {
        let g = self
            .conn
            .get_geometry(self.win)
            .map_err(|e| EngineError::X11(format!("get_geometry: {e}")))?
            .reply()
            .map_err(|e| EngineError::X11(format!("get_geometry reply: {e}")))?;
        Ok(PhysicalRect {
            x: g.x as i32,
            y: g.y as i32,
            w: g.width as i32,
            h: g.height as i32,
        })
    }

    pub fn depth(&self) -> u8 {
        self.depth
    }

    /// 改窗口几何（拖拽 / resize 的入口）。
    ///
    /// 语义是**请求 + 回读**，不是「设了就一定生效」：`configure_window` 只是请求，
    /// 有 WM 的桌面上 WM 可以拒绝或修正（最大/最小尺寸、平铺、最大化）。
    /// 所以返回服务器上的真实几何，调用方按返回值判断，不假定请求即生效——
    /// 否则 #25 表 9「拖拽 30 次无错位」会变成一句没有观测依据的口号。
    ///
    /// 附着模式下坐标系是容器本地，x/y 恒为 (0,0)：位置归宿主布局管，
    /// 只有尺寸（w/h）是本模块的事。
    pub fn resize(&mut self, rect: PhysicalRect) -> Result<PhysicalRect, EngineError> {
        if self.destroyed {
            return Err(EngineError::X11("resize 已销毁的窗口".into()));
        }
        let want = PhysicalRect {
            // 宿主定位（GtkSocket/Qt 整块容器）时位置不归我们管；root 子窗口与
            // 内嵌子窗口都要按调用方给的偏移摆。
            x: if self.attached && !self.positioned {
                0
            } else {
                rect.x
            },
            y: if self.attached && !self.positioned {
                0
            } else {
                rect.y
            },
            w: rect.w.max(1),
            h: rect.h.max(1),
        };
        self.conn
            .configure_window(
                self.win,
                &ConfigureWindowAux::new()
                    .x(want.x)
                    .y(want.y)
                    .width(want.w as u32)
                    .height(want.h as u32),
            )
            .map_err(|e| EngineError::X11(format!("configure_window: {e}")))?;
        self.conn
            .flush()
            .map_err(|e| EngineError::X11(format!("flush: {e}")))?;
        self.rect = want;

        // 回读：Xvfb 没有 WM，一两次就同步；有 WM 时给到 200ms。
        // 超时也返回真实值（不把请求值当结果）。
        let mut geo = self.geometry()?;
        for _ in 0..20 {
            if geo.w == want.w && geo.h == want.h {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            geo = self.geometry()?;
        }
        Ok(geo)
    }

    /// 屏幕绝对几何（**客户区**，不含 WM 装饰）。
    ///
    /// `get_geometry` 返回的是**相对父窗口**的坐标：Xvfb 上没有 WM 时 parent 就是 root，
    /// 恰好等于绝对坐标；一旦有 WM 把窗口 reparent 进 frame，同样的调用会返回 (0,0)
    /// ——真机 :0 实测就被读成「窗口跑到左上角」。所以**一律**用
    /// `translate_coordinates` 换算，不再按 attached 分支走捷径。
    pub fn screen_geometry(&self) -> Result<PhysicalRect, EngineError> {
        let g = self.geometry()?;
        let r = self
            .conn
            .translate_coordinates(self.win, self.root, 0, 0)
            .map_err(|e| EngineError::X11(format!("translate_coordinates: {e}")))?
            .reply()
            .map_err(|e| EngineError::X11(format!("translate_coordinates reply: {e}")))?;
        Ok(PhysicalRect {
            x: r.dst_x as i32,
            y: r.dst_y as i32,
            w: g.w,
            h: g.h,
        })
    }

    /// 读 `_NET_FRAME_EXTENTS`（**顺序是 left, right, top, bottom**）。
    ///
    /// 有 WM 时客户区会被推到装饰下面（真机 :0 实测 `0, 0, 76, 0`：标题栏 76px 在 top），
    /// 不把这段偏移算进来，「请求矩形 vs 实际矩形」会永远差一个标题栏高度，错位判据
    /// 变成噪声。属性不存在（Xvfb / 无 WM / 附着模式）时返回全 0。
    pub fn frame_extents(&self) -> (i32, i32, i32, i32) {
        let Ok(atom) = self
            .conn
            .intern_atom(false, b"_NET_FRAME_EXTENTS")
            .map(|c| c.reply().map(|r| r.atom).unwrap_or(0))
        else {
            return (0, 0, 0, 0);
        };
        if atom == 0 {
            return (0, 0, 0, 0);
        }
        let Ok(cookie) = self.conn.get_property(
            false,
            self.win,
            atom,
            x11rb::protocol::xproto::AtomEnum::CARDINAL,
            0,
            4,
        ) else {
            return (0, 0, 0, 0);
        };
        let Ok(reply) = cookie.reply() else {
            return (0, 0, 0, 0);
        };
        let v: Vec<u32> = reply.value32().map(|it| it.collect()).unwrap_or_default();
        if v.len() < 4 {
            return (0, 0, 0, 0);
        }
        (v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32)
    }

    /// 真实错位（px）：请求矩形 vs 窗口在屏幕上的实际客户区；>4px 即不满足 S2-B 门禁。
    ///
    /// 期望值 = 请求位置 + `_NET_FRAME_EXTENTS` 的左/上偏移（WM 允许加装饰，但偏移必须
    /// 与它自己声明的 extents 一致），尺寸必须等于请求尺寸。这样「WM 摆对了」是 0px，
    /// 「WM 把我们挪到别处 / 改了大小」才计错位，不会被标题栏高度污染。
    pub fn misalignment(&self) -> Result<f64, EngineError> {
        let (left, _, top, _) = self.frame_extents();
        let expected = PhysicalRect {
            x: self.rect.x + left,
            y: self.rect.y + top,
            w: self.rect.w,
            h: self.rect.h,
        };
        Ok(misalignment_px(&expected, &self.screen_geometry()?))
    }

    /// 等窗口在屏幕上「落定」：WM 的 reparent + 装饰是几步异步请求，真机实测
    /// 首帧瞬间可能读到一个中间位置（frame 还在 (0,0)）。这里按错位轮询到稳定，
    /// 最多 `patience_ms`；超时不算失败——返回最后一次错位，调用方如实报。
    pub fn wait_settled(&self, patience_ms: u64) -> f64 {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(patience_ms);
        let mut last = f64::MAX;
        loop {
            if let Ok(m) = self.misalignment() {
                last = m;
                if m <= SETTLE_TOLERANCE_PX {
                    return m;
                }
            }
            if std::time::Instant::now() >= deadline {
                return last;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// 读整窗 RGB 像素（BGRX 原始字节、宽、高、depth）。用于统计与导出实拍图。
    ///
    /// **`BadMatch` 要重试，不能当失败**：`GetImage` 要求窗口此刻处于 VIEWABLE，
    /// 而有 WM 的桌面上「我们 map → WM 收到 MapRequest 再 reparent」之间有一个
    /// 「已 map 过、又被 reparent 短暂 unmapped」的窗口期，正好落在第一次回读上。
    /// 真机 :0 实测（ukwm，release，1080p H.264）：连跑 3 次里 1 次栽在
    /// `loadfile` 之前的 pre-frame 快照，`error_kind: Match`，而同一份二进制
    /// 单独跑 3 次全过——这是竞态，不是窗口有问题。
    /// 所以这里按「等回 VIEWABLE 再读」重试，只有一直读不回来才如实报错。
    pub fn capture(&self) -> Result<(u16, u16, u8, Vec<u8>), EngineError> {
        let g = self.geometry()?;
        let (w, h) = (g.w.max(0) as u16, g.h.max(0) as u16);
        if w == 0 || h == 0 {
            return Ok((0, 0, self.depth, Vec::new()));
        }
        let mut last = String::new();
        for attempt in 0..CAPTURE_RETRIES {
            let reply = self
                .conn
                .get_image(ImageFormat::Z_PIXMAP, self.win, 0, 0, w, h, !0)
                .map_err(|e| EngineError::X11(format!("get_image: {e}")))?
                .reply();
            match reply {
                Ok(img) => return Ok((w, h, img.depth, img.data)),
                Err(e) if is_bad_match(&e) => {
                    last = format!("get_image reply: {e}");
                    // 先把「等可视图」走完，再补一点间隔：WM 的 reparent 是两次请求，
                    // 只等一次 attrs 可能正好卡在中间。
                    let _ = self.wait_viewable(CAPTURE_WAIT_VIEWABLE_MS);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    crate::elog!(
                        "[x11] 窗口瞬时不可视图，重试回读 {}/{CAPTURE_RETRIES}",
                        attempt + 1
                    );
                }
                Err(e) => return Err(EngineError::X11(format!("get_image reply: {e}"))),
            }
        }
        Err(EngineError::X11(format!(
            "{last}（重试 {CAPTURE_RETRIES} 次仍不可读）"
        )))
    }

    /// 把窗内清成黑底。切台前必须先清，否则「非黑 = 首帧」会读到上一帧的像素。
    pub fn clear_black(&self) -> Result<(), EngineError> {
        self.conn
            .clear_area(
                false,
                self.win,
                0,
                0,
                self.rect.w.max(1) as u16,
                self.rect.h.max(1) as u16,
            )
            .map_err(|e| EngineError::X11(format!("clear_area: {e}")))?;
        self.conn
            .flush()
            .map_err(|e| EngineError::X11(format!("flush: {e}")))?;
        Ok(())
    }

    /// 读整窗像素并统计（首帧非黑 / 白闪判定）。
    pub fn snapshot(&self) -> Result<FrameStats, EngineError> {
        let (w, h, _, data) = self.capture()?;
        Ok(stats_from_bgrx(&data, w as usize, h as usize))
    }

    /// 等窗口进入 VIEWABLE（get_image 要求可视图状态）。
    pub fn wait_viewable(&self, timeout_ms: u64) -> Result<(), EngineError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        loop {
            let attrs = self
                .conn
                .get_window_attributes(self.win)
                .map_err(|e| EngineError::X11(format!("get_window_attributes: {e}")))?
                .reply()
                .map_err(|e| EngineError::X11(format!("attrs reply: {e}")))?;
            if attrs.map_state == MapState::VIEWABLE {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err(EngineError::X11("window not viewable in time".into()));
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// 窗口是否还在 root 的子窗口树里（卸载/关闭零残留的客观检查）。
    pub fn still_mapped(root: &RustConnection, root_win: Window, win: Window) -> bool {
        match root.query_tree(root_win).ok().and_then(|c| c.reply().ok()) {
            Some(t) => t.children.contains(&win),
            None => false,
        }
    }
}

impl Drop for X11Window {
    fn drop(&mut self) {
        if !self.destroyed {
            let _ = self.conn.destroy_window(self.win);
            let _ = self.conn.flush();
            self.destroyed = true;
        }
    }
}

/// 32bpp BGRX（LSBFirst）像素统计。
///
/// 步长按 `data.len() / h` 推导，兼容服务端行填充（不硬编码 4*w）。
pub fn stats_from_bgrx(data: &[u8], w: usize, h: usize) -> FrameStats {
    if w == 0 || h == 0 || data.is_empty() {
        return FrameStats::default();
    }
    let stride = data.len() / h;
    if stride < 3 {
        return FrameStats::default();
    }
    let bpp = (stride / w).max(1);
    let mut non_black = 0u64;
    let mut white = 0u64;
    let mut luma_sum = 0f64;
    let mut n = 0u64;
    for y in 0..h {
        let row = &data[y * stride..(y + 1) * stride];
        for x in 0..w {
            let i = x * bpp;
            if i + 2 >= row.len() {
                break;
            }
            let (b, g, r) = (row[i] as f64, row[i + 1] as f64, row[i + 2] as f64);
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            if mx > 16.0 {
                non_black += 1;
            }
            if mn > 240.0 {
                white += 1;
            }
            luma_sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
            n += 1;
        }
    }
    if n == 0 {
        return FrameStats::default();
    }
    FrameStats {
        pixels: n,
        non_black_ratio: non_black as f64 / n as f64,
        white_ratio: white as f64 / n as f64,
        mean_luma: luma_sum / n as f64 / 255.0,
    }
}
