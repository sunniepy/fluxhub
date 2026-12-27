# FluxHub 0.6.58 变更说明（2026-12-20）

> 类型：译文缓存落盘（D4 单主 LRU 持久化）+ 在线翻译模型设置与热刷新（§9.4 / §8.1）｜patch +1｜基于 0.6.57；复用内核 v1 既有 `translation_cache` 表，无 schema 迁移、无接口破坏。
> 设计依据：`docs/bilingual-scenario-design-2026-12-19.md` §7.11（O5）、§8.1（硅基流动 `tencent/Hunyuan-MT-7B`）、§9.3/§9.4/§9.5、F14/F17、D4/D8、§13.1。

## 1. 改动总表

| 文件 | 改动 |
|------|------|
| `src-tauri/src/kernel/storage.rs` | 新增 `TranslationCacheRow`（`from_row` / `to_json`：`{key, source, from, to, result, backend, createdAt}`）与 7 个方法：`translation_cache_put`（`INSERT … ON CONFLICT(cache_key) DO UPDATE`）、`translation_cache_get`、`translation_cache_recent(limit)`（`ORDER BY created_at DESC, cache_key DESC LIMIT ?1` 后反转，返回旧→新）、`translation_cache_delete`、`translation_cache_clear`、`translation_cache_count`、`translation_cache_trim(keep)`（`DELETE … WHERE cache_key NOT IN (SELECT … ORDER BY created_at DESC, cache_key DESC LIMIT ?1)`）。新增 `#[cfg(test)] mod translation_cache_tests`：put/get/upsert 回环、recent 顺序与 limit 保留 task 前缀、delete/clear/跨 reopen 持久化、`trim_keeps_newest_entries_only`。 |
| `src-tauri/src/shell/host_api.rs` | `SHARED_COMMANDS` 与 `dispatch_shared` 新增 5 条共享命令：`translation_cache_put`（key ≤512 非空、result ≤1MB、`createdAt` 兼容 i64/u64）、`translation_cache_list`（limit clamp 1..8192，回 `{items, limit, total, storage, path, problem}`）、`translation_cache_delete`（`{key}` 或 `{keys:[…]}`，回 `{removed, requested, …}`）、`translation_cache_clear`、`translation_cache_trim`；新增 `#[cfg(test)] mod translation_cache_cmd_tests`（走 `HostShell::WindowsTauri` 的 dispatch roundtrip：put → list → delete → list 消失）。 |
| `windows-shell/src/translate_online.rs` | 新增 `PRESET_PROVIDER="openai"` / `PRESET_ENDPOINT="https://api.siliconflow.cn/v1/chat/completions"` / `PRESET_MODEL="tencent/Hunyuan-MT-7B"`；`mask_key`（≥10 字符 `前3…后4`，短 Key 一律 `••••`）、`backend_public(Option<&Value>)`（只回 `configured/apiKeySet/apiKeyMasked/provider/endpoint/model/allowPrivate/preset`，绝不回显原文）、`merge_backend_config(existing, args)`（空白/缺省 `api_key` 保留旧密钥、`clearKey:true` 显式清空、`provider=openai` 时 `model` 必填、endpoint 校验、provider 仅 `openai/libre/none`、密钥含空白或 >512 字节拒收）。3 个新增单测：`backend_public_never_leaks_key_and_offers_preset`、`merge_backend_config_preserves_updates_and_clears_key`、`merge_backend_config_rejects_bad_values`。测试模块新增 `read_http_request`（循环读完请求头 + `Content-Length` 正文，3s 超时），替换两处 mock 单次 `stream.read`。 |
| `windows-shell/src/backend_router.rs` | `HttpBackend` 由 `pub cfg: CloudCfg` 改为 `cfg: RwLock<CloudCfg>` + 手写 `Clone` + `update_cfg()`；`Backend::cfg()` 改返回克隆 `CloudCfg`。新增 `CacheRecord` 与 `pub trait CacheDisk { load, put, delete, clear, trim }`，`Inner.disk: Option<Arc<dyn CacheDisk>>`；`attach_disk()` 回灌最新 `cache_max` 条并 `trim`（回灌条目计入 LRU 与 D8 分区计数）、`disk_attached()`；`cache_insert_meta()` 写穿透：锁内更新 + 淘汰收集，锁外 `put` + `delete(evicted)`；`clear_cache()` 同步清盘。`status()` 新增 `persisted` 与脱敏 `onlineCfg`。新增 `online_fallback_cfg()` / `refresh_online()`（重读 `translate_online::ready_cfg()`，未启用/未配置回落空 Key 兜底、不沿用旧 Key；复位在线熔断）；`prod()` 初始在线后端改为 `ready_cfg` 或 fallback。新增 `HostCacheDisk`（走 `host_api::dispatch_shared(HostShell::WindowsTauri, "translation_cache_*")`，失败限频告警）与 `pub fn attach_cache_disk()`。新增 3 个常规单测（`disk_write_through_then_reload_hits_without_backend_call`、`disk_eviction_and_clear_stay_in_sync_with_db`、`disk_write_respects_gen_isolation`，用 `MockDisk`）+ 1 个 ignored 真机用例 `online_real_siliconflow_end_to_end`（需 `FLUXHUB_ONLINE_API_KEY`，可选 `FLUXHUB_ONLINE_ENDPOINT/MODEL`；真实 `HttpBackend` + `Router`，4 句 Movie 场景 `Choice::Online`，断言非 degraded、backend 名、译文非空≠原文、二次 `cached=1`）。 |
| `windows-shell/src/main.rs` | 新增辅助函数 `translation_backend_get`（读 `plugin_config(com.acme.translate)` → `backend_public`，附 `storage/problem`）与 `translation_backend_set`（读现存 → `merge_backend_config` → `plugin_config_set` → `refresh_online()`，回包附 `saved/onlineReady/storage/problem`）；`host_command` 在 `ai_summary_*` 之后、`dispatch_shared` 之前拦截 `translation_backend_get/set`；`dispatch_shared` 成功后按命令与 `pluginId` 触发 `backend_router::refresh_online()`（`plugin_config_set/delete`、`plugin_set_enabled` 且 `com.acme.translate`，以及 `plugin_config_import`）；`setup()` 开头调用 `backend_router::attach_cache_disk()`（须在 `storage_init` 之后）。 |
| `src/lib/components/SettingsView.svelte` | `onMount` 增加 `refreshTranslationBackend()`；新增在线配置脚本（`TranslationBackendCfg`、草稿状态、`fillOnlinePreset`、`saveOnlineCfg(clearKey)`、`probeOnline`、`fieldKeys`、`onlineSummary`）。「翻译与 AI」卡片在「试译」之后、「AI 状态」之前新增在线配置区（`data-key="translation.backend.online"`）：endpoint + 「填入硅基流动预设」、model、`type="password" autocomplete="off"` 的 api_key 框（placeholder 显示已保存掩码，留空保持不变）、「保存在线配置」、「清除密钥」、「在线试译（用上方文本）」（强制 `backend:'online'`，degraded 时列出 attempts）；说明 note 与 `onlineMsg/onlineErr`。`AiSnapshot.translation` 加 `persisted?`，缓存状态行显示「缓存 N（已落盘）/（未挂载落盘）」。仅复用既有 `.probe-row / .search-box / .search / .ghost` 样式，新增 `.online-rows`。 |
| `package.json` / `package-lock.json` / `Cargo.toml` ×3 / `windows-shell/tauri.conf.json` / `src/lib/stores/marketModel.ts` / `Cargo.lock` ×2 | 版本 0.6.57 → 0.6.58（`release.ps1` 7 处同步）。 |
| `docs/bilingual-scenario-design-2026-12-19.md` | 文档头版本/状态、§11、§12 修订记录同步至 0.6.58。 |

> 未改 `src-tauri` schema：`translation_cache` 表 v1 已存在（`cache_key/source/src_lang/target_lang/result/hint/created_at`），本次只补存取方法与共享命令。

## 2. 新增/变化的宿主命令速查

```
在线配置：translation_backend_get {}                         → 脱敏配置（apiKeySet/apiKeyMasked/configured/preset + storage）
          translation_backend_set { provider?, endpoint?, model?, allow_private?, api_key?, clearKey? }
                                                               → 保存并热刷新在线后端（空白 api_key=保留旧值；clearKey=true 清空）
共享命令（壳 → 内核）：translation_cache_put / translation_cache_list / translation_cache_delete /
                        translation_cache_clear / translation_cache_trim
既有不变：translation_route / translation_status / translation_cache_clear / translation_breaker_reset
```

- 配置写入仍走既有 `plugin_config(com.acme.translate)`（`provider/endpoint/api_key/model/allow_private`），字段类型不变。
- 启动回灌日志：`[cache] 译文缓存落盘已挂载 · 回灌 <n> 条 · 上限 2048`。

## 3. 验证

| 项目 | 结果 |
|------|------|
| GNU 工具链 `cargo test --manifest-path windows-shell/Cargo.toml --bin fluxhub --offline` | **190 passed / 0 failed / 9 ignored**（0.6.57 为 184/0/8；+6 常规：在线公开/掩码、合并保留与清除、非法值拒收、落盘写穿透重载命中、淘汰/清空同步删盘、写穿透代次隔离；+1 ignored：`online_real_siliconflow_end_to_end`） |
| 内核 `--no-default-features --offline` | `--lib` **315 passed / 0 failed**；`host_contract_gate` 23、`s1_core_gate` 23、`s3_remote_gate` 3、`s6_gate` 6、`s7_gate` 15、`s8_gate` 12、`s9_gate` 26、`selftest_gate` 4、`shell_gate` 3、`source_probe_dedup` 27 —— 全部 0 failed |
| 前端 | `npm run check`：tsc 0 错误，191 modules，singlefile `index.html` 596.74 kB（gzip 188.79 kB） |
| 契约探针 | `probe:win` **102 / 0**；`probe:playlist` **ALL PASS** |
| 发布构建 | `release.ps1 -Bump patch -SkipInstall`：7 处版本同步 0.6.58，`FluxHub_0.6.58_x64_en-US.msi` **95 MiB**（sha256 `944195B4…F0FF149411`） |
| 用户级安装 | `user-install.ps1 -Msi` 全项 PASS；已装 exe sha256 `BFF226D8EBD668CC…` == MSI payload；exe 文件版本 0.6.58 |
| 启动冒烟 | Explorer 启动 PID 58808；`boot.log`：`[storage] 持久库 …\fluxhub.db · 回灌 EPG 278 频道/15951 节目`、`[cache] 译文缓存落盘已挂载 · 回灌 0 条 · 上限 2048`、`[window] setup ready`；左下角 `v0.6.58` |
| 界面冒烟（截图 `docs/ui-audit-0.6.41/verify-0.6.58/`） | `boot-0.6.58.png`；设置页搜索「在线」→ `settings-search-online.png`：「在线模型配置（硅基流动 Hunyuan-MT-7B / OpenAI 兼容）」区渲染正确，endpoint/model 回填当前本地配置、Key 框为密码型且显示「密钥已保存（••••），留空保持不变」、状态行「密钥: 已保存（••••）· 服务 openai · 端点 http://127.0.0.1:8080/v1/chat/completions · 模型 Qwen3-4B-Instruct-2507 · 允许本机/内网端点」；点击「填入硅基流动预设」→ `settings-online-preset.png`：仅草稿变为 `https://api.siliconflow.cn/v1/chat/completions` / `tencent/Hunyuan-MT-7B` 并提示「已填入硅基流动预设；请填 API 密钥后点『保存在线配置』」，**未保存**；关闭后核对 `plugin_config(com.acme.translate)` 仍是本地配置、`translation_cache` 0 行 |

### 排查备注

- 内核 gate 中 `s9_gate::hwdecode_skips_are_not_passes_and_fake_device_nodes_are_rejected`（需 `bash`）与 `selftest_gate::selftest_diff_whitelist_matches_the_bin_output`（需真实 `python3`）在 PowerShell 环境直跑会失败（`bash` 不在 PATH、`python3` 命中 WindowsApps 占位），**非代码问题**；在 Git Bash 环境（PATH 含 `/usr/bin` 与真实 python3）逐个顺序跑全绿。

## 4. 已知限制与未完成

- 真实硅基流动 API Key 端到端未实测（用户决定「先做入口，稍后填」）：待用户在设置页「翻译与 AI」填入 Key 后，可用 `FLUXHUB_ONLINE_API_KEY=sk-… cargo test --manifest-path windows-shell/Cargo.toml --bin fluxhub --offline -- --ignored online_real_siliconflow_end_to_end`，或直接在界面点「在线试译」验证；此前仅本地 mock 覆盖真实 WinHTTP 栈与调度逻辑。
- 转写缓存（ASR-O5 音频/文件 hash → 文本+时间戳）仍未做；本次只落盘译文缓存。
- 译文缓存落盘是写穿透 + 启动回灌，不做跨进程并发协调（单进程单例 DB）；写盘失败仅限频告警、不阻塞热路径。
- 在线配置保存后只复位在线熔断，不主动触发探活；`probeOnline` 走 `translation_route`（按 live 场景超时）。
- 其余沿袭 0.6.57：电影/VOD 场景暂缓、F10 残余、`asr_stream` 生产采集源为 FFmpeg dshow/文件窗口、AI 候选 C/D/F 未编码、真机 OSD 几何与真实 HLS 闭字幕延迟留后续。
