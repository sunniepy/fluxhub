# FluxHub 点播 Xtream 容错补丁上线清单（已按最终代码打包上线，2026-12-26）

> 前提：真实 Xtream 账号体检暂不可跑（本机无账号），最终交付基于「源码 + 本地 mock 证据 + 真机安装启动核对」。
> 本文档初版为 13:10 源码态清单；13:20 起按「最终你定」补齐直播相关三项（#8/#10/#7）并完成 **0.6.96 第 13 次同版本重建与安装**，状态如下。
> **2026-12-26 16:0x 更新**：原「仍未做」的 **br/zstd 解码器** 与 **`Retry-After` 头** 已在 **0.6.96 第 18 次同版本重建** 补齐并覆盖安装（§七）；
> §一–§六 记录的是第 13 次包（13:17）的时点状态，**最终上线以 §七 的 18 次包哈希与门禁为准**。

## 一、本次上线内容（已打包，MSI 13:17 构建）

| 文件 | 改动 | 差异 | 证据 |
| --- | --- | --- | --- |
| `src-tauri/src/plugins/s4_sources.rs` | 剧集按单集 `container_extension` 拼链；`XTREAM_SERIES_MAX_BYTES` 8 → 48 MiB；`episodes` 兼容季号 map/索引季数组/单集数组；公网 `direct_source` 优先；鉴权兼容字符串/布尔 + 401/403→`E_SOURCE_AUTH`；429 明确文案不重试、5xx 重试 1 次；`pct_encode` 凭据编码；`allowed_output_formats` 选直播扩展名；剥离 UTF-8 BOM 与 `"N/A"` 占位过滤 | #1 #2 #3 #4 #5 #6 #9 #8 #10 | `s4_gate xtream` 20/20 |
| `windows-shell/src/net_transport.rs` | `VODHUB_MAX_TEXT = 56 MiB`（vodhub 传输/探活 worker）；`Accept-Encoding: gzip` 默认协商；`decode_text_bytes` 解 gzip、zstd 魔数明确报错 | #2 #7 | `windows-shell` 347 passed + 1 既有偶发单跑过 |
| `src-tauri/tests/s4_gate.rs` | 新增 10 条 Xtream 用例（含 3 条直播/BOM）；缓存计数口径改「6 + 账号信息 1」 | #1–#10 | 同上 |
| `scripts/xtream-server-probe.py` | 阈值与风险口径同步（48/56 MiB、状态码、episodes、direct_source、凭据、`ALLOWED_FORMATS*`、BOM、压缩）；请求头同款 `Accept-Encoding: gzip` | 体检工具 | mock 自检 6 组 9/9 |
| 文档 | 差异报告 §六/§七/§八；变更说明 §十六/§十七；本清单 | — | — |

**仍未做（随本次上线带走）**：仅剩 **真实账号实测**；br/zstd 解码器与 `Retry-After` 已在 0.6.96 第 18 次重建补齐（见 §七）。

## 二、上线前门禁（全部通过）

- [x] `cargo test --offline --no-default-features --test s4_gate xtream`：**20 / 20**
- [x] `vodhub_gate`：**14 / 14**；`s4_gate` 全量：**32 passed / 7 failed**（7 个 TVBox 用例为 Windows 上 quickjs 既有平台失败）
- [x] `windows-shell cargo test`：**347 passed**（含新增 `decode_text_bytes_*`；`fluxdown::real_hls_download_with_local_ffmpeg_completes` 既有一过性失败，单跑通过）
- [x] `npm run check` ✓；`probe:win` **229 / 0**；`probe:pet` **18 / 18**；`probe:playlist` ALL PASS
- [x] 体检脚本 mock 自检 6 组（全部 9/9 端点 200）：常规 0 风险；特殊字符凭据 `low/CREDENTIAL_SPECIAL_CHARS`；`allowed=["m3u8"]` `low/LIVE_M3U8_ONLY`；`allowed=[]` `low/ALLOWED_FORMATS_EMPTY`；`allowed=["rtmp"]` `high/ALLOWED_FORMATS`；BOM auth `low/UTF8_BOM`
- [x] 重建：`release.ps1 -Version 0.6.96 -Bump none -SkipInstall` → `release-report.json` at `2026-12-26T13:17:40+08:00`、MSI **101.94 MiB**、`failed = 0`
- [x] 覆盖安装：`user-install.ps1 -Msi …` 全 PASS，exe 文件版本 **0.6.96**
- [x] 启动核对：桌面快捷方式启动，主窗 PID 39328 + 桌宠 PID 41148，`boot.log` `setup ready`、桌宠 `app.launch` 问候完成；`127.0.0.1:9222` 无监听、`HKCU\Environment` 无调试变量
- [x] 产物哈希（终版，以此为准）
  - MSI：`B89D63763D7C6D77834A785190E85DCDA34B25941731821BDF7E3F7AFC8E421F`
  - `fluxhub.exe`：`E62871E23A8A45D29C16C5AE0D6BD7781E35C02518E58D84F5FDCE13D5D34344`
  - `fluxhub-pet.exe`：`00194F4DC7C4301E6B2FDE4DC3D7FB42110A66F892BF679D1D8EAA14DA6BEEC8`

## 三、上线后冒烟（无真账号能做的部分）

- [x] 启动链路正常（主窗 + 桌宠，日志无异常）；点播页无源时为空态（无内置源，行为未改）
- [ ] 非 Xtream 源回归（IPTV / M3U、LibreTV 列表/搜索/播放）——本轮只动 `XtreamSource` 与 vodhub 读体上限（放宽）/ 文本请求头（加 gzip），其它入口逻辑不变
- [ ] 搜索 / 翻页 / 切源无未捕获前端异常；`boot.log` 无新增 WARN/ERROR
- 说明：本地 mock **不能**做产品端到端冒烟——产品 `allow_private=false` 会拒绝 `127.0.0.1` 源（合规底线不改）
- 拿到真实账号后第一步：`XTREAM_BASE=... XTREAM_USER=... XTREAM_PASS=... python scripts/xtream-server-probe.py --out docs/ui-audit-0.6.41/verify-0.6.96/xtream-real-probe.json`，按 §四 对照处置

## 四、已知缺口（随本次上线带走，写入发布说明）

| 项 | 影响 | 现状 / 缓解 | 出现时处置 |
| --- | --- | --- | --- |
| 真服未实测 | 所有真服形态为静态推断 + 本地 mock 验证 | 无真实账号 | 首轮真实源观察 + 体检脚本兜底 |
| br/zstd 压缩 | ~~只协商 gzip；zstd 明确报错，br 仍会解析失败~~ → **已补齐（§七）** | `Accept-Encoding: gzip, br, zstd`；`decode_body` 按魔数解 gzip/zstd、按 `Content-Encoding` 解 br（纯 Rust，同守 56 MiB 上限） | 无需处置 |
| `Retry-After` | ~~429 文案明确但不读头~~ → **已补齐（§七）** | `HttpResponse.headers` 带 `Retry-After`；429/带长 `Retry-After` 的 5xx 报「请 N 秒后重试」并对同 host 冷却（≤600 s，冷却期内不发请求） | 无需处置 |
| 凭据编码残余 | 个别面板不解码路径段 `%XX` → 直链 404（鉴权正常） | 已 percent-encode | 真账号实测确认 |
| 直播白名单边界 | `allowed_output_formats` 仅未知格式/缺字段时回退配置 `live_ext` | 已实现 ts → m3u8 → 配置 回退 | 体检脚本 `ALLOWED_FORMATS(high)` 可提前发现 |

## 五、回滚

- 数据兼容：本次无 DB schema、无配置字段、无前端协议变更，回滚无数据迁移
- 备份：上一版（12:23 构建，`59AB2BCF75A66C1C…`）与新包同为 0.6.96；回滚步骤：关闭主窗（=退出应用含桌宠）→ `user-install.ps1 -Uninstall` → 用旧包重新 `user-install.ps1 -Msi <旧包>` → 启动核对主窗 + 桌宠
- 注意：同版本号直接覆盖装旧包可能被 MSI 判定已安装而跳过，回滚务必先卸载

## 六、放行判定与归档

- 结论：**可上线**（无 P0/P1 已知缺陷；§二全绿，§三启动链路通过，剩余回归项为可选人工抽检）
- 归档：`release-report.json`（13:17:40）、`user-install-report.json`、安装日志 `.workbuddy/tmp/install-2026-12-26-petp2h.log`、三产物 SHA256（见 §二）、`change-note` §十六/§十七、差异报告 §六/§七/§八、本清单
- 发布说明口径：Xtream 兼容修复 #1–#10（**含 br/zstd 解码、Retry-After 限流冷却**，见 §七）+ 已知缺口（仅真服未实测）+ 真服未实测声明

## 七、第 18 次同版本重建补课：br/zstd 解码 + `Retry-After` 限流冷却（2026-12-26 15:4x–16:0x，最终上线包）

> 触发：用户「br/zstd 和 Retry-After 随上线清单一起补上」→ 把 §一「仍未做」的两项补齐并重打、覆盖安装。

### 7.1 改了什么

| 项 | 改动 | 位置 | 单测 / 证据 |
| --- | --- | --- | --- |
| #7 br/zstd 解码 | 默认请求头 `Accept-Encoding: gzip` → `gzip, br, zstd`；新增 `decode_body(raw, content_encoding, max)`：① 魔数优先（gzip `1f 8b` / zstd `28 B5 2F FD`）② `Content-Encoding: br` → brotli 解压（brotli 无魔数，只能看头）③ 头 `zstd` → zstd 解压 ④ 其余原样；依赖 `brotli-decompressor = "6"` + `ruzstd = "0.9"`（纯 Rust，无 C 依赖，不引入编译器负担）；三种解压输出同守上限（传输 56 MiB / 调用方 max），解压炸弹在 `take(max+1)` 截断报「解压后超过 N MiB 上限」 | `windows-shell/Cargo.toml`、`windows-shell/src/net_transport.rs` | `decode_text_bytes_handles_gzip_zstd_and_passes_plain`、`decode_body_reads_content_encoding_for_brotli_and_limits`（windows-shell，夹具为固定压缩字节常量） |
| #6 `Retry-After` | `seam::source::HttpResponse` 增 `headers: Vec<(String, String)>` + `header(name)`（大小写无关）+ `with_header()`；`WinHttpTransport::fetch` 用 `WINHTTP_QUERY_CUSTOM` 读 `Retry-After` / `Content-Encoding` 并随 `HttpResponse` 带出（`request_once_cancellable` 返回 `RawResp`，旧 `request_once` 保持三元组、其它入口零改动）；`s4_sources::parse_retry_after`：delta-seconds 或 HTTP-date（IMF-fixdate，`days_from_civil`）→ 秒数，封顶 600 s；429 带 `Retry-After` → 文案「请 N 秒后重试」+ 写同 host 冷却表（进程内 `Mutex<HashMap<host[:port], Instant>>`，冷却期内直接失败不发请求，到点自动放行）；5xx 带 `Retry-After` 且 >2 s → 跳过 350 ms 的即刻重试、直接冷却并报等待秒数，≤2 s 或无头仍重试 1 次 | `src-tauri/src/seam/source.rs`、`windows-shell/src/net_transport.rs`、`src-tauri/src/plugins/s4_sources.rs` | `xtream_retry_after_parses_seconds_and_http_date`、`xtream_429_retry_after_cools_down_host_and_blocks_followup_requests`、`xtream_5xx_with_long_retry_after_skips_retry_and_short_one_still_retries`（s4_gate） |
| 体检脚本 | `br`/`zstd` 降为 low `COMPRESSED_ALT_ENCODING`（客户端已支持；脚本不引第三方解压库、跳过体积检查）；`compress`/`deflate` 仍 medium `COMPRESSED_UNSUPPORTED`；429/5xx 提示补 Retry-After 行为 | `scripts/xtream-server-probe.py` | mock 自检 `.workbuddy/tmp/xtream-probe/mock-selfcheck-j7.json`（brotli → low；429+`Retry-After: 15` → high 且提示含冷却） |

### 7.2 门禁（全绿）

- [x] `s4_gate xtream`：**23 / 23**（原 20 + 新 3）
- [x] `s4_gate` 全量：**35 passed / 7 failed**（7 条仍为既有 Windows quickjs TVBox 平台失败，非本轮引入）
- [x] `vodhub_gate` **27 / 27**、`source_probe_dedup` **14 / 14**（`HttpResponse` 加字段后桩全同步）
- [x] `windows-shell cargo test --offline -- --test-threads=1`：**356 passed / 0 failed / 14 ignored**（含新增 `decode_body_*`、改写 `decode_text_bytes_*`）
- [x] `npm run check` ✓（782.33 kB / gzip 245.83）；`probe:win` **230 / 0**；`probe:pet` **24 / 0**；`probe:playlist` ALL PASS
- [x] 体检脚本 mock 自检（`mock_probe_j7.py`）：auth 正常、gzip 列表 1 条正常、brotli → low `COMPRESSED_ALT_ENCODING`、429+`Retry-After: 15` → high `HTTP_ERROR_429`（提示含冷却）

### 7.3 第 18 次同版本重建 + 覆盖安装

- [x] 构建：`release.ps1 -Version 0.6.96 -Bump none -SkipInstall` → `EXIT=0`（3m47s），`release-report.json`、probe:win 230/0、probe:playlist ALL PASS、pet 页 85 KiB、`fluxhub-pet.exe` 24,974 KiB、`failed` 0
- [x] 覆盖安装：`user-install.ps1 -Msi …` 全 PASS（`EXIT=0`；`staged/installed exe == MSI payload sha256 E865CD2CA4C6F65B…`；0.6.96）
- [x] 启动核对（桌面快捷方式）：`fluxhub` PID **49156** + `fluxhub-pet` PID **54976**；`127.0.0.1:9222` 无监听；`boot.log` 0 WARN/ERROR、`window setup ready`；`pet.json` 保留用户选定 `voiceTone=child / skin=classic / accessory=none / walk=false / x=1545 y=549`；问候 `voice start tag=app.launch rate=1.06 pitch=1.58 tone=child`
- [x] 产物哈希（**最终上线包，以此为准**）
  - MSI `FluxHub_0.6.96_x64_en-US.msi` 107,085,824 B（102.12 MiB），SHA-256 `1B4305FCC57F5F2B40E063824A79380E3FE5F8BD3940EEB7F42F5A26833F333F`
  - 安装 `fluxhub.exe` 31,107,000 B，SHA-256 `E865CD2CA4C6F65B005C26C2F9F45D23DBF358691975909455DAE44D2317A4C1`
  - 安装 `fluxhub-pet.exe` 25,573,456 B，SHA-256 `5F624D31F5736BFDF41B736E9234845A7ACF3186D8ECBF4A9C22B1D8F4276C6B`

### 7.4 仍需（唯一未做项）

- [ ] **真实 Xtream 账号实测**（本机无账号）：拿到后 `XTREAM_BASE=… XTREAM_USER=… XTREAM_PASS=… python scripts/xtream-server-probe.py --out docs/ui-audit-0.6.41/verify-0.6.96/xtream-real-probe.json` 并按 §九（差异报告）对照；#1–#10 至此全部闭环。
- 差异矩阵 `docs/vod-xtream-server-diff-2026-12-26.xlsx` 是调查时（13:0x 基线）的快照，未随 §九/§七 重生成；#6 / #7 的最终状态以差异报告 §九 与本清单 §七 为准。
- 可选人工抽检：非 Xtream 源回归、搜索/翻页/切源无未捕获异常（本轮只动 `net_transport` 解码与 `s4_sources` 取 JSON 的状态码/头处理，其它入口逻辑未变）。
