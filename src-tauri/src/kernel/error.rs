//! 内核错误码（含 E_KERNEL_INVARIANT，§7A.11）。
#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    #[error("E_MANIFEST_INVALID: {0}")]
    ManifestInvalid(String),
    #[error("E_SLOT_NOT_WHITELISTED: {0}")]
    SlotNotWhitelisted(String),
    #[error("E_PERMISSION_DENIED: {0}")]
    PermissionDenied(String),
    #[error("E_KERNEL_INVARIANT: {0}")]
    KernelInvariant(String),
    #[error("E_DEPENDENCY_CYCLE")]
    DependencyCycle,
    #[error("E_DEPENDENCY_MISSING: {0}")]
    DependencyMissing(String),
    #[error("E_CONFLICT: {0}")]
    Conflict(String),
    #[error("E_STORAGE: {0}")]
    Storage(String),
    #[error("E_PLUGIN_NOT_FOUND: {0}")]
    PluginNotFound(String),
}
