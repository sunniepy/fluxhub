//! P0 severe fault producers (disk critically low / critical component damaged).
//!
//! Design: FluxHub generic announcement design v0.2 review, tables 4 and 6.
//! Boundary:
//! - One P0 submit per "normal -> fault" edge: P0 bypasses dedup and rate limit, so repeating it
//!   every tick while the fault persists would flood the queue. Re-arm only after recovery.
//! - Sampling runs on a background thread (`fluxhub-fault-monitor`); business paths never block.
//! - First check waits for the frontend event subscription (`native_event_probe`), otherwise
//!   `announcement:visual` could fire before the page listens and the OSD would be lost.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

/// Free space below this marks the volume critically low (512 MiB).
pub const DISK_CRITICAL_FREE_BYTES: u64 = 512 * 1024 * 1024;
/// Free space at or above this clears a critical state and re-arms the latch (1 GiB).
pub const DISK_RECOVER_FREE_BYTES: u64 = 1024 * 1024 * 1024;
/// A real PE component (mpv / ffmpeg) is never smaller than this; smaller means truncated.
pub const MIN_COMPONENT_BYTES: u64 = 1024 * 1024;
pub const DEFAULT_POLL_MS: u64 = 60_000;
pub const MIN_POLL_MS: u64 = 200;
pub const MAX_POLL_MS: u64 = 600_000;
/// Resolving component paths spawns `where.exe`; re-check every 5 ticks after the first one
/// (startup check + roughly every 5 minutes with the default poll).
pub const COMPONENT_CHECK_EVERY_TICKS: u32 = 5;
pub const PAGE_READY_WAIT_MS: u64 = 30_000;

static STARTED: AtomicBool = AtomicBool::new(false);
static PAGE_READY: AtomicBool = AtomicBool::new(false);

/// Frontend event subscription is ready (`native_event_probe` invoked).
pub fn note_page_ready() {
    PAGE_READY.store(true, Ordering::SeqCst);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskSample {
    pub free_bytes: u64,
    pub total_bytes: u64,
}

/// Schmitt trigger: low threshold to enter critical, high threshold to clear it.
pub fn disk_critical_after(prev_critical: bool, free_bytes: u64) -> bool {
    if prev_critical {
        free_bytes < DISK_RECOVER_FREE_BYTES
    } else {
        free_bytes < DISK_CRITICAL_FREE_BYTES
    }
}

/// Edge latch: `observe` returns true only on the transition normal -> fault.
#[derive(Debug, Default, Clone, Copy)]
pub struct EdgeLatch {
    active: bool,
}

impl EdgeLatch {
    pub fn new() -> Self {
        Self { active: false }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn observe(&mut self, faulted: bool) -> bool {
        let fire = faulted && !self.active;
        self.active = faulted;
        fire
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentHealth {
    Ok,
    Missing,
    Damaged,
}

impl ComponentHealth {
    pub fn is_ok(self) -> bool {
        matches!(self, ComponentHealth::Ok)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ComponentHealth::Ok => "ok",
            ComponentHealth::Missing => "missing",
            ComponentHealth::Damaged => "damaged",
        }
    }
}

/// Check one component: present, >= MIN_COMPONENT_BYTES, starts with PE magic `MZ`.
pub fn inspect_file(path: &Path) -> ComponentHealth {
    let Ok(meta) = std::fs::metadata(path) else {
        return ComponentHealth::Missing;
    };
    if !meta.is_file() {
        return ComponentHealth::Missing;
    }
    if meta.len() < MIN_COMPONENT_BYTES {
        return ComponentHealth::Damaged;
    }
    let mut two = [0u8; 2];
    match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut two)) {
        Ok(()) if &two == b"MZ" => ComponentHealth::Ok,
        _ => ComponentHealth::Damaged,
    }
}

pub fn resolve_health(found: Option<PathBuf>) -> ComponentHealth {
    match found {
        None => ComponentHealth::Missing,
        Some(p) => inspect_file(&p),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentReport {
    pub mpv: ComponentHealth,
    pub ffmpeg: ComponentHealth,
}

impl ComponentReport {
    pub fn any_bad(&self) -> bool {
        !self.mpv.is_ok() || !self.ffmpeg.is_ok()
    }

    pub fn describe(&self) -> String {
        format!("mpv={} ffmpeg={}", self.mpv.as_str(), self.ffmpeg.as_str())
    }
}

pub fn current_component_report() -> ComponentReport {
    ComponentReport {
        mpv: resolve_health(crate::engine::find_mpv()),
        ffmpeg: resolve_health(crate::relay::find_ffmpeg()),
    }
}

fn parse_free_mb(raw: Option<&str>) -> Option<u64> {
    raw?.trim().parse::<u64>().ok().map(|mb| mb.saturating_mul(1024 * 1024))
}

fn override_free_bytes() -> Option<u64> {
    parse_free_mb(std::env::var("FLUXHUB_FAULT_FREE_MB").ok().as_deref())
}

pub fn effective_poll_ms(raw: Option<&str>) -> u64 {
    match raw.map(|s| s.trim().parse::<u64>()) {
        Some(Ok(v)) => v.clamp(MIN_POLL_MS, MAX_POLL_MS),
        _ => DEFAULT_POLL_MS,
    }
}

pub fn poll_ms() -> u64 {
    let raw = std::env::var("FLUXHUB_FAULT_POLL_MS").ok();
    effective_poll_ms(raw.as_deref())
}

#[cfg(windows)]
fn space_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let d = PathBuf::from(local).join("fluxhub");
        if d.is_dir() {
            return d;
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

#[cfg(windows)]
fn query_free_space(dir: &Path) -> Option<DiskSample> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free as *mut u64,
            &mut total as *mut u64,
            &mut total_free as *mut u64,
        )
    };
    if ok == 0 || total == 0 {
        return None;
    }
    Some(DiskSample { free_bytes: free, total_bytes: total })
}

/// Sample available space on the volume that holds the user data dir (override via env for tests).
pub fn sample_disk() -> Option<DiskSample> {
    if let Some(free) = override_free_bytes() {
        let total = 100 * 1024 * 1024 * 1024u64;
        return Some(DiskSample { free_bytes: free, total_bytes: total.max(free) });
    }
    #[cfg(windows)]
    {
        query_free_space(&space_dir())
    }
    #[cfg(not(windows))]
    {
        None
    }
}


const MIB: u64 = 1024 * 1024;

fn check_disk_tick(latch: &mut EdgeLatch) {
    let prev = latch.active();
    let Some(sample) = sample_disk() else {
        return;
    };
    let critical = disk_critical_after(prev, sample.free_bytes);
    let fire = latch.observe(critical);
    if fire {
        fluxhub::elog!(
            "[fault] kind=disk_low action=Detect freeMb={} totalMb={} thresholdMb={}",
            sample.free_bytes / MIB,
            sample.total_bytes / MIB,
            DISK_CRITICAL_FREE_BYTES / MIB
        );
        crate::announce_producer::disk_low("");
    } else if prev && !critical {
        fluxhub::elog!(
            "[fault] kind=disk_low action=Recover freeMb={} recoverMb={}",
            sample.free_bytes / MIB,
            DISK_RECOVER_FREE_BYTES / MIB
        );
    }
}

fn check_component_tick(latch: &mut EdgeLatch) {
    let report = current_component_report();
    let bad = report.any_bad();
    let prev = latch.active();
    let fire = latch.observe(bad);
    if fire {
        let desc = report.describe();
        fluxhub::elog!("[fault] kind=component_fault action=Detect {desc}");
        crate::announce_producer::component_fault("");
    } else if prev && !bad {
        let desc = report.describe();
        fluxhub::elog!("[fault] kind=component_fault action=Recover {desc}");
    }
}

fn run() {
    let start = std::time::Instant::now();
    while !PAGE_READY.load(Ordering::SeqCst) {
        if start.elapsed() >= Duration::from_millis(PAGE_READY_WAIT_MS) {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(150));
    let poll = poll_ms();
    let mut disk_latch = EdgeLatch::new();
    let mut comp_latch = EdgeLatch::new();
    let mut tick: u32 = 0;
    loop {
        tick = tick.wrapping_add(1);
        check_disk_tick(&mut disk_latch);
        if tick % COMPONENT_CHECK_EVERY_TICKS == 1 {
            check_component_tick(&mut comp_latch);
        }
        thread::sleep(Duration::from_millis(poll));
    }
}

pub fn install() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    fluxhub::elog!("[fault] monitor started pollMs={}", poll_ms());
    if let Some(free) = override_free_bytes() {
        fluxhub::elog!("[fault] test override freeMb={}", free / MIB);
    }
    let _ = thread::Builder::new()
        .name("fluxhub-fault-monitor".into())
        .spawn(run);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch_big(name: &str, head: &[u8], len: u64) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fluxhub-fault-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join(name);
        let mut f = std::fs::File::create(&p).unwrap();
        use std::io::Write;
        f.write_all(head).unwrap();
        if len > head.len() as u64 {
            f.set_len(len).unwrap();
        }
        p
    }

    #[test]
    fn disk_hysteresis_uses_enter_and_recover_thresholds() {
        assert!(!disk_critical_after(false, DISK_CRITICAL_FREE_BYTES));
        assert!(disk_critical_after(false, DISK_CRITICAL_FREE_BYTES - 1));
        assert!(!disk_critical_after(false, 600 * MIB));
        assert!(disk_critical_after(true, 600 * MIB));
        assert!(disk_critical_after(true, DISK_RECOVER_FREE_BYTES - 1));
        assert!(!disk_critical_after(true, DISK_RECOVER_FREE_BYTES));
    }

    #[test]
    fn edge_latch_fires_once_and_rearms_after_recovery() {
        let mut l = EdgeLatch::new();
        assert!(l.observe(true));
        assert!(!l.observe(true));
        assert!(!l.observe(false));
        assert!(!l.observe(false));
        assert!(l.observe(true));
        assert!(!l.observe(true));
    }

    #[test]
    fn inspect_file_classifies_missing_small_bad_magic_and_valid_pe() {
        let missing = Path::new("Z://no//such//component.exe");
        assert_eq!(inspect_file(missing), ComponentHealth::Missing);
        let small = touch_big("small.exe", b"MZ", 1024);
        assert_eq!(inspect_file(&small), ComponentHealth::Damaged);
        let bad = touch_big("bad.exe", b"NO", MIN_COMPONENT_BYTES + 2);
        assert_eq!(inspect_file(&bad), ComponentHealth::Damaged);
        let ok = touch_big("ok.exe", b"MZ", MIN_COMPONENT_BYTES + 2);
        assert_eq!(inspect_file(&ok), ComponentHealth::Ok);
        let _ = std::fs::remove_file(&small);
        let _ = std::fs::remove_file(&bad);
        let _ = std::fs::remove_file(&ok);
    }

    #[test]
    fn component_report_any_bad_and_describe() {
        let ok = ComponentReport { mpv: ComponentHealth::Ok, ffmpeg: ComponentHealth::Ok };
        assert!(!ok.any_bad());
        assert_eq!(ok.describe(), "mpv=ok ffmpeg=ok");
        let bad = ComponentReport {
            mpv: ComponentHealth::Damaged,
            ffmpeg: ComponentHealth::Missing,
        };
        assert!(bad.any_bad());
        assert_eq!(bad.describe(), "mpv=damaged ffmpeg=missing");
    }

    #[test]
    fn poll_ms_override_is_clamped() {
        assert_eq!(effective_poll_ms(None), DEFAULT_POLL_MS);
        assert_eq!(effective_poll_ms(Some("500")), 500);
        assert_eq!(effective_poll_ms(Some("1")), MIN_POLL_MS);
        assert_eq!(effective_poll_ms(Some("99999999")), MAX_POLL_MS);
        assert_eq!(effective_poll_ms(Some("oops")), DEFAULT_POLL_MS);
    }

    #[test]
    fn free_mb_override_parses_to_bytes() {
        assert_eq!(parse_free_mb(Some("128")), Some(128 * MIB));
        assert_eq!(parse_free_mb(Some(" 0 ")), Some(0));
        assert_eq!(parse_free_mb(Some("abc")), None);
        assert_eq!(parse_free_mb(None), None);
    }
}
