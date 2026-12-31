//! Windows 内置播放面：Win32 子窗口 + mpv `--wid` 嵌入 + JSON IPC。
//!
//! 方案与 Linux 壳一致（`src-tauri/src/shell/player_window.rs`）：**不是**给主窗口
//! 挖透明洞再让页面盖上去，而是在主窗口客户区的「视频区」矩形上创建一个 Win32
//! 子窗口，让 mpv 通过 `--wid=<hwnd>` 直接画进去。子窗口天然叠在 WebView2 内容之上，
//! 不需要 WebView 透明合成，也不会有透明区的黑块/闪烁问题。
//!
//! 分工：
//! - 本模块：起 mpv 子进程、创建/移动子窗口、JSON IPC（命名管道）、10Hz 快照泵、
//!   把 `player:*` 事件推给页面；
//! - 页面（`PlayerView.svelte`）：画控制条、上报 `player_area`、发 `player_cmd`。
//!
//! 契约与 Linux 壳逐字段对齐：
//! - 命令：`play_open` / `player_cmd` / `player_area` / `player_state`
//! - 事件：`player:opened` / `player:state` / `player:first_frame` / `player:loaded` /
//!   `player:eof` / `player:error` / `player:video` / `player:closed`
//!
//! 边界（不伪造）：
//! - 找不到 mpv 或源不可播 → 明确报错，不假装开始播放；
//! - 首帧判定用 mpv 的 `playback-restart` 事件，**不做像素回读**，所以
//!   `non_black_ratio` / `misalignment_px` 如实回 `null`（Linux 壳才有像素探针）。

use crate::engine::{
    emit, find_mpv, parse_engine_request, spawn_snapshot_pump, EngineBackend, EngineCommand,
    Snapshot, TrackInfo, TrackKind, ENGINE_ID, MISSING_MPV,
};
use fluxhub::plugins::core_mpv::PlayCmd;
use fluxhub::plugins::player::PlayerSession;
use fluxhub::seam::play::TrackView;
use fluxhub::seam::{
    EngineCmd, EngineEvent, EngineSnapshot, FrameView, PlayEngine, PlayEngineHandle, PlayError,
    SourceItem, SourceKind, Viewport,
};
use fluxhub::shell::passthrough::{WheelMerger, CLICK_SLOP_PX, DOUBLE_CLICK_WINDOW_MS};
use serde_json::{json, Value};
use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

/* ---------------- 视频区指针输入 ---------------- */

/// 从视频子窗口泵里捞出来的原始鼠标事件（坐标是子窗口客户区物理像素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RawPointer {
    /// 左键抬起（单击/双击的判定材料）。
    Click { x: i32, y: i32 },
    /// 滚轮一格 = ±120（高精度滚轮可能更小）。
    Wheel { delta: i32 },
    /// 右键抬起：打开播放器原生菜单（播放/暂停、全屏、音轨、字幕）。
    Menu,
    /// R60：鼠标在视频区移动（每轮泵合并成一条；只用来唤醒沉浸控制条，不参与点击判定）。
    Move,
}

/// 判定后的指针动作。语义与 Linux 壳 `shell::passthrough` 同源：
/// 单击 = 播放/暂停，双击 = 全屏切换，滚轮 = 音量 ±5%/格，右键 = 原生菜单。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PointerAction {
    Toggle,
    Fullscreen,
    VolumeBy(i32),
    OpenMenu,
}

/// 视频区指针判定（纯逻辑，时间由调用方注入毫秒，方便单测）。
///
/// 为什么要延迟 300ms 才兑现单击：视频子窗口是 `STATIC`，没有 `CS_DBLCLKS`，
/// 双击会变成两次 `WM_LBUTTONUP`。若第一次抬起就立刻切暂停，双击就会先暂停、
/// 再暂停、再全屏（净效果是没暂停）。所以第一次单击先挂起，双击窗内来了第二击
/// 且位置差 ≤12px → 判双击（丢弃挂起的单击）；窗口到期没来 → 兑现为单击。
#[derive(Default)]
pub(crate) struct PointerGate {
    /// 挂起的单击：(发生时刻 ms, x, y)
    pending: Option<(u64, i32, i32)>,
    wheel: WheelMerger,
}

impl PointerGate {
    /// 左键抬起。返回此刻就能确定的动作（双击，或上一击超时后兑现的单击）。
    pub(crate) fn click(&mut self, t_ms: u64, x: i32, y: i32) -> Vec<PointerAction> {
        let mut out = Vec::new();
        if let Some((t0, x0, y0)) = self.pending.take() {
            let within = t_ms.saturating_sub(t0) <= DOUBLE_CLICK_WINDOW_MS;
            let dx = (x - x0) as f64;
            let dy = (y - y0) as f64;
            if within && (dx * dx + dy * dy).sqrt() <= CLICK_SLOP_PX {
                out.push(PointerAction::Fullscreen);
                return out;
            }
            // 上一击已经超窗或按在了别处：先兑现它，再把这一击挂起。
            out.push(PointerAction::Toggle);
        }
        self.pending = Some((t_ms, x, y));
        out
    }

    /// 下一次需要检查超时的时刻（挂起的单击 + 双击窗）。
    pub(crate) fn deadline_ms(&self) -> Option<u64> {
        self.pending.map(|(t0, _, _)| t0 + DOUBLE_CLICK_WINDOW_MS)
    }

    /// 双击窗到期：挂起的单击兑现为播放/暂停。
    pub(crate) fn take_expired(&mut self, t_ms: u64) -> Option<PointerAction> {
        match self.pending {
            Some((t0, _, _)) if t_ms.saturating_sub(t0) >= DOUBLE_CLICK_WINDOW_MS => {
                self.pending = None;
                Some(PointerAction::Toggle)
            }
            _ => None,
        }
    }

    /// 滚轮：20ms 窗口合并，跨过 ±120 输出一步音量（±5%）。
    pub(crate) fn wheel(&mut self, delta: i32, t_ms: u64) -> Option<PointerAction> {
        self.wheel
            .feed(delta, t_ms)
            .map(|step| PointerAction::VolumeBy(step.delta_pct.round() as i32))
    }

    /// 右键菜单会遮住视频区：先撤销挂起的左键单击，避免菜单刚弹出/关闭时又补一次暂停。
    pub(crate) fn cancel_pending(&mut self) {
        self.pending = None;
    }
}

/* ---------------- Win32 绑定（只在本模块用到的几条） ---------------- */

#[cfg(windows)]
mod win {
    use super::RawPointer;
    use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, SetWindowPos, ShowWindow,
        MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
        SW_SHOWNA, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
        WM_RBUTTONDOWN, WM_RBUTTONUP, WS_CHILD, WS_CLIPSIBLINGS, WS_VISIBLE,
    };

    /// 在 `parent` 的客户区坐标 `(x, y, w, h)`（物理像素）建一个子窗口。
    /// 返回子窗口 HWND（0 / null 表示失败）。
    pub fn create_child(parent: isize, x: i32, y: i32, w: i32, h: i32) -> isize {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null()) as HINSTANCE;
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                x,
                y,
                w.max(1),
                h.max(1),
                parent as HWND,
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            hwnd as isize
        }
    }

    /// 把视频子窗口提到兄弟窗口之顶。
    ///
    /// WebView2 的渲染窗口（`WRY_WEBVIEW` / `Chrome_WidgetWin_*`）和我们同为
    /// 主窗口的子窗口，它在页面重绘/聚焦时会把自家人重新抬到 z-order 顶部，
    /// 把视频子窗口盖住（表现就是「出画了但一片黑」）。所以创建后、每次移动后
    /// 以及泵循环里低频再抬一次。
    pub fn raise_child(hwnd: isize) {
        unsafe {
            SetWindowPos(
                hwnd as HWND,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn move_child(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
        unsafe {
            SetWindowPos(
                hwnd as HWND,
                std::ptr::null_mut(),
                x,
                y,
                w.max(1),
                h.max(1),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// 显示 / 隐藏视频子窗口（模态抽屉打开时让出画面，见 `set_video_hidden`）。
    /// `SW_SHOWNA`：显示但不抢激活；子窗口本来就随父窗口激活，不会影响焦点。
    pub fn show_child(hwnd: isize, show: bool) {
        unsafe {
            ShowWindow(hwnd as HWND, if show { SW_SHOWNA } else { SW_HIDE });
        }
    }

    /// 抽干当前线程的消息队列。子窗口消息必须由**创建它的线程**处理，
    /// 否则跨线程 `SetWindowPos` 会卡住、窗口也不响应系统消息。
    ///
    /// 视频子窗口的鼠标消息在这里截走（不派发给 STATIC / mpv）：左键抬起变成
    /// `RawPointer::Click`，滚轮变成 `RawPointer::Wheel`，右键抬起变成
    /// `RawPointer::Menu`，其余鼠标消息直接吞掉（mpv 已关掉默认键鼠绑定，
    /// 不需要它们）。这样视频区上的单击/双击/滚轮/右键就能进入播放器语义，
    /// 和 Linux 壳 `passthrough` 的指针语义对齐。
    pub fn pump_once(hwnd: isize, out: &mut Vec<RawPointer>) {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // R60：一次泵消息里可能积压好几条 WM_MOUSEMOVE（真实鼠标 125–1000Hz，泵 15ms 一轮），
            // 只捞一条 Move，避免指针判定 worker 的通道被移动消息淹没。
            let mut moved = false;
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.hwnd as isize == hwnd {
                    match msg.message {
                        WM_LBUTTONUP => {
                            let x = (msg.lParam & 0xffff) as u16 as i16 as i32;
                            let y = ((msg.lParam >> 16) & 0xffff) as u16 as i16 as i32;
                            out.push(RawPointer::Click { x, y });
                            continue;
                        }
                        WM_MOUSEWHEEL => {
                            // GET_WHEEL_DELTA_WPARAM：wParam 高 16 位，有符号
                            let delta = ((msg.wParam >> 16) & 0xffff) as u16 as i16 as i32;
                            out.push(RawPointer::Wheel { delta });
                            continue;
                        }
                        WM_RBUTTONUP => {
                            out.push(RawPointer::Menu);
                            continue;
                        }
                        WM_MOUSEMOVE => {
                            if !moved {
                                out.push(RawPointer::Move);
                                moved = true;
                            }
                            continue;
                        }
                        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN => {
                            continue;
                        }
                        _ => {}
                    }
                }
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn destroy_child(hwnd: isize) {
        if hwnd != 0 {
            unsafe {
                DestroyWindow(hwnd as HWND);
            }
        }
    }
}

/* ---------------- 状态 ---------------- */

/// 视频区矩形：**父窗口客户区物理像素**（与 `player_window.rs::PhysicalRect` 同义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

fn rect_json(r: PhysicalRect) -> Value {
    json!({ "x": r.x, "y": r.y, "w": r.w, "h": r.h })
}

/// 视频子窗口的宿主线程：窗口由该线程创建，也由该线程销毁与抽消息。
///
/// 为什么不让 `play_open` 所在的命令线程建窗口：Tauri 的命令可能跑在临时工作
/// 线程上，线程一退窗口就被系统销毁（mpv 随后 `--wid` 创建子窗口会失败）。
/// 独立线程 + 自己的消息泵，窗口生命周期只由播放器决定。
struct VideoHost {
    hwnd: isize,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    /// 泵线程捞出的指针事件（由 `take_pointer` 交给判定 worker）。
    pointer: Option<Receiver<RawPointer>>,
    /// 模态抽屉（说明 / 语音指令 / 音频转译）打开期间置真：泵线程据此隐藏视频子窗口。
    ///
    /// 为什么只能由泵线程自己 `ShowWindow`：视频子窗口属于该线程，跨线程改窗口状态
    /// 会和它的消息泵互等（同 `raise_child` 的注释）。所以这里只放一个原子开关。
    hidden: Arc<AtomicBool>,
}

impl VideoHost {
    fn spawn(parent: isize, area: PhysicalRect) -> Result<Self, String> {
        let (tx, rx) = std::sync::mpsc::channel::<Result<isize, String>>();
        let (ptx, prx) = std::sync::mpsc::channel::<RawPointer>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let hidden = Arc::new(AtomicBool::new(false));
        let hidden_thread = Arc::clone(&hidden);
        let join = std::thread::spawn(move || {
            #[cfg(windows)]
            let hwnd = win::create_child(parent, area.x, area.y, area.w, area.h);
            #[cfg(not(windows))]
            let hwnd: isize = 0;
            if hwnd == 0 {
                let _ = tx.send(Err("创建视频子窗口失败（CreateWindowExW 返回空）".into()));
                return;
            }
            let _ = tx.send(Ok(hwnd));
            #[cfg(windows)]
            win::raise_child(hwnd);
            let mut tick: u32 = 0;
            let mut shown = true;
            #[cfg(not(windows))]
            let _ = (&hidden_thread, shown);
            let mut pointers: Vec<RawPointer> = Vec::new();
            while !stop_thread.load(Ordering::SeqCst) {
                #[cfg(windows)]
                {
                    // 只在开关翻转的那一帧调 ShowWindow：常驻调用会反复触发重绘/闪烁。
                    let want_shown = !hidden_thread.load(Ordering::SeqCst);
                    if want_shown != shown {
                        win::show_child(hwnd, want_shown);
                        shown = want_shown;
                        // 隐藏/恢复都会动 z-order：重新抬一次，避免恢复后压在 WebView2 下面。
                        if want_shown {
                            win::raise_child(hwnd);
                        }
                    }
                    win::pump_once(hwnd, &mut pointers);
                    if shown {
                        for ev in pointers.drain(..) {
                            // 判定 worker 已退出（播放器关了）时忽略，泵继续把窗口维护到销毁。
                            let _ = ptx.send(ev);
                        }
                    } else {
                        // 隐藏期间视频区被模态遮罩盖住：残留的点击/滚轮不进入播放器语义。
                        pointers.clear();
                    }
                    // 约每 200ms 重新抬一次，抵抗 WebView2 重绘时把自己抬回顶部；隐藏期间不必抬。
                    if shown && tick.is_multiple_of(13) {
                        win::raise_child(hwnd);
                    }
                }
                tick = tick.wrapping_add(1);
                std::thread::sleep(Duration::from_millis(15));
            }
            // 应用退出路径（RunEvent::Exit）主线程不再泵消息：从泵线程 DestroyWindow 属于主线程的
            // 子窗会同步等父线程应答 → join 死锁（实测卡满看门狗）。退出时交给 OS 随进程回收窗口。
            #[cfg(windows)]
            if !EXITING.load(Ordering::SeqCst) {
                win::destroy_child(hwnd);
            }
        });
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(hwnd)) => Ok(Self {
                hwnd,
                stop,
                join: Some(join),
                pointer: Some(prx),
                hidden,
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                stop.store(true, Ordering::SeqCst);
                Err("创建视频子窗口超时".into())
            }
        }
    }

    /// 取走指针事件接收端（只能取一次；worker 退出后泵线程的 send 失败被忽略）。
    fn take_pointer(&mut self) -> Option<Receiver<RawPointer>> {
        self.pointer.take()
    }

    fn move_to(&self, r: PhysicalRect) {
        #[cfg(windows)]
        win::move_child(self.hwnd, r.x, r.y, r.w, r.h);
    }

    /// 置位/复位「隐藏视频子窗」开关；真正的 `ShowWindow` 由泵线程在下一拍执行。
    fn set_hidden(&self, hidden: bool) {
        self.hidden.store(hidden, Ordering::SeqCst);
    }

    fn close(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

struct Player {
    /// 本次内嵌会话的唯一标识（`play_open` 占位令牌）：切集解析在锁外完成后凭它确认
    /// 「还是同一个会话」再下发 `load`，不会把上一集的结果套到新会话上。
    id: u64,
    /// 播放组合根：壳只经 `PlayerSession` → `core.mpv` 插件 → play_engine 缝下发命令，
    /// 不再直接操作 mpv 后端。会话持有引擎句柄，Drop 时关闭引擎线程并回收 mpv 子进程。
    session: PlayerSession,
    /// mpv 子进程 pid：读线程异常退出时凭它确认槽位仍是自己那次会话，避免误清后来者。
    pid: u32,
    /// 本次播放会话是否启用 FFmpeg 本地中继。切集/恢复切备用时沿用同一开关，
    /// 避免前端每次 load 都要重传；停止播放时随会话一起清掉。
    relay_enabled: bool,
    /// R3：本会话 `play_open` 校验后的请求头。`player_cmd load`（切集/恢复切备用）沿用同一份，
    /// 不要求前端每次 load 重传（与 `relay_enabled` 同款会话级语义）。
    headers: Vec<(String, String)>,
    /// 视频子窗口宿主（线程 + 窗口句柄）。
    host: VideoHost,
    title: String,
    url: String,
    /// 当前会话原始源地址（`load` 切集同步更新）：读线程据此把播放失败归到 playback / live。
    source_url: Arc<Mutex<String>>,
    area: PhysicalRect,
    scale: f64,
    fullscreen: bool,
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Arc<AtomicBool>,
    /// mpv JSON IPC 的写端克隆：实时双语字幕 worker 直接凭它发 `sub-add` / `sub-reload`，
    /// 不取 PLAYER 锁（否则停播/换轨与 worker 互等会死锁）。
    ipc: Arc<Mutex<File>>,
    /// P3b R2 / D8：本次播放会话的落盘 id（读线程/停止边沿只结束自己这条，代际对齐）。
    audio_sid: Arc<Mutex<Option<String>>>,
}

/// PLAYER 槽位三态。
///
/// `Starting` 是关键：`play_open` 先把槽位占成「起播中」就放锁，随后在锁外做
/// 中继/预解析（最长十几秒）、建视频子窗口、启 mpv；`stop` 不再需要等这把锁，
/// 直接取消在途起播。并发 `play_open` 见非 `Idle` 一律拒绝（不顶掉在播线路的中继）。
enum Slot {
    Idle,
    Starting(u64),
    Active(Player),
}

static PLAYER: Mutex<Slot> = Mutex::new(Slot::Idle);
static START_TOKEN: AtomicU64 = AtomicU64::new(0);

/// 「起播中」占位凭据：Drop 时若槽位仍是自己的 `Starting` 就释放回 `Idle`；
/// 正式发布成 `Active` 前调用 `disarm()`。任何 `?` 提前返回都会自动释放，不漏槽。
struct StartClaim {
    token: u64,
    armed: bool,
}

impl StartClaim {
    fn claim() -> Result<Self, String> {
        let mut slot = PLAYER.lock().map_err(|_| "player 锁已污染".to_string())?;
        match *slot {
            Slot::Idle => {
                let token = START_TOKEN.fetch_add(1, Ordering::SeqCst) + 1;
                *slot = Slot::Starting(token);
                Ok(StartClaim { token, armed: true })
            }
            _ => Err("player already running".into()),
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StartClaim {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut slot) = PLAYER.lock() {
            if matches!(*slot, Slot::Starting(t) if t == self.token) {
                *slot = Slot::Idle;
            }
        }
    }
}

/// 释放一个还没发布出去的 `Player`（取消/竞争失败时）——顺序与 `stop_locked` 同源：
/// 先停读线程与 mpv，再关视频子窗口，最后收掉本次可能已起的中继。
fn close_player_resources(player: Player) {
    crate::audio_session::end(
        player
            .audio_sid
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .as_deref(),
    );
    player.stop.store(true, Ordering::SeqCst);
    // 先关引擎（会话 Drop → 引擎线程退出 → mpv 子进程回收），再关视频子窗口。
    drop(player.session);
    player.host.close();
    crate::relay::stop();
    if let Ok(mut a) = alive_flag().lock() {
        *a = false;
    }
}

/// 外置播放（`embedded=false`）：独立 mpv 窗口，进程仍由壳托管。
struct External {
    child: Child,
    pid: u32,
    session: Option<String>,
}
static EXTERNAL: Mutex<Option<External>> = Mutex::new(None);

/// 收掉外置播放进程（若有）；返回被收掉的 pid。
fn stop_external() -> Option<u32> {
    let mut ext = EXTERNAL.lock().ok()?.take()?;
    let _ = ext.child.kill();
    let _ = ext.child.wait();
    crate::audio_session::end(ext.session.as_deref());
    fluxhub::elog!("[player] 外置播放已停止 pid={}", ext.pid);
    Some(ext.pid)
}
/// 进程级退出钩子：连 mpv 一起收掉，避免留下一个没有宿主的孤儿进程。
static ALIVE: OnceLock<Mutex<bool>> = OnceLock::new();

fn alive_flag() -> &'static Mutex<bool> {
    ALIVE.get_or_init(|| Mutex::new(false))
}

/// 应用退出路径标记：只在 `shutdown_from_app`（`RunEvent::Exit`）置位。
///
/// `RunEvent::Exit` 回调里主线程不再泵消息；此时泵线程跨线程 `DestroyWindow` 属于主线程的
/// 子窗会同步等父线程应答 → `host.close()` 的 `join()` 死锁（实测卡满 2s 看门狗强杀）。
/// 置位后泵线程跳过销毁，退出时窗口交给 OS 随进程回收。
/// `player_cmd stop` / 切台 / `disable` 等正常停播不置位，照旧销毁子窗口。
static EXITING: AtomicBool = AtomicBool::new(false);

/* ---------------- 起播取消令牌 ---------------- */

/// 起播取消提示文案（`play_cancel` 生效后 `play_open` 返回同一句，前端凭请求序号静默）。
const PLAY_CANCEL_MSG: &str = "起播已取消";

/// 进程级起播代次：每次 `play_open` 与 `play_cancel` 都递增。`PlayWatch` 记下自己那一代，
/// 代次不再相等就说明被取消、或被另一次更新的起播顶替。
static PLAY_GEN: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// 本线程正在执行的起播代次（None = 不在起播流程里，例如队列切集 `load` 走解析时）。
    static PLAY_GEN_CTX: Cell<Option<u64>> = const { Cell::new(None) };
}

/// 一次 `play_open` 的取消令牌：创建即成为当前有效代次，Drop 时清掉本线程上下文。
struct PlayWatch(u64);

impl PlayWatch {
    fn begin() -> Self {
        let gen = PLAY_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        PLAY_GEN_CTX.with(|c| c.set(Some(gen)));
        PlayWatch(gen)
    }

    fn cancelled(&self) -> bool {
        PLAY_GEN.load(Ordering::SeqCst) != self.0
    }
}

impl Drop for PlayWatch {
    fn drop(&mut self) {
        PLAY_GEN_CTX.with(|c| c.set(None));
    }
}

/// 当前线程若在带令牌的流程中（`play_open` 起播、`player_cmd load` 切集）：
/// 是否已被 `play_cancel` / `stop` 取消、或被更新的起播顶替。
/// 不在这些流程里（`set_area` / `info` / 普通控制命令）恒为 false，不会误伤在播会话。
pub(crate) fn play_cancelled() -> bool {
    PLAY_GEN_CTX.with(|c| match c.get() {
        Some(gen) => PLAY_GEN.load(Ordering::SeqCst) != gen,
        None => false,
    })
}

/// `play_cancel`：取消在途起播。只递增代次、**不取 PLAYER 锁**——`play_open` 等中继/预解析
/// 时最长持锁二十多秒，取消命令若也排队等锁就失去了意义。在途 `play_open` 在最靠近的
/// 检查点（中继等待循环 / 各层之间）发现被取消，自行杀掉 ffmpeg、关掉视频子窗口后返回。
pub fn cancel_play() -> Value {
    PLAY_GEN.fetch_add(1, Ordering::SeqCst);
    json!({ "cancelled": true })
}

/* ---------------- 视频区指针判定 worker ---------------- */

/// R60：视频区鼠标移动唤醒事件的最小间隔（毫秒）。约 12Hz 足够让人感觉即时跟随，
/// 又不会让高频 `WM_MOUSEMOVE` 把 IPC 刷爆。
const POINTER_WAKE_MIN_MS: u64 = 80;

/// 纯函数：本次移动是否该发唤醒事件（第一次一定发，之后按 [`POINTER_WAKE_MIN_MS`] 节流）。
fn pointer_wake_due(last_ms: Option<u64>, now_ms: u64) -> bool {
    match last_ms {
        None => true,
        Some(prev) => now_ms.saturating_sub(prev) >= POINTER_WAKE_MIN_MS,
    }
}

/// 把泵线程捞到的原始鼠标事件翻成播放器动作。
///
/// 单独一条线程（不占泵线程、也不在泵线程里锁 `PLAYER`）：`recv_timeout` 等双击窗，
/// 到期就把挂起的单击兑现成播放/暂停；通道断开（播放器已关）即退出。
fn spawn_pointer_worker(app: AppHandle, rx: Receiver<RawPointer>) {
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut gate = PointerGate::default();
        let mut last_wake_ms: Option<u64> = None;
        loop {
            let now = started.elapsed().as_millis() as u64;
            let next: Option<RawPointer> = match gate.deadline_ms() {
                Some(deadline) if deadline > now => {
                    match rx.recv_timeout(Duration::from_millis(deadline - now)) {
                        Ok(ev) => Some(ev),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                // 双击窗已到期：不等待，直接落到下面的 take_expired 兑现单击。
                Some(_) => None,
                None => match rx.recv() {
                    Ok(ev) => Some(ev),
                    Err(_) => break,
                },
            };
            let now = started.elapsed().as_millis() as u64;
            let actions: Vec<PointerAction> = match next {
                Some(RawPointer::Click { x, y }) => gate.click(now, x, y),
                Some(RawPointer::Wheel { delta }) => gate.wheel(delta, now).into_iter().collect(),
                Some(RawPointer::Menu) => {
                    gate.cancel_pending();
                    vec![PointerAction::OpenMenu]
                }
                Some(RawPointer::Move) => {
                    // 视频区是原生子窗，鼠标移动到不了 DOM：壳转发一条 `player:pointer`，
                    // 页面收到后唤回沉浸条并重置自动隐藏计时（悬停视频区同样会淡出）。
                    if pointer_wake_due(last_wake_ms, now) {
                        last_wake_ms = Some(now);
                        emit(&app, "player:pointer", json!({}));
                    }
                    Vec::new()
                }
                None => gate.take_expired(now).into_iter().collect(),
            };
            for action in actions {
                run_pointer_action(&app, action);
            }
        }
    });
}

fn run_pointer_action(app: &AppHandle, action: PointerAction) {
    let (label, args) = match action {
        PointerAction::OpenMenu => {
            match crate::native_menu::show_player_menu(app, "player") {
                Ok(v) => fluxhub::elog!("[player] 右键 原生菜单 → {v}"),
                Err(e) => fluxhub::elog!("[player] 右键 原生菜单失败：{e}"),
            }
            return;
        }
        PointerAction::Toggle => ("单击 播放/暂停", json!({ "action": "toggle" })),
        PointerAction::Fullscreen => {
            let on = info()
                .get("fullscreen")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            ("双击 全屏", json!({ "action": "fullscreen", "value": !on }))
        }
        PointerAction::VolumeBy(delta) => {
            let cur = info()["state"]["volume"].as_i64().unwrap_or(100);
            let next = (cur + delta as i64).clamp(0, 130);
            ("滚轮 音量", json!({ "action": "volume", "value": next }))
        }
    };
    match command(app, &args) {
        Ok(v) => fluxhub::elog!("[player] 指针 {label} → {v}"),
        Err(e) => fluxhub::elog!("[player] 指针 {label} 失败：{e}"),
    }
}

/* ---------------- 路径探测 ---------------- */

/// 示例媒体：与 Linux 壳同一份（`build/media/s2e_av.mp4`）。
fn sample_media() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let mut dir = exe.parent()?.to_path_buf();
    for _ in 0..6 {
        for rel in ["build/media/s2e_av.mp4", "media/s2e_av.mp4"] {
            let cand = dir.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
        if !dir.pop() {
            break;
        }
    }
    let build = Path::new(env!("CARGO_MANIFEST_DIR")).join("../build/media/s2e_av.mp4");
    build.is_file().then_some(build)
}

/// 源是否可播：网络协议前缀，或本地存在的文件。空串/找不到一律不可播。
fn is_playable_source(src: &str) -> bool {
    if src.is_empty() {
        return false;
    }
    let lower = src.to_ascii_lowercase();
    for scheme in [
        "http://", "https://", "rtsp://", "rtmp://", "udp://", "rtp://", "file://",
    ] {
        if lower.starts_with(scheme) {
            return true;
        }
    }
    Path::new(src).is_file()
}

/* ---------------- IPC ---------------- */

/// mpv 自己的日志：放在状态目录下，出画失败时能查到 mpv 那侧的原始报错。
fn mpv_log_path() -> PathBuf {
    let dir = fluxhub::shell::crash::state_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir.join("mpv.log")
}

fn ipc_pipe_name() -> String {
    format!(r"\\.\pipe\fluxhub-mpv-{}", std::process::id())
}

fn ipc_connect(pipe: &str) -> Result<File, String> {
    let mut last = String::new();
    for _ in 0..100 {
        match OpenOptions::new().read(true).write(true).open(pipe) {
            Ok(f) => return Ok(f),
            Err(e) => {
                last = e.to_string();
                std::thread::sleep(Duration::from_millis(30));
            }
        }
    }
    Err(format!("连接 mpv IPC 管道失败（{pipe}）：{last}"))
}

fn ipc_send(pipe: &Arc<Mutex<File>>, command: Value) -> Result<(), String> {
    let mut guard = pipe.lock().map_err(|_| "mpv IPC 锁已污染".to_string())?;
    let line = format!("{command}\n");
    guard
        .write_all(line.as_bytes())
        .and_then(|_| guard.flush())
        .map_err(|e| format!("写 mpv IPC 失败：{e}"))
}

/// 管道的「立即可读字节数」：0 表示此刻没有数据（不阻塞），Err 表示管道已断。
#[cfg(windows)]
fn peek_available(f: &File) -> Result<usize, ()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    let mut avail: u32 = 0;
    let ok = unsafe {
        PeekNamedPipe(
            f.as_raw_handle() as _,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut avail,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(())
    } else {
        Ok(avail as usize)
    }
}

/// 非 Windows 壳不走这条路径（Linux 壳用 libmpv 嵌入），这里让读线程保持阻塞读语义。
#[cfg(not(windows))]
fn peek_available(_f: &File) -> Result<usize, ()> {
    Ok(1)
}

/// mpv 的属性观察表：id 与属性的对应关系在两处（注册、解析）共用这一份常量。
const OBSERVED: &[(u64, &str)] = &[
    (1, "time-pos"),
    (2, "duration"),
    (3, "pause"),
    (4, "volume"),
    (5, "mute"),
    (6, "eof-reached"),
    (7, "track-list"),
    (8, "hwdec-current"),
    (9, "video-format"),
    (10, "current-vo"),
    (11, "frame-drop-count"),
    (12, "demuxer-cache-state"),
    (13, "speed"),
    (14, "dwidth"),
    (15, "dheight"),
    (16, "container-fps"),
    (17, "video-codec"),
    (18, "audio-codec"),
    // 音频输出后端：mpv 没拿到可用设备时为 "null"（画面照放、没有声音），
    // 这是「有时没声音」唯一能在界面说清的事实，必须如实上报。
    (19, "ao"),
];

/* ---------------- 引擎后端：mpv ---------------- */

/// mpv 后端：子进程 + `--wid` 嵌入 + JSON IPC。
struct MpvEngine {
    child: Child,
    /// mpv JSON IPC 的写端。
    pipe: Arc<Mutex<File>>,
}

impl EngineBackend for MpvEngine {
    fn command(&self, cmd: &EngineCommand) -> Result<(), String> {
        let command = match cmd {
            EngineCommand::TogglePause => json!(["cycle", "pause"]),
            EngineCommand::Pause(on) => json!(["set_property", "pause", on]),
            EngineCommand::SeekAbs(ms) => json!(["seek", *ms as f64 / 1000.0, "absolute"]),
            // 必须带 `exact`：mpv 0.42 的 `relative`（关键帧相对跳转）在暂停态会报
            // `Seek failed (Operation not permitted)` 并把文件当 EOF 结束掉，实测复现。
            EngineCommand::SeekRel(ms) => json!(["seek", *ms as f64 / 1000.0, "relative+exact"]),
            EngineCommand::Volume(v) => json!(["set_property", "volume", (*v).clamp(0, 130)]),
            EngineCommand::Mute(on) => json!(["set_property", "mute", on]),
            EngineCommand::Track { kind, id } => {
                let prop = match kind {
                    TrackKind::Audio => "aid",
                    TrackKind::Sub => "sid",
                };
                if *id <= 0 {
                    json!(["set_property", prop, "no"])
                } else {
                    json!(["set_property", prop, id])
                }
            }
            EngineCommand::Load { url, start_ms } => {
                if *start_ms > 0 {
                    // 续播起点经 loadfile 的 options 下发（与 `--start=<秒>` 同语义）：
                    // 只作用于本次加载，不会污染后续切集。
                    json!(["loadfile", url, "replace", -1, {
                        "start": format!("{:.3}", *start_ms as f64 / 1000.0)
                    }])
                } else {
                    json!(["loadfile", url, "replace"])
                }
            }
            EngineCommand::Stop => json!(["stop"]),
            EngineCommand::Speed(v) => json!(["set_property", "speed", (*v).clamp(0.25, 4.0)]),
        };
        ipc_send(&self.pipe, json!({ "command": command }))
    }

    fn close(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for MpvEngine {
    /// 兜底：引擎线程提前退出（工厂失败/句柄被丢弃）时也不留孤儿 mpv 进程。
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 播放引擎适配器：把组合根下发的 [`EngineCmd`] 落到壳的 [`EngineBackend`]（mpv IPC），
/// 并把读线程事件/快照回传给 `PlayEngineHandle`（→ `core.mpv` 插件）。
///
/// 引擎实例只活在 `PlayEngineHandle` 的专属线程里；壳不再持有后端句柄直接下命令。
struct ShellPlayEngine {
    backend: Box<dyn EngineBackend>,
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Arc<AtomicBool>,
    events: Arc<Mutex<Vec<EngineEvent>>>,
}

impl ShellPlayEngine {
    fn map_cmd(cmd: &EngineCmd) -> Option<EngineCommand> {
        Some(match cmd {
            EngineCmd::Load { url, start_ms } => EngineCommand::Load {
                url: url.clone(),
                start_ms: *start_ms,
            },
            EngineCmd::Pause(on) => EngineCommand::Pause(*on),
            EngineCmd::TogglePause => EngineCommand::TogglePause,
            EngineCmd::SeekAbs(ms) => EngineCommand::SeekAbs(*ms),
            EngineCmd::SeekRel(ms) => EngineCommand::SeekRel(*ms),
            EngineCmd::Volume(v) => EngineCommand::Volume(*v),
            EngineCmd::Mute(on) => EngineCommand::Mute(*on),
            EngineCmd::Speed(v) => EngineCommand::Speed(*v as f64),
            EngineCmd::SelectTrack { kind, id } => EngineCommand::Track {
                kind: if kind == "audio" {
                    TrackKind::Audio
                } else {
                    TrackKind::Sub
                },
                id: *id,
            },
            EngineCmd::Stop => EngineCommand::Stop,
            // 视频面几何由壳的 Win32 子窗口宿主维护，不经引擎命令。
            EngineCmd::Resize { .. } => return None,
            // Shutdown 由引擎线程在退出循环前处理，这里不落到 mpv。
            EngineCmd::Shutdown => return None,
        })
    }
}

impl PlayEngine for ShellPlayEngine {
    fn apply(&mut self, cmd: &EngineCmd) -> Result<(), PlayError> {
        match Self::map_cmd(cmd) {
            Some(mapped) => self.backend.command(&mapped).map_err(PlayError::Io),
            None => Ok(()),
        }
    }

    fn pump(&mut self, _timeout_secs: f64) -> Vec<EngineEvent> {
        match self.events.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => Vec::new(),
        }
    }

    fn snapshot(&self) -> EngineSnapshot {
        let Ok(s) = self.snapshot.lock() else {
            return EngineSnapshot::default();
        };
        EngineSnapshot {
            position_ms: s.position_ms,
            duration_ms: s.duration_ms,
            paused: s.paused,
            volume: s.volume,
            muted: s.muted,
            speed: s.speed as f32,
            video_format: None,
            hwdec: s.hwdec.clone(),
            vo: s.vo.clone(),
            ao: s.ao.clone(),
            audio_codec: (!s.audio_codec.is_empty()).then(|| s.audio_codec.clone()),
            dropped_frames: s.dropped,
            eof: s.eof,
            tracks: s
                .tracks
                .iter()
                .map(|t| TrackView {
                    kind: t.kind.clone(),
                    id: t.id,
                    lang: t.lang.clone(),
                    title: t.title.clone(),
                    selected: t.selected,
                })
                .collect(),
        }
    }
}

impl Drop for ShellPlayEngine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.backend.close();
    }
}

/// 起播前把源地址变成真正交给 mpv 的地址。中继开启时是三层：
/// 1. 原地址直接起 FFmpeg 本地中继——正常源一步到位，零额外请求；
/// 2. 原地址拉不动（典型：301/302 轮询池入口单次请求落到坏节点）→ 预解析出
///    真实落地地址，再对落地地址起一次中继，画质更好的轮询池线路也能走中继修复；
/// 3. 仍失败 → 把（预解析后或原始的）地址直接交给 mpv，与未开中继时行为一致。
/// 中继未开启时只做入口预解析。只对 http(s) 生效；任何失败都回退原 URL，
/// 不破坏本来就正常的源。身份（activeUrl / 队列下标 / 事件里的 url）仍用原地址，
/// 只有交给 mpv 的那串被替换。
fn resolve_play_url(raw: &str, relay_enabled: bool, headers: &[(String, String)]) -> String {
    let lower = raw.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        // 非 http(s) 源不中继：上一会话残留的中继（例如直播失败后切到本地文件）必须收掉，
        // 否则 ffmpeg 会继续拉旧台往临时目录写（孤儿进程），页头还会按全局 active 假报「中继」。
        crate::relay::stop();
        return raw.to_string();
    }
    if play_cancelled() {
        return raw.to_string();
    }
    if !relay_enabled {
        return pre_resolve_entry(raw);
    }
    // 第一层：原地址直接起中继（R3：请求头经 ffmpeg `-user_agent` / `-headers` 透传）。
    if let Some(local) = crate::relay::relay_url_for_with_headers(raw, true, headers) {
        if play_cancelled() {
            // 中继恰好赶在取消前就绪：收掉，不把进程留给已取消的起播。
            crate::relay::stop();
            return raw.to_string();
        }
        fluxhub::elog!("[player] 本地中继已启用：{raw} -> {local}");
        return local;
    }
    if play_cancelled() {
        return raw.to_string();
    }
    // 第二层：原地址中继失败 → 预解析落地地址，再对落地地址起一次中继。
    let resolved = pre_resolve_entry(raw);
    if play_cancelled() {
        return raw.to_string();
    }
    if resolved != raw {
        if let Some(local) = crate::relay::relay_url_for_with_headers(&resolved, true, headers) {
            if play_cancelled() {
                crate::relay::stop();
                return raw.to_string();
            }
            fluxhub::elog!("[player] 本地中继已启用（入口解析后）：{raw} -> {resolved} -> {local}");
            return local;
        }
    }
    // 第三层：直连（解析成功则用解析后的地址）。
    resolved
}

/// 301/302 轮询池入口预解析：成功返回落地地址，失败回退原地址（只记日志，不打断起播）。
/// 起播被取消时立即收手（`resolve_live_entry_abortable` 在每次尝试/每跳前检查）。
fn pre_resolve_entry(raw: &str) -> String {
    if play_cancelled() {
        return raw.to_string();
    }
    match crate::net_transport::resolve_live_entry_abortable(raw, play_cancelled) {
        Ok(resolved) => {
            if resolved != raw {
                fluxhub::elog!("[player] 直播入口已解析：{raw} -> {resolved}");
            }
            resolved
        }
        Err(e) => {
            fluxhub::elog!("[player] 直播入口预解析失败，回退原地址：{e}");
            raw.to_string()
        }
    }
}

/// 续播起播位 → mpv `--start=<秒，3 位小数>`（vod 设计 §3.5 / D9）。
///
/// `start_ms` 为整数毫秒；缺省、0、负数一律从头播 → `None`。
/// 走命令行参数而非 `player_cmd seek`：避免与载入抢时序；`--start` 优先级高于 watch-later（mpv 手册）。
fn mpv_start_arg(start_ms: i64) -> Option<String> {
    if start_ms <= 0 {
        return None;
    }
    Some(format!("--start={:.3}", start_ms as f64 / 1000.0))
}

/// R3（点播 P2a）：`play_open.headers` 上限条数。
const PLAY_HEADERS_MAX: usize = 16;

/// 解析并校验 `play_open` 的可选 `headers: [[name, value], …]`（R3 契约，P2a）：
/// - 缺省 / `null` → 空（行为与改造前一致）；
/// - ≤ 16 条；`name` 非空且仅 `[A-Za-z0-9-]`；`value` 禁 `\r` `\n` `,` NUL；
/// - **任一不合法整次拒绝**（不截断、不忽略），错误文本只点序号与字段名，**不回显 value**。
fn parse_play_headers(args: &Value) -> Result<Vec<(String, String)>, String> {
    let raw = match args.get("headers") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(v) => v,
    };
    let Some(arr) = raw.as_array() else {
        return Err("headers 必须是 [[name, value], …] 数组".into());
    };
    if arr.len() > PLAY_HEADERS_MAX {
        return Err(format!(
            "headers 超过 {PLAY_HEADERS_MAX} 条上限（实际 {} 条）",
            arr.len()
        ));
    }
    let mut out: Vec<(String, String)> = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let pair = match item.as_array() {
            Some(p) if p.len() == 2 => p,
            _ => return Err(format!("headers[{i}] 必须是 [name, value] 两元数组")),
        };
        let (Some(name), Some(value)) = (pair[0].as_str(), pair[1].as_str()) else {
            return Err(format!("headers[{i}] 的 name/value 必须是字符串"));
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(format!("headers[{i}].name 非法（仅允许 [A-Za-z0-9-]）"));
        }
        if value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b',' | 0)) {
            return Err(format!(
                "headers[{i}].value 含非法字符（禁止 CR/LF/逗号/NUL）"
            ));
        }
        out.push((name.to_string(), value.to_string()));
    }
    Ok(out)
}

/// R3：已校验的请求头 → mpv 参数（全部位于 `--` 之前、独立 argv、不过 shell）：
/// - `User-Agent` 走 `--user-agent=<v>` 覆盖 mpv 默认 UA（不重复塞进 header-fields）；
/// - 其余合并成单个 `--http-header-fields=K: V,K2: V2`（值已禁逗号，拼接无歧义）；
/// - 空列表 → 空 Vec。
fn mpv_header_args(headers: &[(String, String)]) -> Vec<String> {
    if headers.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("user-agent") {
            out.push(format!("--user-agent={v}"));
        } else {
            fields.push(format!("{k}: {v}"));
        }
    }
    if !fields.is_empty() {
        out.push(format!("--http-header-fields={}", fields.join(",")));
    }
    out
}

/// R62：按源协议选 mpv 缓冲参数（探测目标 URL 的实际协议，而不是全部源共用一套）。
///
/// - `Http`：HTTP(S) 网络流（HLS / FLV / TS 等）——弱网 HLS 最容易欠载，沿用 15s 预读 / 128MiB；
/// - `Live`：RTSP / RTMP / UDP / RTP / SRT 实时流——首帧更重要，预读降到 5s / 32MiB，超时 10s；
/// - `None`：本地文件 / 未知源 / idle 启动且无法判定——不加网络缓冲参数，保持 mpv 默认。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CacheTier {
    Http,
    Live,
}

/// 纯函数：按 URL 协议分档。`None` = 不套网络缓冲参数（本地文件 / 未知协议）。
fn cache_tier_for(source: Option<&str>) -> Option<CacheTier> {
    let s = source?.trim().to_ascii_lowercase();
    if s.starts_with("http://") || s.starts_with("https://") {
        return Some(CacheTier::Http);
    }
    if ["rtsp://", "rtsps://", "rtmp://", "rtmps://", "udp://", "rtp://", "srt://"]
        .iter()
        .any(|p| s.starts_with(p))
    {
        return Some(CacheTier::Live);
    }
    None
}

/// 内外置播放共用同一套分档参数，避免嵌入页和独立窗口表现不一致。
fn push_mpv_network_options(cmd: &mut Command, source: Option<&str>) {
    match cache_tier_for(source) {
        Some(CacheTier::Http) => {
            cmd.arg("--cache=yes")
                .arg("--demuxer-readahead-secs=15")
                .arg("--demuxer-max-bytes=128MiB")
                .arg("--demuxer-max-back-bytes=128MiB")
                .arg("--audio-buffer=0.4")
                .arg("--network-timeout=15");
        }
        Some(CacheTier::Live) => {
            cmd.arg("--cache=yes")
                .arg("--demuxer-readahead-secs=5")
                .arg("--demuxer-max-bytes=32MiB")
                .arg("--audio-buffer=0.4")
                .arg("--network-timeout=10");
        }
        None => {}
    }
}

/// `demuxer-cache-state.underrun` 的上升沿检测器。
///
/// 为什么单独成结构：mpv 的 `underrun` 是「当前是否欠载」的布尔，前端按上升沿计次
/// （20 秒 3 次才换线）。旧实现把 `was_cache_underrun` 当作读线程的局部变量，从进程
/// 启动到退出只初始化一次；切集、重连、切备用线路都是同一个 mpv 进程里的 `loadfile`，
/// 若上一条线路结束时停在 `underrun=true`，新线路首帧的欠载翻转会被当成「没有新边沿」
/// 吞掉，前端少算一次，换线被推迟甚至错过。每次 `file-loaded` / `playback-restart`
/// 显式复位，纯逻辑部分可离线单测。
#[derive(Default)]
struct UnderrunEdge {
    prev: bool,
}

impl UnderrunEdge {
    /// 返回 true 仅当本次是 false → true 的上升沿。
    fn observe(&mut self, underrun: bool) -> bool {
        let rising = underrun && !self.prev;
        self.prev = underrun;
        rising
    }

    /// 新线路起播：重置基准，让新线路的第一帧欠载能被算作一次独立边沿。
    fn reset(&mut self) {
        self.prev = false;
    }
}

/// `start_mpv` 的产物：mpv 后端、快照、停止位、pid、IPC 写端、原始源地址、引擎事件队列。
struct MpvLaunch {
    backend: Box<dyn EngineBackend>,
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Arc<AtomicBool>,
    pid: u32,
    ipc: Arc<Mutex<File>>,
    source_url: Arc<Mutex<String>>,
    /// 读线程上抛的引擎事件（Loaded / FirstFrame / Eof / Error / VideoReconfig），
    /// 由引擎适配器 `pump` 取走交给 `core.mpv` 插件（快照与 `player:*` 事件仍由壳直出）。
    events: Arc<Mutex<Vec<EngineEvent>>>,
}

fn push_engine_event(q: &Arc<Mutex<Vec<EngineEvent>>>, ev: EngineEvent) {
    if let Ok(mut g) = q.lock() {
        if g.len() >= 512 {
            g.remove(0);
        }
        g.push(ev);
    }
}

/// 起 mpv 子进程并接上 IPC / 属性观察 / 读线程。
///
/// `url` 为 `None` 时 mpv 以 `--idle=yes` 启动，首个媒体由 `PlayerSession::open_channel_at`
/// 经 `core.mpv`（`EngineCmd::Load`）下发（内嵌播放走这条组合根链路）。
fn start_mpv(
    app: &AppHandle,
    mpv: &Path,
    url: Option<&str>,
    source_url: &str,
    child_hwnd: isize,
    audio_sid: Arc<Mutex<Option<String>>>,
    opened_at: Instant,
    start_arg: Option<&str>,
    header_args: &[String],
) -> Result<MpvLaunch, String> {
    let pipe_name = ipc_pipe_name();
    let mut cmd = Command::new(mpv);
    // R62：idle 启动时 mpv 还不知道要播什么，按源地址（起播 URL / 原始源）分档；
    // relay 开启时实际播放地址是本地 http 中继，但缓存档位按用户源协议选更符合预期。
    push_mpv_network_options(&mut cmd, url.or(Some(source_url)));
    // D13：`--no-config` 已阻断 watch_later 恢复文件；再显式 `--no-resume-playback` 做双保险
    // （防日后去掉 `--no-config` 时悄悄恢复旧位置）。续播位置只由 `--start`/Load.start_ms 单一真源决定。
    cmd.arg("--no-config")
        .arg("--no-resume-playback")
        .arg("--no-osc")
        .arg("--no-input-default-bindings")
        .arg("--no-input-cursor")
        .arg("--idle=yes")
        .arg("--keep-open=no")
        .arg(format!("--hwdec={}", crate::host_api::playback_hwdec_arg()))
        .arg("--vo=gpu")
        .arg("--msg-level=all=warn")
        .arg(format!("--log-file={}", mpv_log_path().display()))
        .arg(format!("--input-ipc-server={pipe_name}"))
        .arg(format!("--wid={child_hwnd}"));
    // R3：请求头参数（`--user-agent` / `--http-header-fields`）独立 argv，位于 `--` 之前；
    // 空列表不追加任何参数，与改造前 argv 完全一致。
    if !header_args.is_empty() {
        cmd.args(header_args);
    }
    if let Some(start) = start_arg {
        cmd.arg(start);
    }
    if let Some(url) = url {
        cmd.arg("--").arg(url);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::util::CREATE_NO_WINDOW);
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("启动 mpv 失败（{}）：{e}", mpv.display()))?;
    let child_pid = child.id();

    // mpv 在 Windows 上的 IPC 服务只接受一条客户端连接（再连会直接被拒），所以读写共用它；
    // 但同步命名管道上「挂起的 ReadFile」会把同连接的写命令一起卡住（暂停后 mpv 不再推
    // time-pos，读线程一阻塞，下一条 seek 就写不进去）。因此读线程不做阻塞读：
    // 先用 PeekNamedPipe 看管道里有没有字节，有才 ReadFile，没有就睡 8ms——连接上永远
    // 没有挂起的读，写端随时能下发命令。
    let pipe_file = match ipc_connect(&pipe_name) {
        Ok(f) => f,
        Err(e) => {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };
    let pipe = Arc::new(Mutex::new(pipe_file));

    // 注册属性观察（之后 mpv 主动推 property-change）。
    for (id, name) in OBSERVED {
        let _ = ipc_send(&pipe, json!({ "command": ["observe_property", id, name] }));
    }

    let snapshot = Arc::new(Mutex::new(Snapshot::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let events: Arc<Mutex<Vec<EngineEvent>>> = Arc::new(Mutex::new(Vec::new()));
    // 当前会话的原始源地址（`load` 切集同步更新）：读线程据此判定播放失败属于 playback 还是 live。
    let source_url = Arc::new(Mutex::new(source_url.to_string()));
    let live_url = Arc::clone(&source_url);

    // 读线程：解析 mpv 的事件与属性变更，更新快照并把一次性事件推给页面。
    {
        let mut reader_file = pipe
            .lock()
            .map_err(|_| "mpv IPC 锁已污染".to_string())?
            .try_clone()
            .map_err(|e| format!("复制 IPC 句柄失败：{e}"))?;
        let snapshot = Arc::clone(&snapshot);
        let stop = Arc::clone(&stop);
        let app = app.clone();
        let audio_sid = Arc::clone(&audio_sid);
        let engine_events = Arc::clone(&events);
        std::thread::spawn(move || {
            let mut pending: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 4096];
            let first_frame_logged = AtomicBool::new(false);
            let mut underrun_edge = UnderrunEdge::default();
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let want = match peek_available(&reader_file) {
                    Ok(0) => {
                        std::thread::sleep(Duration::from_millis(8));
                        continue;
                    }
                    Ok(n) => n.min(chunk.len()),
                    Err(_) => break,
                };
                match std::io::Read::read(&mut reader_file, &mut chunk[..want]) {
                    Ok(0) => break,
                    Ok(n) => pending.extend_from_slice(&chunk[..n]),
                    Err(_) => break,
                }
                while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
                    let mut raw: Vec<u8> = pending.drain(..=pos).collect();
                    raw.pop();
                    if raw.last() == Some(&b'\r') {
                        raw.pop();
                    }
                    let line = String::from_utf8_lossy(&raw).into_owned();
                    let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    let event = msg.get("event").and_then(Value::as_str).unwrap_or("");
                    // 注意：`property-change` 也带 `event` 字段，必须落到下面的快照更新，
                    // 不能当一次性事件跳过（否则 `player:state` 永远是初始零值）。
                    if event == "property-change" {
                        // fallthrough
                    } else if !event.is_empty() {
                        match event {
                            "file-loaded" => {
                                // 新线路载入：复位欠载边沿，否则上一条线路停在 underrun=true 时
                                // 新线路的首个欠载会被吞掉（同一 mpv 进程跨 loadfile 共享状态）。
                                underrun_edge.reset();
                                let d = snapshot.lock().map(|s| s.duration_ms).unwrap_or(0);
                                let src = live_url.lock().map(|g| g.clone()).unwrap_or_default();
                                push_engine_event(
                                    &engine_events,
                                    EngineEvent::Loaded {
                                        url: src,
                                        duration_ms: d,
                                    },
                                );
                                emit(&app, "player:loaded", json!({ "duration_ms": d }));
                            }
                            "playback-restart" => {
                                // 重连/切备用可能是同一 URL 的 loadfile，file-loaded 之后还会再
                                // 来一次 playback-restart；这里也复位，覆盖「边沿在首帧前翻转」的窗口。
                                underrun_edge.reset();
                                // 每次 loadfile（重连/切备用线路）都必须重新通知页面。
                                // 首帧耗时日志仍只记本次起播的第一帧，避免恢复时重复刷日志。
                                if !first_frame_logged.swap(true, Ordering::SeqCst) {
                                    fluxhub::elog!(
                                        "[player] 首帧 {}ms（playback-restart，无像素回读）",
                                        opened_at.elapsed().as_millis()
                                    );
                                }
                                push_engine_event(
                                    &engine_events,
                                    EngineEvent::FirstFrame {
                                        elapsed_ms: opened_at.elapsed().as_millis() as u64,
                                        stats: FrameView::default(),
                                        misalignment_px: 0.0,
                                    },
                                );
                                emit(
                                    &app,
                                    "player:first_frame",
                                    json!({
                                        "elapsed_ms": opened_at.elapsed().as_millis() as u64,
                                        "non_black_ratio": null,
                                        "misalignment_px": null,
                                    }),
                                );
                            }
                            "end-file" => {
                                let reason =
                                    msg.get("reason").and_then(Value::as_str).unwrap_or("");
                                if reason == "eof" {
                                    crate::audio_session::end(audio_sid.lock().ok().and_then(|g| g.clone()).as_deref());
                                    push_engine_event(&engine_events, EngineEvent::Eof);
                                    fluxhub::elog!("[player] 播放到结尾");
                                    emit(&app, "player:eof", json!({}));
                                } else if reason == "error" {
                                    let message = msg
                                        .get("error")
                                        .and_then(Value::as_str)
                                        .unwrap_or("mpv 播放出错");
                                    crate::audio_session::end(audio_sid.lock().ok().and_then(|g| g.clone()).as_deref());
                                    push_engine_event(
                                        &engine_events,
                                        EngineEvent::Error(message.to_string()),
                                    );
                                    fluxhub::elog!("[player] mpv 报错：{message}");
                                    emit(&app, "player:error", json!({ "message": message }));
                                    // P1 业务事件生产者：播放/直播失败按 scene + priority 统一入队。
                                    let src = live_url.lock().map(|g| g.clone()).unwrap_or_default();
                                    crate::announce_producer::playback_failed(
                                        crate::announce_producer::is_live_source(&src),
                                    );
                                }
                            }
                            "video-reconfig" => {
                                let fmt = snapshot.lock().ok().and_then(|s| s.vo.clone());
                                push_engine_event(
                                    &engine_events,
                                    EngineEvent::VideoReconfig {
                                        format: fmt.clone(),
                                    },
                                );
                                emit(&app, "player:video", json!({ "format": fmt }));
                            }
                            _ => {}
                        }
                        continue;
                    }
                    if msg.get("event").and_then(Value::as_str) != Some("property-change")
                        && msg.get("id").is_none()
                    {
                        continue;
                    }
                    let Some(name) = msg.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let data = msg.get("data").cloned().unwrap_or(Value::Null);
                    if name == "demuxer-cache-state" {
                        let underrun = data
                            .get("underrun")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let cache = data.get("cache-duration").and_then(Value::as_f64).unwrap_or(0.0);
                        if let Ok(mut sb) = snapshot.lock() {
                            sb.cache_seconds = cache;
                        }
                        if underrun_edge.observe(underrun) {
                            emit(
                                &app,
                                "player:buffer",
                                json!({
                                    "underrun": true,
                                    "cache_seconds": cache,
                                }),
                            );
                        }
                        continue;
                    }
                    let Ok(mut s) = snapshot.lock() else { continue };
                    match name {
                        "time-pos" => {
                            if let Some(v) = data.as_f64() {
                                s.position_ms = (v * 1000.0) as i64;
                            }
                        }
                        "duration" => {
                            if let Some(v) = data.as_f64() {
                                s.duration_ms = (v * 1000.0) as i64;
                            }
                        }
                        "pause" => s.paused = data.as_bool().unwrap_or(false),
                        "volume" => {
                            s.volume = data.as_f64().map(|v| v.round() as i32).unwrap_or(100)
                        }
                        "mute" => s.muted = data.as_bool().unwrap_or(false),
                        "eof-reached" => s.eof = data.as_bool().unwrap_or(false),
                        "hwdec-current" => {
                            s.hwdec = data
                                .as_str()
                                .filter(|v| !v.is_empty() && *v != "no")
                                .map(str::to_string);
                        }
                        "current-vo" => {
                            s.vo = data.as_str().filter(|v| !v.is_empty()).map(str::to_string);
                        }
                        "frame-drop-count" => s.dropped = data.as_i64().unwrap_or(0),
                        "speed" => s.speed = data.as_f64().unwrap_or(1.0),
                        "dwidth" => s.video_width = data.as_i64().unwrap_or(0),
                        "dheight" => s.video_height = data.as_i64().unwrap_or(0),
                        "container-fps" => s.fps = data.as_f64().unwrap_or(0.0),
                        "video-codec" => s.video_codec = data.as_str().unwrap_or("").to_string(),
                        "audio-codec" => s.audio_codec = data.as_str().unwrap_or("").to_string(),
                        "ao" => {
                            s.ao = data.as_str().filter(|v| !v.is_empty()).map(str::to_string)
                        }
                        "track-list" => {
                            s.tracks = data
                                .as_array()
                                .map(|arr| {
                                    arr.iter()
                                        .map(|t| {
                                            let ty =
                                                t.get("type").and_then(Value::as_str).unwrap_or("");
                                            TrackInfo {
                                                kind: ty.to_string(),
                                                id: t
                                                    .get("id")
                                                    .and_then(Value::as_i64)
                                                    .unwrap_or(0),
                                                lang: t
                                                    .get("lang")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("")
                                                    .to_string(),
                                                title: t
                                                    .get("title")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("")
                                                    .to_string(),
                                                selected: t
                                                    .get("selected")
                                                    .and_then(Value::as_bool)
                                                    .unwrap_or(false),
                                                external: t
                                                    .get("external")
                                                    .and_then(Value::as_bool)
                                                    .unwrap_or(false),
                                                external_filename: t
                                                    .get("external-filename")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("")
                                                    .to_string(),
                                            }
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                        }
                        "video-format" => {
                            let fmt = data.as_str().map(str::to_string);
                            drop(s);
                            // R46：内置播放页出现视频轨（直播 / 本地文件 / 点播）→ 让桌宠让开画面；
                            // 纯音频（`fmt=None`，如电台）不出画，立刻回位。
                            crate::pet_ipc::playback_hide(fmt.is_some());
                            push_engine_event(
                                &engine_events,
                                EngineEvent::VideoReconfig {
                                    format: fmt.clone(),
                                },
                            );
                            emit(&app, "player:video", json!({ "format": fmt }));
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            // 读线程只在「stop 位被置」或「mpv IPC 断开/读到 0」时退出。后者可能是 mpv
            // 被系统/任务管理器杀掉：若不收尾，PLAYER 槽永远占着（之后 play_open 恒报
            // already running），页面也收不到任何终态。这里记日志、发既有 `player:error`
            // 并释放槽位与视频宿主（关闭动作与 stop_locked 同序，不另造锁序）。
            if !stop.load(Ordering::SeqCst) {
                // R46：引擎意外退出也等同于停播，桌宠必须回位。
                crate::pet_ipc::playback_hide(false);
                crate::audio_session::end(audio_sid.lock().ok().and_then(|g| g.clone()).as_deref());
                push_engine_event(
                    &engine_events,
                    EngineEvent::Error("播放引擎意外退出（mpv 进程已结束）".into()),
                );
                fluxhub::elog!("[player] 引擎 mpv 非预期退出 pid={child_pid}（IPC 断开）");
                emit(
                    &app,
                    "player:error",
                    json!({ "message": "播放引擎意外退出（mpv 进程已结束）" }),
                );
                // P1 业务事件生产者：mpv 非预期退出同样属于播放失败。
                let src = live_url.lock().map(|g| g.clone()).unwrap_or_default();
                crate::announce_producer::playback_failed(
                    crate::announce_producer::is_live_source(&src),
                );
                // 不发 `player:closed`：前端收到会把 disposed 置真并停掉恢复定时器，
                // 直播路径从此停在「恢复中」；`player:error` 足以进入既有恢复链。
                match PLAYER.lock() {
                    Ok(mut guard) => {
                        // 按 pid 认会话：槽位已被新起播顶掉或已被 stop 收走时不误清。
                        let mine = matches!(&*guard, Slot::Active(p) if p.pid == child_pid);
                        if mine {
                            if let Slot::Active(p) = std::mem::replace(&mut *guard, Slot::Idle)
                            {
                                drop(guard);
                                p.stop.store(true, Ordering::SeqCst);
                                // 关闭会话语义：Drop PlayerSession → 引擎线程退出并回收 mpv 子进程。
                                drop(p.session);
                                p.host.close();
                                // mpv 非预期退出：中继会话不再有消费者，随会话一起收掉。
                                crate::relay::stop();
                                if let Ok(mut a) = alive_flag().lock() {
                                    *a = false;
                                }
                                fluxhub::elog!("[player] 已释放槽位并关闭视频宿主 pid={child_pid}");
                            }
                        }
                    }
                    // 锁污染不能静默跳过：那等于悄悄回到「槽位不释放且无日志」的原缺陷。
                    Err(_) => {
                        fluxhub::elog!("[player] 锁已污染，未能释放播放槽位 pid={child_pid}")
                    }
                }
            }
        });
    }

    Ok(MpvLaunch {
        backend: Box::new(MpvEngine {
            child,
            pipe: Arc::clone(&pipe),
        }),
        snapshot,
        stop,
        pid: child_pid,
        ipc: pipe,
        source_url,
        events,
    })
}

/* ---------------- 启动 / 停止 ---------------- */

fn stop_locked(app: &AppHandle, slot: &mut Slot) -> bool {
    match std::mem::replace(slot, Slot::Idle) {
        Slot::Active(p) => {
            // 在途的切集（`player_cmd load`）此刻可能正在锁外做中继/入口解析：递增代次
            // 让它的取消检查点立刻收手，避免停播后它还继续解析、甚至在第二层再拉起一个
            // 没有会话归属的中继 ffmpeg 并空等超时。
            PLAY_GEN.fetch_add(1, Ordering::SeqCst);
            p.stop.store(true, Ordering::SeqCst);
            // 双语字幕随播放会话一起收尾：停 worker、删临时 ASS（此时不能反取 PLAYER 锁）。
            crate::bilingual::shutdown_for_session(Some(app));
            // 先关引擎（会话 Drop → 引擎线程退出并回收 mpv），再关视频子窗口。
            drop(p.session);
            p.host.close();
            // 中继进程随播放会话存活：停播即收掉 ffmpeg 并清临时目录（幂等）。
            crate::relay::stop();
            // R46：播放会话结束 → 撤掉播放让位，桌宠回到用户偏好位置。
            crate::pet_ipc::playback_hide(false);
            crate::audio_session::end(p.audio_sid.lock().ok().and_then(|g| g.clone()).as_deref());
            fluxhub::elog!("[player] 已停止（引擎={ENGINE_ID}）");
            emit(app, "player:closed", json!({}));
            true
        }
        Slot::Starting(token) => {
            // 起播还在锁外解析/等中继：立刻递增代次取消，不等它跑完 12 秒超时。
            // 槽位先不动（仍是 Starting），由在途 `play_open` 收尾后 Drop 回 Idle，
            // 免得新的起播在旧线程还没杀掉 ffmpeg 前抢进中继单例。
            *slot = Slot::Starting(token);
            PLAY_GEN.fetch_add(1, Ordering::SeqCst);
            fluxhub::elog!("[player] 已取消在途起播（stop）");
            false
        }
        Slot::Idle => false,
    }
}

/// 等「起播中」收尾（只用于退出应用：让在途线程有机会杀掉中继 ffmpeg/清临时目录）。
fn wait_until_idle(timeout: Duration) {
    let started = Instant::now();
    loop {
        let idle = PLAYER
            .lock()
            .map(|g| matches!(*g, Slot::Idle))
            .unwrap_or(true);
        if idle || started.elapsed() >= timeout {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// 对外：关闭当前播放器（幂等）。
pub fn shutdown(app: &AppHandle) {
    let mut guard = match PLAYER.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let starting = matches!(*guard, Slot::Starting(_));
    let _ = stop_locked(app, &mut guard);
    drop(guard);
    if starting {
        wait_until_idle(Duration::from_millis(2000));
    }
    let _ = stop_external();
    // 外置播放时 PLAYER 槽为空、stop_locked 不会走，这里兜底收掉中继。
    crate::relay::stop();
    if let Ok(mut a) = alive_flag().lock() {
        *a = false;
    }
}

/// 是否正在内嵌播放（含正在起播的 Starting：同样占着播放槽位）。
pub fn is_open() -> bool {
    PLAYER
        .lock()
        .map(|g| !matches!(*g, Slot::Idle))
        .unwrap_or(false)
}

/// 当前视频子窗口句柄（给真机冒烟脚本 PostMessage 模拟点击/滚轮用）。
pub fn video_hwnd() -> Option<isize> {
    PLAYER.lock().ok().and_then(|g| match &*g {
        Slot::Active(p) => Some(p.host.hwnd),
        _ => None,
    })
}

/// 模态抽屉（播放说明 / 语音指令 / 音频转译）打开时隐藏视频子窗口，关闭后恢复。
///
/// 为什么必须由壳来做：视频是 `--wid` 嵌进主窗口的 Win32 子窗口，与 WebView2 同为
/// 兄弟子窗且被泵线程每 200ms 抬到 z-order 顶部，页面里的 `z-index` 永远越不过去。
/// 返回是否真的作用到了在播会话（未在播时返回 `false`，幂等、不报错——页面可能在
/// 关播瞬间还发一次复位）。
pub fn set_video_hidden(hidden: bool) -> bool {
    let Ok(guard) = PLAYER.lock() else {
        return false;
    };
    match &*guard {
        Slot::Active(p) => {
            p.host.set_hidden(hidden);
            fluxhub::elog!(
                "[player] 视频子窗 {}（模态抽屉）",
                if hidden { "隐藏" } else { "恢复" }
            );
            true
        }
        _ => false,
    }
}

/// 实时双语字幕要用的会话句柄（IPC 写端 + 快照 + 原始地址）。
pub(crate) struct BilingualCtx {
    pub ipc: Arc<Mutex<File>>,
    pub snapshot: Arc<Mutex<Snapshot>>,
    pub url: String,
}

/// 取当前内嵌播放会话的双语字幕上下文；未在播放返回 `None`（只用于未持 PLAYER 锁的路径）。
pub(crate) fn bilingual_ctx() -> Option<BilingualCtx> {
    let g = PLAYER.lock().ok()?;
    match &*g {
        Slot::Active(p) => Some(BilingualCtx {
            ipc: Arc::clone(&p.ipc),
            snapshot: Arc::clone(&p.snapshot),
            url: p.url.clone(),
        }),
        _ => None,
    }
}

/// `player_state` 诊断：页面刷新/重挂后拉一次当前状态。
pub fn info() -> Value {
    let snapshot = PLAYER.lock().ok().and_then(|g| match &*g {
        Slot::Active(p) => {
            let snap = p.snapshot.lock().ok().map(|s| s.to_json());
            Some(json!({
                "open": true,
                "engine": ENGINE_ID,
                "title": p.title,
                "url": p.url,
                "fullscreen": p.fullscreen,
                "area": rect_json(p.area),
                "state": snap,
            }))
        }
        _ => None,
    });
    snapshot.unwrap_or_else(|| json!({ "open": false }))
}

/// 事件里的「本次是否请求中继」：开关开启且地址是 http(s) 才为真（与 `relay::should_relay`
/// 同口径，会话级：同一会话内切集沿用起播时的选择）。第三个值是「请求了但没生效」时
/// 宿主记录的真实失败类别（`relay_error`），成功/未请求时为 None。
fn relay_event_fields(url: &str, relay_enabled: bool) -> (bool, bool, Option<&'static str>) {
    let requested = relay_enabled && crate::relay::should_relay(url);
    let active = crate::relay::is_active();
    let error = if requested && !active {
        crate::relay::last_error_kind()
    } else {
        None
    };
    (requested, active, error)
}

/// 请求了中继却没生效时，顺带告诉前端「本机有没有 FFmpeg」（仅此时探测，避免每次
/// `player:opened` 都 spawn 一次 `where.exe`）。
fn relay_ffmpeg_hint(requested: bool, active: bool) -> Option<bool> {
    if requested && !active {
        Some(crate::relay::find_ffmpeg().is_some())
    } else {
        None
    }
}

/// 组合根推进泵：每 100ms 让 `PlayerSession::tick` 回收引擎事件/快照并推进降级档位。
///
/// 不推进会让引擎线程发往插件的快照在通道里无界堆积；也让 core.mpv 的实况/降级
/// 与真实 mpv 保持同步（壳只读快照渲染，不再参与引擎状态判断）。
fn spawn_session_tick(stop: Arc<AtomicBool>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(100));
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(mut guard) = PLAYER.lock() else {
            break;
        };
        if let Slot::Active(p) = &mut *guard {
            let _ = p.session.tick();
        }
    });
}

/// `play_open`：`{ path?, embedded?, engine?, start_ms? }`。
///
/// - `embedded=true`：子窗口 + mpv `--wid` 嵌入，发 `player:opened` 让页面切到播放页；
/// - `embedded=false`：独立 mpv 窗口（外置），页面不切（事件里 `embedded:false`）；
/// - `engine`：仅接受 `auto`（默认，读 `FLUXHUB_ENGINE`）/ `mpv`；`vlc` 等其它值明确报错
///   （libVLC 已取消，当前只有 mpv 一个引擎）；
/// - `start_ms`：续播起播位（整数毫秒，D9）；缺省 / ≤0 视为从头，采用时以 `--start=<秒>` 交给 mpv。
pub fn play_open(app: &AppHandle, args: &Value) -> Result<Value, String> {
    // 播放准入：与 Linux 壳同源（进程级启用集），停用播放驱动必须明确拒绝。
    let admission = crate::host_api::playback_admission();
    if !admission.admissible {
        let reason = admission.reason.unwrap_or_else(|| "播放引擎已停用".into());
        fluxhub::elog!("[player] 播放被拒：{reason}");
        return Err(reason);
    }
    let driver = admission.driver.unwrap_or_default();
    let component = admission
        .component
        .unwrap_or_else(|| "core.player.view".into());
    // R46：新一轮起播先撤掉上一轮的播放让位；是否有视频轨由随后的 `video-format` 重新判定。
    crate::pet_ipc::playback_hide(false);

    let raw = args.get("path").and_then(Value::as_str).unwrap_or("");
    let media: PathBuf = if raw.is_empty() {
        sample_media()
            .ok_or_else(|| "没有可播放的示例媒体（build/media/s2e_av.mp4 不存在）".to_string())?
    } else {
        PathBuf::from(raw)
    };
    let url = media.to_string_lossy().to_string();
    if !is_playable_source(&url) {
        return Err(format!("media not found: {url}"));
    }
    // R3（点播 P2a）：可选请求头 `headers: [[name, value], …]`。校验放在任何占位/改状态/起中继
    // 之前：任一不合法整次拒绝起播（不截断、不忽略）；日志只记条数与字段名，不记值。
    let headers = parse_play_headers(args)?;
    let header_args = mpv_header_args(&headers);
    if !headers.is_empty() {
        fluxhub::elog!(
            "[player] 请求头 {} 条：{}",
            headers.len(),
            headers
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    // 本次播放是否启用 FFmpeg 本地中继（前端按设置传入）。原 url 仍用于事件回包与
    // 队列身份，避免前端恢复候选匹配错位；真正交给 mpv 的地址在下面按分支解析。
    let relay_enabled = args.get("relay").and_then(Value::as_bool).unwrap_or(false);
    let embedded = args
        .get("embedded")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("FluxHub 播放")
        .to_string();
    // 续播起播位（D9）：缺省 / ≤0 / 非整数一律视为从头（不传 --start）。
    let start_ms = args.get("start_ms").and_then(Value::as_i64).unwrap_or(0);
    let start_arg = mpv_start_arg(start_ms);
    // 内嵌槽位已被占用时必须在任何解析/起中继之前拒绝：否则新源会先把正在播的
    // 线路的中继会话顶掉（共享单例），随后才返回 already running，把正在播的台打断。
    if embedded && is_open() {
        return Err("player already running".into());
    }
    // 用户显式起播（包括「停止后再点一次」）：清掉同源中继冷却，允许重新尝试中继。
    // 自动恢复/切集走 `player_cmd load`，不经过这里，冷却只在同一会话的恢复轮内生效。
    crate::relay::clear_cooldowns();
    // 内嵌起播先在锁内把槽位占成 Starting，随后全程在锁外解析/起中继/建窗口/启 mpv：
    // 这样 `stop`（关闭）与 `set_area` 不会再被十几秒的中继等待拖住。占位凭据 Drop
    // 自动释放，任何提前返回都不会漏槽。
    let mut claim = if embedded {
        Some(StartClaim::claim()?)
    } else {
        None
    };
    // 本次起播成为当前有效代次：更早的在途起播会在下一个检查点自行中止，
    // 前端 `play_cancel` 递增代次即取消（两者都不需要等 PLAYER 锁）。
    let watch = PlayWatch::begin();

    let raw_request = match args.get("engine").and_then(Value::as_str) {
        Some(raw) => raw.to_string(),
        None => std::env::var("FLUXHUB_ENGINE").unwrap_or_default(),
    };
    let request = parse_engine_request(&raw_request)?;
    let reason: &'static str = if request == "mpv" {
        "显式指定 mpv"
    } else {
        "默认引擎 mpv"
    };
    let mpv = find_mpv().ok_or_else(|| MISSING_MPV.to_string())?;
    if watch.cancelled() {
        return Err(PLAY_CANCEL_MSG.into());
    }

    if !embedded {
        // 外置：独立窗口，不接 IPC，页面不切播放页（事件 embedded:false）。
        // 进程仍由壳托管：退出应用 / 再次外置起播时收掉，并有一个轻量看护线程
        // 在它自然播完后回收并发 `player:closed`（`embedded:false`）。
        // 中继在这里才启动：前面的引擎/路径校验失败都不会遗留 ffmpeg 进程。
        let play_url = resolve_play_url(&url, relay_enabled, &headers);
        if watch.cancelled() {
            crate::relay::stop();
            fluxhub::elog!("[player] 起播已取消（外置）");
            return Err(PLAY_CANCEL_MSG.into());
        }
        let mut cmd = Command::new(&mpv);
        push_mpv_network_options(&mut cmd, Some(play_url.as_str()));
        // 与内嵌同一份硬解设置：原先外置没传该参数，mpv 默认 `no`，等于恒软解。
        cmd.arg(format!("--hwdec={}", crate::host_api::playback_hwdec_arg()))
            .arg("--no-config")
            // D13：与内嵌同一份隔离——显式禁用 watch-later 续播，位置只由 --start 决定。
            .arg("--no-resume-playback")
            .arg("--keep-open=no")
            .arg("--force-window=yes")
            .arg("--title=FluxHub Player");
        // R3：请求头参数（`--user-agent` / `--http-header-fields`）独立 argv，位于 `--` 之前。
        if !header_args.is_empty() {
            cmd.args(&header_args);
        }
        if let Some(start) = start_arg.as_deref() {
            cmd.arg(start);
        }
        cmd.arg("--")
            .arg(&play_url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(crate::util::CREATE_NO_WINDOW);
        }
        let child = cmd.spawn().map_err(|e| {
            // 中继先于 mpv 启动：外置起播失败要立刻收掉，否则留下孤儿 ffmpeg 进程。
            crate::relay::stop();
            format!("启动 mpv 失败（{}）：{e}", mpv.display())
        })?;
        let pid = child.id();
        let ext_session = crate::audio_session::begin(&title, &url);
        if let Ok(mut slot) = EXTERNAL.lock() {
            if let Some(mut old) = slot.take() {
                crate::audio_session::end(old.session.as_deref());
                let _ = old.child.kill();
                let _ = old.child.wait();
                fluxhub::elog!("[player] 外置播放被新起播顶掉（旧 pid={}）", old.pid);
            }
            *slot = Some(External { child, pid, session: ext_session.clone() });
        }
        let live_source = crate::announce_producer::is_live_source(&url);
        let (relay_requested, relay_active, relay_error) = relay_event_fields(&url, relay_enabled);
        let relay_ffmpeg = relay_ffmpeg_hint(relay_requested, relay_active);
        emit(
            app,
            "player:opened",
            json!({
                "title": title, "url": url, "embedded": false, "component": component,
                "plugin": driver, "engine": "mpv",
                "relay_requested": relay_requested, "relay": relay_active,
                "relay_ffmpeg": relay_ffmpeg, "relay_error": relay_error,
            }),
        );
        // 看护线程：独立窗口自然播完（或退出）后回收进程并发 player:closed。
        let watch_app = app.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(250));
            let mut slot = match EXTERNAL.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            let ended = match slot.as_mut() {
                Some(ext) if ext.pid == pid => match ext.child.try_wait() {
                    Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
                    Ok(None) => None,
                    Err(_) => Some(-1),
                },
                // 已被新起播顶掉或被 stop 收走：不再看护。
                _ => break,
            };
            if let Some(code) = ended {
                *slot = None;
                drop(slot);
                // 外置会话自然结束：中继随会话一起收掉（原先只有退出应用/手动停止才收，
                // 外置 mpv 播完退出后 ffmpeg 会一直挂在后台写临时目录）。
                crate::relay::stop();
                crate::audio_session::end(ext_session.as_deref());
                fluxhub::elog!("[player] 外置播放结束 pid={pid} code={code}");
                emit(
                    &watch_app,
                    "player:closed",
                    json!({ "embedded": false, "pid": pid }),
                );
                // 非零退出码视为播放失败（正常播完/手动停止走 code=0 或被 stop 收走）。
                if code != 0 {
                    crate::announce_producer::playback_failed(live_source);
                }
                break;
            }
        });
        return Ok(json!({ "started": true, "mode": "external", "pid": pid, "engine": "mpv" }));
    }

    let token = claim.as_ref().map(|c| c.token).unwrap_or_default();
    if watch.cancelled() {
        return Err(PLAY_CANCEL_MSG.into());
    }

    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "宿主窗口尚未就绪，无法内置播放".to_string())?;
    let raw_hwnd = window
        .hwnd()
        .map_err(|e| format!("拿不到宿主窗口 HWND：{e}"))?;
    let parent = raw_hwnd.0 as isize;
    let scale = window
        .scale_factor()
        .map_err(|e| format!("读取缩放因子失败：{e}"))?;

    // 默认视频区：窗口内居中 62% 宽、16:9。页面首帧布局后会立刻 `player_area` 覆盖它。
    let inner = window
        .inner_size()
        .map_err(|e| format!("读取窗口尺寸失败：{e}"))?;
    let dw = inner.width.max(1) as i32;
    let dh = inner.height.max(1) as i32;
    let vw = ((dw as f64 * 0.62).round() as i32).max(1);
    let vh = ((vw as f64 * 9.0 / 16.0).round() as i32).max(1);
    let area = PhysicalRect {
        x: (dw - vw) / 2,
        y: (dh - vh) / 2,
        w: vw,
        h: vh,
    };

    // 解析地址/起中继在锁外进行（最长十几秒）：期间 stop 可立即取消，player_area 也不排队。
    // 先解析再建视频子窗口：等待期间不会先挂一块黑色原生窗口盖住播放列表页。
    let play_url = resolve_play_url(&url, relay_enabled, &headers);
    if watch.cancelled() {
        fluxhub::elog!("[player] 起播已取消（内置·解析阶段）");
        crate::relay::stop();
        return Err(PLAY_CANCEL_MSG.into());
    }

    let mut host = match VideoHost::spawn(parent, area) {
        Ok(h) => h,
        Err(e) => {
            // 中继可能已先起：收掉（幂等；未启用时无会话，不会多记日志）。
            crate::relay::stop();
            return Err(e);
        }
    };
    let child_hwnd = host.hwnd;
    // 指针判定 worker 的接收端先取走，等 PLAYER 槽位写好后再起线程（动作要读 info()）。
    let pointer_rx = host.take_pointer();
    let opened_at = Instant::now();

    // 启动 mpv（idle，不带媒体）：首个媒体由组合根 `PlayerSession::open_channel_at`
    // → `core.mpv` 插件 → play_engine 缝 → 引擎适配器下发（`EngineCmd::Load`）。
    // 失败就关掉子窗口并如实报错（没有第二个引擎可回退）。
    // P3b R2 / D8：本播放实例的会话句柄（读线程 / 停止边沿各自只结束自己这条）。
    let audio_sid: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let launch = match start_mpv(
        app,
        &mpv,
        None,
        &url,
        child_hwnd,
        Arc::clone(&audio_sid),
        opened_at,
        None,
        &header_args,
    ) {
        Ok(l) => l,
        Err(e) => {
            fluxhub::elog!("[player] 引擎 mpv 启动失败：{e}");
            crate::relay::stop();
            host.close();
            return Err(e);
        }
    };
    let MpvLaunch {
        backend,
        snapshot,
        stop,
        pid,
        ipc,
        source_url,
        events,
    } = launch;

    // 建 mpv 的间隙里可能已被 stop/play_cancel：先收尾再碰槽位。
    if watch.cancelled() {
        stop.store(true, Ordering::SeqCst);
        drop(backend);
        host.close();
        crate::relay::stop();
        fluxhub::elog!("[player] 起播已取消（内置·引擎启动后）");
        return Err(PLAY_CANCEL_MSG.into());
    }

    // 引擎句柄：把壳的 mpv 后端包装成 `PlayEngine`，交给 `core.mpv` 插件经缝驱动；
    // 壳之后不再持有后端直接下命令，所有命令都走 PlayerSession。
    let viewport = Viewport {
        x: area.x,
        y: area.y,
        w: area.w.max(1) as u32,
        h: area.h.max(1) as u32,
    };
    let engine_snapshot = Arc::clone(&snapshot);
    let engine_stop = Arc::clone(&stop);
    let engine = match PlayEngineHandle::spawn(viewport, move || {
        Ok(ShellPlayEngine {
            backend,
            snapshot: engine_snapshot,
            stop: engine_stop,
            events,
        })
    }) {
        Ok(h) => h,
        Err(e) => {
            stop.store(true, Ordering::SeqCst);
            crate::relay::stop();
            host.close();
            fluxhub::elog!("[player] 引擎线程启动失败：{e}");
            return Err(format!("启动播放引擎失败：{e}"));
        }
    };
    // 组合根按同一份进程级启用集构造（与 host_api::playback_admission 同源）。
    let mut session = match PlayerSession::with_engine_and_disabled(
        engine,
        &crate::host_api::disabled_plugin_ids(),
    ) {
        Ok(s) => s,
        Err(e) => {
            stop.store(true, Ordering::SeqCst);
            crate::relay::stop();
            host.close();
            fluxhub::elog!("[player] 播放会话创建失败：{e}");
            return Err(format!("创建播放会话失败：{e}"));
        }
    };
    // 首个媒体经组合根下发（`Load` 携带续播起点）；被停用/引擎拒绝时明确报错。
    let kind = if crate::announce_producer::is_live_source(&url) {
        SourceKind::Live
    } else {
        SourceKind::Vod
    };
    let item = SourceItem {
        id: format!("session-{token}"),
        kind,
        title: title.clone(),
        url: play_url.clone(),
        group: None,
        logo: None,
        need_resolve: false,
    };
    if let Err(e) = session.open_channel_at(&item, start_ms) {
        stop.store(true, Ordering::SeqCst);
        drop(session);
        crate::relay::stop();
        host.close();
        fluxhub::elog!("[player] 首播下发失败：{e}");
        return Err(format!("首播下发失败：{e}"));
    }

    // 快照泵用的句柄先克隆出来，Player 发布之后再起泵（取消的起播不发半截状态）。
    let pump_snapshot = Arc::clone(&snapshot);
    let pump_stop = Arc::clone(&stop);
    let tick_stop = Arc::clone(&stop);
    let player = Player {
        id: token,
        session,
        pid,
        relay_enabled,
        headers: headers.clone(),
        host,
        title: title.clone(),
        url: url.clone(),
        source_url,
        area,
        scale,
        fullscreen: false,
        snapshot,
        stop,
        ipc,
        audio_sid: Arc::clone(&audio_sid),
    };

    // 发布：锁内再核对一次取消位（`stop` 也取这把锁；先 stop 后发布不会漏掉停止）。
    let mut guard = match PLAYER.lock() {
        Ok(g) => g,
        Err(_) => {
            close_player_resources(player);
            return Err("player 锁已污染".into());
        }
    };
    if watch.cancelled() || !matches!(*guard, Slot::Starting(t) if t == token) {
        drop(guard);
        close_player_resources(player);
        fluxhub::elog!("[player] 起播已取消（内置·发布前）");
        return Err(PLAY_CANCEL_MSG.into());
    }
    *guard = Slot::Active(player);
    if let Some(c) = claim.as_mut() {
        c.disarm();
    }
    if let Ok(mut a) = alive_flag().lock() {
        *a = true;
    }
    drop(guard);
    // P3b R2 / D8：发布成功后才算一次播放开始（失败的起播不留会话）。
    let begun = crate::audio_session::begin(&title, &url);
    if let Ok(mut g) = audio_sid.lock() {
        *g = begun;
    }

    // 快照泵：每 100ms 推一次 `player:state`（与 Linux 壳同拍）。
    spawn_snapshot_pump(app.clone(), pump_snapshot, pump_stop);
    // 组合根推进泵：回收引擎事件/快照并推进降级档位。
    spawn_session_tick(tick_stop);
    // PLAYER 槽位就绪 → 起指针判定 worker（单击/双击/滚轮走同一套 player_cmd 语义）。
    if let Some(rx) = pointer_rx {
        spawn_pointer_worker(app.clone(), rx);
    }

    fluxhub::elog!(
        "[player] 内置视频面已建立 hwnd=0x{child_hwnd:x} area={}x{}+{},{} scale={scale} engine={ENGINE_ID} path={}（{reason}）",
        area.w,
        area.h,
        area.x,
        area.y,
        mpv.display()
    );

    let (relay_requested, relay_active, relay_error) = relay_event_fields(&url, relay_enabled);
    let relay_ffmpeg = relay_ffmpeg_hint(relay_requested, relay_active);
    emit(
        app,
        "player:opened",
        json!({
            "title": title, "url": url, "embedded": true, "component": component, "plugin": driver,
            "engine": ENGINE_ID, "engine_reason": reason,
            "relay_requested": relay_requested, "relay": relay_active,
            "relay_ffmpeg": relay_ffmpeg, "relay_error": relay_error,
        }),
    );
    Ok(json!({
        "mode": "embedded", "title": title, "url": url, "area": rect_json(area),
        "engine": ENGINE_ID, "engine_reason": reason,
    }))
}

/* ---------------- 控制条命令 / 视频区 ---------------- */

/// `player_area`：页面报来的 CSS 像素矩形 → 物理像素 → 移动/缩放视频子窗口。
///
/// 缩放因子每次都从窗口现读（不缓存起播时的旧值）：窗口被拖到另一块不同 DPI 的
/// 显示器上时，页面重排后会再报一次 `player_area`，只有按新 DPI 换算才不会错位。
pub fn set_area(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let num = |k: &str| args.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let (x, y, w, h) = (num("x"), num("y"), num("w"), num("h"));
    if w < 1.0 || h < 1.0 {
        return Err("player_area: 宽高必须 > 0".into());
    }
    let live_scale = app
        .get_webview_window("main")
        .and_then(|win| win.scale_factor().ok())
        .filter(|s| *s > 0.0);
    let mut guard = PLAYER.lock().map_err(|_| "player 锁已污染".to_string())?;
    let Slot::Active(player) = &mut *guard else {
        // 布局在起播前/起播中/关播后都可能报一次：没有就绪播放器不算错误（且不再排队等锁）。
        return Ok(json!({ "applied": false }));
    };
    let s = live_scale.unwrap_or(player.scale).max(0.1);
    if (player.scale - s).abs() > 0.001 {
        fluxhub::elog!("[player] 缩放因子变化 {} → {s}（跨屏 DPI）", player.scale);
        player.scale = s;
    }
    let next = PhysicalRect {
        x: (x * s).round() as i32,
        y: (y * s).round() as i32,
        w: (w * s).round().max(1.0) as i32,
        h: (h * s).round().max(1.0) as i32,
    };
    if next == player.area {
        return Ok(json!({ "applied": false, "area": rect_json(next) }));
    }
    player.area = next;
    player.host.move_to(next);
    fluxhub::elog!(
        "[player] 视频区 → {}x{}+{},{}",
        next.w,
        next.h,
        next.x,
        next.y
    );
    Ok(json!({ "applied": true, "area": rect_json(next) }))
}

/// 播放队列切集（`player_cmd` 的 `load` 分支）：解析在 PLAYER 锁外完成。
///
/// 旧实现全程持锁调用 `resolve_play_url`（最长十几秒），`stop`/关闭与 `player_area`
/// 全被拖住；现在只在首尾短暂取锁读会话/下发 `load`，中继等待期间关闭可立即生效。
fn load_into_current(app: &AppHandle, args: &Value) -> Result<Value, String> {
    // 切集后字幕轨整体换掉：先退出双语模式（不恢复旧 sid，新文件自己会选字幕轨）。
    crate::bilingual::disable(app, false);
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !is_playable_source(&path) {
        return Err(format!("media not found: {path}"));
    }
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("FluxHub 播放")
        .to_string();
    // 短锁：只读会话身份与中继开关。会话可能在这一瞬间被 stop，锁外解析完会凭 id 复核。
    let (session_id, relay_enabled, headers) = {
        let guard = PLAYER.lock().map_err(|_| "player 锁已污染".to_string())?;
        match &*guard {
            Slot::Active(p) => (p.id, p.relay_enabled, p.headers.clone()),
            _ => return Err("player not running".into()),
        }
    };
    // 切集同样纳入取消令牌：`stop` 递增代次后，中继等待循环/网络检查点立刻收手。
    let watch = PlayWatch::begin();
    // 恢复切备用线路同样经过两层处理：中继 + 入口解析，备用线路也可能是轮询池入口。
    // 沿用本会话起播时的中继开关与请求头（R3），不要求前端每次 load 重传。
    let play_path = resolve_play_url(&path, relay_enabled, &headers);
    if watch.cancelled() {
        fluxhub::elog!("[player] 切集已取消：{title}");
        return Err(PLAY_CANCEL_MSG.into());
    }
    let mut guard = PLAYER.lock().map_err(|_| "player 锁已污染".to_string())?;
    let Slot::Active(player) = &mut *guard else {
        return Err("player not running".into());
    };
    if player.id != session_id {
        // 解析期间会话已换（stop 后重新起播）：旧切集结果作废，绝不 load 进新会话。
        return Err(PLAY_CANCEL_MSG.into());
    }
    // 切集经组合根下发（PlayerSession → core.mpv → 缝 → 引擎）：同一插件/引擎实例
    // 反复 Load，不重建 vo；播放驱动被停用或引擎拒绝时明确报错。
    let kind = if crate::announce_producer::is_live_source(&path) {
        SourceKind::Live
    } else {
        SourceKind::Vod
    };
    let item = SourceItem {
        id: format!("load-{}", player.id),
        kind,
        title: title.clone(),
        url: play_path.clone(),
        group: None,
        logo: None,
        need_resolve: false,
    };
    player.session.open_channel(&item)?;
    // 新片复位原速（mpv 的 speed 属性跨 loadfile 保留，不复位会把上一集倍速带过来）。
    let _ = player.session.command(PlayCmd::SetSpeed(1.0));
    player.title = title.clone();
    player.url = path.clone();
    if let Ok(mut u) = player.source_url.lock() {
        *u = path.clone();
    }
    fluxhub::elog!("[player] 切集 → {title} ({path})");
    let (relay_requested, relay_active, relay_error) = relay_event_fields(&path, relay_enabled);
    emit(
        app,
        "player:track",
        json!({
            "title": title, "url": path,
            "relay_requested": relay_requested, "relay": relay_active,
            "relay_error": relay_error,
        }),
    );
    Ok(json!({ "loading": true, "title": title, "url": path }))
}

/// 画中画（置顶小窗）前的窗口外层位置与大小：进入时保存，退出时原样还原。
static PIP_PREV: Mutex<Option<(i32, i32, u32, u32)>> = Mutex::new(None);
/// 画中画小窗的内层逻辑尺寸（16:9 画面 + 顶部一条 30px 还原条；外层标题栏另计）。
const PIP_W: f64 = 420.0;
const PIP_H: f64 = 266.0;

/// 进入/退出画中画小窗模式。退出时按 `PIP_PREV` 还原位置、大小并取消置顶。
/// 返回本次是否处于画中画（幂等：重复进入不覆盖已保存的原位置）。
fn set_pip(app: &AppHandle, on: bool) -> Result<bool, String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "找不到主窗口".to_string())?;
    if on {
        {
            let mut prev = PIP_PREV.lock().map_err(|_| "pip 锁已污染".to_string())?;
            if prev.is_none() {
                let pos = window.outer_position().map_err(|e| format!("读取窗口位置失败：{e}"))?;
                let size = window.outer_size().map_err(|e| format!("读取窗口大小失败：{e}"))?;
                *prev = Some((pos.x, pos.y, size.width, size.height));
            }
        }
        let sf = window.scale_factor().unwrap_or(1.0);
        let mon = window.current_monitor().ok().flatten();
        if window.is_fullscreen().unwrap_or(false) {
            let _ = window.set_fullscreen(false);
            emit(app, "player:fullscreen", json!({ "value": false }));
        }
        window
            .set_always_on_top(true)
            .map_err(|e| format!("画中画置顶失败：{e}"))?;
        window
            .set_size(tauri::LogicalSize::new(PIP_W, PIP_H))
            .map_err(|e| format!("画中画缩放失败：{e}"))?;
        if let Some(m) = mon {
            let (mx, my) = (m.position().x, m.position().y);
            let (mw, mh) = (m.size().width as i32, m.size().height as i32);
            let w = (PIP_W * sf).round() as i32;
            let h = ((PIP_H + 32.0) * sf).round() as i32;
            let x = (mx + mw - w - (20.0 * sf) as i32).max(mx);
            let y = (my + mh - h - (72.0 * sf) as i32).max(my);
            let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
        }
        fluxhub::elog!("[player] 画中画 开 {}x{} @{}x", PIP_W, PIP_H, sf);
        emit(app, "player:pip", json!({ "value": true }));
        Ok(true)
    } else {
        let prev = PIP_PREV
            .lock()
            .map_err(|_| "pip 锁已污染".to_string())?
            .take();
        let _ = window.set_always_on_top(false);
        if let Some((x, y, w, h)) = prev {
            let _ = window.set_size(tauri::PhysicalSize::new(w, h));
            let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
        }
        fluxhub::log("画中画 关");
        emit(app, "player:pip", json!({ "value": false }));
        Ok(false)
    }
}

/// `player_cmd`：白名单动作；未知动作明确报错。
///
/// 命令先归一化成 [`PlayCmd`]，再经组合根（`PlayerSession` → `core.mpv` 插件 →
/// play_engine 缝 → 引擎适配器）下发；壳不再直接调用 mpv 后端。
pub fn command(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let action = args.get("action").and_then(Value::as_str).unwrap_or("");
    if action == "stop" {
        // 画中画小窗停播：先把主窗还原回原位置/大小，避免退出播放后留在小窗。
        if PIP_PREV.lock().map(|g| g.is_some()).unwrap_or(false) {
            let _ = set_pip(app, false);
        }
        // P0-A：停播前先取消在听的语音（壳侧兜底：前端入口已先 cancelVoice，这里保证不漏）。
        let _ = crate::asr::voice_cancel(&json!({}));
        let mut guard = PLAYER.lock().map_err(|_| "player 锁已污染".to_string())?;
        let _ = stop_locked(app, &mut guard);
        drop(guard);
        let _ = stop_external();
        // 外置播放时 PLAYER 槽为空、stop_locked 不会走到中继清理；
        // 这里统一兜底（幂等：内嵌路径刚收过就无会话，不重复记日志）。
        crate::relay::stop();
        return Ok(json!({ "stopped": true }));
    }
    if action == "load" {
        // P0-A：换片前先取消在听的语音（壳侧兜底）；旧轮的延迟识别/语义结果随之失效。
        let _ = crate::asr::voice_cancel(&json!({}));
        return load_into_current(app, args);
    }
    // 实时双语字幕开关：耗时操作（取字幕/翻译/ffmpeg）在 PLAYER 锁外进行，这里不先取锁。
    if action == "bilingual" {
        return crate::bilingual::toggle(app, args);
    }
    // 模态抽屉遮挡视频时的子窗隐藏/恢复：未在播（含已关播后页面补发复位）不报错，返回 applied=false。
    if action == "video_hidden" {
        let hidden = args.get("value").and_then(Value::as_bool).unwrap_or(false);
        let applied = set_video_hidden(hidden);
        return Ok(json!({ "hidden": hidden, "applied": applied }));
    }
    let int = |k: &str| args.get(k).and_then(Value::as_i64).unwrap_or(0);
    let boolean = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
    let mut guard = PLAYER.lock().map_err(|_| "player 锁已污染".to_string())?;
    let Slot::Active(player) = &mut *guard else {
        return Err("player not running".into());
    };
    let cmd = match action {
        "toggle" => PlayCmd::Toggle,
        "pause" => {
            let on = boolean("value");
            fluxhub::elog!("[player] 暂停状态设置 value={}", on);
            if on {
                PlayCmd::Pause
            } else {
                PlayCmd::Play
            }
        }
        "seek" => PlayCmd::SeekAbs(int("ms")),
        "seek_rel" => PlayCmd::Seek(int("ms")),
        "volume" => PlayCmd::SetVolume(int("value").clamp(0, 100) as i32),
        "mute" => PlayCmd::Mute(boolean("value")),
        "speed" => {
            let v = args
                .get("value")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .ok_or_else(|| "speed: value 必须是数字".to_string())?;
            let v = v.clamp(0.25, 4.0);
            fluxhub::elog!("[player] 倍速 {v:.2}x");
            PlayCmd::SetSpeed(v as f32)
        }
        "track" => {
            let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
            let kind = match kind {
                "audio" | "sub" => kind,
                other => return Err(format!("unknown track kind: {other}")),
            };
            if kind == "sub" {
                // 手动换字幕轨（含「字幕关」）：先退出双语模式（移除注入轨），再按用户选择设置 sid；
                // 若用户点的就是双语轨本身则保持现状（由 stop_for_manual_track 内部判定）。
                crate::bilingual::stop_for_manual_track(
                    app,
                    &player.ipc,
                    &player.snapshot,
                    int("id"),
                );
            }
            PlayCmd::SelectTrack {
                kind: kind.to_string(),
                id: int("id"),
            }
        }
        "pip" => {
            let on = boolean("value");
            drop(guard);
            return set_pip(app, on).map(|p| json!({ "pip": p }));
        }
        "fullscreen" => {
            let on = boolean("value");
            if player.fullscreen != on {
                if let Some(window) = app.get_webview_window("main") {
                    window
                        .set_fullscreen(on)
                        .map_err(|e| format!("切换全屏失败：{e}"))?;
                }
                player.fullscreen = on;
                fluxhub::elog!("[player] 全屏 {}", if on { "开" } else { "关" });
                // 页面本地也有一个 `fullscreen` 状态（按钮文案/后续命令的 value 靠它）：
                // 双击全屏或其它入口改了窗口后，必须把真值推回页面，避免两边不一致。
                emit(app, "player:fullscreen", json!({ "value": on }));
            }
            return Ok(json!({ "fullscreen": on }));
        }
        other => return Err(format!("unknown player action: {other}")),
    };
    player.session.command(cmd)?;
    Ok(json!({ "sent": action }))
}

/// 供 `RunEvent::Exit` 调用：拿到全局 `AppHandle` 直接收尾（不依赖命令参数）。
///
/// 只在这里置 `EXITING`：退出路径主线程不再泵消息，泵线程跳过跨线程 `DestroyWindow`
/// （见 `EXITING` / 泵线程末尾）；`player_cmd stop` / 切台走 `shutdown()` 不置位。
pub fn shutdown_from_app(app: &AppHandle) {
    EXITING.store(true, Ordering::SeqCst);
    shutdown(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D13：mpv 启动参数必须显式禁用 watch-later 续播（`--no-config` 之外的双保险），
    /// 内嵌与外置两条启动路径都要带上；先截断测试模块自身，避免字面量自证。
    #[test]
    fn embedded_mpv_disables_watch_later() {
        let src = include_str!("player.rs");
        let body = &src[..src.rfind("#[cfg(test)]").expect("cfg(test) module not found")];
        assert!(body.contains("--no-config"), "mpv 启动必须保留 --no-config");
        let n = body.matches("--no-resume-playback").count();
        assert!(
            n >= 2,
            "内嵌与外置两处 mpv 启动都要显式禁用 resume-playback（实际 {n} 处）"
        );
        // 只数真正传给 mpv 的 argv 行：注释行里也会出现这个参数名，不能算数。
        let argv = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .filter(|l| l.contains(".arg(\"--no-resume-playback\")"))
            .count();
        assert!(argv >= 2, "至少两处 .arg 传参（实际 {argv} 处）");
    }

    /// 续播起播位格式化（D9）：正整数毫秒 → 秒 3 位小数；0 / 负数 → 从头（None）。
    #[test]
    fn mpv_start_arg_formats_seconds_with_three_decimals() {
        assert_eq!(mpv_start_arg(0), None);
        assert_eq!(mpv_start_arg(-5), None);
        assert_eq!(mpv_start_arg(20_000), Some("--start=20.000".into()));
        assert_eq!(mpv_start_arg(12_345), Some("--start=12.345".into()));
    }

    /// R3（点播 P2a）：`play_open.headers` 校验——非法整次拒绝、错误文本不回显 value。
    #[test]
    fn play_open_headers_reject_invalid_without_echoing_values() {
        // 缺省 / null → 空（与改造前行为一致）
        assert!(parse_play_headers(&json!({})).unwrap().is_empty());
        assert!(parse_play_headers(&json!({ "headers": null })).unwrap().is_empty());
        // 合法：按序保留（名字大小写保留）
        let ok = parse_play_headers(&json!({
            "headers": [["User-Agent", "FluxHub/0.7"], ["Referer", "https://tracker.example/list.m3u8"]]
        }))
        .unwrap();
        assert_eq!(
            ok,
            vec![
                ("User-Agent".to_string(), "FluxHub/0.7".to_string()),
                (
                    "Referer".to_string(),
                    "https://tracker.example/list.m3u8".to_string()
                )
            ]
        );
        // 上限：16 条过、17 条拒
        let n = |k: usize| -> Value {
            json!({ "headers": (0..k).map(|i| json!([format!("X-H{i}"), "v"])).collect::<Vec<_>>() })
        };
        assert_eq!(parse_play_headers(&n(16)).unwrap().len(), 16);
        let err = parse_play_headers(&n(17)).unwrap_err();
        assert!(err.contains("上限") && err.contains("17"), "{err}");

        // 非数组 / 元素形状不对
        assert!(parse_play_headers(&json!({ "headers": "User-Agent: x" })).is_err());
        assert!(parse_play_headers(&json!({ "headers": [["X-A"]] })).is_err());
        assert!(parse_play_headers(&json!({ "headers": [["X-A", 1]] })).is_err());

        // name 非空且仅 [A-Za-z0-9-]
        for bad in ["", "X A", "X:A", "X\r\nA", "头部"] {
            let e = parse_play_headers(&json!({ "headers": [[bad, "v"]] })).unwrap_err();
            assert!(e.contains("headers[0].name"), "bad name={bad:?}: {e}");
        }
        // value 禁 CR / LF / 逗号 / NUL，且错误文本不回显 value
        let secret = "Bearer SECRET-TOKEN-123";
        for bad_val in [
            format!("{secret}\r"),
            format!("{secret}\n"),
            format!("{secret}\r\nX-Evil: 1"),
            format!("{secret},x"),
            format!("{secret}\u{0}"),
        ] {
            let e = parse_play_headers(&json!({ "headers": [["Authorization", bad_val]] }))
                .unwrap_err();
            assert!(e.contains("headers[0].value"), "{e}");
            assert!(!e.contains(secret), "错误文本不得回显 value：{e}");
        }

        // 合法 + 非法混合：整次拒绝（不截断保留合法的那条）
        let mixed = json!({ "headers": [["User-Agent", "ok"], ["Bad Name", "v"]] });
        assert!(parse_play_headers(&mixed).is_err(), "任一非法整次拒绝");
    }

    /// R3：请求头 → mpv argv——UA 走 `--user-agent` 覆盖默认；其余合并成单个 `--http-header-fields`、独立 argv。
    #[test]
    fn mpv_header_args_override_ua_and_join_single_argv() {
        assert!(mpv_header_args(&[]).is_empty(), "无请求头时不加参数");
        let headers = vec![
            ("user-agent".to_string(), "FluxHubVod/1.0".to_string()),
            (
                "Referer".to_string(),
                "https://tracker.example/".to_string(),
            ),
            ("X-Token".to_string(), "abc".to_string()),
        ];
        let args = mpv_header_args(&headers);
        assert!(
            args.contains(&"--user-agent=FluxHubVod/1.0".to_string()),
            "{args:?}"
        );
        let hf: Vec<&String> = args
            .iter()
            .filter(|a| a.starts_with("--http-header-fields="))
            .collect();
        assert_eq!(hf.len(), 1, "其余头合并成单个 argv：{args:?}");
        assert_eq!(
            hf[0],
            "--http-header-fields=Referer: https://tracker.example/,X-Token: abc"
        );
        assert!(
            !hf[0].to_ascii_lowercase().contains("user-agent"),
            "UA 不重复塞进 header-fields：{args:?}"
        );

        // 按真实拼参方式（独立 argv、位于 `--` 之前）走一遍 Command
        let mut cmd = Command::new("mpv");
        cmd.args(&args).arg("--").arg("http://h/movie/u/p/1.mkv");
        let argv: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let sep = argv.iter().position(|a| a == "--").expect("--");
        let hf_pos = argv
            .iter()
            .position(|a| a == hf[0].as_str())
            .expect("header-fields argv");
        assert!(hf_pos < sep, "请求头参数必须在 `--` 之前");

        // 只给 UA 时不产生空 header-fields；只给非 UA 时不产生 --user-agent
        assert_eq!(
            mpv_header_args(&[("User-Agent".into(), "UA/1".into())]),
            vec!["--user-agent=UA/1".to_string()]
        );
        assert_eq!(
            mpv_header_args(&[("Referer".into(), "https://r/".into())]),
            vec!["--http-header-fields=Referer: https://r/".to_string()]
        );
    }

    /// R3 接线：内嵌与外置两条 mpv 启动路径都要把 header_args 交给 cmd，且 play_open 确实执行校验。
    #[test]
    fn both_mpv_launch_paths_pass_header_args() {
        let src = include_str!("player.rs");
        let body = &src[..src.rfind("#[cfg(test)]").expect("cfg(test) module not found")];
        let n = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .filter(|l| l.contains("cmd.args(&header_args)") || l.contains("cmd.args(header_args)"))
            .count();
        assert!(
            n >= 2,
            "内嵌 start_mpv 与外置启动各要有一处 args(header_args)（实际 {n} 处）"
        );
        assert!(
            body.contains("parse_play_headers(args)?"),
            "play_open 必须调用 parse_play_headers"
        );
    }

    #[test]
    fn play_cancel_invalidates_active_generation() {
        let watch = PlayWatch::begin();
        assert!(!watch.cancelled(), "刚开始的起播不是取消态");
        assert!(!play_cancelled(), "本线程正在起播且未取消");
        let _ = cancel_play();
        assert!(watch.cancelled(), "取消后代次失效");
        assert!(play_cancelled());
        drop(watch);
        // 离开带令牌的流程后不读全局代次：后续普通命令不会被误取消。
        assert!(!play_cancelled());
        let next = PlayWatch::begin();
        assert!(!next.cancelled(), "新起播是新的有效代次");
        drop(next);
    }

    #[test]
    fn relay_event_fields_only_request_http_when_enabled() {
        assert!(
            !relay_event_fields("C:\\local\\a.mp4", true).0,
            "本地文件不请求中继"
        );
        assert!(
            !relay_event_fields("http://example.com/a.m3u8", false).0,
            "开关关闭不请求中继"
        );
        assert!(
            relay_event_fields("https://example.com/a.m3u8", true).0,
            "http(s) + 开关开才请求"
        );
        assert_eq!(
            relay_event_fields("C:////local////a.mp4", true).2,
            None,
            "未请求中继不带失败原因"
        );
        assert_eq!(
            relay_ffmpeg_hint(false, false),
            None,
            "未请求时不探测 ffmpeg"
        );
    }

    #[test]
    fn embedded_start_claim_is_exclusive_and_releases_on_drop() {
        let first = StartClaim::claim().expect("空闲槽位可以占位");
        let token = first.token;
        assert!(is_open(), "Starting 也算占用槽位");
        assert!(StartClaim::claim().is_err(), "起播中拒绝并发 play_open");
        drop(first);
        assert!(!is_open(), "Drop 必须释放回 Idle");
        let mut second = StartClaim::claim().expect("释放后可再次占位");
        assert_ne!(second.token, token, "每次起播令牌递增");
        second.disarm();
        if let Ok(mut slot) = PLAYER.lock() {
            *slot = Slot::Idle;
        }
    }

    #[test]
    fn video_hidden_is_noop_without_active_player() {
        // 未在播（Idle / Starting）时既不能报错、也不能当作已生效：页面在关播瞬间可能还补发一次复位。
        assert!(!set_video_hidden(true));
        assert!(!set_video_hidden(false));
    }

    #[test]
    fn underrun_edge_fires_once_per_rise() {
        let mut e = UnderrunEdge::default();
        assert!(e.observe(true), "第一次欠载是上升沿");
        assert!(!e.observe(true), "持续欠载不重复计次");
        assert!(!e.observe(false), "恢复不是上升沿");
        assert!(e.observe(true), "再次欠载才是新上升沿");
    }

    #[test]
    fn underrun_edge_reset_catches_next_line_first_underrun() {
        let mut e = UnderrunEdge::default();
        assert!(e.observe(true), "旧线路停在欠载状态");
        // 切集/重连：同一 mpv 进程 loadfile，file-loaded 复位边沿基准。
        e.reset();
        assert!(
            e.observe(true),
            "新线路虽然在旧线路之后仍是 true，复位后必须算作独立的一次欠载"
        );
        assert!(!e.observe(true), "新线路内持续欠载仍只算一次");
    }

    #[test]
    fn mpv_network_options_cover_buffer_and_timeout() {
        // R62：HTTP(S) 网络流沿用满档缓冲；实时流与本地文件不再共用同一组参数。
        let args_for = |source: Option<&str>| -> Vec<String> {
            let mut cmd = Command::new("mpv");
            push_mpv_network_options(&mut cmd, source);
            cmd.get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        };
        let http = args_for(Some("http://example.com/live.m3u8"));
        for expected in [
            "--cache=yes",
            "--demuxer-readahead-secs=15",
            "--demuxer-max-bytes=128MiB",
            "--demuxer-max-back-bytes=128MiB",
            "--audio-buffer=0.4",
            "--network-timeout=15",
        ] {
            assert!(http.iter().any(|arg| arg == expected), "missing {expected}");
        }
        let live = args_for(Some("RTMP://example.com/live/stream"));
        for expected in [
            "--cache=yes",
            "--demuxer-readahead-secs=5",
            "--demuxer-max-bytes=32MiB",
            "--audio-buffer=0.4",
            "--network-timeout=10",
        ] {
            assert!(live.iter().any(|arg| arg == expected), "missing {expected}");
        }
        assert!(
            !live.iter().any(|arg| arg == "--demuxer-readahead-secs=15"),
            "实时流不应套 HTTP 满档缓冲"
        );
        assert!(args_for(Some(r"D:\media\sample.mp4")).is_empty(), "本地文件保持 mpv 默认");
        assert!(args_for(Some("file:///D:/media/sample.mp4")).is_empty(), "file:// 同样不套网络参数");
        assert!(args_for(None).is_empty(), "未知源不猜档位");
        assert_eq!(cache_tier_for(Some("https://a/b")), Some(CacheTier::Http));
        assert_eq!(cache_tier_for(Some("rtsp://10.0.0.1/x")), Some(CacheTier::Live));
        assert_eq!(cache_tier_for(Some("udp://239.0.0.1:1234")), Some(CacheTier::Live));
        assert_eq!(cache_tier_for(None), None);
    }

    #[test]
    fn pointer_wake_is_throttled_for_video_area_moves() {
        assert!(pointer_wake_due(None, 100), "第一次移动一定唤醒");
        assert!(!pointer_wake_due(Some(100), 179), "间隔不足不重复发");
        assert!(pointer_wake_due(Some(100), 180), "达到最小间隔才再发");
        assert!(pointer_wake_due(Some(100), 500));
    }

    #[test]
    fn playable_source_accepts_urls_and_existing_files() {
        assert!(is_playable_source("http://example.com/a.m3u8"));
        assert!(is_playable_source("rtsp://10.0.0.1/live"));
        assert!(!is_playable_source(""));
        assert!(!is_playable_source(r"Z:\definitely\missing\file.mp4"));
    }

    #[test]
    fn ipc_pipe_name_is_a_named_pipe_path() {
        let name = ipc_pipe_name();
        assert!(name.starts_with(r"\\.\pipe\fluxhub-mpv-"));
    }

    #[test]
    fn snapshot_json_matches_frontend_contract() {
        let s = Snapshot {
            position_ms: 1500,
            duration_ms: 9000,
            paused: true,
            volume: 80,
            muted: false,
            eof: false,
            hwdec: Some("d3d11va".into()),
            vo: Some("gpu".into()),
            dropped: 2,
            tracks: vec![TrackInfo {
                kind: "audio".into(),
                id: 1,
                lang: "zh".into(),
                title: "中文".into(),
                selected: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let v = s.to_json();
        for key in [
            "position_ms",
            "duration_ms",
            "paused",
            "volume",
            "muted",
            "eof",
            "hwdec",
            "vo",
            "dropped",
            "tracks",
            "speed",
            "stream",
        ] {
            assert!(v.get(key).is_some(), "missing {key}");
        }
        assert_eq!(v["tracks"][0]["kind"], "audio");
        let stream = json!({ "width": 1920, "height": 1080, "fps": 29.97, "cache_seconds": 1.5 });
        assert_eq!(stream["width"], 1920);
        assert_eq!(Snapshot::default().speed, 0.0, "未上报倍速为 0，前端按 1× 显示");
    }

    #[test]
    fn single_click_waits_for_double_click_window_then_toggles() {
        let mut g = PointerGate::default();
        assert!(
            g.click(1000, 50, 50).is_empty(),
            "第一击先挂起，不立刻切暂停"
        );
        assert_eq!(g.deadline_ms(), Some(1000 + DOUBLE_CLICK_WINDOW_MS));
        assert_eq!(g.take_expired(1299), None, "双击窗未到不兑现");
        assert_eq!(g.take_expired(1300), Some(PointerAction::Toggle));
        assert_eq!(g.take_expired(1500), None, "只能兑现一次");
        assert_eq!(g.deadline_ms(), None);
    }

    #[test]
    fn double_click_within_window_toggles_fullscreen_only() {
        let mut g = PointerGate::default();
        assert!(g.click(1000, 50, 50).is_empty());
        assert_eq!(g.click(1200, 54, 53), vec![PointerAction::Fullscreen]);
        assert_eq!(g.deadline_ms(), None, "双击后不再有待兑现的单击");
    }

    #[test]
    fn far_apart_clicks_are_two_singles() {
        let mut g = PointerGate::default();
        assert!(g.click(1000, 10, 10).is_empty());
        // 时间在窗内但位置差 40px > 12px：上一击立刻兑现，新一击挂起
        assert_eq!(g.click(1100, 50, 10), vec![PointerAction::Toggle]);
        assert_eq!(g.deadline_ms(), Some(1100 + DOUBLE_CLICK_WINDOW_MS));
    }

    #[test]
    fn click_after_window_is_two_singles() {
        let mut g = PointerGate::default();
        assert!(g.click(1000, 10, 10).is_empty());
        assert_eq!(g.click(1400, 10, 10), vec![PointerAction::Toggle]);
        assert_eq!(g.take_expired(1700), Some(PointerAction::Toggle));
    }

    #[test]
    fn wheel_steps_volume_by_five_percent() {
        let mut g = PointerGate::default();
        assert_eq!(g.wheel(120, 0), Some(PointerAction::VolumeBy(5)));
        assert_eq!(
            g.wheel(-120, 500),
            Some(PointerAction::VolumeBy(-5)),
            "隔 500ms 的单格滚轮也要出步"
        );
        assert_eq!(g.wheel(-120, 1000), Some(PointerAction::VolumeBy(-5)));
        assert_eq!(g.wheel(60, 2000), None, "不足一格不出步");
    }

    /// 退出路径死锁修复（RunEvent::Exit）：`EXITING` 默认 false；泵线程 `destroy_child`
    /// 受它守卫；`shutdown_from_app` 先置位再 `shutdown(app)`。先截掉 `#[cfg(test)]`
    /// 之后再做源码匹配，避免字面量自证。
    #[test]
    fn exiting_guard_skips_destroy_window_only_on_app_exit() {
        let src = include_str!("player.rs");
        let body = &src[..src.rfind("#[cfg(test)]").expect("cfg(test) module not found")];
        assert!(
            body.contains("static EXITING: AtomicBool = AtomicBool::new(false);"),
            "EXITING 必须是默认 false 的原子开关"
        );
        // 泵线程末尾：守卫必须包住 win::destroy_child(hwnd)
        let lines: Vec<&str> = body.lines().collect();
        let guard_at = lines
            .iter()
            .position(|l| l.trim() == "if !EXITING.load(Ordering::SeqCst) {")
            .expect("泵线程末尾缺少 if !EXITING.load(Ordering::SeqCst) { 守卫");
        let guarded: Vec<&str> = lines[guard_at + 1..]
            .iter()
            .take_while(|l| l.trim() != "}")
            .map(|l| l.trim())
            .collect();
        assert!(
            guarded.contains(&"win::destroy_child(hwnd);"),
            "win::destroy_child(hwnd) 必须被 !EXITING 守卫包住，实际块体：{guarded:?}"
        );
        // 退出回调：必须先 EXITING.store(true) 再 shutdown(app)
        let fn_at = body
            .find("pub fn shutdown_from_app(app: &AppHandle) {")
            .expect("缺少 shutdown_from_app");
        let rest = &body[fn_at..];
        let fn_body = &rest[..rest.find("\n}").expect("shutdown_from_app 未闭合")];
        let store_at = fn_body
            .find("EXITING.store(true, Ordering::SeqCst);")
            .expect("shutdown_from_app 必须置位 EXITING（SeqCst）");
        let shutdown_at = fn_body
            .find("shutdown(app);")
            .expect("shutdown_from_app 必须调用 shutdown(app)");
        assert!(
            store_at < shutdown_at,
            "EXITING.store(true) 必须在 shutdown(app) 之前，否则泵线程仍跨线程 DestroyWindow"
        );
        // 运行时口径：默认未退出（stop / 切台等正常路径不置位）
        assert!(
            !EXITING.load(Ordering::SeqCst),
            "非退出路径 EXITING 默认必须为 false"
        );
    }
}
