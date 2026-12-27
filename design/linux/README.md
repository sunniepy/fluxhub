# FluxHub · Linux 桌面设计（麒麟 / Qt6 / WebKitGTK）

> 本目录只放 **Linux 桌面** 这一形态的设计，不再混入 Windows / 手机 / 平板内容。
> 上游依据：`FluxHub_开发规格说明书.md`（下称「规格书」），实现见 `src-tauri/`、`qt6-shell/`。

## 1. 定位与冻结决策（规格书 §1 · D4）

| 项 | 内容 |
| --- | --- |
| 首平台 | 当前 Linux 桌面先验证（麒麟 x86 / 麒麟 ARM），Windows 随后（S11） |
| 壳体 | Qt 6（`qt6-shell/`）+ WebKitGTK 壳（`src-tauri/src/shell/webview.rs`） |
| 视频渲染 | **Qt 6 + QWebEngineView 透明覆盖 + libmpv 原生渲染（洞）**；两层分层、不共 surface |
| 输入优先级 | 麒麟：遥控 ≥ 键盘 > 鼠标；遥控器 G23 Pro 为主 profile |

## 2. 布局骨架（规格书 §7.2）

| 形态 | 断点 | 骨架 | 导航 |
| --- | --- | --- | --- |
| 桌面/电视 | ≥1280px | 顶栏 56 + 左 Rail 150 + 主区 + 底栏 76 | 左侧 Rail，C 键呼出 |

- 侧栏桌面 320–420px；折叠时完全移除，主区即时回流。
- 「视频洞」＝视频主区矩形，WebView 该区 `alpha=0`，底层原生 surface 铺底；洞尺寸/位置只随主区布局，
  **不随主题变化**；洞边缘由 WebView 绘 1px `--surface-3` 描边（取消 v0.3 的 12px 内阴影）。
- 字号基准：麒麟 ARM 16（电视观看距离）、麒麟 x86 14；字幕距底 麒麟 96 / 桌面 84。
- 焦点环：麒麟默认显示；遥控模式命中区放大到 56×56（不改几何）。

## 3. 内置播放器（X11 子窗口 + libmpv）

实现：`src-tauri/src/shell/player_window.rs`（内置播放面）、`src-tauri/src/shell/s2d/`（libmpv FFI + 像素探针）。

- 为什么不是「主窗口挖透明洞 + 页面覆盖层」：X11 里子窗口天然叠在父窗口自身绘制内容之上，
  在客户区视频区矩形上开 mpv 子窗口即可，不需要给窗口开 RGBA，也不会出现合成器把透明区画半透的问题。
- 职责边界：本模块只管「窗口里的那块画面 + 命令 + 状态上报」；编解码/渲染选路/首帧判定复用 S2-D 引擎。
- 状态泵 100ms（`PUMP_MS`）；默认视频区 62% 宽 16:9，页面首帧后 `player_area` 覆盖。
- 命令/事件契约：`play_open` / `player_cmd` / `player_area` / `player_state`；
  `player:opened/state/first_frame/eof/error/loaded/video/closed`。
- 首帧判定：`s2d` 做窗内真实像素回读（`non_black_ratio` / `misalignment_px`）。

## 4. 降级与渲染约束（S2-D / S2-E）

- A/B 两档降级冻结：B 档 0/5/8s 三段 + 44px 预留；A 档 320×200 中心恢复层 + 焦点回播放键；
  B→A 0ms 覆盖（规格书 §8 S2-E）。
- 默认**总是**关闭 WebKit 合成器（软件直绘）：hisilicon 上开合成会「first-paint 发生但新帧永不上屏」。
- 播放引擎：单引擎 mpv（`engine_select.rs`；libVLC 已于 2026-12-15 取消，所有源走 mpv）。

## 5. 构建

```bash
# 依赖：qt6-base-dev、libqt6webenginewidgets6-dev、libmpv-dev、pkg-config、cmake/ninja
cmake --build build            # Qt6 壳
cargo build --release -p fluxhub   # 内核（Linux 需 platform-linux feature 才有 s2d/player_window）
```

## 6. 素材

- `assets/01_桌面沉浸主界面.png`：桌面主界面效果图
- `assets/11_布局标注.png`、`assets/ui_layout_annot.html`：10 区域布局标注

## 7. 仍未做

- 2A/2B 主题与双密度（B/C 主题 → S11）；
- Flux Field 全量力导向（S11）；
- 双宿主全等价矩阵（S11 与 Windows 逐字段同测）。
