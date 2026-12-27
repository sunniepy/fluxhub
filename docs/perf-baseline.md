# 性能基线（B 项第一步）

> 这一步**不加机能、不做优化**，只把「卡不卡」从感觉变成可复现的数字，并给后续改动装上护栏。

## 1. 为什么先立基线

此前仓库里没有任何性能度量：没有 `perf` 目标、没有帧率采样、没有 DOM 计数。
在这种状态下做「性能优化」，既无法证明有效，也无法发现回退——只能靠肉眼。

所以第一步只做两件事：**内核纯函数 bench** + **前端真机采样钩子**，都带门禁。

## 2. 两个入口

```bash
just perf          # 内核热点 bench（约 5s）+ 前端采样（约 20s）
just perf-update   # 换机器/换渲染后端后重立前端基线
just perf-write    # 把内核数字落盘到 docs/perf-baseline.json（debug）
just perf-release  # release 口径跑一遍内核门禁（上限按实测标定，见 §3.3）
```

### 2.1 四种口径互不覆盖

同一份代码，数字会因**编译 profile** 与**采样环境**差出一个量级。所以基线必须分文件，
判定上限也必须分列——否则跑一次就静默覆盖另一份，护栏变成「最近一次跑多少就算多少」。

| 口径 | 基线文件 | 谁来写 |
| --- | --- | --- |
| 内核 · debug | `docs/perf-baseline.json` | `FH_PERF_WRITE=1 cargo test --test perf_gate` |
| 内核 · release | `docs/perf-baseline.release.json` | `FH_PERF_WRITE=1 cargo test --release --test perf_gate` |
| 前端 · debug | `docs/perf-ui-baseline.json` | `./scripts/perf-probe.sh` |
| 前端 · release | `docs/perf-ui-baseline.release.json` | `FLUXHUB_BIN=target/release/fluxhub_ui ./scripts/perf-probe.sh` |

两份前端基线还各自记了 `machine.backend`（`xvfb-llvmpipe` / `real-:0-software-paint`）：
**不同后端不比对**，只提示。Xvfb 软渲染与真机 :0 关合成不是同一个测量对象，
硬比会得出「关合成后 p95 失效」这种假结论——那正是这次要堵掉的坑。

> 2026-12-10 修正：此前内核基线的写盘路径硬编码为 `docs/perf-baseline.json`，
> release 跑一次就把 debug 那份覆盖掉；payload 里的 `"profile"` 字段只是写了个标签，
> 起不到任何隔离作用。现在路径由 profile 决定，并有门禁
> `debug_and_release_baselines_never_share_a_file` 盯着。

## 3. 内核热点（`src-tauri/tests/perf_gate.rs`）

纯函数、不启动 GUI、不依赖显示。夹具规模按真实使用量级取。
下表是 2026-12-10 重测值（debug，µs），**门禁按 `min` 判**，中位数只作参考：

| workload | 夹具 | 中位 | 最快 | 上限（≈6×最快） |
| --- | --- | ---: | ---: | ---: |
| `chrono_frame` | 240 张卡（4 轨 × 60，覆盖 24h）的一帧布局 | 30.0 | 27.5 | 140 |
| `chrono_focus_move` | 焦点右移一格（全表扫描） | 7.8 | 7.2 | 75 |
| `flux_layout_1000` | 1000 节点**语义层**（打分→排序→折叠→12 次切向） | 1580 | 1528 | 9200 |
| `flux_fit_1000_cap5` | 同上 + **避让放置**（每页 5 ≈ 1120×760） | 1645 | 1563 | 9000 |
| `flux_fit_1000_cap9` | 同上（每页 9 ≈ 1400×900） | 1707 | 1664 | 9600 |
| `market_validate_300` | 300 条索引全量校验 | 4220 | 4192 | 25500 |
| `market_browse_300` | 300 条筛选 + 排序 | 174 | 115 | 650 |
| `market_decide_each` | 单条可装性判定 | 5.7 | 5.6 | 36 |
| `theme_switch` | A→C 令牌差异 + alpha 解析 | 27.3 | 27.1 | 160 |

### 3.1 为什么加了两条 `flux_fit_*`

视图实际调用的是 `layout_fit`（比 `layout` 多一层矩形避让放置），而原来的 bench 只测
`layout`——**测的不是用户看到的那条路径**。加进来后才拿到真实依据：

- 避让放置只占 +2%～+8%（1528 → 1563 / 1664µs），**不是**布局成本的大头；
- 成本几乎全在 1000 节点全量打分 + 排序 + 折叠（语义层），这与「内容场不用每次重建」一致；
- 两档容量的差（cap5 反而略快于 cap9）在噪声内，说明放置层的复杂度不随每页节点数爆炸（O(cap²) 但 cap ≤ 9）。

### 3.2 门禁口径改成 `min`（重要）

2026-12-10 同一份代码连跑两次，`chrono_frame` 中位数 **25.69µs / 68.41µs（2.7×）**，
而 `min` 是 **18.94 / 23.04（1.2×）**。机器负载只会让耗时变慢，不会变快，
所以取最快一轮最接近真实成本；按中位数判会在别人机器上随机变红，
红几次之后门禁就没人看了——那比没有门禁更糟。

同一次复查发现，文档里早先记录的 `chrono_frame 12.5µs` 与今天的 25.7–27.5µs 是**同一份代码**，
差在机器状态。所以本表把「中位 / 最快」两列都列出来，跨日期只比 `min`，不跨机比绝对值。

`measurement_is_stable` 也随之改成「三次最快值极差 < 2×」。

### 3.3 release 口径：上限按实测标定，不再用经验缩放

原先 release 走 `ceiling_scale() = 0.25`，等于「假定 release 快 4 倍」——这个数从来没量过。
猜小了门禁形同虚设（退化 3 倍还绿），猜大了 release 下永远红、红完就没人看。
现在两列上限都**实测得出**：debug 列取观测 min × 6，release 列取 release 实测 min × 6。

2026-12-10 本机（aarch64，`lto="thin"` + `codegen-units=1`）实测：

| workload | debug min | release min | release 上限（×6） | 提速 |
| --- | ---: | ---: | ---: | ---: |
| `chrono_frame` | 27.54 | 2.44 | 15 | 11× |
| `chrono_focus_move` | 7.19 | 0.11 | 0.7 | 65× |
| `flux_layout_1000` | 1527.72 | 120.01 | 730 | 13× |
| `flux_fit_1000_cap5` | 1563.42 | 106.78 | 650 | 15× |
| `flux_fit_1000_cap9` | 1664.24 | 114.25 | 700 | 15× |
| `market_validate_300` | 4192.38 | 187.62 | 1150 | 22× |
| `market_browse_300` | 114.99 | 14.46 | 90 | 8× |
| `market_decide_each` | 5.55 | 0.22 | 1.4 | 25× |
| `theme_switch` | 27.05 | 2.32 | 14.5 | 12× |

三点必须写清，否则这张表会被误用：

1. **release 数字仍然不是对外指标**。它是同一台机器上「有没有退化一个量级」的护栏，
   不是 benchmark 报告；跨机、跨 profile 一律不可比。
2. **本机 release 连跑两次，`chrono_frame` 是 2.44 与 0.87µs（2.8×）**，差在 CPU 频率与
   邻居负载。基线取**较慢那一次**，上限再乘 6——护栏宁可宽一点也不能随机变红。
3. **没有为了「好看」去调 `iters`**。单次 0.11µs 看着逼近计时器分辨率，但 `bench` 报的是
   **每轮 / iters**，最短的一轮也有 22µs（focus_move：0.11 × 200），远高于 `Instant` 的
   ~20–40ns 粒度。改 iters 只会改夹具、不会改口径。

### 3.4 「release 没真正生效」要单独抓

上限既然按实测 release 数字定，就有一个隐蔽失效模式：**哪天 release 没真正优化**
（LTO 被关掉、热函数被 `#[inline(never)]` 拖住），新上限就是「拿慢数字当标准」，
门禁从此形同虚设，而且永远是绿的。

所以加了一条独立门禁 `release_build_is_measurably_faster_than_debug`：
读两份基线的 `min`，要求 `release_min / debug_min ≤ 0.5`（即至少快 2 倍），
实测值是 0.02–0.13，余量很大。两份基线不齐时**跳过而不是失败**——
只跑 debug 的开发机不该因此变红。

## 4. 前端采样（`src/lib/perf.ts` + `scripts/perf-probe.sh`）

三个场景各约 0.9s，跑在真实 WebKit 窗口里：

| 场景 | 动作 | 压的是什么 |
| --- | --- | --- |
| `idle` | 无操作 | 空载基线（定时器/动画的固定成本） |
| `scroll` | 每帧 `scrollBy(0, 24)` | 滚动重排、绘制 |
| `theme` | 每 300ms 切 A/B/C | CSS 变量重算（本应最便宜） |

两种采样模式，报告里必须带，否则数字会被误读：

- `raf`：有合成器，采真实帧间隔。
- `timer`：rAF 不触发（离屏、远程会话、窗口未 map）时，退化成 4ms 定时器的**调度漂移**，
  只反映主线程被占多久，**不是帧率**。

开关由宿主控制：`FLUXHUB_PERF=1` 启动时 `webview.rs` 往 HTML 注入
`window.__FH_PERF_AUTO=true`，前端才在首帧稳定 2.5s 后自动采一轮；
日常启动与截图链路完全不采样。手动可随时 `window.__fhPerf.run()`。

### 为什么是「比基线」而不是 16.7ms

本机是离屏 Xvfb + llvmpipe 软渲染，rAF 只有 ~20Hz（p50 ≈ 51ms）。
任何写死 16.7/24ms 的阈值在这里必然红，且红得没有信息量。
所以门禁口径是：**p95 ≤ 基线 p95 × 1.5**，基线按 profile（debug / release）与
采样后端（`xvfb-llvmpipe` / `real-:0-software-paint`）分文件存，见 §2.1。
**不同后端不比对，只提示**——Xvfb 软渲染和真机 :0 关合成不是同一个测量对象，
硬比会得出「关合成后 p95 失效」这种假结论，那正是 P4 里踩过的坑。

实测（本机，`mode=raf`，1120×760）。下表是**关合成后**重立的基线；
括号里是同一台机器「合成器开」时的旧值——差 4 倍，见 §6：

| 场景 | p50 | p95 | 基线 p95 | 旧值 p95（合成器开） |
| --- | ---: | ---: | ---: | ---: |
| idle | 8.0 | 14.0 | 14 | 64 |
| scroll | 5.0 | 13.0 | 13 | 57 |
| theme | 16.0 | 18.0 | 18 | 60 |

release 口径（真机 `:0`、release 二进制、关合成、`viewport=1120x760@2`，
即设备像素 2240×1520）另立一份 `docs/perf-ui-baseline.release.json`：

| 场景 | p50 | p95 | 与 debug-Xvfb 的 p95 比 |
| --- | ---: | ---: | ---: |
| idle | 9.0 | 15.0 | 15 vs 14（+7%） |
| scroll | 9.0 | 17.0 | 17 vs 13（+31%） |
| theme | 17.0 | 19.0 | 19 vs 18（+6%） |

**这张表要配一句解释，否则会被当成「真机比离屏还慢，关合成没用」**：
真机是 `@2x`，WebKit 要绘制的像素是离屏 Xvfb（`@1x`，1120×760）的 **4 倍**，
却只慢 6%–31%。按每像素算，真机软件直绘比 llvmpipe 离屏更快，说明关合成这条路是对的。
所以「真机 p95 应当 ≤ 离屏的 1/2」这个判据是错的——两者连像素数都不同，
正确做法是 §2.1 那样**分文件、不跨后端比**。

> 渲染路径变了就必须重立基线，否则护栏会把「4 倍退化」当成正常：换机器 / 换渲染后端 /
> 改了合成策略之后，用 `FH_PERF_UPDATE=1 just perf` 重跑并把 json 一起提交。

## 5. 第一步顺手发现的问题

`market::validate` 里用 `Vec<&str>` + `contains` 做重复 ID 检测，是 O(n²)：
300 条索引就要 4.5ms（bench 直接抓到）。改成 `HashSet` 后 3.47ms（−22%）。
剩下的大头是 debug 下 300×2 次 `Semver::parse` 与逐字符 `is_sha256_hex`，
release 会低一个量级——**属于预期成本，不在第一步动**。

## 6. 启动（第二步：先啃启动）

### 6.1 怎么量的

`webview.rs` 每个阶段打一行 `[boot] <label> +NN.Nms`（同源计时，日志里直接相减即可），
前端在 `main.ts` 回一行 `[boot] js {...}`：模块求值 / `mount()` / 双 rAF 首帧 / DOM 节点数。
两段拼起来就是完整时间线，不依赖外部 profiler，也不影响正常运行（每行一次 eprintln）。

### 6.2 实测（本机 aarch64 麒麟，离屏 Xvfb，debug 构建）

| 阶段 | 合成器开（默认） | 合成器关 |
| --- | ---: | ---: |
| 进程启动 → WebKit 库 dlopen | 97–162ms | 117–119ms |
| GTK init | +160–300ms | +195–200ms |
| 窗口 + WebView 创建 | +100ms | +96ms |
| load_html → dom-ready（含 web 进程启动、解析、JS 105ms） | +510–780ms | +513ms |
| **首帧绘制（mount → 双 rAF）** | **2351–3548ms** | **177–181ms** |
| **首帧总计** | **3.16–5.00s** | **1.18–1.21s** |

JS 侧两栏一致：模块求值 37–75ms，`mount()` 24–33ms，DOM 节点 **141**。

### 6.3 结论：瓶颈不在我们的代码

Svelte mount 只占 24–33ms，bundle 175KB（gzip 59KB）。吃掉 2–3.5 秒的是
**WebKit 合成器在没有 GPU 时走 llvmpipe 软光栅**，而且这条路径还会偶发整窗不绘制
（本次排查中复现：窗口已 map、dom-ready 已到、画面全空）。

处置（**已于 2026-12-10 改为无条件默认**，见 §6.7）：`run()` 在 WebView 创建前设
`WEBKIT_DISABLE_COMPOSITING_MODE=1`（软件直绘），与有没有 `/dev/dri` 无关；
要回到合成路径用 `FLUXHUB_COMPOSITING=1`。

首帧 **3.16–5.00s → 1.18–1.21s（−62%～−76%）**，并消除「偶发全空窗口」。

> **2026-12-10 更正（必须先看，否则上面两栏会被误用）**
>
> 1. **本机是有 GPU 的**：`/sys/class/drm/card0/device/driver → hisi-dpu-drm`，
>    还有 `renderD128`。真实桌面会话里 `/dev/dri` **存在**，所以上面那段处置
>    在真机上**根本不会触发**。
> 2. 早先「本机无 `/dev/dri`」的判断来自开发沙箱：它的 `/dev` 是私有 tmpfs（只有 7 个条目），
>    把真机的 dri 节点挡住了。`ls /dev/dri` 没东西 ≠ 机器没 GPU。
> 3. 在**真实 :0** 上做同一组 A/B（`FLUXHUB_COMPOSITING=1` vs `WEBKIT_DISABLE_COMPOSITING_MODE=1`）：
>    冷缓存 dom-ready **4.28s vs 3.52s**、热缓存 **1.88s vs 1.83s**——差别很小，
>    所以合成器开关**不是**真机启动慢的主因，上面 Xvfb 里的 3.5s→1.2s 不能直接搬过来。
> 4. 真机启动慢的主因是**冷启动 + 首绘时机**，见 §6.6。

### 6.4 顺带修掉的真 bug

前端给宿主 `postMessage` 发的是 **JS 对象**，而 C shim 用 `jsc_value_to_string` 取值，
对象会被转成 `"[object Object]"`，`serde_json` 解析失败后静默丢弃——
`ui_first_frame` 从来没到过宿主（窗口能显示，靠的是 `load-changed FINISHED` 和 5s 兜底）。
改成 `JSON.stringify` 之后才拿到 JS 分段数据。

### 6.5 还能往哪挖（按剩余占比）

1. dlopen + GTK init ≈ 320ms：基本不可动，除非改启动器预热。
2. dom-ready 里的 web 进程启动 ≈ 300ms：只能靠减小首屏解析量（bundle 已经不大了）。
3. 首帧绘制 177ms：软件直绘下的 layout+paint，可随首屏 DOM 数下降。
4. 都不做也已在 1.2s，剩余收益进入「毫秒级讨价」区间，优先级低于时间轴与内容场。

### 6.6 真机「双击图标没反应」：把首绘提前（2026-12-10）

**现象**：桌面双击图标毫无反应。终端里同一条命令却能起窗——说明进程本身没问题。

**用户的启动日志给了决定性线索**：`dom-ready +5194.3ms`，且**没有** `no-gpu-software-paint`
（因为真机有 `/dev/dri`，那段处置不触发）。旧实现的 `show_all` 挂在 load-changed
`FINISHED` 上，也就是说**窗口在 5.2 秒后才被 map，还要再等 1.1 秒才 `IsViewable`**；
冷启动 + 换新二进制后的首次运行叠加起来，双击后将近 6 秒屏幕上没有任何东西。

顺带否掉一个诱人的错误修法：**先 show 空 WebView** 不行。内容缓冲还没画，
合成器把空缓冲当透明窗画，用户看到的是桌面和背后窗口的文字透过窗口（真机截图复现），
随后突然整块变成界面——既像「没打开」又像「花屏」。

**处置：两段加载 + 立即 map**

| 位置 | 改动 |
| --- | --- |
| `src-tauri/assets/splash.html` | 新增，约 1KB：内联 CSS、无脚本、无外链，一帧即可绘制（蓝色 ▶ 方块 + FluxHub + 「正在加载界面…」+ 进度条，与主页面内联 loading 屏同款） |
| `webview_shim.c` | `fh_show_staged(view, window, splash, app, cb)`：先 load 启动屏 → 立刻 `show_all` → 启动屏 `FINISHED` 后 120ms 换真页面 → 真页面 `FINISHED` 才回调（dom-ready 打点 / 崩溃提示）；8s 兜底防主页面异常 |
| `webview.rs` | 走 `fh_show_staged`；删除「等内容就绪再显示」的旧路径（`fh_show_when_ready` / `fh_load_html` extern 一并移除）；`/dev/dri` 那段注释按 §6.3 的更正重写 |
| `s9_gate.rs` | 新增 `window_shows_a_splash_before_the_app_is_ready`：锁「主路径走两段加载」「启动屏 < 4KB 且无脚本/外链」「真页面只能由启动屏 FINISHED 后的定时器触发」「启动屏与主界面同底色」 |

**结果（真实 :0，release，`Map State: IsViewable` 轮询，20ms/次）**

| 指标 | 旧 | 新 |
| --- | ---: | ---: |
| 窗口可见（热缓存） | 2447ms | **704 / 699ms** |
| 窗口可见（冷缓存） | ~3.2s（冷启动更差，用户实测近 6s） | **806ms** |
| `dom-ready`（热） | 2746ms | **1027 / 1051ms** |
| `dom-ready`（冷） | 3517–4282ms | **1784ms** |

`dom-ready` 也一起变快，是因为启动屏先把 WebKit 的进程/渲染管线预热了，
真页面加载时省掉了这段冷启动开销。

**为什么不是把启动屏做得更花**：这条改动的唯一目标是「双击后 1 秒内一定有东西」，
启动屏必须小到能在主页面 175KB bundle 之前抢到首绘；一旦加图片/脚本，收益立刻归零。

**诚实边界**：

1. 每张 `import -window root` 在本机要 **2.1 秒**（2880×1920），逐帧截图无法用于毫秒级
   取证；上表用 X 侧 `Map State` 轮询（窗口「可见」的代理指标），并用窗口区域截图确认
   启动屏确实画出来了（`docs/startup-splash.png`）。「像素级首帧时刻」没有测。
2. 冷缓存是用 `XDG_CACHE_HOME` 指空目录模拟的，不完全等于「开机后第一次」——
   字体/ICU 的缓存不在这个变量下。
3. 只在 aarch64 麒麟 + hisi-dpu 上验过；有独显的机器上 WebKit 走 GL，时序会不同。

### 6.7 黑屏 = 合成器不提交帧（2026-12-10 第二次更正）

**现象**：KYSEC 那条修好之后，双击图标**窗口出来了，但里面一片黑**（底色 #0F141C，
近黑，所以看上去就是黑屏）。没有崩溃记录，`boot.log` 显示 `dom-ready`、`first-paint`
都正常打了。

**根因**：`/dev/dri` 存在 → 不关合成 → WebKit 走 GPU 合成。在 hisi-dpu 这条驱动上，
WebKit 会照常回调 `ui first frame painted`，但**新帧永远不提交上屏**：

- 热启动：4 秒后窗口仍停在**启动屏**（「正在加载界面…」+ 进度条），界面从未上屏；
- 冷启动：连启动屏都提交不上去，只剩底色——就是用户看到的那片黑。

**为什么之前一直没抓到**：开发机（agent 沙箱）的 `/dev` 是私有 tmpfs，看不到
`/dev/dri`，于是永远自动走「关合成」这条好路；而实际会话有 `/dev/dri`，永远走坏路。
**同一个二进制，两种渲染路径，本地永远绿。** 这比 bug 本身更值得记：
只要开关依赖一个「开发机看不到」的事实，验收就等于没做。

**处置**

| 位置 | 改动 |
| --- | --- |
| `webview.rs` | 去掉 `/dev/dri` 条件，**无条件**设 `WEBKIT_DISABLE_COMPOSITING_MODE=1`；`FLUXHUB_COMPOSITING=1` 仍是逃生门 |
| `webview.rs` | 打点分成 `software-paint`（有 dri）/ `software-paint-no-dri`：GPU 是否存在仍记录下来，只是不再决定渲染路径 |
| `lib.rs` | `elog!` 同时写 `<state_dir>/boot.log`（追加 + 1MiB 轮转）：桌面启动没有 stderr，这是唯一能事后回溯的证据 |
| `s9_gate.rs` | 新增 `software_paint_is_the_default_regardless_of_gpu`：禁止 `/dev/dri` 条件回归、必须有逃生门、必须保留 GPU 事实打点 |
| `crash_gate.rs` | 新增 `elog_keeps_a_boot_log_for_launches_without_a_terminal`：锁日志文件端接线与目录同源 |

**结果（真实 :0，release，默认路径）**：窗口可见 **800ms**、`dom-ready 1019ms`、
`first-paint 1340ms`，界面完整（截图 `docs/desktop-launch-ok.png` 同款状态）。

**代价与边界**

- 软件绘制放弃 GPU 合成分担：滚动/动画由 CPU 画。对这个体量（1120×760 逻辑像素、
  137–148 个 DOM 节点）实测无影响，首帧反而快 0.8s；但没有测过 4K/高帧率视频叠加场景。
- 若将来换到合成器正常的机器，应设 `FLUXHUB_COMPOSITING=1` 重做一次同口径 A/B，
  再决定要不要把默认翻回去——**不要**因为「有 GPU」就直接假定合成可用。
- 本次仍只在 aarch64 + hisi-dpu 上验过。

### 6.8 桌面双击复验：走一遍用户真正走的路（2026-12-10 第三次）

§6.7 的验收是「终端里跑 release 二进制」，用户走的却是「桌面双击图标」——中间还隔着
Peony 的启动器解析、KYSEC exec 检查、以及一个没有终端的 stderr。这两条路**必须分别验**，
否则又是一次「本地常绿」。

**做法**（真实 :0、UKUI Wayland 会话、XWayland）：

```bash
# 1) 按 .desktop 的实际几何定位图标，先用 xwininfo 确认光标下就是 peony 桌面窗口
xdotool mousemove --sync 1486 366 && xdotool getmouselocation --shell   # WINDOW=0x1800007 "桌面"
# 2) 真双击（与用户点击同一条事件链：Peony → GIO launcher → Exec）
xdotool click --repeat 2 --delay 100 1
```

**结果**：窗口在 **284ms** map（启动屏先出），`dom-ready 775ms`、`first-paint 1103ms`，
界面完整（截图 `docs/desktop-dblclick-ok.png`，含时间轴四轨、意图队列、HostBridge 已连接）。
**没有黑屏，也没有「透明看穿桌面」的中间态。**

**顺带查清的一件事（含一次自我更正）**：我一开始看到
`~/.local/share/applications/fluxhub.desktop` 的 `Exec=/home/pyq/.local/bin/fluxhub_ui`
（下划线）、而 `ls ~/.local/bin` 里先看到的是 `fluxhub-ui`（连字符），就断定「文件名写错了、
应用菜单点了没反应」。**这个判断是错的**：`scripts/install-local.sh` 会把同一个二进制
**装成两个名字**（`for name in fluxhub-ui fluxhub_ui`，`md5` 相同），两个文件都真实存在；
`packaging/fluxhub.desktop` 用的也是 `fluxhub_ui`，与包内 `/usr/bin/fluxhub_ui` 匹配。
所以原配置可用，我那一版「统一成 `fluxhub-ui`」反而会让 deb/rpm 的 `Exec` 指向包内不存在的
文件——已回滚 `packaging/fluxhub.desktop`。

真正值得锁的不是「必须叫哪个名字」，而是**`StartupWMClass` 必须等于 `Exec` 的 basename**：
WM_CLASS 取自 `argv[0]`，两者不一致时任务栏会把窗口当成另一个程序（图标分裂、点 dock
不激活已有窗口）。这条已成门禁 `desktop_startup_wm_class_matches_the_binary_it_launches`
（同时校验 `TryExec` 同名、`install-local.sh` 覆盖该名字）。记在这里是因为「双名并存」
本身就会让人和文档一起误判——我这次就误判了一次。

**给用户的自助判定**（下次再遇到「出来窗口但黑」时按这个看，不用猜）：

| 看哪里 | 说明 |
| --- | --- |
| `~/.local/state/fluxhub/boot.log` 末尾 | 有 `[boot] window-shown` 说明窗口已 map；有 `first-paint` + `[fluxhub] ui first frame painted` 说明 WebKit 认为画完了 |
| 有 `first-paint` 但屏幕黑 | 卡在「提交上屏」这一层，先查 `software-paint` 打点是否在（不在就是被 `FLUXHUB_COMPOSITING=1` 或外部 `WEBKIT_DISABLE_COMPOSITING_MODE` 覆盖了） |
| 连 `window-shown` 都没有 | 进程根本没跑到 show，看 `boot.log` 停在哪一步（`gtk-init` / `view` / `splash`） |

**诚实边界**：本次只复验了 1 次冷/1 次热，均在同一个登录会话内；没有覆盖「锁屏后首次点
图标」「多显示器」「显示器休眠唤醒」这几种会重建 GL 上下文的场景。用户先前报的黑屏
（`dom-ready 5194ms` 那次）没有留下截图，无法 100% 归因到某一个原因；能确定的是
**当前二进制 + 桌面双击路径下已复现不出该现象**。

> 2026-12-10 补记：上面这两项后续单独验过一轮，结论见 `docs/decode-chain.md` §6–§7。
> 多显示器用 RandR `--setmonitor` 造虚拟双屏验了**摆放**（按鼠标所在屏居中，修掉了
> 「劈在接缝上」），但**混合 DPI / 热插拔没验**（本机只有一块 96dpi 物理屏）；
> 显示器休眠（DPMS）在本 X server 上**不可验**（无 DPMS 扩展，`xrandr --output --off`
> 被 `BadMatch` 拒绝）；整机休眠唤醒脚本已备好（`scripts/suspend-wake-check.sh`）
> 但**未真挂起**，所以这几项不能当成已通过。

### 6.9 当前源码重建后的整机复验（2026-12-10 11:25）

按「先保麒麟」的决定，用当前源码重做一遍完整链路：`cargo build --release --bin fluxhub_ui`
（58s）→ `scripts/install-local.sh`（两个名字都装上，`kysec_get` 回读 `exectl=trusted`）→
`gtk-launch fluxhub`（读 `~/.local/share/applications/fluxhub.desktop` 的 `Exec`）。

| 阶段 | 冷启动（首次） | 二次启动 |
| --- | ---: | ---: |
| `window`（GTK 窗口建好） | 324.6 ms | 174.5 ms |
| `splash` → `window-shown` | 508.6 ms | 215.2 ms |
| `dom-ready` | 1661.2 ms | 830.3 ms |
| `first-paint` | 1940.3 ms | 1070.2 ms |

窗口 2240×1520 设备像素（1120×760 @2x），`Map State: IsViewable`，
`WM_CLASS = ("fluxhub-ui", "Fluxhub-ui")` 与 `StartupWMClass` 一致；
界面完整（时间轴四轨 + 意图队列 + HostBridge 已连接），无黑屏、无提示条。
截图：`docs/kylin-launch-clean.png`。

**顺带记两条会误导人的现象**（都不是 bug）：

1. **强杀会留黄条**。应用启动时写「运行中」标记，正常退出才清掉。任何 `pkill -9` /
   `kill` 之后下次启动都会弹「上次没有正常退出」，历史记录落在
   `~/.local/state/fluxhub/crash/history/*.json`。要干净演示，先 `xdotool windowclose`
   （走 WM_DELETE，日志里是 `event loop exited`，不写记录），再删历史文件。
2. **前台命令里起的 GUI 进程会被工具回收**。`gtk-launch fluxhub` 在普通命令里执行，
   命令一结束子进程就被整组收掉——表现为「窗口闪一下没了，`boot.log` 里没有 `event loop exited`」。
   同样的命令放到后台任务里就正常。这不是应用的问题，但很容易误判成「启动失败」。

## 7. 时间轴稳态（1Hz 轮询 → 边界驱动）
### 7.1 先算清楚「每秒刷新」到底画了什么

视口固定 4 小时（`VIEW_MIN_MINUTES = 240`），1120 宽时可用区 `1120−90−278 = 752px`：

```
ppm = 752 / 240 ≈ 3.13 px/min   →   蓝线约 19.2 秒才走 1 像素
```

也就是说，按 1Hz 轮询时**每 19 次里有 18 次写的是同一个视觉位置**，但每次都让
`now` 这个 state 失效 → 24 张卡的 `phaseOf` 重算 + each 块 diff + 蓝线 `left` 重写。
这是纯浪费，而且不是「每帧刷」能解决的：改成 rAF 每帧推 transform，会把 60 次无意义写入
变成 125 次，方向反了。

### 7.2 改成「到点才醒」

内核新增 `chrono::next_wake_ms(now, edges, ppm)`（前端 `chronoModel.nextWakeMs` 同构），
返回下一次值得重绘还差多少毫秒，取三者最早：

| 来源 | 计算 | 1120 视口下 |
| --- | --- | --- |
| 蓝线走 1 像素 | `ceil(60_000 / ppm)` | 19.2s |
| HUD 分钟文案换字 | 下一个整分 | ≤ 60s |
| 卡片相位翻转 | `edges` 里第一个 > now 的 `start_ts`/`end_ts` | 按数据 |

结果夹在 `[250ms, 60s]`：下限防空转，上限防文案迟滞。组件里 `setInterval(1000)` 换成
`setTimeout` 自调度链（`ppm` 变化即重启，窗口 resize 后时点自动重排）。

**唤醒次数：3600 次/时 → 约 225 次/时（16×）**，且每次唤醒一定有东西变。

### 7.3 实测：帧时间没变，别把它当性能优化卖

同机同视口（1120×760，`mode=raf`）改动前后：

| 场景 | 改前 p50 / p95 | 改后 p50 / p95 |
| --- | --- | --- |
| idle | 8 / 14 | 8 / 16 |
| scroll | 5 / 13 | 8 / 14 |
| theme | 16 / 18 | 17 / 18 |

**帧时间没有可测改善**——一个 1Hz 的状态更新本来就只有毫秒级成本，落在帧间隔的噪声里。
这次改动的收益是「主线程少做 3375 次/时的无用失效」，不是帧率；写在这里是为了不让后面的人
以为「改完变快了」。真机现象级验证：42 秒内 HUD 从 06:17 → 06:18、蓝线走 2px，
位置与 `nowLineX` 一致（`docs/chrono-rail-screenshot.png`）。

### 7.4 顺便修掉的门禁口径问题

`perf_gate` 原先按**中位数**判，同一天同一份代码两次跑出 25.69µs / 68.41µs（2.7×）。
机器负载只会让耗时变慢，所以改成按**最快一轮**判（6× 上限），`measurement_is_stable`
也从「三次中位极差 < 3×」改成「三次最快值极差 < 2×」。详见 §3.2。

## 8. 诚实边界

- **两种 profile 都已实测**（debug / release，各一份基线）。数字仍只能同机同 profile 比：
  release 比 debug 快 8–65 倍（§3.3 表），跨 profile 比毫无意义。
- 离屏 Xvfb 走 **llvmpipe 软渲染**，帧率不代表真机。**但「本机无 GPU」是错的**：
  `/sys/class/drm/card0/device/driver → hisi-dpu-drm`，之前那个结论是开发沙箱的
  `/dev` 为私有 tmpfs、看不到 `dri` 造成的误判（§6.3 已更正）。这颗 DPU 的合成器
  不提交新帧（§6.7），所以真机也走软直绘——两条路径都是软渲染，差别在像素数（@2x vs @1x）。
- 启动已覆盖（见 §6）；仍**不含** mpv 解码、GPU 合成（本机合成器不可用，无从测）、内存峰值。
- 启动数字全是**本机 release/debug 构建**：跨机不可比；`docs/perf-baseline.json` 与
  `docs/perf-baseline.release.json` 都带 `machine` 指纹，换机器请看那三个字段再决定能不能比。
- 前端采样是**单向遥测**：只落 stderr，不进命令分发，宿主忙时也不会阻塞采样侧；
  代价是没有回执，脚本按日志行抓取。
