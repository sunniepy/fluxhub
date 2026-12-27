# 点播 Xtream 服务端差异调查（2026-12-26）

> 结论先行：**本机没有配置任何真实 Xtream 账号**，因此无法直接连真服实测；本轮把「真实 Xtream 面板常见形态 vs 本地 mock / FluxHub 0.6.96 客户端假设」逐项对齐，给出 12 项差异与风险分级，并提供只读体检脚本 `scripts/xtream-server-probe.py`，填入账号即可一键产出真服差异报告。

## 一、账号现状核对

| 检查项 | 结果 |
| --- | --- |
| `plugin_config` 表 | 2 行：`com.fluxhub.source.iptv`（IPTV 源配置）、`com.acme.translate`（翻译配置）；**无 `com.acme.vodhub`** |
| `source` / `source_item` 表 | 0 行 |
| 前端 VodHub 配置 | `VodHub.svelte:519` 默认新源 `baseUrl/username/password` 全空；`864/966` 明确「不内置任何源」 |
| 环境变量 / 工作区凭据文件 | 无 Xtream 地址或账号 |
| 本机监听端口 | 8781（mock 闸门）、8080、7397（代理）、17800（FluxDown MCP）均无 Xtream 真服监听 |

因此本次查的是**协议与客户端容错差异**，不是某个具体账号的实测响应。

## 二、差异矩阵（真实服务端 vs 本地 mock / 客户端）

对照基线：`src-tauri/src/plugins/s4_sources.rs::XtreamSource` + `windows-shell/src/net_transport.rs::WinHttpTransport` + `XTREAM_*` 常量。

> **2026-12-26 下午更新**：表中 **#1–#6 六项高风险已在源码修复并补单测**（见 §六），并补了 **#9 凭据 URL 编码**（见 §七）与 **#7 压缩协商 / #8 直播格式白名单 / #10 BOM 与 `"N/A"`**（见 §八）；矩阵列保留调查时基线（0.6.96 安装版）原貌。外部形态依据 Xtream Codes API 社区文档与 iptv-proxy / IPTVnator / m3u-editor / ProsperoTV / Jellyfin.Xtream / tuliprox 的真实故障案例。
> **2026-12-26 15:5x 再更新**：§八 留下的两个尾巴 **br/zstd 解码器** 与 **`Retry-After` 头** 已在 0.6.96 第 18 次重建补齐（见 §九），#1–#10 全部闭环，仅余真实账号实测。

| # | 差异点 | 真实服务端常见形态 | FluxHub 0.6.96 现状 | 影响 | 分级 |
| --- | --- | --- | --- | --- | --- |
| 1 | 剧集直链扩展名 | 每集带 `container_extension`（mp4/ts/avi 等），或 `/series/{u}/{p}/{series_id}/{season}/{ep}.{ext}` 形态 | `series_url` 固定 `config.series_ext`（默认 `mkv`），**完全不读单集 `container_extension`**；电影侧 `vod_url` 已读 | 非 mkv 剧集全部 404/403，点播打不开 | **高** |
| 2 | `get_series` 体量 | 真实 ~36k 部剧：原始 39.35 MB / gzip 9.36 MB，耗时 8.8–14.5 s（tuliprox #950）；mock 5k 部仅 2.22 MiB | 解压后 >16 MiB 先被 `gunzip_limited` 拒（Network 错误）；8–16 MiB 被 `XTREAM_SERIES_MAX_BYTES=8 MiB` 拒（`E_SOURCE_PARSE`）；`get_live/vod_streams` 无 8 MiB 守卫，只受 16 MiB 限 | 中大号真实源剧集列表直接失败，搜索整类返回错误 | **高** |
| 3 | `episodes` 结构 | 季号 map `{"1":[...],"2":[...]}` 为主，但空剧集可能是 `[]`、`seasons` 可为空、含 `"0"` 季（Specials）、甚至按索引数组返回（ProsperoTV #37、IPTVnator #1770） | `resolve_series` 只接受 object map，非 object 报 `Parse("series_info: no episodes map")`；`season_key.parse::<u32>().unwrap_or(1)` 把 `"0"` 与非数字键全归第 1 季 | 空/异形剧集报解析失败；Specials 混进第一季 | **高** |
| 4 | `direct_source` | 反代/中转面板会填完整直链（有时含凭据或内网地址），也可能全为空串（m3u-editor #65） | 源码中**零处读取** `direct_source`；三类条目一律自拼 `{base}/(live / movie / series)/...` | 提供方只给直链或改写了路径时播放失败 | **高** |
| 5 | 鉴权 `auth` 类型与失败形态 | `auth` 多为 int 1/0，也见字符串；失败可能是 200+`auth:0`、401/403 HTML 挑战、WAF 拦截（IPTVnator #1170）；`status` 有 Active/Expired/Banned/Disabled/IP_BAN 等 | `check_auth` 仅 `auth.as_i64().unwrap_or(1) == 0` 判失败：**字符串 `"0"` 会被当成鉴权通过**；HTTP 4xx/5xx 统一 `Network("HTTP N")`，不区分 401/403/429/5xx | 账号过期/被封却显示「有片单」或只报笼统网络错 | **高** |
| 6 | HTTP 429 / 5xx 限流与慢响应 | nginx `limit_req` 典型 20 r/s（m3u-editor #533 批量拉详情触发 429）；`get_series_info` 可稳定 503（m3u-editor #1939）；网关 60–100 s 返回 504；`Retry-After` 常见 | `json_body*` 见 `status>=400` 直接 `Err(Network)`，**不读 `Retry-After`、不重试、无退避**；`search` 冷搜一次 6 次 HTTP（3 类 × 分类+列表），60 s TTL 内复用 | 撞限流立即失败、用户无「稍后重试」提示；多源/频繁搜索易触发 | **高** |
| 7 | 压缩编码 | 真实源常回 `Content-Encoding: gzip`（39.35 MB → 9.36 MB）；部分 CDN 用 br/zstd | 请求**不发 `Accept-Encoding`**；`WinHttpTransport` 只按 gzip 魔数 `1f 8b` 解压，不支持 br/zstd；raw 读体上限 16 MiB 先于解压 | br/zstd 响应按 UTF-8 lossy 进 JSON 解析失败；非主动 gzip 的源拿不到压缩收益 | **中** |
| 8 | 直播格式白名单 | `user_info.allowed_output_formats` 决定 `ts`/`m3u8`，可能为空数组（crispy-xtream 注释） | `live_url` 固定 `config.live_ext="ts"`，忽略 `allowed_output_formats` | 仅允许 m3u8 的源直播全 403 | **中** |
| 9 | 凭据 URL 编码 | 账号密码含 `& # + % 空格` 等随机字符并不少见 | `api()` / `live_url()` / `vod_url()` / `series_url()` 均把 `username/password` **原样拼进 URL**，未 percent-encode | 特殊字符密码解析出错、鉴权失败或路径错位 | **中** |
| 10 | UTF-8 BOM / `"N/A"` 占位值 | 部分面板返回带 BOM 的 JSON，或在 `genre/releaseDate` 塞 `"N/A"`（ProsperoTV #37、IPTVnator #2188） | `serde_json::from_str` 不接受 BOM（只有 HLS 探测 `looks_like_m3u8` 容忍 BOM）；`jopt/jstr` 不过滤 `"N/A"` | 带 BOM 响应整体解析失败；占位值显示在元数据里 | **中** |
| 11 | 字段类型漂移 | `stream_id` 数字/字符串、`category_id` 字符串/数字、`episode_num` 字符串、`info.genre` 甚至数字、`episode_run_time: null`（iptv-proxy #89/#160、IPTVnator #2188、Jellyfin.Xtream #276） | `jstr` 已统一 String/Number 转字符串，`jopt` 容错缺失/null；`episode_num` 非数字则集号 0 | **已免疫大多数**，仅非数字集号（如 `S01E02`）排序退化为 0 | **低** |
| 12 | 元数据缺失 | `get_vod_info` 的 `info`/`movie_data` 可能整个缺失或字段不全，但不影响播放（IPTVnator #1141） | `parse_meta` 全程 `jopt` + `unwrap_or`，缺字段不影响播放；`episode_count` 依赖 episodes map | **已免疫**；缺失海报/简介时留空，不误判不可播 | **低** |

补记（安全与部署形态）：产品路径 `vodhub_transport()` 写死 `allow_private=false`，逐跳 SSRF 公网校验；若真服是内网自建面板或经内网反代，会被直接拒绝，这是合规底线、不建议放开。

## 三、接入真账号前建议优先补的 5 项（#1–#4 主体已落地，状态见 §六）

1. **剧集/直播直链按服务端字段拼**：剧集取每集 `container_extension`，直播按 `allowed_output_formats` 挑（优先 ts，空则回退配置），并优先采用非空 `direct_source`（仅 http/https 且公网可达）。
2. **放宽 `get_series` 体量守卫**：8 MiB 对真实源明显偏低；改为「流式/分块解析 + 可配置上限（如 32–48 MiB）」，或在超限时给出明确「片单过大」提示而非泛化解析错。
3. **`episodes` 兼容数组 / `"0"` 季 / 空季**，并把季键与 `episode_num` 的非数字值保留原义而非静默归 1/0。
4. **`check_auth` 同时兼容字符串 `"0"/"1"`**，并把 401/403/429/5xx 分开报（429 读 `Retry-After`，5xx 有界退避重试一次）。
5. **URL 凭据 percent-encode**，并在 `WinHttpTransport` 显式协商 `Accept-Encoding: gzip`（若后续要支持 br/zstd 需补解码器）。

## 四、真服一键体检（拿到账号后即可跑）

脚本：`scripts/xtream-server-probe.py`（纯标准库、只读 `player_api.php` 的 9 个 action、不保存凭据与原始响应、报告里 base_url 仅保留 scheme://host:port）。

```bash
XTREAM_BASE="https://your-host:port" XTREAM_USER="账号" XTREAM_PASS="密码" \
  python scripts/xtream-server-probe.py --out docs/ui-audit-0.6.41/verify-0.6.96/xtream-real-probe.json
```

它会输出：鉴权字段类型与 `allowed_output_formats`、三类列表条目数与关键字段类型分布、`container_extension` / `direct_source` 分布、首个剧集的 `episodes` 形态与季键、首个电影的 `get_vod_info` 形态、每个端点的状态码/耗时/压缩/字节数，并按上述矩阵自动标出 `high/medium/low` 风险。

自检结果：对本地 mock（200 live / 300 vod / 150 series）跑通 9/9 端点，风险 0 项，证据 `.workbuddy/tmp/xtream-probe/mock-selfcheck.json`。

> 脚本阈值已随修复同步：`MAX_SERIES_BYTES = 48 MiB`、`MAX_TEXT_BYTES = 56 MiB`（`VODHUB_MAX_TEXT`）；鉴权/401/403/429/5xx、episodes 形态与 direct_source 的风险口径按修复后的客户端行为重写；凭据含特殊字符由 `high / CREDENTIAL_NOT_URLENCODED` 降为 `low / CREDENTIAL_SPECIAL_CHARS`（见 §七）。

## 五、要真正完成「服务端差异实测」还缺什么

请提供真实点播账号的 `base_url` + 用户名 + 密码（可只给一次性/只读测试账号；也可用环境变量临时传入，我不会把明文写入日志或报告）。拿到后即可跑第四节命令，把真实差异从「常见形态清单」收敛成「你这台服务端的确定性结论」，再决定要不要按第三节改代码。

## 六、6 项高风险差异修复落地（2026-12-26 下午，同一 0.6.96 源码）

| # | 差异点 | 修复内容 | 代码位置 | 单测（`s4_gate`） |
| --- | --- | --- | --- | --- |
| 1 | 剧集直链扩展名 | `resolve_series` 每集读 `container_extension`（清洗 `.`/大小写/非法字符），经 `series_url_with_ext` 拼直链，缺省才回落配置 `series_ext`；`vod_url` 同步加扩展名清洗 | `s4_sources.rs` `clean_ext` / `vod_url` / `series_url_with_ext` / `push_episode` | `xtream_resolve_series_accepts_real_world_shapes`（`.mp4` 覆盖默认 `.mkv`） |
| 2 | `get_series` 体量 | `XTREAM_SERIES_MAX_BYTES` **8 → 48 MiB**；vodhub 专用 `WinHttpTransport` 读体上限新增 `VODHUB_MAX_TEXT = 56 MiB`（`vodhub_transport` 与探活 worker 使用；其它爬取入口仍 `CRAWL_MAX_TEXT = 16 MiB`），超限仍明确 `E_SOURCE_PARSE`、不静默截断 | `s4_sources.rs` 常量；`net_transport.rs` `VODHUB_MAX_TEXT` / `WinHttpTransport::new` / `vodhub_transport` / 探活 worker | `xtream_get_series_oversize_is_rejected_not_silently_truncated`（锁定 48 MiB + 超限 Parse + 未污染缓存） |
| 3 | `episodes` 形态 | 兼容季号 map（`"0"` 季保留第 0 季、非数字季键用集内 `season` 兜底）、索引式季数组 `[[...],[...]]`、单集对象数组；缺失/`null`/`[]`/`{}` 返回 `NotFound`（不再报 `no episodes map`）；非数字 `episode_num` 用数组顺序兜底；`parse_meta.episode_count` 同步支持数组 | `s4_sources.rs` `resolve_series` / `push_episode` / `parse_meta` / `parse_u32_value` | `xtream_resolve_series_accepts_real_world_shapes`、`xtream_resolve_series_accepts_indexed_season_arrays` |
| 4 | `direct_source` | 新增 `public_direct_source`：仅接受 `http(s)`、无空白/控制字符且主机非本机/私网/保留地址的直链；直播/电影条目与剧集单集均优先采用，内网/非 http 回退自拼模板（与产品 `allow_private=false` 同尺） | `s4_sources.rs` `url_host` / `is_private_host` / `public_direct_source` / `item_from_stream` / `push_episode` | `xtream_direct_source_prefers_public_direct_and_rejects_private` |
| 5 | 鉴权类型与状态码分类 | `check_auth` 兼容整数 `0`、字符串 `"0"`/`"false"`、布尔 `false`；HTTP **401/403 → `SourceError::Auth`（E_SOURCE_AUTH）**，不再笼统归 Network | `s4_sources.rs` `auth_is_zero` / `check_auth` / `fetch_json` | `xtream_auth_string_zero_and_http_401_403_are_auth_errors` |
| 6 | 429 / 5xx | 429 返回明确限流文案「HTTP 429 请求过于频繁（服务端限流），请稍后重试」且**不重试**；5xx 等 350ms **重试 1 次**，仍失败返回「HTTP N 服务端错误（已重试 1 次）」；其它 4xx 保持 `HTTP N` | `s4_sources.rs` `fetch_json` / `XTREAM_RETRY_BACKOFF_MS` | `xtream_429_is_explicit_rate_limit_without_retry`、`xtream_5xx_retries_once_then_succeeds_or_reports_retried` |

**门禁**：`cargo test --offline --no-default-features --test s4_gate xtream` **16 passed / 0 failed**（原 10 + 新增 6）；`vodhub_gate` **14 / 14**；`windows-shell cargo test` **346 passed**（344 一次过 + 2 个 `translate_online` 既有偶发重跑单过，与本次改动无关）；`npm run check` ✓、`probe:win` **229 / 0**。

**仍未做（本案范围外，留待真服实测后决定）**：直播按 `allowed_output_formats` 选扩展名（#8）、~~凭据 URL 编码（#9）~~ 已于 §七 补齐、UTF-8 BOM / `"N/A"`（#10）、显式 `Accept-Encoding` 协商与 br/zstd 解码（#7）、`Retry-After` 头读取（`HttpResponse` 契约无 headers，本轮未改）。

## 七、#9 凭据 URL 编码补齐（2026-12-26 13:0x，同一 0.6.96 源码）

| 项 | 内容 |
| --- | --- |
| 原因 | 账号/密码含 `& # + % / 空格 @ ?` 或非 ASCII 时，原样拼进 query 会被 `&`/`#` 截断、拼进路径段会被 `/` 错位，表现为鉴权失败或直链 404 |
| 改动 | `s4_sources.rs` 新增 `pct_encode`（RFC 3986：`A-Za-z0-9-._~` 保留，其余按 UTF-8 字节编成大写 `%XX`）；`api()` 的 `username/password` query 与 `live_url` / `vod_url` / `series_url_with_ext` 的路径段统一编码；`vod_url` 扩展名清洗与 `direct_source` 优先级不变 |
| 覆盖面 | 列表请求（三类 categories/streams）、`get_vod_info` / `get_series_info`、三类直链与剧集单集直链（含首次播放与二次解析），已核对 crate 内无其它自建 Xtream 凭据 URL 的位置 |
| 单测 | `s4_gate::xtream_credentials_are_percent_encoded_in_api_and_stream_urls`：账号 `user&x=1`、密码 `p@ss w/rd+#%&中文` → query 与三类直链均为编码结果，列表实际请求命中编码后的 URL，`series_entry_url` 同步编码；`s4_gate xtream` **17 / 17**，`vodhub_gate` **14 / 14**，`s4_gate` 全量 29 passed / 7 failed（仍为既有的 Windows quickjs TVBox 平台失败） |
| 体检脚本 | 查询串本就走 `urlencode`；`CREDENTIAL_SPECIAL_CHARS` 口径改为 `low`（客户端已编码，仅提示个别面板不解码路径段 `%XX` 的残余风险） |
| 体检复跑 | ① 常规 mock（`gate / gate-pass`，200 live / 300 vod / 150 series）：**9/9 端点 200，风险 0 项**；② 特殊字符凭据 mock（`u&x=1` / `p@ss w/rd+#%&中文`）：**9/9 端点 200、`auth` 返回 `Active`**，仅 1 条 `low / CREDENTIAL_SPECIAL_CHARS` 提示。证据 `.workbuddy/tmp/xtream-probe/mock-selfcheck.json` 与 `mock-selfcheck-special-cred.json` |

~~**仍未做**：直播按 `allowed_output_formats` 选扩展名（#8）、UTF-8 BOM / `"N/A"`（#10）、显式 `Accept-Encoding` 协商（#7）~~ 已于 §八 补齐；仍余：br/zstd 解码器、`Retry-After` 头读取（`HttpResponse` 契约无 headers）；凭据编码后若个别面板不 %XX 解码路径段，需真账号实测确认。

## 八、直播与解析容错补齐（#8 / #10 / #7，2026-12-26 13:1x，同一 0.6.96 源码）

| 项 | 差异 | 修复内容 | 代码位置 | 单测 / 证据 |
| --- | --- | --- | --- | --- |
| #8 | 直播格式白名单 | 新增 `account_info_url()` / `parse_allowed_formats()` / `choose_live_ext()` / `ensure_account_info()`：首次直播列表前拉一次账号信息（`player_api.php` 无 action），读 `user_info.allowed_output_formats`（接受字符串数组或单字符串，去空白/前导点/小写，只认 `ts`/`m3u8`）；**`ts` 优先，其次 `m3u8`，空数组/缺字段/仅未知格式回退配置 `live_ext`**；`live_url()` 改用解析结果；账号信息每源只尝试 1 次，失败/auth=0/非 JSON 均静默回退配置，不阻断列表；公网 `direct_source` 仍最优先 | `s4_sources.rs` 结构体新增 `account_info_checked` / `live_ext_resolved`，`list()` 直播分支调用 | `xtream_live_ext_follows_allowed_output_formats`、`xtream_allowed_formats_failure_falls_back_and_account_info_is_cached` |
| #10 | UTF-8 BOM / `"N/A"` | 新增 `parse_json_body()`：剥离 UTF-8 BOM 与前导空白后再 `serde_json::from_str`；去 BOM 后为空给 `Parse("empty body")`；`jopt()` 把 `"N/A"`（忽略大小写与空白）当缺失，`jstr` 不动（关键标识字段不受影响）；海报/EPG 索引/genre/year/plot 均不再吃占位值 | `s4_sources.rs` `parse_json_body` / `fetch_json` / `is_placeholder` / `jopt` | `xtream_tolerates_utf8_bom_and_n_a_placeholders` |
| #7 | 压缩协商（轻量版；**第 18 次重建已补齐 br/zstd 解码，见 §九**） | `WinHttpTransport::fetch` 在调用方未自带时补 `Accept-Encoding: gzip, br, zstd`；`decode_body(raw, content_encoding, max)`：魔数优先（gzip `1f 8b` / zstd `28 B5 2F FD`）→ 头 `br` → 头 `zstd` → 其余原样；`decode_text_bytes()` 保留（只看魔数 gzip/zstd）；解压库 `brotli-decompressor` 6 + `ruzstd` 0.9（纯 Rust，无 C 依赖），三种解压输出同守 `max` 上限 | `net_transport.rs` `fetch` / `decode_body` / `decode_text_bytes` / `ZSTD_MAGIC` | `decode_text_bytes_handles_gzip_zstd_and_passes_plain`、`decode_body_reads_content_encoding_for_brotli_and_limits`（windows-shell） |

**门禁**：`s4_gate xtream` **20 / 20**（原 17 + 新增 3）；`s4_gate` 全量 **32 passed / 7 failed**（仍为既有 Windows quickjs TVBox 平台失败）；`vodhub_gate` **14 / 14**；`windows-shell cargo test` **347 passed**（346 一次过 + `fluxdown::real_hls_download_with_local_ffmpeg_completes` 既有偶发单跑通过；含新增 `decode_text_bytes` 1 条）；`npm run check` ✓；`probe:win` **229 / 0**；`probe:pet` **18 / 18**。

**体检脚本同步**：请求头与客户端一致显式 `Accept-Encoding: gzip`；`ALLOWED_FORMATS` 拆为 `LIVE_M3U8_ONLY(low)`（已兼容，客户端切 `.m3u8`）/ `ALLOWED_FORMATS_EMPTY(low)`（回退配置）/ `ALLOWED_FORMATS(high)`（列表不含 ts/m3u8）；`UTF8_BOM` 降为 `low`（客户端已剥离）；`COMPRESSED_UNSUPPORTED` 改为 `medium` 并注明客户端已只要 gzip（zstd 明确报错、br 仍解析失败）。
**mock 自检（6 组，全部 9/9 端点 200）**：常规 0 风险；特殊字符凭据 `low/CREDENTIAL_SPECIAL_CHARS`；`allowed=["m3u8"]` `low/LIVE_M3U8_ONLY`；`allowed=[]` `low/ALLOWED_FORMATS_EMPTY`；`allowed=["rtmp"]` `high/ALLOWED_FORMATS`；auth 响应带 BOM `low/UTF8_BOM`。证据 `.workbuddy/tmp/xtream-probe/mock-selfcheck*.json`。

**仍余（未做）**：真账号实测。br/zstd 解码器与 `Retry-After` 已在 0.6.96 第 18 次重建补齐 → 见 §九。

## 九、补课：br/zstd 解码 + `Retry-After` 限流冷却（2026-12-26 15:4x–16:0x，同版本 0.6.96 第 18 次重建）

### 9.1 改动

| 项 | §八 轻量版 | 补齐后 | 位置 | 单测 |
| --- | --- | --- | --- | --- |
| #7 br/zstd 解码 | `Accept-Encoding: gzip`；zstd 魔数明确报错、br 落入 JSON 解析失败 | `Accept-Encoding: gzip, br, zstd`；`decode_body(raw, content_encoding, max)`：① 魔数优先（gzip `1f 8b` → gunzip；zstd `28 B5 2F FD` → ruzstd）② 头 `br` → brotli 解压（brotli 无魔数，只能看头）③ 头 `zstd` 但无魔数 → 也交 zstd 解给明确错误 ④ 其余原样（含错标 gzip 但未压缩）；三种解压输出同守上限（56 MiB 传输上限 / 调用方 max），解压炸弹在 `take(max+1)` 处截断报「解压后超过 N MiB 上限」；`decode_text_bytes` 保留为只看魔数的版本 | `windows-shell/Cargo.toml`（`brotli-decompressor = "6"`、`ruzstd = "0.9"`，纯 Rust 无 C 依赖）；`windows-shell/src/net_transport.rs` `brotli_limited` / `unzstd_limited` / `decode_body` | `decode_text_bytes_handles_gzip_zstd_and_passes_plain`（zstd 夹具真解、坏帧仍明确报 zstd 错、gzip/zstd 超限均拒）、`decode_body_reads_content_encoding_for_brotli_and_limits`（br 头大小写/多 token、无头不乱猜、魔数优先于头、坏 br 明确报错、超限拒） |
| #6 `Retry-After` | 429 只回「请稍后重试」、不读头；5xx 一律 350 ms 后重试 1 次 | ① `seam::source::HttpResponse` 增 `headers: Vec<(String, String)>` + `header(name)`（大小写无关）+ `with_header()`；`WinHttpTransport::fetch` 用 `WINHTTP_QUERY_CUSTOM` 读 `Retry-After` / `Content-Encoding`，随 `HttpResponse` 交给内核（`request_once_cancellable` 返回 `RawResp{status, location, retry_after, content_encoding, body}`，旧 `request_once` 仍回三元组，其它入口零改动）；② `s4_sources::parse_retry_after(value, now)`：delta-seconds（`"30"`）或 HTTP-date IMF-fixdate（`"Wed, 21 Oct 2015 07:28:00 GMT"`，`days_from_civil` 换 Unix 秒），**封顶 600 秒**，过期 date → 0，解析不了 → None；③ 429 带 `Retry-After` → 文案「请 N 秒后重试」+ 写同 host 冷却表（`retry_gate` 全局 `Mutex<HashMap<host, Instant>>`，`url_host` 取 `host[:port]`）；冷却期内同一 host 任何 `fetch_json` 直接失败「请 N 秒后重试」、**不发网络请求**，到点自动放行；④ 5xx 带 `Retry-After` 且 >2 秒 → 跳过 350 ms 那次重试，直接写冷却并报「HTTP 503 服务端错误（限流/过载），请 N 秒后重试」；≤2 秒或无头仍按原口径重试 1 次 | `src-tauri/src/seam/source.rs`；`windows-shell/src/net_transport.rs` `query_header` / `RawResp` / `fetch`；`src-tauri/src/plugins/s4_sources.rs` `parse_retry_after` / `parse_http_date` / `days_from_civil` / `retry_gate*` / `rate_limit_message` / `fetch_json` | `xtream_retry_after_parses_seconds_and_http_date`、`xtream_429_retry_after_cools_down_host_and_blocks_followup_requests`、`xtream_5xx_with_long_retry_after_skips_retry_and_short_one_still_retries`（s4_gate） |

**口径说明**
- 冷却按 `host[:port]` 记在进程内（`OnceLock<Mutex<HashMap<…>>>`），不持久化：重启应用即清空；上限 600 s 防异常值把源锁死。
- 既有测试桩不关心头时可传空表（`HttpResponse::ok` 即空表）；`s4_gate` 桩新增 `with_header(url, k, v)`；`source_probe_dedup` 两处字面量补 `headers: Vec::new()`。
- `Retry-After` 只影响点播源取 JSON 的 `fetch_json` 路径（Xtream / LibreTV 共用），播放直链本身（由播放器直连）不受影响。

### 9.2 体检脚本同步
- `scripts/xtream-server-probe.py`：`br` / `zstd` 由 medium `COMPRESSED_UNSUPPORTED` 改为 low `COMPRESSED_ALT_ENCODING`（客户端已支持；探测脚本不引第三方解压库，跳过体积检查）；`compress` / `deflate` 仍 medium `COMPRESSED_UNSUPPORTED`（不在客户端协商范围）；429 提示改写为「带 Retry-After 报请 N 秒后重试并冷却该源」，5xx 提示补「带 Retry-After 且 >2 秒跳过重试直接冷却」。
- mock 自检（`.workbuddy/tmp/xtream-probe/mock_probe_j7.py` → `mock-selfcheck-j7.json`）：auth 正常、`get_live_streams` gzip 正常解压 1 条、`get_vod_streams` brotli → low `COMPRESSED_ALT_ENCODING`、`get_series` 429 + `Retry-After: 15` → high `HTTP_ERROR_429`（提示含冷却语义）。

### 9.3 门禁
- `s4_gate xtream` **23 / 23**（原 20 + 新 3）；`s4_gate` 全量 **35 passed / 7 failed**（7 条仍为既有 Windows quickjs TVBox 平台失败）；`vodhub_gate` **27 / 27**、`source_probe_dedup` **14 / 14**；
- `windows-shell cargo test --offline -- --test-threads=1` **356 passed / 0 failed / 14 ignored**（含新增 `decode_body_*` 1 条、改写 `decode_text_bytes_*` 1 条）；
- `npm run check` ✓（782.33 kB / gzip 245.83）；`probe:win` **230 / 0**；`probe:pet` **24 / 0**；`probe:playlist` ALL PASS。

### 9.4 仍未做
- 真实 Xtream 账号实测（体检脚本 + 实机点播 / 搜索 / 播放）；#1–#10 至此全部闭环。
