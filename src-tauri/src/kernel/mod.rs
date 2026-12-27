//! 内核模块聚合。
pub mod arbitration;
pub mod device_profile;
pub mod error;
pub mod event_bus;
pub mod input;
pub mod installer;
pub mod manifest;
pub mod registry;
pub mod script;
pub mod slots;
pub mod storage;
pub mod topo;
pub mod zip_reader;

pub use arbitration::{resolve_handler, HandlerCandidate, SourcePreemption};
pub use device_profile::{DeviceProfile, InputMode, ProfileAction, T7Report};
pub use error::KernelError;
pub use event_bus::{classify_topic, Event, EventBus, EventPriority, QueueStats};
pub use input::{Action, CoreAction, InputRouter, SourceMark};
pub use manifest::{Manifest, TrustLevel};
pub use registry::{Host, Plugin, Registry};
pub use script::{ScriptError, ScriptHost, ScriptLimits, ScriptPlugin};
pub use storage::{
    DownloadTaskRow, FileProbe, InspectionReport, OfflineMediaRow, RealFileProbe, SizeMismatch,
    Storage,
};
pub use topo::TopoGraph;

/// 当前 Unix 毫秒时间戳（墙钟；取不到时钟时回 0）。
///
/// 内核侧唯一一份时钟口径：事件总线、崩溃钩子、`host_api` 的时间戳都走这里。
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// FNV-1a 64 位哈希：为频道/候选/源/本地条目生成稳定 id（各插件共用一份口径）。
pub fn fxhash(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}

/// 小写十六进制 sha256（市场索引/包校验、派生缓存键共用同一实现，避免算法漂移）。
pub fn sha256_hex(data: impl AsRef<[u8]>) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data.as_ref());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
