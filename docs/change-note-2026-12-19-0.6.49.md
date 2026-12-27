# FluxHub 0.6.49 变更说明：给市场里「只有模型没有执行」的四个插件补上真实实现

日期：2026-12-19 ｜ 版本：0.6.49

## 背景

市场索引里 10 个仓库 `.fxp` 插件过去大多只有清单 + 内核状态机模型：市场卡片能装、配置表单能开，
但真正的平台能力（出声、联网翻译、读磁盘、写磁盘）没有任何代码承接。.fxp 包本身是模板包
（运行时装成 `GenericResourcePlugin`，不会执行包内脚本），所以实现必须落在内核共享层与 Windows 壳。
本轮把其中四个补成真能用的功能：

| 插件 | 之前 | 现在 |
| --- | --- | --- |
| `com.acme.tts` 语音朗读 | 只有 `TtsController` 状态机 | Windows 壳调用系统 SAPI 真出声；阅读器朗读卡可调语速/音色/停止 |
| `com.acme.translate` 字幕翻译 | 内嵌 10 词表 | 约 1000 条 en↔zh 本地词典 + 可选在线引擎（OpenAI 兼容 / LibreTranslate） |
| `com.acme.local-file` 本地文件源 | 只列一层、只认少量扩展名 | 递归扫描目录（深度 4 / 上限 5000）生成与 m3u 导入同形的播放列表 |
| `com.acme.download-direct` 直链下载 | 只有状态机 | WinHTTP 流式下载落盘：暂停/继续续传、取消 5 秒内可撤销、进度/速度 |

四项都受市场启用开关约束：停用后对应命令明确拒绝并提示去市场启用。

## 改动

### 1. 语音朗读（`windows-shell/src/tts.rs` 新建）

- 命令：`tts_speak { text, rate?, voice? }`、`tts_stop`、`tts_status`、`tts_voices`。
- 实现：PowerShell `-EncodedCommand` 调 `System.Speech.Synthesis`（系统 SAPI），脚本走 UTF-8 临时文件
  传文本，`CREATE_NO_WINDOW` 不弹黑框；语速 `0.5–3.0` 对数映射到 SAPI Rate `-10..+10`。
- 状态：进行中/已停止/当前音色/字数/语速；新朗读先停旧进程；应用退出时 `tts::shutdown()`。
- 前端：`ReaderDemo.svelte` 朗读卡改为「朗读本章 / 停止朗读」+ 语速（0.75–2.0）+ 音色下拉 + 状态行；
  浏览器预览桥用 Web Speech API（`speechSynthesis`）真发声。

### 2. 翻译（词典 + 在线引擎）

- 词典：`plugins/acme.translate/dict.tsv`（~1000 条，双向查表），`translate.rs` 增加
  `lookup_en_zh` / `lookup_zh_en` / `dict_size`，`local_dictionary()` 同时支持 en→zh 与 zh→en；
  内核 `LocalDictProvider`（`com.acme.translate.local`）与 Windows 壳在线翻译共用同一份词典。
- 在线：`plugins/acme.translate/flux.plugin.json` 新增配置 `provider (openai|libre|none)`、`endpoint`、
  `api_key`、`model`、`allow_private`，重打 `build/fxp/com.acme.translate.fxp`。
- Windows 壳 `translate_online.rs`：`host_command` 拦截 `translate_selection` / `subtitle_query`；
  OpenAI 兼容 `/chat/completions`（批量翻译走 JSON 数组）或 LibreTranslate `/translate`；
  `net_transport::post_json` 新增 JSON POST（手动重定向、非 2xx 带状态码与正文摘要）。
  在线未配置/失败时返回 `None` 回落既有本地翻译链，字幕查询批量回填 `translated` 并重算统计。

### 3. 本地目录扫描（`src-tauri/src/plugins/local_file.rs` 重写 + `local_scan`）

- 递归扫描（`MAX_DEPTH=4`、`MAX_ITEMS=5000`），跳过隐藏目录/文件、`$RECYCLE.BIN`、`System Volume Information`、
  `node_modules`、`.git` 与符号链接；按扩展名分「本地视频 / 本地音频 / 本地书籍（只计数不入列）/ 本地文件」。
- `host_api::local_scan { path }` 输出与 `m3u_import` 同形的 `ImportResult`（含 `groups/items/truncated/dirsVisited/booksSkipped`），
  校验插件启用；前端 `PlaylistImport.svelte` 空态新增「本地媒体目录路径 + 扫描目录」输入行。
- 浏览器预览桥给演示条目。

### 4. 直链下载（`windows-shell/src/download.rs` 新建 + 前端面板）

- 命令：`download_start { url, savePath?, fileName? }`、`download_pause`、`download_resume`、`download_cancel`、
  `download_undo`、`download_list`、`download_remove`。
- 实现：WinHTTP 流式 GET（64 KiB 块），手动逐跳重定向（≤5 跳），`Range: bytes=<done>-` 续传；
  服务器回 200 不认 Range 时截断重下而不是拼接；文件名为 URL 末段（百分号解码 + Windows 非法字符/保留名清洗）。
  默认落盘 `%USERPROFILE%\Downloads\FluxHub`（无则 `%LOCALAPPDATA%\fluxhub\downloads`）。
- 取消进入 5 秒撤销窗口（保留半截文件），窗口内 `download_undo` 恢复为已暂停；过期清理线程/查询时移除并删文件。
  每个任务用 `worker` 原子标志等待旧线程退出，避免暂停/撤销后两线程同写一个文件。
- 前端：新组件 `DownloadPanel.svelte`——直链输入、任务列表（进度条/百分比/已下/总量/速度）、
  暂停/继续/取消/撤销倒计时/重试/移除；空态常驻「播放列表 → 导入卡」，有列表时可通过页头「直链下载」展开抽屉。
  浏览器预览桥内置内存任务演示进度与撤销（真下载只在桌面壳）。

### 5. 全站插件 ID 补齐（同版本补充）

- `MarketView.svelte`：
  - 市场卡片「版本 · 发布者」下方新增等宽小字插件 ID 行（`.pid`，`--fs-10`、溢出省略、悬停 `title` 显示完整 ID）；
  - 详情抽屉条目头部 `.d-title` 增加同款 `.d-pid` 行（原只有底部分类标签里的 `idtag`）。
  - 本机未上架列表原本已在 `.ver` 里显示 ID。
- 排查其余页面后补齐「功能由哪个插件提供」但未显示 ID 的位置（已显示的不重复改）：
  - `ReaderDemo.svelte` 朗读卡 / AI 卡：标题下新增小字插件行 `com.acme.tts`、`com.acme.translate`（接缝名 `tts_provider` / `translate_provider` 保留）。
  - `DownloadPanel.svelte` 直链下载面板：标题旁新增 `com.acme.download-direct` 等宽 ID 标签。
  - `PlaylistImport.svelte` 本地目录扫描行：输入框与「扫描目录」之间新增 `com.acme.local-file` 等宽 ID（按钮 `title` 同步写插件 ID）。
  - `EpgGrid.svelte` 页头统计行前加 `com.acme.epg-xmltv`。
  - 已确认本来就有 ID 的页面：设置 → 插件（`<code>{p.id}</code>`）、调试壳已装载插件卡（`{plugin.id} · v…`）、字幕页降级链（`com.acme.translate.local → …`）、阅读器 AI 卡 chain、播放页贡献方 pill、市场依赖/互斥引用与卸载确认框。

## 验证

- `windows-shell`：`cargo test --offline --bin fluxhub` → **56 passed / 0 failed / 1 ignored**（含 tts SAPI 烟测、
  download 真实 WinHTTP 本地服务器下载/暂停续传/取消撤销/短响应、translate_online 解析、relay 等）。
- 内核 GNU 工具链：`s7_gate` 23、`s8_gate` 14、`market_gate` 23、`host_contract_gate` 15、`s1_core_gate` 12、
  `theme_gate` 12 全过；`--lib plugins::` 62 passed。
- 前端与探针：`npm run check` 通过；`probe:playlist` ALL PASS；`probe:sync` ALL PASS；
  `probe:win` **102 passed / 0 failed**。
- 真机：`release.ps1 -Bump patch -SkipInstall` 产出 `FluxHub_0.6.49_x64_en-US.msi`（94.61 MiB），
  `user-install.ps1` 用户级覆盖安装 PASS（exe sha256 `EF5590A0…`），Explorer 启动 PID 41056，
  `boot.log` 回灌 EPG 278 频道 / 15951 节目；播放列表空态可见「直链下载」面板，粘贴本地 HTTP 直链
  `http://127.0.0.1:8765/demo.mp4` 点「下载」后任务行显示「已完成 · 6.0 MB」与保存路径
  `C:\Users\Guoguo\Downloads\FluxHub\demo.mp4`（文件 6,291,456 字节校验一致）。

## 未做

- 下载完成后的「入库 / 直接播放」按钮未做：目前下载面板只负责落盘并显示保存路径。
- 在线翻译只做了请求构造/解析单测与本地回落，未用真实公网 API Key 端到端重放。
- 4 个未上架目录（`com.acme.mdm`、`fluxdown`、`gallery-dl`、`asr`）仍只有清单，是否上架/补实现待定。
