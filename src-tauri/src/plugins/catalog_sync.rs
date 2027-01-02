//! Relay 目录增量同步（R85）：把中枢 v2.22 的 `/api/v1/catalog?since=` 真消费起来。
//!
//! 背景：R68 起客户端只吃 `/sub/catalog.json` 的 `{items:[]}` 全量。中枢早就提供了
//! 增量出口（`/api/v1/catalog?since=<rev>`，带 `full` / `reset` / `up_to_date` /
//! `changed` / `deleted`），R84 又给它加了字段级明细 `changes[].fields`。客户端不消费，
//! 这两层能力就等于没做——每次 refresh 都整包重拉，中枢一变就全量回传。
//!
//! 本模块只做四件事，全是纯函数：
//! 1. [`delta_url`]：由订阅源 URL 派生增量入口（`/sub/catalog.json` → `/api/v1/catalog`）；
//! 2. [`parse_delta`]：把 v1 响应解析成 [`Delta`]（**认不出就返回 `None`**）；
//! 3. [`patch`]：把增量打到本地快照上（全量替换 / 逐条打补丁 / 原样不动）；
//! 4. [`items`] / [`hints`]：把快照还原成 refresh 认识的两样东西。
//!
//! 三条口径：
//! - **增量是优化，全量是保底**：派生失败、中枢不认识这个协议、解析不出形状、网络错，
//!   一律退回全量路径，绝不让增量成为新的失败点。
//! - **`up_to_date` 不等于「什么都没有」**：它意味着「本地快照仍然有效」，要拿快照
//!   重建条目，而不是回一个空清单（那会让整台设备突然没频道）。
//! - **`fields` 为空 = 明细不可知**（中枢 R84 定的口径），不是「没变」。这里原样透传，
//!   不替中枢解释。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::seam::{SourceItem, SourceKind};

use super::source_iptv::parse_catalog_entry;

/// 中枢目录协议标识。认不出这个值就说明对面不是 v1 出口（老版本中枢、反代改过响应、
/// 或者压根不是 Relay），此时必须回退全量，而不是硬按 v1 解释。
pub const PROTOCOL: &str = "relay.catalog.v1";

/// 快照行数上限：超过就当「没有快照」处理（回退全量重打）。
///
/// **20000 是按中枢的上限倒推出来的**（R88）：中枢 `QUERY_HARD_CAP = 5000` 条目，
/// `RELAY_SUB_MAX_LINKS_PER_CHANNEL` 默认 3，最坏 5 000 × 3 = 15 000 行。取 20 000 留余量。
///
/// R87 之前这里是 6000，理由写的是「覆盖中枢默认的 5000 条还留了余量」——**单位混了**：
/// 中枢的 5000 是**条目数**，这里的上限是**行数**，一条目带 3 条线路就是 3 行。
/// 6000 的真实含义是「2000 个带备线的频道」，一份 3000 频道的目录就会撞上，
/// 撞上之后的降级是**每次刷新都整包重拉**——增量等于关掉了，而且没有任何提示。
///
/// 设上限仍然必要：快照是**加速器**，不是数据源；一份异常巨大的目录不该拖垮每次刷新。
pub const SNAPSHOT_MAX_LINES: usize = 20_000;

/// 由订阅源 URL 派生增量入口的**基地址**（不含 `since`）。
///
/// 只认 `/sub/catalog.json` 这一种形态（客户端配 Relay 源就是它，R68 定的）。
/// 其它形态（用户自己拼的地址、反代成别的路径）一律 `None` → 走全量：
/// **不猜**比猜错强，猜错会让「拉不到频道」变成一个更难查的问题。
///
/// 保留 scheme / host / 路径前缀 / 原有 query（`key=` 必须带过去），只把末端
/// `sub/catalog.json` 换成 `api/v1/catalog`。
pub fn base_url(src_url: &str) -> Option<String> {
    let s = src_url.trim();
    let (scheme, rest) = s.split_once("://")?;
    // fragment 对请求无意义，直接丢；query 要留（订阅 key 在里面）。
    let no_frag = rest.split('#').next().unwrap_or(rest);
    let (path, query) = match no_frag.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (no_frag, None),
    };
    let lower = path.to_ascii_lowercase();
    let prefix_len = lower.strip_suffix("/sub/catalog.json")?.len();
    // 用原串的字节长度切，保住用户的反代前缀（`/relay/sub/catalog.json` → `/relay/api/v1/catalog`）。
    let prefix = &path[..prefix_len];
    let mut out = format!("{scheme}://{prefix}/api/v1/catalog");
    let parts: Vec<&str> = query
        .map(|q| q.split('&').filter(|x| !x.is_empty()).collect())
        .unwrap_or_default();
    if !parts.is_empty() {
        out.push('?');
        out.push_str(&parts.join("&"));
    }
    Some(out)
}

/// 由订阅源 URL 派生带 `since` 的增量入口。
pub fn delta_url(src_url: &str, since: i64) -> Option<String> {
    let base = base_url(src_url)?;
    let mut parts: Vec<String> = match base.split_once('?') {
        Some((_, q)) => q
            .split('&')
            .filter(|x| !x.is_empty())
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    };
    // 同名的旧 `since` 去掉，避免拼出 `since=3&since=9`——服务端按第一个取值，
    // 那就会一直卡在旧版本上，症状是「增量永远回 up_to_date」。
    parts.retain(|p| !p.starts_with("since="));
    parts.push(format!("since={since}"));
    let head = base.split('?').next().unwrap_or(base.as_str()).to_string();
    Some(format!("{head}?{}", parts.join("&")))
}

/// 一份增量响应。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Delta {
    pub rev: i64,
    /// 中枢回了整包（首次同步，或 `since` 落进日志缺口）。
    pub full: bool,
    /// 缺口回退：`full` 的强化形态，客户端必须**整包替换**而不是合并。
    pub reset: bool,
    /// 本地快照已是最新。
    pub up_to_date: bool,
    /// 本响应里的条目：`id` → 该条目的全部线路（主地址在前，备线按中枢顺序）。
    pub entries: Vec<(String, Vec<SourceItem>)>,
    pub deleted: Vec<String>,
    /// `(id, status)`：本响应给出的探活结论，`status` 原样（`ok` / `pending` / `bad`）。
    ///
    /// 与 [`Delta::entries`] 分开存，是因为 `status` 不进 `SourceItem`（客户端状态机
    /// 按 URL 哈希维护 0/1/2/3，混进中枢三态会污染它），但快照必须留一份。
    pub status: Vec<(String, String)>,
    /// `(id, op, fields)`：中枢说「改了哪几项」。
    pub fields: Vec<FieldNote>,
}

/// 中枢对一条变更的字段级说明。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldNote {
    pub id: String,
    pub op: String,
    /// 空 = 明细不可知（中枢口径：delete / 新增 / 老库升级后的首变），**不是没变**。
    pub fields: Vec<String>,
}

/// 解析 v1 响应。形状不认识就 `None`（调用方据此回退全量）。
pub fn parse_delta(text: &str) -> Option<Delta> {
    let v: Value = serde_json::from_str(text).ok()?;
    // 协议标识是第一道闸：不是 v1 就别硬解释，否则会把 `/sub/catalog.json`
    // 的 `{items:[]}` 读成「0 条变更」，静默清空整份清单。
    if v.get("protocol").and_then(Value::as_str) != Some(PROTOCOL) {
        return None;
    }
    let rev = v.get("rev").and_then(Value::as_i64).unwrap_or(0);
    let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    let mut d = Delta {
        rev,
        full: flag("full"),
        reset: flag("reset"),
        up_to_date: flag("up_to_date"),
        ..Default::default()
    };
    let arr_key = if d.full { "index" } else { "changed" };
    if let Some(arr) = v.get(arr_key).and_then(Value::as_array) {
        for e in arr {
            let lines = parse_catalog_entry(e);
            let Some(first) = lines.first() else { continue };
            let id = first.id.clone();
            if let Some(st) = e
                .get("status")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                d.status.push((id.clone(), st.to_string()));
            }
            d.entries.push((id, lines));
        }
    }
    if let Some(arr) = v.get("deleted").and_then(Value::as_array) {
        for x in arr {
            if let Some(s) = x.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                d.deleted.push(s.to_string());
            }
        }
    }
    if let Some(arr) = v.get("changes").and_then(Value::as_array) {
        for e in arr {
            let id = e
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let Some(id) = id else { continue };
            let op = e
                .get("op")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let fields = e
                .get("fields")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            d.fields.push(FieldNote {
                id: id.to_string(),
                op,
                fields,
            });
        }
    }
    Some(d)
}

/// 本地目录快照：**增量合并的基底**。
///
/// 存进 `SourceConfig`，所以只保留重建 `SourceItem` 必需的最小字段。行序 = 中枢给的
/// 顺序（`channel_order` 直接吃它，列表顺序因此与中枢一致）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSnapshot {
    /// 已同步到的中枢版本号。0 = 没有快照（首次），此时只能走全量。
    #[serde(default)]
    pub rev: i64,
    /// 上次成功同步的增量入口（含 `key` 与 `since` 之前的 query）。
    ///
    /// 用来判断「源被换过了」：换了中枢/换了 key，旧 rev 与旧快照都无意义，
    /// 必须重新全量——否则会拿着 A 中枢的 rev 去问 B，得到一个 `reset` 或一串错变更。
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub lines: Vec<SnapLine>,
}

/// 一条线路（快照行）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapLine {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub logo: String,
    pub url: String,
    /// `SourceKind::as_str()` 的取值（`live` / `vod`），存字符串是为了 round-trip 不丢。
    #[serde(default)]
    pub kind: String,
    /// 中枢上次给的探活结论（`ok` / `pending` / `bad`；空 = 中枢没意见）。
    ///
    /// 存进快照是因为增量响应里 `changed` 只带变过的条目，没变的那些状态必须从快照里取——
    /// 否则一次增量之后所有未变线路的 `relay_bad` 诊断会集体消失，看起来像「中枢突然
    /// 对一切都改主意了」。
    #[serde(default)]
    pub status: String,
}

/// 一次打补丁的结果（给 refresh 报告与日志用）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PatchReport {
    /// 打完补丁后快照里的行数。
    pub lines: usize,
    /// `upsert` 过的条目数（含新增）。
    pub upserted: usize,
    pub deleted: usize,
    /// 中枢给的字段级说明，原样透传。
    pub fields: Vec<FieldNote>,
    /// 是否整包替换（`full` / `reset`）。
    pub replaced: bool,
    /// 快照超限，整份被丢弃、这次补丁没有生效（R88）。调用方必须改走全量。
    pub overflow: bool,
    /// 这次补丁之后**真的离开了清单**的线路地址（R89）。
    ///
    /// 收两处：`deleted` 里整组移除的；`upsert` 里旧组有、新组没有的（中枢把某条备线撤了）。
    /// 只报「打完补丁仍然不在清单里」的地址——同一份响应里把 A 的旧地址转给 B，
    /// 那个地址还在，不该报「你的收藏失效了」。
    ///
    /// 用途很具体：收藏与最近播放按 `url` 存，中枢下线一条线路后它们就指向死链。
    /// 报告给了这条线索，界面才能说「这次下线 M 条，其中 2 个在你的收藏里」，
    /// 而不是让用户点开收藏、播不出来、再自己猜是不是订阅源坏了。
    ///
    /// **只提示，不自动清理**：源抖动也会导致下线，自动删收藏等于替用户做不可逆的决定。
    pub removed: Vec<String>,
}

/// 把增量打到快照上。
///
/// 三种情形：
/// - `full` / `reset`：整包替换。**`reset` 不能当「部分更新」处理**——它的语义正是
///   「你的 rev 已经在我的日志缺口里，旧快照不可信」，照合并处理会留下已下架的频道。
/// - `up_to_date`：什么都不改，只对 rev（保持与中枢同版本）。
/// - 增量：`changed` 逐条就地替换（**保位置**，不能让改过的频道跳到列表末尾），
///   `deleted` 整组移除。
pub fn patch(snap: &mut CatalogSnapshot, d: &Delta) -> PatchReport {
    let mut rep = PatchReport {
        fields: d.fields.clone(),
        ..Default::default()
    };
    // 超限只对**增量**有意义（R88）：`full` / `reset` 是整包替换，旧快照有多大都不影响结果。
    // 早期版本在 `full` 之前就判超限并 `return`，等于把「中枢让你整包重来」也一起拒了——
    // 调用方只能再去拉一次全量接口，白跑一趟。
    if !(d.full || d.reset) && snap.lines.len() > SNAPSHOT_MAX_LINES {
        // 快照已经超限：整份不可信。
        //
        // **不能接着把这次增量并进去**（R88）。旧实现是清空之后继续走下面的增量分支，
        // 结果是快照变成「只剩本次变更的那几条」；`sync_catalog` 再拿它当全量清单返回，
        // `refresh` 就把"这几条"当成本次刷出来的全部频道——用户看到的是频道成片消失，
        // 而且没有任何报错。清空后立刻返回，把「这次补丁没生效」如实告诉调用方。
        snap.lines.clear();
        snap.rev = 0;
        rep.overflow = true;
        rep.lines = 0;
        return rep;
    }
    if d.full || d.reset {
        snap.lines.clear();
        for (_, lines) in &d.entries {
            for it in lines {
                snap.lines.push(to_line(it));
            }
            rep.upserted += 1;
        }
        rep.replaced = true;
    } else if !d.up_to_date {
        for (id, lines) in &d.entries {
            // 就地替换：先记下旧组首个位置，删掉旧组，再把新组插回原位。
            // R89：删之前留一份旧地址，用来算「换完之后哪条线路不见了」。
            let old: Vec<String> = snap
                .lines
                .iter()
                .filter(|l| &l.id == id)
                .map(|l| l.url.clone())
                .collect();
            let at = remove_group(snap, id);
            let mut fresh: Vec<SnapLine> = lines.iter().map(to_line).collect();
            for u in &old {
                if !fresh.iter().any(|l| &l.url == u) {
                    rep.removed.push(u.clone());
                }
            }
            match at {
                Some(pos) if pos <= snap.lines.len() => {
                    let tail = snap.lines.split_off(pos);
                    snap.lines.append(&mut fresh);
                    snap.lines.extend(tail);
                }
                _ => snap.lines.append(&mut fresh),
            }
            rep.upserted += 1;
        }
        for id in &d.deleted {
            // R89：整组下线，先把地址留下再删。
            let gone: Vec<String> = snap
                .lines
                .iter()
                .filter(|l| &l.id == id)
                .map(|l| l.url.clone())
                .collect();
            if remove_group(snap, id).is_some() {
                rep.deleted += 1;
                rep.removed.extend(gone);
            }
        }
    }
    // R89：只报「补丁打完仍然不在清单里」的地址。
    // 同一份响应里把 A 的旧地址转给 B 的情形真实存在（换源后同一条地址换了归属），
    // 那个地址还在清单里、还能播，报「你的收藏失效了」就是假警报。
    if !rep.removed.is_empty() {
        let alive: std::collections::HashSet<&str> =
            snap.lines.iter().map(|l| l.url.as_str()).collect();
        rep.removed.retain(|u| !alive.contains(u.as_str()));
        rep.removed.sort();
        rep.removed.dedup();
    }
    // 状态在结构落定之后统一写：整包与新插的组都能挂上，且不参与「保位置」的计算。
    for (id, st) in &d.status {
        remember_status(snap, id, st);
    }
    if d.rev > 0 {
        snap.rev = d.rev;
    }
    rep.lines = snap.lines.len();
    rep
}

/// 移除某 `id` 的全部线路，返回它原来的首个位置（没有则 `None`）。
fn remove_group(snap: &mut CatalogSnapshot, id: &str) -> Option<usize> {
    let pos = snap.lines.iter().position(|l| l.id == id)?;
    snap.lines.retain(|l| l.id != id);
    Some(pos)
}

fn to_line(it: &SourceItem) -> SnapLine {
    SnapLine {
        id: it.id.clone(),
        title: it.title.clone(),
        group: it.group.clone().unwrap_or_default(),
        logo: it.logo.clone().unwrap_or_default(),
        url: it.url.clone(),
        kind: it.kind.as_str().to_string(),
        // 状态由 `remember_status` 单独写入：解析层拿不到它，也不想让 `SourceItem` 多带字段。
        status: String::new(),
    }
}

/// 把中枢的 `status` 写进快照对应条目（同 `id` 的全部线路共用一份结论）。
///
/// 单独一步，是因为 `status` 不进 `SourceItem`（客户端的状态机是按 URL 哈希维护的
/// 0/1/2/3，把中枢的三态混进去会污染它），但快照要留一份给下次增量用。
pub fn remember_status(snap: &mut CatalogSnapshot, id: &str, status: &str) {
    for l in snap.lines.iter_mut().filter(|l| l.id == id) {
        l.status = status.to_string();
    }
}

/// 快照 → `SourceItem`（refresh 的输入）。
pub fn items(snap: &CatalogSnapshot) -> Vec<SourceItem> {
    snap.lines
        .iter()
        .map(|l| SourceItem {
            id: l.id.clone(),
            kind: if l.kind == "vod" {
                SourceKind::Vod
            } else {
                SourceKind::Live
            },
            title: l.title.clone(),
            url: l.url.clone(),
            group: if l.group.is_empty() {
                None
            } else {
                Some(l.group.clone())
            },
            logo: if l.logo.is_empty() {
                None
            } else {
                Some(l.logo.clone())
            },
            need_resolve: false,
        })
        .collect()
}

/// 快照 → 中枢探活结论（`id` → rank：ok=0 / pending=1 / bad=2）。
///
/// 与 `parse_catalog_hints` 同一套映射与同一条「未知不插入」纪律：缺失即「中枢没意见」，
/// 绝不默认成 ok。同 `id` 多线路取首个非空值（中枢按频道给结论，组内本来就该一致）。
pub fn hints(snap: &CatalogSnapshot) -> HashMap<String, u8> {
    let mut out: HashMap<String, u8> = HashMap::new();
    for l in &snap.lines {
        if l.status.is_empty() || out.contains_key(&l.id) {
            continue;
        }
        let rank = match l.status.as_str() {
            "ok" => 0,
            "pending" => 1,
            "bad" => 2,
            _ => continue,
        };
        out.insert(l.id.clone(), rank);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v1(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn delta_url_swaps_only_the_tail_and_keeps_the_key() {
        let got = delta_url("http://127.0.0.1:8787/sub/catalog.json?key=abc", 3).unwrap();
        assert_eq!(got, "http://127.0.0.1:8787/api/v1/catalog?key=abc&since=3");
    }

    #[test]
    fn delta_url_keeps_a_proxy_prefix() {
        let got = delta_url("https://box.example/relay/sub/catalog.json?key=abc", 9).unwrap();
        assert_eq!(got, "https://box.example/relay/api/v1/catalog?key=abc&since=9");
    }

    #[test]
    fn delta_url_replaces_a_stale_since_instead_of_appending() {
        // 拼出 `since=3&since=9` 会让服务端按第一个取值，症状是「增量永远 up_to_date」。
        let got = delta_url("http://h:1/sub/catalog.json?key=k&since=3", 9).unwrap();
        assert_eq!(got, "http://h:1/api/v1/catalog?key=k&since=9");
    }

    #[test]
    fn delta_url_refuses_unknown_shapes() {
        assert!(delta_url("http://h:1/sub/m3u?key=k", 1).is_none());
        assert!(delta_url("http://h:1/list.m3u", 1).is_none());
        assert!(delta_url("not a url", 1).is_none());
    }

    #[test]
    fn parse_delta_rejects_non_v1() {
        // `/sub/catalog.json` 的 `{items:[]}` 若被当成增量，会读成「0 条变更」→ 静默清空。
        assert!(parse_delta(r#"{"items":[]}"#).is_none());
        assert!(parse_delta("not json").is_none());
    }

    #[test]
    fn parse_delta_reads_full_index() {
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":7,"full":true,"reset":false,"count":2,
                "index":[{"id":"rh:A|G","title":"A","group":"G","logo":"l","url":"u1",
                          "alt_urls":["u2"],"hint_kind":"live","status":"ok"},
                         {"id":"rh:B|G","title":"B","group":"G","url":"u3","hint_kind":"vod"}],
                "changes":[]}"#,
        )
        .unwrap();
        assert_eq!(d.rev, 7);
        assert!(d.full);
        assert_eq!(d.entries.len(), 2);
        assert_eq!(d.entries[0].1.len(), 2, "alt_urls 展开成同 id 两条线路");
        assert_eq!(d.entries[0].1[1].url, "u2");
        assert_eq!(d.entries[1].1[0].kind, SourceKind::Vod);
    }

    #[test]
    fn parse_delta_reads_field_notes() {
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":8,"full":false,"since":7,
                "changed":[{"id":"rh:A|G","title":"A","group":"G","url":"u1","hint_kind":"live"}],
                "deleted":["rh:Z|G"],
                "changes":[{"rev":8,"id":"rh:A|G","op":"upsert","fields":["status"]},
                           {"rev":8,"id":"rh:Z|G","op":"delete","fields":[]}]}"#,
        )
        .unwrap();
        assert!(!d.full);
        assert_eq!(d.deleted, vec!["rh:Z|G".to_string()]);
        assert_eq!(d.fields.len(), 2);
        assert_eq!(d.fields[0].fields, vec!["status".to_string()]);
        assert!(d.fields[1].fields.is_empty(), "delete 无明细，原样透传");
    }

    #[test]
    fn full_replaces_and_delta_keeps_position() {
        let mut snap = CatalogSnapshot::default();
        let full = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":1,"full":true,
                "index":[{"id":"a","title":"A","url":"u1","hint_kind":"live"},
                         {"id":"b","title":"B","url":"u2","hint_kind":"live"},
                         {"id":"c","title":"C","url":"u3","hint_kind":"live"}]}"#,
        )
        .unwrap();
        patch(&mut snap, &full);
        assert_eq!(snap.lines.len(), 3);
        assert_eq!(snap.rev, 1);

        // 改 b 的标题：b 必须仍然排在 a 与 c 之间，不能跳到末尾。
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":2,"since":1,
                "changed":[{"id":"b","title":"B2","url":"u2","hint_kind":"live"}]}"#,
        )
        .unwrap();
        patch(&mut snap, &d);
        let titles: Vec<&str> = snap.lines.iter().map(|l| l.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "B2", "C"]);
        assert_eq!(snap.rev, 2);
    }

    #[test]
    fn up_to_date_keeps_the_snapshot_intact() {
        let mut snap = CatalogSnapshot::default();
        let full = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":4,"full":true,
                "index":[{"id":"a","title":"A","url":"u1"}]}"#,
        )
        .unwrap();
        patch(&mut snap, &full);
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":4,"full":false,"since":4,
                "up_to_date":true,"changed":[],"deleted":[],"changes":[]}"#,
        )
        .unwrap();
        let rep = patch(&mut snap, &d);
        assert_eq!(rep.upserted, 0);
        assert_eq!(snap.lines.len(), 1, "up_to_date 不得清空清单");
    }

    #[test]
    fn reset_replaces_instead_of_merging() {
        let mut snap = CatalogSnapshot::default();
        let full = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":5,"full":true,
                "index":[{"id":"a","title":"A","url":"u1"},{"id":"b","title":"B","url":"u2"}]}"#,
        )
        .unwrap();
        patch(&mut snap, &full);
        // 缺口回退：旧快照整体不可信，b 已下架必须一起消失。
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":9,"full":true,"reset":true,
                "index":[{"id":"a","title":"A","url":"u1"}]}"#,
        )
        .unwrap();
        let rep = patch(&mut snap, &d);
        assert!(rep.replaced);
        assert_eq!(snap.lines.len(), 1);
        assert_eq!(snap.lines[0].id, "a");
    }

    #[test]
    fn deleted_group_removes_all_its_lines() {
        let mut snap = CatalogSnapshot::default();
        let full = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":1,"full":true,
                "index":[{"id":"a","title":"A","url":"u1","alt_urls":["u2","u3"]},
                         {"id":"b","title":"B","url":"u9"}]}"#,
        )
        .unwrap();
        patch(&mut snap, &full);
        assert_eq!(snap.lines.len(), 4);
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":2,"since":1,
                "changed":[],"deleted":["a"]}"#,
        )
        .unwrap();
        patch(&mut snap, &d);
        assert_eq!(snap.lines.len(), 1, "删频道要连备线一起删");
        assert_eq!(snap.lines[0].id, "b");
    }

    #[test]
    fn status_round_trips_through_snapshot_into_hints() {
        let mut snap = CatalogSnapshot::default();
        let full = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":1,"full":true,
                "index":[{"id":"a","title":"A","url":"u1"},{"id":"b","title":"B","url":"u2"}]}"#,
        )
        .unwrap();
        patch(&mut snap, &full);
        remember_status(&mut snap, "a", "bad");
        let h = hints(&snap);
        assert_eq!(h.get("a"), Some(&2));
        assert!(!h.contains_key("b"), "没表态就不插入，不能默认 ok");
        // 未变条目在增量后仍保留结论
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":2,"since":1,
                "changed":[{"id":"b","title":"B","url":"u2"}]}"#,
        )
        .unwrap();
        patch(&mut snap, &d);
        assert_eq!(hints(&snap).get("a"), Some(&2), "增量不得冲掉未变条目的结论");
    }

    #[test]
    fn items_rebuild_kind_and_optionals() {
        let mut snap = CatalogSnapshot::default();
        snap.lines.push(SnapLine {
            id: "a".into(),
            title: "A".into(),
            group: String::new(),
            logo: String::new(),
            url: "u1".into(),
            kind: "vod".into(),
            status: String::new(),
        });
        let its = items(&snap);
        assert_eq!(its.len(), 1);
        assert_eq!(its[0].kind, SourceKind::Vod);
        assert!(its[0].group.is_none());
        assert!(its[0].logo.is_none());
        assert!(!its[0].need_resolve);
    }

    #[test]
    fn oversized_snapshot_is_dropped_not_merged() {
        let mut snap = CatalogSnapshot {
            rev: 5,
            base: "x".into(),
            lines: (0..(SNAPSHOT_MAX_LINES + 1))
                .map(|i| SnapLine {
                    id: format!("id{i}"),
                    title: format!("T{i}"),
                    url: format!("u{i}"),
                    ..Default::default()
                })
                .collect(),
        };
        let d = parse_delta(r#"{"protocol":"relay.catalog.v1","rev":6,"full":false,"since":5,"changed":[]}"#)
            .unwrap();
        let rep = patch(&mut snap, &d);
        assert!(rep.overflow, "超限必须如实报出来，不能只清空装没事");
        assert_eq!(snap.lines.len(), 0, "超限即丢弃，交给全量重建");
        assert_eq!(snap.rev, 0, "版本号也要归零，否则下次还拿旧 rev 去问");
        assert_eq!(rep.upserted, 0, "这次补丁没生效，别报告成「更新了 N 条」");
    }

    #[test]
    fn oversized_snapshot_does_not_turn_delta_into_the_whole_list() {
        // R88 修的正是这条：清空之后若继续走增量分支，快照会变成「只剩本次变更的那两条」，
        // 而 `sync_catalog` 会把它当**整份清单**交给 refresh —— 用户看到频道成片消失，
        // 且没有任何报错。旧测试只断到「清空了」，等于没走完"之后怎么办"。
        let mut snap = CatalogSnapshot {
            rev: 5,
            base: "x".into(),
            lines: (0..(SNAPSHOT_MAX_LINES + 1))
                .map(|i| SnapLine {
                    id: format!("id{i}"),
                    title: format!("T{i}"),
                    url: format!("u{i}"),
                    ..Default::default()
                })
                .collect(),
        };
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":6,"full":false,"since":5,
                "changed":[{"id":"rh:A|G","title":"A","group":"G","url":"u1","hint_kind":"live","status":"ok"},
                           {"id":"rh:B|G","title":"B","group":"G","url":"u2","hint_kind":"live","status":"ok"}]}"#,
        )
        .unwrap();
        let rep = patch(&mut snap, &d);
        assert!(rep.overflow);
        assert_eq!(snap.lines.len(), 0, "绝不能把这两条当成新快照");
        assert_eq!(rep.lines, 0);
    }

    #[test]
    fn full_replacement_ignores_an_oversized_snapshot() {
        // 整包替换是「以这份为准」，旧快照多大都不影响结果。超限判定挡在前面，
        // 等于把中枢要求的整包重来一起拒了，调用方还得多跑一趟全量接口。
        let mut snap = CatalogSnapshot {
            rev: 5,
            base: "x".into(),
            lines: (0..(SNAPSHOT_MAX_LINES + 1))
                .map(|i| SnapLine {
                    id: format!("id{i}"),
                    title: format!("T{i}"),
                    url: format!("u{i}"),
                    ..Default::default()
                })
                .collect(),
        };
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":6,"full":true,"count":1,
                "index":[{"id":"rh:A|G","title":"A","group":"G","url":"u1","hint_kind":"live","status":"ok"}]}"#,
        )
        .unwrap();
        let rep = patch(&mut snap, &d);
        assert!(!rep.overflow, "整包替换不该被判超限");
        assert_eq!(snap.lines.len(), 1);
        assert!(rep.replaced);
        assert_eq!(snap.rev, 6);
    }

    #[test]
    fn snapshot_cap_is_derived_from_relay_limits() {
        // 中枢 `QUERY_HARD_CAP` = 5000 条目，`RELAY_SUB_MAX_LINKS_PER_CHANNEL` 默认 3，
        // 最坏 5000 × 3 = 15000 行。上限低于它就会常态化地「每次刷新都整包重拉」——
        // 增量等于被关掉，而且没有任何提示（R87 之前是 6000，正好踩这个坑）。
        assert!(
            SNAPSHOT_MAX_LINES >= 15_000,
            "快照上限必须容得下中枢最坏情况：{SNAPSHOT_MAX_LINES}"
        );
    }

    #[test]
    fn removed_urls_cover_deleted_groups_and_shrunk_ones() {
        // R89：收藏与最近播放按 `url` 存，中枢撤掉一条线路后它们就指向死链。
        // 两种撤法都要被抓到：整组 `deleted`，以及 `upsert` 之后线路变少。
        let mut snap = CatalogSnapshot {
            rev: 4,
            base: "x".into(),
            lines: vec![
                SnapLine { id: "rh:A|G".into(), url: "a1".into(), ..Default::default() },
                SnapLine { id: "rh:A|G".into(), url: "a2".into(), ..Default::default() },
                SnapLine { id: "rh:B|G".into(), url: "b1".into(), ..Default::default() },
            ],
        };
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":5,"full":false,"since":4,
                "changed":[{"id":"rh:A|G","title":"A","group":"G","url":"a1","hint_kind":"live","status":"ok"}],
                "deleted":["rh:B|G"]}"#,
        )
        .unwrap();
        let rep = patch(&mut snap, &d);
        assert_eq!(rep.deleted, 1);
        // a2 被中枢从 A 里撤了（A 从两条线变一条）、b1 整组下线。
        assert_eq!(rep.removed, vec!["a2".to_string(), "b1".to_string()]);
        // a1 留下（A 缩成一条线）、B 整组没了 → 1 行。
        assert_eq!(snap.lines.len(), 1);
    }

    #[test]
    fn a_url_handed_to_another_channel_is_not_reported_as_removed() {
        // 同一份响应里把 A 的旧地址转给 B：地址还在清单里、还能播。
        // 报「你的收藏失效了」就是假警报 —— 用户点清理，删掉一个还在用的收藏。
        let mut snap = CatalogSnapshot {
            rev: 1,
            base: "x".into(),
            lines: vec![SnapLine { id: "rh:A|G".into(), url: "shared".into(), ..Default::default() }],
        };
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":2,"full":false,"since":1,
                "changed":[{"id":"rh:A|G","title":"A","group":"G","url":"a9","hint_kind":"live","status":"ok"},
                           {"id":"rh:B|G","title":"B","group":"G","url":"shared","hint_kind":"live","status":"ok"}]}"#,
        )
        .unwrap();
        let rep = patch(&mut snap, &d);
        assert!(rep.removed.is_empty(), "还在清单里的地址不能报下线：{:?}", rep.removed);
    }

    #[test]
    fn full_replacement_reports_no_removed_lines() {
        // 整包替换是「以这份为准」，不是「中枢告诉你下架了」。若也报下线，
        // 首次同步或 reset 之后用户会收到一堆「你的收藏失效了」的噪音。
        let mut snap = CatalogSnapshot {
            rev: 1,
            base: "x".into(),
            lines: vec![SnapLine { id: "rh:A|G".into(), url: "a1".into(), ..Default::default() }],
        };
        let d = parse_delta(
            r#"{"protocol":"relay.catalog.v1","rev":2,"full":true,"count":1,
                "index":[{"id":"rh:Z|G","title":"Z","group":"G","url":"z1","hint_kind":"live","status":"ok"}]}"#,
        )
        .unwrap();
        let rep = patch(&mut snap, &d);
        assert!(rep.replaced);
        assert!(rep.removed.is_empty());
    }

    #[test]
    fn field_note_shape_matches_relay_contract() {
        // 与中枢 v2.22 的响应字段名保持一致（`changes[].fields`），改一处两端一起改。
        let raw = r#"{"protocol":"relay.catalog.v1","rev":3,"full":false,"since":2,
                      "changed":[],"changes":[{"rev":3,"id":"rh:X|G","op":"upsert","fields":["logo","status"]}]}"#;
        let d = parse_delta(raw).unwrap();
        assert_eq!(d.fields[0].fields, vec!["logo".to_string(), "status".to_string()]);
        let _ = v1(raw);
    }
}
