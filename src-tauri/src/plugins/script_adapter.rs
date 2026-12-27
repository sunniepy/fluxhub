//! S3-E 脚本插件适配器：把 `runtime: "quickjs"` 的插件接进内核注册表。
//!
//! 没有这一层，脚本宿主只是一个「能跑 JS 的库」——插件清单里的 `runtime` 字段
//! 仍然没人认领，D0「三种适配器实现同一 trait」就落不了地。
//!
//! 关键设计：
//! - **动作白名单来自 manifest**，不是脚本自己声明（脚本不能给自己扩权）；
//! - **启用即编译校验**，脚本语法错在 enable 阶段就失败，而不是等用户按键；
//! - 脚本异常转成 `KernelError` 返回给调用方，绝不让宿主 panic。
use crate::kernel::error::KernelError;
use crate::kernel::event_bus::EventBus;
use crate::kernel::manifest::{Manifest, Runtime};
use crate::kernel::registry::{Host, Plugin};
use crate::kernel::script::{ScriptError, ScriptHost, ScriptLimits, ScriptPlugin};
use std::any::Any;

pub const DEFAULT_LIMITS: ScriptLimits = ScriptLimits {
    memory_bytes: 8 * 1024 * 1024,
    stack_bytes: 256 * 1024,
    timeout: std::time::Duration::from_millis(100),
};

/// 一个 quickjs 运行时插件。
pub struct ScriptAdapter {
    manifest: Manifest,
    inner: ScriptPlugin,
    host: ScriptHost,
    enabled: bool,
}

impl ScriptAdapter {
    /// 从「清单 + 源码」构造。清单必须是 `runtime: "quickjs"`，否则拒装
    /// （否则内置插件会被错误地当成脚本插件，行为完全不对）。
    pub fn new(manifest: Manifest, source: &str) -> Result<Self, KernelError> {
        if manifest.runtime != Runtime::QuickJs {
            return Err(KernelError::ManifestInvalid(format!(
                "E_RUNTIME_MISMATCH: {} 声明 {:?}，脚本适配器只接 quickjs",
                manifest.id, manifest.runtime
            )));
        }
        let allowed: Vec<String> = manifest
            .contributes
            .actions
            .iter()
            .map(|a| a.name.clone())
            .collect();
        let inner = ScriptPlugin {
            id: manifest.id.clone(),
            source: source.to_string(),
            allowed_actions: allowed,
        };
        Ok(Self {
            manifest,
            inner,
            host: ScriptHost::new(DEFAULT_LIMITS),
            enabled: false,
        })
    }

    pub fn allowed_actions(&self) -> &[String] {
        &self.inner.allowed_actions
    }

    /// 派发一次动作给脚本。未启用 / 未声明 / 脚本报错都返回 `Err`，不 panic。
    pub fn dispatch(&self, action: &str, payload: &str) -> Result<Option<String>, ScriptError> {
        if !self.enabled {
            return Err(ScriptError::NotAllowed(format!("{action}（插件未启用）")));
        }
        self.host
            .call(&self.inner, action, payload)
            .map(|o| o.value)
    }
}

fn to_kernel(e: ScriptError, id: &str) -> KernelError {
    KernelError::ManifestInvalid(format!("{id}: {e}"))
}

impl Plugin for ScriptAdapter {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        // 编译校验前置：语法错在这里暴露，而不是在用户按键时。
        self.host
            .compile_only(&self.inner)
            .map_err(|e| to_kernel(e, &self.manifest.id))?;
        self.enabled = true;
        emit_enabled(host.events, &self.manifest.id, true);
        Ok(())
    }

    fn on_disable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        self.enabled = false;
        emit_enabled(host.events, &self.manifest.id, false);
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

fn emit_enabled(bus: &EventBus, id: &str, on: bool) {
    bus.emit(
        id,
        if on {
            "script:enabled"
        } else {
            "script:disabled"
        },
        serde_json::json!({ "id": id }),
    );
}

// QuickJS 宿主跨平台：Linux / Windows 都跑同一份执行期用例。
#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::registry::Registry;

    const MANIFEST: &str = r#"{
      "id": "com.acme.script.demo",
      "name": "脚本示例",
      "version": "0.1.0",
      "category": "ui_extension",
      "entry": "entry/main.js",
      "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
      "runtime": "quickjs",
      "trust_level": "unsigned",
      "permissions": [],
      "contributes": {
        "seams": [],
        "slots": [],
        "actions": [
          { "name": "x.acme.script.demo.ping", "handler": "com.acme.script.demo.ping" }
        ]
      }
    }"#;

    fn adapter(src: &str) -> Result<ScriptAdapter, KernelError> {
        let m: Manifest = serde_json::from_str(MANIFEST).expect("manifest");
        ScriptAdapter::new(m, src)
    }

    #[test]
    fn rejects_non_quickjs_manifest() {
        let json = MANIFEST.replace("\"quickjs\"", "\"builtin\"");
        let m: Manifest = serde_json::from_str(&json).unwrap();
        assert!(ScriptAdapter::new(m, "").is_err(), "runtime 不匹配必须拒装");
    }

    #[test]
    fn whitelist_comes_from_manifest() {
        let a = adapter("globalThis.onAction = () => 'x';").unwrap();
        assert_eq!(
            a.allowed_actions(),
            &["x.acme.script.demo.ping".to_string()]
        );
    }

    #[test]
    fn enable_compiles_and_disable_flips_flag() {
        let src = "globalThis.onAction = () => 'ok';";
        let mut reg = Registry::new().unwrap();
        reg.load(Box::new(adapter(src).unwrap())).expect("load");
        let id = "com.acme.script.demo";
        assert!(reg.is_enabled(id));
        reg.disable(id).unwrap();
        assert!(!reg.is_enabled(id));
    }

    #[test]
    fn broken_script_fails_on_enable_not_on_keypress() {
        let mut reg = Registry::new().unwrap();
        let bad = adapter("globalThis.onAction = function ( {").unwrap();
        assert!(
            reg.load(Box::new(bad)).is_err(),
            "语法错必须在 enable 阶段就失败"
        );
    }

    #[test]
    fn dispatch_after_enable_returns_script_value() {
        let src = "globalThis.onAction = (a, p) => a + ':' + p;";
        let a = adapter(src).unwrap();
        let mut reg = Registry::new().unwrap();
        let id = "com.acme.script.demo".to_string();
        reg.load(Box::new(a)).expect("load");
        let p = reg.plugin_mut(&id).unwrap();
        let a = p.as_any().downcast_mut::<ScriptAdapter>().expect("adapter");
        assert_eq!(
            a.dispatch("x.acme.script.demo.ping", "7")
                .unwrap()
                .as_deref(),
            Some("x.acme.script.demo.ping:7")
        );
        assert!(
            a.dispatch("confirm", "{}").is_err(),
            "未在 manifest 声明的动作必须被拒"
        );
    }
}
