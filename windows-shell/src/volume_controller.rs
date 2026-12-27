//! P0-B / D12：播放器 ducking 的**唯一音量所有者**与 `volumeVersion`。
//!
//! 设计依据：`docs/FluxHub-通用语音播报-技术详设-v1.0.docx` §5.2。
//!
//! 此前三处各自写 `player_cmd volume`（`remote.ts` 语音键、`tts_queue.rs` 翻译、
//! 用户手动调音量），每处都缓存自己的 `original`，外部改音量后旧恢复会覆盖新值。
//! 本模块收敛为单一租约所有者：
//!
//! - `VolumeState { current, saved, ducked, owner, version }` 是唯一真值；
//! - `acquire(owner, pct)` 记原音量、算 `duck_target`（复用 `tts_queue::duck_target`）、
//!   下发一次 `player_cmd volume`，返回本轮 `volumeVersion` 令牌；
//! - `release(owner, version)` 仅当 **owner 与 version 同时匹配**且期间无外部音量变化
//!   才恢复 `saved`，否则记 `guarded` 并放弃恢复，绝不覆盖用户最新操作；
//! - `external_write(reason)`（手动音量/静音）与 `session_switch()`（换台/换片）
//!   递增 `version` 并清租约，使全部在途恢复请求自动失效。
//!
//! 纯策略层 [`VolumeState`] 零 IO 可单测；生产层只做 `player::info` 回读与
//! `player::command({"action":"volume"})` 下发，并把 `version` 同步给 `announce::Scheduler`。

use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use tauri::AppHandle;

use crate::{announce, player, tts_queue};

/// 与 `tts_queue::DUCK_PCT` / `remote.ts::VOICE_DUCK_FACTOR` 对齐的默认保留比例。
pub const DEFAULT_DUCK_PCT: i32 = tts_queue::DUCK_PCT;
/// duck 淡出 / 淡入总时长（80–150 ms，分步按 dB 等量过渡，避免硬切「咔哒」）。
pub const FADE_MS: u64 = 120;
/// 淡入淡出分几段写入 mpv 音量（约 15 ms 一步）。
const FADE_STEPS: usize = 8;

/// 纯策略决策：是否要写播放器音量，以及对应的版本令牌。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcquireDecision {
    /// 已下发压低（或无需压低），返回本轮令牌与目标值。
    Granted {
        version: u64,
        target: i32,
        saved: i32,
        write: Option<i32>,
    },
    /// 同 owner 重复申请：幂等，不重复下发。
    Idempotent { version: u64, target: i32 },
    /// 另一个 owner 持有租约：拒绝，避免双写。
    OwnerConflict { owner: String, version: u64 },
    /// 无播放器音量快照：不压低、不持租约。
    NoPlayer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseDecision {
    /// 需要写回原音量。
    Write { version: u64, to: i32 },
    /// 无租约可还。
    NoLease { version: u64 },
    /// 版本/归属/外部改音量保护命中：放弃恢复。
    Guarded { version: u64, reason: &'static str },
}

/// 唯一音量状态（纯策略，可注入任意 `current` 快照单测）。
#[derive(Debug, Clone)]
pub struct VolumeState {
    pub current: Option<i32>,
    pub saved: Option<i32>,
    pub ducked: Option<i32>,
    pub owner: Option<String>,
    /// 压低值是否已经真正写入播放器（hold 租约在 apply 前为 false）。
    pub applied: bool,
    /// 最近一次由控制器写入的音量与版本：mpv 属性快照存在异步滞后，
    /// 紧跟恢复后的下一次 acquire/release 不能把中间档位当成用户真值（会导致音量漂移）。
    pub last_written: Option<i32>,
    pub last_written_version: u64,
    /// 单调递增；外部改音量、播放器会话切换或显式重置时 +1。
    pub version: u64,
    pub leases: u64,
    pub ducks: u64,
    pub restores: u64,
    pub guarded: u64,
    pub conflicts: u64,
    pub failures: u64,
    pub external_changes: u64,
    pub last_reason: String,
}

impl Default for VolumeState {
    fn default() -> Self {
        Self {
            current: None,
            saved: None,
            ducked: None,
            owner: None,
            applied: false,
            last_written: None,
            last_written_version: 0,
            version: 1,
            leases: 0,
            ducks: 0,
            restores: 0,
            guarded: 0,
            conflicts: 0,
            failures: 0,
            external_changes: 0,
            last_reason: "init".into(),
        }
    }
}

impl VolumeState {
    #[cfg(test)]
    pub fn acquire_decision(
        &mut self,
        owner: &str,
        pct: i32,
        current: Option<i32>,
    ) -> AcquireDecision {
        self.acquire_decision_with(owner, pct, current, false)
    }

    /// `hold=true`：只登记租约与目标，不立即写播放器（供播报等 SAPI 就绪后再淡出）。
    pub fn acquire_decision_with(
        &mut self,
        owner: &str,
        pct: i32,
        current: Option<i32>,
        hold: bool,
    ) -> AcquireDecision {
        self.current = current;
        let cur = match current {
            Some(v) if v > 0 => v,
            _ => return AcquireDecision::NoPlayer,
        };
        if let Some(held) = self.owner.clone() {
            if held == owner {
                let target = self.ducked.unwrap_or(cur);
                return AcquireDecision::Idempotent {
                    version: self.version,
                    target,
                };
            }
            self.conflicts += 1;
            self.last_reason = "ownerConflict".into();
            return AcquireDecision::OwnerConflict {
                owner: held,
                version: self.version,
            };
        }
        let target = tts_queue::duck_target(cur, pct);
        let need = target < cur;
        self.saved = Some(cur);
        self.ducked = need.then_some(target);
        self.owner = Some(owner.to_string());
        // hold 租约尚未写入播放器；非 hold 在写入成功后由生产层确认（失败会 clear_lease）。
        self.applied = !hold && need;
        self.leases += 1;
        self.last_reason = if hold && need { "held".into() } else { "acquired".into() };
        AcquireDecision::Granted {
            version: self.version,
            target,
            saved: cur,
            write: (!hold && need).then_some(target),
        }
    }

    /// apply 前校验 hold 租约并向调用方给出 `(from, to)`；已应用时返回同一值（幂等）。
    pub fn apply_lease(
        &mut self,
        owner: &str,
        version: Option<u64>,
    ) -> Result<(i32, i32), &'static str> {
        let Some(held) = self.owner.clone() else {
            return Err("noLease");
        };
        if held != owner {
            return Err("ownerMismatch");
        }
        let ver = version.unwrap_or(self.version);
        if ver != self.version {
            return Err("versionMismatch");
        }
        match (self.saved, self.ducked) {
            (Some(saved), Some(target)) => Ok((if self.applied { target } else { saved }, target)),
            (Some(saved), None) => Ok((saved, saved)),
            _ => Err("noSaved"),
        }
    }

    pub fn mark_applied(&mut self, owner: &str, version: u64, target: i32) -> bool {
        if self.owner.as_deref() == Some(owner) && self.version == version {
            self.applied = true;
            self.ducked = Some(target);
            self.current = Some(target);
            self.last_written = Some(target);
            self.last_written_version = version;
            true
        } else {
            false
        }
    }

    pub fn release_decision(
        &mut self,
        owner: &str,
        version: Option<u64>,
        current: Option<i32>,
    ) -> ReleaseDecision {
        self.current = current;
        let Some(held) = self.owner.clone() else {
            return ReleaseDecision::NoLease {
                version: self.version,
            };
        };
        let ver = version.unwrap_or(self.version);
        if held != owner {
            self.guarded += 1;
            self.last_reason = "ownerMismatch".into();
            return ReleaseDecision::Guarded {
                version: self.version,
                reason: "ownerMismatch",
            };
        }
        if ver != self.version {
            self.guarded += 1;
            self.last_reason = "versionMismatch".into();
            self.clear_lease();
            return ReleaseDecision::Guarded {
                version: self.version,
                reason: "versionMismatch",
            };
        }
        if !self.applied {
            // hold 租约还没写播放器（SAPI 未就绪/被取消）：无需恢复，直接清租约。
            self.clear_lease();
            self.last_reason = "notApplied".into();
            return ReleaseDecision::NoLease {
                version: self.version,
            };
        }
        let saved = self.saved.take();
        let ducked = self.ducked.take();
        self.owner = None;
        self.applied = false;
        match (saved, ducked) {
            (Some(to), Some(target)) => {
                if current.map(|c| c != target && c != to).unwrap_or(false) {
                    // 压低期间用户或别处改过音量：当前值就是用户意图，不覆盖。
                    // （`to` 容忍 info 快照尚未刷新到目标值的短暂滞后。）
                    self.guarded += 1;
                    self.last_reason = "externalVolumeChange".into();
                    ReleaseDecision::Guarded {
                        version: self.version,
                        reason: "externalVolumeChange",
                    }
                } else {
                    self.restores += 1;
                    self.last_reason = "restored".into();
                    ReleaseDecision::Write {
                        version: self.version,
                        to,
                    }
                }
            }
            (Some(_), None) => {
                // 无需压低的租约（音量为 0 或已极低），不写回。
                self.last_reason = "noop".into();
                ReleaseDecision::NoLease {
                    version: self.version,
                }
            }
            _ => {
                self.last_reason = "noSaved".into();
                ReleaseDecision::NoLease {
                    version: self.version,
                }
            }
        }
    }

    /// 外部改音量或播放器会话切换：递增版本、作废全部在途恢复请求。
    pub fn external_change(&mut self, reason: &str, current: Option<i32>) -> u64 {
        self.current = current;
        self.last_written = None;
        if self.owner.is_some() {
            self.guarded += 1;
        }
        self.clear_lease();
        self.version = self.version.saturating_add(1);
        self.external_changes += 1;
        self.last_reason = reason.to_string();
        self.version
    }

    fn clear_lease(&mut self) {
        self.owner = None;
        self.saved = None;
        self.ducked = None;
        self.applied = false;
    }

    pub fn status_json(&self) -> Value {
        json!({
            "version": self.version,
            "volumeVersion": self.version,
            "owner": self.owner,
            "current": self.current,
            "saved": self.saved,
            "ducked": self.ducked,
            "applied": self.applied,
            "fadeMs": FADE_MS,
            "leases": self.leases,
            "ducks": self.ducks,
            "restores": self.restores,
            "guarded": self.guarded,
            "conflicts": self.conflicts,
            "failures": self.failures,
            "externalChanges": self.external_changes,
            "lastReason": self.last_reason,
        })
    }
}

// ---------------------------------------------------------------------------
// 生产实现：唯一全局状态 + player::info / player::command
// ---------------------------------------------------------------------------

static STATE: OnceLock<Mutex<VolumeState>> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();

/// 在应用启动时注入 `AppHandle`，供控制器下发 `player_cmd volume`。
pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

pub fn state() -> &'static Mutex<VolumeState> {
    STATE.get_or_init(|| Mutex::new(VolumeState::default()))
}

fn read_player_volume() -> Option<i32> {
    player::info()["state"]["volume"].as_i64().map(|v| v as i32)
}

/// 控制器自己的最近写入优先于 mpv 10Hz 快照（快照滞后会把淡出/淡入中间档位当原音量）。
fn effective_volume() -> Option<i32> {
    let cached = state().lock().ok().and_then(|g| {
        if g.last_written_version == g.version {
            g.last_written
        } else {
            None
        }
    });
    cached.or_else(read_player_volume)
}

fn write_player_volume(v: i32) -> Result<(), String> {
    let app = APP
        .get()
        .ok_or_else(|| "volume_controller: 播放器句柄未就绪".to_string())?;
    player::command(app, &json!({ "action": "volume", "value": v })).map(|_| ())
}

/// 淡入淡出序列：按增益（dB）等分后反查 mpv 档位，端点精确落在 `from`/`to`。
/// 单调、不越界；`from == to` 时只有一步。
pub fn fade_steps(from: i32, to: i32, steps: usize) -> Vec<i32> {
    if from == to {
        return vec![to];
    }
    let n = steps.max(1);
    let a = tts_queue::mpv_gain_db(from);
    let b = tts_queue::mpv_gain_db(to);
    let lo = from.min(to);
    let hi = from.max(to);
    let mut out = Vec::with_capacity(n + 1);
    out.push(from);
    for i in 1..=n {
        let f = i as f32 / n as f32;
        let db = a + (b - a) * f;
        let v = tts_queue::volume_for_gain_db(db, lo, hi);
        if out.last().copied() != Some(v) {
            out.push(v);
        }
    }
    if let Some(last) = out.last_mut() {
        *last = to;
    }
    if out.len() < 2 {
        out.push(to);
    }
    out
}

/// 分步写播放器音量（约 `FADE_MS` 完成）；每一步前校验 `volumeVersion`，
/// 外部改音量后立即中止，绝不覆盖用户最新操作。
fn ramp_player_volume(from: i32, to: i32, version: u64) -> Result<(), &'static str> {
    let seq = fade_steps(from, to, FADE_STEPS);
    if seq.len() <= 1 {
        return write_player_volume(to).map_err(|_| "volumeWriteFailed");
    }
    let intervals = (seq.len() - 1) as u64;
    let step_ms = (FADE_MS / intervals).max(8);
    for (i, &v) in seq.iter().enumerate() {
        let same_version = state()
            .lock()
            .map(|g| g.version == version)
            .unwrap_or(false);
        if !same_version {
            return Err("fadeAborted");
        }
        if let Err(_e) = write_player_volume(v) {
            // 写失败时尽量回到起点，避免停在中间档位。
            let _ = write_player_volume(from);
            return Err("volumeWriteFailed");
        }
        if i + 1 < seq.len() {
            thread::sleep(Duration::from_millis(step_ms));
        }
    }
    Ok(())
}

/// 把当前版本同步给播报调度器，避免新请求带上过时令牌。
fn sync_announce(version: u64) {
    announce::sync_volume_version(version);
}

/// `volume_acquire { owner, pct?, round? }`：申请一次 ducking 租约。
pub fn acquire(args: &Value) -> Result<Value, String> {
    let owner = args
        .get("owner")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "volume_acquire 缺少 owner".to_string())?;
    let pct = args
        .get("pct")
        .and_then(Value::as_i64)
        .map(|v| (v as i32).clamp(0, 100))
        .unwrap_or(DEFAULT_DUCK_PCT);
    let hold = args.get("hold").and_then(Value::as_bool).unwrap_or(false);
    let current = effective_volume();
    let decision = {
        let mut g = state()
            .lock()
            .map_err(|_| "volume_controller: 状态锁已污染".to_string())?;
        g.acquire_decision_with(&owner, pct, current, hold)
    };
    match decision {
        AcquireDecision::Granted {
            version,
            target,
            saved,
            write,
        } => {
            if let Some(to) = write {
                if let Err(reason) = ramp_player_volume(saved, to, version) {
                    if reason == "fadeAborted" {
                        fluxhub::elog!(
                            "[volume] acquire owner={owner} version={version} outcome=aborted reason=fadeAborted"
                        );
                        return Ok(json!({
                            "acquired": false, "reason": "fadeAborted",
                            "owner": owner, "volumeVersion": current_version(),
                        }));
                    }
                    if let Ok(mut g) = state().lock() {
                        if g.version == version {
                            g.clear_lease();
                        }
                        g.failures += 1;
                        g.last_reason = "volumeWriteFailed".into();
                    }
                    sync_announce(version);
                    fluxhub::elog!(
                        "[volume] acquire owner={owner} version={version} outcome=failed reason={reason}"
                    );
                    return Ok(json!({
                        "acquired": false, "reason": "volumeWriteFailed",
                        "volumeVersion": version, "owner": owner,
                    }));
                }
                if let Ok(mut g) = state().lock() {
                    if g.version == version {
                        g.current = Some(to);
                        g.applied = true;
                        g.last_written = Some(to);
                        g.last_written_version = version;
                        g.ducks += 1;
                    }
                }
                let atten = tts_queue::mpv_gain_db(saved) - tts_queue::mpv_gain_db(to);
                sync_announce(version);
                fluxhub::elog!(
                    "[volume] duck owner={owner} version={version} from={saved} to={to} attenDb={atten:.2} fadeMs={FADE_MS} outcome=acquired"
                );
                Ok(json!({
                    "acquired": true, "reason": "acquired",
                    "owner": owner, "volumeVersion": version,
                    "saved": saved, "target": target,
                    "volume": target, "attenDb": (atten * 100.0).round() / 100.0,
                    "fadeMs": FADE_MS,
                }))
            } else {
                let reason = if hold && target < saved { "held" } else { "noDuckNeeded" };
                sync_announce(version);
                fluxhub::elog!(
                    "[volume] acquire owner={owner} version={version} saved={saved} target={target} pct={pct} outcome={reason}"
                );
                Ok(json!({
                    "acquired": true, "reason": reason,
                    "owner": owner, "volumeVersion": version,
                    "saved": saved, "target": target,
                    "volume": if reason == "held" { saved } else { target },
                }))
            }
        }
        AcquireDecision::Idempotent { version, target } => Ok(json!({
            "acquired": true, "reason": "idempotent",
            "owner": owner, "volumeVersion": version,
            "target": target, "volume": target,
        })),
        AcquireDecision::OwnerConflict { owner: held, version } => {
            fluxhub::elog!(
                "[volume] acquire owner={owner} version={version} outcome=conflict heldBy={held}"
            );
            Ok(json!({
                "acquired": false, "reason": "ownerConflict",
                "owner": held, "volumeVersion": version,
            }))
        }
        AcquireDecision::NoPlayer => {
            // 无播放器（未起播）或音量为 0：没有可压低的音量，视为无需 duck 的放行，
            // 否则设置页试听、无播放场景下的 P0 通知会因「压低失败」被整条跳过。
            let version = state().lock().map(|g| g.version).unwrap_or(1);
            sync_announce(version);
            fluxhub::elog!(
                "[volume] acquire owner={owner} version={version} outcome=noPlayer"
            );
            Ok(json!({
                "acquired": true, "reason": "noPlayer",
                "owner": owner, "volumeVersion": version,
            }))
        }
    }
}

/// `volume_release { owner, volumeVersion? }`：按令牌归还租约，过期/外部改动一律放弃恢复。
pub fn release(args: &Value) -> Result<Value, String> {
    let owner = args
        .get("owner")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let version = args.get("volumeVersion").and_then(Value::as_u64);
    let current = effective_volume();
    let (decision, from_hint) = {
        let mut g = state()
            .lock()
            .map_err(|_| "volume_controller: 状态锁已污染".to_string())?;
        let from = g.ducked.or(g.current).or(current).unwrap_or(0);
        let d = g.release_decision(&owner, version, current);
        (d, from)
    };
    let (restored, reason, ver, to) = match decision {
        ReleaseDecision::Write { version, to } => {
            let outcome = match ramp_player_volume(from_hint, to, version) {
                Ok(()) => {
                    if let Ok(mut g) = state().lock() {
                        if g.version == version {
                            g.current = Some(to);
                            g.last_written = Some(to);
                            g.last_written_version = version;
                        }
                    }
                    "restored"
                }
                Err(reason) => {
                    if let Ok(mut g) = state().lock() {
                        if reason == "volumeWriteFailed" {
                            g.failures += 1;
                        }
                        g.last_reason = reason.to_string();
                    }
                    reason
                }
            };
            let atten = tts_queue::mpv_gain_db(from_hint) - tts_queue::mpv_gain_db(to);
            fluxhub::elog!(
                "[volume] release owner={owner} version={version} from={from_hint} to={to} attenDb={atten:.2} fadeMs={FADE_MS} outcome={outcome}"
            );
            (outcome == "restored", outcome, version, Some(to))
        }
        ReleaseDecision::NoLease { version } => (false, "noLease", version, None),
        ReleaseDecision::Guarded { version, reason } => {
            fluxhub::elog!(
                "[volume] release owner={owner} version={version} outcome=guarded reason={reason}"
            );
            (false, reason, version, None)
        }
    };
    sync_announce(ver);
    Ok(json!({
        "restored": restored, "reason": reason,
        "owner": owner, "volumeVersion": ver,
        "volume": if restored { to.unwrap_or(current.unwrap_or(0)) } else { current.unwrap_or(0) },
    }))
}

/// `volume_apply { owner, volumeVersion? }`：等 SAPI 就绪后把 hold 租约的压低值淡出写入。
pub fn apply(args: &Value) -> Result<Value, String> {
    let owner = args
        .get("owner")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "volume_apply 缺少 owner".to_string())?;
    let version = args.get("volumeVersion").and_then(Value::as_u64);
    let (from, to, ver, already) = {
        let mut g = state()
            .lock()
            .map_err(|_| "volume_controller: 状态锁已污染".to_string())?;
        match g.apply_lease(&owner, version) {
            Ok((from, to)) => (from, to, g.version, g.applied),
            Err(reason) => {
                let ver = g.version;
                fluxhub::elog!(
                    "[volume] apply owner={owner} version={ver} outcome=guarded reason={reason}"
                );
                return Ok(json!({
                    "acquired": false, "reason": reason,
                    "owner": owner, "volumeVersion": ver,
                }));
            }
        }
    };
    if already {
        return Ok(json!({
            "acquired": true, "reason": "idempotent",
            "owner": owner, "volumeVersion": ver,
            "volume": to, "target": to,
        }));
    }
    if from == to {
        if let Ok(mut g) = state().lock() {
            g.mark_applied(&owner, ver, to);
        }
        fluxhub::elog!("[volume] apply owner={owner} version={ver} outcome=noDuckNeeded");
        return Ok(json!({
            "acquired": true, "reason": "noDuckNeeded",
            "owner": owner, "volumeVersion": ver,
            "volume": to, "target": to,
        }));
    }
    match ramp_player_volume(from, to, ver) {
        Ok(()) => {
            let marked = state()
                .lock()
                .map(|mut g| g.mark_applied(&owner, ver, to))
                .unwrap_or(false);
            if !marked {
                fluxhub::elog!(
                    "[volume] apply owner={owner} version={ver} outcome=aborted reason=fadeAborted"
                );
                return Ok(json!({
                    "acquired": false, "reason": "fadeAborted",
                    "owner": owner, "volumeVersion": current_version(),
                }));
            }
            if let Ok(mut g) = state().lock() {
                g.ducks += 1;
                g.last_reason = "applied".into();
            }
            let atten = tts_queue::mpv_gain_db(from) - tts_queue::mpv_gain_db(to);
            fluxhub::elog!(
                "[volume] duck owner={owner} version={ver} from={from} to={to} attenDb={atten:.2} fadeMs={FADE_MS} outcome=applied"
            );
            Ok(json!({
                "acquired": true, "reason": "applied",
                "owner": owner, "volumeVersion": ver,
                "volume": to, "target": to, "saved": from,
                "attenDb": (atten * 100.0).round() / 100.0,
                "fadeMs": FADE_MS,
            }))
        }
        Err(reason) => {
            if let Ok(mut g) = state().lock() {
                if g.version == ver {
                    g.clear_lease();
                }
                g.failures += 1;
                g.last_reason = reason.to_string();
            }
            fluxhub::elog!(
                "[volume] apply owner={owner} version={ver} outcome=failed reason={reason}"
            );
            Ok(json!({
                "acquired": false, "reason": reason,
                "owner": owner, "volumeVersion": current_version(),
            }))
        }
    }
}

/// 外部手动音量写入 / 静音：递增 `volumeVersion`，作废旧恢复请求。
pub fn external_write(reason: &str) -> u64 {
    let current = read_player_volume();
    let version = match state().lock() {
        Ok(mut g) => {
            let version = g.external_change(reason, current);
            version
        }
        Err(_) => return 0,
    };
    if version != 0 {
        sync_announce(version);
    }
    fluxhub::elog!("[volume] external reason={reason} version={version}");
    version
}

/// 换台 / 换片 / 播放器会话切换：同样递增版本并清租约。
pub fn session_switch() -> u64 {
    external_write("sessionSwitch")
}

pub fn current_version() -> u64 {
    state().lock().map(|g| g.version).unwrap_or(1)
}

pub fn status() -> Value {
    state()
        .lock()
        .map(|g| g.status_json())
        .unwrap_or_else(|_| json!({ "version": 1, "volumeVersion": 1, "owner": null }))
}

/// `RunEvent::Exit` 收尾：有在途租约时按 saved 恢复，避免音量残留。
pub fn shutdown() {
    let to = match state().lock() {
        Ok(mut g) => {
            let to = g.saved.take();
            g.clear_lease();
            to
        }
        Err(_) => None,
    };
    if let Some(v) = to {
        let _ = write_player_volume(v);
    }
}

// ---------------------------------------------------------------------------
// 单测：唯一所有权 / 版本令牌 / 外部改音量保护 / 冲突拒绝
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquire_uses_shared_duck_target_and_returns_version() {
        let mut s = VolumeState::default();
        match s.acquire_decision("voice", 25, Some(80)) {
            AcquireDecision::Granted {
                version,
                target,
                saved,
                write,
            } => {
                assert_eq!(version, 1);
                assert_eq!(saved, 80);
                assert_eq!(target, 56, "80 保留 25% 振幅约 −12 dB → mpv 56 档");
                assert_eq!(write, Some(56));
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(s.owner.as_deref(), Some("voice"));
        assert_eq!(s.saved, Some(80));
        assert_eq!(s.ducked, Some(56));
        assert!(s.applied);
    }

    #[test]
    fn idempotent_acquire_does_not_double_write() {
        let mut s = VolumeState::default();
        assert!(matches!(
            s.acquire_decision("voice", 25, Some(80)),
            AcquireDecision::Granted { .. }
        ));
        assert_eq!(
            s.acquire_decision("voice", 25, Some(56)),
            AcquireDecision::Idempotent {
                version: 1,
                target: 56
            }
        );
        assert_eq!(s.leases, 1);
    }

    #[test]
    fn hold_lease_waits_for_apply_then_fades_on_release() {
        let mut s = VolumeState::default();
        match s.acquire_decision_with("settings", 25, Some(80), true) {
            AcquireDecision::Granted { target, write, .. } => {
                assert_eq!(target, 56);
                assert_eq!(write, None, "hold 租约不得在 SAPI 未就绪时写播放器");
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(!s.applied);
        assert_eq!(s.apply_lease("settings", Some(1)), Ok((80, 56)));
        assert!(s.mark_applied("settings", 1, 56));
        assert!(s.applied);
        assert_eq!(s.last_written, Some(56), "控制器自记最近写入，抵消 mpv 快照滞后");
        assert_eq!(s.last_written_version, 1);
        assert_eq!(s.apply_lease("settings", Some(1)), Ok((56, 56)));
        assert_eq!(
            s.release_decision("settings", Some(1), Some(56)),
            ReleaseDecision::Write { version: 1, to: 80 }
        );
        // 若在 apply 之前就被取消：不写播放器、不报外部改动。
        let mut h = VolumeState::default();
        let _ = h.acquire_decision_with("settings", 25, Some(80), true);
        assert_eq!(
            h.release_decision("settings", Some(1), Some(80)),
            ReleaseDecision::NoLease { version: 1 }
        );
        assert!(h.owner.is_none());
        // 外部改音量会作废 hold 租约，apply 被拒。
        let mut e = VolumeState::default();
        let _ = e.acquire_decision_with("settings", 25, Some(80), true);
        e.external_change("volume", Some(55));
        assert_eq!(e.last_written, None, "外部改音量后不再沿用控制器缓存");
        assert_eq!(e.apply_lease("settings", Some(1)), Err("noLease"));
        assert_eq!(e.apply_lease("settings", Some(2)), Err("noLease"));
    }

    #[test]
    fn fade_steps_are_monotonic_bounded_and_hit_endpoints() {
        let out = fade_steps(80, 56, FADE_STEPS);
        assert_eq!(out.first().copied(), Some(80));
        assert_eq!(out.last().copied(), Some(56));
        assert!(out.len() >= 4 && out.len() <= FADE_STEPS + 1, "{out:?}");
        for w in out.windows(2) {
            assert!(w[1] <= w[0], "淡出必须单调不升：{out:?}");
        }
        // 按 dB 平滑：相邻步的 dB 差不应出现硬切大跳。
        let db: Vec<f32> = out.iter().map(|&v| tts_queue::mpv_gain_db(v)).collect();
        let total = (db[0] - *db.last().unwrap()).abs();
        let max_step = db.windows(2).map(|w| (w[0] - w[1]).abs()).fold(0.0f32, f32::max);
        assert!(max_step <= total * 0.45 + 0.5, "dB={db:?} max_step={max_step}");
        // 淡入方向对称，端点精确。
        let up = fade_steps(56, 80, FADE_STEPS);
        assert_eq!(up.first().copied(), Some(56));
        assert_eq!(up.last().copied(), Some(80));
        for w in up.windows(2) {
            assert!(w[1] >= w[0], "{up:?}");
        }
        assert_eq!(fade_steps(60, 60, FADE_STEPS), vec![60]);
        // 淡入淡出时长在 80–150 ms 约束内。
        assert!((80..=150).contains(&FADE_MS));
    }

    #[test]
    fn different_owner_is_rejected_without_overriding() {
        let mut s = VolumeState::default();
        let _ = s.acquire_decision("translation", 25, Some(80));
        assert_eq!(
            s.acquire_decision("voice", 25, Some(20)),
            AcquireDecision::OwnerConflict {
                owner: "translation".into(),
                version: 1
            }
        );
        assert_eq!(s.owner.as_deref(), Some("translation"));
        assert_eq!(s.conflicts, 1);
    }

    #[test]
    fn release_matches_owner_and_version() {
        let mut s = VolumeState::default();
        let _ = s.acquire_decision("voice", 25, Some(80));
        assert_eq!(
            s.release_decision("voice", Some(1), Some(56)),
            ReleaseDecision::Write { version: 1, to: 80 }
        );
        assert!(s.owner.is_none());
        assert_eq!(s.restores, 1);
        assert_eq!(
            s.release_decision("voice", Some(1), Some(80)),
            ReleaseDecision::NoLease { version: 1 }
        );
    }

    #[test]
    fn stale_version_or_foreign_owner_is_guarded() {
        let mut s = VolumeState::default();
        let _ = s.acquire_decision("voice", 25, Some(80));
        assert_eq!(s.external_change("volume", Some(55)), 2);
        // external_change 已清租约：持旧令牌的恢复请求直接 no-op，绝不覆盖用户新值。
        assert_eq!(
            s.release_decision("voice", Some(1), Some(55)),
            ReleaseDecision::NoLease { version: 2 }
        );
        assert_eq!(s.guarded, 1);
        // 租约仍在但令牌已过期的防御分支。
        let _ = s.acquire_decision("voice", 25, Some(55));
        s.version += 1;
        assert_eq!(
            s.release_decision("voice", Some(2), Some(14)),
            ReleaseDecision::Guarded {
                version: 3,
                reason: "versionMismatch"
            }
        );
        assert_eq!(s.guarded, 2);
        let _ = s.acquire_decision("voice", 25, Some(55));
        assert_eq!(
            s.release_decision("translation", None, Some(14)),
            ReleaseDecision::Guarded {
                version: 3,
                reason: "ownerMismatch"
            }
        );
    }

    #[test]
    fn user_volume_change_during_duck_is_never_overwritten() {
        let mut s = VolumeState::default();
        let _ = s.acquire_decision("voice", 25, Some(80));
        // 用户把音量调到 60（不是 ducked 目标 56）。
        assert_eq!(
            s.release_decision("voice", Some(1), Some(60)),
            ReleaseDecision::Guarded {
                version: 1,
                reason: "externalVolumeChange"
            }
        );
        assert_eq!(s.restores, 0);
        assert_eq!(s.guarded, 1);
    }

    #[test]
    fn no_player_and_zero_volume_do_not_write() {
        let mut s = VolumeState::default();
        assert_eq!(
            s.acquire_decision("voice", 25, None),
            AcquireDecision::NoPlayer
        );
        assert_eq!(
            s.acquire_decision("voice", 25, Some(0)),
            AcquireDecision::NoPlayer
        );
        assert_eq!(s.leases, 0);
    }

    #[test]
    fn session_switch_bumps_version_and_clears_lease() {
        let mut s = VolumeState::default();
        let _ = s.acquire_decision("translation", 25, Some(100));
        assert_eq!(s.external_change("sessionSwitch", Some(100)), 2);
        assert!(s.owner.is_none());
        assert_eq!(
            s.release_decision("translation", Some(1), Some(100)),
            ReleaseDecision::NoLease { version: 2 }
        );
    }
}
