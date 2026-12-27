# S11 收口三项 · 交付说明

| 项目 | 内容 |
| --- | --- |
| 交付项 | S11 可本机真实验证的四项：Flux Field 全量 / B·C 主题与双密度 / 状态记忆全量 / 插件市场在线化 |
| 项目 | FluxHub（Cargo workspace v0.6.0 / edition 2021 / stable 工具链） |
| 交付日期 | 2026-12-09 |
| 交付状态 | **三项已完成并通过验收**（代码已合入工作区） |
| 方式 | 与 Chrono Rail 同法：**Rust 契约内核 + 集成门禁 + 前端同构 + 真机截图 + 文档** |

---

## 1. 范围界定（为什么是这三项）

规格 §8 WBS 的 S11 收口共 9 项。按「能否像 Chrono Rail 一样本机真实验证」分类：

| S11 项 | 可否本机真实验证 | 本轮 |
| --- | --- | --- |
| **Flux Field 全量**（§7B.2） | ✅ 确定性纯算法，可测可截图 | **已交付** |
| **B/C 主题与双密度**（§7A.13/§7A.12/O3） | ✅ 32 令牌映射 + 真机三主题 | **已交付** |
| **状态记忆全量**（§7A.10/O4/五域） | ✅ 四类还原表 + 真机 + SQLite 往返 | **已交付** |
| **插件市场在线化**（§4.10/O8/§661） | ✅ 索引/校验/判定/完整性全可测，本地静态仓库端到端 | **已交付**（见 §9） |
| Windows 壳体 + `--wid` 前置 | ❌ 无 MSVC target / Tauri 依赖（README 明确本机无法编译） | 未做，不伪造 |
| 双宿主全等价矩阵 | ❌ 依赖 Windows 宿主 | 未做 |
| 性能优化 | ✅ 纯函数 bench + 采样钩子 + 真机启动分段 | **第一步 + 启动已交付**（见 `perf-baseline.md`） |
| 崩溃上报 | ✅ panic/信号/未正常退出三类，本地落盘 + 真机触发 | **已交付**（见 `crash-report.md`） |
| 文档 | ✅ 随以上各项同步 | **已同步**（含本文档） |

> 结论：本机可真实闭环的六项全部落地（Flux Field / 主题 / 状态记忆 / 市场 / 性能基线+启动 / 崩溃上报）；
> 只有「Windows 壳」与「双宿主矩阵」因缺 Windows 机明确留白，不以「代码看起来对」冒充「真机可用」。

---

## 2. 交付项一：Flux Field 内容场（§7B.2）

### 2.1 结果

把 §7B.2 的确定性布局算法落成可测纯函数，并接成可真机操作的极坐标图谱视图。

### 2.2 关键改动

| 文件 | 职责 |
| --- | --- |
| `src-tauri/src/shell/flux_field.rs` | 契约内核：相似度/扇区/半径/力导向/折叠/极坐标焦点/降级/详情弹层；8 条库单测 |
| `src-tauri/tests/flux_field_gate.rs` | 10 条集成门禁（含前端同构扫描） |
| `src/lib/stores/fluxFieldModel.ts` | 前端同构常量与布局算法（UTF-8 字节 FNV-1a，与 Rust 一致） |
| `src/lib/components/FluxField.svelte` | 主卡 300×168、节点环、连线、焦点 F 岛、详情弹层、两档降级 |

**核心契约**：
- 相似度 `S = 0.5×主题余弦 + 0.3×同源布尔 + 0.2×时长匹配`，`时长匹配=max(0,1−|T内容−T预算|/T预算)`，`T预算=20min`。
- 8 固定扇区（来源 FNV-1a % 8，同源必同扇区），扇区内按 S 降序。
- 半径 `r=150+(1−S)×270` 钳制后吸附五档 `150/210/270/330/420`。
- 力导向固定 **12 次**，仅切向微调、不跨扇区、确定性。
- `>9` 节点折叠「更多相关」置 `r=420`，翻页每页 ≤9。
- 极坐标焦点：←→ 45° 步进环绕 / ↑↓ 五档 ±1 钳制。
- 降级两档：档1 关模糊/外发光，档2 无 GPU 两列环形列表。

### 2.3 规格裁定与实现修正

- **主题余弦值域**：非负主题向量余弦本就在 `[0,1]`，直接用；**不采用 `(cos+1)/2`**——那会把正交主题错误抬到 0.5，让毫无共同主题的内容拿到一半相似度。单测第一时间抓到并修正。
- **语义半径不直接当屏幕像素**：主卡半宽=150，`r=150` 的节点会压在主卡上、`r=420` 会超出验收窗口。视图把语义档位线性映射到「主卡外缘→图边缘」的显示半径，再整图 scale 进画布——**内核语义不变，只做显示层自适应**。

### 2.4 验证

- 库单测 8/8、门禁 10/10。
- 真机截图 `docs/flux-field-screenshot.png`：主卡标题清晰、节点不压主卡、折叠节点完整可见、连线/焦点环/来源角标齐全，无红条。

---

## 3. 交付项二：B/C 主题与双密度（§7A.12/§7A.13/O3）

### 3.1 结果

三主题（A 纯黑 / B 柔光 / C 浅色）32 令牌逐项映射 + 双密度，切换只改变量与 alpha、洞几何 0px 位移、不重排不黑屏。

### 3.2 关键改动

| 文件 | 职责 |
| --- | --- |
| `src-tauri/src/shell/theme.rs` | 三主题 32 令牌表 + 主题无关组 + 切换契约 + 密度；6 条库单测 |
| `src-tauri/tests/theme_gate.rs` | 9 条门禁（含 A 表与既有插件一致性、前端同构） |
| `src/theme.css` | 从内核表**脚本生成**的三主题令牌（逐字一致） |
| `src/lib/components/ThemeDemo.svelte` | 令牌样本面板 + 主题/密度切换（支持 `#theme=` 深链） |

### 3.3 规格裁定与实现修正

- **B 主题收敛笔误**：`--accent=#E0A458`、`--danger=#E86A5A`、`--warning=#D98F3E`（warning 不是 accent 值）。
- **`--icon-stroke` 冲突**：§7A.13 主题无关组写 `1.7px`，但 §7A.12 的 A 表与既有 `core_theme_a.rs` 均为 `1.5px`。**裁定以既有落地代码为准（1.5px，三主题同值）**，门禁锁定；主题无关组不重复列与 32 表重叠的项，避免两份权威打架。
- **A 表不重复定义**：内核 `TOKENS_A` 与 `plugins/core_theme_a.rs` 逐项一致，门禁 `theme_a_matches_existing_core_plugin` 防漂移。
- **`parse_alpha` 缺陷**：`.88` 曾误解析为 `88`（`"0" + "88"`），修正为 `"0." + rest`。

### 3.4 验证

- 库单测 6/6、门禁 9/9。
- 真机三主题对照：`docs/theme-A.png` / `theme-B.png` / `theme-C.png`。
  - A：深色、蓝 accent、α .88；
  - B：暖棕底、琥珀橙 accent、α .92，几何与 A 逐像素一致（不重排）；
  - C：浅色底、深蓝 accent、α .96、深色文字，几何一致。

---

## 4. 交付项三：状态记忆全量（§7A.10/O4/五域）

### 4.1 结果

五域（首页焦点/内容场权重/图谱视图/播放器/侧栏）状态快照 + 四类还原表 + 冲突兜底 + 重启零偏差，落到可测纯函数并用真实 SQLite 往返验证。

### 4.2 关键改动

| 文件 | 职责 |
| --- | --- |
| `src-tauri/src/shell/state_memory.rs` | 五域载荷、四类还原、冲突兜底、统一还原入口、10 轮稳定性；7 条库单测 |
| `src-tauri/tests/state_memory_gate.rs` | 9 条门禁（含真实 `Storage` 持久化往返、前端同构） |
| `src/lib/stores/stateMemoryModel.ts` | 前端同构还原语义 |
| `src/lib/components/StateMemoryDemo.svelte` | 五域面板 + localStorage 快照 + 模拟重启 |

**四类还原表与兜底**：
| 域 | 返回还原 | 冲突兜底 |
| --- | --- | --- |
| 首页焦点（页面级） | 回原卡片 | 模块被禁 → 就近相邻卡 |
| 内容场权重（模块级） | 滑块/预设/过滤全保留 | 权重全零 → 回默认 0.5/0.3/0.2 并提示 |
| 图谱视图（模块级） | 缩放/平移/选中节点 | 节点下线 → 聚焦最近邻 |
| 播放器+侧栏（会话级） | 播放头/字幕轨/侧栏开合 | 直播已结束 → 提示并给回看入口 |

### 4.3 设计修正

- **统一还原入口返回类型不一致**：`restore_domain(HomeFocus)` 原返回 id 字符串、其余域返回状态 JSON。修正为**五域同构**（输入/输出都是完整状态 JSON），避免「有的返回字符串、有的返回对象」的漂移。

### 4.4 验证

- 库单测 7/7、门禁 9/9（含 `Storage::open_in_memory` 五域写读还原往返）。
- 真机截图 `docs/state-memory-screenshot.png`：四域卡片还原结果 + 兜底文案 + 三操作按钮齐全，无红条。

---

## 5. 验证记录（实际运行）

| 命令 | 结果 |
| --- | --- |
| `cargo test --offline --lib shell::flux_field` | 12/12 |
| `cargo test --offline --test flux_field_gate` | 13/13 |
| `cargo test --offline --lib shell::theme` | 6/6 |
| `cargo test --offline --test theme_gate` | 9/9 |
| `cargo test --offline --lib shell::state_memory` | 7/7 |
| `cargo test --offline --test state_memory_gate` | 9/9 |
| `cargo test --offline --test perf_gate` | 2/2（7 热点 bench + 稳定性） |
| `cargo test --offline --test crash_gate` | 17/17 |
| `cargo test --offline --test crash_hook_gate` | 1/1（信号处理独占进程） |
| `npm run check`（tsc + vite build） | 通过（三次逐项构建均通过） |
| 原生 WebKit 真窗口截图 | 通过（内容场两档 + 主题三档 + 状态记忆 + 市场两档 + 崩溃提示） |
| `cargo test --offline`（全量） | **675 passed / 0 failed**（见 §6） |

---

## 6. 全量基线

- 上一基线（Chrono Rail 后）**576 passed / 0 failed**。
- 四项新增：库单测 **29**（8+6+7+8）+ 集成门禁 **40**（10+9+9+12）= **69**。
- 四项后全量：**645 passed / 0 failed**（36 target）。
- 性能/崩溃/布局再新增 **30**：`perf_gate` 2、`crash.rs` 库单测 3、`crash_gate` 17、
  `crash_hook_gate` 1（独占进程）、`flux_field` 库单测 +4、`flux_field_gate` +3。
- **当前全量：675 passed / 0 failed / 3 ignored / 39 target / EXIT=0**，`cargo test --offline --no-fail-fast`
  干净环境重跑取得（3m13s，不并行 Xvfb）。645 + 30 = 675，逐项对齐。

---

## 7. 兼容性、约束与剩余风险

**已满足**：
- 工具链 stable、edition 2021、workspace resolver 2、release profile 均未改动；无 MSRV 变化。
- **无新增依赖**：三个内核仅用项目既有 `serde`/`serde_json`；前端无新 npm 包；`Cargo.lock` 未变。
- 三个内核均无平台类型（不引用 X11/WebKit/`s2d`），三壳可链接同一份逻辑。
- 新模式以 `pub mod` 接入 `shell/mod.rs`，不改既有命令派发与其余视图。
- 主题 A 令牌与既有 `core_theme_a.rs` 逐项一致（未重复定义权威）。

**剩余风险 / 未覆盖**：
- 状态记忆的真实宿主持久化走前端 `localStorage`（演示级），宿主侧 `state_get/state_set` 命令面未扩（避免牵动 golden fixture 门禁）；内核还原语义已用真实 SQLite 往返验证。
- Flux Field 焦点 OK 播放仍明确回报「演示数据未关联播放源」，不伪造开播；语音/ASR 未接。
- 三主题真机验收在 Xvfb + 原生 WebKit 完成；未在 Windows Tauri2/Qt6 壳实测（内核无平台类型，视图层未跨平台实测）。
- 受环境所限的两项（Windows 壳、双宿主矩阵）未做，见 §1；性能与崩溃上报已补齐，见 `perf-baseline.md`、`crash-report.md`。

---

## 8. 交付物清单

```
src-tauri/src/shell/flux_field.rs           Flux Field 内核 + 8 库单测
src-tauri/src/shell/theme.rs                三主题/密度内核 + 6 库单测
src-tauri/src/shell/state_memory.rs         状态记忆内核 + 7 库单测
src-tauri/src/shell/market.rs               市场内核（索引/校验/判定/完整性）+ 8 库单测
src-tauri/tests/flux_field_gate.rs          10 条门禁
src-tauri/tests/theme_gate.rs               9 条门禁
src-tauri/tests/state_memory_gate.rs        9 条门禁（含 SQLite 往返）
src-tauri/tests/market_gate.rs              12 条门禁（含真实仓库索引与端到端安装）
src/lib/stores/fluxFieldModel.ts            前端同构（布局）
src/lib/stores/stateMemoryModel.ts          前端同构（还原）
src/lib/stores/marketModel.ts               前端同构（市场：semver/校验/浏览/判定/完整性）
src/theme.css                               三主题令牌（脚本生成）
src/lib/components/FluxField.svelte         内容场视图
src/lib/components/ThemeDemo.svelte         主题/密度预览
src/lib/components/StateMemoryDemo.svelte   状态记忆演示
src/lib/components/MarketView.svelte        插件市场视图（§661 卡片网格）
src/App.svelte                              新增三视图入口（改）
src-tauri/src/shell/mod.rs                  模块导出（改）
src/main.ts                                 引入 theme.css（改）
docs/flux-field-screenshot.png              真机截图
docs/theme-A.png / theme-B.png / theme-C.png 三主题对照
docs/state-memory-screenshot.png            真机截图
docs/market-screenshot.png                  真机截图（市场首屏）
docs/market-scrolled.png                    真机截图（滚动态：黄条 + .fxp 空位卡）
docs/s11-delivery.md                        本文档
```

验证入口：`cd /data/usershare/sunyp/download/FluxHub && cargo test --offline`。

---

## 9. 交付项四：插件市场在线化（§4.10 / O8 / §661）

### 9.1 结果

把市场从首片的「本地 `.fxp` 安装」推进到**可上架、可检索、可判定、可校验**的在线形态：
索引模型与全量校验、浏览与排序、版本/依赖/冲突/内核门槛判定、下载完整性与安装链贯通。
落盘仍复用 `kernel::installer` 九步，不另造安装器。

### 9.2 关键改动

| 文件 | 职责 |
| --- | --- |
| `src-tauri/src/shell/market.rs` | 索引模型 + 校验 + semver + 浏览 + 可装性 + 完整性；8 条库单测 |
| `src-tauri/tests/market_gate.rs` | 12 条门禁（真实仓库索引、端到端安装、篡改拦截、前端同构与产物） |
| `src/lib/stores/marketModel.ts` | 前端同构（semver / validateIndex / browse / decide / verifyPackage） |
| `src/lib/components/MarketView.svelte` | §661 卡片网格 + 220 分类侧栏 + 搜索排序 + 权限角标 + `.fxp` 空位卡 |

**核心契约**：
- 索引 `schema_version=1`；单包上限 64MB；信任等级仅 `official/signed/unsigned`（`tampered` 强制拒上架）。
- 分类与权限直接取自内核 `Category::as_str` / `Permission::as_str`，不另立字符串表。
- semver：数字序（1.10 > 1.9）、正式版 > 同号预发布、build 元数据忽略、拒前导零。
- 判定顺序：非法 → 内核门槛 → 缺依赖 → 冲突 → 未装 / 最新 / 更新 / **降级拒装**。
- 完整性：体积先判、再比 sha256；非安全上下文无法算摘要时明确回报「无法校验」，不假装通过。

### 9.3 实测缺陷与修正

- **卡片底部压字**：评分/下载量与「配置」「已装」按钮挤在同一行互相覆盖（真机截图发现）→ 改两行布局 + 下载量缩写（1.3 万）。
- **关闭态开关不可辨**：轨道 `#202a38` 与卡片 `#161d28` 对比不足 → 提亮轨道与圆点。
- **前端分类漂移**：TS 侧曾多出内核不存在的 `subtitle_provider`（字幕解析包实际为 `ui_extension`）→ 与内核 10 项严格对齐。
- **门禁断言过严**：`g23pro` 是 core 设备 profile，清单信任等级本为 `official`，断言改为集合判定。

### 9.4 验证

- 库单测 8/8、门禁 12/12。
- 端到端（门禁内真实执行）：真实 10 个清单 → 索引校验零问题 → `pack_fxp` 产物 → 体积/sha256 校验 →
  `inspect`/`commit` 九步安装 → `market.catalog` 写入 `com.acme.translate.version=0.6.0` → 再判 `UpToDate`。
- 篡改拦截：同长度改一字节 → `HashMismatch`（安装链只校验清单签名，拦不住载荷替换，故市场侧必须先比摘要）。
- 真机：`docs/market-screenshot.png`（10 卡 + 分类计数 + 「需内核 0.7.0」灰按钮）、
  `docs/market-scrolled.png`（未信任 2px 黄条 + 虚线「＋ 从文件安装 .fxp」）。

### 9.5 诚实边界

- 索引是**本地静态 JSON**，未接公网仓库/CDN/评分服务；`fetch` 与公钥分发未实装。
- 市场安装复用内核九步，**未新增宿主命令**（避免牵动 golden fixture）；视图内的「安装/启用」是视图态演示。
  （**后续已补**：S12 增宿主命令 `plugin_repo_list` / `plugin_install_inspect` / `plugin_install_commit`，
  市场安装/更新改走真实 `.fxp` 九步并落库；未上架条目区分 `随宿主` / `侧载 .fxp` 并给侧载更新入口；
  可选本机目录源 `FLUXHUB_LOCAL_REPO_DIR` 给侧载插件提供仓库式安装/更新（不设则行为不变），
  见 `docs/change-note-2026-12-15.md` §23–§29。）
- 市场网格随页面滚动（壳层为演示页，未做独立滚动容器）；正式播放端应固定视口。

---

## 10. P1：内容场放置层（布局修正）

### 10.1 问题（来自验收观察）

真机截图 `docs/flux-field-screenshot.png` 里节点挤在右下角且互相重叠——不是本轮改动引入，是 Flux Field 视图一开始就有的布局缺陷，
但四项验收时按「语义位置正确」放行，属于**验收标准漏项**。

### 10.2 根因（三条叠加）

1. **坐标写死**：`.graph` 固定 `1000×1000` 画布 + `GRAPH=1000` 常量，视图被缩放到实际视口后，包围盒右下角恰好落在主卡右下方，
   节点整体偏移到一角。
2. **语义半径当像素用**：内核 `r=150+(1−S)×270` 是语义量，视图直接当 px 画，与主卡尺寸、视口大小无关，
   小视口下必然压主卡、大视口下又空。
3. **分页后节点扎堆**：同页节点按相似度取，天然都靠同一扇区（local/book 哈希同区），一页只剩一个来源。

### 10.3 处置

| 层 | 改动 |
| --- | --- |
| 内核（`flux_field.rs`） | `LaidNode` 增 `x/y`（相对主卡中心偏移）；新增 `layout_fit` 避让放置层：矩形按轴判冲突，放不下先扩角度跨度（45°→135°，15° 步进）再放宽环数（r=260 起，+68/环，最多 6 环） |
| 内核（分页） | 扇区轮转：先给每个扇区发一个最相似节点，再第二轮补齐，避免单页单源 |
| 内核（容量） | `page_capacity(w,h) = clamp(short/100, 4, 9)`、`content_extent`、`fit_scale`（下限 0.3） |
| 前端同构 | `fluxFieldModel.ts` 同步 `layoutFit`/`pageCapacity`/`contentExtent`/`fitScale` |
| 视图 | 删 `GRAPH`/`GC`，`.graph` 改零尺寸原点（`left/top:50%` + `transform-origin:0 0`）；`svgBox` 由 `contentExtent` 决定；画布高 `clamp(340px, calc(100vh - 232px), 680px)`；HUD 显示「每页 N」 |

### 10.4 验证

- 新增门禁 3 条（`flux_field_gate` 10 → 13）：三档视口 × 全部分页**两两 gap ≥ 16px、不压主卡、scale > 0.3**；
  放置确定性 + 同组连续；`page_capacity` 随短边单调。
- 库单测 8 → 12（避让、扩角度、扩环、容量）。
- 真机两档：`docs/flux-field-screenshot.png`（1120×760，每页 5）、`docs/flux-field-1400.png`（1400×900，每页 7），
  节点分布在主卡四周、无重叠、无裁切。
- 全量回归：675 passed / 0 failed（见 §6）。

### 10.5 诚实边界

- 只在 1120×760 / 1400×900 两档软光栅下验过；更高 DPI 或超宽屏的 `page_capacity` 上限 9 未实测。
- 节点仍不可拖动、扇区不可手调；改为「语义位置 + 屏幕放置」两层后，语义半径不再等于显示半径，对外文档需同步措辞。
- 布局细节见 `docs/flux-field-layout.md`。
