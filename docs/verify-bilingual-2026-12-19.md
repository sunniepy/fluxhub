# 播放页实时双语字幕端到端验证 · 2026-12-19（v0.6.52）

## 环境与前置

- 应用：用户级安装 0.6.52（`C:\Users\Guoguo\AppData\Local\Programs\FluxHub\fluxhub.exe`，exe SHA-256 `CD0E618CACCD846D…`），Explorer 启动（直接 shell 启动会 WebView2 白屏）。
- 在线翻译：本机 llama.cpp `D:\llama.cpp`（Qwen3-4B-Instruct-2507 Q5_K_M，`llama-server` 端口 8080，OpenAI 兼容 `/v1/chat/completions`）；FluxHub `plugin_config(com.acme.translate)`：provider=openai / endpoint=http://127.0.0.1:8080/v1/chat/completions / api_key=local / model=Qwen3-4B-Instruct-2507 / allow_private=true。
- 测试素材：`E:/AI/.workbuddy/tmp/bilingual-test/`——`movie.mkv`（约 2:45，内嵌英文文本字幕轨）、`movie.srt`（同名外挂，8 句英文）、`sample.srt`、`extracted.srt`（FFmpeg 抽出对照）。
- 截图证据：`docs/ui-audit-0.6.41/verify-0.6.52/`（35 张，b/c/d/e/f 组有效；g 组被 WorkBuddy 抢前台，无效）。

## 用例与实测

| # | 场景 | 前置 | 步骤 | 预期 | 实测 | 截图 |
|---|------|------|------|------|------|------|
| 1 | 启动与导入 | 应用 0.6.52，播放列表页 | 本地扫描 `bilingual-test` 目录 | 扫出 `movie.mkv` + `movie.srt` | 扫描出条目，导入成功 | `b0-start.png` `b1-playlist.png` `b2-scanned.png` `b3-scanned.png` |
| 2 | 外挂字幕·开启双语 | `movie` 播放中，原文 SRT 已加载 | 点控制条「双语字幕」 | 注入双语轨、批量翻译、按钮进度增长 | 画面出现「原文 + 中文译文」双语行；按钮 `双语 2/6` → 逐步增长 | `b4-player.png` `b5-bi-early.png` `b6-bi-later.png` |
| 3 | 外挂字幕·完成与关闭 | 双语翻译中 | 等译完 → 点关闭 | 按钮 `双语 已译`；关闭后移除注入轨、恢复原字幕 | `双语 已译` 完成态；关闭后恢复原字幕轨，注入轨消失 | `d3-bi-done.png` `b7-bi-off.png` `d4-bi-off.png` |
| 4 | 进度与重入（c/d 组复测） | 重开 `movie` | 再开双语，观察中/完工态 | 首批快出、其余按位置补齐、进度不回退 | `双语 2/6` → `双语 已译`，进度单调；画面双语行持续渲染 | `c1-bi-early.png` `c2-bi-mid.png` `c3-bi-done.png` `d1-bi-early.png` `d2-bi-mid.png` |
| 5 | 内嵌字幕轨 | `movie.mkv` 内嵌英文字幕轨，无同名外挂 | 选内嵌字幕轨 → 开双语 | FFmpeg 抽出文本、注入双语、译文进度正常 | 内嵌轨抽出成功；双语注入生效，按钮进度与外挂路径一致；轨道下拉显示「字幕 1」 | `e1-submenu.png` `e2-sub-embedded.png` `e3-sub-embedded.png` `e4-sub-selected.png` `e5-embedded-bi-early.png` `e6-embedded-bi-done.png` |
| 6 | 停播/结束生命周期 | 双语开启、播放到结尾 | 等播放结束 | 停 worker、移除注入轨、无 ASS 残留 | 播放结束页正常，双语按钮回到未开态，无残留字幕 | `f0-state.png` `f1-after-close.png` `f2-rescanned.png` `f3-row-selected.png` |
| 7 | 关闭后再扫描 | 关闭应用后重启 | 重新扫描目录 | 条目恢复、无脏状态 | 扫描正常，条目可选 | `f2-rescanned.png` `f3-row-selected.png` |

## 译文示例（本地 Qwen3-4B 在线链路真实产出）

- `The city lights flicker like distant stars over the harbor.` → `城市灯光像遥远的星星一样在海港上空闪烁。`
- `Nobody expected the old lighthouse to work again.` → `没人料到那座古老的灯塔会重新亮起。`
- `We sat by the fire and told stories until dawn.` → `我们围坐在火边，讲着故事，直到天亮。`

## 结论

外挂字幕、内嵌字幕两条取源路径均能在播放页真实渲染「原文 + 译文」双语行，进度状态（working/done）、关闭/换轨/停播生命周期均闭环，无 ASS 临时文件残留。功能达成设计目标，可交付。

## 边界与未覆盖

- 降级态（网络不通、批量回复条数不符）由代码路径与单测覆盖，未构造真机断网场景。
- 图形字幕（PGS/VobSub）无 OCR 兜底，如实报错。
- 在线翻译未配置时开启双语返回明确错误（前端 `bilingualErr` banner），未在真机逐一构造所有错误分支。
- 归档 `g1-bi-on.png` / `g2-after-manual-off.png` 截到 WorkBuddy 对话界面（抢前台所致），不作为验证证据。
