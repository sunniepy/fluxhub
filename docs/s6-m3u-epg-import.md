# M3U ↔ EPG 导入链路（2026-12-13）

这一轮把「M3U 能导入」和「EPG 能导入」之间的断点补上了。原来两边各自能跑，
但**从没被接起来**：列表里的 `tvg-id` 与 XMLTV 的 `channel id` 没有一处代码去做匹配，
EPG 视图只能把节目单里的频道全量摊开。

## 1. 原来的四个真断点

| 位置 | 现状（改前） | 后果 |
| --- | --- | --- |
| `#EXTGRP:分组` | 整行被当注释跳过 | 中文列表极常见的分组写法全部丢 → 界面一片「未分组」 |
| `#EXTM3U url-tvg="…"` | 整行被当注释跳过 | 列表自带的节目单地址被丢弃，用户不知道 EPG 去哪拿 |
| `tvg-name` | 不解析 | 行尾标题为空时用 URL 当标题，列表里一列 `http://…` |
| `epg_import` | 只接受粘贴的 XML 文本 | 真实 EPG 源基本都是 `.xml.gz`，等于要求用户先手动解压 |
| `EpgData::channel_id_for` | **全仓零调用** | M3U 与 EPG 永不匹配 |

## 2. 现在的链路

```
列表文件 ──m3u_import──▶ parse_playlist ──▶ items(id=tvg-id|hash) + epgUrl
                                              │
                                              ├─▶ 前端 lastPlaylist（会话级）
                                              │        │
                                              │        └──epg_match──▶ channel_id_for
                                              │                          │ tvg-id 直查
                                              │                          │ 名称归一兜底
节目单文件 ─epg_import_path─▶ 解压/判编码 ─▶ EpgData ──▶ 去重 ─▶ SQLite + 内存投影
   (.xml/.xml.gz)                                  │
                                                   └──epg_query──▶ 网格（可按列表过滤）
```

### 2.1 M3U 侧（`plugins/core_m3u.rs`）

- `parse_playlist(text) -> ParsedM3u { items, epg_url, warnings }`，`parse_m3u` 保留为薄封装。
- `#EXTGRP` 两种用法都认：挂在 `#EXTINF` 之后（对该条生效），或独立出现（粘住到下一个 `#EXTGRP`）。
  同一行既有 `group-title` 又有 `#EXTGRP` 且不一致时，以 `group-title` 为准**并给出警告**。
- 标题为空时先回退 `tvg-name`，再退 URL。
- `url-tvg` / `x-tvg-url`（逗号分隔多地址时取第一个非空）→ `Playlist.epg_url` → JSON `epgUrl`。

### 2.2 EPG 侧

- `shell/epg_import.rs`：读盘 → gzip（按魔数 `1f 8b` 判，不看扩展名）→ 复用 `playlist::decode`
  的编码判定（UTF-8 / BOM / GBK→iconv）→ 校验 `<tv` 根元素 → 交给 `EpgData::import`。
  压缩态上限 32 MiB，解压后上限 256 MiB（防压缩炸弹）。
- `epg_import` 与新增 `epg_import_path` 共用 `commit_epg`：去重 → 落库 → 换内存投影，
  两条通路不会出现「内存条数与库里不一致」。
- 文本层修复：XML 实体（`&amp;` `&lt;` `&quot;` `&#39;` `&#x4E2D;`）解码、CDATA 不再二次解码、
  属性支持单引号、脏时区（`+08`、`+`）不再 panic。

### 2.3 接缝（新增命令 `epg_match`）

入参 `{ items: [{ id, title }] }`（`m3u_import` 的结果直接喂），
返回 `{ matched: [{ id, title, channel_id, channel_name }], unmatched, channels_total }`。

匹配规则就是内核既有的 `EpgData::channel_id_for`：`tvg-id` 直查优先，否则按
去空白/小写的频道名兜底。匹配不到**不算错误**——大量列表的 `tvg-id` 本来就是空的。

前端 EPG 视图据此提供「仅列表内频道」开关：勾上只显示列表匹配到的频道，
并显示「列表 N 条 → 匹配到 M 个节目单频道」。

## 3. 验证

- `cargo test`：777 通过 / 0 失败（新增 M3U 4 条、EPG 文本层 4 条、文件导入 6 条、命令级 2 条）。
- 命令级测试走的是 `dispatch_shared(HostShell::LinuxWebKit, …)`，与真实 WebKit 壳同一条分发表，
  覆盖「gz 文件 → 入库 → epg_query 查得回」「拖拽 base64 → 入库」「路径不存在 → 报读不到」。
- `npm run check`：tsc + vite 通过，产物 311.45 kB。

## 4. 仍未做

- **不自动下载 `epgUrl`**：宿主没有通用 HTTP 拉取通路，目前只把地址显示出来，让用户下载后
  「从文件导入」。要做需要给宿主加一条带超时/大小上限的抓取命令。
- `#EXTVLCOPT:http-user-agent=` / `#KODIPROP` 未保留：`SourceItem` 没有请求头字段，
  需要鉴权的源目前仍不能播（属于播放链，不在导入链）。
- EPG 网格仍只解析时间/标题，没有「回看地址」关联。
