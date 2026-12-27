# FluxHub 直播源插件（内置 source_provider）设计说明 · 2026-12-17

> 状态：**设计稿，未编码**。经需求确认（4 项能力全选 / 多源订阅 / 手动更新 / 侧载 .fxp），
> 又因 Windows 壳运行时事实改为**内置 builtin 插件**（详见 §1）。本轮只出文档，不改代码。

---

## 1. 为什么从「侧载 .fxp」改为「内置插件」

需求确认阶段用户选择侧载 `.fxp`；核实源码后，这条路线在当前 Windows 壳里**没有可执行通道**，必须换形态。事实依据：

| 事实 | 源码位置 | 后果 |
| --- | --- | --- |
| QuickJS 宿主仅 unix 编译 | `src-tauri/src/kernel/script.rs`：`#[cfg(unix)] use rquickjs…`；`#[cfg(not(unix))] impl ScriptHost` 的 `call/compile_only` 返回 `E_SCRIPT_RUNTIME: quickjs script host is unix-only` | 快速脚本插件在 Windows 启用即失败，不能做爬取逻辑 |
| 无 process 适配器 | 全仓库无 `ProcessAdapter` / `Runtime::Process` 的实例化 | `runtime=process` 清单无法被注册表认领 |
| 安装器只放行 builtin | `src-tauri/src/kernel/installer.rs:289`：`if self.manifest.runtime != Runtime::Builtin { … "not supported in first slice" }` | `.fxp` 侧载包即使清单合法也装不进执行链 |
| `SourceTransport` 是唯一网络缝 | `src-tauri/src/seam/source.rs`：`pub trait SourceTransport { fn fetch }`，注释「唯一的网络出口」 | 网络必须经壳体，插件内不能自带 socket / 进程 |

**结论**：做成 `runtime=builtin` 的 `source_provider` 插件（与 `core_m3u`、XTream、LibreTV、TVBox 同类），随软件发行；用户可变的"源列表 / 提取规则 / 优先级"放进插件配置（`plugin_config` 表），侧载 `.fxp` 只能换配置、不能换爬取代码。

---

## 2. 需求落实对照

| 用户选择 | 本设计如何落实 |
| --- | --- |
| 拉取订阅 URL | 插件配置里多个 `{url, group, priority}`，壳体 `SourceTransport` 下载，插件只解析 |
| 合并 + 规范化 | `build.py` 的 `canon` / 分组顺序 / 线路优选移植为插件内 Rust 纯函数，单测覆盖 |
| 网页爬取 | **受限实现**：配置的 `extract_rules` 用正则从聚合页 HTML 提取 m3u 链接；不执行 JS、不起外部进程 |
| EPG / 台标对齐 | tvg-id 从 `epg_channels`（已有）取；台标沿用 `fanmingming` 规则；两者作为合并后处理步骤 |
| 多源订阅列表 | 存在插件 config（不是前端播放列表结构），前端新增「源管理」面板编辑 |
| 手动更新 | 前端「更新直播源」按钮 → `source_refresh` 命令，全量替换播放列表 |
| 内置插件 | `runtime=builtin`，`category=source_provider`，走 `seam::source` 缝 |

**明确不做**：自动/定时更新、通用网页爬虫（无 JS、无 XPath 引擎）、侧载可执行代码、多套播放列表并存的切换 UI。

---

## 3. 命令契约（新增 3 条共享命令）

全部进 `SHARED_COMMANDS` 与 `dispatch_shared`；三壳语义一致。

### 3.1 `source_config_get`
- 入参：`{ "pluginId": "com.fluxhub.source.iptv" }`
- 返回：`{ "config": <SourceConfig>, "pluginId": string, "found": bool }`
- 错误：`pluginId` 非本插件 id → `source_config_get: unsupported plugin`
- 语义：读 `plugin_config` 表；未配置时返回内置默认配置（`found=false`），不报错。默认配置含 51zmt / 公开源两条示例 + 默认提取规则。

### 3.2 `source_config_set`
- 入参：`{ "pluginId": string, "config": <SourceConfig> }`
- 返回：`{ "saved": true, "bytes": number }`
- 错误：配置对象非法（见 §4 schema 校验）、超过 `PLUGIN_CONFIG_MAX_BYTES`、插件未启用 → 带前缀拒绝
- 语义：只写 `plugin_config` 表，不触发拉取；写完前端提示「配置已保存，点更新生效」。

### 3.3 `source_refresh`
- 入参：`{ "pluginId": string }`
- 返回：
  ```json
  {
    "fetched": 3,         // 成功拉取的源数
    "failed": 1,          // 失败的源数
    "items": 624,         // 合并去重后条目数
    "groups": 8,          // 分组数
    "matchedEpg": 271,    // 命中 tvg-id 的频道数
    "sources": [ { "url": "…", "ok": true, "count": 312 }, { "url": "…", "ok": false, "error": "HTTP 403" } ],
    "elapsedMs": 1850
  }
  ```
- 错误语义：
  - 全部源失败 → `source_refresh: 所有源拉取失败`（保留当前播放列表不动）
  - 部分失败 → 成功，用成功源的合并结果全量替换；失败明细在 `sources[]`
  - M3U 解析器停用 → 复用 `m3u_admission()` 拒绝，错误同 `m3u_import`
- 语义：拉取 → 解析 → 规范化 → 合并 → EPG/台标对齐 → 得到 `PlaylistPayload`（与 `m3u_import` 返回同结构）→ 由前端写入同一份播放列表 store。

---

## 4. 配置 Schema（`SourceConfig`）

存放在 `plugin_config` 表，键 `com.fluxhub.source.iptv`。结构如下（serde `deny_unknown_fields`，未知字段拒收）：

```jsonc
{
  "sources": [
    {
      "id": "zbds",                 // 稳定 id，用于去重与错误定位
      "url": "https://…/zbds.m3u",  // 订阅地址；m3u / m3u8 / 聚合页
      "kind": "m3u",                // "m3u" | "page"
      "group": "",                  // 覆盖原分组；空串=保留源内 group-title
      "priority": 0,                // 数字越小越优先；同频道按 priority 保留线路
      "enabled": true
    }
  ],
  "extract_rules": [                // kind=page 时生效：从 HTML 提取 m3u 链接
    { "pattern": "https?://[^\\s\"']+\\.m3u8?", "group": "网络源" }
  ],
  "normalize": {
    "keepMaxV4": 3,                 // 每频道最多保留几条 IPv4 线路（build.py=3）
    "keepMaxV6": 2,                 // IPv6 兜底线路上限（build.py=2）
    "dropGroups": ["电影频道", "春晚频道", "更新时间"],
    "aliases": { "CCTV文化精品": "央视文化精品" },
    "groupOrder": ["央视频道", "卫视频道", "地方台"]
  },
  "epgAlign": {
    "enabled": true,
    "logoTemplate": "https://live.fanmingming.cn/tv/{}.png"
  },
  "limits": {
    "maxBytesPerSource": 33554432,  // 32 MiB，与 EPG 上限同量级
    "timeoutMs": 15000
  }
}
```

**校验规则**（`source_config_set` 与插件加载时各做一次）：
- `sources[].kind=m3u` 时 URL 必须以 `http://` / `https://` 开头；`kind=page` 时必须至少有一条 `extract_rules`。
- `extract_rules[].pattern` 必须是合法正则（编译失败即整份配置拒收，不静默跳过）。
- `priority` 范围 `0..=100`；`keepMaxV4` / `keepMaxV6` 范围 `1..=10`。
- 配置整体序列化后不超过 `PLUGIN_CONFIG_MAX_BYTES`。

---

## 5. 插件清单（builtin，随 src-tauri 编译）

```json
{
  "id": "com.fluxhub.source.iptv",
  "name": "直播源聚合",
  "version": "1.0.0",
  "category": "source_provider",
  "lifecycle": { "on_load": "init", "on_suspend": "suspend", "on_unload": "dispose" },
  "runtime": "builtin",
  "trust_level": "official",
  "permissions": ["network", "local_config"],
  "contributes": {
    "seams": ["source_provider"],
    "slots": ["source_provider"],
    "actions": [],
    "config_schema": { /* §4 的 JSON Schema，前端据此渲染源管理表单 */ }
  }
}
```

- 复用 `core_m3u` 的解析（`shell::playlist::from_bytes`），不新写 M3U 解析器。
- 插件结构体实现 `SourceProvider` trait 的 `list()`：`ListRequest.category` 传 `""`，`page_size` 传 `u32::MAX` 语义上的「全部」；返回 `SourcePage`，`items` 为规范化后的 `SourceItem`（`kind=Live`）。

---

## 6. 数据流与状态机

```
[用户点「更新直播源」]
        │
        ▼
source_config_get ──► 读 plugin_config（无则用默认）
        │
        ▼
source_refresh
  ├─ 对每个 enabled 源：
  │    m3u  → transport.fetch(url) → from_bytes()
  │    page → transport.fetch(url) → regex 提取出子 URL → 逐个 fetch → from_bytes()
  ├─ canon() 规范化：频道名 → (规范名, tvg-id, 分组)；dropGroups 过滤
  ├─ 合并：同规范名按 priority 保留线路；V4 优先、V6 兜底；aliases 归一
  ├─ epgAlign：从 epg_channels 取 id→name 补 tvg-id；台标按模板补
  └─ 产出 PlaylistPayload（与 m3u_import 同结构）
        │
        ▼
前端 PlaylistImport：写入同一份 data + recents（本次来源标记为 source_refresh）
```

**状态机**（前端源管理面板）：

| 状态 | 显示 | 可操作 |
| --- | --- | --- |
| 空配置 | 默认源列表（只读示例）+「编辑」 | 编辑配置 |
| 编辑中 | 表单（源 URL、kind、priority、规则） | 保存 / 取消；保存走 `source_config_set` |
| 就绪 | 源列表 + 「更新」按钮 + 上次结果摘要 | 更新、编辑 |
| 更新中 | 按钮禁用 + 进度提示 | 等待（无取消——见 §9） |
| 部分成功 | 结果条：成功 N / 失败 M + 每条失败原因 | 编辑失败源 / 再更新 |
| 全失败 | 错误条 + 保留当前播放列表提示 | 编辑配置 / 重试 |

**失败处理**：单源失败不影响其它源；全部失败时**不改动**当前播放列表（全有或全无，与 `epg_import` 的去重事务同一原则）。

---

## 7. 持久化边界

| 数据 | 存储 | 说明 |
| --- | --- | --- |
| 源列表 / 提取规则 / 规范化参数 | `plugin_config` 表（`plugin_config_save`） | 随插件卸载一起清除；与用户设置隔离 |
| 播放列表内容 / 分组 / 搜索 / 选中 | 现有 `playlistSession` + 前端 store | 不变，继续单列表 + 最近导入 5 条 |
| EPG | `epg` 表 | 不变，`epg_channels` 只读消费 |
| 上次更新时间 / 结果摘要 | 插件 config 的 `lastResult` 字段 | 仅展示，不参与合并 |

**不新增数据库表**、不改 `epg` / `settings` / `source_item` 结构。

---

## 8. 改动清单（文件级）

### 宿主 / 内核
| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/plugins/source_iptv.rs`（新建） | 插件清单常量、`SourceIptvPlugin` 实现 `SourceProvider::list()`、`normalize()` / `canon()` / `merge()` / `alignEpg()` 纯函数 |
| `src-tauri/src/plugins/mod.rs` | 注册新插件到 builtin 列表 |
| `src-tauri/src/kernel/manifest.rs` | `Contributes` 加 `config_schema`（已有扁平字段，确认归一化路径） |
| `src-tauri/src/shell/host_api.rs` | `SHARED_COMMANDS` + `dispatch_shared` 加 3 条命令；`source_config_*` / `source_refresh` 实现；复用 `m3u_admission()` |
| `src-tauri/src/shell/playlist.rs` | 复用 `from_bytes`，导出 `PlaylistPayload::to_json`（若尚未 pub） |
| `src-tauri/tests/host_contract_gate.rs` | 契约断言：3 命令在共享表、插件在注册表、配置走 `plugin_config` |

### Windows 壳
| 文件 | 改动 |
| --- | --- |
| `windows-shell/src/main.rs` | host_command 已走 `dispatch_shared`；确认 `SourceTransport` 的 Windows HTTP 实现可用（现由 shell 注入） |
| （如需）`windows-shell/src/http_transport.rs` | 若壳内没有现成 `SourceTransport` 实现则新建；走系统代理、超时、32 MiB 上限 |

### 前端
| 文件 | 改动 |
| --- | --- |
| `src/lib/stores/sourceStore.ts`（新建） | `loadSourceConfig` / `saveSourceConfig` / `refreshSource` + 结果 state |
| `src/lib/components/SourceManager.svelte`（新建） | 源管理面板：列表、编辑表单（按 config_schema）、更新按钮、结果条、二次确认（覆盖当前播放列表） |
| `src/App.svelte` 或左侧导航 | 挂载入口（与「播放列表」「节目单」并列） |
| `src/lib/bridge/index.ts` | mock 三条新命令；`source_refresh` 在预览环境明确报错，不伪造成功 |
| `src/lib/stores/playlistSession.ts` | `source_refresh` 返回的 payload 写入快照（复用 `rememberPlaylist`） |

### 文档 / 工具
| 文件 | 改动 |
| --- | --- |
| `docs/change-note-2026-12-17.md` | 发布时更新到新版本（大改动 → 按发布流程） |
| `scripts/probe-windows-contract.mjs` | 新增命令名一致性静态断言 |

---

## 9. 测试计划（用例表）

| 用例 | 前置 | 步骤 | 预期 | 实测 |
| --- | --- | --- | --- | --- |
| 冒烟：单源拉取 | 配置 1 条 m3u URL | 点更新 | 条目数>0、分组正确、写入播放列表 | 待测 |
| 多源合并去重 | 2 源有同频道 | 更新 | 同频道只 1 条，线路按 priority 保留 | 待测 |
| 规范化 | 源含 `CCTV文化精品`、繁体、`咪咕` 后缀 | 更新 | aliases 归一、分组为央视频道 | 待测 |
| 聚合页提取 | `kind=page` + 正则 | 更新 | 提取出子 URL 并逐个拉取 | 待测 |
| 非法正则 | `extract_rules` 写 `[` | 保存配置 | 整份拒收，不落库 | 待测 |
| 部分失败 | 1 好 1 坏 URL | 更新 | 成功源结果入库，失败明细显示，不整体失败 | 待测 |
| 全部失败 | 2 个坏 URL | 更新 | 错误提示 + 当前播放列表不变 | 待测 |
| 停用 M3U 解析器 | 禁用 `core.m3u` | 更新 | 复用 `m3u_admission()` 拒绝 | 待测 |
| EPG 对齐 | 已导入 e1 节目单 | 更新 | `matchedEpg` > 0，台标 URL 填入 | 待测 |
| 持久化 | 保存配置后重启 | 打开源管理 | 配置回显 | 待测 |
| 幂等 | 连点更新 2 次 | 更新×2 | 播放列表不重复、结果稳定 | 待测 |
| 体积上限 | 单源 > 32 MiB | 更新 | 该源失败并报明原因，其它源继续 | 待测 |

**验证命令**：`cargo test --offline --no-default-features --lib`（GNU 工具链）、`cargo test --offline --test host_contract_gate`、`npm run check`、`npm run probe:win`；发布前按大改动流程出 MSI 并覆盖安装 + `explorer.exe` 启动验证。

---

## 10. 风险与已知限制

1. **网页爬取是受限实现**：正则提取链接，不执行 JS、不渲染页面；动态加载（JS 渲染出链接）的聚合页抓不到。若需要真爬虫，必须先补 Windows 侧 process 运行时（§1），属另一个项目。
2. **无定时/后台更新**：按你的选择只做手动。常驻调度、失败重试未纳入。
3. **全有或全无替换**：全部源失败时保留当前播放列表；这是刻意设计，避免误清空。
4. **配置即规则**：改爬取规则要懂正则；前端表单只做基础校验，复杂规则建议高级模式直接编辑 JSON。
5. **builtin 不可侧载换代码**：这是 Windows 运行时事实（§1）的必然结果；侧载 `.fxp` 在本项目仅能换配置数据。
6. **线路优选规则来自 `build.py`**：`keepMaxV4=3 / keepMaxV6=2` 是经验值，移植后需用真实源回归验证，可能要调。

---

## 11. 工作量与里程碑（供排期，非承诺）

| 阶段 | 内容 | 产物 |
| --- | --- | --- |
| M1 | 插件骨架 + `SourceProvider` 接入 + 单源拉取冒烟 | 编译通过，`source_refresh` 能拉一条源 |
| M2 | `canon` / 合并 / 对齐 纯函数 + 单测 | 内核单测全绿 |
| M3 | 配置 schema + 3 条命令 + 契约门禁 | host_contract_gate 通过 |
| M4 | 前端源管理面板 + 覆盖播放列表 | UI 可用，手动更新走通 |
| M5 | 自测用例表全跑 + 按大改动发布 | 新版本 MSI + 覆盖安装 + 启动验证 |
