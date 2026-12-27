//! Slot 白名单（单一来源；对应规格 §4.9 `just gen:slots` 的内核侧）。
//! 新增 Slot 必须改此处并同步 `src/lib/types/slots.ts`，`just check` 校验一致。

/// Slot 白名单：内核 10 类基础 + AI 六类（§8.3）+ 设备/动作/控制条/阅读。
pub const SLOT_WHITELIST: &[&str] = &[
    // 基础能力缝
    "play_engine",
    "source_provider",
    "storage_provider",
    "input_provider",
    "theme",
    "view",
    "seam:subtitle",
    "translate_provider",
    "tts_provider",
    "epg_provider",
    "download_provider",
    "book_source_provider",
    "book_renderer",
    // UI 注入类
    "control_action",
    "device",
    "action",
    // AI 六类（§8.3 插件化）
    "asr_provider",
    "ai_summary_provider",
    "ai_vocab_provider",
    "intent_provider",
];

/// 核心 14 动作（§7A.8，唯一集合）。core 内置插件可直接映射；
/// 其他插件只能声明 `x.<namespace>.*` 命名空间动作。
pub const CORE_ACTIONS: &[&str] = &[
    "nav_up",
    "nav_down",
    "nav_left",
    "nav_right",
    "confirm",
    "back",
    "menu",
    "home",
    "page_next",
    "page_prev",
    "volume_up",
    "volume_down",
    "focus_reset",
    "voice_trigger",
];

pub fn is_core_action(name: &str) -> bool {
    CORE_ACTIONS.contains(&name)
}

/// 白名单校验：宿主桥只解析已知 slot，未知名一律拒绝。
///
/// 不做「宽松接受」——插槽名拼错本该立刻报错，否则前端拿到空数组会静默渲染成空控制条，
/// 排查时又要从「为什么没按钮」倒推回「名字打错一个字母」。
pub fn is_known_slot(name: &str) -> bool {
    SLOT_WHITELIST.contains(&name)
}

/// 内核不变量：输入来源抢占链（D0 唯一书面例外，备案 K-008）。
/// 插件只能贡献 profile，不得改链；`set_source_preemption` 仅内核可调用。
pub const SOURCE_PREEMPTION_CHAIN: &[&str] =
    &["voice", "serial", "http-remote", "dpad", "touch", "pointer"];

// ===================== SlotRegistry（§4.9.3 / §4.9.4） =====================
//
// 内核是插槽容器：插件只往插槽里填，业务层只读 `resolve()`。
// 仲裁键固定为 `(user_pin>0, priority, id, key)`——结果确定、不随机、不报错。

use crate::kernel::device_profile::InputMode;
use std::collections::HashMap;

/// 单占槽：只取仲裁首位（`theme`/`skeleton_panel`/`device`）。
pub const SINGLE_OCCUPY: &[&str] = &["theme", "skeleton_panel", "device"];

/// `control_action` 恒取前 5，其余进 280px「更多」浮层（§4.9.4）。
pub const CONTROL_ACTION_VISIBLE: usize = 5;
/// 浮层宽度（§4.9.4 / §9.7.3）。
pub const OVERFLOW_PANEL_W: f64 = 280.0;

/// 插槽上下文（§4.9.1）：断点 / 输入模式 / 平台 / 洞矩形。
#[derive(Debug, Clone, PartialEq)]
pub struct SlotContext {
    pub breakpoint: String,
    pub input_mode: InputMode,
    pub platform: String,
    /// 洞矩形 `(x, y, w, h)`：UI 注入类据此避让视频区。
    pub hole_rect: Option<(f64, f64, f64, f64)>,
}

impl Default for SlotContext {
    fn default() -> Self {
        Self {
            breakpoint: "md".into(),
            input_mode: InputMode::Remote,
            platform: "linux".into(),
            hole_rect: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlotContribution {
    pub slot: String,
    pub key: String,
    pub plugin_id: String,
    pub component: Option<String>,
    pub payload: Option<serde_json::Value>,
    pub priority: i32,
    pub when: Option<serde_json::Value>,
}

impl SlotContribution {
    pub fn new(slot: &str, key: &str, plugin_id: &str) -> Self {
        Self {
            slot: slot.into(),
            key: key.into(),
            plugin_id: plugin_id.into(),
            component: None,
            payload: None,
            priority: 0,
            when: None,
        }
    }

    pub fn with_priority(mut self, p: i32) -> Self {
        self.priority = p;
        self
    }

    pub fn with_component(mut self, c: &str) -> Self {
        self.component = Some(c.into());
        self
    }

    /// 由 manifest 的 `contributes.slots[]` 生成贡献（简写形式 key 取 slot 名）。
    pub fn from_decl(slot: &crate::kernel::manifest::SlotDecl, plugin_id: &str) -> Self {
        Self {
            slot: slot.slot().into(),
            key: slot.key().into(),
            plugin_id: plugin_id.into(),
            component: match slot {
                crate::kernel::manifest::SlotDecl::Full(f) => f.component.clone(),
                _ => None,
            },
            payload: match slot {
                crate::kernel::manifest::SlotDecl::Full(f) => f.payload.clone(),
                _ => None,
            },
            priority: slot.priority(),
            when: match slot {
                crate::kernel::manifest::SlotDecl::Full(f) => f.when.clone(),
                _ => None,
            },
        }
    }
}

/// 向宿主桥（前端）暴露的解析结果。
///
/// 前端只按 `component` 找本地组件、按 `plugin_id` 归属、按 `pinned` 标记用户置顶，
/// **不**拿到 `Box<dyn Plugin>`——插件对象永远留在内核里。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ResolvedSlot {
    pub slot: String,
    pub key: String,
    pub plugin_id: String,
    pub component: Option<String>,
    pub payload: Option<serde_json::Value>,
    pub priority: i32,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registration {
    Registered,
    /// 同 (slot,key,plugin_id) 重复注册：覆盖旧值，不算错误。
    Updated,
}

#[derive(Debug, Default)]
pub struct SlotRegistry {
    slots: HashMap<String, Vec<SlotContribution>>,
    /// slot -> 被 pin 的 plugin_id（`user_pin>0` 最高优先）。
    pins: HashMap<String, String>,
}

impl SlotRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, c: SlotContribution) -> Registration {
        let list = self.slots.entry(c.slot.clone()).or_default();
        if let Some(old) = list
            .iter_mut()
            .find(|x| x.key == c.key && x.plugin_id == c.plugin_id)
        {
            *old = c;
            return Registration::Updated;
        }
        list.push(c);
        Registration::Registered
    }

    /// 注册某插件在 manifest 里声明的全部 slot；返回条数。
    pub fn register_manifest(&mut self, m: &crate::kernel::manifest::Manifest) -> usize {
        let mut n = 0;
        for decl in &m.contributes.slots {
            self.register(SlotContribution::from_decl(decl, &m.id));
            n += 1;
        }
        n
    }

    /// 用户 pin：把某插件的贡献顶到该 slot 首位（§4.9.4）。
    pub fn pin(&mut self, slot: &str, plugin_id: &str) {
        self.pins.insert(slot.into(), plugin_id.into());
    }

    pub fn unpin(&mut self, slot: &str) {
        self.pins.remove(slot);
    }

    /// 注销：`key=None` 时撤该插件在该 slot 的全部贡献；返回撤销条数。
    pub fn unregister(&mut self, slot: &str, plugin_id: &str, key: Option<&str>) -> usize {
        let Some(list) = self.slots.get_mut(slot) else {
            return 0;
        };
        let before = list.len();
        list.retain(|c| !(c.plugin_id == plugin_id && key.is_none_or(|k| c.key == k)));
        let removed = before - list.len();
        if list.is_empty() {
            self.slots.remove(slot);
        }
        removed
    }

    /// 撤某插件在所有 slot 的贡献（卸载零残留用）；返回总条数。
    pub fn unregister_plugin(&mut self, plugin_id: &str) -> usize {
        let mut total = 0;
        let keys: Vec<String> = self.slots.keys().cloned().collect();
        for k in keys {
            total += self.unregister(&k, plugin_id, None);
        }
        total
    }

    /// 该 slot 的贡献数（含未命中 `when` 的）。
    pub fn len(&self, slot: &str) -> usize {
        self.slots.get(slot).map(|v| v.len()).unwrap_or(0)
    }

    pub fn is_empty(&self, slot: &str) -> bool {
        self.len(slot) == 0
    }

    /// 仲裁：`(user_pin>0, priority desc, plugin_id asc, key asc)`。
    ///
    /// `allowed` 为 `None` = 不过滤（内核默认口径）；给集合时只算集合内插件的贡献。
    /// 过滤必须发生在**截断之前**：`control_action` 只取前 5 条，先截后滤会让
    /// 停用一个插件把「第 6 条本来能顶上来」的动作一起吞掉。
    fn ordered_among(
        &self,
        slot: &str,
        ctx: &SlotContext,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Vec<ResolvedSlot> {
        let Some(list) = self.slots.get(slot) else {
            return Vec::new();
        };
        let pin = self.pins.get(slot);
        let mut out: Vec<ResolvedSlot> = list
            .iter()
            .filter(|c| allowed.is_none_or(|a| a.contains(&c.plugin_id)))
            .filter(|c| when_matches(c.when.as_ref(), ctx))
            .map(|c| ResolvedSlot {
                slot: c.slot.clone(),
                key: c.key.clone(),
                plugin_id: c.plugin_id.clone(),
                component: c.component.clone(),
                payload: c.payload.clone(),
                priority: c.priority,
                pinned: pin.is_some_and(|p| p == &c.plugin_id),
            })
            .collect();
        out.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.priority.cmp(&a.priority))
                .then(a.plugin_id.cmp(&b.plugin_id))
                .then(a.key.cmp(&b.key))
        });
        out
    }

    /// 业务层唯一读入口：单占槽取首位，多占槽全量（`control_action` 取前 5）。
    pub fn resolve(&self, slot: &str, ctx: &SlotContext) -> Vec<ResolvedSlot> {
        self.resolve_among(slot, ctx, None)
    }

    /// 只算 `allowed` 里插件的贡献（宿主用：禁用插件的声明保留，但不下发）。
    ///
    /// 传 `None` 等价于 [`Self::resolve`]——不传过滤就得全给，避免调用方
    /// 用空集合「不小心关掉所有插件」。
    pub fn resolve_among(
        &self,
        slot: &str,
        ctx: &SlotContext,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Vec<ResolvedSlot> {
        let mut v = self.ordered_among(slot, ctx, allowed);
        if SINGLE_OCCUPY.contains(&slot) {
            v.truncate(1);
        } else if slot == "control_action" {
            v.truncate(CONTROL_ACTION_VISIBLE);
        }
        v
    }

    /// `control_action` 第 6 条起进 280px「更多」浮层（§9.7.3）。
    pub fn overflow(&self, slot: &str, ctx: &SlotContext) -> Vec<ResolvedSlot> {
        self.overflow_among(slot, ctx, None)
    }

    /// 同 [`Self::overflow`]，但只算 `allowed` 里插件的贡献。
    pub fn overflow_among(
        &self,
        slot: &str,
        ctx: &SlotContext,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Vec<ResolvedSlot> {
        let v = self.ordered_among(slot, ctx, allowed);
        if slot == "control_action" && v.len() > CONTROL_ACTION_VISIBLE {
            v.into_iter().skip(CONTROL_ACTION_VISIBLE).collect()
        } else {
            Vec::new()
        }
    }
}

/// `when` 最小求值：只认 `breakpoint` / `inputMode` / `platform` 三个键，
/// 值为字符串或字符串数组；未声明该键即视为匹配（宽松，避免误伤旧清单）。
pub fn when_matches(when: Option<&serde_json::Value>, ctx: &SlotContext) -> bool {
    let Some(w) = when.and_then(|v| v.as_object()) else {
        return true;
    };
    let hit = |key: &str, actual: &str| -> bool {
        match w.get(key) {
            None => true,
            Some(serde_json::Value::String(s)) => s == actual,
            Some(serde_json::Value::Array(a)) => a.iter().any(|x| x.as_str() == Some(actual)),
            _ => true,
        }
    };
    let mode = match ctx.input_mode {
        InputMode::Remote => "remote",
        InputMode::AirMouse => "airmouse",
        InputMode::Windows => "windows",
        InputMode::All => "all",
    };
    hit("breakpoint", &ctx.breakpoint) && hit("inputMode", mode) && hit("platform", &ctx.platform)
}
