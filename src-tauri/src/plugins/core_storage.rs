//! com.fluxhub.core.storage —— storage_provider 缝（S1.7，§8.2 #3）。
//! 内核 SQLite 已由 kernel::storage 承载；本插件是 storage 缝的 core 归属。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use std::any::Any;

pub const MANIFEST_JSON: &str = r#"{
  "id": "com.fluxhub.core.storage",
  "name": "内核存储",
  "version": "0.6.0",
  "category": "storage_provider",
  "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
  "runtime": "builtin",
  "trust_level": "official",
  "permissions": ["local_config"],
  "contributes": {
    "seams": ["storage_provider"],
    "slots": ["storage_provider"],
    "actions": []
  }
}"#;

pub struct CoreStorage {
    manifest: Manifest,
}

impl CoreStorage {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("core.storage manifest"),
        }
    }
}

impl Default for CoreStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CoreStorage {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.fluxhub.core.storage",
            "storage_provider:ready",
            serde_json::json!({ "sqlite": "3.45+ bundled" }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}
