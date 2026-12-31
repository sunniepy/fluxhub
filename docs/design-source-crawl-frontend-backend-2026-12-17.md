# FluxHub 直播源爬取 · 前端 / 后端优化设计 · 2026-12-17

> 状态：**设计稿，未编码、未构建、未安装**。本轮只写文档，不改任何代码。
>
> 定位：master 稿（`design-source-crawl-master`）给出「做什么、改哪些文件」，本文下沉到「前端怎么组织状态与渲染、后端怎么分层实现与节流」，是它的实现层深化。命令契约、配置 schema、七段流水线、安全边界沿用 master，不在本文重述；本文只在两端各自的**实现范式**上做优化，并确保与现有基座逐字对齐。

---

## 1. 为什么要单独做前后端优化

master 稿的 §12 改动清单只写了「新建 `sourceStore.ts` / `source_iptv.rs`」，但没回答两类实现问题：

- **前端**：大候选列表/大频道列表怎么渲染不卡？进度事件怎么来而不刷屏？配置首帧怎么不闪？二次确认怎么和现有样式统一？
- **后端**：8 条命令（按联网与否分内核/壳侧两层，master §7.2）怎么在 async 线程池里跑且不互相阻塞？探活并发怎么限？进度事件与失效提醒事件怎么聚合？字符串错误怎么让前端能分类？

这两类问题决定了功能是「能用」还是「好用且不翻车」。本文逐条给出可落地方案，全部基于真实源码范式（§7 核对 AK–AY）。失效提醒的前端实现见 §2.4，与 master §6.5 同源。

---

## 2. 前端优化

### 2.1 Store 分层：四份 writable，同步/异步分离

沿用 `settingsSync.ts` 的核心教训——**同步 store 首帧读缓存，异步命令只做搬运，不建第二份真值**。新建 `sourceStore.ts`，把状态切成四份，各自职责单一：

| store | 类型 | 内容 | 来源 |
| --- | --- | --- | --- |
| `sourceConfig` | `writable<SourceConfig>` | 配置（发现器/源/编辑/健康/limits） | `source_config_get` + localStorage 首帧缓存 |
| `sourceCandidates` | `writable<SourceCandidate[]>` | 发现候选 + trust + 勾选态 | `source_discover` |
| `sourceReport` | `writable<RefreshReport \| null>` | 刷新报告（§master 9.2） | `source_refresh` 返回 + progress 累积 |
| `sourceRuntime` | `writable<RuntimeState>` | `phase`、`paused`、`progress`、`busy` | progress 事件 + 命令前后 |

**三条边界（照搬 settingsSync，别越过）**：

1. **不建真值**：内存里配置只有 `sourceConfig` 一份；localStorage 只是首帧缓存，异步对账按 `rev`/`version` 裁决，相同就不写（避免启动即覆盖另一壳的值）。
2. **不猜**：`source_config_get` 报错或 `storage:"ephemeral"` 时，整体停用持久化，只留内存；绝不把「这次没落盘」显示成「已保存」（`settingsSync.ts:29-33,55-57` 的既有语义）。
3. **不抢**：`source_config_set` 走 400 ms debounce 合并连改（同 settingsSync 的 `PUSH_DEBOUNCE_MS`），且对账完成前不推送，防止默认值盖掉库里真值。

`RuntimeState` 是前端唯一的可视状态机：

```
idle → discovering → discovered(可勾选) → refreshing → done
                                              ↘ paused ↗
任意态 → error（保留上一份 sourceReport，不清列表）
```

按钮态、禁用态、报告条全部由它派生，不散落在组件内 `$state`——避免「进度到了但按钮还没解锁」这类竞态。

### 2.2 大列表渲染：复用 PlaylistImport 已验证的虚拟窗口

候选清单可能上百、频道列表上千，不能整份 `each` 渲染。`PlaylistImport.svelte` 已有一套实测可用的虚拟化范式，直接复用：

- `$state.raw` 存大数组（`:77`）——避免 Svelte 对大对象做深层代理，这是之前性能优化的关键点；
- `visibleWindow(count, scrollTop, viewportH, rowH, overscan)` → `rendered = visible.slice(win.start, win.end)`（`:135-136`），只渲染可视行 + 6 行缓冲；
- `createHighlighter(terms)` 用 `$derived` 预编译一次（`:128`），模板里复用，不在每行重编译；
- `onRowsScroll` 按**首行号**节流：`Math.floor(next/step) === Math.floor(scrollTop/step)` 就直接 return（`:355-360`），行内像素滚动不触发重算。

`SourceManager.svelte` 的候选列表与频道预览列表都用这四个件套。额外两条：

- 行高固定（`rowH` 常量），候选行加 trust 徽标但**不改变行高**，否则虚拟窗口算错；
- 勾选态不要放进 `sourceCandidates` 数组元素里逐项改（会触发大数组重排），单独用 `selected: Set<string>` + `Set` 的增删，行组件按 `selected.has(url)` 派生。

### 2.3 进度事件：走现有 onNativeEvent，前端做节流聚合

不新增前端依赖、不新增事件通道。`bridge/tauri.ts:55-104` 已用 `plugin:event|listen` 把宿主事件翻成 `NativeEvent{topic,payload}`（`bridge/types.ts:29-32`），前端只需在 `remote.ts:171` 那条 `onNativeEvent` 旁路再挂一个分支：

```ts
if (event.topic === 'source:progress') applyProgress(event.payload);
```

**后端会高频发进度**（每源、每阶段），前端不能每条都 `sourceRuntime.set`——否则 N 源 × 7 阶段会在一秒内触发几十次重渲染。前端侧做两层收敛：

1. **按帧合并**：用 `requestAnimationFrame` 把同一帧内的多条 progress 合并成一次 set，只保留最新 `done/total/stage`；
2. **阶段级去重**：只有 `stage` 变化或 `done` 跨越阈值（如每 5%）才更新 UI，纯数字小幅跳动丢弃。

`unlisten` 要在组件 `onDestroy` 里调用（`tauri.ts:108-113` 返回的取消函数），避免源管理页反复开关导致监听器堆积——这是 `remote.ts` 已经踩过并解决的坑。

### 2.4 失效提醒：浮层 / 徽标双路径 + `notified` 防重复（与 master §6.5 对齐）

master 定了 L0 静默 / L1 一次 / L2 强提醒，判定在后端（刷新末尾据 `perSourceOnly`、`failed/sources`），前端只消费。前端这侧最容易踩的坑是**把提醒状态挂在 OSD 浮层上**——浮层是内存态、弹完即消失，根本不适合当持久提醒的真值。必须把两条通道分开：

| 通道 | 载体 | 生命周期 | 职责 |
| --- | --- | --- | --- |
| OSD 浮层 | `source:alert` 事件 → `osd.show()` | 瞬时：`$effect` 跟随、2.2s 后 `visible=false`（`RemoteOsd.svelte:25-28`） | 当下响一次 |
| 页面徽标 | `SourceConfig.health[].notified` 派生 | 持久：落盘、跨页面开关与 App 重启 | 之后一直可查 |

**关键事实（已核对，见 §7 AW/AX）**：`osd` store（`remote.ts:26`）是内存态 toast，不落盘、页面读不到。所以浮层消失时状态就断了——指望"弹完的浮层"去刷新徽标，逻辑上走不通。徽标必须有独立、可重建的真值，即落盘的 `health[].notified`（0 未提醒 / 1=L1 / 2=L2）。

**徽标是纯派生，不建第五份 store**：沿用 §2.1「不建真值」边界，徽标由 `sourceConfig` 里的 `health[].notified` 用 `$derived` 派生，不单开 writable、不在组件内 `$state` 另存一份。这样它与后端真值始终同源。

**三条刷新路径（覆盖"浮层弹时页面没开"），前端职责如下**：

1. **mount 重建**：`SourceManager.svelte` 在 `onMount` 调 `source_config_get`，从 `health[].notified` 派生徽标——覆盖"刷新时用户在播放页、源管理页没打开、事件错过"的情形。这是首帧真值来源，不依赖任何事件。
2. **页面开着时旁路更新**：`source:alert` 走 App 级 `onNativeEvent` 旁路（与 §2.3 的 progress 同一通道、`NativeEvent` 统一 topic），不在页面组件内订阅。收到后做两件事——① `osd.show()` 弹浮层（一次）；② **回源** `source_config_get` → `sourceConfig.set()` → 徽标由 `$derived` 自动重算。**不直接写 store 里的 `notified`**，避免与后端落盘真值形成两处真值（同 settingsSync「不建真值」边界）。
3. **防重复由后端保证**：`notified != 0` 时后端不再发 `source:alert`，浮层不重弹、徽标仍显示——前端无需自己记"弹过没"。用户确认走第 8 条命令 `source_alert_ack{pluginId, sourceId?}`，后端清 `notified` 并落盘，前端回源拉取后徽标消失；源恢复（`health.s=0`）同样由后端清。这两处前端都只做"触发 + 回源"，不改真值。

**订阅挂载点**：`source:alert` 的 `onNativeEvent` 分支必须放在 App 级（`remote.ts:171` / `App.svelte:437` 那类挂载点），与 progress 分支并列，不能塞进 `SourceManager.svelte` 内——否则浮层弹时页面没开就收不到，恰好漏掉最需要提醒的场景。浮层组件本身 App 级已挂载（`App.svelte:948`），无需新增。

**明确不做**：不引入系统级通知（不申请 `core:notification`、不用 OS toast）；提醒只在应用内（浮层 + 页面徽标 + 报告条）。三条路径都不新增前端依赖、不新增事件通道（复用 `NativeEvent{topic,payload}`，§2.3）。

### 2.5 命令封装：纯函数下沉 + 三态 mock

沿用 `marketModel.ts` 的范式——**把可测的纯逻辑从组件里抽出来**：`normalize_url` 的前端预览、`trust` 徽标映射、`RefreshReport` 的计数格式化、`reason(error)` 的剥前缀，都做成 `sourceModel.ts` 里的纯函数，可单测，组件只管编排。

bridge mock（`bridge/index.ts`）对 8 条命令做**三态**，不一律伪造成功：

- `source_config_get/set`、`source_discover`、`source_alert_ack`：返回结构正确的假数据（供预览走通 UI，`source_alert_ack` 返回 `{notified:0}`）；
- `source_refresh`：**明确报错**（与 epg_fetch 的处理一致），预览环境不做假刷新，避免误以为真拉到了源；
- `source_rollback`：返回 `preview:true` 的空列表并提示「预览模式无快照」。

### 2.6 二次确认与错误展示：统一到既有样式

三处破坏性操作（覆盖播放列表、回滚、dismiss 删源）都走**内联二次确认条**，复用 `MarketView.svelte` 的 danger bar（`--danger` 语义色）与 `EpgGrid.svelte` 标题栏确认条的同款交互——第一次点击展开确认（显示将影响多少条），第二次才执行，取消可关。

错误展示用 `reason(error)` 剥掉 `source_*:` 前缀（同 `EpgGrid` 的既有函数）。**注意现状约束**：后端 `HostReply.error` 只有字符串、没有结构化 code（`host_api.rs:125-140`），前端只能按字符串关键字分类——这是 §3.5 后端优化要补的接缝，前端先按字符串做，后端补 code 后前端可直接升级分类而不用改 UI。

### 2.7 可访问性与状态提示

- 候选行是按钮，键盘可达；trust 徽标用文字 + 颜色双编码（不只靠颜色，防色弱）；失效徽标（L1/L2）同样文字（"源失效"）+"级别色"双编码，点击可展开受影响的独有频道并触发 `source_alert_ack` 确认；
- `busy` 时按钮 `disabled` + `aria-busy`，暂停按钮独立可用（长任务中的可控性）；
- 报告条每条失败可展开看原因，附「回滚 / 重试 / Reset 解卡」三个动作，Reset 只清 `sourceRuntime`，不动配置与列表。

### 2.8 R52：左栏源管理优化与 Relay 中枢对接

- **地址规范化 / 查重**：`sourceModel.normalizeFeedUrl` 去空白、无协议自动补（本机 / 内网补 `http://`，其余 `https://`），只放行 http(s)；`findFeedDuplicate` 按规范化 URL 查重（发现源 / 已确认源），重复时保留输入并提示，不再盲目追加。
- **移除可撤销**：左栏发现源、已确认源「删除 / 移除」后结果条带「撤销」，`restoreDiscoveryEntry` / `restoreSourceEntry` 按原位置放回（重复 id 幂等）。
- **Relay 中枢订阅**：左栏新增「中枢地址 + 订阅密钥」草稿（本机界面缓存 `fluxhub.source.relay.v1`，不写入源配置），`relayOutputUrl` 拼出 D 盘 Relay 中枢的 `/sub/m3u?key=…` 输出，预览地址对 key 打码（`maskRelayOutputUrl`）；可一键「加入已确认源」（`addSourceEntry`，kind=m3u）或「作为发现源」。
- **本机私网门禁联动**：Relay 默认 `http://127.0.0.1:8787` 属私网，`relayOutputUrl().needsPrivate` 为真且当前未开启 `allowPrivate` 时，加入动作会自动开启「允许私网地址」并在结果条明确说明；列表里 Relay 输出带 `Relay` 标签（`isRelayOutputUrl`）。
- **R53 细节**：`parseRelayOutputUrl` 支持把用户粘贴的完整 `/sub/m3u?key=…`（或反代 / `catalog.json`）拆回地址 + 密钥；密钥框可显隐切换；「复制输出地址」走 Clipboard API + 兜底并提示勿外传；发现源 / 已确认源共用筛选框（地址 / 类型 / Relay 标签，无匹配显示空态，不改变撤销索引逻辑）。
- **R54 已确认源控制**：对齐后端 `SourceEntry.enabled` / `priority`——每行启用复选框（停用不参与刷新，地址置灰）、优先级 `0–100` 数字输入（越界 / 非法收敛回写）、发现源 / 已确认源「全部启用 / 全部停用」批量操作；store 提供 `toggleSourceEnabled` / `setSourcePriority` / `setAllDiscoveryEnabled` / `setAllSourcesEnabled`。
- **R55 占位符与候选批选**：`parseRelayOutputUrl` 识别 Relay 输出预览的 `?key=<key>` 占位符（不当作真密钥），粘贴时只回填干净中枢地址并提示补填签发 key；右栏候选新增「仅高可信 / 全选 / 清空」批量勾选。
- **R56 候选筛选与编辑映射撤销**：右栏候选显示高/中/低可信计数，支持按地址或可信度筛选；「仅高可信 / 全选」作用于当前筛选结果；编辑映射删除改为可撤销（`restoreChannelEdit` 按原位放回，重复 key 幂等）。
- **R58 Relay 仅直播**：`relayOutputUrl` 第 4 参数 `liveOnly`，勾选后输出地址追加 `&kind=live`；草稿 `fluxhub.source.relay.v1` 记 `liveOnly`；`parseRelayOutputUrl` 识别 `kind=live` 并返回 `liveOnly:true`；默认不勾选 = 与 Relay 输出预览一致的全量 live/vod/music。
- **R59 Relay 探测**：宿主 `source_relay_probe{url, allowPrivate?}` 走 WinHTTP 真实 GET `/sub/m3u`，返回 `{online, status, channels(#EXTINF 计数), elapsedMs, error?}`（401/403/404/429 人话原因，超时/不可达不抛错，日志不含 key）；源管理「探测中枢」按钮按当前草稿 + 仅直播生成地址并展示摘要；复制 / 加入已确认源 / 作为发现源同步使用 `relayLiveOnly`。

---

## 3. 后端优化

### 3.1 命令层：按联网与否分层，单一分发点

8 条命令按 master §7.2 定案**分两层**，不搞一刀切：

- **内核层**（进 `SHARED_COMMANDS` `host_api.rs:61-116` + `dispatch_shared`，`all_commands()` 自动汇总）：`source_config_get/set`、`source_candidate_dismiss`、`source_rollback`、`source_refresh_pause/resume`、`source_alert_ack`——纯配置/快照/标志/确认，零网络 I/O，三壳共用同一份实现，`host_contract_gate` 与 `probe-windows-contract.mjs` 靠两个常量做门禁，不改门禁逻辑。
- **壳侧**（各壳 `host_command` match 分支、注入 transport，与 `epg_fetch` 同构）：`source_discover` / `source_refresh`——必须联网，`dispatch_shared` 无网络缝（`host_api.rs:2411` 签名只带 `HostShell`），塞进去要改 3 壳调用点且破坏"共享层无 HTTP 客户端"边界。

两条联网命令在 Windows 壳同样走 `#[tauri::command(async)]`（`main.rs:53`）的 `host_command`，因此 `source_refresh` 跑在线程池，**不阻塞 UI**——这是前端 §2.3 敢做高频进度事件的底气。并发/暂停状态单例（`RefreshRuntime`）放内核，壳侧 `source_refresh` 读写它，这样 `pause/resume` 留在内核享受门禁。

`SourceEvent` 新增 `Progress`、`Alert` 两个变体（`source.rs:284-287` 现仅 `Loaded`/`Error`），`topic()`/`payload()` 补分支：`Alert` 即 §2.4 的 `source:alert{level, sourceIds}`，由刷新末尾判定 L1/L2 后 emit。三壳事件语义一致由门禁逐字段核对。

### 3.2 并发模型：信号量限流 + 间隔节流 + 可暂停

探活是最重的一段，`source_refresh` 内部按 master §9.1 组织：

- `concurrency`（1..16）用 `tokio::sync::Semaphore` 或等价计数信号量限制在途请求；禁用并发（=1）退化为串行，便于单测复现；
- `intervalMs` 对**同一 host** 做最小间隔节流，配合内存 `host_key` 缓存（TTL 到期重探）——防限流三件套（master §5.4）；
- 暂停/继续：用 `OnceLock<Mutex<Option<RefreshRuntime>>>` 单例（与 `DB`/`EPG`/`REMOTE` 同构，`host_api.rs:1040,1854,1341`）存 `paused` 标志与当前源索引；`source_refresh_pause/resume` 只改标志，worker 在每源边界检查，从当前索引继续，不从头重跑。

**锁的粒度**：`RefreshRuntime` 的 Mutex 只保护标志与索引，绝不在锁内做网络或解压——否则 async 线程会被串行化，等于取消并发。这是现有单例（DB/EPG）已经遵守的原则，沿用即可。

### 3.3 事件聚合：后端也做一层节流

前端 §2.3 做了合并，后端仍要**控制 emit 频率**：每源结束时发一条 progress（而非每阶段每条线路一条），阶段级变化（discover/fetch/sniff/probe/merge/overlay/publish）各发一条，总计约「源数 + 7」条，而不是 N×M 条。用 `app.emit(NATIVE_EVENT, payload)`（`main.rs:285`）走统一 topic，靠 `payload.topic(source:progress)` 区分，与 `remote:key` 共用一条事件通道，不新增通道。

进度 payload 保持小而固定：`{ plugin, stage, done, total }`；详细失败原因进最终 `RefreshReport`，不塞进每条事件（事件丢了也不影响报告完整）。

**失效提醒事件 `source:alert` 是低频、只在刷新末尾判定后发一条**（与高频 progress 分开）：后端先写 `health[].notified` 落盘（真值），再 emit `source:alert{level, sourceIds}`（瞬时通知）。`notified != 0` 时不发——"一次"语义在后端闭环。这条事件与 progress 共用 `app.emit(NATIVE_EVENT)` 通道，靠 `payload.topic` 区分，前端 §2.4 的 App 级分支消费。

### 3.4 数据流：纯函数 + 壳体注入，零拷贝优先

七段流水线放在 `source_iptv.rs`，全部是**无副作用的纯函数**（发现器/解析/归一/评分/去重/Overlay/并集），网络由壳体通过 `SourceTransport` 注入（`net_transport` 双入口，master §3.2）。这样内核单测不需要真网络，崩溃后重跑安全。

**`net_transport` 双入口硬约束（master §3.2 权威，此处只提醒不重述）**：爬取链路只能走 `SourceTransport::fetch` 文本入口（`body:String`），**绝不**调用 EPG 的 `download_bytes` 字节入口——后者只为保 gzip `1f 8b` 魔数而存在，混用会让爬取侧拿到被 UTF-8 破坏的字节或让 EPG 断链。后端实现两条联网命令时，`source_refresh`/`source_discover` 注入的 transport 必须是文本入口，与 `epg_fetch` 的字节入口严格分家；回归以 master §3.2 的 ignored 测试 `fetch_real_epg_is_gzip` 为准。

性能热点按优先级处理（避免过度优化）：

| 热点 | 优化 | 依据 |
| --- | --- | --- |
| `normalize_url` / `channel_key` | 结果按 URL hash 缓存（`fxhash`），同 URL 不重复归一 | 四层去重都调它（master §5.3） |
| `sniff_content` | 只取 body 前 512 字符判定（master §5.2） | 避免扫描整份响应 |
| 别名表匹配 | `source_config_set` 时预编译正则（master §8.3），运行期只 match | 防 ReDoS + 免重复编译 |
| Host 缓存 | `host_key(url)` → 一次探活结果复用，TTL 到期失效 | master §5.4 |
| 列表序列化 | 一次构好完整 `Playlist` 再原子写，不增量写多次 | master §6.1 原子发布 |

字符串尽量用 `&str` 切片与 `Cow<str>`，不在流水线里反复 `to_string()`；但这属于细节，**只有在单测暴露热点后才做**，不预先铺开。

### 3.5 错误码：给 HostReply 加可选结构化 code（前后端接缝）

现状 `HostReply{ok, result, error:Option<String>}`（`host_api.rs:125-140`）只有字符串错误，前端无法可靠分类。优化方案：**新增可选字段** `code: Option<String>`，`to_json()`/`from_json()` 同时兼容三壳线上格式（缺 `code` 视为 None），保持向后兼容：

```
SourceError::code() 的 9 个 code → 填进 HostReply.code → 前端按 code 分类
```

`SourceError` 已有的 `E_SOURCE_TIMEOUT` / `E_SOURCE_NETWORK` / `E_SOURCE_PARSE` 等 9 个 code 直接复用（master §5.1），不新造错误体系。前端 `reason()` 仍剥前缀兜底，两侧同时工作：这是唯一需要同时改前后端的接缝，排在 M4（命令层）之后、M6（前端面板）之前，避免前端先写成字符串分类又要返工。

### 3.6 存储与体积：配置进事务、快照走文件

- 配置写入复用 `plugin_config_set` 的 32 KiB 校验（`host_api.rs:1628` 按 `text.len()` 拒收）与 `unchecked_transaction()` 原子写（`storage.rs:361-365`）——健康/编辑/别名都序列化进 config，不新建表（master §7.3）；
- 好快照写 `%LOCALAPPDATA%\fluxhub\snapshots\source-last-good.m3u`，用临时文件 + rename 原子替换（master §6.1），只留一份；
- storage 已开 `busy_timeout=5000` + `synchronous=NORMAL`（`storage.rs:146`），源刷新期间不影响设置页写入；配置 schema 演进只在命令层补默认值（master §7.1），**不动 DB 的 `user_version`**。

---

## 4. 前后端协作时序（一次刷新）

```
前端                                      后端（async 线程池）
 source_refresh ──────────────────────────► dispatch_shared → source_iptv::refresh
   sourceRuntime.busy=true                   七段流水线（纯函数 + transport 注入）
                                        ◄── source:progress{stage,done,total} ×(源数+7)
 applyProgress（rAF 合并 + 阶段去重）          每源边界检查 paused
                                        ◄── 最终 RefreshReport + code（失败分类）
                                        ◄── source:alert{level,sourceIds}（L1/L2，低频、末尾一次）
 [App 级 onNativeEvent] osd.show() 浮层一次 + 回源 source_config_get → 徽标由 notified 重算
 sourceReport.set(report)                  原子发布 + 好快照 + health[].notified 落盘
   busy=false / phase=done
 [用户点覆盖确认] source_refresh 已含发布    Overlay 重放 → playlistSession 复用 rememberPlaylist
 [用户点徽标确认] source_alert_ack ────────► 清 health[].notified 落盘 → 前端回源 → 徽标消失
```

关键点：**前端不需要单独「导入」步骤**——`source_refresh` 在后端已按 master §3.3 复用 `m3u_admission → m3u_import → playlist::from_bytes` 原子发布，前端拿到报告即列表已更新；「二次确认」在发命令前拦截，不在发布后再问。

提醒是**独立于刷新结果的一条旁路**：浮层由 `source:alert` 事件当下响一次，徽标由落盘的 `health[].notified` 派生、可跨会话重建。二者真值不同源（§2.4），时序上即使浮层 2.2s 消失、或刷新时源管理页没开，徽标仍在 mount 时重建。

---

## 5. 改动清单（前端 / 后端，本轮不执行）

**前端**

| 文件 | 改动 |
| --- | --- |
| `src/lib/stores/sourceStore.ts`（新建） | 四份 writable + `RuntimeState` 状态机 + 400ms debounce + 对账三边界；失效徽标由 `health[].notified` `$derived` 派生（不建第五份 store） |
| `src/lib/stores/sourceModel.ts`（新建） | trust 徽标、报告格式化、`reason()`、提醒级别→文案/色映射等纯函数 |
| `src/lib/components/SourceManager.svelte`（新建） | 虚拟窗口列表 + Set 勾选 + trust 徽标 + 内联确认条 + 报告条；`onMount` 拉 config 重建徽标、确认触发 `source_alert_ack` |
| `src/lib/bridge/index.ts` | mock 8 命令三态（discover/alert_ack 假数据 / refresh 报错 / rollback 空预览） |
| `src/lib/stores/remote.ts` 或新订阅点 | App 级 `source:progress`（rAF 合并）+ `source:alert`（浮层 + 回源刷新徽标）两分支 + `onDestroy` unlisten |
| `src/App.svelte` + 左侧导航 | 挂「源管理」入口；`source:alert` 订阅挂 App 级、浮层复用已挂载的 `App.svelte:948` |

**后端**

| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/plugins/source_iptv.rs`（新建） | 七段流水线纯函数 + 缓存 + 并发限流骨架；刷新末尾判定 L0/L1/L2、写 `health[].notified`、发 `source:alert` |
| `src-tauri/src/shell/host_api.rs` | 内核 6 命令（含 `source_alert_ack`）进 `SHARED_COMMANDS`/`dispatch_shared`；两条联网命令留壳侧；`HostReply.code` 可选字段；RefreshRuntime 单例；复用 `m3u_admission`；`notified` 写入/清理 |
| `src-tauri/src/seam/source.rs` | `SourceEvent::Progress` + `SourceEvent::Alert` + `topic()`/`payload()` |
| `src-tauri/tests/source_probe_dedup.rs`（新建） | 验效/去重/并发上限/错误码映射单测 |
| `windows-shell/src/net_transport.rs`（新建） | 双入口 WinHTTP + SSRF + emit 聚合 |
| `windows-shell/src/main.rs` | 路由新命令（沿用 async）；与现有 emit 通道合流 |

---

## 6. 测试要点（在 master §13 之上补前后端专项）

| 端 | 用例 | 预期 |
| --- | --- | --- |
| 前端 | 1000 条候选滚动 | 只渲染可视行 + 6 缓冲，滚动不掉帧 |
| 前端 | 同帧 20 条 progress | rAF 合并为 1 次 set，不刷屏 |
| 前端 | 源管理页反复开关 | 监听器数不增长（unlisten 生效） |
| 前端 | 预览点 `source_refresh` | 明确报错，不伪造成功 |
| 前端 | 连改配置 10 次 | 400ms debounce 后只写 1 次库 |
| 前端 | L1 浮层弹时源管理页未开，事后切过去 | `onMount` 拉 config，徽标仍显示（不依赖事件） |
| 前端 | 页面开着收到 `source:alert` | 浮层弹一次 + 回源刷新徽标，store 内 `notified` 未被前端改写 |
| 前端 | 点徽标确认 / 源恢复 | 触发 `source_alert_ack` → 回源 → 徽标消失 |
| 后端 | `notified` 已置位的源再刷新失效 | 不再发 `source:alert`，浮层不重弹、徽标常驻 |
| 后端 | 16 源 concurrency=4 | 在途 ≤4；`busy=true` 期间 UI 命令仍可响应 |
| 后端 | pause 后每源边界 | 从当前索引停，resume 从该索引继续 |
| 后端 | 失败含 code | `HostReply.code` 填对应 code，前端可分类 |
| 后端 | 旧版 HostReply JSON 无 code | `from_json` 兼容，视为 None |
| 接缝 | 报告含失败 code + 前端 `reason()` | 字符串与 code 双通道一致 |

验证命令沿用 master §13：`cargo test --offline --no-default-features --lib`、`--test host_contract_gate`、`npm run check`、`npm run probe:win`；发布前按大改动流程出 MSI + 覆盖安装 + `explorer.exe` 启动验证，并重跑真实 51zmt 回归。

---

## 7. 源码核对记录（本文新增 AK–AY）

| # | 本文声明 | 核对结果 | 依据 |
| --- | --- | --- | --- |
| AK | 前端 store 用 `writable`，配置双写 + 400ms debounce + rev 对账 | ✅ | `settingsSync.ts:55-57,64`、`settingsStore.ts:343` |
| AL | settingsSync 三边界（不建真值/不猜/不抢） | ✅ | `settingsSync.ts:12-18` 注释 |
| AM | 虚拟窗口 + 首行节流 + 预编译高亮 | ✅ | `PlaylistImport.svelte:77,128,135-136,355-360` |
| AN | 事件走 `NativeEvent{topic,payload}`，Tauri 用 `plugin:event|listen`，有 unlisten | ✅ | `bridge/types.ts:29-32`、`bridge/tauri.ts:55-104,108-113` |
| AO | 前端已有 `onNativeEvent` 旁路订阅 | ✅ | `remote.ts:171` |
| AP | marketModel 纯函数范式可复用 | ✅ | `marketModel.ts:44,127,162,200,239` |
| AQ | bridge mock 对命令做假数据/报错 | ✅ | `bridge/index.ts` 的 `epg_fetch`/`epg_import` 分支 |
| AR | `SHARED_COMMANDS` 是常量、dispatch_shared 单一分发、all_commands 汇总 | ✅ | `host_api.rs:61-116,120` |
| AS | `HostReply` 仅 `{ok,result,error}`，error 是字符串，无 code | ✅ | `host_api.rs:125-140` |
| AT | 单例为 `OnceLock<Mutex<Option<T>>>`，锁内不做重活 | ✅ | `host_api.rs:1040,1183,1341,1854` |
| AU | `host_command` 是 async 且先走 dispatch_shared；emit 走统一 NATIVE_EVENT | ✅ | `main.rs:53,57,285` |
| AV | storage 用 unchecked_transaction + busy_timeout=5000 + user_version | ✅ | `storage.rs:146,164,361-365` |
| AW | `osd` 是内存态 toast、2.2s 自动消失、不落盘，不能当提醒真值 | ✅ | `remote.ts:26,29-32`、`RemoteOsd.svelte:18-29`（`$effect` + `setTimeout 2200ms`）；master §16 AK |
| AX | `onNativeEvent` 挂在 App 级、事件走统一 `NativeEvent` 通道、浮层组件 App 级已挂载 | ✅ | `App.svelte:437,484,948`、`remote.ts:171`、`bridge/types.ts:29-32`；master §16 AL |
| AY | 本次核对在 `src-tauri/src` 范围内未检索到 `HealthEntry`、`source_*` 命令、`sourceConfig` 的定义；`SourceEvent`（`source.rs`）现仅 `Loaded`/`Error` 两变体 | ✅ | 限定范围 grep `struct HealthEntry`/`health`/`source_config_get`/`refreshOnStart` 于 `src-tauri/src` 零命中（不等于绝对不存在，可能有别名/宏生成/其他壳侧实现）；`SourceEvent` 现仅 2 变体（行号随代码变动，故不写死）——故本文 §2.4 的 `notified` 徽标、`source_alert_ack`、`Alert` 与 schema v2（master §7.1）均为**设计稿规划、尚未编码**，不得视为已实现 |

**未改动源码**：本轮全部为只读核对 + 写本文档；未改代码、未构建、未安装。命令/schema/安全边界以 master 稿为准，本文只深化前后端实现范式。

---

## 8. 结论

前后端优化把 master 的「改哪些文件」落成「怎么改才稳」：

- **前端**：四层 store + 同步/异步分离（不建真值）、虚拟窗口渲染（不卡）、progress 双端节流（不刷屏）、三态 mock（不骗）、内联确认（不误触）；失效提醒走浮层/徽标双路径——浮层瞬时（App 级 `source:alert` 分支）、徽标由落盘 `notified` 派生（mount 重建 + 回源刷新），不建第二真值；
- **后端**：命令按联网与否分内核/壳侧两层（三壳一致 + 注入缝清晰）、async 线程池 + 信号量 + 可暂停（并发可控）、progress 高频聚合 + `source:alert` 低频末尾一次（不淹）、纯函数 + 注入（可测）、`HostReply.code` 补结构化错误（可分类）、失效分级落盘 `notified` 防重复；
- **接缝**：唯一同时改两端的 `HostReply.code` 排在 M4 后、M6 前，避免前端返工；提醒的"一次"语义闭环在后端（前端只消费 + 回源），不新增事件通道与依赖。

按用户规则，这属于大改动，进入编码时走发布流程升版本。**本轮仅设计与核对，未改代码、未构建、未安装。**
