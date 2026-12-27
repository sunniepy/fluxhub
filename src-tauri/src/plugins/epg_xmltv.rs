//! com.acme.epg-xmltv —— epg_provider（§8.2 #11，S3 头部）。
//! XMLTV 导入 + tvg-id/名称匹配；网格界面可简化（首版仅时段查询）。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::kernel::storage::EpgRow;
use crate::seam::Programme;
use std::any::Any;
use std::collections::HashMap;

pub const MANIFEST_JSON: &str = include_str!("../../../plugins/acme.epg-xmltv/flux.plugin.json");

/// XMLTV 时间："20261208060000 +0800" → epoch 毫秒。
pub fn parse_xmltv_time(s: &str) -> Option<i64> {
    let mut parts = s.split_whitespace();
    let dt = parts.next()?;
    let tz = parts.next().unwrap_or("+0000");
    if dt.len() < 14 {
        return None;
    }
    let y: i64 = dt[0..4].parse().ok()?;
    let mo: i64 = dt[4..6].parse().ok()?;
    let d: i64 = dt[6..8].parse().ok()?;
    let h: i64 = dt[8..10].parse().ok()?;
    let mi: i64 = dt[10..12].parse().ok()?;
    let se: i64 = dt[12..14].parse().ok()?;
    let (sign, th, tm): (i64, i64, i64) = match tz.as_bytes().first() {
        Some(b'+') => (1, tz[1..3].parse().ok()?, tz[3..5].parse().ok()?),
        Some(b'-') => (-1, tz[1..3].parse().ok()?, tz[3..5].parse().ok()?),
        _ => (0, 0, 0),
    };
    // days-from-civil 算法（Howard Hinnant）
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + h * 3600 + mi * 60 + se - sign * (th * 3600 + tm * 60);
    Some(secs * 1000)
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let pat = format!("{name}=\"");
    let i = tag.find(&pat)? + pat.len();
    let rest = &tag[i..];
    Some(rest[..rest.find('"')?].to_string())
}

fn inner_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let i = xml.find(&open)?;
    let after_open = &xml[i..];
    let gt = after_open.find('>')?;
    let close = format!("</{tag}>");
    let j = after_open[gt..].find(&close)? + gt;
    Some(after_open[gt + 1..j].trim().to_string())
}

/// 通道名归一匹配（去空格/全小写）。
pub fn normalize_name(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

#[derive(Default)]
pub struct EpgData {
    pub channels: HashMap<String, String>,
    pub programmes: Vec<Programme>,
    /// S6：保留完整字段（desc/icon/频道名）供去重事务入库。
    pub rows: Vec<EpgRow>,
}

/// 跨零点裁剪后的一块网格节目（S6）。原节目的 `[start,stop)` 与网格日
/// `[day_start,day_start+24h)` 取交集；两端标记用于画续播箭头。
#[derive(Debug, Clone, PartialEq)]
pub struct GridProgramme {
    pub channel_id: String,
    pub title: String,
    pub start_ms: i64,
    pub stop_ms: i64,
    /// 节目在上一天已经开始，本日只显示尾部。
    pub continues_prev: bool,
    /// 节目跨过本日午夜继续，右缘画箭头。
    pub continues_next: bool,
}

/// 一天固定毫秒数。网格按本地零点切分，DST 日由上层决定实际 day_start，
/// 这里只做相对 24h 的裁剪，不自行假设时区。
pub const DAY_MS: i64 = 86_400_000;

/// 把节目裁到指定网格日。完全落在日外返回 `None`；跨两端分别打标记。
pub fn clip_to_day(p: &Programme, day_start: i64) -> Option<GridProgramme> {
    let day_end = day_start + DAY_MS;
    let start = p.start_ms.max(day_start);
    let stop = p.stop_ms.min(day_end);
    if start >= stop {
        return None;
    }
    Some(GridProgramme {
        channel_id: p.channel_id.clone(),
        title: p.title.clone(),
        start_ms: start,
        stop_ms: stop,
        continues_prev: p.start_ms < day_start,
        continues_next: p.stop_ms > day_end,
    })
}

impl EpgData {
    /// 导入 XMLTV 文本，返回导入节目数。
    /// 解析结果同时保留在 `rows`（含 description/icon），供去重事务入库。
    pub fn import(&mut self, xml: &str) -> usize {
        let mut n = 0;
        let mut rest = xml;
        while let Some(i) = rest.find("<channel ") {
            let end = &rest[i..];
            let end_idx = end
                .find("</channel>")
                .map(|k| k + "</channel>".len())
                .unwrap_or(end.len());
            let block = &end[..end_idx];
            if let Some(id) = attr(&block[..block.find('>').unwrap_or(0)], "id") {
                let name = inner_text(block, "display-name").unwrap_or_else(|| id.clone());
                self.channels.insert(id, name);
            }
            rest = &rest[i + end_idx..];
        }
        rest = xml;
        while let Some(i) = rest.find("<programme ") {
            let end = &rest[i..];
            let end_idx = end
                .find("</programme>")
                .map(|k| k + "</programme>".len())
                .unwrap_or(end.len());
            let block = &end[..end_idx];
            let header = &block[..block.find('>').unwrap_or(0)];
            let (start, stop, ch) = (
                attr(header, "start").and_then(|s| parse_xmltv_time(&s)),
                attr(header, "stop").and_then(|s| parse_xmltv_time(&s)),
                attr(header, "channel"),
            );
            if let (Some(s), Some(e), Some(ch)) = (start, stop, ch) {
                let title = inner_text(block, "title").unwrap_or_default();
                let description = inner_text(block, "desc");
                let icon = block.find("<icon").and_then(|k| {
                    attr(
                        &block[k..block[k..].find('>').map(|g| k + g).unwrap_or(block.len())],
                        "src",
                    )
                });
                let channel_name = self.channels.get(&ch).cloned();
                self.rows.push(EpgRow {
                    channel_id: ch.clone(),
                    channel_name,
                    title: title.clone(),
                    description,
                    start_ms: s,
                    stop_ms: e,
                    icon,
                });
                self.programmes.push(Programme {
                    channel_id: ch,
                    start_ms: s,
                    stop_ms: e,
                    title,
                });
                n += 1;
            }
            rest = &rest[i + end_idx..];
        }
        // 内存投影必须与入库行同源：先按唯一键去重，再由去重后的 rows 重建
        // programmes。否则 dedup_rows 入库 3 条、grid_for_day 却按原始 4 条查，
        // 内存与磁盘分叉——同一份 XMLTV 在界面和库里看到不同节目数。
        self.rows = self.dedup_rows();
        self.programmes = self
            .rows
            .iter()
            .map(|r| Programme {
                channel_id: r.channel_id.clone(),
                start_ms: r.start_ms,
                stop_ms: r.stop_ms,
                title: r.title.clone(),
            })
            .collect();
        self.programmes
            .sort_by_key(|p| (p.channel_id.clone(), p.start_ms));
        n
    }

    /// 从库里的行重建内存投影（L1 启动回灌）。
    ///
    /// 与 [`Self::import`] 的收尾保持同一套不变式：先按唯一键去重，再由 rows
    /// 重建 programmes 并排序。**不能让回灌走另一条构造路径**——否则「首次导入」
    /// 与「重启回灌」的 programmes 顺序/条数可能不同，界面看起来像数据变了。
    pub fn from_rows(rows: Vec<EpgRow>) -> Self {
        let mut data = Self {
            channels: HashMap::new(),
            programmes: Vec::new(),
            rows,
        };
        for r in &data.rows {
            if let Some(name) = &r.channel_name {
                data.channels
                    .entry(r.channel_id.clone())
                    .or_insert_with(|| name.clone());
            } else {
                data.channels
                    .entry(r.channel_id.clone())
                    .or_insert_with(|| r.channel_id.clone());
            }
        }
        data.rows = data.dedup_rows();
        data.programmes = data
            .rows
            .iter()
            .map(|r| Programme {
                channel_id: r.channel_id.clone(),
                start_ms: r.start_ms,
                stop_ms: r.stop_ms,
                title: r.title.clone(),
            })
            .collect();
        data.programmes
            .sort_by_key(|p| (p.channel_id.clone(), p.start_ms));
        data
    }

    /// 按 `(channel_id,start_ms)` 去重后的入库行。后导入的覆盖先导入的，
    /// 与 SQLite 的 `ON CONFLICT DO UPDATE` 语义一致——内存与磁盘不能分叉。
    pub fn dedup_rows(&self) -> Vec<EpgRow> {
        let mut map: std::collections::BTreeMap<(String, i64), EpgRow> =
            std::collections::BTreeMap::new();
        for row in &self.rows {
            map.insert((row.channel_id.clone(), row.start_ms), row.clone());
        }
        map.into_values().collect()
    }

    /// 指定网格日的节目块（已裁剪、按频道与时间排序）。
    pub fn grid_for_day(&self, day_start: i64) -> Vec<GridProgramme> {
        self.programmes
            .iter()
            .filter_map(|p| clip_to_day(p, day_start))
            .collect()
    }

    /// tvg-id 直查，否则按归一名匹配。
    pub fn channel_id_for(&self, tvg_id: &str, display_name: &str) -> Option<String> {
        if self.channels.contains_key(tvg_id) {
            return Some(tvg_id.to_string());
        }
        let target = normalize_name(display_name);
        self.channels
            .iter()
            .find(|(_, name)| normalize_name(name) == target)
            .map(|(id, _)| id.clone())
    }

    pub fn programme_at(&self, channel: &str, t_ms: i64) -> Option<&Programme> {
        self.programmes
            .iter()
            .find(|p| p.channel_id == channel && t_ms >= p.start_ms && t_ms < p.stop_ms)
    }
}

pub struct EpgXmltvPlugin {
    manifest: Manifest,
    pub data: EpgData,
}

impl EpgXmltvPlugin {
    pub fn new() -> Self {
        Self {
            manifest: serde_json::from_str(MANIFEST_JSON).expect("acme.epg-xmltv manifest"),
            data: EpgData::default(),
        }
    }
}

impl Default for EpgXmltvPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for EpgXmltvPlugin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            "com.acme.epg-xmltv",
            "epg:ready",
            serde_json::json!({ "channels": self.data.channels.len(), "programmes": self.data.programmes.len() }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<tv>
<channel id="cctv1"><display-name>CCTV-1 综合</display-name></channel>
<programme start="20261208120000 +0800" stop="20261208130000 +0800" channel="cctv1"><title>新闻30分</title></programme>
<programme start="20261208130000 +0800" stop="20261208140000 +0800" channel="cctv1"><title>天气预报</title></programme>
</tv>"#;

    #[test]
    fn time_parse_with_tz() {
        let t = parse_xmltv_time("20261208120000 +0800").unwrap();
        let u = parse_xmltv_time("20261208040000 +0000").unwrap();
        assert_eq!(t, u); // 同一时刻不同时区
    }

    #[test]
    fn import_and_match() {
        let mut d = EpgData::default();
        assert_eq!(d.import(SAMPLE), 2);
        assert_eq!(d.channel_id_for("cctv1", "随便"), Some("cctv1".into()));
        assert_eq!(d.channel_id_for("", "cctv-1综合"), Some("cctv1".into()));
        let t = parse_xmltv_time("20261208123000 +0800").unwrap();
        assert_eq!(d.programme_at("cctv1", t).unwrap().title, "新闻30分");
        let t2 = parse_xmltv_time("20261208150000 +0800").unwrap();
        assert!(d.programme_at("cctv1", t2).is_none());
    }

    #[test]
    fn s6_import_keeps_full_fields_for_storage() {
        let xml = r#"<tv>
<channel id="c1"><display-name>测试频道</display-name></channel>
<programme start="20261208220000 +0800" stop="20261208230000 +0800" channel="c1">
  <title>晚间档</title><desc>一段描述</desc><icon src="http://x/p.png" />
</programme>
</tv>"#;
        let mut d = EpgData::default();
        assert_eq!(d.import(xml), 1);
        let rows = d.dedup_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].channel_name.as_deref(), Some("测试频道"));
        assert_eq!(rows[0].description.as_deref(), Some("一段描述"));
        assert_eq!(rows[0].icon.as_deref(), Some("http://x/p.png"));
    }

    #[test]
    fn s6_dedup_rows_last_import_wins() {
        let mut d = EpgData::default();
        let mut a = SAMPLE.to_string();
        a.push_str(r#"<programme start="20261208120000 +0800" stop="20261208140000 +0800" channel="cctv1"><title>覆盖版</title></programme>"#);
        assert_eq!(d.import(&a), 3);
        let rows = d.dedup_rows();
        assert_eq!(rows.len(), 2, "同 (频道,start) 必须合并成一行");
        let first = rows
            .iter()
            .find(|r| r.start_ms == parse_xmltv_time("20261208120000 +0800").unwrap())
            .unwrap();
        assert_eq!(first.title, "覆盖版");
        assert_eq!(
            first.stop_ms,
            parse_xmltv_time("20261208140000 +0800").unwrap(),
            "stop 也要随覆盖更新"
        );
    }

    #[test]
    fn s6_clip_to_day_midnight_span() {
        let day = parse_xmltv_time("20261208000000 +0800").unwrap();
        let p = Programme {
            channel_id: "c1".into(),
            start_ms: parse_xmltv_time("20261207230000 +0800").unwrap(),
            stop_ms: parse_xmltv_time("20261208010000 +0800").unwrap(),
            title: "跨零点".into(),
        };
        let clipped = clip_to_day(&p, day).unwrap();
        assert_eq!(clipped.start_ms, day);
        assert_eq!(
            clipped.stop_ms,
            parse_xmltv_time("20261208010000 +0800").unwrap()
        );
        assert!(clipped.continues_prev);
        assert!(!clipped.continues_next);

        let p2 = Programme {
            channel_id: "c1".into(),
            start_ms: parse_xmltv_time("20261208233000 +0800").unwrap(),
            stop_ms: parse_xmltv_time("20261209010000 +0800").unwrap(),
            title: "夜场".into(),
        };
        let clipped2 = clip_to_day(&p2, day).unwrap();
        assert_eq!(clipped2.stop_ms, day + DAY_MS);
        assert!(!clipped2.continues_prev);
        assert!(clipped2.continues_next);
    }

    #[test]
    fn s6_clip_to_day_outside_is_none() {
        let day = parse_xmltv_time("20261208000000 +0800").unwrap();
        let p = Programme {
            channel_id: "c1".into(),
            start_ms: day - DAY_MS - 1,
            stop_ms: day - 1,
            title: "昨天".into(),
        };
        assert!(clip_to_day(&p, day).is_none(), "完全落在日外的节目不进网格");
        // 恰好在日边界结束也不占格子（半开区间）。
        let edge = Programme {
            channel_id: "c1".into(),
            start_ms: day - 1000,
            stop_ms: day,
            title: "边界".into(),
        };
        assert!(clip_to_day(&edge, day).is_none());
    }

    #[test]
    fn s6_grid_for_day_splits_both_sides() {
        let mut d = EpgData::default();
        let xml = r#"<tv>
<programme start="20261207230000 +0800" stop="20261208010000 +0800" channel="c1"><title>昨夜</title></programme>
<programme start="20261208120000 +0800" stop="20261208130000 +0800" channel="c1"><title>午间</title></programme>
<programme start="20261208233000 +0800" stop="20261209010000 +0800" channel="c1"><title>今夜</title></programme>
</tv>"#;
        d.import(xml);
        let day = parse_xmltv_time("20261208000000 +0800").unwrap();
        let grid = d.grid_for_day(day);
        assert_eq!(grid.len(), 3);
        assert_eq!(grid[0].title, "昨夜");
        assert!(grid[0].continues_prev);
        assert_eq!(grid[2].title, "今夜");
        assert!(grid[2].continues_next);
        // 三天都不重复：昨夜的尾 + 午间 + 今夜的头。
        assert!(grid
            .iter()
            .all(|g| g.start_ms >= day && g.stop_ms <= day + DAY_MS));
    }
}
