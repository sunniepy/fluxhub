# 设置方案设计（AppSettings / PluginConfig / StateMemory）

> 结论先说：**规格里没有设置区，代码里也没有。** 现有"设置"是 4 个视图里散落的 5 个
> `localStorage` 键，其中 1 项（界面密度）连持久化都没有。而内核侧用来承载配置的两个能力
> ——`config_schema` 与 `kv(ns,key)`——一个只校验类型不落地、一个只存在于内存库。
> 所以这不是"加一个设置页"，是**先补三层边界，再补一个落点**。

## 1. 文档与代码核查（逐条带位置）

| # | 核查项 | 结果 |
|---|---|---|
| 1 | 规格是否定义设置区 | **没有**。`README.md` 全文检索"设置/偏好/config"仅命中 3 处，均与设置页无关；§7.2 骨架（顶栏 56 + Rail 150 + 底栏 76）与 §7A.3 十区域里没有设置位 |
| 2 | 左导航是否已有入口 | **没有**。`App.svelte:28-39` 共 10 项：时间轴 / 播放列表 / 内容场 / 插件市场 / 节目单 / 双语字幕 / 阅读器 / 状态记忆 / 主题 / 调试壳 |
| 3 | 持久化落点 | **5 个散键 + 1 项无持久化**：`fluxhub.theme`（`themeStore.ts:17`）、`fluxhub.player.mode`（`playerMode.ts:7`）、`fluxhub.reader.theme`（`ReaderDemo.svelte:25`）、`fluxhub.playlist.recent`（`PlaylistImport.svelte:33`）、`fluxhub.state.snapshot.v1`（`StateMemoryDemo.svelte:14`）；界面密度 `density` 是 `ThemeDemo.svelte` 的局部 `$state`，**刷新即丢** |
| 4 | 主题入口数 | **3 处**：顶栏 `◐`（`App.svelte:196`）、底栏 A/B/C（`App.svelte:311-313`）、主题页卡片。写入点已统一到 `setTheme`（做得对），但入口重复 |
| 5 | 内核 `config_schema` | `manifest.rs:38` 声明、`manifest.rs:267-281` 只校验 `type ∈ {string,number,boolean,enum,array}`，**无默认值合并、无读取、无写入、无 UI**。插件的真实配置靠插件自己写死 ns（如 `plugins/translate.rs:70` 读 `com.acme.translate`），宿主完全不知情 |
| 6 | 内核 `kv(ns,key,value)` | API 完整（`storage.rs:165/176/189/197`），但 `Storage` **只有 `open_in_memory()`**（`storage.rs:107`），全仓**零 db 路径**；`epg_import` 每次 `open_in_memory` 新建内存库（`host_api.rs:296`）。即：所谓"内核持久化"当前不存在 |
| 7 | 设置是否暴露为命令 | **没有**。`SHARED_COMMANDS`（`host_api.rs:60-79`）13 条：host_info / plugin_scan_all / slots_resolve / set_hit_regions / ping / epg_* / m3u_import / subtitle_query / book_* / translate_selection / read_chapter。前端无法读写内核 kv |
| 8 | 状态记忆是否含设置 | **不含**。五域固定为 HomeFocus / FluxWeights / GraphView / Player / Sidebar（`state_memory.rs:27`、`stateMemoryModel.ts:26-28`），语义是"恢复现场"，不是"用户意图" |

**判断**：现状的问题不是"入口难找"，而是**没有区分三种东西**——

- 用户意图（想用什么主题、默认怎么播）→ 该进设置页、该能迁移；
- 进程现场（上次播到 03:20、焦点在哪张卡）→ 属状态记忆五域，不该让人在设置里改；
- 插件参数（翻译用哪个引擎、TTS 语速）→ 属插件自己，宿主只提供 schema 驱动的通用表单。

三者混在一个 `localStorage` 里，就会长成今天这样：5 个键、1 个不持久、1 个语义错位（见 §5 P0-2）。

## 2. 三层模型（本方案的骨架）

| 层 | 归属 | 谁写 | 生命周期 | 落点 |
|---|---|---|---|---|
| **AppSettings** | 宿主 | 设置页 / 顶栏快捷键 | 跨启动、跨壳一致 | `app.settings`（P2 前为单键 `fluxhub.settings.v1`） |
| **PluginConfig** | 插件 | 设置页「插件」分组 | 随插件卸载整域清空 | `kv(ns = plugin_id)`，由 `config_schema` 驱动表单 |
| **StateMemory** | 内核 | 运行时自动写 | 随会话恢复，可清理 | 现有五域，**不进设置页** |

分界线只用一句话判断：**"用户会主动想改的"进设置；"用户不希望被重置的现场"进记忆。**
音量是设置（我就要 35%），播放进度是记忆（别给我清零）。

## 3. 数据模型

### 3.1 AppSettings（单一真值 + 版本号 + 默认值）

```ts
export interface AppSettings {
  v: 1;
  appearance: {
    theme: 'A' | 'B' | 'C';            // 与 themeStore 同源，不另存一份
    density: 'single' | 'compact';
    motion: 'system' | 'reduce';        // reduce 强制关动效，不依赖系统偏好
  };
  playback: {
    mode: 'embedded' | 'external';      // 默认形态（非"本次"）
    hwdec: 'auto' | 'software';         // 无 /dev/dri 时自动落 software
    resume: boolean;                    // 续播开关
    volume: number;                     // 0-100，播放页记忆
  };
  reader: {
    theme: 'warm' | 'night';          // 阅读器两档（真机实现值；不是'跟随全局'）
    fontScale: number;                  // 0.8 - 1.6
  };
  privacy: {
    telemetry: boolean;
    logLevel: 'error' | 'warn' | 'info' | 'debug';
  };
}

export const SETTINGS_DEFAULTS: AppSettings = {
  v: 1,
  appearance: { theme: 'A', density: 'single', motion: 'system' },
  playback: { mode: 'embedded', hwdec: 'auto', resume: true, volume: 100 },
  reader: { theme: 'warm', fontScale: 1 },
  privacy: { telemetry: false, logLevel: 'warn' },
};
```

三条硬约束：

1. **唯一写入点** `setSettings(patch)`：深合并 → 校验 → 落盘 → 广播（与 `setTheme` 同构，`themeStore` 保留为 `appearance.theme` 的适配层，避免两处真值）；
2. **未知字段保留**：读入时用 `{...DEFAULTS, ...saved}` 深合并而非整体替换，旧版本多出来的键不丢（前向兼容）。注意 `sanitize` 必须**在合并结果上覆写已知分支**，不能重建一个新对象——重建一次就抹一次未知键；
3. **迁移函数**：`v` 不匹配时走 `migrateLegacy()`，当前只有 `v0 → v1`：把 4 个旧散键（theme / density / player.mode / reader.theme）搬进来，**旧键不删**（回滚到上一版二进制时用户设置还在），一个版本周期后再清。

### 3.2 PluginConfig

```ts
export interface PluginConfigView {
  plugin_id: string;
  name: string;
  schema: { properties: Record<string, { type: string; enum?: unknown[]; default?: unknown; min?: number; max?: number; title?: string }> } | null;
  values: Record<string, unknown>;   // 已合并 schema.default 的当前值
}
```

`schema === null` 时不显示表单，只显示"该插件未声明可配置项"——**不猜、不硬编码**。

## 4. 存储演进（三级，不要一步跳）

| 级 | 做法 | 解决 | 代价 |
|---|---|---|---|
| **L0（P1 落地）** | 单键 `fluxhub.settings.v1` 存整份 JSON，取代 5 个散键 | 分散、无默认值、无迁移、密度不持久 | 纯前端，零后端改动 |
| **L1（P2）** | 内核 `Storage::open(path)` + 持久化单例（`~/.local/share/fluxhub/fluxhub.db`）+ `settings_get/settings_set` 进 `SHARED_COMMANDS`；localStorage 降级为启动缓存 | 多壳一致、可预置、可运维、可备份 | 需新建持久化 Storage，三壳共用（**三壳均已接线、前端已双写**，见 §5「L1 进度」；壳 2/3 仅源码级验证） |
| **L2（P3）** | `plugin_config_get/set/list/delete` 落 `plugin_config` 表；之后才是 `config_schema` 表单与 `config.json` 导入导出 | `config_schema` 从空转变为可用；打包可带默认配置 | 依赖 L1（**数据层、命令层、schema 表单与 config.json 导入导出均已落地**，见 §5「P3 进度」） |

**L1 的启动顺序**（关键，不能反）：读缓存 → 立即应用（防首帧闪主题）→ 异步 `settings_get` → 内核值覆盖缓存并回写。内核读失败时**保留缓存值并告警**，不回默认——否则一次 db 锁冲突就把用户主题重置了。

**L1 的真实风险**（必须写进工期）：`Storage` 目前只有 `open_in_memory()`，持久化路径、WAL、多壳并发写、schema migrate 全部要新建。`epg_import` 现有 `open_in_memory`（`host_api.rs:296`）是**同一个坑的另一面**——它看起来"存了"，进程退出就没了。所以 L1 不是"加两个命令"，是"给壳层补一个存储生命周期"。

## 5. 优化清单（按可独立提交拆分）

### P0 止血（P0-1 ~ P0-4 已于 2026-12-10 落地，实测见下）

| 编号 | 内容 | 位置 |
|---|---|---|
| P0-1 | **删底栏 A/B/C 三个主题按钮**。三处入口已统一写入点，底栏该留给键盘提示 | `App.svelte:311-313` |
| P0-2 | **播放形态语义拆分**。现在 `setPlayerMode` 写的是持久默认值，却摆在"导入播放列表"旁边，用户点一次就永久改了默认。改为：播放列表页按钮 = "本次以…播放"（不落盘，只传 `embedded` 参数给 `play_open`）；默认形态移到设置页 | `PlaylistImport.svelte:141-155`、`playerMode.ts:18` |
| P0-3 | **密度持久化**。`density` 并入 `appearance.density`，由 `setSettings` 统一写，`ThemeDemo` 只读 | `ThemeDemo.svelte:14-30` |
| P0-4 | **散键收敛**。`fluxhub.settings.v1` 存整份 JSON + `migrateLegacy()`：读旧键 → 深合并 → 校验 → 写新键。**旧键保留不删**（回滚到上一版二进制时用户的主题还在）。真正搬进来的是 4 个值（theme / density / player.mode / reader.theme）；`fluxhub.playlist.recent` 属数据、`fluxhub.state.snapshot.v1` 属现场，都不并入 | `stores/settingsStore.ts`（新）、`themeStore.ts`、`playerMode.ts`、`ReaderDemo.svelte` |

#### P0-1 ~ P0-4 实测记录（Xvfb :97 + ukui-kwin_x11，release 二进制）

| 项 | 做法 | 证据 |
|---|---|---|
| P0-1 | 删底栏 `.sb-right` 三个主题按钮与对应 CSS | 底栏截图只剩 `↑↓ 切视图 / Tab 进主区 / Enter 确认` |
| P0-2 | 播放列表页拆两层：「本次播放」局部 state（`get(playerMode)` 初始化，不落盘）＋「记住为默认」按钮（唯一调 `setPlayerMode` 处） | 点「外置」后按钮由「已是默认」变「记住为默认」；**重启回内置**（未落盘）；点「记住为默认」后**再重启仍为外置**（已落盘）；已恢复默认内置 |
| P0-3 | `density` 从 `ThemeDemo` 局部 `$state` 移入 `themeStore`，与主题同构（hash → localStorage → 落盘），新增 `setDensity`、`applyStoredAppearance` | 点「双密度·紧凑」→ 重启 → 仍高亮，右上角仍 `密度 紧凑 26/90/12` |
| P0-4 | 新建 `settingsStore`（唯一写入点 `setSettings`），`themeStore`/`playerMode` 降为适配层（`derived`，无自己的落点），`ReaderDemo` 读写 `settings.reader.theme` | WebKit localStorage 库里 **只有 `fluxhub.settings.v1` 一个键**，值为完整 v1 JSON；迁移场景：库内只留 4 个旧键 + `theme=B/density=compact/mode=external/reader.theme=night` → 启动后首帧就是 `B 柔光护眼`、`v1` 自动生成且四值全搬对、**四个旧键原样保留**；阅读器按钮显示「夜间阅读」（= night 已生效），点一下变「暖色阅读」→ 落库 `reader.theme:"warm"`，而旧键 `fluxhub.reader.theme` 仍是 `night`（证明不再写旧键） |
| 构建 | `npm run check` | Exit 0，产物 238.61 kB / gzip 78.40 kB；仅剩既有的 `ReaderDemo.svelte:252` 未用选择器警告 |

P0-4 的两条设计取舍（都写进代码注释了）：

1. **`derived` 而不是「再建一个 writable 手动同步」**：后者迟早出现「settings 变了但那个 store 没跟上」的中间态——正是早先主题被重置的成因。
2. **`sanitize` 在合并结果上覆写，不重建对象**：第一版写成「新建干净对象」，自测立刻抓到未知字段被抹掉——装新版、回退旧版、再升级回去，用户在新版里设的东西就没了。这条是用 node + esbuild 跑纯逻辑自测发现的，`tsc` 查不出来。

**操作坑（下次省一轮）**：`webview.rs:312` 用 `include_str!("../../assets/index.html")` 内嵌前端。
改完前端**必须** `cargo build --offline --release --bin fluxhub_ui` 重编，否则跑的还是旧 bundle——
第一次实测就撞上了：`npm run check` 通过但底栏 A/B/C 仍在。判据：`grep -ac "记住为默认" target/release/fluxhub_ui` 应为 1。

### L1 进度 · 壳 1（Linux WebKitGTK）已打通（2026-12-10，对应 §4 L1）

**改了什么**（5 个文件，全部在 `src-tauri/`）：

| 文件 | 改动 |
|---|---|
| `kernel/storage.rs` | 新增 `Storage::open(path)`（建目录 → 打开 → WAL/synchronous=NORMAL/busy_timeout → 迁移）、`data_dir()`、`default_db_path()`、`all_epg()` |
| `shell/host_api.rs` | 新增 `DbHandle` 单例（`OnceLock<Mutex<Option<_>>>`）、`storage_init()`、`settings_get`/`settings_set`（进 `SHARED_COMMANDS`）、`epg_import` 落持久库、启动 `epg_rehydrate()` 回灌投影 |
| `plugins/epg_xmltv.rs` | 新增 `EpgData::from_rows()`：与 `import()` 同一套不变式（先去重、再重建 programmes、再排序），**不让回灌走第二条构造路径** |
| `shell/webview.rs` | `fh_init()` 之后 `storage_init()`，失败只告警不阻断 |
| `examples/host_settings.rs` | 验收夹具（非产品代码）：用与壳完全相同的 `dispatch_shared` 入口跑两个进程，验证「写进去 → 换进程读出来」 |

**四条决策（都写进代码注释了）**：

1. **落点用 `XDG_DATA_HOME` 不复用 `state_dir()`**。`~/.local/state` 是崩溃记录/会话现场（清掉不影响用户意图），`~/.local/share` 是设置/节目单（用户认为"我配过的东西应该在"）。`FLUXHUB_DATA_DIR` 作测试注入，与 `FLUXHUB_STATE_DIR` 同名同义。
2. **持久库只由壳显式打开**。`with_db` 不会替壳偷偷开磁盘库——否则单测/门禁会往真实用户目录里写东西。壳没调 `storage_init` 时进程用临时库，回包 `storage: "ephemeral"`。
3. **打开失败降级但明说**。退回内存库，命令照常应答，`settings_set` 返回 `storage:"ephemeral"`、`path:null`。静默丢数据和"敢说没存"是两回事——`epg_import` 早先那个坑就是静默。
4. **后端不重复做合并**。校验只两条：必须是对象、≤64 KiB。默认值/深合并/迁移是前端 `settingsStore` 的单一职责（`skeleton_panel`、`SLOT_WHITELIST` 的教训：两端各写一份必然漂）。

**实测（Xvfb :98 + ukui-kwin_x11，release 二进制，`FLUXHUB_DATA_DIR=/tmp/fh-l1-ui`）**：

| 项 | 做法 | 结果 |
|---|---|---|
| 库真的落盘 | 启动后 `ls` | `fluxhub.db` + `-wal` + `-shm` 三件套；`PRAGMA journal_mode=wal`、`user_version=1` |
| 节目单跨启动 | 界面点「加载示例节目单」→ `sqlite3` 查 `SELECT COUNT(*) FROM epg` = **37** → 关窗 → 重启 | 重启日志 `[storage] 持久库 … · 回灌 EPG 3 频道/37 节目`；进「节目单」视图直接看到 3 频道/37 节目，**没有再点导入** |
| 启动开销 | `[boot]` 分段 | `gtk-init +197.5ms` → `storage +200.9ms`，**3.4ms**（建目录+迁移+回灌 37 行） |
| 设置跨进程 | `examples/host_settings -- set '{…}'` 后另一个进程 `-- get` | 读回 `{"v":1,"appearance":{…},"playback":{…}}`，`storage:"persistent"` |
| 降级路径 | `FLUXHUB_DATA_DIR=/proc/fh-nope` | 日志「持久库打开失败…回退临时库」；命令仍 `ok:true` 但 `storage:"ephemeral"`、`path:null` |
| 测试不污染家目录 | 跑完 325 单测 + 35 个门禁后 `ls ~/.local/share/fluxhub` | 不存在（因为命令侧不偷偷开库） |

**没做（不假装）**：壳 3（Windows Tauri2）只做了源码级接线 + 门禁断言（本机无 MSVC target，一行都没编译过）；Qt6 的 C++ 同理。插件启停已经做成进程级单例并落 `app.plugins`（见 §5「插件启停」），但 `PlayerSession` 的真实播放路径仍不读这份启用集。P3 的 schema 表单与 `config.json` 导入导出已落地；`config_schema` 只覆盖标量字段（string/number/boolean/enum/array），嵌套 object 仍留给插件自己的编辑器。

### L1 进度 · 前端双写打通（2026-12-10，同一轮）

后端能存 ≠ 用户设置真进去了：P0-4 之后前端只写 localStorage，库一直是空的。这一轮把链子接完。

| 文件 | 改动 |
|---|---|
| `src/lib/stores/settingsSync.ts` **新建** | `initSettingsSync()`：启动对账一次（`settings_get`）+ 之后每次写入防抖 400ms 双写（`settings_set`）；宿主落不了盘就整体停用，只留 localStorage 并 `console.debug` 说明原因 |
| `src/lib/stores/settingsStore.ts` | `AppSettings` 加 `rev`（最后写入 ms，双写裁决用）；写路径拆成 `setSettings`（用户写，打时间戳）与 `adoptSettings`（采纳库里的，**保留原 rev**） |
| `src/App.svelte` | `onMount` 里 `applyStoredAppearance()` 之后 `initSettingsSync()` |
| `scripts/settings-sync-probe.mjs` **新建** | 假宿主桥跑五种组合（`npm run probe:sync`），验覆盖不靠重启四次 |

**为什么 localStorage 还留着**：`settingsStore` 必须同步——首帧就要定主题，否则会闪一下默认外观；宿主命令是异步的。所以 localStorage 降级为「首帧缓存」，库是「跨壳/可备份的真值」。两者用 `rev` 裁决，相等就都不动（否则每次启动都写一次，会把另一台壳刚改的值盖掉）。

**实测（Xvfb :96 + KWin，release，`FLUXHUB_DATA_DIR=/tmp/fh-sync/db`）**：

| 项 | 结果 |
|---|---|
| 首次启动即落库 | 库里出现 `app.settings/v1`（240 字节、`rev:0`）——种子由前端写进去，不是后端猜默认值 |
| 改设置即落库 | 点右上角主题 → 底栏 `B 柔光护眼` → `json_extract(value,'$.appearance.theme')` = **B**，`rev` = 当时毫秒 |
| 换壳/清缓存能恢复 | 关窗 → **把 localStorage 整表清空** → 重启 → 底栏仍 `B 柔光护眼`，同时 localStorage 被回填成库里那份（`rev` 原样，未被重打） |
| 对账矩阵 | `npm run probe:sync` 五组 PASS：库空→种子写入／库新→采纳不回写／ephemeral→停用／命令缺失→停用不刷错误／本地新→推送 |

### P1 设置页（前端）

| 编号 | 内容 |
|---|---|
| P1-1 | `ViewId` 加 `'settings'`，`NAV` 在「主题」之后、「调试壳」之前插入一项（`App.svelte:24-39`）。**顶栏不加齿轮**：顶栏已有品牌+搜索+◐+徽标，再加 34px 钮会把搜索挤到 380px 以下 |
| P1-2 | 新建 `SettingsView.svelte`，四组：外观 / 播放 / 插件 / 存储与诊断。每组一个 `<section>` + 复用现有 `focus-corner`、roving tabindex、`role="radiogroup"`（主题/密度）、`role="switch"`（续播/telemetry） |
| P1-3 | 每组底部「恢复本组默认」，页面底部「恢复全部」（二次确认，走 `focus-corner` 焦点环） |
| P1-4 | 版本与诊断信息：现有底栏 `sb-view` 与左 Rail `rail-foot` 已显示版本，设置页只补"内核版本 / 平台串 / 数据目录（只读）" |

**为什么是主区视图而不是弹窗**：主区是唯一滚动容器（`.shell` 已修成 `minmax(0,1fr)`），弹窗要额外处理 z-index、焦点陷阱、背板，且播放页全屏时层级会打架。设置是低频、可离开的操作，给一个视图最省且不破坏骨架。

### P1 打磨与首帧引导闭环（2026-12-10 第三轮）

设置页能开了以后还剩两个「看不见的错」，这轮都补上了：一个是**门禁本身在假绿**，一个是
**注入这条字符串契约在界面上无法自证**。

| 项 | 做法 | 证据 |
|---|---|---|
| 门禁假绿 | `boot_settings_are_injected_by_the_shell_and_read_by_the_store` 原本 `find("fh_show_staged")`，命中的是 `extern "C"` 里的**声明**（文件第 30 行），注入点在第 343 行也「早于」它 | 改成 `find("fh_show_staged(view, window")`，只匹配调用点；14 个契约门禁全过 |
| 诊断行 | 设置页「存储与诊断」加 `首帧来源`：本地缓存 / 旧散键迁移 / 壳注入 / 出厂默认，后缀「壳已注入库里的设置」。`settingsStore` 导出 `settingsOrigin()`/`bootInjected()`，`read()` 每条分支记一笔 | 冷启动（localStorage 空）显示 `壳注入`，重启显示 `本地缓存` |
| `<select>` 白底白字 | WebKitGTK 把下拉整个交给原生控件，`background`/`color` 被忽略；只有 `color-scheme` 生效，C 主题显式回 `light` | 修前 A/B 主题下「日志级别」是空白格子；修后深色底 + `warn` |

**真机（Xvfb :98 + `XDG_DATA_HOME=/tmp/fh-v1/xdg`，release `fluxhub_ui`）**：

| 步骤 | 观察 |
|---|---|
| 首次启动 | 设置页 `设置落点=已落盘`、`首帧来源=壳注入`、插件清单 12 条「启用」 |
| 切到 C 浅色 → 关窗 → 重启 | 仍是 C；`首帧来源` 变 `本地缓存`；header `rev` 前进 |
| 切到 B → 关窗 | 库里 `kv.v1` = `{"appearance":{...,"theme":"B"},...,"rev":1796914690157,"v":1}` |
| **把 `webkitgtk/localstorage` 整个移走** → 启动 | 窗口一出现就截屏，背景采样 `(20,17,14)`＝B 的 `#17130F`（A 是 `#0F141C`，R/B 大小关系相反）；设置页仍显示 `壳注入` |

最后一行才是「清缓存后不闪」的正向证据：不是「看起来没闪」，而是第一帧的像素就已经是库里那份外观。


### P2 内核持久化（见 §4 L1）

### P3 插件配置（见 §4 L2）

### P3 进度 · schema 表单与 config.json 导入导出（2026-12-10 第五轮）

**先修了一个看不见的 bug**：仓库里 6 个 acme 插件把 schema 写在 `contributes.config_schema`
（扁平 map：`{"base":"string"}`），而 `Manifest` 只认顶层 `config_schema`（JSON-Schema 风格），
`Contributes` 又没有这个字段——serde 静默丢弃，`plugin_scan_all` 里的 schema 恒为 `None`。
现在两处都收，`Manifest::config_schema()` 统一归一成 `{properties, required}`：
`"url": "string"` 与 `{"type":"string","title":"源地址"}` 都认，enum 的 `values` 别名翻成 `enum`；
顶层同名声明覆盖 contributes。装载时校验类型与 enum 候选，坏 schema 直接拒装。
`core.mpv` 补了可演示的 3 个字段（硬解 enum / 字幕字号 number / 记住位置 boolean）。

| 位置 | 改动 | 为什么 |
|---|---|---|
| `kernel/manifest.rs` | `Contributes.config_schema` + 归一化入口 + `CONFIG_FIELD_TYPES` + 三条单测 | 两种历史写法并存，不能靠改插件 JSON 偷偷迁移；serde 静默丢字段必须有用例钉死 |
| `kernel/storage.rs` | `plugin_config_upsert_many()`（一次事务） | 导入逐行写在中途失败会留半份备份，用户无法判断该重试还是回滚 |
| `shell/host_api.rs` | `plugin_scan_all` 带 `configSchema`；新增 `plugin_config_export/import` 进共享表 | 表单是三壳同一份 bundle，schema 必须随清单下发；Qt6/Windows 也要能导备份 |
| `lib/bridge/types.ts` / `index.ts` | `ConfigSchema` 类型；预览桥用内存 Map 模拟配置 CRUD + 导入导出 | 浏览器预览里也要能点开表单，不能永远是空壳 |
| `lib/components/SettingsView.svelte` | 插件行「配置」展开按 `type` 渲染控件；卡片头「导出/导入 config.json」+ `FileReader` | 表单是低频、可离开的操作，塞在行下方比弹窗省层级；`File.text()` 在这套 WebKitGTK 上不稳，FileReader 是验证过的路径 |

**备份格式**：`{format:"fluxhub.plugin-config", v:1, exportedAt, configs:[{pluginId,config,updatedAt}]}`。
导出把表里的 JSON 字符串还原成对象，坏行跳过并报 `skipped`；导入校验版本/容器/id/对象/32KiB，
默认拒绝当前未装载的插件（`skipUnknown: true` 才跳过并逐条列出），同一 id 后者胜出，整份事务写入。
**仍不按 schema 校验字段值**：schema 是插件自己的数据，内核抄一份就会随版本漂移；
表单负责必填与取值域，内核只守「容器合法、id 可清域、体积不超标」。

### L2 进度 · 插件配置落库（2026-12-10 第四轮）

`plugin_config` 表从 v1 就在 schema 里，但**全仓没人写过它**（一直是空表），
插件配置实际上只存在 `Registry` 的内存库里，`Registry` 又是每次 `plugin_scan_all`
现建一个——「存了」纯属错觉。这轮把数据层与命令层接上。

| 位置 | 改动 | 为什么 |
|---|---|---|
| `kernel/storage.rs` | `PLUGIN_CONFIG_TABLE` + `PluginConfigRow` + `plugin_config_save/load/all/delete/count`，另起 `impl Storage` 块 | 一插件一行（主键 `plugin_id`）+ `updated_at`，「配过没有、什么时候配的」一次查完 |
| `kernel/registry.rs` | `uninstall()` 连 `plugin_config` 一起清，残留按**这个 id** 算 | 只清 kv 不清表，重装同名插件会读回上一轮参数——零残留门禁要防的正是这个 |
| `shell/host_api.rs` | `plugin_config_get/set/list/delete` 四命令进 `SHARED_COMMANDS` + `dispatch_shared`；`pluginId` 校验字符集/长度，`config` 限 32KiB 且必须是对象 | id 是卸载时清域的唯一线索，允许空串/空格进来就会出现「存得进去、删不掉」的行 |
| `lib/stores/pluginStore.ts` | `pluginConfigs` 元信息映射 + `loadPluginConfigs()` / `clearPluginConfig()` | 列表只回「配过没有 / 多大」，正文按 id 取——首屏不拉 12 份 JSON |
| `lib/components/SettingsView.svelte` | 插件行显示「已存配置 36B」+「清空」，挂载时拉一次列表 | 删完重拉列表，不做本地乐观更新（「界面已清空、库里还在」是最坏的失败） |
| `lib/bridge/index.ts` | 预览桥补 `plugin_config_*` 的 mock（空列表 + `ephemeral`） | 不补就会落到末尾 `unsupported`，设置页把那条异常画成红字，看着像功能坏了 |

**为什么不校验 JSON 形状**：形状由插件的 `config_schema` 定义（那是数据，P3 才渲染表单）。
内核替插件解释参数，等于把每个插件的 schema 抄一遍，抄漏一处就丢用户数据。

**为什么不塞进 `kv(ns = plugin_id)`**（模块文档里原本这么写）：表已经在 schema 里，
再开一条 kv 路就是两个家，卸载少删一处就留残留。kv 仍留给插件自己的缓存域，
两者在 `uninstall()` 里一起清；`storage.rs` 的模块注释已同步。

**真机（Xvfb :99，release，`XDG_DATA_HOME=/tmp/fh-l2/xdg`）**：

| 步骤 | 观察 |
|---|---|
| 直接往库里插一行 `com.fluxhub.core.mpv` / `{"subtitle":{"size":20,"bottom":48}}` | 设置页插件行出现「已存配置 36B」+「清空」 |
| 点「清空」 | 界面徽章与按钮消失；`select count(*) from plugin_config` = **0**；`kv.v1`（用户设置）仍是 240 字节 |
| 门禁 | `host_contract_gate` 14/14；`s1_core_gate::uninstall_two_modes` 增断言「卸载必须清 plugin_config」；`plugin_config_tests` 3 条（含跨连接存活、与设置/阅读域隔离） |

**插件启停（进程级单例）**：`Registry` 原先每条命令 `load_common_plugins()` 现建，
`enabled` 恒为「全部启用」，所以「停用」不但没落盘，连**本次进程内**都留不住。
现在 `host_api` 用 `OnceLock<Mutex<Option<Registry>>>` 持有唯一一份（与 `DbHandle` 同构），
`plugin_scan_all` / `slots_resolve` / `view_contribution` 全走它；新命令
`plugin_set_enabled {pluginId, enabled}` 改启用集，并把**停用名单**落
`kv(ns = app.plugins, key = disabled)`（存停用而不是启用：默认全启用，新插件不必补记录，
名单空了整行删掉）。内核侧只加 `disabled_ids / set_enabled / apply_disabled / resolve_slot`，
持久化留在宿主层——分层不变。

停用**真的生效**在下发口：`SlotRegistry` 新增 `resolve_among/overflow_among`，
过滤发生在**截断前**（`control_action` 只取前 5 条，先截后滤会把「第 6 条本可顶上来」的也吞掉）。
停用只撤下发，不撤声明——重新启用不必重装。

锁序固定 **注册表 → 库**；`storage_shutdown` 因此先 `plugins_shutdown()` 再关库，
同时保证「换了库就不再信任旧启用集」。另有一条容易踩的：`persisted_disabled` 用
`storage_is_persistent()`（**不建句柄**）判断形态，若用 `storage_status()` 会 `ensure_db()`
凭空造一个临时库，`fh_host_shutdown` 的 `closed` 就变得不可解释（capi 往返测试当场红）。

**真机（Xvfb :100，release，`XDG_DATA_HOME=/tmp/fh-p3/xdg`）**：

| 步骤 | 观察 |
|---|---|
| 设置页点 MPV 那一行的开关 | 灰点 +「停用」，其余仍蓝点「启用」；库 `app.plugins/disabled` = `["com.fluxhub.core.mpv"]` |
| 关窗重启 | 日志 `[plugins] 从库恢复停用状态：名单 1 条 / 实际停用 1 个`；该行仍是「停用」 |
| 再点回启用 | 蓝点「启用」；`select count(*) from kv where ns='app.plugins'` = **0**（整行删掉，不留空名单） |

**启停已贯穿播放链路**（独立一次改动，已落地）：

- 判据单一：`Registry::enabled_playback_driver()`（只认已启用且贡献 `play_engine` seam 的插件）
  → 宿主 `playback_admission()`（**纯函数，不进命令表**，避免 selftest/bridge/文档基线连锁改动）。
  壳的 `play_open` 起播前先问判据；无已启用驱动时**明确拒绝**（`E_PLAY_DRIVER_DISABLED`），
  不静默起播。事件里带已启用驱动提供的 `component/plugin`，不再在壳里硬编码回落。
- `PlayerSession::respecting_disabled(engine, disabled)` 按同一份停用名单构造，仲裁的
  `declared_actions()` 只认已启用插件——停用后控制条动作一并消失。
- WebKit 内置播放器用自己的引擎（与注册表里 core.mpv 的引擎不是同一实例），`on_disable`
  的 `Stop` 停不掉画面；因此在 `dispatch` 里加联动：运行中禁用导致 `admissible == false`
  时主动停播。判据与起播同源，不另造口径。
- 两个产品决策（core.mpv 是唯一 `play_engine` 贡献者）：**允许停用最后一个驱动 = 不能播**
  （尊重用户意图，既有门禁/真机已把停用 core.mpv 当合法操作）；**播放中停用立即停播**
  （否则「已停用却仍在播」正是要修的退化）。

**仍不做**：不给已开播后的每条 `player_cmd`/`player_area` 加启用集检查（播放器开着就该能控制）；
不加新共享命令、不碰前端 config 表单。


## 6. 门禁与测试（不做门禁，下次还会漂）

1. **两端字段对齐**：仿 `tests/state_memory_gate.rs::frontend_mirrors`，用 Rust 的 `AppSettings` 字段名与 TS interface 做逐字段比对，少一个字段即红。理由：这轮已经因为"两处各写一份"踩过坑（`skeleton_panel`、`SLOT_WHITELIST` 两端注释都说有门禁、实际没有）。
2. **裸 `localStorage` 门禁**：`src/` 下除 `settingsStore.ts` 与迁移函数外，出现 `localStorage.setItem` 即报错。
3. **默认值完备性**：`SETTINGS_DEFAULTS` 每个叶子键都必须有值（用 TS 的 `Required<...>` 递归断言，编译期就能拦住）。
4. **迁移幂等**：`migrate(migrate(raw)) === migrate(raw)`，仿 `restoreIsStable` 的 10 轮稳定性测试。

## 7. 明确不做

- **不把设置塞进状态记忆五域**：会让人以为"清缓存就重置播放进度"。
- **不做设置项云端同步**：没有账号体系，不做假承诺。
- **不做插件自带设置 UI 代码**：与 `docs/player-slot.md §3` 同一边界——`config_schema` 是数据，表单由宿主渲染；插件自带 JS 组件是另一套工程。
- **不在 P1 就动内核**：先把前端收敛到单键单写入点，L1 再换落点。反过来做会因为"存储换了但 UI 还散"而重复改两遍。

## 8. 一句话路线

**P0 止血（删重复入口 + 修语义 + 单键收敛）→ P1 设置页（外观/播放）→ P2 内核持久化 Storage → P3 插件配置表单。**
每一级都能独立交付、独立回滚，L0 与 L1 之间以 localStorage 兼容层衔接。
