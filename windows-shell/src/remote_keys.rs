//! Windows 全局低级键盘钩子（WH_KEYBOARD_LL）：媒体/音量/浏览器键 + 语音键 Win+H。
//!
//! 为什么需要它：在 Windows 上 `VK_VOLUME_*`、`VK_MEDIA_*`、`VK_BROWSER_*` 由系统外壳
//! 直接吃掉，WebView2 页面收不到 `keydown`；G23 Pro 的媒体/系统键（2.4G 与 BLE 的
//! 用户控制集合）全被系统翻成标准 VK 后再进 Raw Input（hDevice=0），Raw Input 层
//! 分辨不出设备，只有在低级钩子里按 VK 拦截才可靠。
//!
//! 语音键（Win+H）的难点：G23 Pro 的语音键是「LWin 点按 + 孤立 H」，Windows 自己
//! 注册了 Win+H 语音输入热键，H 的 down 会被热键吞掉（Raw Input 只见 H up）。这里
//! 的做法：
//! - 前台时把物理 LWin **按下**先吞掉，暂不发给系统；
//! - 宽限窗口（默认 140ms，可用 `FLUXHUB_WIN_TAP_GRACE_MS` 配到 140–250ms）内等来 H → 整组 Win+H 吃掉，发 `Voice` 按下；H 抬起发 `Voice` 抬起；
//! - 没等来 H（普通 Win 点按 / Win+Tab/D/E/X）→ 用 SendInput 把「Win 按下」补发，
//!   组合键的伴随键整组吞掉后与 Win 一起按顺序注入（分两次注入会乱序，组合失效）；
//! - Win 长按超过 500ms 还没等到伴随键 → 直接补发 Win 按下。
//!
//! 仅当本程序窗口在前台（[`own_window_is_foreground`]）时接管按键：
//! - 前台：媒体/音量/浏览器键 + 语音键 Win+H 全部归 FluxHub；
//! - 后台（焦点在其他任何软件）：钩子回调直接放行，**不吞任何键**——遥控器语音键的 Win+H
//!   原样交给系统，仍弹微软语音输入 / Windows 输入体验；FluxHub 不响应也不显示胶囊。
//!
//! P0-4 自愈（钩子线程自带 100ms `SetTimer` housekeeping）：
//! - `voice_held` / `win_up_swallow` / `win_down` 在非前台时用 `GetAsyncKeyState` 校验物理键：
//!   前台吞键不会更新异步键态（采样不可信），所以非前台采样到「物理已抬」即复位并补发 `Voice up`，
//!   前台只靠时长兜底（`VOICE_HEAL_MAX_HOLD_MS` / `WIN_SWALLOW_MAX_MS`）；
//! - `win_replayed`（已向系统补发 Win down）/ `combo_key` / `pending_tap` 丢抬起或延时线程失效时按上限补发抬起/点按；
//! - 钩子安装失败每 2s 重试；不在运行中周期性卸载重装（避免重装窗口漏掉 Win+H 首键，被 Windows 听写接管）；
//! - `WIN_TAP_GRACE_MS` 可经环境变量 `FLUXHUB_WIN_TAP_GRACE_MS` 覆盖（钳制在 140–250ms）。
//!
//! 后台一律放行（不拦截任何键）：Win+H 与其他按键都归系统 / 前台普通软件。
//!
//! 前台静默（Tauri 2 键盘 Raw Input）与修复（2026-12-26 实键复现）：
//! Windows 未公开规则——前台窗口所属进程登记了键盘 Raw Input、且其低级键盘钩子在链头时，
//! 系统跳过整条 `WH_KEYBOARD_LL` 链（其它进程的钩子同样收不到）。Tauri 2 的 tao 在事件循环
//! 创建时把鼠标与键盘一起登记了 Raw Input（`RIDEV_DEVNOTIFY`），所以 FluxHub 窗口在前台时
//! 真实遥控器按键到不了钩子、Win+H 直通系统弹微软听写（`SendInput` 测试只有带别的钩子时才
//! 能收到，是假象）。修复两步：
//! 1. [`release_raw_keyboard`]：setup 时 `RIDEV_REMOVE` 撤销本进程的键盘 Raw Input 登记
//!    （只撤 0x01/0x06 键盘集合，鼠标 Raw Input / G23 飞鼠不受影响）——去掉「被跳过」的条件；
//! 2. [`rearm_hook`] / [`maintain_foreground_delivery`]：本进程重新成为前台时**先装新钩子、
//!    再摘旧钩子**重挂一次，重新武装整条链的投递（hex#1910 做法，留作保险）。

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::AppHandle;

use crate::input_common::{emit_key, emit_key_with, own_window_is_foreground};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_H, VK_LWIN,
};
use windows_sys::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_REMOVE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
    SetTimer, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

static APP: OnceLock<AppHandle> = OnceLock::new();

/// 标记本进程注入的输入（只按 `dwExtraInfo` 识别自身重放键，见 [`is_own_injected`]）。
const INJECT_MARK: usize = 0x464C_5801;

/// 是否本进程注入的重放键（避免自己 `SendInput` 补发的抬起/点按/组合键再次进状态机）。
///
/// **不能**用 `LLKHF_INJECTED` 一刀切：真机抓包（`verify-0.6.96/voice-bg/keys-before.txt`）遥控器语音键
/// 的 LWin 是 `vk=0x5B scan=0x5B flags=0x1 extra=0`，紧跟物理 H（`vk=0x48 flags=0x0`）。
/// 注意 `flags=0x1` 是 `LLKHF_EXTENDED`（LWin 本就是扩展键）而非注入位（`LLKHF_INJECTED=0x10`）；
/// 但无论事件带不带注入位，只按 `dwExtraInfo` 识别自身重放键，其他来源一律当真实按键处理，
/// 保证遥控器语音键的 Win+H 在任何焦点下都按归属门（前台才接管）。
fn is_own_injected(extra_info: usize) -> bool {
    extra_info == INJECT_MARK
}
/// Win 点按后等语音键 H 的宽限窗口默认值（ms）：抓包实测 LWin up → H up 只差 1ms。
/// P0-4 起可经环境变量 [`WIN_GRACE_ENV`] 覆盖，钳制在 [`WIN_TAP_GRACE_MIN_MS`, `WIN_TAP_GRACE_MAX_MS`]。
pub const WIN_TAP_GRACE_DEFAULT_MS: u64 = 140;
pub const WIN_TAP_GRACE_MIN_MS: u64 = 140;
pub const WIN_TAP_GRACE_MAX_MS: u64 = 250;
pub const WIN_GRACE_ENV: &str = "FLUXHUB_WIN_TAP_GRACE_MS";
/// Win 长按无伴随键时补发 Win down 的阈值。
const WIN_HOLD_MS: u64 = 500;

/// P0-4 自愈：housekeeping 轮询周期（ms）。设计稿「200ms 内复位」，取 100ms 保证最坏 ≤200ms。
const HOOK_HEAL_POLL_MS: u32 = 100;
/// `voice_held` 在前台（异步键态不可信）时的兜底上限：超过即强制复位并补发 `Voice up`。
/// P0-A：与壳侧语音会话墙钟上限（`asr::VOICE_MAX_HOLD_MS` = 20s）对齐——按住到点后录音
/// 已由看门狗自动收尾，残留的 `voice_held` 不该再多挂 10s 才复位。
const VOICE_HEAL_MAX_HOLD_MS: u64 = 20_000;
/// `win_up_swallow` / `win_down` 这类瞬时状态的最长存活：超过即强制清除，避免永久吞 Win。
const WIN_SWALLOW_MAX_MS: u64 = 2_000;
/// `win_replayed`（已补发 Win down）与 `combo_key`（已注入伴随键 down）的兜底上限：超过补发抬起。
const WIN_REPLAY_MAX_MS: u64 = 10_000;
/// `pending_tap` 兜底上限：正常 140ms 延时线程处理，超过即补发 Win 点按。
const PENDING_TAP_MAX_MS: u64 = 2_000;
/// 钩子未装上后的重试间隔。
const HOOK_RETRY_MS: u64 = 2_000;
/// 钩子失败日志的节流间隔。
const HOOK_FAIL_LOG_GAP_MS: u64 = 30_000;

/// 解析 `FLUXHUB_WIN_TAP_GRACE_MS`：缺失/非法回落默认 140ms，越界钳到 [140, 250]。
pub fn parse_grace_ms(raw: Option<&str>) -> u64 {
    match raw.map(|s| s.trim().parse::<u64>()) {
        Some(Ok(v)) => v.clamp(WIN_TAP_GRACE_MIN_MS, WIN_TAP_GRACE_MAX_MS),
        _ => WIN_TAP_GRACE_DEFAULT_MS,
    }
}

/// 生效的 Win 点按宽限（进程内只读一次环境变量，热路径走缓存）。
pub fn win_tap_grace_ms() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| parse_grace_ms(std::env::var(WIN_GRACE_ENV).ok().as_deref()))
}

/// P0-3/P0-7：语音键手势阈值（单源在钩子侧，前端不自建阈值）。
/// H 按下到抬起 ≥ 150ms 判 hold（按住说话），否则判 tap（松手后由壳侧 VAD 自动收尾）。
/// 依据：G23 Pro 固件对语音键只报「LWin 点按 + 孤立 H」，LWin up → H up 实测仅差 1ms；
/// 若固件按住时也不延长 H 的按住时长，所有按压都会落进 tap 路径，由 VAD 兜底完成。
/// 值取 150ms：位于人手有意按住（通常 ≥300ms）与误触/固件瞬时拍（≈1ms）之间。
pub const VOICE_HOLD_MIN_MS: u64 = 150;

/// 按住时长 → 语义手势（`remote:key` 的 `mode` 字段与日志同源）。
fn classify_voice_gesture(held_ms: u64) -> &'static str {
    if held_ms >= VOICE_HOLD_MIN_MS {
        "hold"
    } else {
        "tap"
    }
}

/// 按键归属门：**只有本程序前台（焦点在 FluxHub）才拦截任何遥控键**；其他软件前台一律放行，
/// 遥控器语音键的 Win+H 原样进系统触发微软语音输入，FluxHub 不响应也不显示胶囊。
pub fn takes_foreground_keys(foreground: bool) -> bool {
    foreground
}

/// Voice up 附带的手势字段：`mode` + `heldMs`（P0-7 抓包也读同一份计时）。
fn voice_up_payload(held_ms: u64) -> serde_json::Value {
    serde_json::json!({ "mode": classify_voice_gesture(held_ms), "heldMs": held_ms })
}

/// 虚拟键码 → DOM `KeyboardEvent.key`（与 `shell/remote.rs::resolve` 同一套名字）。
fn dom_key(vk: u32) -> Option<&'static str> {
    match vk {
        0xAF => Some("AudioVolumeUp"),
        0xAE => Some("AudioVolumeDown"),
        0xAD => Some("AudioVolumeMute"),
        0xB3 => Some("MediaPlayPause"),
        0xB0 => Some("MediaTrackNext"),
        0xB1 => Some("MediaTrackPrevious"),
        0xA6 => Some("BrowserBack"),
        0xAC => Some("BrowserHome"),
        _ => None,
    }
}

/// 注入一组按键（按数组顺序进入系统输入流）。
fn inject(events: &[(u16, bool)]) {
    let inputs: Vec<INPUT> = events
        .iter()
        .map(|&(vk, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk as VIRTUAL_KEY,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: INJECT_MARK,
                },
            },
        })
        .collect();
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

/// 钩子线程私有的组合键状态机（只在 hook_proc 里访问）。
#[derive(Default)]
struct HookState {
    /// 已吞掉物理 LWin 按下，尚未决定去向。
    win_down: bool,
    /// 已向系统补发 Win 按下（注入），等待真实抬起。
    win_replayed: bool,
    /// 已吞掉物理 LWin 抬起，等待 140ms 看是否有 H 跟进。
    pending_tap: bool,
    /// 语音组合进行中（H 已吞、等 H 抬起）。
    voice_held: bool,
    /// 语音键手势计时（P0-3/P0-7）：H 按下时刻、H 自动重复次数、LWin down 时刻。
    voice_down_at: Option<Instant>,
    voice_repeats: u32,
    voice_lwin_to_h_ms: u64,
    win_down_at: Option<Instant>,
    /// 语音组合消耗了 LWin 按下，其真实抬起要静默吞掉。
    win_up_swallow: bool,
    /// `win_up_swallow` 置位时刻（P0-4 自愈）。
    win_up_swallow_at: Option<Instant>,
    /// `win_replayed` 置位时刻（P0-4 自愈）。
    win_replayed_at: Option<Instant>,
    /// `pending_tap` 置位时刻（P0-4 自愈）。
    pending_tap_at: Option<Instant>,
    /// 组合键：伴随键 VK（0 = 无），它的按下/抬起都被吞掉并注入。
    combo_key: u16,
    /// `combo_key` 置位时刻（P0-4 自愈）。
    combo_at: Option<Instant>,
    /// 代次：任何状态变化 +1，令在途的延时判定作废。
    gen: u64,
}

static STATE: OnceLock<Mutex<HookState>> = OnceLock::new();

fn state() -> &'static Mutex<HookState> {
    STATE.get_or_init(|| Mutex::new(HookState::default()))
}

/// P0-4：housekeeping 采样到的物理键状态（`GetAsyncKeyState` 高位）。
///
/// 注意：被本钩子吞掉的键不会更新异步键态（前台按住 H / LWin 时这里恒为「抬起」），
/// 所以采样只在**非前台**（事件已放行给系统）时可信——由 [`heal_step`] 的 `foreground` 门控。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PhysKeys {
    pub h_down: bool,
    pub lwin_down: bool,
}

/// 自愈副作用：由 housekeeping 线程在锁外执行（补发 `Voice up` / 补发抬起 / 补发 Win 点按）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealAction {
    /// 语音组合丢了 H up：补发 `Voice up`（带手势 payload，另附 `healed:true`）。
    VoiceUp { held_ms: u64, reason: &'static str },
    /// `win_replayed` 超时：系统里 Win 还按着，补发 LWin up。
    InjectLwinUp,
    /// 组合键伴随键超时：补发伴随键 up（必要时连同 LWin up）。
    InjectComboUp { vk: u16, lwin_up: bool },
    /// `pending_tap` 超时：补发一次 Win 点按（LWin down + up）。
    InjectWinTap,
}

/// P0-4 自愈判定（纯函数，便于拨钟单测）：检查各在途状态是否需要强制复位。
///
/// - 非前台时 `phys` 可信：「物理键已抬」而状态未复位 → 立即复位；前台吞键导致采样不可信 → 只靠时长上限；
/// - `voice_held` 复位→补发 `Voice up`；`win_replayed`/`combo_key` 超时→补发抬起；`pending_tap` 超时→补发点按；
/// - 只改状态并返回待执行动作，副作用（emit/inject/日志）留给调用方在锁外做。
fn heal_step(
    st: &mut HookState,
    phys: PhysKeys,
    foreground: bool,
    now: Instant,
) -> Vec<HealAction> {
    let mut acts = Vec::new();
    let trust_async = !foreground;
    let age = |t: Option<Instant>| -> Option<u64> {
        t.map(|x| now.saturating_duration_since(x).as_millis() as u64)
    };

    // 1) 语音组合：H 按下已吞、H 抬起丢失 → 强制复位并补发 Voice up。
    if st.voice_held {
        let held_ms = age(st.voice_down_at).unwrap_or(0);
        // `held_ms >= 1` 排除「采样刚结束就来了新按下」的竞态（下一拍 100ms 后再判）。
        let h_released = trust_async && !phys.h_down && held_ms >= 1;
        let over_cap = held_ms >= VOICE_HEAL_MAX_HOLD_MS;
        if h_released || over_cap {
            let reason = if h_released { "h-released" } else { "max-hold" };
            st.voice_held = false;
            st.voice_down_at = None;
            st.voice_repeats = 0;
            st.voice_lwin_to_h_ms = 0;
            st.gen += 1;
            acts.push(HealAction::VoiceUp { held_ms, reason });
        }
    }

    // 2) 本该被静默吞掉的 LWin 抬起丢失：复位，避免下次 Win 按下被当残留吞掉。
    if st.win_up_swallow {
        let stale = age(st.win_up_swallow_at).unwrap_or(u64::MAX) >= WIN_SWALLOW_MAX_MS;
        if (trust_async && !phys.lwin_down) || stale {
            st.win_up_swallow = false;
            st.win_up_swallow_at = None;
            st.gen += 1;
        }
    }

    // 3) 吞掉了 LWin 按下却丢了它的抬起（未进语音/组合分支）：复位，别再当自动重复吞键。
    if st.win_down {
        let stale = age(st.win_down_at).unwrap_or(u64::MAX) >= WIN_SWALLOW_MAX_MS;
        if (trust_async && !phys.lwin_down) || stale {
            st.win_down = false;
            st.win_down_at = None;
            st.gen += 1;
        }
    }

    // 4) 待定 Win 点按超时（140ms 延时线程被代次作废/丢失）：补发点按。
    if st.pending_tap {
        let stale = age(st.pending_tap_at).unwrap_or(u64::MAX) >= PENDING_TAP_MAX_MS;
        if stale {
            st.pending_tap = false;
            st.pending_tap_at = None;
            st.gen += 1;
            acts.push(HealAction::InjectWinTap);
        }
    }

    // 5) 组合键伴随键：按下已吞并注入，抬起丢失 → 补发伴随键（+Win）抬起。
    if st.combo_key != 0 {
        let stale = age(st.combo_at).unwrap_or(u64::MAX) >= WIN_REPLAY_MAX_MS;
        if stale {
            let vk = st.combo_key;
            let lwin_up = st.win_replayed;
            st.combo_key = 0;
            st.combo_at = None;
            st.win_replayed = false;
            st.win_replayed_at = None;
            st.gen += 1;
            acts.push(HealAction::InjectComboUp { vk, lwin_up });
        }
    }

    // 6) 已向系统补发 Win down（长按）但真实 LWin 抬起丢失 → 补发 LWin up。
    if st.win_replayed {
        let stale = age(st.win_replayed_at).unwrap_or(u64::MAX) >= WIN_REPLAY_MAX_MS;
        if stale {
            st.win_replayed = false;
            st.win_replayed_at = None;
            st.gen += 1;
            acts.push(HealAction::InjectLwinUp);
        }
    }

    acts
}

/// 延时判定：宽限期到了还没有 H 跟进，就补发一次 Win 点按（宽限可配，见 [`win_tap_grace_ms`]）。
fn schedule_tap_replay(gen: u64) {
    let grace = win_tap_grace_ms();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(grace));
        let mut st = match state().lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if st.gen == gen && st.pending_tap && !st.voice_held && !st.win_replayed {
            st.pending_tap = false;
            st.pending_tap_at = None;
            st.gen += 1;
            drop(st);
            inject(&[(VK_LWIN, false), (VK_LWIN, true)]);
        }
    });
}

/// 延时判定：Win 一直按着（没有伴随键也没有抬起）超过阈值 → 补发 Win 按下。
fn schedule_hold_replay(gen: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(WIN_HOLD_MS));
        let mut st = match state().lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if st.gen == gen && st.win_down && !st.voice_held && !st.win_replayed {
            st.win_down = false;
            st.win_down_at = None;
            st.win_replayed = true;
            st.win_replayed_at = Some(Instant::now());
            st.gen += 1;
            drop(st);
            inject(&[(VK_LWIN, false)]);
        }
    });
}

/// 处理一次真实键盘事件（仅在本程序前台时被调用）；返回 `Some(1)` 表示吞掉，`None` 表示放行。
fn handle_real(vk: u32, is_down: bool, key_up: bool) -> Option<LRESULT> {
    let mut st = match state().lock() {
        Ok(g) => g,
        Err(_) => return None,
    };
    const SWALLOW: Option<LRESULT> = Some(1);

    // ---- LWin ----
    if vk == VK_LWIN as u32 {
        if is_down {
            if st.win_down || st.win_replayed || st.voice_held || st.win_up_swallow {
                return SWALLOW; // 自动重复或残留状态
            }
            st.win_down = true;
            st.win_down_at = Some(Instant::now());
            // 上一拍 Win 点按还没等到宽限期满就被新按下接替：旧点按作废（代次自会令其延时判定失效）。
            st.pending_tap = false;
            st.pending_tap_at = None;
            st.gen += 1;
            let g = st.gen;
            drop(st);
            schedule_hold_replay(g);
            return SWALLOW;
        }
        if key_up {
            if st.win_up_swallow {
                // 语音组合已消耗 LWin 按下：抬起静默吞掉。
                st.win_up_swallow = false;
                st.win_up_swallow_at = None;
                return SWALLOW;
            }
            if st.win_replayed {
                // 系统里的 Win 按下是注入的：真实抬起换成注入抬起。
                st.win_replayed = false;
                st.win_replayed_at = None;
                st.gen += 1;
                drop(st);
                inject(&[(VK_LWIN, true)]);
                return SWALLOW;
            }
            if st.win_down {
                st.win_down = false;
                st.win_down_at = None;
                st.gen += 1;
                if st.voice_held {
                    // H 还按着，等它抬起即可。
                    return SWALLOW;
                }
                // 先压住，给语音键 H 留宽限窗口（默认 140ms，可配）；没有 H 再补发 Win 点按。
                st.pending_tap = true;
                st.pending_tap_at = Some(Instant::now());
                let g = st.gen;
                drop(st);
                schedule_tap_replay(g);
                return SWALLOW;
            }
        }
        return None;
    }

    // ---- H（语音组合的第二个键）----
    if vk == VK_H as u32 {
        if is_down {
            if st.voice_held {
                st.voice_repeats += 1; // 固件按住时是否发 H 自动重复（P0-7 抓包事实）
                return SWALLOW;
            }
            if (st.win_down || st.pending_tap) && !st.win_replayed {
                let at = Instant::now();
                // Win→H 间隔：Win 仍按着从按下算；已抬起（pending_tap）从抬起点算（遥控 BLE 顺序可能先抬 Win）。
                let lwin_to_h = if st.win_down {
                    st.win_down_at
                        .map(|t| at.saturating_duration_since(t).as_millis() as u64)
                        .unwrap_or(0)
                } else {
                    st.pending_tap_at
                        .map(|t| at.saturating_duration_since(t).as_millis() as u64)
                        .unwrap_or(0)
                };
                st.voice_held = true;
                st.voice_down_at = Some(at);
                st.voice_repeats = 0;
                st.voice_lwin_to_h_ms = lwin_to_h;
                st.win_down_at = None;
                st.pending_tap = false;
                st.pending_tap_at = None;
                if st.win_down {
                    st.win_down = false;
                    st.win_up_swallow = true;
                    st.win_up_swallow_at = Some(at);
                }
                st.gen += 1;
                drop(st);
                emit_key(APP.get(), "Voice", Some("down"));
                return SWALLOW;
            }
            return None;
        }
        if key_up && st.voice_held {
            let held_ms = st
                .voice_down_at
                .take()
                .map(|t| t.elapsed().as_millis() as u64)
                .unwrap_or(0);
            let repeats = st.voice_repeats;
            let lwin_to_h_ms = st.voice_lwin_to_h_ms;
            let mode = classify_voice_gesture(held_ms);
            // P0-7：真机按压后从 boot.log 读这一行即可核对阈值与固件行为（scripts/voice-gesture-report.mjs）。
            fluxhub::elog!(
                "[remote-keys] voice_gesture mode={mode} heldMs={held_ms} repeats={repeats} lwinToHMs={lwin_to_h_ms}"
            );
            st.voice_held = false;
            st.voice_repeats = 0;
            st.voice_lwin_to_h_ms = 0;
            st.gen += 1;
            drop(st);
            emit_key_with(APP.get(), "Voice", Some("up"), voice_up_payload(held_ms));
            return SWALLOW;
        }
        // Win 组合的 H（非语音路径）抬起：注入抬起替身并收尾组合状态。
        if key_up && st.combo_key == vk as u16 {
            st.combo_key = 0;
            st.combo_at = None;
            st.gen += 1;
            drop(st);
            inject(&[(vk as u16, true)]);
            return SWALLOW;
        }
        return None;
    }

    // ---- 其他键（媒体/浏览器键 + Win 组合的伴随键）----
    if is_down {
        if let Some(key) = dom_key(vk) {
            drop(st);
            emit_key(APP.get(), key, None);
            return SWALLOW;
        }
        // Win 还待定 → 这是 Win 组合：整组吞掉后「Win down + 键 down」一起注入。
        if st.win_down || st.pending_tap {
            let now = Instant::now();
            st.win_down = false;
            st.win_down_at = None;
            st.pending_tap = false;
            st.pending_tap_at = None;
            st.win_replayed = true;
            st.win_replayed_at = Some(now);
            st.combo_key = vk as u16;
            st.combo_at = Some(now);
            st.gen += 1;
            drop(st);
            inject(&[(VK_LWIN, false), (vk as u16, false)]);
            return SWALLOW;
        }
        return None;
    }
    if key_up && st.combo_key != 0 && st.combo_key == vk as u16 {
        st.combo_key = 0;
        st.combo_at = None;
        let win_still_down = st.win_replayed;
        if win_still_down {
            st.win_replayed = false;
            st.win_replayed_at = None;
        }
        st.gen += 1;
        drop(st);
        let mut ev = vec![(vk as u16, true)];
        if win_still_down {
            ev.push((VK_LWIN, true));
        }
        inject(&ev);
        return SWALLOW;
    }
    None
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // code < 0：系统要求直接放行，不许碰。
    if code >= 0 && lparam != 0 {
        let info = &*(lparam as *const KBDLLHOOKSTRUCT);
        // 只跳过本进程注入的重放键；遥控器驱动注入的 LWin（LLKHF_INJECTED + extra=0）必须照常处理。
        if !is_own_injected(info.dwExtraInfo) {
            let foreground = own_window_is_foreground();
            // 只有焦点在 FluxHub 才接管；其他软件前台一律放行（Win+H 归微软语音输入）。
            if takes_foreground_keys(foreground) {
                let vk = info.vkCode;
                let msg = wparam as u32;
                let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
                let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
                if let Some(r) = handle_real(vk, is_down, is_up) {
                    return r;
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

/// 单调时钟（ms，自进程内首次调用起）——用于钩子重注册/失败日志节流。
fn mono_ms() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// 当前钩子句柄（0 = 未装上）；只在钩子线程读写。
static HOOK: AtomicIsize = AtomicIsize::new(0);
static HOOK_FAILING: AtomicBool = AtomicBool::new(false);
static LAST_HOOK_TRY_MS: AtomicU64 = AtomicU64::new(0);
static LAST_FAIL_LOG_MS: AtomicU64 = AtomicU64::new(0);
/// 低层钩子投递已为哪个前台窗口武装（0 = 未武装/非本进程前台）。
static ARMED_FG_HWND: AtomicIsize = AtomicIsize::new(0);
/// 前台重挂成功日志只写一次（避免每次点回主窗都刷 boot.log）。
static REARM_LOGGED: AtomicBool = AtomicBool::new(false);

/// 前台归属观察 → 是否需要重挂钩子（纯函数，便于单测）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FgArm {
    /// 前台不是本进程（或句柄无效）：清武装标记，放行交给系统。
    Leave,
    /// 同一前台窗口且已武装：无事可做。
    Hold,
    /// 本进程窗口刚成为前台：重挂钩子恢复投递。
    Rearm,
}

fn fg_arm_action(prev: isize, fg: isize, fg_own: bool) -> FgArm {
    if fg == 0 || !fg_own {
        FgArm::Leave
    } else if prev == fg {
        FgArm::Hold
    } else {
        FgArm::Rearm
    }
}

/// 前台切回本进程时重挂低级钩子（保险）：新装一只钩子即可重新武装整条 `WH_KEYBOARD_LL`
/// 链的投递（hex#1910 做法）。根因修复见 [`release_raw_keyboard`]：撤掉本进程键盘 Raw Input
/// 登记后系统不再跳过钩子链；这里仍保留一次重挂，防止其它路径把链弄哑。
/// **先装新钩子、再摘旧钩子**，中间不泵消息避免漏键。
unsafe fn rearm_hook() -> bool {
    let h = SetWindowsHookExW(
        WH_KEYBOARD_LL,
        Some(hook_proc),
        GetModuleHandleW(std::ptr::null()),
        0,
    );
    if h.is_null() {
        let err = std::io::Error::last_os_error();
        let now = mono_ms();
        let last = LAST_FAIL_LOG_MS.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= HOOK_FAIL_LOG_GAP_MS {
            LAST_FAIL_LOG_MS.store(now, Ordering::Relaxed);
            fluxhub::elog!("[remote-keys] 前台重挂键盘钩子失败 err={err}（保留旧钩子）");
        }
        return false;
    }
    let old = HOOK.swap(h as isize, Ordering::Relaxed);
    if old != 0 {
        UnhookWindowsHookEx(old as _);
    }
    if !REARM_LOGGED.swap(true, Ordering::Relaxed) {
        fluxhub::elog!("[remote-keys] 前台切回本程序，已重挂键盘钩子（恢复低层钩子投递）");
    }
    true
}

/// housekeeping 每拍调用：追踪前台窗口，本进程重新成为前台时重挂钩子。
/// 启动时窗口已在前台（钩子在窗口显示后安装）也走同一条路：首拍 `prev=0 → Rearm`。
unsafe fn maintain_foreground_delivery() {
    let fg = GetForegroundWindow();
    if fg.is_null() {
        ARMED_FG_HWND.store(0, Ordering::Relaxed);
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(fg, &mut pid);
    let prev = ARMED_FG_HWND.load(Ordering::Relaxed);
    match fg_arm_action(prev, fg as isize, pid == std::process::id()) {
        FgArm::Leave => ARMED_FG_HWND.store(0, Ordering::Relaxed),
        FgArm::Hold => {}
        FgArm::Rearm => {
            if rearm_hook() {
                ARMED_FG_HWND.store(fg as isize, Ordering::Relaxed);
            }
        }
    }
}

/// 采样物理键态（`GetAsyncKeyState` 高位 = 当前按下）。
fn sample_phys() -> PhysKeys {
    let down = |vk: u16| unsafe { (GetAsyncKeyState(vk as i32) as u32 & 0x8000) != 0 };
    PhysKeys {
        h_down: down(VK_H),
        lwin_down: down(VK_LWIN),
    }
}

/// 自愈一拍：先在锁内看有没有在途状态，有才采样 → 判定（拨钟用采样时刻）→ 锁外执行副作用。
fn heal_tick() {
    let need = match state().lock() {
        Ok(st) => {
            st.voice_held
                || st.win_up_swallow
                || st.win_down
                || st.pending_tap
                || st.win_replayed
                || st.combo_key != 0
        }
        Err(_) => return,
    };
    if !need {
        return;
    }
    let phys = sample_phys();
    let foreground = own_window_is_foreground();
    let now = Instant::now();
    let acts = match state().lock() {
        Ok(mut st) => heal_step(&mut st, phys, foreground, now),
        Err(_) => return,
    };
    for act in acts {
        match act {
            HealAction::VoiceUp { held_ms, reason } => {
                let mode = classify_voice_gesture(held_ms);
                fluxhub::elog!(
                    "[remote-keys] hook_heal voice_up reason={reason} mode={mode} heldMs={held_ms}"
                );
                let mut payload = voice_up_payload(held_ms);
                payload["healed"] = serde_json::json!(true);
                emit_key_with(APP.get(), "Voice", Some("up"), payload);
            }
            HealAction::InjectLwinUp => {
                fluxhub::elog!("[remote-keys] hook_heal lwin_up（补发 Win 抬起）");
                inject(&[(VK_LWIN, true)]);
            }
            HealAction::InjectComboUp { vk, lwin_up } => {
                fluxhub::elog!("[remote-keys] hook_heal combo_up vk=0x{vk:02X} lwinUp={lwin_up}");
                let mut ev = vec![(vk, true)];
                if lwin_up {
                    ev.push((VK_LWIN, true));
                }
                inject(&ev);
            }
            HealAction::InjectWinTap => {
                fluxhub::elog!("[remote-keys] hook_heal win_tap（待定超时补发 Win 点按）");
                inject(&[(VK_LWIN, false), (VK_LWIN, true)]);
            }
        }
    }
}

/// 安装 / 重注册 / 重试钩子；返回是否已装上。失败按 30s 节流写日志，交给 housekeeping 每 2s 重试。
unsafe fn try_install_hook(initial: bool) -> bool {
    let now = mono_ms();
    LAST_HOOK_TRY_MS.store(now, Ordering::Relaxed);
    let h = SetWindowsHookExW(
        WH_KEYBOARD_LL,
        Some(hook_proc),
        GetModuleHandleW(std::ptr::null()),
        0,
    );
    if h.is_null() {
        let err = std::io::Error::last_os_error();
        let last = LAST_FAIL_LOG_MS.load(Ordering::Relaxed);
        let first = !HOOK_FAILING.swap(true, Ordering::Relaxed);
        if first || now.saturating_sub(last) >= HOOK_FAIL_LOG_GAP_MS {
            LAST_FAIL_LOG_MS.store(now, Ordering::Relaxed);
            let stage = if initial { "安装" } else { "重注册" };
            fluxhub::elog!(
                "[remote-keys] 键盘钩子{stage}失败 err={err}；每 {HOOK_RETRY_MS}ms 重试"
            );
        }
        return false;
    }
    HOOK.store(h as isize, Ordering::Relaxed);
    ARMED_FG_HWND.store(0, Ordering::Relaxed);
    if HOOK_FAILING.swap(false, Ordering::Relaxed) {
        fluxhub::elog!("[remote-keys] 键盘钩子已恢复（重注册成功）");
    } else if initial {
        fluxhub::elog!(
            "[remote-keys] 键盘钩子已安装（仅本程序前台接管媒体/音量/浏览器键与 Win+H 语音；其他软件前台一律放行交给系统）winTapGraceMs={} holdMs={WIN_HOLD_MS} healPollMs={HOOK_HEAL_POLL_MS}",
            win_tap_grace_ms()
        );
    }
    true
}

/// 钩子线程的 housekeeping（`SetTimer` 每 100ms 一次，WM_TIMER 经本线程消息循环派发）：
/// 状态自愈 + 安装失败重试。运行中不卸载重装：重装存在无钩子窗口，可能漏掉 Win+H 首键。
unsafe extern "system" fn housekeeping_proc(_hwnd: HWND, _msg: u32, _id: usize, _tick: u32) {
    maintain_foreground_delivery();
    heal_tick();
    let now = mono_ms();
    if HOOK.load(Ordering::Relaxed) == 0
        && now.saturating_sub(LAST_HOOK_TRY_MS.load(Ordering::Relaxed)) >= HOOK_RETRY_MS
    {
        try_install_hook(false);
    }
}

/// `RIDEV_REMOVE` 键盘集合登记项：0x01/0x06 键盘；`RIDEV_REMOVE` 要求 `hwndTarget` 为 NULL。
fn raw_keyboard_remove_device() -> RAWINPUTDEVICE {
    RAWINPUTDEVICE {
        usUsagePage: 0x01, // HID_USAGE_PAGE_GENERIC
        usUsage: 0x06,     // HID_USAGE_GENERIC_KEYBOARD
        dwFlags: RIDEV_REMOVE,
        hwndTarget: std::ptr::null_mut(),
    }
}

/// 撤销本进程的键盘 Raw Input 登记（整进程、按 HID 用途）：Tauri 2 / tao 在事件循环创建时把
/// 「鼠标 + 键盘」一起登记为 `RIDEV_DEVNOTIFY`（tao `register_all_mice_and_keyboards_for_raw_input`）。
/// Windows 有一条未公开规则：前台窗口所属进程登记了键盘 Raw Input、且其低级键盘钩子在链头时，
/// 系统跳过整条 `WH_KEYBOARD_LL` 链——真实的遥控器媒体/语音键到不了本钩子，Win+H 直通系统弹
/// 微软听写（2026-12-26 用户实键复现 + 最小实验复现：同进程窗口 + 键盘 Raw Input + LL 钩子在前台
/// → 钩子 0 事件；`RIDEV_REMOVE` 后 4/4 事件）。只撤键盘，`raw_mouse` 与 tao 的鼠标 Raw Input 不受影响；
/// tao 只在事件循环创建 / `set_device_event_filter` 时登记，setup 阶段撤掉后不会再登记。
unsafe fn release_raw_keyboard() -> bool {
    let rid = raw_keyboard_remove_device();
    RegisterRawInputDevices(&rid, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) != 0
}

/// 在独立线程里装钩子（低级钩子要求安装线程有消息循环，否则立即失效）。
/// P0-4 起不因首次安装失败而退出：线程照常跑消息循环，由 100ms 定时器重试 + 自愈。
pub fn install(app: AppHandle) {
    if APP.set(app).is_err() {
        return; // 幂等：只装一次
    }
    // 先撤掉本进程键盘 Raw Input（tao 登记），再由钩子线程装低级钩子——顺序同最小实验
    // register→REMOVE→hook；不撤的话前台时整条钩子链会被系统跳过（见 `release_raw_keyboard`）。
    let removed = unsafe { release_raw_keyboard() };
    fluxhub::elog!(
        "[remote-keys] 已撤销本进程键盘 Raw Input（RIDEV_REMOVE ok={removed}；前台时低层键盘钩子链不再被系统跳过）"
    );
    std::thread::Builder::new()
        .name("fluxhub-media-keys".into())
        .spawn(|| unsafe {
            try_install_hook(true);
            let timer = SetTimer(
                std::ptr::null_mut(),
                0,
                HOOK_HEAL_POLL_MS,
                Some(housekeeping_proc),
            );
            if timer == 0 {
                fluxhub::elog!(
                    "[remote-keys] 自愈定时器创建失败 err={}（按键仍可用，自愈/重试停用）",
                    std::io::Error::last_os_error()
                );
            }
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
                if r <= 0 {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dom_key_covers_2_4g_media_and_browser_keys() {
        assert_eq!(dom_key(0xB1), Some("MediaTrackPrevious"));
        assert_eq!(dom_key(0xB3), Some("MediaPlayPause"));
        assert_eq!(dom_key(0xB0), Some("MediaTrackNext"));
        assert_eq!(dom_key(0xAF), Some("AudioVolumeUp"));
        assert_eq!(dom_key(0xAE), Some("AudioVolumeDown"));
        assert_eq!(dom_key(0xAD), Some("AudioVolumeMute"));
        assert_eq!(dom_key(0xA6), Some("BrowserBack"));
        assert_eq!(dom_key(0xAC), Some("BrowserHome"));
        assert_eq!(dom_key(0x41), None, "普通字母键不归遥控层");
    }

    /// 归属门：只有本程序前台（焦点在 FluxHub）才接管遥控键；其他软件前台一律放行给系统。
    #[test]
    fn takes_foreground_keys_only_when_fluxhub_focused() {
        assert!(takes_foreground_keys(true), "焦点在 FluxHub：拦截");
        assert!(!takes_foreground_keys(false), "其他任何软件前台：放行，Win+H 归微软语音输入");
    }

    /// 抓包事实：遥控器语音键的 LWin 是 `flags=0x1`（LLKHF_EXTENDED）+ `extra=0`，H 是物理键。
    /// 只跳过本进程注入的重放键（extra=INJECT_MARK）；其余一律进状态机与 H 配对吞掉，
    /// 否则焦点在 FluxHub 按语音键仍会直通系统弹微软语音输入框。
    #[test]
    fn skips_only_own_injected_replays_not_remote_driver_win() {
        assert!(is_own_injected(INJECT_MARK), "本进程 SendInput 重放键跳过");
        assert!(!is_own_injected(0), "遥控器语音键的 LWin（extra=0）必须处理");
        assert!(!is_own_injected(0x1234), "其他程序注入事件当真实按键处理");
        // 语义上 LWin down 按键配 H down 必须可被接管（前台）
        assert!(takes_foreground_keys(true));
    }

    /// 前台重挂：仅当本进程窗口成为前台（含启动首拍 prev=0）才重挂；离开清武装、同窗保持。
    #[test]
    fn rearms_only_when_own_window_becomes_foreground() {
        assert_eq!(fg_arm_action(0, 100, true), FgArm::Rearm, "启动首拍/切回主窗：武装");
        assert_eq!(fg_arm_action(100, 100, true), FgArm::Hold, "同窗已武装：不重复重挂");
        assert_eq!(fg_arm_action(100, 200, true), FgArm::Rearm, "换到本进程另一窗：重新武装");
        assert_eq!(fg_arm_action(100, 300, false), FgArm::Leave, "其他软件前台：放行不拦截");
        assert_eq!(fg_arm_action(0, 0, false), FgArm::Leave, "无前台窗口：清武装");
    }

    /// 2026-12-26 实键修复：撤销键盘 Raw Input 的登记项只针对键盘 usage（0x01/0x06），带
    /// `RIDEV_REMOVE` 且 `hwndTarget` 为空（系统硬要求，否则调用失败）；本进程没登记过时
    /// `RIDEV_REMOVE` 也返回成功。
    #[test]
    fn raw_keyboard_remove_targets_keyboard_usage_with_null_hwnd() {
        let rid = raw_keyboard_remove_device();
        assert_eq!(rid.usUsagePage, 0x01, "Generic Desktop");
        assert_eq!(rid.usUsage, 0x06, "Keyboard");
        assert_eq!(rid.dwFlags, RIDEV_REMOVE);
        assert!(rid.hwndTarget.is_null(), "RIDEV_REMOVE 要求 hwndTarget 为 NULL");
        assert!(unsafe { release_raw_keyboard() }, "撤销键盘 Raw Input 应成功");
    }

    /// P0-3/P0-7：手势阈值单源在钩子（150ms）：边界值 149→tap、150→hold；Voice up 必须带 mode/heldMs。
    #[test]
    fn voice_gesture_threshold_and_payload() {
        assert_eq!(classify_voice_gesture(0), "tap");
        assert_eq!(classify_voice_gesture(VOICE_HOLD_MIN_MS - 1), "tap");
        assert_eq!(classify_voice_gesture(VOICE_HOLD_MIN_MS), "hold");
        assert_eq!(classify_voice_gesture(2_000), "hold");
        let tap = voice_up_payload(80);
        assert_eq!(tap["mode"], serde_json::json!("tap"));
        assert_eq!(tap["heldMs"], serde_json::json!(80));
        let hold = voice_up_payload(2_000);
        assert_eq!(hold["mode"], serde_json::json!("hold"));
        assert_eq!(hold["heldMs"], serde_json::json!(2_000));
    }

    // ---- P0-4 钩子自愈 ----

    fn state_at(voice_ago_ms: Option<u64>) -> (HookState, Instant) {
        let now = Instant::now();
        let st = HookState {
            voice_held: voice_ago_ms.is_some(),
            voice_down_at: voice_ago_ms.map(|ms| now - Duration::from_millis(ms)),
            ..HookState::default()
        };
        (st, now)
    }

    /// `FLUXHUB_WIN_TAP_GRACE_MS` 解析：缺省/非法回落 140，越界钳到 [140, 250]。
    #[test]
    fn win_tap_grace_env_parse_and_clamp() {
        assert_eq!(parse_grace_ms(None), 140);
        assert_eq!(parse_grace_ms(Some("")), 140);
        assert_eq!(parse_grace_ms(Some("abc")), 140);
        assert_eq!(parse_grace_ms(Some(" 200 ")), 200);
        assert_eq!(parse_grace_ms(Some("250")), 250);
        assert_eq!(parse_grace_ms(Some("999")), 250, "超上限钳到 250");
        assert_eq!(parse_grace_ms(Some("20")), 140, "低下限钳到 140");
        let eff = win_tap_grace_ms();
        assert!((WIN_TAP_GRACE_MIN_MS..=WIN_TAP_GRACE_MAX_MS).contains(&eff));
    }

    /// 非前台丢 H up：异步键态可信 → 一拍内复位并补发 Voice up（保留原 heldMs，据此定 tap/hold）。
    #[test]
    fn heal_voice_up_when_focus_lost_and_physical_h_released() {
        let (mut st, now) = state_at(Some(820));
        st.voice_repeats = 3;
        st.win_up_swallow = true;
        st.win_up_swallow_at = Some(now - Duration::from_millis(820));
        let acts = heal_step(
            &mut st,
            PhysKeys {
                h_down: false,
                lwin_down: false,
            },
            false,
            now,
        );
        assert_eq!(
            acts,
            vec![HealAction::VoiceUp {
                held_ms: 820,
                reason: "h-released"
            }]
        );
        assert!(!st.voice_held && st.voice_down_at.is_none() && st.voice_repeats == 0);
        assert!(
            !st.win_up_swallow && st.win_up_swallow_at.is_none(),
            "LWin 抬起丢失也一并复位"
        );
    }

    /// 物理 H 仍按住（非前台）不抢先复位；前台吞键使异步采样恒「抬起」，正常长按不得被误杀。
    #[test]
    fn heal_waits_while_h_down_or_foreground_hold() {
        let (mut st, now) = state_at(Some(900));
        let acts = heal_step(
            &mut st,
            PhysKeys {
                h_down: true,
                lwin_down: false,
            },
            false,
            now,
        );
        assert!(acts.is_empty());
        assert!(st.voice_held);
        let (mut st, now) = state_at(Some(900));
        let acts = heal_step(
            &mut st,
            PhysKeys {
                h_down: false,
                lwin_down: false,
            },
            true,
            now,
        );
        assert!(acts.is_empty(), "前台按住 900ms 属正常长按");
        assert!(st.voice_held);
    }

    /// 前台兜底（P0-A：上限 20s，与壳侧语音会话墙钟一致）：残留 `voice_held` 满 20s 强制复位
    /// 并补发 Voice up；19.999s 差 1ms 不动。
    #[test]
    fn heal_voice_up_at_max_hold_cap_even_foreground() {
        assert_eq!(
            VOICE_HEAL_MAX_HOLD_MS, 20_000,
            "语音键兜底上限对齐壳侧 20s 会话墙钟"
        );
        let (mut st, now) = state_at(Some(20_000));
        let acts = heal_step(&mut st, PhysKeys::default(), true, now);
        assert_eq!(
            acts,
            vec![HealAction::VoiceUp {
                held_ms: 20_000,
                reason: "max-hold"
            }],
            "满 20s 补发 Voice up"
        );
        assert!(!st.voice_held);
        let (mut st, now) = state_at(Some(19_999));
        assert!(
            heal_step(&mut st, PhysKeys::default(), true, now).is_empty(),
            "19.999s 差 1ms 不得提前复位"
        );
        assert!(st.voice_held);
    }

    /// `win_down` / `win_up_swallow` 丢抬起：非前台按物理抬起立即复位；前台靠 2s 上限兜底。
    #[test]
    fn heal_resets_stuck_win_state() {
        let now = Instant::now();
        let mut st = HookState {
            win_down: true,
            win_down_at: Some(now - Duration::from_millis(300)),
            win_up_swallow: true,
            win_up_swallow_at: Some(now - Duration::from_millis(5)),
            ..HookState::default()
        };
        // 前台 & 异步采样为「抬」（被吞，不可信）且未超上限：不动
        let acts = heal_step(&mut st, PhysKeys::default(), true, now);
        assert!(acts.is_empty());
        assert!(st.win_down && st.win_up_swallow);
        // 非前台、物理 LWin 已抬：两者复位，无需注入
        let acts = heal_step(&mut st, PhysKeys::default(), false, now);
        assert!(acts.is_empty());
        assert!(!st.win_down && st.win_down_at.is_none());
        assert!(!st.win_up_swallow && st.win_up_swallow_at.is_none());
        // 非前台、LWin 还按着：不复位
        let mut st = HookState {
            win_up_swallow: true,
            win_up_swallow_at: Some(now - Duration::from_millis(50)),
            ..HookState::default()
        };
        assert!(heal_step(
            &mut st,
            PhysKeys {
                h_down: false,
                lwin_down: true
            },
            false,
            now
        )
        .is_empty());
        assert!(st.win_up_swallow);
        // 前台超 2s 上限：强制清除残留吞 Win
        let mut st = HookState {
            win_up_swallow: true,
            win_up_swallow_at: Some(now - Duration::from_millis(WIN_SWALLOW_MAX_MS)),
            ..HookState::default()
        };
        assert!(heal_step(&mut st, PhysKeys::default(), true, now).is_empty());
        assert!(!st.win_up_swallow);
    }

    /// 已注入给系统的按下丢抬起：`win_replayed`/`combo_key` 10s 上限补发抬起；`pending_tap` 2s 上限补发点按。
    #[test]
    fn heal_replays_release_for_injected_downs_and_tap() {
        let now = Instant::now();
        // 长按路径 win_replayed 超时（无组合键）→ 补发 LWin up
        let mut st = HookState {
            win_replayed: true,
            win_replayed_at: Some(now - Duration::from_millis(WIN_REPLAY_MAX_MS + 1)),
            ..HookState::default()
        };
        assert_eq!(
            heal_step(&mut st, PhysKeys::default(), true, now),
            vec![HealAction::InjectLwinUp]
        );
        assert!(!st.win_replayed && st.win_replayed_at.is_none());
        // 组合键超时 → 伴随键 up + LWin up，两标志一并清（不进 win_replayed 分支重复补发）
        let mut st = HookState {
            win_replayed: true,
            win_replayed_at: Some(now - Duration::from_millis(WIN_REPLAY_MAX_MS + 1)),
            combo_key: 0x09,
            combo_at: Some(now - Duration::from_millis(WIN_REPLAY_MAX_MS + 1)),
            ..HookState::default()
        };
        assert_eq!(
            heal_step(&mut st, PhysKeys::default(), true, now),
            vec![HealAction::InjectComboUp {
                vk: 0x09,
                lwin_up: true
            }]
        );
        assert!(!st.win_replayed && st.combo_key == 0 && st.combo_at.is_none());
        // 组合键未超时：不动
        let mut st = HookState {
            combo_key: 0x09,
            combo_at: Some(now - Duration::from_millis(100)),
            ..HookState::default()
        };
        assert!(heal_step(&mut st, PhysKeys::default(), true, now).is_empty());
        // pending_tap 超时 → 补发 Win 点按
        let mut st = HookState {
            pending_tap: true,
            pending_tap_at: Some(now - Duration::from_millis(PENDING_TAP_MAX_MS + 1)),
            ..HookState::default()
        };
        assert_eq!(
            heal_step(&mut st, PhysKeys::default(), true, now),
            vec![HealAction::InjectWinTap]
        );
        assert!(!st.pending_tap && st.pending_tap_at.is_none());
    }
}
