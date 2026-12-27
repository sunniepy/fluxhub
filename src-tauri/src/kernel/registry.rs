//! 插件注册表：加载/启用/禁用/卸载，生命周期 + 零残留（内核 7 项之一）。
use crate::kernel::error::KernelError;
use crate::kernel::event_bus::EventBus;
use crate::kernel::manifest::{self, Manifest, Permission, TrustLevel};
use crate::kernel::slots::{SlotRegistry, SLOT_WHITELIST};
use crate::kernel::storage::Storage;
use crate::kernel::topo::TopoGraph;
use std::any::Any;
use std::collections::HashSet;

/// 插件基 trait：所有 seam 实现经 as_any 下转型访问。
pub trait Plugin: Send {
    fn manifest(&self) -> &Manifest;
    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError>;
    fn on_disable(&mut self, host: &mut Host) -> Result<(), KernelError>;
    /// 彻底卸载时的资源级回收（§4.10.3）：撤销事件订阅、文件句柄、子进程、
    /// 系统注册等 `on_disable` 不覆盖的长生命周期资源。默认空实现——绝大多数插件
    /// （含 20 个 builtin）没有额外资源，`on_disable` + Drop 即够；只有持有子进程/
    /// 句柄的插件才覆写。与 `on_disable` 分离是为了让「停用→再启用」不丢资源，
    /// 而「卸载」能一次性清干净。
    fn on_unload(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }
    fn as_any(&mut self) -> &mut dyn Any;
}

pub struct Host<'a> {
    pub storage: &'a mut Storage,
    pub events: &'a EventBus,
}

pub struct Registry {
    plugins: Vec<Box<dyn Plugin>>,
    storage: Storage,
    events: EventBus,
    enabled: HashSet<String>,
    slots: SlotRegistry,
}

impl Registry {
    pub fn new() -> Result<Self, KernelError> {
        Ok(Self {
            plugins: Vec::new(),
            storage: Storage::open_in_memory()?,
            events: EventBus::new(),
            enabled: HashSet::new(),
            slots: SlotRegistry::new(),
        })
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    pub fn events(&self) -> &EventBus {
        &self.events
    }

    /// 宿主桥只读清单快照；不暴露 `Box<dyn Plugin>` 给 UI。
    pub fn manifests(&self) -> Vec<&Manifest> {
        self.plugins.iter().map(|p| p.manifest()).collect()
    }

    /// 插槽容器：业务层唯一读入口（§4.9.4）。
    pub fn slots(&self) -> &SlotRegistry {
        &self.slots
    }

    pub fn slots_mut(&mut self) -> &mut SlotRegistry {
        &mut self.slots
    }

    /// 装载插件：校验 manifest → slot 白名单 → 拓扑序启用。
    pub fn load(&mut self, plugin: Box<dyn Plugin>) -> Result<(), KernelError> {
        self.load_with(plugin, true)
    }

    /// 装载但保持禁用（安装流程 §4.10.2 步骤⑧：默认禁用）。
    pub fn load_disabled(&mut self, plugin: Box<dyn Plugin>) -> Result<(), KernelError> {
        self.load_with(plugin, false)
    }

    /// 升级/覆盖同 id 插件：先校验新插件（manifest / 插槽白名单 / 旧插件存在），
    /// 再把旧插件停用并换下、新插件按安装步骤⑧默认禁用装入，同时撤旧插槽贡献并登记新贡献。
    /// 返回旧插件原本是否启用（调用方决定更新后是否恢复启用）。
    ///
    /// 校验全部先于改动：新包不合法时旧插件原样保留（与九步安装「失败零副作用」一致）。
    pub fn replace_disabled(&mut self, plugin: Box<dyn Plugin>) -> Result<bool, KernelError> {
        let m = plugin.manifest().clone();
        manifest::validate(&m)?;
        for slot in &m.contributes.slots {
            if !SLOT_WHITELIST.contains(&slot.slot()) {
                return Err(KernelError::SlotNotWhitelisted(format!(
                    "{}: {}",
                    m.id,
                    slot.slot()
                )));
            }
        }
        let idx = self.index_of(&m.id)?;
        let was_enabled = self.enabled.contains(&m.id);
        if was_enabled {
            let old = &mut **self.plugins.get_mut(idx).unwrap();
            let mut host = Host {
                storage: &mut self.storage,
                events: &self.events,
            };
            old.on_disable(&mut host)?;
            self.enabled.remove(&m.id);
        }
        // 插槽贡献：旧声明撤掉，新声明随装载登记（禁用时保留声明，与 load_with 同口径）。
        self.slots.unregister_plugin(&m.id);
        self.slots.register_manifest(&m);
        self.plugins[idx] = plugin;
        Ok(was_enabled)
    }

    /// 装载插件：校验 manifest → slot 白名单 →（可选）拓扑序启用。
    pub fn load_with(
        &mut self,
        plugin: Box<dyn Plugin>,
        auto_enable: bool,
    ) -> Result<(), KernelError> {
        let m = plugin.manifest().clone();
        manifest::validate(&m)?;
        for slot in &m.contributes.slots {
            if !SLOT_WHITELIST.contains(&slot.slot()) {
                return Err(KernelError::SlotNotWhitelisted(format!(
                    "{}: {}",
                    m.id,
                    slot.slot()
                )));
            }
        }
        if self.plugins.iter().any(|p| p.manifest().id == m.id) {
            return Err(KernelError::ManifestInvalid(format!(
                "duplicate id: {}",
                m.id
            )));
        }
        // 插槽贡献跟随装载一起进入容器（禁用时保留声明，卸载时清空）。
        self.slots.register_manifest(&m);
        self.plugins.push(plugin);
        if auto_enable {
            self.reload_topo()?;
        }
        Ok(())
    }

    /// 重算拓扑序并按序启用已装插件（幂等）。
    ///
    /// 注意：这里**不做**「全量禁用再启用」。全量 teardown 是卸载/升级语义，
    /// 用在装载新插件上会误伤正在工作的插件——S2-E 真机上表现为：每装一个插件
    /// 都给播放引擎发一次 `stop`（引擎命令从 1 条涨到 12 条，播放被打断）。
    /// 拓扑序只决定「先启用谁」，已启用者保持原状。
    pub fn reload_topo(&mut self) -> Result<(), KernelError> {
        for id in self.topo_order()? {
            self.enable(&id)?;
        }
        Ok(())
    }

    pub fn enable(&mut self, id: &str) -> Result<(), KernelError> {
        if self.enabled.contains(id) {
            return Ok(());
        }
        let idx = self.index_of(id)?;
        let plugin = &mut **self.plugins.get_mut(idx).unwrap();
        let mut host = Host {
            storage: &mut self.storage,
            events: &self.events,
        };
        plugin.on_enable(&mut host)?;
        self.enabled.insert(id.into());
        Ok(())
    }

    pub fn disable(&mut self, id: &str) -> Result<(), KernelError> {
        if !self.enabled.contains(id) {
            return Ok(());
        }
        let idx = self.index_of(id)?;
        let plugin = &mut **self.plugins.get_mut(idx).unwrap();
        let mut host = Host {
            storage: &mut self.storage,
            events: &self.events,
        };
        plugin.on_disable(&mut host)?;
        self.enabled.remove(id);
        Ok(())
    }

    /// 彻底删除（§4.10.3）：禁用 + 清独立配置域 + 撤插槽贡献 + 移出注册表。
    /// 返回卸载后该 id 的残留条数（必须为 0）。
    ///
    /// 配置有两处落点，必须都清：`kv(ns = plugin_id)`（插件自己的缓存域）与
    /// `plugin_config(plugin_id)`（宿主管的那份参数）。只清一处，重装同名插件就会
    /// 读回上一轮的参数——这正是「零残留」要防的。
    pub fn uninstall(&mut self, id: &str) -> Result<usize, KernelError> {
        self.disable(id)?; // on_disable：逻辑停用（可逆）
        let idx = self.index_of(id)?;
        // on_unload：资源级回收（不可逆）。宿主借用结束后再动 storage/slots，
        // 避免同一时刻 &mut storage 被 Host 和 wipe 两处持有。
        {
            let plugin = &mut **self.plugins.get_mut(idx).unwrap();
            let mut host = Host {
                storage: &mut self.storage,
                events: &self.events,
            };
            plugin.on_unload(&mut host)?;
        }
        self.storage.wipe_namespace(id)?;
        self.storage.plugin_config_delete(id)?;
        self.slots.unregister_plugin(id);
        // 残留按「这个 id」算，不按全库：别的插件的配置不算这次的残留。
        let residue =
            self.storage.ns_count(id)? + self.storage.plugin_config_load(id)?.is_some() as usize;
        self.plugins.remove(idx);
        Ok(residue)
    }

    /// 运行时权限门禁（§4.10.5）：声明≠放行，每次调用再校验一次。
    ///
    /// - 未签名（`unsigned`）插件只允许 `ping`，其余方法一律拒绝；
    /// - `required` 非空时，插件必须在 manifest 里声明对应 permission。
    pub fn authorize(
        &self,
        id: &str,
        method: &str,
        required: Option<Permission>,
    ) -> Result<(), KernelError> {
        let plugin = self
            .plugins
            .iter()
            .find(|p| p.manifest().id == id)
            .ok_or_else(|| KernelError::PluginNotFound(id.into()))?;
        let m = plugin.manifest();
        if !self.enabled.contains(id) {
            return Err(KernelError::PermissionDenied(format!("{id}: not enabled")));
        }
        if matches!(m.trust_level, TrustLevel::Unsigned | TrustLevel::Tampered) && method != "ping"
        {
            return Err(KernelError::PermissionDenied(format!(
                "{id}: untrusted plugin may only call ping, got {method}"
            )));
        }
        if let Some(p) = required {
            if !m.permissions.contains(&p) {
                return Err(KernelError::PermissionDenied(format!(
                    "{id}: missing permission {}",
                    p.as_str()
                )));
            }
        }
        Ok(())
    }

    /// 禁用前后核心动作 diff（§8.2 门禁③）：启用中插件贡献的动作列表。
    pub fn contributed_actions(&self) -> Vec<(String, String)> {
        self.plugins
            .iter()
            .filter(|p| self.enabled.contains(&p.manifest().id))
            .flat_map(|p| {
                p.manifest()
                    .contributes
                    .actions
                    .iter()
                    .map(|a| (p.manifest().id.clone(), a.name.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// 当前**已启用**的播放驱动 id（贡献 `play_engine` seam 的插件）。
    ///
    /// 播放链的启用集判据只有这一处：壳的 `play_open` 与逻辑会话都要先问它，
    /// 停用了播放驱动就该明确拒绝，而不是界面灰了一条按钮、引擎照旧起。
    /// 只认 manifest 声明 + `enabled` 集合，不硬编码任何具体插件 id（D0）。
    /// 多个候选按 id 升序取第一个（拓扑序在装载时已定，这里只做确定性选择）。
    pub fn enabled_playback_driver(&self) -> Option<String> {
        let mut ids: Vec<String> = self
            .plugins
            .iter()
            .filter(|p| self.enabled.contains(&p.manifest().id))
            .filter(|p| {
                p.manifest()
                    .contributes
                    .seams
                    .iter()
                    .any(|s| s == "play_engine")
            })
            .map(|p| p.manifest().id.clone())
            .collect();
        ids.sort();
        ids.into_iter().next()
    }

    pub fn enabled_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.enabled.iter().cloned().collect();
        v.sort();
        v
    }

    /// 已启用输入设备的具名 profile（`(plugin_id, profile JSON)`，按 id 升序）。
    ///
    /// 为什么这里由注册表出：键表是**插件数据**（`contributes.device_profiles`），
    /// 宿主要按它翻译遥控按键。停用该插件 = 它的键表随之失效——这就是「启停贯穿
    /// 遥控链路」的落点，而不是宿主另存一份硬编码键表。
    pub fn device_profiles(&self) -> Vec<(String, serde_json::Value)> {
        let mut out: Vec<(String, serde_json::Value)> = Vec::new();
        for p in self.plugins.iter() {
            let m = p.manifest();
            if !self.enabled.contains(&m.id) {
                continue;
            }
            if !m.contributes.seams.iter().any(|s| s == "input_provider") {
                continue;
            }
            for profile in m.contributes.device_profiles.iter() {
                out.push((m.id.clone(), profile.clone()));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled.contains(id)
    }

    /// 装了但没启用的 id（升序）。**这就是要持久化的那一份状态**：
    /// 存「停用了谁」而不是「启用了谁」——默认全启用，新装插件不必补一笔记录，
    /// 而名单为空时还可以把整行删掉，库不留垃圾。
    pub fn disabled_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .plugins
            .iter()
            .map(|p| p.manifest().id.clone())
            .filter(|id| !self.enabled.contains(id))
            .collect();
        v.sort();
        v
    }

    /// 应用一份「停用名单」（启动时从库/壳注入）。
    ///
    /// 只认装了的 id：名单里可能有已卸载的插件残留，忽略即可——为了一个残留 id
    /// 让整个启动失败是本末倒置。按**逆拓扑序**停用：先关依赖方，再关被依赖方，
    /// 否则被依赖方先死、依赖方的 `on_disable` 就找不到对端。
    /// 返回真正停用的 id（升序），调用方可据此判断名单里有多少是无效项。
    pub fn apply_disabled(&mut self, disabled: &[String]) -> Result<Vec<String>, KernelError> {
        let mut targets: Vec<String> = disabled
            .iter()
            .filter(|id| self.plugins.iter().any(|p| &p.manifest().id == *id))
            .cloned()
            .collect();
        targets.sort();
        targets.dedup();
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        // 逆拓扑：`reload_topo` 用的拓扑序是「先启用谁」，反过来就是「先停谁」。
        let mut order = self.topo_order()?;
        order.reverse();
        let mut applied = Vec::new();
        for id in order {
            if targets.contains(&id) && self.enabled.contains(&id) {
                self.disable(&id)?;
                applied.push(id);
            }
        }
        applied.sort();
        Ok(applied)
    }

    /// 禁用单个插件（幂等），返回是否真的从「启用」变成「停用」。
    ///
    /// 只动这一个：不禁用依赖它的插件，也不撤销它贡献的插槽声明（声明跟装载走，
    /// 卸载才清）。依赖关系只用于**启用顺序**，不构成级联停用——级联会让
    /// 「停一个核心插件把半个插件系统带走」变成默认行为。
    pub fn set_enabled(&mut self, id: &str, on: bool) -> Result<bool, KernelError> {
        if on {
            let was = self.enabled.contains(id);
            self.enable(id)?;
            Ok(!was)
        } else {
            let was = self.enabled.contains(id);
            self.disable(id)?;
            Ok(was)
        }
    }

    /// 解析插槽，**只算已启用插件**的贡献。
    ///
    /// 宿主命令 `slots_resolve` 走这里而不是 `slots().resolve`：`slots()` 是内核
    /// 全量视图（含停用者的声明，便于诊断/门禁），下发到界面则必须按启用态过滤，
    /// 否则「停用」只是清单上的一个灰字，控制条照旧多出按钮。
    pub fn resolve_slot(
        &self,
        slot: &str,
        ctx: &crate::kernel::slots::SlotContext,
    ) -> (
        Vec<crate::kernel::slots::ResolvedSlot>,
        Vec<crate::kernel::slots::ResolvedSlot>,
    ) {
        let allowed = self.enabled.clone();
        (
            self.slots.resolve_among(slot, ctx, Some(&allowed)),
            self.slots.overflow_among(slot, ctx, Some(&allowed)),
        )
    }

    /// 取 `view` 插槽里某条贡献的 `(component, plugin_id)`，只认已启用插件。
    pub fn view_contribution(&self, key: &str) -> Option<(String, String)> {
        let ctx = crate::kernel::slots::SlotContext::default();
        let allowed = self.enabled.clone();
        self.slots
            .resolve_among("view", &ctx, Some(&allowed))
            .into_iter()
            .find(|s| s.key == key)
            .and_then(|s| s.component.map(|c| (c, s.plugin_id)))
    }

    /// 拓扑序（无依赖者按 id 补齐）。`reload_topo` 与 `apply_disabled` 共用同一份，
    /// 两处各算一遍必然有一天分叉。
    fn topo_order(&self) -> Result<Vec<String>, KernelError> {
        let deps: std::collections::HashMap<String, Vec<String>> = self
            .plugins
            .iter()
            .map(|p| (p.manifest().id.clone(), p.manifest().depends_on.clone()))
            .collect();
        let conflicts: Vec<(String, String)> = self
            .plugins
            .iter()
            .flat_map(|p| {
                p.manifest()
                    .conflicts_with
                    .iter()
                    .map(|c| (p.manifest().id.clone(), c.clone()))
            })
            .collect();
        let present: HashSet<String> = deps.keys().cloned().collect();
        let order = TopoGraph::new(deps, conflicts).resolve_order(&present)?;
        let head: Vec<String> = order
            .iter()
            .filter(|i| present.contains(*i))
            .cloned()
            .collect();
        let mut rest: Vec<String> = present
            .iter()
            .filter(|i| !head.contains(*i))
            .cloned()
            .collect();
        rest.sort();
        Ok(head.into_iter().chain(rest).collect())
    }

    /// 按 id 取可变插件引用（会话层经 `as_any` 下转型到具体插件）。
    /// 只给组合根/会话用：内核自身不按类型认识任何插件（D0）。
    pub fn plugin_mut(&mut self, id: &str) -> Option<&mut (dyn Plugin + '_)> {
        let idx = self.plugins.iter().position(|p| p.manifest().id == id)?;
        Some(&mut *self.plugins[idx])
    }

    /// 插件声明过的动作（含未启用插件），用于 (user_pin, priority, id) 仲裁候选。
    pub fn declared_actions(&self) -> Vec<(String, String)> {
        self.plugins
            .iter()
            .flat_map(|p| {
                p.manifest()
                    .contributes
                    .actions
                    .iter()
                    .map(|a| (p.manifest().id.clone(), a.name.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    pub fn ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .plugins
            .iter()
            .map(|p| p.manifest().id.clone())
            .collect();
        v.sort();
        v
    }

    fn index_of(&self, id: &str) -> Result<usize, KernelError> {
        self.plugins
            .iter()
            .position(|p| p.manifest().id == id)
            .ok_or_else(|| KernelError::PluginNotFound(id.into()))
    }
}
