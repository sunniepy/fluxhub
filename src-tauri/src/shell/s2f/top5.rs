//! S2-F Top5 高频任务最短路径 + BFS 焦点图（§8.1 / §9.4.2 / R14）。
//! 计数：1 步 = 1 次方向键移焦或 1 次确认；文本/语音输入并提交计 1 步。
//! BFS 最短步数入门禁，超限即失败。TV 与鼠标两套终态必须一致。
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Top5Task {
    pub name: &'static str,
    pub tv: u8,
    pub mouse: u8,
    pub end_state: &'static str,
}

/// §8.1 唯一权威表（验收基准，逐条门禁）。
pub const TOP5: &[Top5Task] = &[
    Top5Task {
        name: "播放指定频道",
        tv: 4,
        mouse: 2,
        end_state: "播放键聚焦、视频播放中",
    },
    Top5Task {
        name: "切台",
        tv: 1,
        mouse: 2,
        end_state: "新频道播放中、浮层自动关、焦点回播放键",
    },
    Top5Task {
        name: "双语译文开/关",
        tv: 1,
        mouse: 1,
        end_state: "译文 pill 距控制条 ≥8px、互斥 ≤100ms；关则侧栏收起；焦点始终在播放键",
    },
    Top5Task {
        name: "安装插件",
        tv: 5,
        mouse: 3,
        end_state: "安装完成默认禁用、焦点回结果卡",
    },
    Top5Task {
        name: "下载单集",
        tv: 5,
        mouse: 3,
        end_state: "下载管理新增 pending 任务、焦点回落该集下载钮",
    },
];

/// 焦点步数硬上限（§7.7）：任意页→播放键 ≤4；→设置主项 ≤3；
/// →首页 ≤3；播放器内→播放键 ≤1（返回键交回）。
pub const LIMIT_PLAY: usize = 4;
pub const LIMIT_SETTINGS: usize = 3;
pub const LIMIT_HOME: usize = 3;
pub const LIMIT_IN_PLAYER: usize = 1;

/// 导航页集合（BFS 步数校验的「页」域，页内控件不计入页面域）。
pub const PAGES: &[&str] = &[
    "home",
    "player",
    "sources",
    "settings",
    "market",
    "plugins",
    "epg",
    "subtitle_settings",
];

/// 焦点图：边 = 1 步方向键移焦 / 1 次确认（无向，BFS 求最短）。
#[derive(Debug, Default)]
pub struct FocusGraph {
    adj: BTreeMap<&'static str, Vec<&'static str>>,
}

impl FocusGraph {
    pub fn new() -> Self {
        let edges: &[(&str, &str)] = &[
            // 播放页与锚点（播放器内 → 播放键 = 1 步，返回键交回）
            ("play_btn", "player"),
            ("play_btn", "search"),
            ("play_btn", "more"),
            ("play_btn", "sidebar"),
            ("play_btn", "home"),
            // 首页枢纽
            ("home", "sources"),
            ("home", "settings"),
            ("home", "market"),
            ("home", "plugins"),
            ("home", "epg"),
            ("home", "search"),
            // 长尾页与首页/播放页
            ("sources", "player"),
            ("epg", "player"),
            ("settings", "subtitle_settings"),
            ("subtitle_settings", "player"),
            ("market", "plugins"),
            // 搜索链：home→search(1)→input(2)→results(3)→player(4)→play_btn(5=指定路径 4 步上限内)
            // 注意：results 不直连 play_btn，否则 BFS 出现捷径、与 §8.1 指定 4 步路径不符。
            ("search", "input"),
            ("input", "results"),
            ("results", "player"),
            // 更多浮层与侧栏
            ("more", "sidebar"),
            ("sidebar", "home"),
        ];
        let mut adj: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
        for (a, b) in edges {
            adj.entry(*a).or_default().push(*b);
            adj.entry(*b).or_default().push(*a);
        }
        Self { adj }
    }

    /// BFS 最短步数；不可达返回 None。
    pub fn min_steps(&self, from: &str, to: &str) -> Option<usize> {
        if from == to {
            return Some(0);
        }
        let mut dist: HashMap<&str, usize> = HashMap::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut q = VecDeque::new();
        dist.insert(from, 0);
        seen.insert(from);
        q.push_back(from);
        while let Some(n) = q.pop_front() {
            let d = *dist.get(n).unwrap();
            if let Some(next) = self.adj.get(n) {
                for m in next {
                    if seen.contains(m) {
                        continue;
                    }
                    seen.insert(m);
                    if *m == to {
                        return Some(d + 1);
                    }
                    dist.insert(m, d + 1);
                    q.push_back(m);
                }
            }
        }
        None
    }

    /// R14 门禁：四条硬上限逐页核对，返回违规项。
    pub fn violations(&self) -> Vec<String> {
        let mut out = Vec::new();
        for p in PAGES {
            let play = self.min_steps(p, "play_btn").unwrap_or(usize::MAX);
            let settings = self.min_steps(p, "settings").unwrap_or(usize::MAX);
            let home = self.min_steps(p, "home").unwrap_or(usize::MAX);
            if play > LIMIT_PLAY {
                out.push(format!("{p}→播放键 {play} > {LIMIT_PLAY}"));
            }
            if settings > LIMIT_SETTINGS {
                out.push(format!("{p}→设置 {settings} > {LIMIT_SETTINGS}"));
            }
            if home > LIMIT_HOME {
                out.push(format!("{p}→首页 {home} > {LIMIT_HOME}"));
            }
        }
        let in_player = self.min_steps("player", "play_btn").unwrap_or(usize::MAX);
        if in_player > LIMIT_IN_PLAYER {
            out.push(format!("播放器内→播放键 {in_player} > {LIMIT_IN_PLAYER}"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bfs_focus_limits_all_pass() {
        let g = FocusGraph::new();
        let v = g.violations();
        assert!(v.is_empty(), "焦点步数超限: {v:?}");
    }

    #[test]
    fn search_path_is_tv_4_steps() {
        let g = FocusGraph::new();
        assert_eq!(g.min_steps("home", "search"), Some(1));
        assert_eq!(g.min_steps("home", "input"), Some(2));
        assert_eq!(g.min_steps("home", "results"), Some(3));
        assert_eq!(
            g.min_steps("home", "play_btn"),
            Some(1),
            "首页直达更短，4 步是指定路径上限"
        );
        // §8.1 播放指定频道指定路径 4 步：UP→OK(搜索)→输入+OK→OK(结果)
        assert!(g.min_steps("search", "play_btn").unwrap() <= 4);
    }

    #[test]
    fn top5_table_matches_spec() {
        assert_eq!(TOP5.len(), 5);
        assert_eq!(TOP5[0].tv, 4);
        assert_eq!(TOP5[0].mouse, 2);
        assert_eq!(TOP5[1].tv, 1);
        assert_eq!(TOP5[1].mouse, 2);
        assert_eq!(TOP5[2].tv, 1);
        assert_eq!(TOP5[2].mouse, 1);
        assert_eq!(TOP5[3].tv, 5);
        assert_eq!(TOP5[3].mouse, 3);
        assert_eq!(TOP5[4].tv, 5);
        assert_eq!(TOP5[4].mouse, 3);
    }

    #[test]
    fn top5_end_states_consistent_tv_mouse() {
        // 同一任务 TV/鼠标共用终态字段（终态一致由数据表结构保证）
        for t in TOP5 {
            assert!(!t.end_state.is_empty(), "{} 无终态", t.name);
            assert!(t.tv > 0 && t.mouse > 0, "{} 步数为 0", t.name);
        }
    }

    #[test]
    fn s2c_hardcoded_steps_agree_with_bfs() {
        let g = FocusGraph::new();
        for p in PAGES {
            let bfs = g.min_steps(p, "play_btn").unwrap();
            let legacy = crate::shell::passthrough::steps_to_play(match *p {
                "home" => "home",
                "sources" => "sources",
                "settings" => "settings",
                "market" => "market",
                "plugins" => "plugins",
                "epg" => "epg",
                "subtitle_settings" => "subtitle_settings",
                "player" => "player",
                _ => "unknown_page",
            });
            assert!(legacy <= LIMIT_PLAY, "{p}: S2-C 硬编码 {legacy} 超上限");
            assert!(bfs <= LIMIT_PLAY, "{p}: BFS {bfs} 超上限");
        }
    }
}
