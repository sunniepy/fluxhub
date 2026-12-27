# 带鉴权的源：请求头从列表到 mpv 的改动方案（2026-12-13）

导入一条 `#EXTVLCOPT:http-referrer=…` 的源，现在必然 403。不是 mpv 不支持，
是**头在四段路上被逐段丢干净了**，而且每一段各有各的丢法。

先给结论：**缝层不用新造概念**。`PlayTarget.headers` 早就在（`seam/source.rs:175`），
`source_item.headers` 列也早在（V1 schema），`SourceItemRow.headers` 已经在读写。
缺的是中间四段的接线，以及最末端「把头发给 mpv」这一步从来没写过。

---

## 1. 头在哪一段丢的

| # | 位置 | 现状 | 后果 |
| --- | --- | --- | --- |
| 1 | `plugins/core_m3u.rs:182` | `line.starts_with('#') → continue`，注释写着「#EXTVLCOPT / #KODIPROP 等忽略」 | UA / Referer / Cookie / stream_headers 全丢 |
| 2 | `plugins/core_m3u.rs:190` | URL 原样入条目 | `http://…|User-Agent=…&Referer=…` 这种管道后缀被整串送给 mpv，ffmpeg 不认，直接 400 |
| 3 | `seam/mod.rs:48` | `SourceItem` 只有 7 个字段，无 headers | 解析出来也无处安放 |
| 4 | `shell/playlist.rs:70` | `to_json` 只给 index/id/title/url/group/logo | 到了前端就彻底没有头的信息 |
| 5 | `shell/webview.rs:240` | `play_open` 只读 `path` / `title` / `embedded` | 前端即使有头也传不下去 |
| 6 | `seam/play.rs:109` | `EngineCmd::Load { url, start_ms }` | 缝里没有 `PlayTarget.headers` 的落点，起播命令先天不能带头 |
| 7 | `shell/s2d/mpv.rs` + `engine.rs:572` | 全仓零处设置 `http-header-fields` | mpv 永远用默认 UA 裸请求 |

第 7 条要单独强调：**mpv 侧连一行代码都没写过**。前面几段接好而这一段不补，
现象会是「解析对了、日志里也有头、播出来还是 403」，最难查。

已就绪、不用动的部分：

- `kernel/storage.rs` V1 schema：`source(headers)`、`source_item(headers)`、
  `download_task(headers)` 三列都在；
- `SourceItemRow.headers: Option<String>` 已存在，`put_source_item`（:262）与
  `source_items`（:293）都已读写；
- `seam::PlayTarget { url, headers, engine }` 已存在，`PlayTarget::direct()` 只是没填 headers；
- `seam::download::DownloadRequest.headers` 已存在，`plugins/s5_downloads.rs:100`
  已把它拼成 `curl -H`。

结论：**不需要数据库迁移**，不需要新增表，不需要新缝。

---

## 2. 目标链路

```
m3u 文本
  │  #EXTVLCOPT / #EXTHTTP / #KODIPROP / |K=V&K=V
  ▼
parse_playlist ──▶ SourceItem { url, headers: Vec<(String,String)>, … }
  │                        │
  │                        ├─▶ to_json ──▶ 前端 item.headers ──▶ play_open { headers }
  │                        │                                          │
  │                        │                                          ├─ 内置：player_window::open(.., headers)
  │                        │                                          │        └─ EngineCmd::Load { headers }
  │                        │                                          └─ 外置：play_sample(url, headers)
  │                        │
  │                        └─▶ put_source_items ──▶ source_item.headers (JSON 文本)
  ▼
shell/s2d/engine.rs: set_http_headers() ──▶ mpv http-header-fields ──▶ loadfile
```

---

## 3. 数据形状：只加一个字段

```rust
pub struct SourceItem {
    // …既有 7 个字段不动…
    /// 播放/下载该条目时要带的请求头（Referer / User-Agent / Cookie / 自定义）。
    /// 空 vec = 裸请求。**不是** Option：None 与「空」没有第二层语义。
    pub headers: Vec<(String, String)>,
}
```

三个理由：

1. **同形**。`HttpRequest.headers`、`DownloadRequest.headers`、`PlayTarget.headers`
   全是 `Vec<(String, String)>`。第四处换表示法，只会多一套转换。
2. **下载链免费复用**：`s5_downloads` 已经把 `Vec<(String,String)>` 拼成 `curl -H`，
   带鉴权的源「能播就能下」不需要再写一遍。
3. **落库是一行 `serde_json::to_string`**，与 `source_item.headers TEXT` 对上。

配套加 `impl Default for SourceItem`，然后**所有字面量统一用 `..SourceItem::default()` 收口**：

```rust
SourceItem { id, kind, title, url, group: None, logo: None, need_resolve: false,
             ..SourceItem::default() }
```

现在全仓有 17 处 `SourceItem { … }` 字面量（源码 9 + 测试 8）。加了 spread 之后，
以后再加字段不用再逐个改——这是这次付出的唯一摩擦，顺手把它一次性买断。

### 3.1 规范化（一个 `normalize_headers` 函数，解析侧调用一次）

| 规则 | 原因 |
| --- | --- |
| 头名 trim，比较用 `eq_ignore_ascii_case`，输出保留首次出现的大小写 | `referer` / `Referer` 混用很常见 |
| 同名后写覆盖先写（保序） | `#EXTVLCOPT` 与 `|Referer=` 同时存在时，后者更贴近 URL，应优先 |
| 值 trim 两端空白；空值丢弃 | `http-user-agent=` 这种空指令在列表里不少 |
| 含 `\r` / `\n` 的值**丢弃并 warning** | 头注入；这类列表本身就是坏数据 |
| 含 `,` 的值**丢弃并 warning**（`User-Agent` 例外见 5.3） | mpv 的字段列表用逗号分隔，无法转义 |
| 单条条目头数 ≤ 8、总长 ≤ 4 KiB | 防 `EXTINF` 里塞 100 KB 把 mpv 参数撑爆 |

---

## 4. 解析：四种写法都得认

中国 IPTV 列表里实际出现过的写法（按频率排）：

| 写法 | 例 | 备注 |
| --- | --- | --- |
| `#EXTVLCOPT:http-user-agent=` | `#EXTVLCOPT:http-user-agent=Mozilla/5.0 …` | 最常见，某些 CDN 只认特定 UA |
| `#EXTVLCOPT:http-referrer=` | `#EXTVLCOPT:http-referrer=http://www.cctv.com/` | 防盗链，写 `http-referer` 的也有 |
| URL 管道后缀 | `http://h/live.m3u8\|User-Agent=VLC/3.0&Referer=http://x/` | Kodi/ffmpeg 风格；**不剥离就必挂** |
| `#EXTHTTP:{"Cookie":"…"}` | JSON 对象 | DIYP / TVBox 系列表 |
| `#KODIPROP:inputstream.adaptive.stream_headers=` | `K=V&K2=V2` | Kodi 系；`manifest_headers` 同理 |
| `#EXTVLCOPT:http-cookie=` / `http-header-fields=` | 少数 | `http-header-fields` 值本身就是 `K: V,K2: V2` |

### 4.1 `core_m3u.rs` 的结构改动

`PendingExtinf` 加一个字段，与 title/tvg_id/logo/group 同生命周期：

```rust
struct PendingExtinf {
    title: String,
    tvg_id: Option<String>,
    logo: Option<String>,
    group: Option<String>,
    headers: Vec<(String, String)>,   // ← 新增
}
```

解析分支（替换现在那行 `continue`）：

```rust
} else if let Some(body) = line.strip_prefix("#EXTVLCOPT:") {
    absorb_vlcopt(body, pending.as_mut(), &mut out.warnings);
} else if let Some(body) = line.strip_prefix("#EXTHTTP:") {
    absorb_exthttp(body, pending.as_mut(), &mut out.warnings);   // JSON 对象
} else if let Some(body) = line.strip_prefix("#KODIPROP:") {
    absorb_kodiprop(body, pending.as_mut(), &mut out.warnings);
} else if line.starts_with('#') {
    continue;  // 其余注释仍忽略
}
```

URL 落条目时先剥管道：

```rust
let (url, inline) = split_pipe_headers(line);
let mut headers = pending.headers;          // take，不 clone
headers.extend(inline);
let headers = normalize_headers(headers, &mut out.warnings);
```

`absorb_vlcopt` 的键映射：

| VLC 键 | → 头 |
| --- | --- |
| `http-user-agent` | `User-Agent` |
| `http-referrer` / `http-referer` | `Referer` |
| `http-cookie` | `Cookie` |
| `http-header-fields` | 值按 `K: V,K2: V2` 再拆一层 |
| 其它 `http-xxx` | `Xxx`（去前缀，首字母大写），未知也照收 |
| 非 `http-` 前缀（`network-caching` 等） | 忽略（不是头） |

### 4.2 作用域：只对「下一条」生效

`#EXTVLCOPT` 在 VLC 里是 per-item 的。实现上就是挂在 `PendingExtinf` 上、
落条目时 `take()`。

一个必须说清的边界：**`#EXTVLCOPT` 写在 URL 之后**（少数列表这么写）时，
会归到下一条而不是当前条。VLC 的实际行为也是「对下一条生效」，
所以这不是妥协，是照抄语义——但要在 `warnings` 里留一句，否则用户会以为没生效。

「粘住」的写法（一次性写在文件头给全部条目）不支持，也不建议支持：
头里常有 per-channel 的 Cookie，全量套用会把 A 频道的凭据发给 B 频道。

### 4.3 管道后缀：严格判定，宁可不认

```rust
/// `http://h/a.m3u8|User-Agent=X&Referer=Y` → (url, [("User-Agent", X), …])
/// 判定：最后一个 `|` 之后，必须能被 `K=V`（`&` 分隔）完整吃完，且每个 K 非空、无空格。
/// 任何一条不满足 → 整串原样返回，headers 为空。
fn split_pipe_headers(raw: &str) -> (String, Vec<(String, String)>)
```

严格判定的理由：签名的 m3u8 URL 里确实会有 `|`（少见但存在），
宽松切分会把一个能播的源切坏。宁可少认一种写法，不能把好源弄坏。

---

## 5. 播放注入：本次最关键的一段

### 5.1 缝

```rust
EngineCmd::Load {
    url: String,
    start_ms: i64,
    headers: Vec<(String, String)>,   // ← 新增
}
```

`PlayerSession::open_channel(&SourceItem)` 天然拿到 `item.headers`，
`core_mpv::to_engine_cmd` 直接透传，无需额外管道。

### 5.2 `s2d/engine.rs` 新增

```rust
/// 设置本次请求要带的头。**每次 Load 都必须调用**——包括空列表。
///
/// 空列表也要设成 ""，这不是洁癖：`http-header-fields` 是 mpv 的全局属性，
/// 上一条的 Cookie 会一直挂在那里。切到公开源时把 A 站的凭据发给 B 站，
/// 既是串味也是凭据外泄。唯一可靠的做法是「每次加载前无条件重写」。
pub fn set_http_headers(&mut self, headers: &[(String, String)]) -> Result<(), EngineError> {
    let joined = headers.iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join(",");
    self.mpv.set_property_string("http-header-fields", &joined)
}
```

`playback.rs` 的 Load 分支（顺序不能反）：

```rust
EngineCmd::Load { url, start_ms, headers } => {
    self.engine.set_http_headers(headers)?;   // ① 先设
    self.engine.clear_frame()?;               // ② 再清黑
    self.engine.loadfile_now(url)?;           // ③ 最后 loadfile
    …
}
```

**顺序理由**：`http-header-fields` 只对之后的 `loadfile` 生效。反过来的话，
mpv 会用默认 UA/无 Referer 先发一次请求——某些源会直接 403 并把失败缓存住，
现象是「改了代码还是 403」，比一开始就没改更难查。

### 5.3 User-Agent 的两条路（需真机确认，代码里都留）

mpv 有独立的 `user-agent` 属性，`http-header-fields` 里的 `User-Agent`
在不同 mpv 版本上行为不一致（有的版本被 `--user-agent` 覆盖，有的版本生效）。

方案：

- **主路径**：全部头（含 UA）都走 `http-header-fields`；
- **兜底**：`set_http_headers` 内部对 `User-Agent` 额外走一次
  `set_property_string("user-agent", v)`；首次覆盖前用
  `get_property("user-agent")` 记下原值，空列表时恢复原值。
  这样即使 mpv 只在 `user-agent` 上认账，也不会有「设过就永远改不回来」的残留。

真机验收判据：`mpv --msg-level=http=v` 或抓包，确认请求里的 UA 是列表里那个，
且切到公开源后 Referer 消失。**这一条不写在测试里就不算完成**——
UA 是否生效无法从单元测试推断。

### 5.4 只对网络源注入

`file://` / 本地路径 / `rtsp://` / `udp://` 一律不注入 HTTP 头：

```rust
fn should_send_headers(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://")
}
```

RTSP 的鉴权走 `rtsp://user:pass@host`，把 HTTP 头塞过去只会让 mpv 报参数错误。

---

## 6. 持久化

- **零迁移**：`source_item.headers TEXT` 已在 V1。
- 格式：JSON `[["Referer","http://…"],["Cookie","…"]]`；空 → `NULL`
  （空串与 NULL 在 SQL 里语义不同，统一写 NULL 省一层判断）。
- 读侧容错：`serde_json::from_str` 失败 → 当空 + `elog!`，**不 panic**。
  老库里可能有手工写入的 `K: V` 行式文本，读不出来就是裸请求，能播不能播一目了然。
- **顺带修一个既有性能问题**：现在只有单条 `put_source_item`，
  一次导入 5000 条 = 5000 次独立事务（WAL 下每次一次 fsync），导入会卡几秒。
  新增 `put_source_items(&[SourceItemRow])`，外层 `BEGIN/COMMIT` 包一次。
  这不是本需求的必需品，但改到这里了不修就是明知故犯。

### 6.1 明文风险（写清楚，本期不解决）

Cookie / token 落在 SQLite 明文里。本期只做三件事：
① UI 只显示头名，值一律打码；② 头不进任何 `elog!`；③ `source_item.headers`
不进导出/分享路径。加密存储（钥匙串 / SQLCipher）是另一个议题，不夹带。

---

## 7. 前端（三处）

1. `shell/playlist.rs::to_json`：每个 item 加 `"headers": [["K","V"], …]`，
   空数组时也输出（前端少一层 `?? []`）。
2. `PlaylistImport.svelte::play()`：
   `bridge.sendCommand('play_open', { path, title, embedded, headers: item.headers })`。
3. 列表行加一个锁形角标（有头才显示），hover 列出**头名**（不显示值）。
   用户第一次遇到「这条为什么能播」时有据可查，也解释了为什么同组其它条播不了。

---

## 8. 触点清单

| 文件 | 改什么 | 量级 |
| --- | --- | --- |
| `seam/mod.rs` | `SourceItem.headers` + `impl Default` | ~20 行 |
| `plugins/core_m3u.rs` | 3 个 absorb + `split_pipe_headers` + `normalize_headers` | ~160 行（含单测） |
| `shell/playlist.rs` | `to_json` 加字段 | 5 行 |
| `seam/play.rs` | `Load` 加字段 | 3 行 |
| `shell/s2d/engine.rs` | `set_http_headers` | ~30 行 |
| `shell/s2d/playback.rs` | Load 分支三行 | 5 行 |
| `shell/player_window.rs` | `open(.., headers)` | 5 行 |
| `shell/webview.rs` | `play_open` 读 `headers`；`play_sample(url, headers)` | ~10 行 |
| `plugins/core_mpv.rs` | `PlayCmd::Load` 加字段 + 透传 | ~12 行 |
| `plugins/player.rs` | `open_channel` 透传 `item.headers` | 3 行 |
| `kernel/storage.rs` | `put_source_items` 批量事务 | ~30 行 |
| 17 处 `SourceItem { … }` 字面量 | 加 `..SourceItem::default()` | 17 行 |
| 前端 3 个文件 | 类型 / 传参 / 角标 | ~40 行 |

`PlayCmd::Load(String, i64)` 是元组变体，改成结构体会动 4 处测试断言
（`core_mpv.rs:567/584/600/615`）。建议**保持元组**，加第三项
`PlayCmd::Load(String, i64, Vec<(String, String)>)`——改动面最小，
且 `player.rs:190` 只有一处调用。

---

## 9. 风险

| 风险 | 处置 |
| --- | --- |
| 17 处字面量编译失败 | 好事：编译器逐个点名，机械加 spread，一次买断 |
| 串头（A 站 Cookie → B 站） | 每次 Load 无条件重设（含空串），并写一条回归用例 |
| mpv 不认 `http-header-fields` 里的 UA | 双路兜底（5.3）+ 真机抓包验收 |
| 值含逗号 | 丢弃 + warning，**不静默改写值**（改写出的 UA 更假） |
| 管道后缀误切合法 URL | 严格判定（4.3），不满足就不切 |
| 明文凭据落库 | UI 打码 + 不进日志 + 不导出；加密另立项 |
| 文本契约门禁 | `host_contract_gate` / `s6_gate` / `s9_gate` 不按字段名做文本匹配，不受影响；`s4_gate` 等编译期字面量随 17 处一起修 |

---

## 10. 分步落地（每步可独立验收）

| 步 | 内容 | 验收 |
| --- | --- | --- |
| P1 | 解析 + 落库 + JSON（播放还不生效） | 单测覆盖 6 种写法 + 管道严格判定；`m3u_import` 返回里能看到 headers；前端见锁形角标 |
| P2 | 播放注入（`play_open` → mpv 属性） | 找一条防盗链源：改前 403，改后出画；抓包确认 Referer 到场 |
| P3 | 串头回归 + 外置播放路径 | 带播完切公开源，抓包确认无 Referer / 无 Cookie |
| P4 | UA 兜底 + 批量入库 | 重启后仍带头发请求；5000 条导入耗时下降 |

P1 与 P2 之间是「数据对了但还不生效」的中间态，这是有意的：
解析错和注入错必须能分开定位，否则 403 一条现象要同时怀疑两边。
