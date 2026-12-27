//! com.fluxhub.core.list-single —— view 缝（S2-F，§8.2 #6）。
//! 单列视图：焦点顺序 + 分页（page_next/page_prev），主区不重排。
use crate::kernel::error::KernelError;
use crate::kernel::event_bus::EventBus;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use std::any::Any;

pub const MANIFEST_JSON: &str = r#"{
  "id": "com.fluxhub.core.list-single",
  "name": "单列视图",
  "version": "0.6.0",
  "category": "ui_extension",
  "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
  "runtime": "builtin",
  "trust_level": "official",
  "permissions": [],
  "contributes": {
    "seams": ["view"],
    "slots": ["view"],
    "actions": [],
    "views": [ { "id": "single-column", "slot": "view" } ]
  }
}"#;

#[derive(Debug, Clone, PartialEq)]
pub struct SingleColumnView {
    pub items: Vec<String>,
    pub focus: usize,
    pub page_size: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    PageNext,
    PagePrev,
    Reset,
}

impl SingleColumnView {
    pub fn new(items: Vec<String>, page_size: usize) -> Self {
        Self {
            items,
            focus: 0,
            page_size: page_size.max(1),
        }
    }

    /// 导航：返回焦点是否变化。主区不重排，仅滚动窗口。
    pub fn nav(&mut self, n: Nav, events: &EventBus) -> bool {
        let old = self.focus;
        if self.items.is_empty() {
            return false;
        }
        match n {
            Nav::Up => self.focus = self.focus.saturating_sub(1),
            Nav::Down => self.focus = (self.focus + 1).min(self.items.len() - 1),
            Nav::PageNext => self.focus = (self.focus + self.page_size).min(self.items.len() - 1),
            Nav::PagePrev => self.focus = self.focus.saturating_sub(self.page_size),
            Nav::Reset => self.focus = 0,
        }
        let changed = self.focus != old;
        if changed {
            events.emit(
                "com.fluxhub.core.list-single",
                "view:focus",
                serde_json::json!({ "focus": self.focus, "item": self.items[self.focus] }),
            );
        }
        changed
    }

    /// 当前分页窗口（1-based 页码）。
    pub fn page(&self) -> usize {
        self.focus / self.page_size + 1
    }

    pub fn focused_item(&self) -> Option<&String> {
        self.items.get(self.focus)
    }
}

pub struct CoreListSingle {
    manifest: Manifest,
}

impl CoreListSingle {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("core.list-single manifest"),
        }
    }
}

impl Default for CoreListSingle {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CoreListSingle {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.fluxhub.core.list-single",
            "view:ready",
            serde_json::json!({ "view": "single-column" }),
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
