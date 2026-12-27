//! com.acme.g23pro —— G23 Pro 遥控器具名 profile（D8 / §7A.11）。
//! 实机 47 物理键坐实（商品页按键功能图逐键核对）；校准仅剩 2 项：
//! ① 全部物理键 HID 码值（含双模键 remote/airmouse 两套 report）；
//! ② 红/绿/黄/蓝四色学习键的学习对象。
//! CC/CH± 实机无物理键 → `unbound` 动作声明，不计入覆盖率但必须有 handler。
use crate::kernel::device_profile::DeviceProfile;
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use std::any::Any;

pub const MANIFEST_JSON: &str = include_str!("../../../plugins/acme.g23pro/flux.plugin.json");

/// 实机物理键清单（47 键）——T7 覆盖率的分母，来自商品页按键功能图逐键核对。
pub const PHYSICAL_KEYS: &[&str] = &[
    // 顶部
    "power",
    "ir_learn_1",
    "ir_learn_2",
    "learn_red",
    "learn_green",
    "learn_yellow",
    "learn_blue",
    // 数字区
    "digit_1",
    "digit_2",
    "digit_3",
    "digit_4",
    "digit_5",
    "digit_6",
    "digit_7",
    "digit_8",
    "digit_9",
    "digit_0",
    "menu_backlight",
    "percent_shortcut",
    "backspace",
    // 飞鼠区
    "flymouse_switch",
    "mouse_left",
    "mouse_middle",
    "mouse_right",
    "wheel",
    // 方向区
    "esc",
    "ok_enter",
    "arrow_up",
    "arrow_down",
    "arrow_left",
    "arrow_right",
    "back_key",
    "home_key",
    // 中间
    "voice",
    "vol_up",
    "vol_down",
    "mute",
    "page_up",
    "page_down",
    "space",
    // 底部
    "media_prev",
    "media_play_pause",
    "media_next",
    // Windows 组合键（系统级）
    "win_tab",
    "win_d",
    "win_e",
    "win_x",
];

/// G23 Pro 的四条唯一裁定（§7A.11），供门禁测试逐条核对。
pub const RULINGS: &[(&str, &str)] = &[
    (
        "ruling_1",
        "Esc = back（浮层态为 back 的子行为，不新增 close_overlay）",
    ),
    ("ruling_2", "退格 = back（输入态退格，非输入态返回上一级）"),
    (
        "ruling_3",
        "空格 = confirm（播放器上下文由 player 解释为播放暂停）",
    ),
    (
        "ruling_4",
        "静音 = x.fluxhub.player.volume_mute（键盘 M 键同步归一）",
    ),
];

pub struct G23Pro {
    manifest: Manifest,
}

impl G23Pro {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("g23pro manifest"),
        }
    }

    /// 解析内嵌 profile（打包即校验）。
    pub fn profile(&self) -> Result<DeviceProfile, KernelError> {
        let raw = &self.manifest.contributes.device_profiles[0];
        DeviceProfile::parse(raw)
    }

    /// 实机无 CC/CH± 物理键：unbound 动作声明清单（必须有 handler）。
    pub fn unbound_actions(&self) -> Vec<(String, String)> {
        self.manifest
            .contributes
            .actions
            .iter()
            .filter(|a| a.unbound)
            .map(|a| (a.name.clone(), a.handler.clone()))
            .collect()
    }
}

impl Default for G23Pro {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for G23Pro {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.acme.g23pro",
            "device_profile:ready",
            serde_json::json!({ "model": "G23 Pro", "keys": PHYSICAL_KEYS.len() }),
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
