# FluxHub 0.6.139 验收归档 · 2026-12-31

> 归档范围：R36–R62（本轮交付 R58–R62，0.6.137 → 0.6.139）；分支 `main`，提交 `3fee42b`（含前序 `1a7b466`），已推送 `origin/main`，工作区干净。
> 验收环境：Windows x64；Rust `stable-x86_64-pc-windows-gnu`；Node v26.15.1；Tauri 2.13.1；WiX 3.14.1（本机缓存）。

## 1. 构建产物

| 产物 | 大小（字节） | SHA256 | 位置 / 一致性 |
| --- | --- | --- | --- |
| `FluxHub_0.6.139_x64_en-US.msi` | 135,049,216（128.79 MiB） | `77BD288C544A3B6CFCAAE2359B93A2F8A4CB34589BCF35123AD960130A55242B` | `windows-shell/target/release/bundle/msi/` |
| `fluxhub.exe`（bundle 重新打包后） | 19,729,920 | `FBA2FEFE9072D18250D33A68F52BF2FFBE0499F89298AD93AC18D4C377D17576` | 与安装目录 `%LOCALAPPDATA%\Programs\FluxHub\fluxhub.exe` SHA256 一致 |
| `fluxhub-pet.exe` | 10,236,928 | `76DADEE63C5BB258D7099C635CDCDE1E7F22B6FDB987810BB8ADC9D3870CB839` | 与安装目录 `fluxhub-pet.exe` SHA256 一致 |

- MSI 构建命令：`npx --no-install tauri build --bundles msi`（在 `windows-shell/` 下执行）；Tauri 会对 `fluxhub.exe` 写入 bundle type 信息，随后已将该产物覆盖安装并复核哈希一致。
- 8 秒冒烟（安装目录启动 `fluxhub.exe`）：`fluxhub` / `fluxhub-pet` / `llama-server` 三进程均拉起；停止宿主后残留进程 0。

## 2. 自动化门禁

| 门禁 | 结果 |
| --- | --- |
| `npm run check`（version:check / tsc --noEmit / svelte-check --threshold error / vite build） | 通过；`version check: all manifests match VERSION 0.6.139`；svelte-check **0 errors**（318 warnings）；vite build 成功 |
| `npm run probe:win`（Windows 壳跨语言契约） | **316 passed / 0 failed** |
| `npm run probe:stores`（前端 stores / 模型纯函数） | **ALL PASS（162 项）** |
| `npm run probe:pet`（桌宠契约） | **27 passed / 0 failed** |
| `npm run probe:playlist`（播放列表模型） | **ALL PASS** |
| `npm run probe:sync`（设置同步） | **ALL PASS** |
| `npm run verify:pet-tts-assets`（离线神经语音资源） | **通过**（6 个资源齐全，tauri.conf resources 覆盖） |
| `cargo test --manifest-path windows-shell/Cargo.toml --offline -- --test-threads=1` | **431 passed / 0 failed / 15 ignored** |
| `cargo test --manifest-path pet-shell/Cargo.toml --offline` | **14 passed / 0 failed / 0 ignored** |
| `cargo test --manifest-path src-tauri/Cargo.toml --lib --no-default-features --offline` | **349 passed / 0 failed / 0 ignored** |
| `cargo test --manifest-path src-tauri/Cargo.toml --no-default-features --tests --offline` | R57 全量 **0 failed**（`s9_gate` 的 Linux 硬解真跑 1 条在 Windows 上 ignored）；本轮内核源码未改，仅随版本号同步 |

## 3. 本轮功能与验收状态（R58–R62）

| 轮次 | 功能 | 自动化证据 | 真机状态 |
| --- | --- | --- | --- |
| R58 | Relay 输出「仅直播」开关（`&kind=live` 进草稿 / 解析 / 预览 / 复制 / 加入 / 探测） | `probe:stores` 162 项（含追加 `kind=live`、解析保留 `liveOnly`）；`probe:win` 锁定 `relayLiveOnly` 四处传参 | 待真机（见 §4 #14） |
| R59 | Relay 中枢在线状态 / 频道数探测（`source_relay_probe` + 「探测中枢」按钮 + 摘要） | `windows-shell` 431 条含 `relay_probe_counts_extinf_and_validates_input`；`probe:stores` 新增 2 项摘要断言；`probe:win` 新增 3 项（路由/脱敏/UI/mock/四处 `relayLiveOnly`） | 待真机（见 §4 #15） |
| R60 | 视频区鼠标移动唤醒沉浸控制条（`RawPointer::Move` 合并 + 80ms 节流 `player:pointer` → `wakeChrome()`） | `pointer_wake_is_throttled_for_video_area_moves`；`probe:win` 锁定泵合并、事件名、页面处理 | 待真机（见 §4 #16） |
| R61 | 跨屏 DPI 变化主动重报（`ScaleFactorChanged` → `player:dpi` → `reportArea(true)`） | `probe:win` 锁定主窗事件分支与页面强制重报 | 待真机（见 §4 #16） |
| R62 | 按协议选 mpv 缓存参数（HTTP 15s/128MiB；RTSP/RTMP/UDP/RTP/SRT 5s/32MiB；本地默认） | `mpv_network_options_cover_buffer_and_timeout` 三档断言；`probe:win` 锁定 `cache_tier_for` / `CacheTier` | 待真机（见 §4 #16） |

两项评估（不改运行时，结论已写入 `docs/optimization-checklist-2026-12-29.md` 五十五节）：

- `set_hit_regions` 无前端调用方：D16 定案不在原生视频子窗上叠 DOM 穿透层，且 `SetWindowRgn` 会同时裁可见区；命令保留给壳 / 测试 / 未来非视频穿透区，按设计边界关闭。
- 本地模型并发 / 摘要：单实例 8080（Qwen3-4B，`-np 1`）、aux 2 路与 mt 8 路分桶隔离、摘要 4 句触发 / 窗口 12 / 6s 超时 / 缓存 7 天；当前配置合理，保持现状。

## 4. 待人工真机验收索引（自动化无法覆盖）

| # | 验收项 | 关键步骤 / 预期 | 来源 |
| --- | --- | --- | --- |
| 1 | 物理遥控器实键 | `BrowserBack` / `BrowserHome` 驱动导航并弹对应 OSD；方向 / OK / 菜单 / 数字键 | 清单 §三十二（R36） |
| 2 | 播放页快捷键 | K/M/J/L、`,` / `.`、`[` `]`、P/A/C/I、PgUp/PgDn/Home/End 逐键核对 | 清单 §三十五（R39） |
| 3 | 遥控焦点进出控制条 | 画面 OK 进控制条、←/→ 换按钮、↑/返回回画面；焦点在控制条时不自动隐藏 | 清单 §三十七（R41） |
| 4 | 桌宠「喊果果」唤醒 | 喊「果果」应答「诶，我在呀」；连续追问接得上；常听时按住说话让麦；隐藏不应答；关唤醒释放麦克风 | 清单 §四十（R45） |
| 5 | 播放时桌宠自动让位 | 直播 / 本地视频起播 1 秒内隐藏、停播回位；本地音频不让位；播放中全屏退出不冒出；播放期间喊果果不应答 | 清单 §四十一（R46） |
| 6 | 背唐诗宋词 / 儿歌 / 故事 | 「背首唐诗」「讲龟兔赛跑」气泡 + `talk.recite` 逐句念完不截断；连说换篇；普通闲聊走模型；唤醒下不误触发 | 清单 §四十三（R48） |
| 7 | 离线语料点播增强 | 按作者 / 体裁收窄（苏轼蝶恋花、李白的诗、五绝等）；「再来一首 / 换一个」保持同作者体裁 | 清单 §四十四（R49） |
| 8 | 朗读期间让麦与跟读 | 开唤醒朗读长故事不触发自己；朗读中按住说话立即停读并收泡；长故事气泡逐句 `n/N` | 清单 §四十五（R50） |
| 9 | 全链路让麦与停读 | 长回复（约 40 字）念完再开麦；点气泡立即停声收泡；连续点播新篇旧朗读让位；唤醒应答随文案长短变 | 清单 §四十六（R51） |
| 10 | 源管理 Relay 地址 / 复制 / 筛选 | 粘贴完整输出地址拆成地址 + key；显示/隐藏与复制在 WebView2 剪贴板可用；筛选含 Relay 标签与空态；筛选下删除/撤销原位恢复 | 清单 §四十七–四十八（R52–R53） |
| 11 | 已确认源启停 / 优先级 / 批量 | 停用后刷新不拉该源；优先级 0–100 生效；超界收敛回写；批量启停条数正确 | 清单 §四十九（R54） |
| 12 | 占位符拦截与候选批量 | `<key>` 占位地址只填中枢地址并提示补 key；有效 key 可加入；候选批量勾选与确认条数一致 | 清单 §五十（R55） |
| 13 | 候选筛选与编辑映射撤销 | 筛选后批量只改当前集合；空态与两处「清空」语义；编辑映射删除撤销原位恢复并保存 | 清单 §五十一（R56） |
| 14 | Relay 仅直播（R58） | 勾选后输出地址含 `&kind=live`、刷新只拉直播流；取消恢复全量；粘贴带 `kind=live` 自动勾选；刷新页面草稿保留 | 清单 §五十三（R58） |
| 15 | Relay 探测（R59） | 真实 key 显示「中枢在线 · 返回 N 个频道（M ms）」且 N 与 `/sub/m3u` 一致；错 key 401 中文原因；停 Relay 显示不可达/超时；仅直播只计直播条目；改地址/密钥清旧结果 | 清单 §五十四（R59） |
| 16 | 视频区唤醒 / 跨屏 DPI / 协议缓存（R60–R62） | 视频区移动鼠标唤回控制条、静止 3 秒淡出（点击/双击/滚轮/右键不变）；双屏不同缩放拖动窗口视频不偏位；rtmp/rtsp 首帧与 HTTP HLS 档位符合预期 | 清单 §五十五（R60–R62） |

另有两项环境 / 平台边界：

- **真实 Xtream 账号实测**：按 `docs/xtream-golive-checklist-2026-12-26.md` §7.4 执行（唯一未做项）。
- **Linux 平台门禁**：`packaging/verify-pkg.sh`、`verify-rpm.sh`、`verify-desktop-install.sh` 与 `s9_gate` 硬解真跑需 Linux 实机；Windows 上相关真跑用例按 `#[ignore]` 记录。

## 5. 复现命令

```powershell
# 前端与探针
npm run check
npm run probe:win
npm run probe:stores
npm run probe:pet
npm run probe:playlist
npm run probe:sync
npm run verify:pet-tts-assets

# Rust 测试
cargo test --manifest-path windows-shell/Cargo.toml --offline -- --test-threads=1
cargo test --manifest-path pet-shell/Cargo.toml --offline
cargo test --manifest-path src-tauri/Cargo.toml --lib --no-default-features --offline
cargo test --manifest-path src-tauri/Cargo.toml --no-default-features --tests --offline

# 重打双壳与 MSI
npm run build:pet
cargo build --release --manifest-path windows-shell/Cargo.toml --offline
cargo build --release --manifest-path pet-shell/Cargo.toml --offline
cd windows-shell; npx --no-install tauri build --bundles msi
```

> 历史逐轮真机验收记录见 `docs/optimization-checklist-2026-12-29.md` 各节「验证 / 未做真机复核」与 `docs/verify-source-crawl-0.6.30.md` 等文档。

## 6. 0.6.140 增量（R63，2026-12-31）

跑官方验收驱动 `windows-shell/verify.ps1` 时发现「主窗刚出现即 `WM_CLOSE` → 窗口消失但进程残留」的启动竞态，并修正验收脚本等待主窗的方式；详情见 `docs/optimization-checklist-2026-12-29.md` §五十七。

### 6.1 官方验收驱动结果（0.6.140）

`powershell -ExecutionPolicy Bypass -File windows-shell\verify.ps1`：**17 pass / 0 fail / 1 unsupported / 0 skipped**（`OK`；unsupported 为 Windows 按设计不支持的 crash reporting）。

| 项 | 结果 |
| --- | --- |
| `window appears` | PASS，主窗映射（等待标题 `FluxHub` 的主窗） |
| `client area 1120x700 (logical)` | PASS，1400x875px @ dpi 120 |
| `closes within 5s` | PASS，exit code 0（`RunEvent::Ready` 后再显示主窗，`WM_CLOSE` 稳定走 `CloseRequested`） |
| `msi/nsis bundle` | PASS，`FluxHub_0.6.140_x64_en-US.msi (128.8 MiB)` |

其余探针：`npm run check` 通过；`probe:win` **317/317**；`probe:stores` 162 项；`probe:pet` 27/27；`probe:playlist` / `probe:sync` / `verify:pet-tts-assets` 通过；`windows-shell` 431 passed / 0 failed / 15 ignored。

### 6.2 0.6.140 构建产物

| 产物 | 大小（字节） | SHA256 | 一致性 |
| --- | --- | --- | --- |
| `FluxHub_0.6.140_x64_en-US.msi` | 135,045,120（128.79 MiB） | `4DB87626D73408B75F07E66C0D75DA740FC537A4B84B7E795203523FDBE15BB9` | `windows-shell/target/release/bundle/msi/` |
| `fluxhub.exe` | 19,685,376 | `7A75DF5886A6E0A5D7C7BB2B64C07DD9E46FC82F6F448CD4ED1D0ACE218A1A40` | 与安装目录一致 |
| `fluxhub-pet.exe` | 10,236,928 | `477458E0B9530EBE29120BF5B400700BDEEF4AD1C18CBCDD4AA1665478D45C60` | 与安装目录一致 |

8 秒冒烟：`fluxhub` / `fluxhub-pet` / `llama-server` 三进程拉起；`CloseMainWindow` 优雅退出（exit 0），残留 0。

§4 的 16 组待人工真机验收索引不变；R63 新增真机复核项：启动瞬间点关闭不再残留无主窗进程、主窗显示时机无可见回退。

## 7. 0.6.140 增量补充：NSIS 安装包（R64，2026-12-31）

- 产出 `windows-shell/target/release/bundle/nsis/FluxHub_0.6.140_x64-setup.exe`：104,294,260 B（99.46 MiB），SHA256 `30B1809064727C8B5BF2E5CD1A0DF888D16ECCC81463D64C3637CF8928B8DEF8`。
- 构建方式：完整官方 `nsis-3.13`（Tauri binary-releases）解压目录设 `NSISDIR` 并置于 `PATH` 最前，再 `npx --no-install tauri build --bundles nsis`；本机 `D:\tools\nsis` 缺 x86 stubs，不可直接用。
- 说明：MSI 与 NSIS 各自内嵌对应 bundle type 标记的 `fluxhub.exe`（MSI/安装目录为 `7A75DF58…`，NSIS 打包时 target 内为 `649800D9…`），同源 0.6.140，功能一致。
- NSIS 静默安装 / 卸载 / 快捷方式 / 首启实测未做，已列入人工真机验收（§4 索引 + R64 复核项）。

## 8. 未做项清单（R63–R64 收尾后）

1. **人工真机验收（16 组）**：见 §4 索引；追加 R63「启动瞬间点关闭不残留无主窗进程」与 R64「NSIS 静默安装 / 卸载 / 快捷方式 / 首启」。
2. **真实 Xtream 账号实测**：按 `docs/xtream-golive-checklist-2026-12-26.md` §7.4 执行。
3. **Linux 平台门禁**：`packaging/verify-pkg.sh`、`verify-rpm.sh`、`verify-desktop-install.sh`、`s9_gate` 硬解真跑需 Linux 实机。
4. **明确非目标 / 设计边界**：透明洞字面形态（已改子窗口方案）、安装包不内置示例媒体、Linux WebKit/Qt6 `nativeMenu` 与 Qt6 `setSubtitle` 不实现、Windows 像素回读 `non_black_ratio`/`misalignment_px` 如实为 null、其它候选播放引擎不接。
