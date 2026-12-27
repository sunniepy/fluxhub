# FluxHub 分平台设计索引

规格书（`FluxHub_开发规格说明书.md`）里 Windows / Linux / 手机 / 平板四种形态原先混在一份文档里。
这里按形态拆开，每份只讲自己的平台，素材也各自独立：

| 目录 | 形态 | 内容 |
| --- | --- | --- |
| [`windows/`](windows/README.md) | Windows 桌面（Tauri 2 + WebView2） | 壳体、DPI、mpv `--wid` 子窗口播放面、多引擎适配（[player-engines.md](windows/player-engines.md)）、指针透传（[player-interaction.md](windows/player-interaction.md)）、MSI 打包、capability/事件桥、GNU 构建与验收 |
| [`linux/`](linux/README.md) | Linux 桌面（麒麟 / Qt6 / WebKitGTK） | Qt6 + WebView 透明覆盖 + libmpv 洞、X11 子窗口、A/B 降级、渲染约束 |
| [`mobile/`](mobile/README.md) | 手机（<768px） | 16:9 播放区、64h 控制行、手势、52px 字幕、系统播放器、S10 范围 |
| [`tablet/`](tablet/README.md) | 平板（768–1279px） | 左导航 200、60/40 可拖拽双栏、6px 抓手、手写笔与侧栏 |

说明：

- 三端共用的令牌 / 组件 / 动作语义（§7A.8）不在各目录重复抄写，引用规格书章节号即可；
- 素材来自 `FluxHub_设计文档包(1).zip` 与 `docs/ui-audit/`，按平台各自归档在 `assets/`；
- 规格书本身保持原样未改，仍需以规格书为权威；本目录是「按平台可单独取用」的拆分版。
