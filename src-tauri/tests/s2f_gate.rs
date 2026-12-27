//! S2-F 集成门禁（§8.2 S2-F 行 / §9.4.2 逐条验收）。
use fluxhub::shell::s2f::layout::{BackLevel, FocusGroup, Page, ShellLayout, FOCUS_ANCHOR};
use fluxhub::shell::s2f::m3u_import::{
    Connector, M3uImport, ProbeResult, BATCH_SIZE, CONNECT_TIMEOUT_MS, MSG_FORMAT, MSG_UNREACHABLE,
    MSG_URL,
};
use fluxhub::shell::s2f::top5::{FocusGraph, LIMIT_PLAY, PAGES, TOP5};

const GOOD_M3U: &str = "#EXTM3U\n#EXTINF:-1 tvg-id=\"cctv1\" group-title=\"央视\",CCTV-1 综合\nhttps://live.example.com/1.m3u8\n#EXTINF:-1 tvg-id=\"cctv2\" group-title=\"央视\",CCTV-2 财经\nhttps://live.example.com/2.m3u8\n";

struct ConnectorAt {
    ok: bool,
    elapsed_ms: u64,
    body: &'static str,
}

impl Connector for ConnectorAt {
    fn probe(&self, _url: &str) -> ProbeResult {
        ProbeResult {
            ok: self.ok,
            elapsed_ms: self.elapsed_ms,
            body: self.body.into(),
        }
    }
}

/// M3U 失焦校验 + 连通 ≤3s（验收句逐条落门禁）。
#[test]
fn m3u_blur_validation_and_connect_3s() {
    let mut f = M3uImport::new();
    f.on_blur("ftp://not-http/list.m3u8");
    assert!(f.errors.contains(&MSG_URL.to_string()));
    f.on_blur("https://example.com/list.m3u8");
    assert!(f.errors.is_empty());

    let r = f
        .submit(&ConnectorAt {
            ok: true,
            elapsed_ms: 2999,
            body: GOOD_M3U,
        })
        .unwrap();
    assert_eq!(r.channels, 2);
    assert_eq!(r.batches, 1);
    assert!(r.elapsed_ms <= CONNECT_TIMEOUT_MS);
    assert_eq!(r.focus, FOCUS_ANCHOR);
    assert_eq!(BATCH_SIZE, 500);

    let mut too_slow = M3uImport::new();
    too_slow.on_blur("https://example.com/list.m3u8");
    assert_eq!(
        too_slow
            .submit(&ConnectorAt {
                ok: true,
                elapsed_ms: 3001,
                body: GOOD_M3U
            })
            .unwrap_err(),
        MSG_UNREACHABLE
    );

    let mut bad_body = M3uImport::new();
    bad_body.on_blur("https://example.com/list.m3u8");
    assert_eq!(
        bad_body
            .submit(&ConnectorAt {
                ok: true,
                elapsed_ms: 100,
                body: "<html/>"
            })
            .unwrap_err(),
        MSG_FORMAT
    );
}

/// 侧栏开合 10 次不丢、主区不重排；返回三级 3 连击（§9.4.2）。
#[test]
fn sidebar_10_toggles_and_back_three_levels() {
    let mut s = ShellLayout::new();
    let rect0 = s.main_rect;
    for _ in 0..10 {
        s.toggle_sidebar();
        assert_eq!(s.main_rect, rect0);
    }
    assert!(!s.sidebar_open);
    assert_eq!(s.focus_id, FOCUS_ANCHOR);
    assert_eq!(s.focus_group, FocusGroup::Player);
    assert!(s.playing_anchor_held());

    s.toggle_sidebar(); // 侧栏打开，焦点进 sidebarGroup
    s.push_modal("permission_confirm"); // 从侧栏弹权限确认
    s.open_overlay();
    assert_eq!(s.back(), BackLevel::PopOverlay);
    assert!(s.playing_anchor_held(), "确认期播放锚点不丢");
    assert_eq!(s.back(), BackLevel::SidebarToMain);
    assert_eq!(s.back(), BackLevel::CloseOverlay);
    assert_eq!(s.focus_id, FOCUS_ANCHOR);
    assert_eq!(s.back(), BackLevel::ToHome);
    assert_eq!(s.page, Page::Home);
}

/// TV 播放 4 步 / 鼠标 2 步、BFS 焦点上限、Top5 五条终态一致。
#[test]
fn top5_paths_and_bfs_limits() {
    let g = FocusGraph::new();
    assert!(g.violations().is_empty());
    for p in PAGES {
        assert!(g.min_steps(p, "play_btn").unwrap() <= LIMIT_PLAY, "{p}");
    }
    assert_eq!(TOP5[0].tv, 4, "播放指定频道 TV 4 步");
    assert_eq!(TOP5[0].mouse, 2, "播放指定频道 鼠标 2 步");
    assert_eq!(TOP5.len(), 5);
    for t in TOP5 {
        assert!(!t.end_state.is_empty(), "{} 终态缺失", t.name);
    }
}
