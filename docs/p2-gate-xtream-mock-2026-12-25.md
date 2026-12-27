# P2 开场闸门：Xtream 兼容本地服务协议与体量实测（2026-12-25）

> 背景：P2 闸门 =「P1 真机矩阵全过 + 至少一个真实 Xtream/LibreTV 源跑通探活与三类搜索（`get_series` 体量实测）」。
> LibreTV 侧已用公开真实源实测通过（`api.ffzyapi.com`：探活 40 条 / total 99835 / ~2.5–3.1s；`search 开心` 命中 2 条）。
> Xtream 侧无真实账号（公开 mock 端点超时，泄露凭据不采用），经用户 2026-12-25 19:58 拍板选「方案 2」：
> **自建 Xtream 兼容服务跑协议与数据量测试**，真实服务端差异留作缺口登记。
> 本文只记实施结果；产品代码零改动（仅 `#[ignore]` 闸门测试加了本地 mock 放行开关）。

## 改动（仅测试设施）

| 文件 | 内容 |
| --- | --- |
| `.workbuddy/tmp/xtream-mock/server.py`（副本 `verify-0.6.93/p2-xtream-mock-server.py`） | Python 标准库 `ThreadingHTTPServer`，实现 `player_api.php`：无 action（鉴权）、`get_live/vod/series_categories`、`get_live_streams`、`get_vod_streams`、`get_series`、`get_series_info`、`get_vod_info`；账号固定 `gate` / `gate-pass`；JSON 为程序生成、启动时预序列化 |
| `windows-shell/src/main.rs` | 闸门测试 `p2_gate_real_source_probe_and_three_kind_search`（`#[ignore]`）：`VOD_GATE_ALLOW_PRIVATE=1` 时以 `WinHttpTransport::new(true, …)` 放行回环地址（**仅此测试**；产品路径仍 `allow_private=false`，`is_public_url` 拒绝策略未改）；并补协议链收尾三步（`get_episodes` / 剧集条目 `resolve_play` / `get_meta`） |

## 数据集（默认规模，程序生成）

| 响应 | 条目 | 字节 |
| --- | --- | --- |
| `get_live_streams` | 10000 | 2,845,577（2.71 MiB） |
| `get_vod_streams` | 12000 | 3,290,683（3.14 MiB） |
| `get_series` | 5000 | 2,325,573（2.22 MiB） |
| 三类 categories | live 8 / vod 10 / series 8 | < 1 KiB 各 |

标题形如 `{两字前缀}{五位序号} 直播频道/电影/剧集`，40 个前缀轮转（每前缀 live 250 / vod 300 / series 125），使「取首条标题前 2 字作搜索词」的 kw 命中量固定为 675。

## 实测结果（debug 构建，本机回环，WinHTTP 20s 超时，`CRAWL_MAX_TEXT` 16 MiB）

| 步骤 | 结果 | 耗时 |
| --- | --- | --- |
| 探活 `list(live)` | items=10000 / total=10000 / has_more=false | 248 ms |
| `get_series` 原始响应 | status=200 / **2,325,573 B** / 5000 条 | 99 ms（纯传输+读体；JSON 解析含在下方搜索里） |
| `list(vod)` | items=12000 | —（并入总时长） |
| `list(series)` | items=5000 | —（并入总时长） |
| `search` × 3（kw=长安，live/vod/series 各一次） | 各 hits=675（live 250 / vod 300 / series 125），`total == items.len()`，去重后顺序 stable | 660 / 698 / 685 ms |
| `get_episodes(series_id=1)` | 16 集（2 季 × 8 集，按 (season, number) 排序） | 9 ms |
| `resolve_play(剧集条目)` | 直链为 `/series/…/{episode_id}.mkv`，headers=1 | 9 ms |
| `get_meta(xtream-vod-1)` | title=`长安00001 电影` / year=2024 | 7 ms |
| 整体 | `1 passed; 0 failed`，2.84 s | — |

日志：`docs/ui-audit-0.6.41/verify-0.6.93/p2-gate-xtream-mock.log`

复跑：

```bash
# 终端 1
python .workbuddy/tmp/xtream-mock/server.py --port 8781
# 终端 2
cd windows-shell && VOD_GATE_ALLOW_PRIVATE=1 \
  VOD_GATE_XTREAM_BASE="http://127.0.0.1:8781" VOD_GATE_XTREAM_USER=gate VOD_GATE_XTREAM_PASS=gate-pass \
  cargo test --offline --bin fluxhub p2_gate_real_source -- --ignored --nocapture
```

## 解读（对 P2 设计的影响）

1. **`get_series` 体量**：5000 部剧 ≈ 2.22 MiB（单部约 465 B）；按此比例，真实源 2 万部剧约 9 MiB，仍在 `CRAWL_MAX_TEXT` 16 MiB 单响应上限内，但已接近，**P2 实现应对 `get_series` 响应体做上限守卫与截断/报错，不默认「一次全拉」**。
2. **三类搜索的成本是 3 份全量列表**：每次 `search` = 拉 live+vod+series 三份全量（本数据集共 ~8.46 MiB JSON）+ 三次解析 + 标题过滤；本机回环 debug 构建 0.66–0.70 s/次。**实网还叠加下载与服务端生成时间**（每类列表在真实源常需 2–5 s），最坏 3× 延迟，与 §9 风险 #4 一致 → P2 应做列表/搜索结果短缓存（P2c 备用项），并对搜索给出「正在查三类」进度或分段返回。
3. **协议链完整**：鉴权（`user_info.auth=1`）、分类映射（`category_id → category_name`）、`need_resolve=true` 剧集条目 → `get_series_info` 分桶排序 → `series/` 直链、点播 `get_vod_info` 元数据，全部经真实 `WinHttpTransport`（WinHTTP）走通。

## 局限与缺口（必须登记）

- 这是**本地 mock**，只证明协议解析、链路与客户端侧体量/耗时；**未验证**真实 Xtream 服务端的差异：字段缺失/类型漂移（`stream_id` 数字 vs 字符串、`episodes` 键非数字、`auth` 缺失）、超时与限流（429/5xx）、真实 `get_series` 体量与压缩传输（gzip 已由 `gunzip_limited` 支持但未测）、不同 `container_extension`。
- 闸门文字是「至少一个真实 Xtream/LibreTV 源」——**LibreTV 真实源已过**；Xtream 侧等于「协议与体量经兼容服务实测、真实服务端差异待补」。按此是否准予开工 P2，由用户拍板。

## 改进落地（2026-12-25 20:10，用户「先按 P2 改进点改代码，mock 服务先别动」）

两处改进都落在 `src-tauri/src/plugins/s4_sources.rs` 的 `XtreamSource`（不动 mock、不动 `vodhub`/命令表/前端）：

| 改进点 | 代码 | 说明 |
| --- | --- | --- |
| ① `get_series` 体量守卫 | `XTREAM_SERIES_MAX_BYTES = 8 MiB`；`json_body_limited(t, url, max)` 在 `serde_json` 解析**之前**比对 `resp.body.len()`，超限返回 `SourceError::Parse("响应超过 8388608 字节上限（实际 N 字节）")` → `E_SOURCE_PARSE` | 与 `source_iptv.rs:1289` 既有「响应超过 N 字节上限」同为 `E_SOURCE_PARSE`；不静默截断、不静默降级成空片单；超限不写缓存；`list()` 仅 `get_series` 分支走带限取体 |
| ② 三类列表短缓存 | `XTREAM_LIST_CACHE_TTL = 60 s`；`XtreamSource.list_cache: HashMap<"live"\|"vod"\|"series", CachedList{at,items,total,rejected}>` + `pub list_cache_ttl`（`Duration::ZERO` = 禁用，单测可改写） | `list()` 命中 TTL 内缓存直接返回（`items/total/rejected` 口径与首次一致，不重复 `fetch_categories`）；`search` 的三类扫描、翻页、`get_stream` 回查、`resolve_play`/`get_episodes` 之外的列表读都受益；失败不写缓存 |

单测（`src-tauri/tests/s4_gate.rs`，`cargo test --offline --no-default-features --test s4_gate xtream` → **9 passed / 0 failed**）：

- `xtream_get_series_oversize_is_rejected_not_silently_truncated`：8 MiB+1 的 `get_series` → `Parse` 错误且 `code == E_SOURCE_PARSE`、文案含「字节上限」；随后把响应改小，同一实例能正常拿到列表（超限未污染缓存）。
- `xtream_list_cache_serves_search_within_ttl_and_refetches_after_expiry`：首搜 6 次 HTTP（三类各 取分类+取列表），TTL 内再搜/翻页/`get_stream` 仍 6 次；TTL=1ms 睡 10ms 后再搜 → 12 次；`Duration::ZERO` 时两次搜索 12 次。

同一 mock 复跑闸门（`p2-gate-xtream-mock-after.log`，mock 代码未改）：

| 项 | 改进前 | 改进后 |
| --- | --- | --- |
| `search` × 3（kw=长安，675 命中） | 660 / 698 / 685 ms（每次重拉 3 份全量 6 次 HTTP） | **47 / 47 / 47 ms**（TTL 内缓存，0 次 HTTP；余下为 2.7 万条标题过滤的 debug 成本） |
| 整个闸门测试 | 2.84 s | **0.93 s** |
| 其余读数 | live 248ms / get_series 2,325,573 B·99ms / 16 集 / 直链 / 元数据 | 246ms / 2,325,573 B·103ms / 16 集 / 直链 / 元数据（一致） |

未做/留意：缓存按 XtreamSource 实例粒度（vodhub 每源一实例时随源存活）；60 s 内列表变动（新上架片）不即时可见，探活/刷新应重建实例或清缓存；`search` 仍每次全量过滤 2.7 万条（未做倒排索引，release 下可忽略）；真实 Xtream 体量仍待有账号时复核 8 MiB 阈值。
