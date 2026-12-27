# 播放列表界面 · 设计归档（2026-12-16）

> **状态：已按本目录定稿实施（2026-12-16）。** 设计稿保持只读快照；落地改动见交付说明 §6 的实现清单。
> 本目录是 2026-12-16 这轮「左栏播放列表界面设计与优化」的归档快照，状态稿与交付说明只在此保留一份。

## 目录内容

| 文件 | 说明 |
| --- | --- |
| `playlist-design-delivery-2026-12-16.md` | 设计交付说明：交付物索引、定稿参数、跨视图与插件关联、全部拍板记录、实施边界 |
| `design-playlist-states-A-2026-12-16.png` | 状态与交互稿 · A 纯黑沉浸（8 面板，含 08 导入被拒） |
| `design-playlist-states-B-2026-12-16.png` | 状态与交互稿 · B 柔光护眼 |
| `design-playlist-states-C-2026-12-16.png` | 状态与交互稿 · C 浅色清爽 |
| `playlist-states.tpl.html` | 状态稿源模板（HTML，占位符 `__THEME__` / `__THEME_NAME__`） |

## 状态稿的 8 个面板

上排：01 无源态 · 02 搜索无命中 · 03 解析失败 / 条目截断 · **08 导入被拒 · 解析器已停用**
下排：04 中窄屏 768–1023 · 05 手机 <768 · 06 菜单与清空确认 · 07 解析中

规格基准：1280×800 逻辑尺寸、1.25 倍渲染（输出 1600×1000），套用真实 `src/theme.css` / `src/shell.css` 语义令牌，三主题各一份。

## 本轮定稿要点

- 断点沿用规格五档：≥1024 三区常驻（分组栏 160px）· 768–1023 分组收进下拉、行高 56 · <768 行高 60、选中行原地展开。
- 行 `min-height: 52`、详情条 `min-height: 66`、序号列 28px；字号 120% / 150% 靠 `min-height` 撑开，虚拟滚动按首行实测高度。
- 行内按钮统一「播放」；非选中行按钮静止时隐藏（悬停 / 聚焦 / 选中显示，触屏常显）；全屏唯一实心主按钮在详情条。
- 首版只标「上次」（accent 描边，会话级按 URL 记），「在播」列为 v1.1 预留。
- 长标题取现行（标题 1 行省略 + 地址最多 2 行）；超宽屏不设最大宽度；队列条数仅用 tooltip + 既有说明行，不新增常驻控件。
- 失败三类：`play_open` 被拒（驱动停用）→ 主区顶部全局提示条；起播后不可达 → 卡片内非模态错误条；`m3u_import` 被拒（解析器停用）→ 导入区内联错误条 +「去启用」/「重试」。
- `com.fluxhub.core.m3u` 停用由宿主 `m3u_import` 入口拦截（与播放准入同源），前端不复用全局播放提示条。
- 「最近导入」若保留，写入 `fluxhub.settings.v1`。

## 未归档在此的相关文件

- 其余稿件截图仍在 `FluxHub/docs/` 根：主稿（`design-playlist-{A,B,C}`）、边界稿（`design-playlist-edges-*`）、详情条（`design-playlist-detailbar-*`）、hover / focus（`design-playlist-hover-*`、`design-playlist-focus-*`）。
- 可运行模板与生成页在 `FluxHub/build/design-preview/`（`playlist-*.tpl.html` 及各主题 `*.html`）。

## 注意

- 归档内的 `playlist-states.tpl.html` 样式引用为 `../../../src/theme.css` / `../../../src/shell.css`（相对本目录指向仓库 `src/`），在本目录内可直接加载主题样式；模板中的 `__THEME__` / `__THEME_NAME__` 需替换为 `A`/`B`/`C` 后再渲染。若只拷贝本目录离开仓库，样式会缺失，需改用 `build/design-preview/` 下的模板。
- 交付说明与后续修改不同步；若设计有新结论，请更新 `build/design-preview/` 与归档副本，或另开新日期目录。
- 稿面同步：「非选中行按钮静止时隐藏」已在主稿（`docs/design-playlist-{A,B,C}-2026-12-16.png`）、hover 稿（`docs/design-playlist-hover-{A,B,C}-2026-12-16.png`）与 focus 稿（`docs/design-playlist-focus-{A,B,C}-2026-12-16.png`）全部补画——72px 列占位保留，仅选中 / 行聚焦 / 行悬停显示（hover 稿第 3 行为悬停显形示例，focus 稿卡 A 首行为行聚焦显形），触屏常显；focus 稿左下注释与 hover 稿口径一致。
