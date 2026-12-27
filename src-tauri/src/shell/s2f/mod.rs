//! S2-F：主区/侧栏/首页 + M3U 导源（§8.2 S2-F 行）。
//! 验收：M3U 失焦校验 + 连通 ≤3s；TV 播放 4 步/鼠标 2 步；返回三级；
//! 侧栏开合 10 次不丢、主区不重排；焦点上限 BFS（≤4/≤3/≤3/≤1）。
pub mod layout;
pub mod list_layout;
pub mod m3u_import;
pub mod top5;
