#!/usr/bin/env node
/**
 * Windows 壳跨语言契约静态探针（不需要 Rust / MSVC / Tauri 运行时）。
 *
 * 为什么要有它：三份源码（Rust 壳、Tauri capability、TS 桥）改任何一处都不会编译报错，
 * 只会在真机上表现为"点了没反应"。本机没有 Windows 工具链时，先把能静态锁的部分锁住。
 *
 * 用法：npm run probe:win
 * 退出码：0 = 全通过；1 = 至少一条契约断裂。
 */
import { createStaticProbe } from './probe/static-probe.mjs';

const { read, has, checks, check, finish } = createStaticProbe(38);

/**
 * 剥掉 CSS 块注释：断言「源码里不出现某写法」时，说明为什么不用它的注释不算违规。
 */
const stripCssComments = (src) => src.replace(/\/\*[\s\S]*?\*\//g, '');

/**
 * README 的测试基线块还在、且没退化成一句空话。
 *
 * 早期这里断的是**具体数字**（`431 passed / 0 failed / 15 ignored`、`317 passed / 0 failed`、
 * `162 项 ALL PASS`），一共 26 处锚点一起锁死。后果很具体：每升一版更新基线，
 * 这 26 条就集体变红，而它们各自想守的东西（收藏备份工具条、下载去重、左栏导航……）
 * 跟测试数字毫无语义关系——数字只是当年"顺手记一句 README 已同步"的副产品。
 *
 * 改成断「基线块存在 + 形态正确」：真删了、或改写成"测试通过"这种空话，照样会红；
 * 而数字随版本变化不再制造噪音。这就是「语义没变就改实现」的探针版。
 */
const readmeBaseline = () => {
  const t = read('README.md');
  return (
    t.includes('测试基线') &&
    t.includes('windows-shell') &&
    t.includes('pet-shell') &&
    t.includes('probe-stores') &&
    /\d+ passed \/ 0 failed/.test(t)
  );
};

const mainRs = read('windows-shell/src/main.rs');
const perm = read('windows-shell/permissions/fluxhub.toml');
const cap = read('windows-shell/capabilities/main.json');
const cfg = read('windows-shell/tauri.conf.json');
const ts = read('src/lib/bridge/tauri.ts');
const app = read('src/App.svelte');
const chronoRail = read('src/lib/components/ChronoRail.svelte');
const homeFeed = read('src/lib/stores/homeFeed.ts');
const styleCss = read('src/style.css');
const instanceRs = read('windows-shell/src/instance.rs');

// 1. IPC 权限：Tauri 2 里没有匹配 capability 的窗口完全没有 IPC。
check('capability files exist', has('windows-shell/capabilities/main.json') && has('windows-shell/permissions/fluxhub.toml'), 'windows-shell/capabilities + permissions');
check('capability grants core defaults', cap.includes('"core:default"'), 'core:default includes plugin:event defaults');
check('capability references app permission', cap.includes('"host-commands"'), 'app-defined permission identifier');
check('window label is explicit', cfg.includes('"label": "main"') && cap.includes('"main"'), 'capability windows must match tauri.conf label');

// 2. 命令名三处一致：Rust 注册 / 权限放行 / 前端调用。
for (const cmd of ['host_info', 'host_command', 'set_hit_regions', 'native_event_probe']) {
  check(`command ${cmd} registered`, mainRs.includes(`fn ${cmd}`), 'windows-shell/src/main.rs');
  check(`command ${cmd} allowed`, perm.includes(`"${cmd}"`), 'windows-shell/permissions/fluxhub.toml');
}
check('bridge invokes host_info', ts.includes("invoke<{ version: string }>('host_info')"), 'src/lib/bridge/tauri.ts');
check('bridge invokes host_command', ts.includes("invoke<T>('host_command'"), 'src/lib/bridge/tauri.ts');
check('bridge invokes hit regions', ts.includes("invoke<HitRegionsResult>('set_hit_regions'") && ts.includes("hostOp('set_subtitle'") && ts.includes("hostOp('native_menu'"), 'src/lib/bridge/tauri.ts');
check('bridge probes native events', ts.includes("invoke('native_event_probe')") && app.includes('bridge.probeNativeEvents()'), 'App.svelte triggers probe after subscribing');

// 3. 事件桥：必须是 Tauri 事件，不是永不派发的 CustomEvent。
const EVENT = 'fluxhub://native-event';
check('native event name matches', mainRs.includes(EVENT) && ts.includes(EVENT), EVENT);
check('frontend subscribes via event plugin', ts.includes('plugin:event|listen') && ts.includes('plugin:event|unlisten'), 'plugin:event|listen / unlisten');
check('frontend no longer stubs native events', !ts.includes("addEventListener('fluxhub-event'"), 'old CustomEvent placeholder removed');
check('backend really emits', mainRs.includes('app.emit(NATIVE_EVENT') || mainRs.includes('app.emit(\n        NATIVE_EVENT'), 'windows-shell/src/main.rs');

// 4. 源管理「编辑映射」（M6）前后端字段一致性：host ChannelEdit ↔ TS ChannelEdit ↔ UI 入口。
const hostSrc = read('src-tauri/src/plugins/source_iptv.rs');
const sourceModel = read('src/lib/stores/sourceModel.ts');
const sourceStore = read('src/lib/stores/sourceStore.ts');
const sourceManager = read('src/lib/components/SourceManager.svelte');
check('host ChannelEdit keeps key field', /pub struct ChannelEdit\s*\{[\s\S]*?pub key: String/.test(hostSrc), 'source_iptv.rs::ChannelEdit');
for (const field of ['renamed', 'hidden', 'pinned', 'group']) {
  check(`host ChannelEdit has ${field}`, new RegExp(`pub struct ChannelEdit\\s*\\{[\\s\\S]*?pub ${field}:`).test(hostSrc), 'source_iptv.rs');
  check(`TS ChannelEdit has ${field}`, /interface ChannelEdit\s*\{[\s\S]*?\b}/.test(sourceModel) && new RegExp(`interface ChannelEdit\\s*\\{[\\s\\S]*?\\b${field}\\??:`).test(sourceModel), 'sourceModel.ts');
}
check('host overlay replays edits by key', hostSrc.includes('e.key == ch.key') && hostSrc.includes('edit.hidden'), 'source_iptv.rs overlay');
check('store saves/deletes channel edits', sourceStore.includes('function saveChannelEdit') && sourceStore.includes('function deleteChannelEdit'), 'sourceStore.ts');
check('store writes via existing source_config_set', sourceStore.includes("sendCommand('source_config_set'") && !sourceStore.includes("sendCommand('source_channel"), 'no new command');
check('UI exposes edit mapping panel', sourceManager.includes('编辑映射') && sourceManager.includes('saveChannelEdit') && sourceManager.includes('deleteChannelEdit'), 'SourceManager.svelte');
check('UI maps channel key from refresh report', sourceManager.includes('channelOptions($sourceReport)') && sourceModel.includes('function channelOptions'), 'key from playlist.items[].id');

// 5. 启动刷新（§4.6/§11）+ 崩溃恢复提示（§6.2）：后端判定 → 回包标志 → 前端触发/确认，
//    全程复用既有命令，不新增 IPC 命令名。
const hostApi = read('src-tauri/src/shell/host_api.rs');
const shellTransport = read('windows-shell/src/net_transport.rs');
check('host has should_refresh_on_start', hostSrc.includes('pub fn should_refresh_on_start') && hostSrc.includes('cfg.refresh_on_start'), 'source_iptv.rs');
check('start refresh consumed once in process', hostApi.includes('START_REFRESH_FIRED') && hostApi.includes('swap(true, Ordering::SeqCst)'), 'host_api.rs one-shot gate');
check('config_get returns startup flags', hostApi.includes('"shouldRefreshOnStart"') && hostApi.includes('"pendingRefresh"'), 'source_config_get reply');
check('pending marker helpers exist', hostApi.includes('pub fn source_pending_mark') && hostApi.includes('pub fn source_pending_clear') && hostApi.includes('pub fn source_pending_exists'), 'host_api.rs');
check('shell marks start and clears on done', shellTransport.includes('source_pending_mark()') && shellTransport.includes('source_pending_clear()'), 'net_transport.rs');
check('ack supports ackPending', hostApi.includes('ackPending') && hostApi.includes('"pendingCleared"'), 'source_alert_ack');
check('frontend consumes startup refresh', app.includes('consumeStartupRefresh()') && sourceStore.includes('function consumeStartupRefresh') && sourceStore.includes("sendCommand<RefreshReport>('source_refresh'"), 'App + store');
check('frontend shows pending notice', app.includes('sourcePendingNotice.set(true)') && sourceManager.includes('$sourcePendingNotice'), 'App + SourceManager');
check('frontend ackPending via existing command', sourceStore.includes("sendCommand('source_alert_ack'") && sourceStore.includes('ackPending: true') && !sourceStore.includes("sendCommand('source_pending"), 'no new command');
check('UI exposes refreshOnStart toggle', sourceManager.includes('refreshOnStart') && sourceManager.includes('开机自动刷新一次'), 'SourceManager.svelte');
check('no new source command in shared list', !hostApi.includes('"source_refresh_on_start"') && !hostApi.includes('"source_pending_ack"'), 'commands unchanged');

// 6. 源管理「允许私网地址」（allowPrivate）：SSRF 门禁开关默认关，UI 经既有 source_config_set 落盘。
check('host SourceConfig has allowPrivate default false', /pub allow_private: bool/.test(hostSrc) && /allow_private: false/.test(hostSrc), 'source_iptv.rs');
check('refresh path passes cfg.allow_private to SSRF gate', hostSrc.includes('is_public_url(url, cfg.allow_private)'), 'source_iptv.rs gate');
check('shell transport built with cfg.allow_private', shellTransport.includes('cfg.allow_private') && shellTransport.includes('source_iptv::is_public_url(&url, self.allow_private)'), 'net_transport.rs');
check('TS SourceConfig declares allowPrivate', sourceModel.includes('allowPrivate: boolean') && sourceModel.includes('allowPrivate: false'), 'sourceModel.ts');
check('UI exposes allowPrivate toggle', sourceManager.includes('allowPrivate') && sourceManager.includes('允许私网地址') && sourceManager.includes('Relay 中枢订阅') && sourceManager.includes('addRelayOutput(') && sourceManager.includes('normalizeFeedUrl(urlInput)') && sourceManager.includes('restoreDiscoveryEntry(') && sourceManager.includes('parseRelayOutputUrl') && sourceManager.includes('copyRelayOutput') && sourceManager.includes('discoveryShown') && sourceManager.includes('toggleSourceEnabled(s.id)') && sourceManager.includes('changeSourcePriority(') && sourceManager.includes('batchDiscovery') && sourceManager.includes('prio-input') && sourceManager.includes('selectAllCandidates') && sourceManager.includes('selectHighCandidates') && sourceManager.includes('clearCandidateSelection') && sourceManager.includes('cand-ops') && sourceManager.includes('candidatesShown') && sourceManager.includes('candFilter') && sourceManager.includes('trustCounts') && sourceManager.includes('doDeleteEdit(e)') && sourceManager.includes('restoreChannelEdit(') && sourceManager.includes('relayLiveOnly') && sourceManager.includes("relayOutputUrl(relayBase, relayKey, relayFormat, relayLiveOnly)") && sourceModel.includes("kind=live") && sourceStore.includes('export function restoreChannelEdit') && sourceModel.includes('export function normalizeFeedUrl') && sourceModel.includes('export function relayOutputUrl') && sourceModel.includes('export function findFeedDuplicate') && sourceModel.includes('export function parseRelayOutputUrl') && sourceModel.includes('placeholder: true') && sourceStore.includes('export function addSourceEntry') && sourceStore.includes('export function toggleSourceEnabled') && sourceStore.includes('export function setSourcePriority') && sourceStore.includes('export function setAllSourcesEnabled') && sourceStore.includes('export function setAllDiscoveryEnabled'), 'SourceManager.svelte + sourceModel/sourceStore（R52 地址规范化 / 查重 / Relay 中枢输出 / 移除可撤销；R53 输出地址解析 / 复制 / 密钥显隐 / 列表筛选；R54 已确认源启用停用 / 优先级 / 批量开关；R55 <key> 占位拦截 / 候选批量勾选）');
check('allowPrivate saved via existing source_config_set', sourceManager.includes('allowPrivate: on') && sourceStore.includes("sendCommand('source_config_set'") && !hostApi.includes('"source_allow_private"'), 'no new command');
// 6b. R59：Relay 中枢在线状态 / 频道数探测（宿主 WinHTTP → 前端摘要；日志不泄露含 key URL）。
const bridgeTs = read('src/lib/bridge/index.ts');
check('relay probe routed via host_command', mainRs.includes('"source_relay_probe" => net_transport::source_relay_probe(&args)') && shellTransport.includes('pub fn source_relay_probe') && shellTransport.includes('fn count_m3u_channels') && shellTransport.includes('#EXTM3U') && !shellTransport.includes('relay_probe url='), 'main.rs + net_transport.rs');
check('relay probe UI + mock + summary', sourceManager.includes('function probeRelay') && sourceManager.includes('探测中枢') && sourceManager.includes("sendCommand<RelayProbeReply>('source_relay_probe'") && sourceModel.includes('export function relayProbeSummary') && bridgeTs.includes("name === 'source_relay_probe'"), 'SourceManager + sourceModel + bridge preview');
check('relay copy/add honor liveOnly switch', (sourceManager.match(/relayOutputUrl\(relayBase, relayKey, relayFormat, relayLiveOnly\)/g) || []).length >= 4, 'relayOut + probe + add + copy all pass relayLiveOnly');
// 6c. R65：目录口径（catalog.json）——输出格式开关 + 宿主按 items 统计 + 状态分布摘要。
check('R65 relay catalog format switch in UI', sourceManager.includes("let relayFormat = $state<'m3u' | 'catalog'>('m3u')") && sourceManager.includes('relay-format') && sourceManager.includes('目录格式（catalog.json：带备选线路、分值与状态）') && sourceManager.includes('format: relayFormat') && sourceManager.includes("relayFormat = parsed.format === 'catalog' ? 'catalog' : 'm3u'") && sourceManager.includes('format: relayFormat,') && sourceManager.includes("relayFormat = o.format"), 'SourceManager.svelte（格式开关 / 草稿 / 粘贴回填 / 探测传参）');
check('R65 catalog stats inside shell transport', shellTransport.includes('struct CatalogStats') && shellTransport.includes('fn parse_catalog_stats') && shellTransport.includes('"liveChannels"') && shellTransport.includes('"withAltChannels"') && shellTransport.includes('"statusDist"') && shellTransport.includes('format={} online={}'), 'net_transport.rs（按 items 统计，不假设状态枚举）');
check('R65 catalog summary + unknown status passthrough', sourceModel.includes('export function catalogStatusText') && sourceModel.includes("format?: 'm3u' | 'catalog' | ''") && sourceModel.includes('liveChannels?: number') && sourceModel.includes('withAltChannels?: number') && sourceModel.includes('statusDist?: Record<string, number>') && sourceModel.includes('中枢在线 · 目录') && sourceModel.includes('CATALOG_STATUS_LABEL[k] ?? k'), 'sourceModel.ts');
check('R65 preview mock answers catalog shape', bridgeTs.includes("String(args?.format ?? '') === 'catalog'") && bridgeTs.includes("format: 'catalog'") && bridgeTs.includes('withAltChannels: 1'), 'bridge/index.ts');

// 6d. R66：中枢对同一频道可给多行（RELAY_SUB_MAX_LINKS_PER_CHANNEL），客户端内核按 tvg-id 合并。
// 探测摘要必须把「频道数（唯一 tvg-id）」与「线路数（#EXTINF 行数）」分开报，否则用户看到 3 个而列表只有 1 个。
check('R66 m3u channel vs line count split in shell', shellTransport.includes('struct M3uCount') && shellTransport.includes('fn count_m3u_channels') && shellTransport.includes('fn extinf_tvg_id') && shellTransport.includes('"lines": st.lines') && shellTransport.includes('"noTvgId": st.no_id') && shellTransport.includes('st.channels = ids.len() + st.no_id'), 'net_transport.rs（唯一 tvg-id 计频道，空 id 各行算一个）');
check('R66 m3u summary reports channels and lines separately', sourceModel.includes('lines?: number') && sourceModel.includes('noTvgId?: number') && sourceModel.includes('同频道多线路共') && sourceModel.includes('无 tvg-id（按标题建键）'), 'sourceModel.ts');

// 6e. R69：节目单接通。两件事必须锁住——
// ① epg_fetch 走带 allowPrivate 的下载入口，否则本机中枢 127.0.0.1:8787 被 SSRF 门禁直接拒（EPG 这条线全断）；
// ② 客户端给中枢拼地址时带 bind=1 与宽窗口：bind=1 让中枢把 <channel id> 重写成出口稳定键 rh:…（与 m3u 的 tvg-id 同键），
//    宽窗口是因为中枢默认只给 [now-1h, now+24h]——不带宽窗口，导入成功却只看得见今天。
const epgFetchSrc = read('windows-shell/src/epg_fetch.rs');
const epgStoreTs = read('src/lib/stores/epgStore.ts');
check('R69 epg fetch honors allowPrivate like source_discover', epgFetchSrc.includes('download_bytes_with(url, "FluxHub/1.0", EPG_MAX_DOWNLOAD, allow_private)') && epgFetchSrc.includes('.get("allowPrivate")') && epgFetchSrc.includes('unwrap_or(false)'), 'epg_fetch.rs（默认 false，与三个 source 命令同构）');
check('R69 epg store auto-detects private feed', epgStoreTs.includes("from './sourceModel'") && epgStoreTs.includes('isPrivateFeedUrl') && epgStoreTs.includes('allowPrivate ?? isPrivateFeedUrl(url)'), 'epgStore.ts（用户自己填的地址，与直播源订阅同一口径）');
check('R69 relay epg entry binds stable key and widens window', epgStoreTs.includes('/sub/epg.xml?bind=1&key=') && epgStoreTs.includes('&since=') && epgStoreTs.includes('&until=') && epgStoreTs.includes('export async function importRelayEpgFromUrl') && epgStoreTs.includes('86_400_000'), 'epgStore.ts（bind=1 + since/until 宽窗口）');
check('R69 relay card exposes epg sync', sourceManager.includes('async function syncRelayEpg') && sourceManager.includes('同步节目单') && sourceManager.includes('importRelayEpgFromUrl'), 'SourceManager.svelte');

// 6f. R70：中枢 catalog 的 status 只作诊断，不进排序、不定去留。
// 它按频道给结论，同频道全部 alt_urls 是同一个值 → 当排序键永远轮不到；
// 当 content_ok 又等于让一份可能过期的快照拥有「删频道」的权力。两个方向都被否掉后，
// 它剩下的真价值是诊断：中枢说坏、本机探活却通过 → 那台机器的判断在这台机器上不成立。
check('R70 relay status is diagnosis-only, never an ordering key', hostSrc.includes('pub fn parse_catalog_hints') && hostSrc.includes('relay_bad: bool') && hostSrc.includes('.filter(|l| l.relay_bad)') && !hostSrc.includes('relay_rank') && !hostSrc.includes('.then(a.relay'), 'source_iptv.rs（无 relay_rank 排序键、无 relay 参与 content_ok）');
check('R70 relay hint counts reach report and UI', sourceModel.includes('relayHinted: number') && sourceModel.includes('relayBad: number') && sourceModel.includes('relayBeatsHint: number') && sourceManager.includes('中枢结论 {$sourceReport.relayHinted} 条') && sourceManager.includes('以本机为准'), 'sourceModel + SourceManager');

// 7. 直播中断恢复：卡死判据 → 当前线路重连 → 同名备用；load 后必须有新的首帧事件。
const playerView = read('src/lib/components/PlayerView.svelte');
const playerRs = read('windows-shell/src/player.rs');
const recovery = read('src/lib/stores/liveRecovery.ts');
check('live recovery model exists', recovery.includes('LIVE_STALL_MS = 10_000') && recovery.includes('function recoveryCandidates'), 'liveRecovery.ts');
check('player handles live eof and stall', playerView.includes("liveFault('直播线路已中断')") && playerView.includes('isLiveStalled({'), 'PlayerView.svelte');
check('native menu wired through existing host_command', mainRs.includes('"native_menu" =>') && mainRs.includes('"set_subtitle" =>') && mainRs.includes('native_menu::show_player_menu') && read('windows-shell/src/native_menu.rs').includes('TrackPopupMenuEx'), 'no new Tauri command');
check('player right-click opens the native menu', playerRs.includes('RawPointer::Menu') && playerView.includes('oncontextmenu={onPlayerContextMenu}') && playerView.includes("bridge.nativeMenu('player')"), 'video pump + page');
check('subtitle bridge routes to player track command', hostApi.includes('pub fn subtitle_track_args') && playerView.includes('bridge.setSubtitle(id)'), 'host_api + PlayerView');
check('hit regions really applied on Windows', mainRs.includes('hit_region_host::apply(&app, &args)') && read('windows-shell/src/hit_region_host.rs').includes('SetWindowRgn') && hostApi.includes('super::hit_regions::parse'), 'window region + shared geometry');
check('recovery retries before same-title backup', playerView.includes('const reconnect = candidate.url === activeUrl') && playerView.includes('recoveryCandidates(items, activeUrl, title, get(lineHealth))'), 'current first then same-title alternates ranked by health');
const lineHealth = read('src/lib/stores/lineHealth.ts');
check('line health memory persists playback outcomes', lineHealth.includes('fluxhub.line.health') && lineHealth.includes('function recordLineHealthy') && lineHealth.includes('function recordLineUnhealthy') && recovery.includes('function lineHealthScore'), 'lineHealth.ts + liveRecovery.ts');
check('player records line health after stable playback and on fault', playerView.includes('scheduleStableMark(activeUrl)') && playerView.includes('recordLineUnhealthy(failedUrl)') && playerView.includes('LINE_HEALTHY_AFTER_MS = 8_000'), 'PlayerView.svelte');
check('load emits fresh first frame', playerRs.includes('"playback-restart"') && playerRs.includes('first_frame_logged') && playerRs.includes('"player:first_frame"'), 'player.rs emits on each restart');
check('manual stop cancels recovery', playerView.includes("event.topic === 'player:closed'") && playerView.includes('clearRecoveryTimer()'), 'no recovery after close');
check('mpv network buffer tuned', playerRs.includes('push_mpv_network_options') && playerRs.includes('--demuxer-readahead-secs=15') && playerRs.includes('--audio-buffer=0.4'), 'embedded + external mpv');
check('cache underrun observed', playerRs.includes('(12, "demuxer-cache-state")') && playerRs.includes('"player:buffer"'), 'player.rs emits underrun events');
check('repeated underrun switches only with alternate', recovery.includes('function shouldRecoverFromUnderruns') && playerView.includes("event.topic === 'player:buffer'") && playerView.includes('hasAlternate'), 'PlayerView + liveRecovery');
// 7b. R60–R62：视频区鼠标移动唤醒沉浸条 / WM_DPICHANGED 主动重报 / 按协议选 mpv 缓存参数。
check('video-area mouse move wakes chrome', playerRs.includes('RawPointer::Move') && playerRs.includes('"player:pointer"') && playerRs.includes('const POINTER_WAKE_MIN_MS') && playerRs.includes('if !moved {') && playerView.includes("event.topic === 'player:pointer'") && playerView.includes('wakeChrome();'), 'player.rs coalesced WM_MOUSEMOVE → player:pointer → wakeChrome');
check('DPI change forces fresh player_area', mainRs.includes('tauri::WindowEvent::ScaleFactorChanged') && mainRs.includes('"player:dpi"') && playerView.includes("event.topic === 'player:dpi'") && playerView.includes('requestAnimationFrame(() => reportArea(true))'), 'main.rs ScaleFactorChanged → player:dpi → reportArea(true)');
check('mpv cache tier picked by protocol', playerRs.includes('fn cache_tier_for') && playerRs.includes('enum CacheTier') && playerRs.includes('Some(CacheTier::Live)') && playerRs.includes('--demuxer-readahead-secs=5') && playerRs.includes('url.or(Some(source_url))') && playerRs.includes('push_mpv_network_options(&mut cmd, Some(play_url.as_str()))'), 'http / live / local tiers');
// 7c. R63：主窗 visible:false 创建、RunEvent::Ready 再显示，verify.ps1 等主窗标题后再关窗（防早期 WM_CLOSE 被 DefWindowProc 吞成无主窗进程）。
check('window shown only after event loop ready', cfg.includes('"visible": false') && mainRs.includes('tauri::RunEvent::Ready') && mainRs.includes('window.show();') && read('windows-shell/verify.ps1').includes("$proc.MainWindowTitle -eq 'FluxHub'"), 'conf visible:false + RunEvent::Ready + verify.ps1 title wait');

// 8. FFmpeg 本地中继：源端 PTS 跳变/切片不稳由 ffmpeg 重封装修复，mpv 播本地滚动 HLS。
const relayRs = read('windows-shell/src/relay.rs');
const settingsStore = read('src/lib/stores/settingsStore.ts');
const settingsView = read('src/lib/components/SettingsView.svelte');
const playlistImport = read('src/lib/components/PlaylistImport.svelte');
check('relay module exists', has('windows-shell/src/relay.rs'), 'windows-shell/src/relay.rs');
check('relay repairs PTS without re-encoding', relayRs.includes('+genpts') && relayRs.includes('"copy"') && relayRs.includes('-avoid_negative_ts'), 'genpts + stream copy');
check('relay yields fixed-slice rolling HLS', relayRs.includes('-hls_time') && relayRs.includes('delete_segments'), 'hls muxer');
check('relay finds ffmpeg then falls back', relayRs.includes('FLUXHUB_FFMPEG') && relayRs.includes('where.exe') && relayRs.includes('tools/ffmpeg'), 'env > PATH > bundled');
check('relay status command registered', mainRs.includes('"relay_status"') && mainRs.includes('relay::status()'), 'main.rs');
check('play path chains relay before entry resolve', playerRs.includes('relay_url_for') && playerRs.includes('fn resolve_play_url') && playerRs.includes('relay_enabled'), 'player.rs');
check('relay stops with playback session', playerRs.includes('crate::relay::stop()'), 'stop + shutdown');
check('settings declares relay default false', settingsStore.includes('relay: boolean') && settingsStore.includes('relay: false'), 'settingsStore.ts');
check('UI exposes relay toggle', settingsView.includes('playback.relay') && settingsView.includes('直播中继'), 'SettingsView.svelte');
check('play_open passes relay flag', playlistImport.includes('const relay = get(settings).playback.relay') && playlistImport.includes('embedded, relay'), 'PlaylistImport.svelte');
// 8.1 中继链续作：预解析后重试中继、生命周期补漏、播放页/设置页可见性。
check('relay retries after entry resolve', playerRs.includes('pre_resolve_entry') && playerRs.includes('relay_url_for_with_headers(&resolved, true, headers)'), 'raw relay -> entry resolve -> relay resolved (P2a 带请求头透传)');
check('embedded play_open rejects before relay starts', playerRs.includes('if embedded && is_open()'), 'no clobbering running relay');
check('external end and stop release relay', playerRs.includes('外置会话自然结束') && playerRs.includes('外置播放时 PLAYER 槽为空') && playerRs.includes('中继会话不再有消费者'), 'watcher + stop cmd + mpv crash');
check('relay availability probes ffmpeg path', relayRs.includes('pub fn is_active()') && relayRs.includes('"ffmpeg": ffmpeg'), 'relay.rs status + is_active');
check('player events carry relay facts', playerRs.includes('"relay_requested": relay_requested') && playerRs.includes('"relay": relay_active') && playerRs.includes('"relay_ffmpeg": relay_ffmpeg'), 'requested / active / ffmpeg on opened + track');
check('player page derives relay pill from host events', playerView.includes('relayPill') && playerView.includes('relayDirect') && playerView.includes('role="status"') && playerView.includes('$playerContext.relay') && !playerView.includes("'relay_status'") && !playerView.includes('refreshRelay'), 'PlayerView.svelte reads playerContext.relay, no relay_status polling');
check('play cancel token bypasses player lock', mainRs.includes('"play_cancel"') && playerRs.includes('pub fn cancel_play') && playerRs.includes('struct PlayWatch') && playerRs.includes('play_cancelled()') && relayRs.includes('play_cancelled()'), 'main.rs + player.rs + relay.rs wait loop');
check('non-http source stops stale relay', playerRs.includes('非 http(s) 源不中继') && playerRs.includes('crate::relay::stop();'), 'resolve_play_url');
check('settings probes ffmpeg availability', settingsView.includes('refreshRelayProbe') && settingsView.includes('未检测到 FFmpeg') && settingsView.includes('relay-probe') && settingsView.includes('此版本不支持中继检测'), 'SettingsView.svelte single-slot chip');
check('playlist start shows slow hint with cancel', playlistImport.includes('PLAY_SLOW_MS') && playlistImport.includes('function cancelPlay') && playlistImport.includes("'play_cancel'") && playlistImport.includes('disabled={playing !== null}'), 'PlaylistImport.svelte');
check('view switch resets shared main scroll', app.includes('bind:this={mainEl}') && app.includes('mainEl.scrollTop = 0'), 'App.svelte go()');
check('player header hides internal identifiers', playerView.includes("硬解 开启") && playerView.includes("播放中") && !playerView.includes('硬解 {snap.hwdec}'), 'PlayerView.svelte');
check('playlist header and hint drop rpc/module names', !playlistImport.includes('com.fluxhub.core.m3u') && !playlistImport.includes('<code>play_open</code>'), 'PlaylistImport.svelte');
check('relay status reports last_error and events carry relay_error', relayRs.includes('last_error_kind') && relayRs.includes('record_failure') && relayRs.includes('"last_error":') && relayRs.includes('"last_error_kind":') && playerRs.includes('"relay_error": relay_error'), 'relay_status + opened/track');
check('player relay fallback shows host reason', playerView.includes('relayHint?.error') && playerView.includes("'timeout'") && playerView.includes('relayReason') && app.includes('relay_error'), 'PlayerView + App.svelte');
check('relay timeout cools down per source and play_open clears it', relayRs.includes('COOLDOWN_TTL_MS') && relayRs.includes('cooldown_lookup') && relayRs.includes('if err.kind == "timeout"') && relayRs.includes('pub fn clear_cooldowns()') && playerRs.includes('crate::relay::clear_cooldowns();') && playerRs.includes('fn load_into_current'), 'relay.rs cooldown + player.rs play_open reset (load keeps it)');
check('player banner sits above controls in fixed slot', playerView.includes('banner-slot') && playerView.includes('playerBanner') && playerView.includes('grid-template-rows: 56px minmax(0, 1fr) auto 68px') && playerView.includes('grid-template-rows: 44px auto auto 64px minmax(0, 1fr)') && !playerView.includes('top: 64px'), 'banner outside native video, single slot');
check('play_open resolves outside player lock', playerRs.includes('enum Slot') && playerRs.includes('StartClaim') && playerRs.includes('Slot::Starting(token)') && playerRs.includes('fn load_into_current') && playerRs.includes('fn close_player_resources'), 'Starting slot + lock-free resolve for open/load');
check('stop cancels in-flight load and recovery counter restarts per episode', playerRs.includes('让它的取消检查点立刻收手') && playerView.split('recoveryAttempt = 0;').length - 1 >= 2, 'stop bumps PLAY_GEN; liveFault resets attempt');
const shellCss = read('src/shell.css');
const actionIcon = read('src/lib/components/ActionIcon.svelte');
check('recents can be removed and stay out of exports', playlistImport.includes('removeRecent') && playlistImport.includes('clearRecents') && playlistImport.includes('清空记录') && playlistImport.includes('isHiddenRecentPath') && settingsStore.includes('isHiddenRecentPath') && read('src/lib/stores/settingsBackup.ts').includes('recents: []') && read('src/lib/stores/settingsBackup.ts').includes('delete pl.recents'), 'PlaylistImport + settingsBackup + settingsStore');
check('error terminal shows 出错 instead of 已结束', playerView.includes("error ? '出错'") && playerView.includes('statusText') && shellCss.includes('.v-pill.err') && playerView.includes("error ? '无法播放' : '播放结束'"), 'PlayerView status pill + placeholder');
check('no color-mix stays in component styles', !read('src/lib/components/SettingsView.svelte').includes('color-mix(in') && !read('src/lib/components/StateMemoryDemo.svelte').includes('color-mix(in') && !read('src/lib/components/ThemeDemo.svelte').includes('color-mix(in') && shellCss.includes('--accent-soft:') && shellCss.includes('--accent-edge:'), 'shell.css explicit rgba tokens');
check('views drop css clamp()', !stripCssComments(read('src/lib/components/FluxField.svelte')).includes('clamp(') && !stripCssComments(read('src/lib/components/ChronoRail.svelte')).includes('clamp('), 'min/max-height fallback');
check('top bar info and theme icons are inline svg', !app.includes('>ⓘ</button>') && !app.includes('>◐</button>') && app.includes('<UiIcon name="info"') && app.includes('<UiIcon name="theme"') && read('src/lib/components/UiIcon.svelte').includes('cx="12" cy="7.9"') && read('src/lib/components/UiIcon.svelte').includes('M12 3.5a8.5 8.5 0 0 1 0 17z'), 'App.svelte + UiIcon.svelte');
check('media tracks use --track-bg token', playerView.split('background: var(--track-bg)').length - 1 >= 2 && shellCss.includes('--track-bg: var(--surface-3)'), 'PlayerView + shell.css');
check('control bar centers play and puts other actions on symmetric sides', actionIcon.includes('d="M3 12 11.5 5.5v13z"') && actionIcon.includes('d="M21 12 12.5 5.5v13z"') && playerView.includes('.center-act') && playerView.includes('"left center right";') && playerView.includes('.side .play.dim { opacity: 0.5; cursor: not-allowed; }') && playerView.includes('.side.left { grid-area: left; justify-content: flex-end; }') && playerView.includes('.side.right { grid-area: right; justify-content: flex-start; }') && playerView.includes('grid-template-areas: "center t1 seek t2";'), 'ActionIcon + PlayerView');

// 控制条左翼按钮排序（§三十七）：由外到内 音轨 → 字幕 → 静音 → 音量 → 上一个 / 后退 10s，传输键紧贴中间主键。
const leftWingAt = playerView.indexOf('<div class="side left"');
const leftWingEnd = playerView.indexOf('<div class="center-act">', leftWingAt);
const leftWingMarkup = playerView.slice(leftWingAt, leftWingEnd);
const leftWingOrder = ['kind="audio"', 'kind="sub"', 'aria-label="静音"', 'class="vol"', '{#each leftActions'];
const leftWingIdx = leftWingOrder.map((t) => leftWingMarkup.indexOf(t));
check('control bar left wing orders tracks -> mute -> volume -> prev/back toward the play key',
  leftWingAt > 0 && leftWingIdx.every((i) => i >= 0) && leftWingIdx.every((i, k) => k === 0 || i > leftWingIdx[k - 1]),
  'PlayerView：左翼由外到内 音轨/字幕 → 静音/音量 → 上一个/后退 10s，传输键紧贴中间播放键');

check('AI tools collapse into one control-bar button opening a banner-slot bar',
  playerView.includes('class="banner v-banner ai-bar" role="group" aria-label="AI 字幕与翻译"') &&
  playerView.includes('aria-label="AI 字幕与翻译"') &&
  playerView.includes('class:on={aiAnyOn || aiBarOpen}') &&
  playerView.includes('const aiAnyOn = $derived(bilingual.on || liveDual.on || liveAsr.on || liveVoice.on);') &&
  playerView.includes('aria-label="音频转译"') && playerView.includes("{@render aiIco('asr')}转译</button>") &&
  playerView.includes('aria-label="直播双轨"') && playerView.includes("{@render aiIco('dual')}双轨</button>") &&
  playerView.includes('aria-label="语音识别流"') && playerView.includes("{@render aiIco('stream')}识别</button>") &&
  playerView.includes('aria-label="声音翻译"') && playerView.includes("{@render aiIco('voice')}配音</button>") &&
  playerView.includes('aria-label="实时双语字幕"') && playerView.includes("{@render aiIco('bilingual')}{bilingualLabel}</button>") &&
  playerView.includes("{#snippet aiIco(kind: 'bilingual' | 'asr' | 'dual' | 'stream' | 'voice')}") &&
  playerView.includes('  .bi-ico {') &&
  !playerView.includes("'双轨 开'") && !playerView.includes("'识别 开'") && !playerView.includes("'配音 开'") &&
  !playerView.includes(">音频转译</button>") && !playerView.includes('<span>AI</span>') &&
  !playerView.includes('class="tools"') &&
  playerView.includes('.banner-slot .banner.ai-bar') &&
  playerView.includes('  .ct-btn {') &&
  playerView.includes('min-width: 80px'),
  'PlayerView：五个 AI 功能收进单键 AI → banner 槽工具条；右翼新增画中画/倍速/流信息/全屏');

check('new control buttons: pip, speed cycle, stream info, fullscreen in right wing',
  playerView.includes("sendCtrl('pip', { value: !pipOn })") &&
  playerView.includes("event.topic === 'player:pip'") &&
  playerView.includes('class="pip-bar"') &&
  playerView.includes('.player.pip') &&
  playerView.includes('const SPEED_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2];') &&
  playerView.includes("sendCtrl('speed', { value: next })") &&
  playerView.includes('{speedLabel}') &&
  playerView.includes('const speedNow = $derived(snap?.speed && snap.speed > 0 ? snap.speed : 1);') &&
  playerView.includes('class="banner v-banner stream-info"') &&
  playerView.includes('video_codec') && playerView.includes('cache_seconds') &&
  playerView.includes('aria-label="切换全屏"') &&
  playerView.includes('class="v-btn ghost sm pf pf-mobile focus-corner"') &&
  playerView.split('class="ct-ico"').length - 1 >= 4 &&
  !playerView.includes('>画中画</button>') && !playerView.includes('>流信息</button>') &&
  playerView.includes('const speedLabel = $derived(`${Number(speedNow.toFixed(2))}×`);') &&
  playerView.includes('  .ct-ico {') &&
  playerView.includes("const shortCodec = (c: string): string => c.split(' / ')[0].split(' (')[0].trim();"),
  'PlayerView + shell Snapshot：pip/speed/stream/fullscreen（图标按钮：pip/表盘/信息/星形；编解码短名）');

check('volume slider is vertical and live hides seek row',
  playerView.includes('writing-mode: vertical-lr;') && playerView.includes('direction: rtl;') &&
  playerView.includes('width: 18px;') && playerView.includes('height: 34px;') &&
  playerView.includes('const liveNow = $derived(isLivePlayback(activeUrl));') &&
  playerView.includes('class:no-seek={liveNow}') &&
  playerView.includes('{#if !liveNow}') &&
  playerView.includes('.controls.no-seek {'),
  'PlayerView：竖向音量 + 直播无假进度');

// 11. 播放页最大化 / 媒体抽屉 / 直播红点 / 调台横幅 / 沉浸自动隐藏 / 交互 OSD
const liveRecoveryTs = read('src/lib/stores/liveRecovery.ts');
const favoritesTs = read('src/lib/stores/favoritesStore.ts');
check('live judgement is decided by file type / protocol (isLiveSource)',
  liveRecoveryTs.includes('export function isLiveSource(url: string): boolean') &&
  liveRecoveryTs.includes("if (scheme === 'rtsp' || scheme === 'rtmp' || scheme === 'rtmps' || scheme === 'udp' || scheme === 'rtp') return true;") &&
  liveRecoveryTs.includes('mp4|m4v|mkv|avi|mov|wmv|webm|mpg|mpeg|m2ts|mp3|flac|wav|aac|m4a|ogg|opus|wma') &&
  liveRecoveryTs.includes('.m3u8/.flv/.ts'),
  'liveRecovery.ts: 网络 .m3u8/.flv/.ts 或 rtsp/rtmp 流=直播，常见点播扩展/本地路径=点播');

check('live/vod is decided once by playbackKind (declared vod wins over URL)',
  liveRecoveryTs.includes('export function playbackKind(url: string, vodDeclared = false, itemKind?: string | null): PlaybackKind') &&
  liveRecoveryTs.includes('export function kindDeclaresVod(itemKind?: string | null): boolean') &&
  !liveRecoveryTs.includes('export function isLiveUrl(') &&
  playerView.includes('function isLivePlayback(url: string = activeUrl): boolean') &&
  playerView.includes("return playbackKind(url, ctx.watch === 'vod', ctx.kind) === 'live';") &&
  playerView.includes("if (isLivePlayback(activeUrl)) liveFault('直播线路已中断');") &&
  playerView.includes('if (isLivePlayback(activeUrl)) liveFault(message);') &&
  playerView.includes('if (!payload.underrun || !isLivePlayback(activeUrl) || !ready || recovering) return;') &&
  playerView.includes('const liveNow = $derived(isLivePlayback(activeUrl));') &&
  !playerView.includes('isLiveUrl') && !playerView.includes('const isLive = $derived'),
  'PlayerView + liveRecovery：eof/error/欠载/进度行同一口径；声明点播优先于扩展名，上游类型只往点播拉');

const clipboardTs = read('src/lib/clipboard.ts');
check('shared clipboard helper: Clipboard API with execCommand fallback',
  clipboardTs.includes('export async function copyText(text: string): Promise<boolean>') &&
  clipboardTs.includes("document.execCommand('copy')") &&
  app.includes("import { copyText } from './lib/clipboard';") &&
  read('src/lib/components/PlaylistImport.svelte').includes("import { copyText } from '../clipboard';") &&
  !read('src/lib/components/PlaylistImport.svelte').includes('function writeClipboard'),
  'clipboard.ts：日志复制与播放列表共用同一回退链');

check('settings config size uses shared fmtBytes (single unit vocabulary)',
  read('src/lib/components/SettingsView.svelte').includes("import { fmtBytes } from '../format';") &&
  read('src/lib/components/SettingsView.svelte').includes('fmtBytes($pluginConfigs[p.id].bytes)') &&
  !read('src/lib/components/SettingsView.svelte').includes('function sizeText'),
  'SettingsView：已存配置体积改用 format.ts::fmtBytes');

check('live pill shows blinking solid red dot only while playing',
  playerView.includes('{#snippet livePill()}') &&
  playerView.includes('<i class="live-dot" aria-hidden="true"></i>直播') &&
  playerView.includes('class:playing={livePlaying}') &&
  playerView.includes('const livePlaying = $derived(ready && !!snap && !snap.paused && !ended && !error && !recovering);') &&
  playerView.includes('.v-pill.live.playing .live-dot { opacity: 1; animation: live-blink 1.2s ease-in-out infinite; }') &&
  playerView.includes('@keyframes live-blink') &&
  playerView.includes('prefers-reduced-motion: reduce') &&
  playerView.includes('{@render livePill()}'),
  'PlayerView：直播徽标（文件类型决定）+ 播放时闪烁实心红点');

check('media drawer: channels / local files / favorites / recent, in-place load',
  playerView.includes("type DrawerTab = 'channels' | 'local' | 'favorites' | 'recent';") &&
  playerView.includes("{ id: 'channels', label: '频道' }") &&
  playerView.includes("{ id: 'local', label: '本地文件' }") &&
  playerView.includes("{ id: 'favorites', label: '收藏' }") &&
  playerView.includes("{ id: 'recent', label: '最近观看' }") &&
  playerView.includes('class="media-drawer"') &&
  playerView.includes('async function playFromDrawer(item: DrawerItem)') &&
  playerView.includes("bridge.sendCommand<{ items?: Array<{ url?: string; title?: string; group?: string }> }>('local_scan', { path: p })") &&
  playerView.includes('startMs: resumeMs(w), watch: ') &&
  playerView.includes('void loadWatchHistory(50);') &&
  playerView.includes("watchEnd(false);") &&
  playerView.includes('pendingResumeMs > 0') &&
  favoritesTs.includes('export function toggleFavorite(') &&
  favoritesTs.includes("const KEY = 'fluxhub.player.favorites';") &&
  favoritesTs.includes('export function removeFavorite(') &&
  playerView.includes("{#each drawerChannels as it, i (it.url + '#' + i)}") &&
  playerView.includes('class="md-groups" role="listbox" aria-label="频道分组"') &&
  playerView.includes("const groupList = $derived.by(() => {") &&
  playerView.includes('const drawerChannels = $derived.by(() => {') &&
  playerView.includes('const channelQueryNorm = $derived(channelQuery.trim().toLowerCase());') &&
  playerView.includes('{#each favShown as f, i (f.url)}') &&
  playerView.includes("{#each watchItems as w, i (w.url + '#' + i)}") &&
  !playerView.includes('{#each channelItems as it (it.id)}') &&
  playerView.includes('.md-tabs {\r\n    flex: 0 0 auto;'),
  'PlayerView + favoritesStore：四类资源原地 load，续播首帧再 seek；抽屉列表 key 用 url#序号防 each_key_duplicate，标签栏 flex 不收缩防裁字');
check(
  'favorite star lives on each playlist row right side (not in player top bar)',
  !playerView.includes('class:star-on={isFavNow}') &&
    !playerView.includes('onclick={() => toggleFavorite(activeUrl, title)}') &&
    playerView.includes('在「播放列表」每条频道右侧点星标') &&
    playlistImport.includes("import { favorites, toggleFavorite } from '../stores/favoritesStore';") &&
    playlistImport.includes('{@const fav = favUrls.has(item.url)}') &&
    playlistImport.includes('class="fav-btn"') &&
    playlistImport.includes('aria-pressed={fav}') &&
    playlistImport.includes('toggleFavorite(item.url, item.title || item.url)') &&
    playlistImport.includes('grid-template-columns: 28px 32px minmax(0, 1fr) auto;') &&
    playlistImport.includes('.fav-btn.on svg { fill: currentColor; }') &&
    playlistImport.includes('grid-template-columns: 20px 28px minmax(0, 1fr) auto; align-items: start;') &&
    playlistImport.includes('grid-template-columns: 20px 28px minmax(0, 1fr) auto; column-gap: 7px;'),
  'PlayerView 顶栏去掉收藏星标；PlaylistImport 每条频道右侧常显星标（aria-pressed，点击切换 favoritesStore，行布局 4 列 auto 含手机选中态）',
);

check('favorites drawer supports search, count meta and armed clear-all',
  playerView.includes('const favShown = $derived.by(') &&
    playerView.includes('搜索收藏标题或地址') &&
    playerView.includes('清空全部收藏') &&
    playerView.includes('const f = favShown[listIdx];') &&
    playerView.includes('if (drawerTab === \'favorites\') return favShown.length;') &&
    read('src/lib/stores/favoritesStore.ts').includes('export function clearFavorites(): void') &&
    playerView.includes('class="md-fav-current focus-corner"') &&
    playerView.includes('function toggleCurrentFavorite(): void') &&
    playerView.includes('已收藏当前') &&
    playerView.includes('.md-fav-current.on {') &&
    playerView.includes('<FavoritesBackupTools />') &&
    read('src/lib/components/FavoritesBackupTools.svelte').includes('function exportFavoritesFile(): void') &&
    read('src/lib/components/FavoritesBackupTools.svelte').includes('async function pickFavoritesFile(event: Event): Promise<void>') &&
    read('src/lib/components/FavoritesBackupTools.svelte').includes('导出收藏') &&
    read('src/lib/components/FavoritesBackupTools.svelte').includes('导入收藏') &&
    read('src/lib/stores/favoritesStore.ts').includes('export function exportFavoritesJson(): string') &&
    read('src/lib/stores/favoritesStore.ts').includes('export function importFavorites(raw: unknown): FavoritesImportResult') &&
    playlistImport.includes('{@const fav = favUrls.has(item.url)}'),
  'PlayerView + FavoritesBackupTools + favoritesStore：收藏面板支持标题/地址搜索、计数、二次确认清空、收藏当前、JSON 备份导入导出（去重合并）；播放列表行内收藏用 Set O(1) 查询',
);

check('playlist favorites-only filter narrows list, group counts and queue consistently',
  playlistImport.includes('let favOnly = $state(restored?.favOnly ?? false);') &&
    playlistImport.includes("class=\"v-btn sm fav-toggle\"") &&
    playlistImport.includes('setFavOnly(!favOnly)') &&
    playlistImport.includes('showAllFromFavEmpty') &&
    playlistImport.includes('favOnly,') &&
    read('src/lib/stores/playlistModel.ts').includes('favoriteUrls?: Set<string> | null') &&
    read('src/lib/stores/playlistModel.ts').includes('if (favoriteUrls && !favoriteUrls.has(item.url)) continue;') &&
    read('src/lib/stores/playlistSession.ts').includes('favOnly?: boolean;'),
  'PlaylistImport + playlistModel + playlistSession：收藏筛选与分组计数/搜索/队列同口径，空态可一键回全部',
);

check('playlist reload preserves filters/selection and reports added/removed counts',
  playlistImport.includes('async function reloadCurrent(): Promise<void>') &&
    playlistImport.includes('const canReload = $derived(') &&
    playlistImport.includes('重新加载') &&
    playlistImport.includes('planPlaylistReload(') &&
    read('src/lib/stores/playlistReload.ts').includes('新增 +${added} / 移除 -${removed}') &&
    playlistImport.includes("applyResult(result, urlImport ? 'url' : 'm3u')") &&
    playlistImport.includes("applyResult(result, 'local')") &&
    playlistImport.includes("applyResult(result, 'file')") &&
    read('src/lib/stores/playlistSession.ts').includes("export type PlaylistSourceKind = 'm3u' | 'local' | 'url' | 'file' | 'download';") &&
    read('src/lib/stores/playlistSession.ts').includes('sourceKind?: PlaylistSourceKind;'),
  'PlaylistImport + playlistSession：重新读取当前 m3u/目录，保留分组/搜索/排序/收藏/选中，失败保留旧列表',
);

check('P1 tooling: pet-tts asset preflight and playlist benchmark are wired',
  has('scripts/verify-pet-tts-assets.mjs') &&
    read('scripts/verify-pet-tts-assets.mjs').includes('windows-shell') &&
    read('scripts/verify-pet-tts-assets.mjs').includes('tauri.conf.json') &&
    has('scripts/bench-playlist.mjs') &&
    read('scripts/bench-playlist.mjs').includes('buildPlaylistView') &&
    read('package.json').includes('"verify:pet-tts-assets"') &&
    read('package.json').includes('"bench:playlist"'),
  'verify-pet-tts-assets：校验 tools/pet-tts 6 文件与 tauri resources；bench-playlist：5000/10000 条模型基准可复现',
);

check('P2: settings backup includes favorites, drawer a11y/keyboard fixes and store probes are wired',
  read('src/lib/components/SettingsView.svelte').includes('buildSettingsBackup($settings, $favorites, __APP_VERSION__, undefined, $playlistLibrary)') &&
    read('src/lib/components/SettingsView.svelte').includes('parseSettingsBackup(JSON.parse(text))') &&
    read('src/lib/components/SettingsView.svelte').includes('importFavorites(p.favorites)') &&
    read('src/lib/stores/settingsBackup.ts').includes('export function buildSettingsBackup(') &&
    read('src/lib/stores/settingsBackup.ts').includes('favoritesInvalid') &&
    read('src/lib/stores/playlistReload.ts').includes('export function planPlaylistReload(') &&
    read('src/lib/components/PlaylistImport.svelte').includes('planPlaylistReload(') &&
    playerView.includes('let drawerBtnEl = $state<HTMLButtonElement | null>(null);') &&
    playerView.includes('bind:this={drawerBtnEl}') &&
    playerView.includes("const onControl = !!t && !!t.closest('button, a[href], [role=\"button\"], [role=\"switch\"], [role=\"slider\"]');") &&
    playerView.includes('if ((e.key === \'Enter\' || e.key === \' \') && onControl) return;') &&
    playerView.includes('aria-label={isFavNow ? `已收藏当前播放，点击取消收藏：${title || activeUrl}` : `收藏当前播放：${title || activeUrl}`}') &&
    playerView.includes('aria-label={clearFavArmed ? \'确认清空全部收藏\' : \'清空全部收藏（需再点一次确认）\'}') &&
    read('src/lib/components/FavoritesBackupTools.svelte').includes('tabindex="-1"') &&
    read('src/lib/components/FavoritesBackupTools.svelte').includes('role="group" aria-label="收藏备份"') &&
    playerView.includes('aria-hidden="true">{title || activeUrl}</span>') &&
    read('src/lib/components/FavoritesBackupTools.svelte').includes('aria-live="polite"') &&
    has('scripts/stores-probe.mjs') &&
    read('scripts/stores-probe.mjs').includes('planPlaylistReload') &&
    read('package.json').includes('"probe:stores"'),
  'P2：设置导出附收藏、导入独立校验去重合并；抽屉按钮 Enter/空格原生激活+关闭回焦+aria 名称完整；store 纯逻辑探针可跑',
);

check('P3: favorites backup tools extracted into standalone component, README baseline synced',
  has('src/lib/components/FavoritesBackupTools.svelte') &&
    read('src/lib/components/FavoritesBackupTools.svelte').includes('favoritesImportNote(res)') &&
    read('src/lib/stores/favoritesStore.ts').includes('export function favoritesImportNote(') &&
    playerView.includes('<FavoritesBackupTools />') &&
    readmeBaseline() &&
    readmeBaseline() &&
    read('README.md').includes('probe-stores') &&
    readmeBaseline(),
  'P3：收藏备份工具条拆为 FavoritesBackupTools，导入提示文案抽到 favoritesStore；README 基线已同步当前实测值',
);

check('R3: shared download helper (mounted anchor + deferred revoke) and backup import size/structure guards',
  (() => {
    const dl = read('src/lib/download.ts');
    const settingsView = read('src/lib/components/SettingsView.svelte');
    const favTools = read('src/lib/components/FavoritesBackupTools.svelte');
    const themeDemo = read('src/lib/components/ThemeDemo.svelte');
    const settingsBackup = read('src/lib/stores/settingsBackup.ts');
    const pluginStore = read('src/lib/stores/pluginStore.ts');
    return dl.includes('export function downloadBlob(') &&
      dl.includes('export function downloadJson(') &&
      dl.includes('document.body.appendChild(a)') &&
      dl.includes('setTimeout(() => URL.revokeObjectURL(url), REVOKE_DELAY_MS)') &&
      settingsView.includes("import { downloadJson } from '../download';") &&
      settingsView.includes("downloadJson('fluxhub-settings.json'") &&
      settingsView.includes("downloadJson('fluxhub-config.json'") &&
      settingsView.includes('settingsBackupSizeError(file.size)') &&
      settingsView.includes('PLUGIN_BACKUP_MAX_BYTES') &&
      settingsView.includes('不是 FluxHub 插件配置备份（应为 JSON 对象）') &&
      favTools.includes("import { downloadBlob } from '../download';") &&
      favTools.includes("downloadBlob('fluxhub-favorites.json'") &&
      themeDemo.includes("import { downloadJson } from '../download';") &&
      themeDemo.includes('downloadJson(`fluxhub-theme-${$theme}.json`') &&
      !settingsView.includes('URL.revokeObjectURL(') &&
      !favTools.includes('URL.revokeObjectURL(') &&
      !themeDemo.includes('URL.revokeObjectURL(') &&
      settingsBackup.includes('export const SETTINGS_BACKUP_MAX_BYTES') &&
      settingsBackup.includes('export function settingsBackupSizeError(') &&
      pluginStore.includes('export const PLUGIN_BACKUP_MAX_BYTES');
  })(),
  'R3：download.ts 统一挂载锚点+延迟 revoke 替换 4 处手写下载；设置/插件备份导入先校验体积与 JSON 对象结构',
);

check('R4: TTS cache tests isolated from real LOCALAPPDATA cache; main shell sweeps stale foreign temp files',
  (() => {
    const neuralTts = read('windows-shell/src/neural_tts.rs');
    const petTts = read('pet-shell/src/tts.rs');
    const tts = read('windows-shell/src/tts.rs');
    return neuralTts.includes('fn synth_to_wav_in(') &&
      neuralTts.includes('synth_to_wav_in("语音播报测试", "neural:soft", 1.25, 50, Some(&dir))') &&
      !neuralTts.includes('cache_file_path(&cache_dir(), &key).is_file()') &&
      petTts.includes('fn synth_in(') &&
      petTts.includes('synth_in("我没听清呀，靠近一点再说一次好吗？", "soft", Some(&dir))') &&
      petTts.includes('assert_eq!(again["cached"], true);') &&
      tts.includes('const ORPHAN_TEMP_MAX_AGE: Duration = Duration::from_secs(24 * 3600);') &&
      tts.includes('fn is_tts_temp_name(') &&
      tts.includes('fn cleanup_removes_own_temp_and_only_stale_foreign_temps()') &&
      readmeBaseline();
  })(),
  'R4：神经/宠物 TTS 真实合成测试改用临时缓存目录（不污染用户 tts-cache）；主壳清理本进程临时文件并顺带清 24h 前的他进程孤儿',
);

// 插件市场打磨（第五轮）：仓库 13 个包全部有展示元数据；浏览条件跨视图保留；
// 仓库加载防陈旧覆盖 + 失败可重试；确认条互斥；详情关闭回焦；空态一键清筛选。
check('R5: market catalog covers all repo packages, keeps query across views, guards stale/confirm/focus',
  (() => {
    const repoRs = read('src-tauri/src/shell/market_repo.rs');
    const repoIds = [...new Set([...repoRs.matchAll(/"(com\.acme\.[a-z0-9-]+)"/g)].map((m) => m[1]))];
    const marketView = read('src/lib/components/MarketView.svelte');
    const session = read('src/lib/stores/marketSession.ts');
    return repoIds.length === 13 &&
      repoIds.every((id) => marketView.includes(`'${id}': {`)) &&
      session.includes('export function defaultMarketQuery(') &&
      session.includes('export function normalizeMarketQuery(') &&
      session.includes('export function rememberMarketQuery(') &&
      session.includes('export const marketQuery = writable<MarketQuery>(') &&
      marketView.includes("from '../stores/marketSession'") &&
      marketView.includes('const restoredQuery = get(marketQuery);') &&
      marketView.includes('rememberMarketQuery({ category: cat, text, sort, filter });') &&
      marketView.includes('const seq = ++repoSeq;') &&
      marketView.includes('if (seq !== repoSeq) return;') &&
      marketView.includes('if (seq === repoSeq) repoLoading = false;') &&
      marketView.includes('disabled={repoLoading}>重新加载</button>') &&
      marketView.includes("notify('请先处理上方的安装确认条（确认或取消），再操作其他插件', true);") &&
      marketView.includes('if (busy || pending) {') &&
      marketView.includes('let detailReturn: HTMLElement | null = null;') &&
      marketView.includes('function rememberDetailTrigger(): void {') &&
      marketView.includes('function closeDetail(restoreFocus = true): void {') &&
      marketView.includes('closeDetail(false);') &&
      marketView.includes('onclick={() => closeDetail()}') &&
      marketView.includes('function resetFilters(): void {') &&
      (marketView.match(/onclick=\{\(\) => resetFilters\(\)\}/g) || []).length === 2 &&
      read('README.md').includes('13 个真实 `.fxp`');
  })(),
  'R5：13 个仓库包均有 INDEX_COPY；marketSession 保留搜索/分类/排序/筛选；repoSeq 防陈旧覆盖+重试、确认条互斥、详情回焦、空态清筛选',
);

// 插件市场宿主扫描缓存（第六轮）：编译期仓库列表只解析/摘一次；本机目录源按文件指纹缓存扫描，
// 文件变化自动重扫；市场分类计数改为一次遍历 derived。
check('R6: host repo/local scan caches + single-pass market category counts',
  (() => {
    const repoRs = read('src-tauri/src/shell/market_repo.rs');
    const localRs = read('src-tauri/src/shell/local_repo.rs');
    const view = read('src/lib/components/MarketView.svelte');
    return repoRs.includes('static LIST_CACHE: OnceLock<Vec<RepoPackageInfo>> = OnceLock::new();') &&
      repoRs.includes('LIST_CACHE.get_or_init(build_list).clone()') &&
      repoRs.includes('fn list_is_cached_and_covers_all_embedded_packages()') &&
      localRs.includes('struct ScanCache {') &&
      localRs.includes('static SCAN_CACHE: OnceLock<Mutex<Option<ScanCache>>> = OnceLock::new();') &&
      localRs.includes('fn list_cached(dir: &Path, excluded: &[String]) -> Vec<LocalPackage> {') &&
      localRs.includes('Some(d) => list_cached(&d, excluded),') &&
      localRs.includes('files: sigs,') &&
      localRs.includes('fn cached_list_reuses_scan_and_invalidates_on_file_change()') &&
      localRs.includes('本地仓库已上架的 13 个') &&
      view.includes('let categoryCounts = $derived.by(() => {') &&
      view.includes('return key === null ? demo.length + localEntries.length : (categoryCounts.get(key) ?? 0);');
  })(),
  'R6：market_repo::list 静态 OnceLock 缓存；local_repo 目录指纹缓存（排除名单过滤不污染缓存）；市场分类计数一次遍历',
);

// 下载链路健壮性（第七轮）：三引擎同名落盘自动避让、线程启动前取消不回写状态、面板轮询只认最新响应。
check('R7: downloads dedupe save paths, honor pre-spawn cancel, and poll only the latest list refresh',
  (() => {
    const ext = read('windows-shell/src/external_task.rs');
    const dl = read('windows-shell/src/download.rs');
    const flux = read('windows-shell/src/fluxdown.rs');
    const gal = read('windows-shell/src/gallery_dl.rs');
    const panel = read('src/lib/components/DownloadPanel.svelte');
    return ext.includes('pub fn reserved_paths(&self) -> Vec<PathBuf>') &&
      ext.includes('pub fn unique_save_path(path: PathBuf, reserved: &[PathBuf]) -> PathBuf') &&
      ext.includes('fn unique_save_path_avoids_existing_and_reserved_paths()') &&
      dl.includes('external_task::unique_save_path(base_path, &mgr.reserved_paths())') &&
      dl.includes('if task.state() == State::Cancelled || task.cancel.load(Ordering::SeqCst) {') &&
      dl.includes('fn run_task_ignores_pre_cancelled_task()') &&
      dl.includes('fn same_name_downloads_get_unique_paths()') &&
      dl.includes('g.tasks.retain(|x| x.id != id);') &&
      flux.includes('external_task::unique_save_path(save_path, &mgr.reserved_paths())') &&
      !flux.includes('fn unique_path(') &&
      flux.includes('fn run_task_ignores_pre_cancelled_task()') &&
      flux.includes('fluxhub::elog!("[fluxdown] cancelled id={}（启动前已取消）", task.id);') &&
      gal.includes('g.tasks.retain(|x| x.id != id);') &&
      panel.includes('let refreshSeq = 0;') &&
      panel.includes('async function fetchList(cmd: string, seq: number)') &&
      panel.includes('const seq = ++refreshSeq;') &&
      panel.includes('if (!alive || seq !== refreshSeq) return;') &&
      panel.includes('if (seq === refreshSeq && cmd === \'download_list\')') &&
      readmeBaseline();
  })(),
  'R7：直链/FluxDown 落盘路径按磁盘+在途任务去重（同名追加 -1/-2）；启动线程前已取消不再重置取消位/拉起进程；spawn 失败回收任务；下载面板 refreshSeq 防陈旧覆盖',
);

// 设置页左栏分组导航（第八轮）：桌面常驻吸顶分组目录、快速跳转+滚动高亮；窄屏收起为可展开条；
// 搜索/只看已改时按卡片命中过滤分组并回落高亮。
check('R8: settings left column group nav with scroll spy and compact collapse',
  (() => {
    const sv = read('src/lib/components/SettingsView.svelte');
    return sv.includes("type NavGroupId = 'appearance' | 'playback' | 'voice' | 'pet' | 'reader' | 'translation' | 'plugin' | 'storage';") &&
      sv.includes("const SETTINGS_GROUPS: Array<{ id: NavGroupId; label: string }> = [") &&
      sv.includes('class="settings-layout"') &&
      sv.includes('class="settings-nav-wrap"') &&
      sv.includes('id="settings-nav-list"') &&
      sv.includes('aria-label="设置分组"') &&
      sv.includes('function jumpToGroup(id: NavGroupId): void {') &&
      sv.includes('function animateScroll(host: HTMLElement, to: number): void {') &&
      sv.includes('function resolveScrollHost(): HTMLElement | null {') &&
      sv.includes('host.scrollTop = from + delta * eased;') &&
      sv.includes("aria-current={activeGroup === g.id ? 'location' : undefined}") &&
      sv.includes('function updateActiveGroup(): void {') &&
      sv.includes('function onSettingsScroll(): void {') &&
      sv.includes("scrollHost?.addEventListener('scroll', onSettingsScroll, { passive: true });") &&
      sv.includes("scrollHost?.removeEventListener('scroll', onSettingsScroll);") &&
      sv.includes("root.querySelectorAll<HTMLElement>('.settings-cards > .card')") &&
      !sv.includes("root.querySelectorAll<HTMLElement>(':scope > .card')") &&
      sv.includes('groupHits = nextGroupHits;') &&
      sv.includes('const filtering = $derived(!!query.trim() || onlyChanged);') &&
      sv.includes('aria-expanded={navCompactOpen}') &&
      sv.includes('aria-controls="settings-nav-list"') &&
      sv.includes('bind:this={navToggle}') &&
      sv.includes("aria-label={`分组导航，当前 ${activeNavLabel}`}") &&
      sv.includes('data-group={g.id}') &&
      sv.includes('onkeydown={(e) => onNavKeydown(e, g.id)}') &&
      sv.includes('function onNavKeydown(e: KeyboardEvent, id: NavGroupId): void {') &&
      sv.includes("const GROUP_MEMORY_KEY = 'fluxhub.settings.group';") &&
      sv.includes('function readRememberedGroup(): NavGroupId | null {') &&
      sv.includes('function rememberGroup(id: NavGroupId): void {') &&
      sv.includes('function cancelJumpScroll(): void {') &&
      sv.includes("scrollHost?.addEventListener('wheel', cancelJumpScroll, { passive: true });") &&
      sv.includes('aria-label={filtering') &&
      sv.includes('if (nid && nid !== id) jumpToGroup(nid);') &&
      sv.includes('grid-template-columns: 176px minmax(0, 1fr);') &&
      sv.includes('@media (max-width: 1279px)') &&
      sv.includes('.settings-nav.open { display: flex; }') &&
      sv.includes('min-height: var(--ctl-h);') &&
      readmeBaseline();
  })(),
  'R8：设置页左栏分组导航（外观/播放/语音播报/桌宠/阅读/翻译与 AI/插件/存储与诊断）；点击跳转+滚动高亮+已改/命中计数；窄屏收起为可展开条；搜索过滤同步分组命中',
);

// 全局左导航分组（第十轮）：分组可折叠并持久化、搜索按组命中计数、←/→/PgUp/PgDn 分组键控、
// 快捷键跳到折叠组自动展开、竖屏抽屉与手机「全部视图」同源分组。
check('R9: global left nav groups collapse, remember, and support group keyboard navigation',
  (() => {
    return app.includes("const NAV_COLLAPSE_KEY = 'fluxhub.nav.collapsed';") &&
      app.includes('function readCollapsedGroups(): string[] {') &&
      app.includes('let collapsedGroups = $state<string[]>(readCollapsedGroups());') &&
      app.includes('function toggleGroup(group: string): void {') &&
      app.includes('function expandGroup(group: string): void {') &&
      app.includes('let navGroupedAll = $derived(') &&
      app.includes('let railGrouped = $derived.by(() => {') &&
      app.includes('let railEntries = $derived.by(() => {') &&
      app.includes("type RailEntry = { key: string; group: string; kind: 'group' | 'item'; id?: ViewId };") &&
      app.includes('function onRailKey(e: KeyboardEvent, key: string) {') &&
      app.includes("if (e.key === 'PageDown' || e.key === 'PageUp') {") &&
      app.includes("if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {") &&
      app.includes('aria-expanded={!g.collapsed}') &&
      app.includes('id={`nav-grp-${g.gi}`}') &&
      app.includes('if (target) expandGroup(target.group);') &&
      app.includes('class="sheet-group"') &&
      (app.match(/\{#each navGroupedAll as g \(g\.group\)\}/g) ?? []).length >= 2 &&
      app.includes('.rail-group-btn {') &&
      app.includes('.sheet-group {') &&
      readmeBaseline();
  })(),
  'R9：左导航分组可折叠（localStorage 记忆）；折叠组显示隐藏数量与当前视图标记；←/→ 折叠展开、PgUp/PgDn 按组跳、Home/End、方向键统一 roving；快捷键进折叠组自动展开；竖屏抽屉与手机底部「全部视图」使用同一分组数据（顶栏搜索已升级为全局搜索，不再过滤左栏）',
);

// 导航与搜索细节（第十一轮）：搜索相关度排序+切走清空、折叠组隐藏计数/当前视图标记、
// 抽屉/手机全部视图打开滚到当前行并首选当前行、去插件设置可靠缓动滚动、状态栏分组键位提示。
check('R10: collapsed-group indicators, active-row modal scroll, reliable plugin scroll',
  (() => {
    return app.includes("if (query) query = '';") &&
      app.includes("'grp:'") &&
      app.includes('function scrollMainToElement(el: HTMLElement, offset = 8): void {') &&
      app.includes("const head = document.getElementById('grp-plugin');") &&
      app.includes('host.scrollTop = from + delta * (1 - Math.pow(1 - t, 3));') &&
      app.includes('active: g.items.some((n) => n.id === view)') &&
      app.includes("aria-label={`${g.group}，${g.count} 个视图，${g.collapsed ? '已折叠' : '已展开'}${g.active ? '，含当前视图' : ''}`}") &&
      app.includes('class="rg-active-dot"') &&
      app.includes('title={`${g.count} 个视图`}') &&
      app.includes("use:modalFocus={{ initial: '.drawer-row.active' }}") &&
      app.includes("use:modalFocus={{ initial: '.sheet-row.active' }}") &&
      app.includes("drawer === 'nav' ? '.nav-drawer .drawer-row.active' : '.sheet .sheet-row.active'") &&
      app.includes('<kbd>PgUp</kbd><kbd>PgDn</kbd><span>换组</span>') &&
      readmeBaseline();
  })(),
  'R10：切视图收口全局搜索；折叠分组显示隐藏数量与当前视图标记；竖屏抽屉/手机全部视图按当前行落焦并滚入视野；goSettingsPlugins 手写 rAF 缓动滚动；状态栏补 ←/→ 与 PgUp/PgDn 提示',
);

// R75：从节目单选台起播。EPG 插件只有时间与标题、手里没有任何地址，地址只能来自播放列表，
// 所以起播必须走「EPG 频道 → 播放列表条目」的既有匹配，再借遥控频道号那条落点，不另写一套起播。
check('R75: EPG grid tunes into a channel through the same channel-number path', (() => {
  const epg = read('src/lib/components/EpgGrid.svelte');
  return epg.includes("import { epgAirtimeHint, matchPlaylistForChannel } from '../stores/epgMatch';") &&
    epg.includes("import { switchToChannel } from '../stores/channelSwitch';") &&
    epg.includes("import { playlistSession } from '../stores/playlistSession';") &&
    epg.includes('let playTarget = $derived.by(() => {') &&
    // 时段闸门在纯函数里（probe:stores 真跑三种时段）；组件只负责把理由显示出来。
    epg.includes('const airtime = epgAirtimeHint(p, now);') &&
    epg.includes('if (airtime) return { item: null, no: null, why: airtime };') &&
    epg.includes('const hit = matchPlaylistForChannel({ id: p.channel_id, name }, items);') &&
    // R80：落点是「频道号」（按台折叠），不是条目序号——同台多线路只占一个号。
    epg.includes('const no = channelNoOf(items, hit);') &&
    epg.includes('await switchToChannel(t.no)') &&
    // 旧实现点「播放 / 回看」只弹一句「未关联回看源」，等于按钮没有功能；那条文案不该再出现。
    !epg.includes('未关联回看源');
}));

// EpgGrid 性能（第十二轮）：二维虚拟化 + 滚动状态节流 + 当前节目预缓存。
check('R11: EpgGrid renders visible rows and x-window only, batches scroll updates, caches current map',
  (() => {
    const epg = read('src/lib/components/EpgGrid.svelte');
    return epg.includes('let viewportW = $state(900);') &&
      epg.includes('let scrollLeftState = $state(0);') &&
      epg.includes('let sidebarRowsEl: HTMLDivElement | undefined = $state();') &&
      epg.includes('let currentByChannel = $derived.by(() => {') &&
      epg.includes('return currentByChannel.get(channelId);') &&
      epg.includes('let cellsByChannel = $derived.by(() => {') &&
      epg.includes("timeText: `${fmt(p.start_ms)}–${fmt(p.stop_ms)}`,") &&
      epg.includes('let rowCache = new Map<string, EpgRowView>();') &&
      epg.includes('const cacheKey = `${ch.id}:${row}`;') &&
      epg.includes('let visibleRows = $derived.by(() => {') &&
      epg.includes('if (cell.g.x + cell.g.width >= left && cell.g.x <= right) programmes.push(cell);') &&
      epg.includes("let selectedKey = $derived(selected ? key(selected) : '');") &&
      epg.includes('function onGridScroll(event: Event): void {') &&
      epg.includes('if (sidebarRowsEl) sidebarRowsEl.style.transform = `translateY(${-el.scrollTop}px)`;') &&
      epg.includes('const key = `${f}:${l}`;') &&
      epg.includes('const bx = Math.floor(el.scrollLeft / 30);') &&
      epg.includes('onscroll={onGridScroll}') &&
      epg.includes('bind:clientWidth={viewportW}') &&
      epg.includes('<div class="sidebar-rows" bind:this={sidebarRowsEl}>') &&
      epg.includes('{#each visibleRows as rowData (rowData.ch.id)}') &&
      epg.includes('{#each rowData.programmes as cell (cell.k)}') &&
      epg.includes('.sidebar-rows { position: absolute; inset: 0; will-change: transform; }') &&
      readmeBaseline();
  })(),
  'R11：节目单二维虚拟化（纵向可视行±3、横向视口±缓冲）；节目块几何/时间文案按频道预计算，行视图按「频道:绝对行号+横向窗口」缓存复用，纵向滚动只创建新进入行；滚动只在行窗口/30px 横向分桶变化时更新状态，左栏 transform 同步；当前节目预缓存 Map；模板不再逐行 find / 重复算几何/重复 fmt',
);

// 全局搜索（第十三轮）：顶栏跨模块统一搜索 + 键盘/手机入口 + 深跳目标视图。
check('R12: global search spans views, playlist, favorites, EPG, VOD, history, plugins, settings, sources, books',
  (() => {
    const model = read('src/lib/stores/globalSearchModel.ts');
    const index = read('src/lib/stores/globalSearch.ts');
    const playlist = read('src/lib/components/PlaylistImport.svelte');
    const market = read('src/lib/components/MarketView.svelte');
    const epg = read('src/lib/components/EpgGrid.svelte');
    return model.includes('export function searchGlobal(') &&
      model.includes('export const SETTINGS_SEARCH_INDEX: SettingsSearchSeed[] = [') &&
      model.includes('export const KIND_ORDER: GlobalKind[] =') &&
      model.includes("| { type: 'epg'; channelId: string; startMs?: number }") &&
      model.includes("| { type: 'book'; bookId: string; chapterId: string; offset: number }") &&
      index.includes('export const globalSearchIndex = derived(') &&
      index.includes("sendCommand<RepoSearchInfo[]>('plugin_repo_list')") &&
      index.includes('if (data !== lastPlaylistData) {') &&
      index.includes('export function epgSearchEntries(chs: EpgChannel[], progs: EpgProgramme[]): GlobalEntry[] {') &&
      index.includes('const minuteLabels = new Map<number, string>();') &&
      app.includes("const withEpg = gsearchOpen || query.trim() !== '';") &&
      app.includes('const epg = withEpg ? epgSearchEntries($epgChannels, $epgProgrammes) : NO_EPG_ENTRIES;') &&
      index.includes('export function requestGlobalJump') &&
      index.includes('export function takeGlobalJump') &&
      app.includes('const GLOBAL_VIEW_ENTRIES: GlobalEntry[] = NAV.map') &&
      app.includes('const globalResult = $derived.by(() => {') &&
      app.includes('KIND_META, KIND_ORDER, normalizeRecentQueries, pushRecentQuery, searchGlobal') &&
      app.includes('function onGlobalSearchKey(e: KeyboardEvent): void {') &&
      app.includes("} else if (e.key === 'Enter') {") &&
      app.includes('async function executeGlobalAction(action: GlobalAction): Promise<void> {') &&
      model.includes("| { type: 'favorite'; url: string; title: string }") &&
      read('src/lib/stores/playlistModel.ts').includes('export function planFavoriteJump(') &&
      index.includes("action: { type: 'favorite', url: f.url, title } satisfies GlobalAction,") &&
      index.includes("| { seq: number; kind: 'playlist'; query: string; url?: string }") &&
      app.includes("case 'favorite':") &&
      app.includes('requestGlobalJump({ kind: \'playlist\', query: action.title, url: action.url });') &&
      playlist.includes('const plan = planFavoriteJump(data?.items ?? null, j.url, j.query);') &&
      playlist.includes('if (pos >= 0) await focusRow(key, pos);') &&
      app.includes('async function goSettingsGroup(groupId: string): Promise<void> {') &&
      app.includes("requestGlobalJump({ kind: 'epg', channelId: action.channelId, startMs: action.startMs })") &&
      app.includes('void runVodSearch(action.query);') &&
      app.includes("id=\"phone-search-btn\"") &&
      app.includes('class="phone-search-layer"') &&
      app.includes('class="gsearch-panel" id="gsearch-panel" role="listbox"') &&
      app.includes('role="combobox"') &&
      app.includes('aria-autocomplete="list"') &&
      app.includes('class="gs-row focus-corner"') &&
      app.includes('{#each gsearchHl(item.title) as part}') &&
      model.includes('export const EXPANDED_SEARCH_LIMIT = 100;') &&
      model.includes('export function normalizeRecentQueries(raw: unknown): string[] {') &&
      model.includes('export function pushRecentQuery(list: string[], raw: string): string[] {') &&
      model.includes('titleLower: string;') &&
      model.includes('const title = entry.titleLower ?? entry.title.toLowerCase();') &&
      app.includes("const GSEARCH_RECENT_KEY = 'fluxhub.gsearch.recent';") &&
      app.includes('let gsearchExpanded = $state<GlobalKind | null>(null);') &&
      app.includes('class="gs-recent"') &&
      app.includes('onclick={clearRecentSearches}') &&
      app.includes('onclick={() => useRecentQuery(q)}') &&
      app.includes('class="gs-more"') &&
      app.includes('显示全部 {group.total} 条') &&
      app.includes('class="search-clear" aria-label="清空搜索词"') &&
      app.includes('onclick={clearSearchQuery}') &&
      app.includes('gsearchRecent = pushRecentQuery(gsearchRecent, picked);') &&
      app.includes('for (const e of list) counts.set(e.kind') &&
      app.includes('onpointerdown={onGlobalSearchPointer}') &&
      playlist.includes("if ($globalJump?.kind === 'playlist') {") &&
      playlist.includes("takeGlobalJump('playlist')") &&
      market.includes("if ($globalJump?.kind === 'market') {") &&
      market.includes("takeGlobalJump('market')") &&
      epg.includes("if ($globalJump?.kind === 'epg') {") &&
      epg.includes("takeGlobalJump('epg')") &&
      epg.includes('if ($epgChannels.length && globalFocusSeq === 0) jumpNow();') &&
      readmeBaseline();
  })(),
  'R12：顶栏全局搜索覆盖 视图/播放列表/收藏/节目单/点播/观看记录/插件/设置/直播源/阅读；空白态显示最近搜索与范围计数，结果按分类分组+高亮；分类「显示全部/收起」（展开上限 100）与输入框 × 清空；↑↓/Home/End/Enter/Esc/Tab 与 combobox ARIA 完整；深跳设置分组/播放列表筛选/市场筛选/节目单定位/点播搜索/阅读进度；手机顶栏放大镜打开全屏搜索层；左导航不再被搜索过滤',
);

check('immersive chrome auto-hide: 3s idle while playing, any pointer/key wakes',
  playerView.includes('const CHROME_IDLE_MS = 3_000;') &&
  playerView.includes('let chromeHidden = $state(false);') &&
  playerView.includes('const canAutoHide = $derived(') &&
  playerView.includes('!channelBanner && !drawerOpen && !controlsFocus && !isNarrow && finePointer,') &&
  playerView.includes('function onPointerMove(e: PointerEvent)') &&
  playerView.includes('const DRAWER_HOVER_DWELL_MS = 240;') &&
  playerView.includes('const atEdge = !dragging && e.clientX <= 8 && e.clientY > 56;') &&
  playerView.includes('if (e.clientX > right + 12) closeDrawer();') &&
  playerView.includes('.player.drawer-open .controls { display: none; }'),
  (playerView.match(/\.player\.drawer-open \.controls \{ display: none; \}/g) || []).length === 2 &&
  playerView.includes('手机底部浮层') &&
  playerView.includes('function wakeChrome()') &&
  playerView.includes("window.addEventListener('pointermove', onPointerMove, { passive: true });") &&
  playerView.includes("window.addEventListener('pointerdown', onPointerDown, { passive: true });") &&
  playerView.includes('    wakeChrome();') &&
  playerView.includes('class:chrome-hidden={chromeHidden}') &&
  playerView.includes('.player.chrome-hidden { grid-template-rows: minmax(0, 1fr); }') &&
  playerView.includes('.player.chrome-hidden .controls,') &&
  playerView.includes('.player.chrome-hidden .pinfo { display: none; }'),
  'PlayerView：播放中空闲自动隐藏顶栏/控制条，鼠标/键盘活动唤回；窄屏不隐藏');

check('video area fills available space and empty banner slot collapses',
  playerView.includes('max-width: none;') &&
  !playerView.includes('max-width: calc((100vh - 200px)') &&
  playerView.includes('border-radius: 0;') &&
  playerView.includes('class:on={slotActive}') &&
  playerView.includes('const slotActive = $derived(!!playerBanner || !!aiSummary || streamInfoOpen || aiBarOpen);') &&
  playerView.includes('.banner-slot.on,') &&
  playerView.includes('.banner-slot:has(.osd)') &&
  playerView.includes('min-height: 0;'),
  'PlayerView：stage 铺满舞台、banner 槽空闲塌为 0、有 OSD 时自动让位（调台 OSD 走控制条浮层，不吃行高）');

check('TV-box style channel banner shows current and next channel',
  playerView.includes('title: string;') &&
  playerView.includes('time: string;') &&
  playerView.includes('function showChannelBannerFor(url: string, titleIn?: string): boolean') &&
  playerView.includes('const CHANNEL_BANNER_MS = 2_800;') &&
  playerView.includes('showChannelBannerFor(next.url, next.title);') &&
  playerView.includes('showChannelBannerFor(item.url, item.title);') &&
  playerView.includes('showChannelBannerFor(payload.url, nextTitle);') &&
  playerView.includes('class="banner v-banner ch-osd"') &&
  playerView.includes('class="ch-clock num"') &&
  playerView.includes('.ch-osd-layer .banner.ch-osd'),
  'PlayerView：调台横幅（当前频道 n/total + 频道名 + 墙钟时间，2.8s），遥控/队列/抽屉三入口（浮层压在控制条内）');

check('interactive OSD covers play/pause, seek, speed, fullscreen, pip',
  read('src/lib/stores/remote.ts').includes("toggle: '播放',") && read('src/lib/stores/remote.ts').includes("seek: '进度',") &&
  read('src/lib/stores/remote.ts').includes("speed: '倍速',") && read('src/lib/stores/remote.ts').includes("fullscreen: '全屏',") &&
  read('src/lib/stores/remote.ts').includes("pip: '画中画',") &&
  playerView.includes('async function togglePlay()') &&
  playerView.includes("if (await send('toggle')) feedback('toggle', true, willPause ? '暂停' : '播放');") &&
  playerView.includes('function seekBy(ms: number)') &&
  playerView.includes("feedback('seek', true,") &&
  playerView.includes("feedback('speed', true,") &&
  playerView.includes("feedback('pip', true,") &&
  playerView.includes("feedback('fullscreen', true,"),
  'PlayerView + remote.ts：交互操作弹瞬时 OSD（隐藏 chrome 时按键先唤回再出 OSD）');

/* §8.5 裁定落地：FluxField 画布内同一语义只留一个取值，图例与节点共用 SOURCE_HUE。 */
const fluxField = read('src/lib/components/FluxField.svelte');
check(
  'flux field keeps one value per canvas semantic',
  ['--fx-hi', '--fx-btn', '--fx-btn-edge', '--fx-btn-ink'].every((v) => fluxField.includes(`${v}:`)) &&
    !stripCssComments(fluxField).match(/(?<!-)\b(color|background|border):\s*#[0-9a-fA-F]{3,8}\b/) &&
    !fluxField.includes('.dot.m3u') &&
    fluxField.includes('LEGEND_SOURCES') &&
    fluxField.includes('sourceHue(s)'),
  'FluxField.svelte',
);

/* §8.5 收尾（0.6.45）：三演示画布色收敛到局部变量 / 语义令牌，样式不再散落 hex 与裸字号。
   「属性里写 hex」用统一正则查（自定义属性 `--x: #...` 是调色板定义，合法，不在此列）。 */
const rawHexInProps = (src) =>
  /(?:^|[;{\s])(?:color|background|background-color|border|border-[a-z]+|outline|fill|stroke)\s*:\s*[^;{}]*#[0-9a-fA-F]{3,8}\b/.test(
    stripCssComments(src),
  );
const subtitleDemo = read('src/lib/components/SubtitleDemo.svelte');
const readerDemo = read('src/lib/components/ReaderDemo.svelte');
check(
  'source manager styles use tokens only',
  !stripCssComments(sourceManager).match(/#[0-9a-fA-F]{3,8}\b/) &&
    !/var\(--[a-z0-9-]+,\s*#/.test(stripCssComments(sourceManager)) &&
    !/(?:font-size:|font:)[^;]*\b\d+px/.test(stripCssComments(sourceManager)) &&
    !sourceManager.includes('.v-pill {') &&
    !sourceManager.includes('.v-eyebrow {'),
  'SourceManager.svelte: no hex / fallback / bare px font, header classes from shell',
);
check(
  'subtitle video frame colors live in --vid-* vars',
  ['--vid-bg-hi', '--vid-bg-lo', '--vid-edge', '--vid-ink-dim', '--vid-ink', '--vid-ink-bright', '--vid-accent'].every((v) =>
    subtitleDemo.includes(`${v}:`),
  ) &&
    ['--vid-bg-hi', '--vid-bg-lo', '--vid-edge', '--vid-ink-dim', '--vid-ink', '--vid-ink-bright', '--vid-accent'].every((v) =>
      subtitleDemo.split(`var(${v})`).length - 1 >= 1,
    ) &&
    !rawHexInProps(subtitleDemo) &&
    !subtitleDemo.includes('#b9c6d8') &&
    subtitleDemo.includes('var(--subtitle-fg-dark)'),
  'SubtitleDemo.svelte: content-surface exception stays local',
);
check(
  'reader palette owns highlight and accent-soft',
  readerDemo.includes('--hl: #E0A458') &&
    readerDemo.includes('--hl-soft: rgba(224, 164, 88, .22)') &&
    readerDemo.includes('--accent-soft: rgba(201, 143, 60, .16)') &&
    readerDemo.includes('.note { background: var(--hl-soft); border-bottom: 1px solid var(--hl)') &&
    readerDemo.includes('.chapter.active { background: var(--accent-soft)') &&
    !rawHexInProps(readerDemo),
  'ReaderDemo.svelte: warm paper palette',
);
check(
  'remaining fallback hex and bare 10px fonts are gone',
  !read('src/lib/components/PlaybackDeniedNotice.svelte').match(/var\(--[a-z0-9-]+,\s*(#|rgba)/) &&
    !read('src/lib/components/PlaybackDeniedNotice.svelte').includes('#1a1305') &&
    !/(?:font-size:|font:)[^;]*\b10px/.test(
      stripCssComments(read('src/lib/components/PlaylistImport.svelte')) + stripCssComments(read('src/lib/components/PlaybackDeniedNotice.svelte')),
    ),
  'PlaybackDeniedNotice + PlaylistImport',
);

// 9. 模态抽屉遮挡视频子窗（0.6.72）+ 打开自动暂停 / 关闭按原态恢复（0.6.73）：
//    前端 action/value ↔ 壳侧 player_cmd 分支/回包字段 ↔ 泵线程原子开关 ↔ 自动暂停时序。
const videoHiddenIdx = playerRs.indexOf('if action == "video_hidden"');
const playerLockIdx = playerRs.indexOf('let mut guard = PLAYER.lock()', videoHiddenIdx);
const pauseOpenIdx = playerView.indexOf("cmd('pause', true)");
const hideOpenIdx = playerView.indexOf("cmd('video_hidden', true)");
const showCloseIdx = playerView.indexOf("cmd('video_hidden', false)");
const pauseCloseIdx = playerView.indexOf("cmd('pause', false)");
check(
  'video_hidden handled before PLAYER lock',
  videoHiddenIdx >= 0 && playerLockIdx > videoHiddenIdx && playerRs.includes('set_video_hidden(hidden)'),
  'player.rs: player_cmd unlock branch',
);
check(
  'video_hidden reads bool value and replies hidden/applied',
  playerRs.includes('args.get("value").and_then(Value::as_bool).unwrap_or(false)') &&
    playerRs.includes('return Ok(json!({ "hidden": hidden, "applied": applied }));'),
  'player.rs: { hidden, applied } reply',
);
check(
  'set_video_hidden only applies to active session',
  playerRs.includes('pub fn set_video_hidden(hidden: bool) -> bool') &&
    playerRs.includes('Slot::Active(p)') &&
    playerRs.includes('p.host.set_hidden(hidden);') &&
    playerRs.includes('_ => false,'),
  'player.rs::set_video_hidden idempotent no-op',
);
check(
  'video pump toggles SW_HIDE/SW_SHOWNA on atomic flag',
  playerRs.includes('hidden: Arc<AtomicBool>') &&
    playerRs.includes('want_shown = !hidden_thread.load(Ordering::SeqCst)') &&
    playerRs.includes('win::show_child(hwnd, want_shown)') &&
    playerRs.includes('ShowWindow(hwnd as HWND, if show { SW_SHOWNA } else { SW_HIDE })'),
  'player.rs::VideoHost + win::show_child',
);
check(
  'video_hidden has no-active-player unit test',
  playerRs.includes('fn video_hidden_is_noop_without_active_player()') &&
    playerRs.includes('assert!(!set_video_hidden(true))') &&
    playerRs.includes('assert!(!set_video_hidden(false))'),
  'player.rs unit test',
);
check(
  'frontend modalOpen covers all three drawers',
  playerView.includes('const modalOpen = $derived(voiceOpen || asrOpen || helpOpen)'),
  'PlayerView.svelte: voice/asr/help',
);
check(
  'frontend sends video_hidden only on coverage edge',
  playerView.includes('if (modal === lastModalOpen && covered === lastCovered) return;') &&
    playerView.includes('lastCovered = covered;') &&
    hideOpenIdx >= 0 &&
    showCloseIdx >= 0,
  'PlayerView.svelte: edge-triggered cmd',
);
const trackSelect = read('src/lib/components/TrackSelect.svelte');
check(
  'track/subtitle dropdown hides native video while open without pausing',
  playerView.includes('const videoCovered = $derived(modalOpen || trackMenuOpen || (drawerOpen && isNarrow));') &&
    playerView.includes("onPanelToggle={(open) => setTrackPanel('audio', open)}") &&
    playerView.includes("onPanelToggle={(open) => setTrackPanel('sub', open)}") &&
    playerView.includes('if (modalEdge && modal) {') &&
    playerView.includes('if (modalEdge && !modal) {') &&
    trackSelect.includes('onPanelToggle?.(true)') &&
    trackSelect.includes('onPanelToggle?.(false)') &&
    trackSelect.includes('open = false; // 关面板但不拦焦点，也不夺焦回触发器') &&
    trackSelect.includes('onPanelToggle?.(false); // 同步播放页恢复视频子窗'),
  'PlayerView.svelte + TrackSelect.svelte: track menu shares video_hidden, only modal drawers pause',
);
check(
  'drawer open auto-pauses and restores prior playing state',
  playerView.includes('resumeOnClose = untrack(') &&
    playerView.includes('() => !ended && !error && (snap ? !snap.paused : ready),') &&
    pauseOpenIdx >= 0 &&
    playerView.includes("if (resumeOnClose && !untrack(() => ended || error)) cmd('pause', false);"),
  'PlayerView.svelte: untrack + resumeOnClose',
);
check(
  'drawer command order avoids sound before picture',
  pauseOpenIdx >= 0 && hideOpenIdx > pauseOpenIdx && showCloseIdx >= 0 && pauseCloseIdx > showCloseIdx,
  'open: pause -> hide; close: show -> pause:false',
);
check(
  'drawer commands serialize through one promise chain',
  playerView.includes('let modalCommandChain: Promise<void> = Promise.resolve();') &&
    playerView.includes('modalCommandChain = modalCommandChain.then(async () => {') &&
    playerView.includes("await bridge.sendCommand('player_cmd', { action, value });"),
  'PlayerView.svelte: ordered modal commands',
);
check(
  'escape closes any drawer before player shortcuts',
  playerView.includes("if (e.key === 'Escape')") &&
    playerView.includes('if (helpOpen)') &&
    playerView.includes('if (asrOpen)') &&
    playerView.includes('if (voiceOpen)') &&
    playerView.includes('if (modalOpen) return;'),
  'PlayerView.svelte: onKey',
);
check(
  'remote F1-F4 shortcuts follow TV-box habits: library / favorite / AI bar / fullscreen',
  playerView.includes("if (e.key === 'F1')") &&
    playerView.includes("if (e.key === 'F2')") &&
    playerView.includes("if (e.key === 'F3')") &&
    playerView.includes("if (e.key === 'F4')") &&
    playerView.includes('toggleFavorite(activeUrl, title);') &&
    playerView.includes("feedback('favorite', true, wasFav ? '已取消收藏' : '已收藏')") &&
    playerView.includes("feedback('ai', true, aiBarOpen ? '已展开' : '已收起')") &&
    playerView.includes('toggleFullscreen();') &&
    !playerView.includes("if (drawerOpen) toggleDrawer();") &&
    !playerView.includes("'Escape' || key === 'F4' || key === 'F1'") &&
    !playerView.includes("['Escape', 'F1', 'F4'") &&
    read('src/lib/stores/remote.ts').includes("favorite: '收藏'") &&
    read('src/lib/stores/remote.ts').includes("ai: 'AI 字幕'") &&
    // R39 播放器键盘：空白键之外的常用动作（字母键 + 翻页 + 首尾）。
    playerView.includes('async function stepSpeed(delta: 1 | -1)') &&
    playerView.includes('function toggleMute()') &&
    playerView.includes("send('mute', { value: !muted })") &&
    playerView.includes('function seekTo(ms: number, label: string)') &&
    playerView.includes("if (e.key === 'k' || e.key === 'K')") &&
    playerView.includes("if (e.key === 'm' || e.key === 'M')") &&
    playerView.includes("if (e.key === 'j' || e.key === 'J')") &&
    playerView.includes("if (e.key === 'l' || e.key === 'L')") &&
    playerView.includes("if (e.key === ',')") &&
    playerView.includes("if (e.key === '.')") &&
    playerView.includes("if (e.key === '[' || e.key === ']')") &&
    playerView.includes("if (e.key === 'p' || e.key === 'P')") &&
    playerView.includes("setTrackPanel('audio', !trackPanelOpen.audio)") &&
    playerView.includes("setTrackPanel('sub', !trackPanelOpen.sub)") &&
    playerView.includes("if (e.key === 'i' || e.key === 'I')") &&
    playerView.includes("if (e.key === 'PageUp' || e.key === 'PageDown')") &&
    playerView.includes("if (e.key === 'Home' || e.key === 'End')") &&
    // 新键必须在空格/方向之前判定，且仍排在"输入框/抽屉让路"之后（否则会抢控件）。
    playerView.indexOf("if (e.key === 'k' || e.key === 'K')") < playerView.indexOf("if (e.key === ' ')") &&
    playerView.indexOf('if (tag === \'INPUT\'') < playerView.indexOf("if (e.key === 'k' || e.key === 'K')") &&
    playerView.includes('J/L 10 秒') &&
    // R41：遥控焦点进出控制条（OK 进、←→ 换按钮、↑/返回 回画面、顶栏 ↓ 进），焦点在控制条时暂停自动隐藏。
    playerView.includes('function enterControls(): void') &&
    playerView.includes('function stepControlFocus(delta: 1 | -1): void') &&
    playerView.includes('function leaveControls(): void') &&
    playerView.includes('if (keyTarget && controlsEl?.contains(keyTarget) && !document.querySelector') &&
    playerView.includes("if (e.key === 'Enter' && !inControl)") &&
    playerView.includes("if (e.key === 'ArrowDown' && el?.closest('.pbar'))") &&
    playerView.includes('onfocusout={(e) => {') &&
    playerView.includes("window.addEventListener('pointerdown', onPointerDown, { passive: true });") &&
    // 键权顺序：控制条分支必须在「↑/↓ 音量」与「←/→ 快进」之前。
    playerView.indexOf('if (keyTarget && controlsEl?.contains(keyTarget) && !document.querySelector') < playerView.indexOf('applyVolume(volumeShown'),
  'PlayerView + remote.ts: F1 媒体库 / F2 收藏 / F3 AI 工具条 / F4 全屏（返回交给遥控器返回键/Esc；F4 不再关面板/退播放）；R39 补空格/K 播放暂停、J/L ±10s、,/. ±1s、PgUp/PgDn ±30s、Home/End 首尾、M 静音、[ ] 倍速、P 画中画、A/C 音轨与字幕轨、I 流信息；R41 补遥控「画面 OK → 控制条」、控制条内 ←/→ 换焦点、↑/返回 回画面、顶栏 ↓ 进控制条',
);
check(
  'left panel remote focus: tabs -> group rail -> channel list, TV-box D-pad zones',
  playerView.includes('function panelNav(key: string): void') &&
    playerView.includes('function activatePanelRow(): void') &&
    playerView.includes("if (panelZone === 'tabs')") &&
    playerView.includes("if (panelZone === 'groups')") &&
    playerView.includes("panelZone = drawerTab === 'channels' ? 'groups' : 'list';") &&
    playerView.includes("class:kb={panelZone === 'tabs' && drawerTab === tab.id}") &&
    playerView.includes('class:kb={panelZone === \'groups\' && groupIdx === gi}') &&
    playerView.includes('class:kb={panelZone === \'list\' && listIdx === i}') &&
    playerView.includes('.md-tab.kb, .md-grp.kb, .md-row.kb') &&
    playerView.includes('左栏面板打开时分两种键权（R40）') &&
    playerView.includes('if (drawerKeyMode || panelHasFocus())') &&
    playerView.includes('function jumpDrawerTab(tab: DrawerTab): void') &&
    playerView.includes('/^Digit([1-4])$/.exec(e.code') &&
    playerView.includes('class="md-input md-filter md-ch-filter"') &&
    playerView.includes('aria-label="搜索频道"') &&
    playerView.includes('const channelQueryNorm = $derived(channelQuery.trim().toLowerCase());') &&
    playerView.includes('const favUrlSet = $derived(new Set(favItems.map((f) => f.url)));') &&
    playerView.includes('class="md-star focus-corner"') &&
    playerView.includes('toggleFavorite(it.url, it.title || it.url);') &&
    playerView.includes('.md-star.on svg { fill: currentColor; }'),
  'PlayerView：面板打开时遥控焦点三段切换（标签栏 ←→ / 分组列 ↑↓→ / 列表 ↑↓ + Enter），F1/Esc 收起；R40 补 Alt+1…4 直达分类、频道搜索框 + 每行常显五角星（与收藏页签同源），键权分「遥控焦点 / 悬停预览」（悬停不抢播放器快捷键）',
);
check(
  'paused header pill reflects engine paused state',
  playerView.includes("error ? '出错' : recovering ? '恢复中' : ended ? '已结束' : ready ? (snap?.paused ? '已暂停' : '播放中') : '载入中'"),
  'PlayerView.svelte: statusText',
);
check(
  'pause command logs value for duplicate-trigger audit',
  playerRs.includes('fluxhub::elog!("[player] 暂停状态设置 value={}", on);') &&
    playerRs.includes('EngineCommand::Pause(on)'),
  'player.rs: player_cmd pause',
);

// 10. 通用语音播报 P0-A（技术详设 v1.0 §7）：SAPI Adapter + 单线程 Action Executor。
const ttsRs = read('windows-shell/src/tts.rs');
const ttsQueueRs = read('windows-shell/src/tts_queue.rs');
const announceRs = read('windows-shell/src/announce.rs');
const volumeControllerRs = read('windows-shell/src/volume_controller.rs');
const remoteTs = read('src/lib/stores/remote.ts');
const announceShutdownIdx = mainRs.indexOf('announce::shutdown();');
const ttsQueueShutdownIdx = mainRs.indexOf('tts_queue::shutdown();');
check(
  'announcement commands registered in main.rs',
  ['announcement_enqueue', 'announcement_cancel', 'announcement_status', 'announcement_test', 'announcement_config_update'].every((c) =>
    mainRs.includes(`"${c}"`),
  ) && mainRs.includes('mod announce;'),
  'main.rs: P0-A host commands + P1 config update',
);
check(
  'tts_stop cancels announcement executor first',
  mainRs.includes('let _ = announce::cancel_all();') &&
    mainRs.indexOf('announce::cancel_all();') < mainRs.indexOf('tts_queue::stop();'),
  'main.rs: tts_stop ordering',
);
check(
  'exit shuts down announce before tts_queue and tts',
  announceShutdownIdx >= 0 &&
    ttsQueueShutdownIdx > announceShutdownIdx &&
    mainRs.indexOf('tts::shutdown();') > ttsQueueShutdownIdx,
  'main.rs: RunEvent::Exit order',
);
check(
  'tts script sets SAPI instance volume separate from ducking',
  ttsRs.includes('$s.Volume = {}\\n') &&
    ttsRs.includes('pub fn clamp_volume') &&
    ttsRs.includes('pub const DEFAULT_VOLUME: i32 = 80;'),
  'tts.rs::speak_script + clamp_volume',
);
check(
  'tts consumes real ExitStatus and classifies outcomes',
  ttsRs.includes('match child.try_wait()') &&
    ttsRs.includes('Ok(Some(status))') &&
    ttsRs.includes('classify_exit(status.code(), false)') &&
    ['"completed"', '"failed"', '"timeout"', '"external_stop"'].every((o) => ttsRs.includes(o)),
  'tts.rs::reap_locked + classify_exit',
);
check(
  'tts status synthesizes availability and circuit breaker',
  ttsRs.includes('MAX_FAILURES_BEFORE_CIRCUIT: u32 = 3') &&
    ttsRs.includes('CIRCUIT_COOLDOWN_MS: u64 = 30_000') &&
    ttsRs.includes('let available = plugin && !circuit') &&
    ttsRs.includes('"circuitUntilMs": rt.circuit_until_ms'),
  'tts.rs::status + reset_circuit',
);
check(
  'announce uses one dedicated serial action executor',
  announceRs.includes('mpsc::channel::<Action>()') &&
    announceRs.includes('"fluxhub-announce-exec"') &&
    ['Duck {', 'Speak {', 'Stop {', 'Restore {', 'Clear {'].every((v) => announceRs.includes(v)) &&
    announceRs.includes('tts::arm_speak(&args)') &&
    announceRs.includes('tts::wait_ready(run_id, 3_000)') &&
    announceRs.includes('tts::go_speak(run_id)'),
  'announce.rs::init + executor_loop',
);
check(
  'tts handshake hides duck startup gap until SAPI is ready',
  ttsRs.includes('pub fn speak_script_handshake(') &&
    ttsRs.includes('pub fn arm_speak(') &&
    ttsRs.includes('pub fn wait_ready(') &&
    ttsRs.includes('pub fn go_speak(') &&
    ttsRs.includes("WriteAllText({}, 'ready')") &&
    ttsRs.includes('ends_with(".ready")') &&
    ttsRs.includes('ends_with(".go")'),
  'tts.rs: ready/go handshake',
);
check(
  'duck target inverts measured mpv dB curve',
  ttsQueueRs.includes('pub const MPV_GAIN_TABLE') &&
    ttsQueueRs.includes('pub fn mpv_gain_db(') &&
    ttsQueueRs.includes('pub fn volume_for_gain_db(') &&
    ttsQueueRs.includes('duck_attenuation_db') &&
    !ttsQueueRs.includes('(v as i64 * p as i64 + 50) / 100'),
  'tts_queue.rs::duck_target dB calibration',
);
check(
  'volume controller fades duck in/out and supports hold/apply',
  volumeControllerRs.includes('pub const FADE_MS: u64 = 120') &&
    volumeControllerRs.includes('pub fn fade_steps(') &&
    volumeControllerRs.includes('fn ramp_player_volume(') &&
    volumeControllerRs.includes('pub fn apply(') &&
    volumeControllerRs.includes('pub fn acquire_decision_with(') &&
    volumeControllerRs.includes('pub fn apply_lease(') &&
    volumeControllerRs.includes('hold') &&
    volumeControllerRs.includes('fadeAborted'),
  'volume_controller.rs: dB fade + two-phase lease',
);
check(
  'announce wires hold/apply and settings duckPercent',
  announceRs.includes('"hold": true') &&
    announceRs.includes('crate::volume_controller::apply(&apply_args)') &&
    announceRs.includes('duck_playback') &&
    announceRs.includes('s.config.duck_pct') &&
    announceRs.includes('duckAttenDb'),
  'announce.rs::Duck hold + Speak apply',
);
check(
  'announce enforces dedup rate limit and no preemption',
  announceRs.includes('DEDUP_WINDOW_MS: u64 = 3_000') &&
    announceRs.includes('RATE_LIMIT_MAX: usize = 3') &&
    announceRs.includes('NOTIFY_QUEUE_CAP: usize = 2') &&
    announceRs.includes('CONTENT_WAIT_MAX_MS: u64 = 3_000') &&
    announceRs.includes('"content_sentence_wait"'),
  'announce.rs::Scheduler::evaluate',
);
check(
  'announce validates stale actions and logs structured fields',
  announceRs.includes('"staleAction"') &&
    announceRs.includes('volumeVersion={}') &&
    announceRs.includes('outcome={outcome} exitCode={} reason={reason} waitMs={wait_ms}'),
  'announce.rs::stale + log_action',
);
check(
  'announce keeps capture drain and no direct player_cmd',
  !announceRs.includes('player_cmd') &&
    announceRs.includes('CAPTURE_DRAIN_MS: u64 = 300'),
  'announce.rs: unique volume ownership boundary',
);

// 11. P0-B：唯一 Volume Controller / volumeVersion / 三处音量写入收敛。
check(
  'volume_controller owns single state and monotonic version',
  volumeControllerRs.includes('pub struct VolumeState {') &&
    volumeControllerRs.includes('pub version: u64') &&
    volumeControllerRs.includes('self.version = self.version.saturating_add(1)') &&
    volumeControllerRs.includes('static STATE: OnceLock<Mutex<VolumeState>>'),
  'volume_controller.rs::VolumeState',
);
check(
  'volume_controller acquire/release guard by owner and version',
  volumeControllerRs.includes('pub fn acquire_decision(') &&
    volumeControllerRs.includes('pub fn release_decision(') &&
    volumeControllerRs.includes('AcquireDecision::OwnerConflict') &&
    volumeControllerRs.includes('ReleaseDecision::Guarded') &&
    volumeControllerRs.includes('"externalVolumeChange"'),
  'volume_controller.rs: lease + external change guard',
);
check(
  'volume_controller invalidates on external write and session switch',
  volumeControllerRs.includes('pub fn external_write(') &&
    volumeControllerRs.includes('pub fn session_switch()') &&
    volumeControllerRs.includes('sync_announce(version)') &&
    volumeControllerRs.includes('announce::sync_volume_version(version)'),
  'volume_controller.rs: external_write + session_switch',
);
check(
  'announce Duck/Restore delegate to volume_controller',
  announceRs.includes('crate::volume_controller::acquire(&args)') &&
    announceRs.includes('crate::volume_controller::release(&args)') &&
    announceRs.includes('"duckFailed"') &&
    announceRs.includes('Restore 豁免 cancelled'),
  'announce.rs::execute Duck/Restore',
);
check(
  'announce syncs volume_version instead of local bump',
  announceRs.includes('pub fn sync_volume_version(version: u64)') &&
    !announceRs.includes('pub fn bump_volume_version'),
  'announce.rs::sync_volume_version',
);
check(
  'main.rs registers volume commands and invalidates manual writes',
  ['"volume_acquire"', '"volume_apply"', '"volume_release"', '"volume_status"'].every((c) => mainRs.includes(c)) &&
    mainRs.includes('volume_controller::external_write(action)') &&
    mainRs.includes('volume_controller::session_switch()') &&
    mainRs.indexOf('volume_controller::shutdown();') > mainRs.indexOf('announce::shutdown();'),
  'main.rs::host_command + RunEvent::Exit',
);
check(
  'tts_queue PlayerVolume delegates to volume_controller',
  announceRs.length > 0 &&
    read('windows-shell/src/tts_queue.rs').includes('crate::volume_controller::acquire(') &&
    read('windows-shell/src/tts_queue.rs').includes('crate::volume_controller::release(') &&
    read('windows-shell/src/tts_queue.rs').includes('"volumeVersion"') &&
    read('windows-shell/src/tts_queue.rs').includes('"contentSessionId"'),
  'tts_queue.rs::PlayerVolume + status',
);
check(
  'remote.ts uses volume lease without local original/ducked cache',
  remoteTs.includes("'volume_acquire'") &&
    remoteTs.includes("'volume_release'") &&
    !remoteTs.includes('DUCK_ECHO_GRACE_MS') &&
    !remoteTs.includes('let duck: { round: number; original'),
  'src/lib/stores/remote.ts::duckStart/duckRestore',
);
check(
  'remote.ts releases lease before remote volume bump',
  remoteTs.includes('async function bumpVolume(delta: number)') &&
    remoteTs.includes('await duckRestore();') &&
    remoteTs.includes('function duckYieldToUser(): void') &&
    remoteTs.includes('if (duckLease) void duckRestore();'),
  'src/lib/stores/remote.ts::bumpVolume + duckYieldToUser',
);

// 12. P0-B 语音门禁（voice_session_update / captureDrain / cooldown）+ P0-C 设置迁移 / 试听 / 熔断。
check(
  'announce implements voice gate state machine',
  announceRs.includes('pub fn voice_update(') &&
    announceRs.includes('pub fn advance_voice(') &&
    announceRs.includes('"captureDrain"') &&
    announceRs.includes('"cooldown"') &&
    announceRs.includes('"voice_gate_deferred"') &&
    announceRs.includes('"capture_drain"') &&
    !announceRs.includes('CAPTURE_DRAIN_MS: u64 = 300;\n#[allow(dead_code)]'),
  'announce.rs::voice_update + advance_voice',
);
check(
  'announce voice_session_update command + executor gate',
  announceRs.includes('pub fn voice_session_update(') &&
    announceRs.includes('fn gate_open(now: u64)') &&
    announceRs.includes('!env.speaking() && gate') &&
    announceRs.includes('fn drain_ready()') &&
    announceRs.includes('rx.recv_timeout(POLL)') &&
    announceRs.includes('crate::volume_controller::current_version()') &&
    mainRs.includes('"voice_session_update" => announce::voice_session_update(&args)'),
  'announce.rs::Speak gate + drain_ready + volumeVersion init + main.rs registration',
);
check(
  'remote.ts reports voice session phases to host',
  remoteTs.includes("sendCommand('voice_session_update'") &&
    remoteTs.includes("reportVoiceSession('recording')") &&
    remoteTs.includes("reportVoiceSession('processing')") &&
    remoteTs.includes("reportVoiceSession('idle')") &&
    remoteTs.includes('captureDrainMs: drainMs'),
  'src/lib/stores/remote.ts::reportVoiceSession',
);
check(
  'settings store migrates voice.announcements defaults',
  settingsStore.includes('announcements: VoiceAnnouncementsSettings') &&
    settingsStore.includes('function sanitizeVoiceAnnouncements(') &&
    settingsStore.includes('enabled: false') &&
    settingsStore.includes("preset: 'important'") &&
    settingsStore.includes('volume: 80') &&
    settingsStore.includes('duckPercent: 25') &&
    settingsStore.includes('captureDrainMs: 300') &&
    settingsStore.includes('maxFailuresBeforeCircuit: 3') &&
    settingsStore.includes('circuitCooldownSec: 30'),
  'settingsStore.ts::voice.announcements',
);
check(
  'settings UI exposes voice trial and circuit status',
  settingsView.includes('announcement_status') &&
    settingsView.includes('announcement_test') &&
    settingsView.includes('force: true') &&
    settingsView.includes('diffCount(\'voice\')') &&
    settingsView.includes('voice.announcements.enabled'),
  'SettingsView.svelte::语音播报 card',
);
check(
  'tts circuit auto-expires after cooldown (half-open)',
  ttsRs.includes('fn expire_circuit_if_due(rt: &mut Runtime, now: u64) -> bool') &&
    ttsRs.includes('expire_circuit_if_due(&mut rt, now_ms());') &&
    ttsRs.includes('let available = plugin && !circuit;') &&
    ttsRs.includes('fn circuit_expires_and_half_open_recovers()') &&
    ttsRs.includes('rt.circuit_until_ms = 0;'),
  'tts.rs::expire_circuit_if_due + status/speak 到点解除',
);

// 13. P1 自动播报策略第一步：总开关 / 预设 / 场景开关 / 夜间免打扰（宿主动态生效 + 设置页 + 单测）。
check(
  'announce implements policy config (scenes / quiet hours / preset)',
  announceRs.includes('pub struct PolicyConfig') &&
    announceRs.includes('pub struct QuietHours') &&
    announceRs.includes('pub struct SceneSwitches') &&
    announceRs.includes('fn policy_gate(config: &PolicyConfig, req: &AnnouncementRequest, minutes: u16) -> PolicyGate') &&
    announceRs.includes('"announcements_disabled"') &&
    announceRs.includes('"preset_filtered"') &&
    announceRs.includes('"scene_disabled"') &&
    announceRs.includes('"quiet_hours"') &&
    announceRs.includes('PolicyGate { block: None, visual_required: true }') &&
    announceRs.includes('pub fn local_minutes_of_day() -> u16'),
  'announce.rs::PolicyConfig + policy_gate',
);
check(
  'announce applies settings policy live and prunes queue',
  announceRs.includes('pub fn apply_settings(settings: &Value) -> Option<Value>') &&
    announceRs.includes('pub fn config_update(args: &Value) -> Result<Value, String>') &&
    announceRs.includes('pub fn set_config(&mut self, config: PolicyConfig) -> usize') &&
    announceRs.includes('fn prune_disallowed(&mut self, minutes: u16) -> usize') &&
    announceRs.includes('"config": self.config.to_json(minutes)') &&
    announceRs.includes('let gate = policy_gate(&self.config, &req, minutes);') &&
    announceRs.includes('if let Some(block) = policy_gate(&self.config, &req, minutes).block'),
  'announce.rs::apply_settings + config_update + status.config',
);
check(
  'main.rs syncs voice.announcements policy on settings_set and startup',
  mainRs.includes('"announcement_config_update" => announce::config_update(&args)') &&
    mainRs.includes('if name == "settings_set"') &&
    mainRs.includes('let _ = announce::apply_settings(settings);') &&
    (mainRs.match(/announce::apply_settings\(settings\)/g) || []).length >= 2,
  'main.rs::settings_set hook + startup load + command',
);
check(
  'settings UI exposes scene switches and quiet hours',
  settingsView.includes('voice.announcements.scenes') &&
    settingsView.includes('voice.announcements.quietHours.enabled') &&
    settingsView.includes('voice.announcements.quietHours.range') &&
    settingsView.includes('function setVoiceScene(') &&
    settingsView.includes('function setQuietHours(') &&
    settingsView.includes("type=\"time\"") &&
    settingsView.includes('当前处于免打扰时段') &&
    settingsView.includes('const VOICE_SCENES = ['),
  'SettingsView.svelte::场景开关 + 免打扰时段',
);
check(
  'announce voice/rate/volume wired from settings to Speak action',
  announceRs.includes('pub voice: String,') &&
    announceRs.includes('pub rate: f32,') &&
    announceRs.includes('pub volume: i32,') &&
    announceRs.includes('rate: self.config.rate,') &&
    announceRs.includes('voice: self.config.voice.clone(),') &&
    announceRs.includes('volume: self.config.volume,') &&
    announceRs.includes('"voice": self.voice,') &&
    settingsView.includes('voice.announcements.voice') &&
    settingsView.includes('voice.announcements.rate') &&
    settingsView.includes('loadAnnounceVoices') &&
    settingsView.includes("'tts_voices'") &&
    settingsView.includes('const VOICE_RATES = [') &&
    settingsView.includes('const voiceSummary = $derived.by') &&
    settingsView.includes('voiceTrialText') &&
    settingsView.includes('aria-label="试听文案"') &&
    settingsView.includes('最近未播原因') &&
    settingsView.includes('startVoicePoll') &&
    settingsView.includes('stopVoiceTrial') &&
    settingsView.includes("'tts_stop'") &&
    settingsView.includes("'announcement_config_update'") &&
    settingsView.includes('音量 0') &&
    settingsView.includes('neural:soft') &&
    settingsView.includes('neural:child') &&
    ttsRs.includes('crate::neural_tts::synth_to_wav') &&
    ttsRs.includes('pub fn play_wav_script') &&
    ttsRs.includes('"neural": crate::neural_tts::available()') &&
    settingsView.includes('announceNeuralReady') &&
    settingsView.includes('离线神经可用') &&
    settingsView.includes('未找到离线神经模型') &&
    has('windows-shell/src/neural_tts.rs') &&
    read('windows-shell/src/neural_tts.rs').includes('sherpa-onnx-offline-tts.exe'),
  'PolicyConfig 解析 voice/rate/volume → Action::Speak；设置页音色下拉(含离线神经) + 语速分段 + 自定义试听文案 + 抬头摘要实时生效',
);
check(
  'settings store keeps scene switches and quiet hours defaults',
  settingsStore.includes('scenes: { task: boolean; playback: boolean; live: boolean; system: boolean }') &&
    settingsStore.includes('quietHours: { enabled: boolean; start: string; end: string }') &&
    settingsStore.includes("quietHours: { enabled: false, start: '22:00', end: '07:00' }") &&
    settingsStore.includes('task: scenes.task !== false') &&
    settingsStore.includes('cleanClock(quiet.start, d.quietHours.start)'),
  'settingsStore.ts::scenes + quietHours 校验',
);
check(
  'announce policy unit tests cover quiet hours, scenes, preset and pruning',
  announceRs.includes('fn quiet_window_handles_overnight_and_boundaries()') &&
    announceRs.includes('fn policy_master_switch_and_test_scene()') &&
    announceRs.includes('fn policy_preset_filters_lower_priorities_but_not_p0()') &&
    announceRs.includes('fn policy_scene_switch_filters_only_that_scene()') &&
    announceRs.includes('fn policy_quiet_hours_drops_normal_and_marks_p0_visual()') &&
    announceRs.includes('fn config_change_prunes_disallowed_queue_and_drain_skips_blocked()') &&
    announceRs.includes('fn config_parses_settings_defaults_and_rejects_garbage()'),
  'announce.rs::tests P1 policy',
);

// 17. 业务事件生产者（P1 第二步）：统一入队 + P0 visualRequired 视觉提示消费。
const announceProducerRs = read('windows-shell/src/announce_producer.rs');
const downloadRs = read('windows-shell/src/download.rs');
const fluxdownRs = read('windows-shell/src/fluxdown.rs');
const galleryDlRs = read('windows-shell/src/gallery_dl.rs');
const asrStreamRs = read('windows-shell/src/asr_stream.rs');
check(
  'announce_producer maps events to scene + priority + source',
  announceProducerRs.includes('pub enum EventKind') &&
    announceProducerRs.includes('pub fn build_args(kind: EventKind, text: &str) -> Value') &&
    announceProducerRs.includes('"voice_result"') &&
    announceProducerRs.includes('"task_done"') &&
    announceProducerRs.includes('"playback_failed"') &&
    announceProducerRs.includes('"channel_switch"') &&
    announceProducerRs.includes('"live_error"') &&
    announceProducerRs.includes('EventKind::VoiceResult => "system"') &&
    announceProducerRs.includes('EventKind::TaskDone => "task"') &&
    announceProducerRs.includes('EventKind::PlaybackFailed => "playback"') &&
    announceProducerRs.includes('EventKind::ChannelSwitch => "playback"') &&
    announceProducerRs.includes('EventKind::ChannelSwitch => "P1"') &&
    announceProducerRs.includes('format!("{}.{body}", kind.event_key())') &&
    announceProducerRs.includes('EventKind::LiveError => "live"') &&
    announceProducerRs.includes('EventKind::VoiceResult | EventKind::PlaybackFailed | EventKind::LiveError => "P1"') &&
    announceProducerRs.includes('EventKind::TaskDone => "P2"') &&
    announceProducerRs.includes('crate::announce::enqueue(&args)'),
  'announce_producer.rs::EventKind + build_args → enqueue',
);
check(
  'announce_producer merges consecutive task completions',
  announceProducerRs.includes('pub const TASK_BATCH_MS: u64 = 1_200;') &&
    announceProducerRs.includes('pub fn task_completed()') &&
    announceProducerRs.includes('pub fn task_done_text(count: usize) -> String') &&
    announceProducerRs.includes('n => format!("{n} 个任务已完成")') &&
    announceProducerRs.includes('fluxhub-announce-batch'),
  'announce_producer.rs::TaskBatch 1.2s 合并',
);
check(
  'task completion wired in download / fluxdown / gallery_dl',
  (downloadRs.match(/crate::announce_producer::task_completed\(\)/g) || []).length === 1 &&
    downloadRs.includes('task.set_state(State::Done);') &&
    (fluxdownRs.match(/crate::announce_producer::task_completed\(\)/g) || []).length === 1 &&
    fluxdownRs.includes('g.state = State::Done;') &&
    (galleryDlRs.match(/crate::announce_producer::task_completed\(\)/g) || []).length === 1 &&
    galleryDlRs.includes('g.state = State::Done;'),
  'download.rs / fluxdown.rs / gallery_dl.rs 完成落点',
);
check(
  'playback and live errors wired at host failure exits',
  playerRs.includes('crate::announce_producer::playback_failed(') &&
    playerRs.includes('crate::announce_producer::is_live_source(&src)') &&
    (playerRs.match(/playback_failed\(/g) || []).length >= 3 &&
    asrStreamRs.includes('crate::announce_producer::live_error('),
  'player.rs + asr_stream.rs 故障出口',
);
check(
  'announcement_produce command registered and app bound for visual events',
  mainRs.includes('mod announce_producer;') &&
    mainRs.includes('"announcement_produce" => announce_producer::command(&args)') &&
    mainRs.includes('announce::bind_app(') &&
    announceRs.includes('pub fn bind_app(app: &tauri::AppHandle)') &&
    announceRs.includes('crate::engine::emit(app, "announcement:visual", payload)') &&
    announceRs.includes('fn visual_event_payload(req: &AnnouncementRequest, res: &Value) -> Option<Value>'),
  'main.rs + announce.rs::announcement:visual',
);
check(
  'frontend produces voice result announcements and consumes visual OSD',
  remoteTs.includes('export type AnnouncementKind =') &&
    remoteTs.includes("'disk_low'") &&
    remoteTs.includes("'component_fault'") &&
    remoteTs.includes("| 'channel_switch'") &&
    remoteTs.includes('export function produceAnnouncement(kind: AnnouncementKind, text?: string): void') &&
    remoteTs.includes(".sendCommand('announcement_produce',") &&
    (remoteTs.match(/produceAnnouncement\('voice_result'\)/g) || []).length >= 2 &&
    remoteTs.includes("event.topic === 'announcement:visual'") &&
    remoteTs.includes('function consumeAnnouncementVisual(') &&
    remoteTs.includes("showOsdLevel(text, detail || undefined, 'critical', `announce:${eventKey}`)") &&
    remoteTs.includes("case 'x.fluxhub.player.play_pause':") &&
    remoteTs.includes("case 'x.fluxhub.player.fullscreen': {") &&
    playerView.includes("produceAnnouncement('channel_switch', cur.title || titleIn || `第 ${ch} 台`)") &&
    playerView.includes("produceAnnouncement('live_error', '当前频道的线路均不可用，请检查直播源')"),
  'remote.ts + PlayerView.svelte 生产者 / visual 消费',
);
check(
  'announce producer unit tests lock mapping and batching',
  announceProducerRs.includes('fn event_kinds_map_to_scene_priority_and_source()') &&
    announceProducerRs.includes('fn playback_failure_routes_live_sources_to_live_scene()') &&
    announceProducerRs.includes('fn task_batch_merges_consecutive_completions()') &&
    announceRs.includes('fn visual_required_p0_builds_osd_event_payload()'),
  'announce_producer.rs::tests + announce.rs::visual_required',
);

// 18. P0 严重故障生产者（磁盘严重不足 / 关键组件损坏）与视觉提示常开。
const faultMonitorRs = read('windows-shell/src/fault_monitor.rs');
check(
  'fault_monitor detects disk critical and broken core components',
  faultMonitorRs.includes('pub const DISK_CRITICAL_FREE_BYTES: u64 = 512 * 1024 * 1024;') &&
    faultMonitorRs.includes('pub const DISK_RECOVER_FREE_BYTES: u64 = 1024 * 1024 * 1024;') &&
    faultMonitorRs.includes('pub fn disk_critical_after(prev_critical: bool, free_bytes: u64) -> bool') &&
    faultMonitorRs.includes('pub struct EdgeLatch') &&
    faultMonitorRs.includes('GetDiskFreeSpaceExW') &&
    faultMonitorRs.includes('pub fn inspect_file(path: &Path) -> ComponentHealth') &&
    faultMonitorRs.includes('crate::engine::find_mpv()') &&
    faultMonitorRs.includes('crate::relay::find_ffmpeg()') &&
    faultMonitorRs.includes('crate::announce_producer::disk_low("")') &&
    faultMonitorRs.includes('crate::announce_producer::component_fault("")'),
  'fault_monitor.rs 磁盘/组件检测 + 边沿触发',
);
check(
  'fault_monitor installed after bind_app and armed by page probe',
  mainRs.includes('mod fault_monitor;') &&
    mainRs.includes('fault_monitor::install();') &&
    mainRs.includes('fault_monitor::note_page_ready();') &&
    faultMonitorRs.includes('fluxhub-fault-monitor') &&
    read('windows-shell/Cargo.toml').includes('"Win32_Storage_FileSystem"'),
  'main.rs + Cargo feature',
);
check(
  'P0 disk/component kinds map to system scene and P0 priority',
  announceProducerRs.includes('EventKind::DiskLow => "disk"') &&
    announceProducerRs.includes('EventKind::ComponentFault => "component"') &&
    announceProducerRs.includes('EventKind::DiskLow => "disk.critical"') &&
    announceProducerRs.includes('EventKind::ComponentFault => "component.critical"') &&
    announceProducerRs.includes('EventKind::DiskLow | EventKind::ComponentFault => "system"') &&
    announceProducerRs.includes('EventKind::DiskLow | EventKind::ComponentFault => "P0"') &&
    announceProducerRs.includes('EventKind::DiskLow => "磁盘空间严重不足"') &&
    announceProducerRs.includes('EventKind::ComponentFault => "关键组件损坏，请重新安装或修复"') &&
    announceProducerRs.includes('pub fn disk_low(text: &str) -> Value') &&
    announceProducerRs.includes('pub fn component_fault(text: &str) -> Value'),
  'announce_producer.rs::P0 严重故障映射',
);
check(
  'P0 severe alerts always keep visual OSD and monitor tests exist',
  announceRs.includes('PolicyGate { block: None, visual_required: true }') &&
    faultMonitorRs.includes('fn disk_hysteresis_uses_enter_and_recover_thresholds()') &&
    faultMonitorRs.includes('fn edge_latch_fires_once_and_rearms_after_recovery()') &&
    faultMonitorRs.includes('fn inspect_file_classifies_missing_small_bad_magic_and_valid_pe()') &&
    announceProducerRs.includes('fn p0_fault_events_default_to_severe_wording()') &&
    announceProducerRs.includes('(EventKind::DiskLow, "system", "P0", "disk", "disk.critical")'),
  'P0 视觉常开 + 故障监测单测',
);

// P1a 主页壳层：分组、接线、闸门顺序与文案同步（设计 v0.2 §9 / 复评 R2）。
check('chrono home group and onNavigate are wired',
  app.includes("id: 'chrono',") && app.includes("group: '主页'") &&
  app.includes('<ChronoRail onNavigate={goFromRail} />') && app.includes('function goFromRail(view: string)') &&
  chronoRail.includes('let { onNavigate }: { onNavigate?: (view: string) => void } = $props();'),
  'App.svelte NAV + ChronoRail.svelte props');
check('ownsKey excludes interactive controls before .chrono',
  (() => {
    const gate = chronoRail.indexOf('el.closest(\'button, a, input, select, textarea, nav, [tabindex], [role="textbox"]\')');
    const scope = chronoRail.indexOf("el.closest('.chrono')");
    return gate > -1 && scope > -1 && gate < scope && chronoRail.includes('if (el && el.closest(\'button, a, input');
  })(),
  'ChronoRail.svelte::ownsKey 排除交互件先于视图容器');
check('chrono META ops mirror real onKey bindings',
  app.includes("['移动焦点', '← → ↑ ↓']") && app.includes("['打开', 'Enter / Space']") &&
  app.includes("['加入意图队列', 'I']") && app.includes("['回到现在', 'T']") &&
  !app.includes("['切换轨道密度', 'D']"),
  'App.svelte META.chrono.ops');
check('home shortcuts derive from existing stores only',
  chronoRail.includes('badgeFromConfig($sourceConfig)') && chronoRail.includes('$epgChannels.length') &&
  chronoRail.includes('$playlistSession.data.count') && chronoRail.includes('$settings.voice.announcements.enabled') &&
  chronoRail.includes('<p class="v-eyebrow">主页 · HOME</p>') &&
  !stripCssComments(chronoRail).includes('clamp('),
  'ChronoRail.svelte homeEntries + eyebrow + 无 clamp()');

// P1b 筛选与详情条（设计 v0.2 §9 新增静态断言 / §12 序 2、3、6）。
check('cardList is the only focus/visible/detail candidate set',
  chronoRail.includes('let cardList = $derived.by(') &&
  chronoRail.includes("focusHorizontal(focus, dir === 'right', cardList, now)") &&
  chronoRail.includes("focusVertical(focus, dir === 'down', cardList, now)") &&
  chronoRail.includes('return cardList.find((c) => c.track === focus.track && contains(c, focus.t)) ?? null;') &&
  chronoRail.includes('let visibleCards = $derived(cardList.filter(') &&
  chronoRail.includes('let focusCard = $derived(pinnedOrTimeCard());') &&
  chronoRail.includes('const pinned = cardList.find((c) => c.id === pinnedCardId);'),
  'ChronoRail.svelte §3-2：筛选结果必须传给几何/焦点函数与派生显示');
check('wake edges derive from cardList and intent deadlines with one timer',
  chronoRail.includes("const edges = cardList.flatMap((c) => [c.start_ts, c.end_ts])") &&
  chronoRail.includes('$intents.filter((i) => i.time_ms > 0)') &&
  chronoRail.includes('i.time_ms - 15 * 60_000') &&
  chronoRail.includes('nextWakeMs(Date.now(), edges, step)') &&
  (chronoRail.match(/id = setTimeout\(/g) || []).length === 1 &&
  !chronoRail.includes('setInterval'),
  'ChronoRail.svelte §3-4：单时钟、cardList + $intents 临期/到期边缘');
check('slash and Escape are handled before ownsKey gate',
  (() => {
    const body = chronoRail.slice(chronoRail.indexOf('function onKey(event: KeyboardEvent)'));
    const slash = body.indexOf("event.key === '/'");
    const esc = body.indexOf("event.key === 'Escape'");
    const gate = body.indexOf('if (!ownsKey(event)) return;');
    return slash > -1 && esc > -1 && gate > -1 && slash < gate && esc < gate && body.includes('focusSearch()');
  })(),
  'ChronoRail.svelte §5.7：/ 聚焦搜索、Esc 退出筛选先于闸门');
check('filter bar and collapsible detail bar exist without clamp()',
  chronoRail.includes('class="chrono-filters"') && chronoRail.includes('bind:this={searchEl}') &&
  // 轨道显隐开关已并入轨名（重新设计 v0.3），按下态仍由 aria-pressed 承载。
  chronoRail.includes('aria-pressed={trackOn[track]}') && chronoRail.includes('aria-pressed={phaseFilter === p.value}') &&
  chronoRail.includes('function clearFilters()') && chronoRail.includes('function toggleTrack(t: Track)') &&
  chronoRail.includes('class="detail-bar" class:collapsed={!detailOpen}') &&
  chronoRail.includes('aria-expanded={detailOpen}') && chronoRail.includes('window.innerHeight >= 600') &&
  chronoRail.includes('显示 {cardList.length} / {cards.length} 张') &&
  chronoRail.includes('class="rail-empty"') && !stripCssComments(chronoRail).includes('clamp('),
  'ChronoRail.svelte §5.3 / §5.4 / §8：筛选条、空态、方案 A 可折叠详情条');

// P1b 后半：全局统计条（§5.6）与全键位表（§5.7）。
check('status bar exposes global counts derived from unfiltered cards',
  chronoRail.includes('let playingCount = $derived(cards.filter(') &&
  chronoRail.includes('let futureCount = $derived(cards.filter(') &&
  chronoRail.includes('let pastCount = $derived(cards.filter(') &&
  chronoRail.includes('let trackOnCount = $derived(TRACK_ORDER.filter(') &&
  chronoRail.includes('正在播 <b>{playingCount}</b>') && chronoRail.includes('可预约 <b>{futureCount}</b>') &&
  chronoRail.includes('aria-live="polite"') &&
  !chronoRail.includes('let playingCount = $derived(cardList.filter('),
  'ChronoRail.svelte §5.6：总览基于未筛选 cards，筛选不把总览变局部');
check('full keyboard map with Home/End/PgUp/PgDn and one shared view jump',
  chronoRail.includes("Home: 'first', End: 'last', PageUp: 'prev', PageDown: 'next'") &&
  chronoRail.includes("else if (action === 'prev') shiftView(-1);") &&
  chronoRail.includes("else if (action === 'next') shiftView(1);") &&
  chronoRail.includes("else if (action === 'first') jumpViewEdge('first');") &&
  chronoRail.includes("else if (action === 'last') jumpViewEdge('last');") &&
  chronoRail.includes('function jumpViewEdge(edge:') && chronoRail.includes("const next = edge === 'first' ? dayStart : dayStart + DAY_MS;") &&
  chronoRail.includes("if (!ownsKey(event)) return;"),
  'ChronoRail.svelte §5.7：键位表与冲突矩阵、夹取口径同 shiftView');
check('help and legend document the new keys',
  chronoRail.includes('PgUp / PgDn 前后翻一屏') && chronoRail.includes('键位优先级') &&
  chronoRail.includes('Home/End 首末段 · PgUp/PgDn 翻屏') &&
  app.includes("['移动焦点', '← → ↑ ↓']") && app.includes("['打开', 'Enter / Space']"),
  'ChronoRail.svelte 帮助/图例 + App.svelte META.chrono.ops 仍四项');

// P2 真实数据适配层（设计 v0.2 §5.2 / §7）：只依赖现有 store，不新增命令。
check('homeFeed maps EPG start_ms/stop_ms and keeps the adapter read-only',
  has('src/lib/stores/homeFeed.ts') &&
  homeFeed.includes('start_ts: p.start_ms') && homeFeed.includes('end_ts: p.stop_ms') &&
  homeFeed.includes('names.get(p.channel_id)') && homeFeed.includes('p.continues_next') &&
  homeFeed.includes('epgChannels, epgProgrammes, epgDayStart, playlistSession, bookProgressRecent, audioSessions, homeLiveChannel, watchHistory') &&
  homeFeed.includes('function readingCards(') && homeFeed.includes('function audioCards(') &&
  homeFeed.includes('nav: Record<string, HomeNav>') &&
  homeFeed.includes('byTrack') && homeFeed.includes('demoFallback') &&
  homeFeed.includes('wakeExcludes') &&
  !homeFeed.includes('sendCommand') && !homeFeed.includes('onNativeEvent'),
  'src/lib/stores/homeFeed.ts §5.2：字段口径、continues 取舍、不发宿主命令');
// R71：EPG 频道 ↔ 播放列表从「靠名字猜」升级为「身份键优先」。
// 中枢 /sub/epg.xml?bind=1 的 <display-name> 可能被 EPG 侧声明覆盖（v1.75 口径：同一 id 两边都有时
// 展示名取 EPG 的），与播放列表里的名字并不相同；而 channel id 与 M3U 的 tvg-id 是同一把键（rh:…），
// 相等是确定的。名字兜底必须保留——第三方 EPG（cctv1 这类）遇上无 tvg-id 的播放列表只能靠名字。
// R71：匹配逻辑已抽到 epgMatch.ts（纯函数，能真跑断言，见 stores-probe.mjs），
// 这里只保证「接对了线」——homeFeed 不许再留私有实现，且调用点确实走新模块。
check('R71 epg channel matches playlist by identity key first',
  homeFeed.includes("from './epgMatch'") &&
  homeFeed.includes('matchPlaylistForChannel(c, items)') &&
  homeFeed.includes('matchPlaylistById(p.channel_id, items) ?? matchPlaylistByName(') &&
  !homeFeed.includes('function matchItemById(') &&
  !homeFeed.includes('function matchChannel(') &&
  !homeFeed.includes('.find((c) => matchItem(c.name, items))') &&
  read('src/lib/stores/epgMatch.ts').includes('matchPlaylistById(channel.id, items) ?? matchPlaylistByName(channel.name, items)'),
  'homeFeed.ts 走 epgMatch.ts：id 精确命中优先，名字仅作兜底');
// R73：中枢出口的 `fluxhub-kind` / catalog 的 `hint_kind` 落到界面层，开始影响播放语义。
// 口径是**只往点播拉**：`vod` 能压过扩展名（HLS 点播的地址恒为 .m3u8，扩展名这一层永远判不出来），
// 而 `live` 不推翻地址判断——误判方向不对称，把点播当直播会播完重播+恢复乱跳，比播完就停更烦人。
// 判型本身抽到 watchKind.ts 在 stores-probe 里真跑；这里只钉「接线一条不丢」：
// 订阅解析 → 列表条目 → 播放队列（逐条带 kind）→ 上下文 → 播放语义/观看记录。
check('R73 stream kind reaches playback semantics (vod only)',
  read('src/lib/stores/watchKind.ts').includes('export function watchKindForUrl(url: string, itemKind?: string | null)') &&
  read('src/lib/stores/watchStore.ts').includes("export { watchKindForUrl } from './watchKind';") &&
  read('src/lib/stores/playerContext.ts').includes('kind?: string') &&
  read('src/lib/stores/playQueue.ts').includes('kind?: string') &&
  read('src/lib/components/PlaylistImport.svelte').includes('watch: watchKindForUrl(item.url, item.kind),') &&
  read('src/lib/components/PlaylistImport.svelte').includes('kind: item.kind,') &&
  read('src/lib/components/PlaylistImport.svelte').includes('url: row.main.url,') &&
  read('src/lib/components/PlaylistImport.svelte').includes('kind: row.main.kind,') &&
  playerView.includes('const nextWatch = watchKindForUrl(next.url, next.kind);') &&
  playerView.includes('watch: nextWatch, kind: next.kind') &&
  playerView.includes("return playbackKind(url, ctx.watch === 'vod', ctx.kind) === 'live';") &&
  playerView.includes("return c.watch === 'vod' || kindDeclaresVod(c.kind);") &&
  // 换台两条路都会重写上下文：在播时换台只写 startMs/watch，必须同时把 kind 换掉，
  // 否则沿用上一个台的类型；新会话起点（openPlayer）则要显式清空，不能继承。
  read('src/lib/stores/channelSwitch.ts').includes('ch: row.no,') &&
  read('src/lib/stores/channelSwitch.ts').includes("watch: 'none', kind: item.kind") &&
  read('src/App.svelte').includes('relay, kind: undefined'),
  'kind 从订阅解析 → 列表 → 队列 → 上下文 → 播放语义一条不丢');

// R82：播放列表视图折成一台一行（R80 只折了频道号，这一轮把渲染也折了）。
// 关键不变式：**行键仍是条目 index**（该台在当前结果里的第一条），所以 `data-row`、
// `selectedIndex`、roving tabindex 与虚拟滚动全是原来那套坐标，不引入第二套映射；
// 折叠只发生在渲染层，用户选的排序（原始/名称/分组）原样保留。
check('R82 playlist view folds to one row per channel, row key stays an item index',
  read('src/lib/stores/playlistModel.ts').includes('export function foldView(items: PlaylistItem[]): ViewRow[]') &&
    read('src/lib/stores/playlistModel.ts').includes('export function rowKeyOf(rows: ViewRow[], index: number): number | null') &&
    read('src/lib/stores/playlistModel.ts').includes('allMatches: PlaylistItem[];') &&
    read('src/lib/components/PlaylistImport.svelte').includes('const rowsView = $derived(foldView(visible));') &&
    read('src/lib/components/PlaylistImport.svelte').includes('{#each rendered as row, i (row.key)}') &&
    read('src/lib/components/PlaylistImport.svelte').includes('data-row={row.key}') &&
    read('src/lib/components/PlaylistImport.svelte').includes('tabindex={rowTabStop === row.key ? 0 : -1}') &&
    read('src/lib/components/PlaylistImport.svelte').includes('logoFailed[row.key] = true;') &&
    // 选中值可能是备线 index（上次播的是第二条线 / 收藏命中的是备线地址）→ 收敛到台行键，
    // 否则详情条按行键找不到人，界面上等于「没选中」。
    read('src/lib/components/PlaylistImport.svelte').includes('const k = rowKeyOf(rowsView, selectedIndex);') &&
    // 队列一台一项，并带 id 供换台起播失败时回查备线（R82 同时补上 stepChannel 的在播分支）。
    read('src/lib/stores/channelSwitch.ts').includes('id: row.main.id,') &&
    read('src/lib/stores/channelSwitch.ts').includes('const lines = fallbackFor(items, target);'),
  '视图一行一台（行键=台首条 index）、选中收敛备线、队列带 id 可回查备线');

// R83：用了备线要让人看得见。`tried` 由 channelSwitch 写进 playerContext（横幅读它），
// 取值规则抽到 lineBadge（首发成功 / 只有一条线 / 脏数据都不显示）；全部线路都试过还失败时，
// 交互 OSD 的文案补一句「已试 N 条线路」，别让用户以为只试了一条就放弃。
check('R83 fallback line is visible: banner badge + failure text carry tried',
  read('src/lib/stores/playerContext.ts').includes('lineTried?: number;') &&
    read('src/lib/stores/playerContext.ts').includes('lineTotal?: number;') &&
    read('src/lib/stores/channelSwitch.ts').includes('setPlayerContext({ lineTried: i + 1, lineTotal: lines.length });') &&
    // 换台/起播前必须先清痕迹，否则上一次的「备线 2/3」会挂到这一次首发成功的台上。
    read('src/lib/stores/channelSwitch.ts').includes('lineTried: undefined, lineTotal: undefined') &&
    read('src/lib/stores/lineBadge.ts').includes('export function lineBadge(tried?: number, total?: number): LineBadge | null') &&
    read('src/lib/components/PlayerView.svelte').includes('line: lineBadge(c.lineTried, c.lineTotal) ?? undefined,') &&
    read('src/lib/components/PlayerView.svelte').includes('备线 {channelBanner.line.tried}/{channelBanner.line.total}') &&
    read('src/lib/stores/remote.ts').includes('（已试 ${out.tried} 条线路）'),
  '备线可见：上下文写 tried/total、横幅显示「备线 N/M」、全失败文案带「已试 N 条线路」');


check('R85 catalog delta is consumed with a snapshot, not a hollow log',
  // 协议闸：认不出 `relay.catalog.v1` 就必须回退全量，绝不能把 `{items:[]}` 读成「0 条变更」。
  read('src-tauri/src/plugins/catalog_sync.rs').includes('pub const PROTOCOL: &str = "relay.catalog.v1";') &&
    read('src-tauri/src/plugins/catalog_sync.rs').includes('if v.get("protocol").and_then(Value::as_str) != Some(PROTOCOL)') &&
    // 派生只认 `/sub/catalog.json`，其余形态返回 None 走全量（不猜）。
    read('src-tauri/src/plugins/catalog_sync.rs').includes('strip_suffix("/sub/catalog.json")') &&
    read('src-tauri/src/plugins/catalog_sync.rs').includes('parts.retain(|p| !p.starts_with("since="))') &&
    // up_to_date 必须保住清单；reset 必须整包替换（不能当部分更新合并）。
    read('src-tauri/src/plugins/catalog_sync.rs').includes('} else if !d.up_to_date {') &&
    read('src-tauri/src/plugins/catalog_sync.rs').includes('if d.full || d.reset {') &&
    // 接线：catalog 源走 sync_catalog，且回退时把快照清掉（不留「版本号说有、内容对不上」）。
    read('src-tauri/src/plugins/source_iptv.rs').includes('fn sync_catalog(') &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('let since = if trust { memo.rev } else { 0 };') &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('*memo = Default::default();') &&
    // 口径出到报告与界面：字段明细为空时要说「不可知」，不能说成「无变化」。
    read('src/lib/components/SourceManager.svelte').includes('变动明细不可知（中枢说改了，但没给字段）'),
  'R85 目录增量：协议闸 + URL 派生 + up_to_date 保清单 + reset 整包 + 回退清快照 + 界面说清「不可知」');


// R87：中枢的字段级明细必须结构化、并翻成人话。R85 版把它压成一行机器串
// （`rh:A|G:status; rh:B|G:title+url`）直接贴到界面上——用户在报告里看到的是一行编码。
// 更要紧的是「Rust 侧拼字符串、TS 侧再解析回来」这种写法：任一侧改个分隔符，
// 另一侧只会少显示一半明细，且**不会报错**。
check('R87 catalog change notes are structured and humanized',
  // Rust 侧：结构体序列化出去，不再拼串
  read('src-tauri/src/plugins/source_iptv.rs').includes('pub struct CatalogFieldNote {') &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('pub catalog_fields: Vec<CatalogFieldNote>,') &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('pub catalog_fields_more: u32,') &&
    // 空 fields 必须保留（它不是「没变」）；按 id 稳定排序；超限截断但要计数
    read('src-tauri/src/plugins/source_iptv.rs').includes('fn to_field_notes(') &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('out.sort_by(|a, b| a.id.cmp(&b.id));') &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('out.truncate(CATALOG_FIELD_NOTE_MAX);') &&
    // TS 侧：类型跟着结构走
    read('src/lib/stores/sourceModel.ts').includes('export interface CatalogFieldNote {') &&
    read('src/lib/stores/sourceModel.ts').includes('catalogFields: CatalogFieldNote[];') &&
    // 人话化：字段名翻译、身份键解码（从右边切不腰斩标题）、三条文案分支
    read('src/lib/stores/catalogChange.ts').includes("status: '探活',") &&
    read('src/lib/stores/catalogChange.ts').includes("const cut = body.lastIndexOf('|');") &&
    read('src/lib/stores/catalogChange.ts').includes("if (note.op === 'delete') return '下线';") &&
    read('src/lib/stores/catalogChange.ts').includes("return '明细不可知';") &&
    // 界面真的用上了：逐条列表 + 「另有 N 条」+ 不再整串直贴
    read('src/lib/components/SourceManager.svelte').includes('summarizeChanges(') &&
    read('src/lib/components/SourceManager.svelte').includes('另有 {catalogChanges.more} 条变动未列出') &&
    read('src/lib/components/SourceManager.svelte').includes('· 变动明细见下') &&
    !read('src/lib/components/SourceManager.svelte').includes('· 变动明细 {$sourceReport.catalogFields}'),
  'R87 目录变更明细：结构化 + 身份键解人话 + 空 fields 三态分开 + 截断折「另有 N 条」');


check('R88 oversized snapshot never becomes the whole playlist',
  // 上限按中枢最坏情况倒推：5000 条目 × 默认 3 线路 = 15000 行，取 20000。
  // 低于它就会常态化「每次刷新都整包重拉」—— 增量被关掉且毫无提示（R87 之前是 6000）。
  read('src-tauri/src/plugins/catalog_sync.rs').includes('pub const SNAPSHOT_MAX_LINES: usize = 20_000;') &&
    // 判定前移到发请求之前：带着旧 rev 去问，增量并进空快照就只剩几条。
    read('src-tauri/src/plugins/source_iptv.rs').includes(
      'let trust = memo.base == base && memo.lines.len() <= cs::SNAPSHOT_MAX_LINES;'
    ) &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('let since = if trust { memo.rev } else { 0 };') &&
    // 超限早退必须发生在 full/reset 判断之后——整包替换跟旧快照多大无关。
    read('src-tauri/src/plugins/catalog_sync.rs').includes(
      'if !(d.full || d.reset) && snap.lines.len() > SNAPSHOT_MAX_LINES {'
    ) &&
    read('src-tauri/src/plugins/catalog_sync.rs').includes('rep.overflow = true;') &&
    read('src-tauri/src/plugins/catalog_sync.rs').includes('rep.lines = 0;\n        return rep;') &&
    // 报告与界面：超限是「本地快照不合格、被迫重打」，不能与「中枢要求整包」混成一句。
    read('src/lib/stores/sourceModel.ts').includes('catalogOverflow: boolean;') &&
    read('src/lib/components/SourceManager.svelte').includes('（本地快照超限，已重新整包打底）'),
  'R88 快照超限：上限按中枢倒推 + 判定前移 + 不把增量当整份清单 + 与 reset 分开说');

// R89：中枢撤掉线路之后，收藏 / 最近播放指着的那条地址就成了死链——用户点开播不出来，
// 还得自己猜是订阅源坏了还是网络问题。客户端要把「哪条地址没了」带到报告，
// 并且只提示、不自动清理（源抖动一样会下线，自动删收藏是不可逆的）。
check('R89 removed lines reach the report, and only prompt never auto-clean',
  // 补丁层：整组下线 + 线路缩水两种撤法都要抓到
  read('src-tauri/src/plugins/catalog_sync.rs').includes('pub removed: Vec<String>,') &&
    read('src-tauri/src/plugins/catalog_sync.rs').includes(
      'if !fresh.iter().any(|l| &l.url == u) {\n                    rep.removed.push(u.clone());'
    ) &&
    read('src-tauri/src/plugins/catalog_sync.rs').includes('rep.removed.extend(gone);') &&
    // 还在清单里的地址（同一响应里转给别的频道）不能报下线
    read('src-tauri/src/plugins/catalog_sync.rs').includes('rep.removed.retain(|u| !alive.contains(u.as_str()));') &&
    // 报告层：跨源累加 + 排序去重 + 截断计数
    read('src-tauri/src/plugins/source_iptv.rs').includes('pub catalog_removed: Vec<String>,') &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('pub const CATALOG_REMOVED_MAX: usize = 80;') &&
    read('src-tauri/src/plugins/source_iptv.rs').includes('outcome.report.catalog_removed_more =') &&
    // 前端：按 url 比对、清空格、去重、分别报收藏与最近
    read('src/lib/stores/offlineLink.ts').includes('export function hitsOffline(') &&
    read('src/lib/stores/offlineLink.ts').includes("return String(u ?? '').trim();") &&
    read('src/lib/stores/offlineLink.ts').includes('export function offlineNotice(') &&
    read('src/lib/stores/offlineLink.ts').includes('不会自动删除') &&
    // 界面：只说清 + 给按钮，删除必须是用户点的
    read('src/lib/components/SourceManager.svelte').includes('hitsOffline($favorites, $watchHistory,') &&
    read('src/lib/components/SourceManager.svelte').includes('清理这 {offline.favorites.length} 个失效收藏') &&
    read('src/lib/stores/sourceModel.ts').includes('catalogRemoved: string[];'),
  'R89 下线联动：两种撤法都抓到 + 转给别人的地址不算下线 + 只提示不自动清理');

// R72/R73：`SourceKind` 是两端共用的取值域，Rust `as_str()` 与前端 `PlaylistItem.kind`
// 必须逐字相同——前端只认 `'vod'` 来把语义拉成点播，字典一漂就静默失效（没有任何报错）。
check('R72 SourceKind values agree across Rust and TS',
  read('src-tauri/src/seam/mod.rs').includes('SourceKind::Live => "live"') &&
  read('src-tauri/src/seam/mod.rs').includes('SourceKind::Vod => "vod"') &&
  read('src-tauri/src/seam/mod.rs').includes('SourceKind::Book => "book"') &&
  read('src-tauri/src/seam/mod.rs').includes('SourceKind::File => "file"') &&
  read('src/lib/stores/playlistModel.ts').includes("kind?: 'live' | 'vod' | 'book' | 'file'"),
  'seam::SourceKind::as_str 与 playlistModel.PlaylistItem.kind 取值域一致');
// 时间轴重新设计 v0.3（docs/change-note-2026-12-25-0.6.92.md）：
// ① 直播轨单频道（71 频道叠在同一轨是「太乱」首因）；② 页头/控制条各一行，快捷入口收进弹层；
// ③ 轨道名即显隐开关；④ 焦点详情并入右栏；⑤ 时间轴满幅单屏（main.flush + .chrono flex）。
check('chrono redesign: single-channel live track with channel picker',
  read('src/lib/stores/homeFeed.ts').includes('export const homeLiveChannel = writable') &&
  read('src/lib/stores/homeFeed.ts').includes('export function setHomeLiveChannel(') &&
  read('src/lib/stores/homeFeed.ts').includes('function pickLiveChannel(') &&
  read('src/lib/stores/homeFeed.ts').includes('if (p.channel_id !== channelId) return;') &&
  chronoRail.includes('import { setHomeLiveChannel } from \'../stores/homeFeed\';') &&
  chronoRail.includes('aria-label="直播频道"') && chronoRail.includes('onchange={onLiveChannel}') &&
  chronoRail.includes('$homeFeed.liveChannelId') &&
  !homeFeed.includes('channelName ? `${channelName} · ${p.title}`'),
  'homeFeed.ts + ChronoRail.svelte：直播轨只映射选中频道，控制条下拉切换并记忆');
check('chrono redesign: one-line header and control strip, entries in a popover',
  chronoRail.includes('class="chrono-head"') && chronoRail.includes('class="ch-stats"') &&
  chronoRail.includes('class="quick-panel"') && chronoRail.includes('aria-expanded={quickOpen}') &&
  chronoRail.includes('class="chrono-filters"') && chronoRail.includes('class="filter-phases"') &&
  chronoRail.includes('class="seg" class:on={phaseFilter === p.value}') &&
  chronoRail.includes('class="nav-group"') && !chronoRail.includes('class="v-toolbar"') &&
  !chronoRail.includes('chrono-status') && !chronoRail.includes('class="v-banner notice"') &&
  chronoRail.includes('class="ch-notice" aria-live="polite"'),
  'ChronoRail.svelte：页头一行 + 控制条一行（筛选/工具栏/状态条三行合一），提示改为页头行内');
check('chrono redesign: track label toggles visibility, detail bar lives in the side panel',
  chronoRail.includes('<button class="lbl" class:off={!trackOn[track]} aria-pressed={trackOn[track]} onclick={() => toggleTrack(track)}') &&
  chronoRail.includes('<span class="lane-off">轨道已隐藏</span>') &&
  chronoRail.includes('<aside class="side">') && chronoRail.includes('class="detail-bar" class:collapsed={!detailOpen}') &&
  chronoRail.includes('class="intent-head"') && chronoRail.includes('class="legend"') &&
  app.includes('class:flush={view === \'chrono\'}') && app.includes('main.flush { padding: 0; }') &&
  chronoRail.includes('height: 100%; min-height: 552px;') &&
  !stripCssComments(chronoRail).includes('clamp('),
  'ChronoRail.svelte + App.svelte：轨名显隐、右栏「焦点 + 意图」、main.flush 满幅单屏');
// 时间轴减线 v0.4（docs/change-note-2026-12-25-0.6.95.md）：轨道区只留「现在」蓝线与意图虚线，
// 删整点格线 / 半小时短刻度 / 卡片左侧色条与全周描边（含 future 虚线框），状态改三档底色，焦点只画单圈描边。
check('chrono declutter: no grid lines or ticks, borderless state-tiered cards, single focus ring',
  !chronoRail.includes('halfTicks') && !chronoRail.includes('half-tick') &&
  !chronoRail.includes('class="grid-line"') && !chronoRail.includes('class:day={tick.day} style="left:{tick.x}px; top:{gridTop}px') &&
  !stripCssComments(chronoRail).includes('.grid-line') && !stripCssComments(chronoRail).includes('.half-tick') &&
  !stripCssComments(chronoRail).includes('.card::before') &&
  !chronoRail.includes('border: 1px solid var(--accent);') &&
  chronoRail.includes('.axis { position: relative; }') &&
  chronoRail.includes('.card.past { background: var(--surface-1); }') &&
  chronoRail.includes('.card.future { background: var(--surface-1); }') &&
  chronoRail.includes('.card.playing { background: var(--surface-2); }') &&
  chronoRail.includes('.card.focused { outline: 2px solid var(--accent); outline-offset: 1px; }') &&
  chronoRail.includes('border: 0; background: transparent;') &&
  chronoRail.includes('gap: 3px; padding-left: 12px; }') &&
  chronoRail.includes('.side { box-sizing: border-box; min-width: 0; min-height: 0; height: 100%; display: flex; flex-direction: column; overflow: hidden; background: var(--surface-1); }') &&
  !chronoRail.includes('border-left: 1px solid var(--divider)') &&
  chronoRail.includes('.focus-cell { position: absolute; box-sizing: border-box; pointer-events: none; border-radius: 10px; background: var(--accent-soft); }'),
  'ChronoRail.svelte：无格线/短刻度/卡片色条与描边；三档底色 + 单圈焦点描边 + 无标签列/右栏竖线');
check('native select popup follows theme color-scheme (no white-on-white options)',
  styleCss.includes(':root { color-scheme: dark; }') &&
  styleCss.includes(":root[data-theme='C'] { color-scheme: light; }") &&
  chronoRail.includes('class="ch-select"'),
  'style.css：:root color-scheme dark（A/B）+ C 主题 light，原生 <select> 弹层不再白底浅字（用户截图）');
check('second launch wakes the existing window instead of spawning a duplicate host',
  mainRs.includes('mod instance;') &&
  mainRs.includes('if !instance::claim() {') &&
  instanceRs.includes('Local\\\\FluxHubHost') &&
  instanceRs.includes('CreateMutexW') &&
  instanceRs.includes('ERROR_ALREADY_EXISTS') &&
  instanceRs.includes('FindWindowW') &&
  instanceRs.includes('ShowWindow(hwnd, SW_RESTORE)') &&
  instanceRs.includes('ShowWindow(hwnd, SW_SHOW)') &&
  instanceRs.includes('pub const WAIT_MAIN_MS: u64 = 2500;') &&
  instanceRs.includes('if let Some(hwnd) = wait_main_window(WAIT_MAIN_MS)') &&
  instanceRs.includes('AttachThreadInput') && instanceRs.includes('BringWindowToTop') &&
  instanceRs.includes('if reclaim_from_stale()') && instanceRs.includes('fn sibling_host_pids()') &&
  instanceRs.includes('TerminateProcess') &&
  mainRs.includes('tauri::RunEvent::Ready') && mainRs.includes('let _ = window.unminimize();'),
  'windows-shell/src/instance.rs + main.rs：快捷方式重复点击/启动竞态等待/无主窗残留自愈（结束同名旧宿主接管启动）+ AttachThreadInput 前置唤回');
check('chrono home falls back per track with visible demo markers',
  chronoRail.includes("import { homeFeed, demoTrackNames, fmtWatchDuration, type HomeSource, type HomeNav } from '../stores/homeFeed';") &&
  chronoRail.includes('let cards = $derived.by(') &&
  chronoRail.includes('if (track === \'live\' && $epgChannels.length > 0) return [];') &&
  chronoRail.includes('return buildDemoTrack(track);') &&
  chronoRail.includes('$homeFeed.demoFallback[track]') && chronoRail.includes('$homeFeed.labels[track]') &&
  chronoRail.includes('部分内容为演示数据') && chronoRail.includes('class="demo-tag"') &&
  chronoRail.includes('cardLabel(focusCard)') &&
  chronoRail.includes('$homeFeed.wakeExcludes.includes(t)'),
  'ChronoRail.svelte §5.2 / D1：逐轨回落、页头/轨标签/详情条可见标记');
check('chrono redesign: empty live channel stays empty (no demo trap, picker stays)',
  homeFeed.includes('demoFallback.live = live.cards.length === 0 && $channels.length === 0;') &&
  chronoRail.includes('{#if $epgChannels.length > 0}') && !chronoRail.includes('!$homeFeed.demoFallback.live') &&
  chronoRail.includes('该频道本时段暂无节目'),
  'homeFeed.ts + ChronoRail.svelte：有频道表但所选频道本时段无节目 → 空轨提示，不回落演示、下拉不消失（真机验收发现）');
check('activate three states wait for player:opened and never fake success',
  chronoRail.includes("await bridge.sendCommand('play_open'") &&
  chronoRail.includes("event.topic === 'player:opened'") &&
  chronoRail.includes("event.topic === 'player:error'") &&
  chronoRail.includes("finishActivate('ok', '已打开'") && chronoRail.includes('ACTIVATE_TIMEOUT_MS') &&
  chronoRail.includes('if (!src)') && chronoRail.includes('const off = bridge.onNativeEvent') &&
  (chronoRail.match(/id = setTimeout\(/g) || []).length === 1 && !chronoRail.includes('setInterval'),
  'ChronoRail.svelte §5.4 / D3：演示不发命令、成功只认回执、失败/超时，单唤醒时钟');
check('intent due/soon/ignored states stay derived and never write back to store',
  chronoRail.includes('function intentPhase(it: IntentRow)') &&
  chronoRail.includes('let intentView = $derived([...$intents].sort(') &&
  chronoRail.includes('class:due={ph ===') && chronoRail.includes('class:soon={ph ===') &&
  chronoRail.includes('class="i-act-btn"') && chronoRail.includes('function ignoreIntent(it: IntentRow)') &&
  chronoRail.includes('function runIntent(it: IntentRow)') && chronoRail.includes('await activate();') &&
  chronoRail.includes('pendingOverwrite') && chronoRail.includes('let dueCount = $derived(') &&
  !chronoRail.includes('intents.set('),
  'ChronoRail.svelte §5.5 / D4：只标记、不自动播/删、不去重静默插队首');
check('chrono home loads EPG on mount for cold-start real data',
  chronoRail.includes("import { onMount } from 'svelte';") &&
  chronoRail.includes("import { epgChannels, epgProgrammes, loadEpgDay } from '../stores/epgStore';") &&
  chronoRail.includes('void loadEpgDay();') && chronoRail.includes('void loadBookProgressRecent();') &&
  chronoRail.includes('void loadAudioSessions();'),
  'ChronoRail.svelte §5.2：冷启动落主页即走既有 store 加载，不改命令/时钟');
check('clicking a rail card pins its exact id against overlapping EPG programmes',
  chronoRail.includes('let pinnedCardId = $state<string | null>(null);') &&
  chronoRail.includes('pinnedCardId = c.id; focus = { track, t: c.start_ts };') &&
  chronoRail.includes('return pinnedCardId ? c.id === pinnedCardId : focus.track === c.track && contains(c, focus.t);') &&
  chronoRail.includes('function pinnedOrTimeCard(): RailCard | null') &&
  chronoRail.includes('let focusCard = $derived(pinnedOrTimeCard());') &&
  (chronoRail.match(/pinnedCardId = null;/g) || []).length >= 6,
  'ChronoRail.svelte：重叠节目点击锁定具体卡，键盘/筛选/定位清锁，不改 Focus 几何契约');

// 桌宠接线（design/windows/desktop-pet.md §3 / §6）：宿主侧管道、拉起、打包与页内导航。
const petIpc = read('windows-shell/src/pet_ipc.rs');
const petSideIpc = read('pet-shell/src/ipc.rs');
const releasePs1 = read('windows-shell/release.ps1');
check('pet ipc suffix and pipe names match on both sides',
  read('shared/pet_pipe.rs').includes('std::env::var("USERNAME").unwrap_or_default().hash(&mut h);') &&
  read('shared/pet_pipe.rs').includes('std::env::var("LOCALAPPDATA")') &&
  read('shared/pet_pipe.rs').includes('fluxhub-main-{}') && read('shared/pet_pipe.rs').includes('fluxhub-pet-{}') &&
  mainRs.includes('#[path = "../../shared/pet_pipe.rs"]') &&
  read('pet-shell/src/main.rs').includes('#[path = "../../shared/pet_pipe.rs"]') &&
  petIpc.includes('main_pipe_name, pet_pipe_name') && petSideIpc.includes('main_pipe_name, pet_pipe_name'),
  'shared/pet_pipe.rs 单源 + 两侧 #[path] 共用：同一 DefaultHasher 后缀与管道名');
check('pet wired into host setup: listener + spawn + events',
  mainRs.includes('mod pet_ipc;') && mainRs.includes('pet_ipc::spawn_listener(app.handle().clone());') &&
  mainRs.includes('pet_ipc::spawn_pet();') &&
  read('windows-shell/src/announce.rs').includes('crate::pet_ipc::notify(') &&
  read('windows-shell/src/announce.rs').includes('"announce.visual",') &&
  read('windows-shell/src/announce_producer.rs').includes('crate::pet_ipc::notify("task.done"') &&
  app.includes("event.topic === 'pet:cmd'"),
  'main.rs setup + announce/producer notify + App.svelte pet:cmd');
check('pet exe built by release and bundled into MSI resources',
  releasePs1.includes("Join-Path $RepoRoot 'pet-shell'") && releasePs1.includes('fluxhub-pet.exe') &&
  cfg.includes('"../pet-shell/target/release/fluxhub-pet.exe": "fluxhub-pet.exe"') &&
  read('windows-shell/src/pet_ipc.rs').includes('dir.join("tools").join("pet").join("fluxhub-pet.exe")') &&
  read('windows-shell/src/pet_ipc.rs').includes('dir.join("fluxhub-pet.exe")'),
  'release.ps1 [1c/5] → tauri.conf.json resources（桌宠与主 exe、WebView2Loader.dll 同目录）→ spawn 候选路径');

// 桌宠窗口「三无」（0.6.96）：release 不带控制台窗口；主窗不进任务栏/Alt+Tab、不抢焦点。
const petMainSrc = read('pet-shell/src/main.rs');
check('pet is windowless: no console subsystem, toolwindow/no-taskbar style reapplied after show',
  petMainSrc.includes('#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]') &&
  petMainSrc.includes('WS_EX_TOOLWINDOW') && petMainSrc.includes('& !(WS_EX_APPWINDOW as isize)') &&
  petMainSrc.includes('SWP_FRAMECHANGED') &&
  petMainSrc.includes('let _ = win.show();\n            // tao 的 show 会重写 GWL_EXSTYLE：重贴「不进任务栏 / Alt+Tab / 不抢焦点」。\n            apply_exstyle(&win);') &&
  petMainSrc.includes('// 必须在 show 之后：tao 在 show 时重写扩展样式，先贴会被抹掉。\n    apply_exstyle(&window);') &&
  read('windows-shell/src/pet_ipc.rs').includes('const CREATE_NO_WINDOW: u32 = 0x0800_0000;') &&
  read('windows-shell/src/pet_ipc.rs').includes('cmd.creation_flags(CREATE_NO_WINDOW);'),
  'pet-shell/src/main.rs windows_subsystem + apply_exstyle(TOOLWINDOW/NOACTIVATE、清 APPWINDOW、FRAMECHANGED、show 后重贴)；pet_ipc.rs spawn CREATE_NO_WINDOW');

// 桌宠随软件启动、随软件关闭而关闭（生命周期绑定）：Job 强杀兜底 + 退出发 pet.quit + 桌宠看门狗 + 自启指宿主。
const petIpcSrc = read('windows-shell/src/pet_ipc.rs');
check('pet lifecycle follows host: job kill-on-close + quit notify + host watchdog + autostart runs host',
  petIpcSrc.includes('JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE') &&
  petIpcSrc.includes('AssignProcessToJobObject') &&
  petIpcSrc.includes('pub fn shutdown()') &&
  petIpcSrc.includes('"name\\":\\"pet.quit\\"') &&
  read('windows-shell/src/main.rs').includes('pet_ipc::shutdown();') &&
  petSideIpc.includes('name == "pet.quit"') &&
  petSideIpc.includes('app.exit(0);') &&
  petSideIpc.includes('Local\\\\FluxHubHost') &&
  petSideIpc.includes('OpenMutexW') &&
  petSideIpc.includes('host gone, exit') &&
  petMainSrc.includes('ipc::spawn_host_watchdog(app.handle().clone());') &&
  petMainSrc.includes('fn host_exe()') &&
  petMainSrc.includes('"/v", "FluxHubPet"') &&
  petMainSrc.includes('"FluxHub",') &&
  read('src/lib/components/SettingsView.svelte').includes('随 FluxHub 启动和关闭') &&
  read('src/pet/PetApp.svelte').includes("'随软件开机自启'") && !read('src/pet/PetApp.svelte').includes('（点击切换）') && !read('src/pet/PetApp.svelte').includes('（点击穿透）'),
  '0.6.96 follow：Job(KILL_ON_JOB_CLOSE) + RunEvent::Exit 发 pet.quit + 桌宠看门狗(Local\\FluxHubHost) + 自启写宿主 exe + 设置页文案');

// P3a/b/c（design/windows/chrono-home-p3.md v0.2，D7–D11）：宿主三命令 + 会话落盘 + 到期提醒 + 语音检索。
const storageRs = read('src-tauri/src/kernel/storage.rs');
const audioSessionRs = read('windows-shell/src/audio_session.rs');
const petApp = read('src/pet/PetApp.svelte');
const s7Ai = read('src-tauri/src/plugins/s7_ai_chain.rs');
check('p3 shared commands in SHARED_COMMANDS and dispatch_shared',
  hostApi.includes('"book_progress_recent",') && hostApi.includes('"chrono_intent_due",') &&
  hostApi.includes('"audio_session_recent",') &&
  hostApi.includes('"book_progress_recent" => Some(book_progress_recent(args))') &&
  hostApi.includes('"chrono_intent_due" => Some(chrono_intent_due(args))') &&
  hostApi.includes('"audio_session_recent" => Some(audio_session_recent(args))'),
  'host_api.rs §3.1/§3.2/§3.4：R1 最近阅读、R4 到期轻提醒、R2 播放会话只读查询');
check('p3 part A reading track uses persisted progress and recent query',
  storageRs.includes('pub fn book_progress_recent(&self, limit: usize)') &&
  storageRs.includes('ORDER BY b.updated_at DESC, b.book_id ASC') &&
  hostApi.includes('pub fn book_progress_recent(args: &Value)') &&
  hostApi.includes('pub fn book_chapter(args: &Value)') &&
  hostApi.includes('db.book_progress_save(&crate::kernel::storage::BookProgressRow::new(') &&
  hostApi.includes('"persisted": true') &&
  read('src/lib/stores/readingStore.ts').includes("'book_progress_recent'") &&
  read('src/lib/stores/homeFeed.ts').includes('阅读进度 · ${chapterLabel}') &&
  read('src/lib/stores/homeFeed.ts').includes('最近阅读 · ${bookLabel}'),
  'storage.rs + host_api.rs §3.1：book_chapter 带 offset 落 book_progress，homeFeed 出阅读卡');
check('p3 part A activate splits navigate from play without faking playback',
  chronoRail.includes('function navigateTo(target: RailCard, nav: HomeNav): void {') &&
  chronoRail.includes("pending = { seq, title: target.title, kind: 'navigate' };") &&
  chronoRail.includes('if (nav) { navigateTo(target, nav); return; }') &&
  chronoRail.includes('requestReader({ bookId: nav.bookId, chapterId: nav.chapterId, offset: nav.offset });') &&
  chronoRail.includes('finishActivate(\'ok\', \'已定位到阅读器\', seq);') &&
  chronoRail.includes('function cardNav(c: RailCard): HomeNav | null {') &&
  chronoRail.includes("pending.kind !== 'play'") &&
  readerDemo.includes('takeReaderTarget()') && readerDemo.includes('async function openTarget(t: ReaderTarget)'),
  'ChronoRail.svelte D7 + ReaderDemo：阅读卡 navigate 发定位请求；navigate 不发 play_open');
check('p3 part A intent due uses independent lightweight channel and pet intent.due',
  hostApi.includes('pub fn chrono_intent_due(args: &Value)') &&
  hostApi.includes('"chrono_intent_due: time_ms must be a positive integer"') &&
  !hostApi.includes('announcement_enqueue') &&
  chronoRail.includes("showOsdLevel(`安排已到期：${it.action}`") &&
  chronoRail.includes("'transient', `intent:${it.id}:${it.time_ms}`") &&
  chronoRail.includes("sendCommand('chrono_intent_due', {") &&
  mainRs.includes('mod audio_session;') &&
  mainRs.includes('if reply.ok && name == "chrono_intent_due" {') &&
  mainRs.includes('"intent.due",') &&
  petApp.includes("case 'intent.due':") && petApp.includes("showTransient(text || '安排已到期', '时间轴');") &&
  petApp.includes("case 'app.visibility':") && petApp.includes('mainVisible = !!d.visible;') &&
  mainRs.includes('WindowEvent::Focused(focused)') &&
  mainRs.includes('pet_ipc::notify("app.visibility", json!({ "visible": *focused }));') &&
  petApp.includes('if (mainVisible) return;'),
  'D10：chrono:intent_due 语义 + 主窗口 OSD + 桌宠 intent.due（happy/transient）+ app.visibility 抑制');
check('p3 part B audio sessions persist on player edges and expose recent query',
  hostApi.includes('pub const AUDIO_SESSION_NS: &str = "audio_session";') &&
  hostApi.includes('pub fn audio_session_begin(') && hostApi.includes('pub fn audio_session_end(') &&
  hostApi.includes('pub fn audio_session_close_stale()') && hostApi.includes('pub fn audio_session_list(') &&
  audioSessionRs.includes('pub fn kind_of(url: &str)') && audioSessionRs.includes('pub fn begin(title: &str, url: &str) -> Option<String>') &&
  audioSessionRs.includes('pub fn end(id: Option<&str>)') &&
  playerRs.includes('crate::audio_session::begin(&title, &url)') &&
  playerRs.includes('let ext_session = crate::audio_session::begin(&title, &url);') &&
  playerRs.includes('audio_sid: Arc<Mutex<Option<String>>>,') &&
  /crate::audio_session::end\(\s*player\s*\.audio_sid\s*\.lock\(\)/.test(playerRs) &&
  playerRs.includes('crate::audio_session::end(ext.session.as_deref())') &&
  playerRs.includes('crate::audio_session::end(audio_sid.lock().ok().and_then(|g| g.clone()).as_deref())') &&
  playerRs.includes('crate::audio_session::end(p.audio_sid.lock().ok().and_then(|g| g.clone()).as_deref())') &&
  mainRs.includes('host_api::audio_session_close_stale()') &&
  read('src/lib/stores/audioSessionStore.ts').includes("'audio_session_recent'") &&
  read('src/lib/stores/homeFeed.ts').includes('AUDIO_KIND_LABEL') &&
  read('src/lib/stores/homeFeed.ts').includes('收听 · ${title}') &&
  !hostApi.includes('CREATE TABLE audio_session'),
  'D8 方案 A：kv audio_session 落盘（play_open/eof/error/stop/外置结束）+ audio_session_recent，不新建表');
check('p3 part C voice search is local rule + whitelist action, no new host command',
  s7Ai.includes('TIMELINE_SEARCH_TRIGGERS') && s7Ai.includes('SEARCH_TRIGGERS') &&
  s7Ai.includes('Action::parse("x.fluxhub.chrono.search").ok()') &&
  s7Ai.includes('Action::parse("x.fluxhub.search").ok()') &&
  remoteTs.includes("case 'x.fluxhub.chrono.search':") &&
  remoteTs.includes("case 'x.fluxhub.search':") &&
  remoteTs.includes('export function chronoSearchKeyword(text: string): string') &&
  remoteTs.includes('export function globalSearchKeyword(text: string): string') &&
  remoteTs.includes('const kw = globalSearchKeyword(voiceText);') &&
  remoteTs.includes('requestChronoSearch(kw);') && remoteTs.includes('requestGlobalSearch(kw);') &&
  remoteTs.includes('apply(r.actionId, 1, text)') &&
  remoteTs.includes('apply(actionId, 1, text)') &&
  app.includes("import { chronoSearchRequest } from './lib/stores/chronoSearch';") &&
  app.includes("import { globalSearchRequest } from './lib/stores/globalSearchRequest';") &&
  chronoRail.includes('const req = $chronoSearchRequest;') &&
  chronoRail.includes("showOsdLevel(`时间轴命中 ${hits} 条：${req.kw}`") &&
  chronoRail.includes("showOsdLevel('没有匹配', req.kw") &&
  has('src/lib/stores/chronoSearch.ts') && has('src/lib/stores/globalSearchRequest.ts') &&
  has('src/lib/stores/readerTarget.ts') &&
  has('src/lib/stores/readingStore.ts') && has('src/lib/stores/audioSessionStore.ts') &&
  chronoRail.includes('lastSearchSeq = req.seq;') && chronoRail.includes('query = req.kw;') &&
  app.includes('const req = $globalSearchRequest;') && app.includes('handledGlobalSearchSeq = req.seq;') &&
  app.includes('query = req.kw;'),
  'D11/R47：normalize_voice 本地规则（时间轴 / 全局两层）→ remote.ts 白名单分支 → 主页 query 或顶栏全局搜索（不改焦点）');

// 桌宠语音（design/windows/desktop-pet.md v0.2 §5「桌宠语音」）：WebView2 本地系统语音念桌宠自己的短提示，
// 主壳 SAPI 已在念的 announce.speak.start 不重复念（只做口型/气泡）；静音写 pet.json；release 先构建桌宠页。
const petMainRs = read('pet-shell/src/main.rs');
check('pet voice speaks its own prompts via local web speech and yields to shell tts',
  petApp.includes("const synth: SpeechSynthesis | null =") &&
  petApp.includes('new SpeechSynthesisUtterance(p.text)') &&
  petApp.includes('if (!voiceOn || !synth) return false;') &&
  petApp.includes("speakAloud(text || '安排已到期', 'intent.due');") &&
  petApp.includes("speakAloud(text || '下载完成', 'task.done');") &&
  petApp.includes("speakAloud(text || '播放失败，请检查播放源', ev.name);") &&
  petApp.includes("case 'announce.speak.start':") && petApp.includes('stopAloud();') &&
  petApp.includes("synth.addEventListener('voiceschanged', warmVoices)") &&
  !petApp.match(/case 'announce\.speak\.start':[\s\S]{0,400}speakAloud\(/),
  'PetApp.svelte：intent.due / task.done / playback.failed / live.error 朗读；announce.speak.start 只让位不重复；voiceschanged 预热');
check('pet voice has emotional prosody presets and talking mouth waves',
  petApp.includes('const VOICE_TONES: Record<VoiceTone, Record<string, VoiceStyle>> = {') &&
  petApp.includes("'intent.due': { rate: 1.06, pitch: 1.55, volume: 1, tail: '嘿嘿，到时间啦，快去看看吧～' }") &&
  petApp.includes("'task.done': { rate: 1.14, pitch: 1.62, volume: 1, tail: '哇，真棒呀，哈哈哈～' }") &&
  petApp.includes("'playback.failed': { rate: 0.98, pitch: 1.28, volume: 1, tail: '呜呜…别着急，再试一次吧，嘿嘿～' }") &&
  petApp.includes("'live.error': { rate: 0.98, pitch: 1.28, volume: 1, tail:") &&
  petApp.includes("'intent.due': { rate: 0.98, pitch: 1.16, volume: 0.9, tail: '到时间啦，一起去看看吧～' }") &&
  petApp.includes("'task.done': { rate: 1.04, pitch: 1.22, volume: 0.9, tail: '辛苦啦，真棒呀～' }") &&
  petApp.includes('const VOICE_FALLBACK: Record<VoiceTone, VoiceStyle> = {') &&
  petApp.includes('let talking = $state(false);') && petApp.includes('{#if talking}') &&
  petApp.includes('class="sound"') &&
  petApp.includes('voice start tag=${tag} chars=${clipped.length} rate=${p.rate.toFixed(2)} pitch=${p.pitch.toFixed(2)} tone=${voiceTone}'),
  'VOICE_TONES（v0.10 柔和默认 + v0.7 儿童两档）：到期/完成/失败各有基频语速音量与情绪短尾；talking 驱动嘴边声波，日志带 rate/pitch/tone');
check('pet look redesign: layered volumetric svg with rich expressions',
  petApp.includes('id="bodyGrad"') && petApp.includes('id="bellyGrad"') && petApp.includes('id="blushGrad"') &&
  petApp.includes('id="haloGrad"') && petApp.includes('id="sweatGrad"') && petApp.includes('id="sparkGrad"') &&
  petApp.includes('class="spec"') && petApp.includes('class="rim"') && petApp.includes('class="foot') &&
  petApp.includes("{#if mood === 'happy'}") && petApp.includes("{:else if mood === 'error'}") &&
  petApp.includes("{:else if mood === 'sleeping'}") && petApp.includes("{:else if mood === 'thinking'}") &&
  petApp.includes("{:else if mood === 'speaking'}") && petApp.includes("{:else if mood === 'listening'}") &&
  petApp.includes('class="mouth-pout"') && petApp.includes('class="sweat"') &&
  petApp.includes('class="spark spark-1"') && petApp.includes('viewBox="0 0 160 176"') &&
  petApp.includes('.bubble::after {'),
  '新造型：径向渐变体积（身体/肚皮/四肢/眼球/灯泡）+ 高光反光腮红描边 + 8 态表情（笑眼/>&lt;/汗滴/睡 z/思考/播报口型/星星眼）+ 气泡小尾巴');
check('pet voice toggle persists in pet.json and logs speech bridge; release rebuilds pet spa',
  petMainRs.includes('"voice": true') && petMainRs.includes('fn default_config()') &&
  petMainRs.includes('fn pet_set_voice(enabled: bool)') && petMainRs.includes('set_config_bool("voice", enabled)') &&
  petMainRs.includes('fn pet_log(msg: String)') && petMainRs.includes('pet_set_voice,') && petMainRs.includes('pet_log') &&
  petApp.includes("invoke('pet_set_voice', { enabled: next })") &&
  petApp.includes("voiceOn ? '关闭语音提示' : '开启语音提示'") &&
  petApp.includes('voiceOn = r.config?.voice !== false;') &&
  read('pet-shell/permissions/pet.toml').includes('"pet_set_voice",') &&
  read('pet-shell/permissions/pet.toml').includes('"pet_log"') &&
  releasePs1.includes("Invoke-Logged 'cmd.exe' '/c npm run build:pet' $RepoRoot") &&
  releasePs1.includes("Add-Check 'pet-frontend' 'desktop pet frontend (build:pet)'"),
  'pet-shell：voice 默认 true + pet_set_voice/pet_log + 右键菜单开关；release.ps1 [1c/5] 先跑 build:pet 并设门禁');

// 桌宠显隐（design/windows/desktop-pet.md v0.4 / P2）：托盘菜单 + 设置页开关 + 记住上次状态（pet.json visible）。
check('pet visibility: tray toggle, settings switch, persisted last state',
  petMainRs.includes('"visible": true') &&
  petMainRs.includes('static VISIBLE: AtomicBool') &&
  petMainRs.includes('fn apply_visible(app: &tauri::AppHandle, visible: bool, source: &str)') &&
  petMainRs.includes('CheckMenuItem::with_id(app, "toggle_pet", "显示桌宠", true, visible, None::<&str>)') &&
  petMainRs.includes('"toggle_pet" => {') && petMainRs.includes('apply_visible(app, next, "tray");') &&
  petMainRs.includes('TrayIconEvent::DoubleClick') &&
  petMainRs.includes('item.set_checked(visible)') &&
  petMainRs.includes('set_config_bool("visible", visible)') &&
  petMainRs.includes('"name": "sys.visibility"') &&
  petMainRs.includes('fn pet_set_visible(app: tauri::AppHandle, visible: bool)') &&
  petMainRs.includes('pet_set_visible,') &&
  petMainRs.includes('let visible = cfg["visible"].as_bool().unwrap_or(true);') &&
  read('pet-shell/tauri.conf.json').includes('"visible": false') &&
  petSideIpc.includes('host set visible=') && petSideIpc.includes('crate::apply_visible(app, visible, "host")') &&
  petSideIpc.includes('if !crate::is_visible() {') &&
  petApp.includes("invoke('pet_set_visible', { visible: false })") && petApp.includes("case 'sys.visibility':") &&
  read('pet-shell/permissions/pet.toml').includes('"pet_set_visible",') &&
  petIpc.includes('pub fn read_visible() -> bool') && petIpc.includes('fn merge_visible_text(') &&
  petIpc.includes('pub fn visibility() -> Value') && petIpc.includes('pub fn set_visibility(args: &Value) -> Value') &&
  petIpc.includes('send_now("pet.visibility"') &&
  mainRs.includes('"pet_visibility_get" => Ok(pet_ipc::visibility()),') &&
  mainRs.includes('"pet_visibility_set" => Ok(pet_ipc::set_visibility(&args)),') &&
  settingsView.includes("'pet_visibility_get'") && settingsView.includes("'pet_visibility_set'") &&
  settingsView.includes('显示桌面宠物「果果」') && settingsView.includes('aria-labelledby="grp-pet"'),
  'pet-shell：visible 默认 true + apply_visible（窗/托盘勾选/pet.json/页面收声）+ 托盘 toggle_pet 与双击 + pet_set_visible 权限；宿主 pet_visibility_get/set 读写 pet.json 并同步管道；设置页「桌宠」卡开关');


// 点播 P1（design/windows/vod.md v0.6 §3–§4）：观看记录 kv + 共享命令（P1a）、PlayerView 唯一写入方（P1b）、
// vod 轨读观看记录与续播/移除/清空（P1c）。
const watchStoreTs = read('src/lib/stores/watchStore.ts');
const playerViewVod = read('src/lib/components/PlayerView.svelte');
check('vod p1a: watch history kv commands are shared (no new table, no kind input)',
  hostApi.includes('pub const WATCH_HISTORY_NS: &str = "watch_history";') &&
  hostApi.includes('pub const WATCH_HISTORY_KEY: &str = "recent";') &&
  hostApi.includes('pub const WATCH_HISTORY_CAP: usize = 100;') &&
  hostApi.includes('pub fn watch_key(url: &str, source: &str, episode_id: &str, source_id: &str, series_id: &str) -> String') &&
  hostApi.includes('fn watch_save_at(args: &Value, now: i64) -> Result<Value, String>') &&
  hostApi.includes('pub fn watch_progress_save(args: &Value) -> HostReply') &&
  hostApi.includes('pub fn watch_history_recent(args: &Value) -> HostReply') &&
  hostApi.includes('pub fn watch_history_remove(args: &Value) -> HostReply') &&
  hostApi.includes('"watch_progress_save",') && hostApi.includes('"watch_history_recent",') && hostApi.includes('"watch_history_remove",') &&
  hostApi.includes('"watch_progress_save" => Some(watch_progress_save(args))') &&
  hostApi.includes('"watch_history_recent" => Some(watch_history_recent(args))') &&
  hostApi.includes('"watch_history_remove" => Some(watch_history_remove(args))') &&
  !hostApi.includes('CREATE TABLE watch') &&
  watchStoreTs.includes("'watch_history_recent'") && watchStoreTs.includes("'watch_progress_save'") &&
  watchStoreTs.includes("'watch_history_remove'") && watchStoreTs.includes('export function resumeMs(') &&
  read('src/lib/bridge/index.ts').includes("if (name === 'watch_progress_save')"),
  'host_api.rs + watchStore.ts + bridge 预览 mock');
check('vod p1b: PlayerView is the only writer guarded by ctx.watch === vod',
  playerViewVod.includes('function watchDeclared(') && playerViewVod.includes("=== 'vod'") &&
  playerViewVod.includes('reportWatchProgress') && playerViewVod.includes('endedSentFor') &&
  playerViewVod.includes('watchEndForClose') && playerViewVod.includes('Promise.race') &&
  playerViewVod.includes('watchOnState') && playerViewVod.includes('watchOnEof') &&
  read('src/lib/stores/playerContext.ts').includes("export type WatchKind = 'vod' | 'none' | 'unknown'") && read('src/lib/stores/playerContext.ts').includes('watch?: WatchKind') &&
  read('src/lib/stores/playerContext.ts').includes('startMs?: number') &&
  chronoRail.includes("target.track === 'vod' ? 'vod' : 'none'") &&
  read('src/lib/components/DownloadPanel.svelte').includes("watch: 'vod'") &&
  read('src/lib/components/PlaylistImport.svelte').includes('watchKindForUrl(item.url, item.kind)') &&
  read('src/lib/stores/channelSwitch.ts').includes("watch: 'none'") &&
  !read('src/lib/stores/channelSwitch.ts').includes("watch: 'vod'"),
  'X1′：起播点声明 + 5s 节流/边沿/去重/close 500ms race');
check('vod p1b: host start_ms and mpv disables watch-later (D9/D13)',
  playerRs.includes('fn mpv_start_arg(start_ms: i64) -> Option<String>') &&
  playerRs.includes('--start={:.3}') &&
  playerRs.includes('args.get("start_ms").and_then(Value::as_i64)') &&
  playerRs.includes('fn embedded_mpv_disables_watch_later()') &&
  read('src-tauri/src/shell/webview.rs').includes('.get("start_ms")') &&
  read('src-tauri/src/shell/player_window.rs').includes('start_ms: if start_ms > 0 { start_ms } else { 0 },'),
  'windows-shell player.rs + Linux 壳透传 start_ms');
check('vod p1c: vod track maps watch history with D11 gate and D8 window',
  homeFeed.includes('function vodCards(items: WatchItem[], now: number, sources: Record<string, HomeSource>): RailCard[]') &&
  homeFeed.includes('const WATCH_TIMELINE_MAX = 20;') &&
  homeFeed.includes("it.kind === 'vod'") && homeFeed.includes('resumeMs(it) > 0 || it.finished === true') &&
  homeFeed.includes('const id = `vod-${it.id}`;') &&
  homeFeed.includes('最近播放 · ${title}') &&
  homeFeed.includes('WATCH_MAX_SPAN_MS') && homeFeed.includes('start + FOCUS_STEP_MS') &&
  homeFeed.includes('watchId: it.id') && homeFeed.includes('...(startMs > 0 ? { startMs } : {})') &&
  homeFeed.includes("观看记录 · 已看完 · 再点从头播") && homeFeed.includes("观看记录 · 进行中 · 时段按会话墙钟") &&
  homeFeed.includes('观看记录 · 已看 ${pct}%') && homeFeed.includes('观看记录 · 已看 ${fmtWatchDuration(pos)}') &&
  homeFeed.includes("labels.vod = byTrack.vod.length ? '观看记录' : 'DEMO';") &&
  homeFeed.includes("if ((it.kind ?? '') !== 'audio') return;") &&
  homeFeed.includes('watchHistory'),
  'homeFeed.ts §4.1/§4.4：D11 门槛、D8 时段、kind 过滤');
check('vod p1c: rail resumes with start_ms, removes/clears history and renames aria (D3′/K3)',
  chronoRail.includes("import { watchHistory, loadWatchHistory, removeWatchItem, clearWatchHistory } from '../stores/watchStore';") &&
  chronoRail.includes('void loadWatchHistory();') &&
  chronoRail.includes('...(startMs > 0 ? { start_ms: startMs } : {})') &&
  chronoRail.includes("aria-label=\"时段进度\"") && !chronoRail.includes("aria-label=\"播放进度\"") &&
  chronoRail.includes('function watchResumeText(') && chronoRail.includes('续播 ${fmtWatchDuration(ms)}') &&
  chronoRail.includes('已看完 · 再点从头播') &&
  chronoRail.includes('async function removeFocusWatch()') && chronoRail.includes('已移除观看记录：') &&
  chronoRail.includes('async function clearAllWatch()') && chronoRail.includes("confirmClear ? '确认清空' : '清空全部'") &&
  chronoRail.includes('已清空观看记录'),
  'ChronoRail.svelte §4.2/§4.3：续播 start_ms、移除/清空、aria 时段进度');

// 点播 P2c（design/windows/vod.md v0.6 §5.5 / §7 P2c）：点播页 + 导航 + 配置/探活/入库/详情 + 观看记录分段 + 与 L1 打通 + D14 下一集。
const vodStoreTs = read('src/lib/stores/vodStore.ts');
const vodHubSvelte = read('src/lib/components/VodHub.svelte');
const vodWideBlock = app.slice(app.indexOf('const WIDE_VIEWS'), app.indexOf('];', app.indexOf('const WIDE_VIEWS')));
const vodPhoneBlock = app.slice(app.indexOf('const PHONE_TABS'), app.indexOf('];', app.indexOf('const PHONE_TABS')));
check('vod p2c: vod view wired into NAV/ViewId/WIDE_VIEWS and rendered (PHONE_TABS untouched)',
  read('src/lib/shortcuts.ts').includes("| 'chrono' | 'playlist' | 'vod' | 'flux'") &&
  app.includes("{ id: 'vod', label: '点播', hint: '点播源与片库', icon: 'film', group: '观看' }") &&
  app.includes("    film: ['M3 5h18v14H3z'") &&
  app.includes("import VodHub from './lib/components/VodHub.svelte';") &&
  app.includes("{:else if view === 'vod'}") && app.includes('<VodHub />') &&
  app.includes('vod: {') && app.includes("about: '点播：") &&
  vodWideBlock.includes("'vod'") && !vodPhoneBlock.includes("'vod'"),
  'App.svelte + shortcuts.ts：ViewId/NAV/图标/META/WIDE_VIEWS/渲染，PHONE_TABS 不动');
check('vod p2c: store wraps the 7 shell-side source_vod_* commands with no private-source leak',
  vodStoreTs.includes("export const VOD_PLUGIN_ID = 'com.acme.vodhub';") &&
  vodStoreTs.includes('export const VOD_CONFIG_MAX_BYTES = 32 * 1024;') &&
  ["source_vod_discover", "source_vod_probe", "source_vod_commit", "source_vod_list", "source_vod_search", "source_vod_detail", "source_vod_resolve"]
    .every((c) => vodStoreTs.includes(`'${c}'`)) &&
  vodStoreTs.includes("'plugin_config_get'") && vodStoreTs.includes("'plugin_config_set'") &&
  vodStoreTs.includes('export function validateVodConfig') && vodStoreTs.includes('export function normalizeVodConfig') &&
  vodStoreTs.includes('export function vodNextEpisode') && vodStoreTs.includes('export function vodWatchForEpisode') &&
  vodStoreTs.includes('export function vodWatchForMovie') && !vodStoreTs.includes('setInterval') &&
  !vodStoreTs.includes('sourceStore') && !vodStoreTs.includes('source_config_') &&
  !vodHubSvelte.includes('sourceStore') && !vodHubSvelte.includes('source_config_'),
  'vodStore.ts：7 条壳侧命令 + plugin_config + 校验；与 sourceStore/source_config_* 零引用');
check('vod p2c: page resolves, sets vodhub watch context and passes headers/start_ms to play_open (R5)',
  vodHubSvelte.includes('resolveVodTarget(') &&
  vodHubSvelte.includes('setPlayerContext({') && vodHubSvelte.includes("source: 'vodhub'") &&
  vodHubSvelte.includes("source: 'vodhub', ...opts.ctx") &&
  vodHubSvelte.includes("embedded: true,\n      relay: false,") &&
  vodHubSvelte.includes('...(headers.length ? { headers } : {})') &&
  vodHubSvelte.includes('...(startMs > 0 ? { start_ms: startMs } : {})') &&
  vodHubSvelte.includes("type: 'episode'") && vodHubSvelte.includes("type: 'item'") &&
  vodHubSvelte.includes("ctx: { sourceId, seriesId: item.id, episodeId: ep.id, episodeLabel: label }"),
  'VodHub.svelte：resolve→setPlayerContext(watch:vod/source:vodhub/归属字段)→play_open(headers/start_ms)');
check('vod p2c: history segment resumes/removes/clears with confirm; detail offers D14 next episode',
  vodHubSvelte.includes("import {\n    watchHistory,\n    loadWatchHistory,\n    removeWatchItem,\n    clearWatchHistory,\n    resumeMs,") &&
  vodHubSvelte.includes('resumeMs(w)') && vodHubSvelte.includes('vodWatchProgressText(w)') &&
  vodHubSvelte.includes('vodNextEpisode(episodes, selectedEp.id)') && vodHubSvelte.includes('下一集：${vodEpisodeLabel(nextEp)}') &&
  vodHubSvelte.includes('清空全部') && vodHubSvelte.includes('确认清空') &&
  vodHubSvelte.includes('已清空观看记录') && vodHubSvelte.includes('已移除观看记录：') &&
  vodHubSvelte.includes("loadWatchHistory(100)"),
  'VodHub.svelte：观看记录分段（续播/移除/清空二次确认）+ D14 下一集（新 episodeId / startMs 0）');
check('vod p2c: config drawer validates <=32KiB JSON, probes and commits without leaving the page',
  vodHubSvelte.includes('高级 JSON') && vodHubSvelte.includes('应用 JSON 到表单') && vodHubSvelte.includes('从表单刷新 JSON') &&
  vodHubSvelte.includes('VOD_CONFIG_MAX_BYTES') && vodHubSvelte.includes('cfgJsonBytes > VOD_CONFIG_MAX_BYTES') &&
  vodHubSvelte.includes('探活已配置源') && vodHubSvelte.includes('入库所选') && vodHubSvelte.includes('E_SOURCE_INCOMPATIBLE') &&
  vodHubSvelte.includes('探活并入库') && !vodHubSvelte.includes('setInterval'),
  'VodHub.svelte：配置抽屉（源表单/发现/探活入库/≤32KiB JSON）+ 空态探活并入库 + 无定时器');
check('vod p2c: styles stay token-only (no hex / fallback / bare px font / clamp / color-mix / bare header override)',
  !stripCssComments(vodHubSvelte).match(/#[0-9a-fA-F]{3,8}\b/) &&
  !/var\(--[a-z0-9-]+,\s*(#|rgba)/.test(stripCssComments(vodHubSvelte)) &&
  !/(?:font-size:|font:)[^;]*\b\d+px/.test(stripCssComments(vodHubSvelte)) &&
  !stripCssComments(vodHubSvelte).includes('clamp(') &&
  !vodHubSvelte.includes('color-mix(in') &&
  !vodHubSvelte.includes('.v-pill {') && !vodHubSvelte.includes('.v-eyebrow {') &&
  vodHubSvelte.includes('aria-modal="true"'),
  'VodHub.svelte：令牌/字号刻度、无 clamp/color-mix/hex、抽屉 aria-modal');

check('remote voice key: only FluxHub foreground intercepts; other apps keep Microsoft Win+H',
  read('windows-shell/src/remote_keys.rs').includes('pub fn takes_foreground_keys(foreground: bool) -> bool') &&
  read('windows-shell/src/remote_keys.rs').includes('if takes_foreground_keys(foreground) {') &&
  read('windows-shell/src/remote_keys.rs').includes('let foreground = own_window_is_foreground();') &&
  read('windows-shell/src/remote_keys.rs').includes('fn is_own_injected(extra_info: usize) -> bool') &&
  read('windows-shell/src/remote_keys.rs').includes('if !is_own_injected(info.dwExtraInfo) {') &&
  !read('windows-shell/src/remote_keys.rs').includes('(info.flags & LLKHF_INJECTED)') &&
  !read('windows-shell/src/remote_keys.rs').includes('REMOTE_VOICE_BURST_MS') &&
  !read('windows-shell/src/remote_keys.rs').includes('bg_swallow') &&
  !read('windows-shell/src/remote_keys.rs').includes('bg_win_h_replay'),
  'remote_keys.rs：钩子只在焦点位于 FluxHub 时接管；只按 dwExtraInfo 跳过本进程重放键（遥控器驱动注入的 LWin extra=0 必须照常配对 H，不再因 LLKHF_INJECTED 漏掉）；其他软件前台放行');

// 0.6.96 同版本修正：Tauri 2 注册了键盘 Raw Input，本进程窗口在前台时 Windows 跳过整条
// WH_KEYBOARD_LL 链（真实遥控器按键到不了钩子 → 焦点在 FluxHub 按语音键仍弹微软输入窗）。
// 修复：前台切回本进程时先装新钩子、再摘旧钩子重挂（重新武装投递）。
check('remote voice key: re-arm low-level hook when own window becomes foreground (Tauri raw-input silence)',
  read('windows-shell/src/remote_keys.rs').includes('fn fg_arm_action(') &&
  read('windows-shell/src/remote_keys.rs').includes('unsafe fn rearm_hook() -> bool') &&
  read('windows-shell/src/remote_keys.rs').includes('unsafe fn maintain_foreground_delivery()') &&
  read('windows-shell/src/remote_keys.rs').includes('let old = HOOK.swap(h as isize, Ordering::Relaxed);') &&
  read('windows-shell/src/remote_keys.rs').includes('UnhookWindowsHookEx(old as _)') &&
  read('windows-shell/src/remote_keys.rs').includes('maintain_foreground_delivery();\n    heal_tick();') &&
  read('windows-shell/src/remote_keys.rs').includes('GetForegroundWindow()') &&
  read('windows-shell/src/remote_keys.rs').includes('GetWindowThreadProcessId(fg, &mut pid)'),
  'remote_keys.rs：housekeeping 每拍追踪前台窗口，本进程成为前台时 rearm_hook（先装新钩再摘旧钩）');

// 2026-12-26 实键复现（物理遥控器 Win+H 在 FluxHub 前台弹微软听写）：根因 = tao 把键盘也登记了
// Raw Input（RIDEV_DEVNOTIFY）+ 本进程 LL 钩子在链头 → 系统跳过整条 WH_KEYBOARD_LL 链。
// 修复：setup 时 RIDEV_REMOVE 撤销本进程键盘 Raw Input（只撤 0x01/0x06，鼠标不动），重挂保留作保险。
check('remote voice key: revoke own keyboard Raw Input (tao) before installing LL hook',
  read('windows-shell/src/remote_keys.rs').includes('fn raw_keyboard_remove_device() -> RAWINPUTDEVICE') &&
  read('windows-shell/src/remote_keys.rs').includes('usUsagePage: 0x01, // HID_USAGE_PAGE_GENERIC') &&
  read('windows-shell/src/remote_keys.rs').includes('usUsage: 0x06,     // HID_USAGE_GENERIC_KEYBOARD') &&
  read('windows-shell/src/remote_keys.rs').includes('dwFlags: RIDEV_REMOVE') &&
  read('windows-shell/src/remote_keys.rs').includes('hwndTarget: std::ptr::null_mut()') &&
  read('windows-shell/src/remote_keys.rs').includes('unsafe fn release_raw_keyboard() -> bool') &&
  read('windows-shell/src/remote_keys.rs').includes('RegisterRawInputDevices(&rid, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) != 0') &&
  read('windows-shell/src/remote_keys.rs').includes('let removed = unsafe { release_raw_keyboard() };') &&
  read('windows-shell/src/remote_keys.rs').indexOf('let removed = unsafe { release_raw_keyboard() };') <
    read('windows-shell/src/remote_keys.rs').indexOf('.spawn(|| unsafe {') &&
  read('windows-shell/src/remote_keys.rs').includes('RIDEV_REMOVE ok={removed}') &&
  read('windows-shell/src/remote_keys.rs').includes('raw_keyboard_remove_targets_keyboard_usage_with_null_hwnd'),
  'remote_keys.rs：setup 先 release_raw_keyboard（RIDEV_REMOVE 只撤键盘 0x01/0x06，hwndTarget NULL）再由钩子线程装钩子；绕开「前台时整条 WH_KEYBOARD_LL 链被跳过」');

// 0.6.96 同版本修正：后台语音键「窗口猛闪」根因 = 语音每次起录分叉出的两个控制台进程
// （`where.exe ffmpeg`、`ffmpeg -list_devices`）没带 CREATE_NO_WINDOW；GUI 进程拉它们会闪黑框。
const asrSource = read('windows-shell/src/asr.rs');
const relaySource = read('windows-shell/src/relay.rs');
const utilSource = read('windows-shell/src/util.rs');
const dshowBlock = asrSource.slice(asrSource.indexOf('fn dshow_audio_device'), asrSource.indexOf('fn route_json'));
const findFfmpegBlock = relaySource.slice(relaySource.indexOf('pub fn find_ffmpeg'), relaySource.indexOf('// 打包布局'));
const whereExeBlock = utilSource.slice(utilSource.indexOf('pub fn where_exe'), utilSource.indexOf('pub fn utf16le'));
check('voice path: console tools spawn hidden (no black window flash per press)',
  dshowBlock.includes('list_cmd.creation_flags(CREATE_NO_WINDOW)') &&
  findFfmpegBlock.includes('where_cmd.creation_flags(crate::util::CREATE_NO_WINDOW)') &&
  whereExeBlock.includes('cmd.creation_flags(CREATE_NO_WINDOW)'),
  'asr.rs dshow_audio_device / relay.rs find_ffmpeg / util.rs where_exe：语音路径拉 ffmpeg/where 一律 CREATE_NO_WINDOW');

// 0.6.96 同版本修正：语音胶囊只在焦点位于 FluxHub（主窗前台）时显示在屏幕顶部居中；
// voice 条目由胶囊独占（主窗内嵌 OSD 不重复画），其他软件前台不拦截、Win+H 归微软语音输入。
const voiceOsdSource = read('windows-shell/src/voice_osd.rs');
const voiceOsdApp = read('src/osd/VoiceOsdApp.svelte');
const osdCaps = read('windows-shell/capabilities/osd.json');
const mainSource = read('windows-shell/src/main.rs');
const remoteSource = read('src/lib/stores/remote.ts');
const remoteOsdSource = read('src/lib/components/RemoteOsd.svelte');
check('voice OSD capsule: top-center capsule only while FluxHub is focused, no duplicate inner OSD',
  voiceOsdSource.includes('pub const LABEL: &str = "voice-osd";') &&
  voiceOsdSource.includes('pub const EVENT: &str = "fluxhub://voice-osd";') &&
  voiceOsdSource.includes('WS_EX_NOACTIVATE') && voiceOsdSource.includes('WS_EX_TOOLWINDOW') &&
  voiceOsdSource.includes('SWP_NOACTIVATE | SWP_SHOWWINDOW') && voiceOsdSource.includes('SW_HIDE') &&
  voiceOsdSource.includes('own_window_is_foreground()') && voiceOsdSource.includes('MonitorFromWindow') &&
  voiceOsdSource.includes('TTL_TRANSIENT_MS') && voiceOsdSource.includes('fn on_main_focus') &&
  voiceOsdSource.includes('st.visible && st.key == "voice" && own_window_is_foreground()') &&
  voiceOsdSource.includes('if focused && visible && ready && key == "voice"') &&
  mainSource.includes('voice_osd::install(app.handle());') &&
  mainSource.includes('if name == "osd_overlay" {') &&
  mainSource.includes('if name == "osd_overlay_get" {') &&
  mainSource.includes('voice_osd::on_main_focus') &&
  osdCaps.includes('"windows": ["voice-osd"]') && osdCaps.includes('"host-commands"') &&
  remoteSource.includes("sendCommand<{ ok?: boolean }>('osd_overlay'") &&
  remoteSource.includes('export const osdCapsuleHost = writable(false);') &&
  remoteSource.includes('key: cur.key') &&
  remoteOsdSource.includes("osdKey === 'voice' && $osdCapsuleHost") &&
  read('src/main.ts').includes("windowLabel === 'voice-osd'") &&
  voiceOsdApp.includes("const EVENT = 'fluxhub://voice-osd';") &&
  voiceOsdApp.includes("invoke<unknown>('host_command', { name: 'osd_overlay_get', args: {} })") &&
  voiceOsdApp.includes('background: transparent !important;'),
  'voice_osd.rs + RemoteOsd.svelte + remote.ts：焦点在 FluxHub 按语音键 → 顶部居中胶囊；失焦/其他软件 → 不拦截不显示');

// 0.6.96 同版本修正：voice-osd 常驻隐藏窗后，只关主窗不会退进程 → 留无主窗僵尸：
// 快捷方式唤不回（FindWindow 找不到）+ 单实例互斥挡住 = 「没反应」。主窗关闭必须退出整个应用。
check('main window close exits whole app (hidden voice-osd must not leave a windowless zombie)',
  mainSource.includes('tauri::WindowEvent::CloseRequested { api, .. }') &&
  mainSource.includes('api.prevent_close();') &&
  mainSource.includes('request_exit(window.app_handle());') &&
  mainSource.includes('tauri::WindowEvent::Destroyed => {') &&
  mainSource.includes('fn request_exit(app: &tauri::AppHandle)') &&
  mainSource.includes('fluxhub::elog!("[window] 主窗关闭 → 退出应用")') &&
  mainSource.includes('app.exit(0);') &&
  mainSource.includes('退出看门狗') &&
  mainSource.includes('std::process::exit(0);') &&
  mainSource.includes('pet_ipc::shutdown();'),
  'main.rs：主窗 CloseRequested/Destroyed → exit(0) 走 RunEvent::Exit（含 pet.quit）+ 2s 退出看门狗硬兜底；不再因 voice-osd 常驻隐藏窗留僵尸进程');

// 0.6.96 同版本修正（按钮行为全栈核查）：异步开关/确认条在途防连点；设置页去掉原生 window.confirm
// （Tauri/WebView2 与 QtWebKit 都可能吞掉或卡住模态 → 点了没反应），改原地两段式确认。
check('button behavior: in-flight guards for async toggles and no blocking window.confirm',
  read('src/lib/components/PlayerView.svelte').includes('if (liveDualBusy) return;') &&
  read('src/lib/components/PlayerView.svelte').includes('if (liveAsrBusy) return;') &&
  read('src/lib/components/PlayerView.svelte').includes('if (liveVoiceBusy) return;') &&
  read('src/lib/components/PlayerView.svelte').includes('if (bilingualBusy) return;') &&
  read('src/lib/components/DownloadPanel.svelte').includes('if (actBusy) return;') &&
  read('src/lib/components/DownloadPanel.svelte').includes('if (busy) return;') &&
  read('src/lib/components/MarketView.svelte').includes('if (toggleBusy || busy) return;') &&
  read('src/lib/components/SettingsView.svelte').includes('if (pluginBusy) return;') &&
  read('src/lib/components/SettingsView.svelte').includes('if (petBusy) return;') &&
  read('src/lib/components/SettingsView.svelte').includes('if (draftBusy) return;') &&
  read('src/lib/components/SettingsView.svelte').includes("runAiAction('clear')") &&
  !read('src/lib/components/SettingsView.svelte').includes('window.confirm(') &&
  read('src/lib/components/SourceManager.svelte').includes('if (noticeBusy) return;') &&
  read('src/lib/components/SourceManager.svelte').includes('if (pausing) return;') &&
  read('src/lib/components/SourceManager.svelte').includes('disabled={pausing}') &&
  read('src/lib/components/EpgGrid.svelte').split('if (importing) return;').length - 1 >= 4 &&
  read('src/lib/components/EpgGrid.svelte').includes('if (clearing) return;'),
  'PlayerView/DownloadPanel/MarketView/SettingsView/SourceManager/EpgGrid：异步开关与确认条在途防连点；设置页不再用 window.confirm（改原地两段式确认）');

// 0.6.96 同版本修正（按钮行为全栈核查）：切源/切分类/连续搜索/翻页/切日时晚到的旧回包必须丢弃，
// 否则旧源/旧关键字的结果会覆盖新选择（搜索结果被清空后还能被晚到回包「复活」）。
check('button behavior: stale late responses dropped for vod browse/search and epg day load',
  read('src/lib/stores/vodStore.ts').includes('let browseSeq = 0;') &&
  read('src/lib/stores/vodStore.ts').includes('let searchSeq = 0;') &&
  read('src/lib/stores/vodStore.ts').includes('if (seq !== browseSeq) return;') &&
  read('src/lib/stores/vodStore.ts').includes('if (seq !== searchSeq) return;') &&
  read('src/lib/stores/vodStore.ts').includes('searchSeq += 1;') &&
  read('src/lib/stores/epgStore.ts').includes('let dayLoadSeq = 0;') &&
  read('src/lib/stores/epgStore.ts').includes('if (seq !== dayLoadSeq) return;'),
  'vodStore.ts + epgStore.ts：晚到旧回包丢弃，不覆盖新状态');

// 0.6.96 同版本修正（基线以下细小项）：EPG 续播箭头改达标文字色；点播角标实底徽章回到 11px 地板。
check('ui polish: epg continue arrow uses compliant text color; vod corner badge at fs-11',
  read('src/lib/components/EpgGrid.svelte').includes('transform: translateY(-50%); color: var(--text-2); font-size: var(--fs-15)') &&
  read('src/lib/components/VodHub.svelte').includes('background: var(--accent);\n    color: var(--text-on-accent);\n    font-size: var(--fs-11);') &&
  !read('src/lib/components/VodHub.svelte').includes('font-size: var(--fs-10);'),
  'EpgGrid .arrow → text-2（三主题 ≥5.78:1）；VodHub .corner fs-10 → fs-11');

// 0.6.96 同版本修正（U6b 触控小件）：.seg/.qclear/.help-x/.switch 在 ≤1279 平板 / ≤767 手机按
// --ctl-h（44/48）放大，桌面保持原尺寸；qclear 用透明命中层扩，不撑破搜索框。
check('ui polish: touch targets for seg/qclear/help-x/switch scale via --ctl-h at touch breakpoints',
  read('src/lib/components/ChronoRail.svelte').includes('@media (max-width: 1279px)') &&
  read('src/lib/components/ChronoRail.svelte').includes('.seg { height: calc(var(--ctl-h) - 6px); padding: 0 12px; }') &&
  read('src/lib/components/ChronoRail.svelte').includes('.help-x { width: var(--ctl-h); height: var(--ctl-h); }') &&
  read('src/lib/components/MarketView.svelte').includes('class="v-seg" role="group"') &&
  read('src/lib/components/MarketView.svelte').includes('.switch { width: 44px; height: 26px; }') &&
  read('src/lib/components/MarketView.svelte').includes('.switch { width: 48px; height: 28px; }') &&
  read('src/lib/components/MarketView.svelte').includes('.qclear::after { content: \'\'; position: absolute; left: 50%; top: 50%; width: var(--ctl-h); height: var(--ctl-h);') &&
  read('src/lib/components/SettingsView.svelte').includes('class="focus-corner v-chip"') &&
  read('src/lib/components/SettingsView.svelte').includes('min-height: var(--ctl-h); padding: 4px 12px 4px 6px;') &&
  read('src/lib/components/SettingsView.svelte').includes('.switch i { width: 22px; height: 22px; }') &&
  read('src/lib/components/SettingsView.svelte').includes('.help-x { width: var(--ctl-h); height: var(--ctl-h); }') &&
  read('src/lib/components/EpgGrid.svelte').includes('.qclear::after { content: \'\'; position: absolute; left: 50%; top: 50%; width: var(--ctl-h); height: var(--ctl-h);') &&
  read('src/lib/components/SourceManager.svelte').includes('.help-x { width: var(--ctl-h); height: var(--ctl-h); }') &&
  read('src/lib/components/PlaylistImport.svelte').includes('.help-x { width: var(--ctl-h); height: var(--ctl-h); }') &&
  read('src/lib/components/VodHub.svelte').includes('class="v-seg" role="tablist"') &&
  read('src/lib/components/SubtitleDemo.svelte').includes('class="v-seg" role="group"') &&
  shellCss.includes('.v-seg > .v-btn {') &&
  shellCss.includes('min-height: var(--ctl-h);') &&
  shellCss.includes('min-height: var(--ctl-h-sm);'),
  'ChronoRail/MarketView/SettingsView/EpgGrid/SourceManager/PlaylistImport/VodHub/SubtitleDemo：44/48 触控目标（桌面不变）');

// 0.6.96 同版本修正（WIDE_VIEWS 恢复平板分栏）：只保留自带第二栏/多列的 7 个宽视图，
// 单栏视图（source/subtitle/memory/theme/settings/debug）在平板横屏重新拿到 60/40 + 右栏说明。
check('tablet split: WIDE_VIEWS trimmed to multi-column views; split overrides collapse inner grids',
  vodWideBlock.includes("'chrono', 'playlist', 'vod', 'flux', 'market', 'epg', 'reader'") &&
  !vodWideBlock.includes("'settings'") && !vodWideBlock.includes("'debug'") && !vodWideBlock.includes("'subtitle'") &&
  app.includes('.work.split .dbg-grid { grid-template-columns: minmax(0, 1fr); }') &&
  app.includes('.work.split :global(.theme-layout) { grid-template-columns: minmax(0, 1fr); }') &&
  app.includes('.work.split :global(.stage) { grid-template-columns: minmax(0, 1fr); }') &&
  app.includes("let splitOn = $derived(form === 'tablet' && splitAvail && !wideView);"),
  'App.svelte：WIDE_VIEWS = 7 视图；分栏内 dbg-grid / theme-layout / stage 收单列');

// 0.6.96 同版本修正（密度接线）：--density-* 令牌由 :root[data-density="compact"] 收缩，
// shell 页头/工具栏/横幅、App 主区与桌面左栏行高、市场卡片、设置分组字段、时间轴内边距都吃令牌。
check('density wiring: compact geometry tokens consumed by shell/app/market/settings/chrono',
  read('src/shell.css').includes(':root[data-density="compact"]') &&
  read('src/shell.css').includes('--density-space-5: 24px;') &&
  read('src/shell.css').includes('--density-space-5: 16px;') &&
  read('src/shell.css').includes('--density-row-h: 34px;') &&
  read('src/shell.css').includes('margin-bottom: var(--density-space-2);') &&
  app.includes('--nav-h: var(--density-row-h);') &&
  app.includes('padding: var(--density-space-4) var(--density-space-5) var(--density-space-5);') &&
  app.includes("['切换密度（单档 / 紧凑）', 'D']") && !app.includes('仅记录') &&
  read('src/lib/components/MarketView.svelte').includes('min-height: var(--density-card-min-h);') &&
  read('src/lib/components/MarketView.svelte').includes('gap: var(--density-space-4);') &&
  read('src/lib/components/SettingsView.svelte').includes('padding: var(--density-field-pad) 0;') &&
  read('src/lib/components/SettingsView.svelte').includes('ai: SETTINGS_DEFAULTS.ai,') &&
  read('src/lib/components/ChronoRail.svelte').includes('padding: 6px var(--density-space-3) 6px;'),
  'shell.css --density-* 令牌 + App/SettingsView/MarketView/ChronoRail 接线；恢复全部默认含 ai 组');

// 0.6.96 同版本修正（桌宠全屏避让）：SHQueryUserNotificationState（忙碌/独占全屏/演示）+ 前台窗口占满显示器判据，
// 约 1.2s 轮询自动隐藏/恢复；独立于用户显隐偏好（不写 pet.json、不动托盘勾选），隐藏期间事件照旧丢弃。
// R46：内置播放页出现视频轨（直播 / 本地文件 / 点播）时同样让位，出画 / 停播回位。
check('pet fullscreen avoidance: shell state + foreground fullscreen, auto-hide keeps user pref',
  read('pet-shell/Cargo.toml').includes('"Win32_UI_Shell"') &&
  petMainSrc.includes('static AUTO_HIDDEN: AtomicBool = AtomicBool::new(false);') &&
  petMainSrc.includes('static PLAYBACK_HIDDEN: AtomicBool = AtomicBool::new(false);') &&
  petMainSrc.includes('const QUNS_BUSY: i32 = 2;') &&
  petMainSrc.includes('fn should_avoid(state: i32) -> bool') &&
  petMainSrc.includes('SHQueryUserNotificationState(&mut st)') &&
  petMainSrc.includes('fn foreground_covers_monitor() -> bool') &&
  petMainSrc.includes('GetForegroundWindow') && petMainSrc.includes('IsZoomed(fg) != 0') &&
  petMainSrc.includes('fn apply_auto_hide(') && petMainSrc.includes('fn spawn_fullscreen_watch(') &&
  petMainSrc.includes('fn apply_playback_hide(') && petMainSrc.includes('fn sync_window_hidden(') &&
  petMainSrc.includes('fn should_hide_window(auto: bool, playback: bool) -> bool') &&
  petMainSrc.includes('pub fn is_visible() -> bool {\n    user_visible() && !auto_hidden() && !playback_hidden()\n}') &&
  petMainSrc.includes('spawn_fullscreen_watch(app.handle().clone());') &&
  petMainSrc.includes('fn fullscreen_avoid_only_for_busy_d3d_presentation()') &&
  petMainSrc.includes('fn playback_hide_merges_with_fullscreen_avoidance()') &&
  read('pet-shell/src/ipc.rs').includes('if name == "sys.playback"') &&
  read('windows-shell/src/pet_ipc.rs').includes('pub fn playback_hide(hidden: bool)') &&
  read('windows-shell/src/pet_ipc.rs').includes('pub fn playback_active() -> bool') &&
  read('windows-shell/src/player.rs').includes('crate::pet_ipc::playback_hide(fmt.is_some());') &&
  read('windows-shell/src/player.rs').includes('crate::pet_ipc::playback_hide(false);'),
  'pet-shell：三态 + 前台全屏检测 + 播放让位（视频轨出现隐藏 / 出画停播回位，与用户偏好解耦）、单测');

// 0.6.96 同版本修正（密度补 EPG/播放列表行高）：EPG ROW_H 紧凑 56（仍乘字号档位），
// 播放列表行 52→46、详情条 66→58 走 --density-list-* 令牌；单档全等于旧值。
check('density wiring 2: EPG grid row 62->56 and playlist row/detail tokens follow compact',
  read('src/shell.css').includes('--density-list-row: 52px;') &&
  read('src/shell.css').includes('--density-list-detail: 66px;') &&
  read('src/shell.css').includes('--density-list-row: 46px;') &&
  read('src/shell.css').includes('--density-list-detail: 58px;') &&
  read('src/lib/components/EpgGrid.svelte').includes('const ROW_H_COMPACT = 56;') &&
  read('src/lib/components/EpgGrid.svelte').includes("const ROW_H = $derived(Math.round(rowBase * zoom));") &&
  read('src/lib/components/PlaylistImport.svelte').includes('min-height: var(--density-list-row);') &&
  read('src/lib/components/PlaylistImport.svelte').includes('min-height: var(--density-list-detail);') &&
  read('src/lib/components/SettingsView.svelte').includes('节目单网格行高 62 → 56、播放列表行高 52 → 46'),
  'EPG ROW_H 紧凑 56（×字号档位）+ 播放列表行 52/66 → 46/58 + 设置页说明同步');

// 0.6.96 同版本修正（宽视图平板二级排版）：市场页在 1024 宽度下主区仅约 770、两列卡只余约 250 会顶出横向滚动，
// ≤1079 收单列并让工具栏换行；1180 起保持两列。
check('tablet market <1080: single column + wrapping toolbar (no h-scroll at 1024)',
  read('src/lib/components/MarketView.svelte').includes('@media (max-width: 1079px) {') &&
  read('src/lib/components/MarketView.svelte').includes('.toolbar { flex-wrap: wrap; row-gap: 12px; }') &&
  read('src/lib/components/MarketView.svelte').includes('.grid { grid-template-columns: minmax(0, 1fr); }') &&
  !read('src/lib/components/MarketView.svelte').includes('@media (max-width: 980px)'),
  'MarketView：≤1079 工具栏换行 + 卡片单列，替换旧 980 断点');

// 点播 P3 备选（vod D3′）：轨道可见进度列落地——复用一直闲置的 RailCard.progress（0–100），
// 卡片顶边 2px 暖黄细线画观看进度，与底部时段进度（c-progress）分开展示。
check('vod p3: rail cards show watch progress line via RailCard.progress',
  homeFeed.includes('P3 轨道可见进度列') && homeFeed.includes('const watchPct =') &&
  homeFeed.includes('progress: Math.round(watchPct * 10) / 10,') &&
  homeFeed.includes("it.finished === true\n          ? 100") &&
  homeFeed.includes('(Number.isFinite(pos) ? pos : 0) / dur') &&
  chronoRail.includes('function watchProgressPct(c: RailCard): number') &&
  chronoRail.includes('watchProgressPct(c) > 0') &&
  chronoRail.includes('class="c-watch"') &&
  chronoRail.includes('.card .c-watch { position: absolute; left: 0; right: 0; top: 0; height: 2px;') &&
  chronoRail.includes('background: var(--warning);'),
  'homeFeed vodCards 写 progress（已看完 100 / 按时长算 / 未知 0）+ ChronoRail 顶边 2px 进度线');

// 0.6.96 同版本增强（全栈快捷键 / SVG 图标 / tooltip）：主窗键盘层读 shortcuts.ts 单一真值表，
// 顶栏与各视图的字符图标换成 UiIcon 内联 SVG，title 换成 body 下的 fixed 共享浮层 use:tip。
check('shell-wide shortcuts, SVG icon set and fixed tooltip layer',
  (() => {
    const shortcuts = read('src/lib/shortcuts.ts');
    const tooltip = read('src/lib/a11y/tooltip.ts');
    const help = read('src/lib/components/ShortcutHelp.svelte');
    const shellCss = read('src/shell.css');
    const uiIcon = read('src/lib/components/UiIcon.svelte');
    const settings = read('src/lib/components/SettingsView.svelte');
    const epg = read('src/lib/components/EpgGrid.svelte');
    const player = read('src/lib/components/PlayerView.svelte');
    return shortcuts.includes("'chrono', 'playlist', 'vod', 'flux', 'market', 'epg',") &&
      shortcuts.includes("'source', 'subtitle', 'reader', 'memory', 'theme', 'settings', 'debug'") &&
      shortcuts.includes('export function viewShortcut') &&
      shortcuts.includes('export function matchViewShortcut') &&
      shortcuts.includes('PRIMARY_SLOTS = 9') &&
      shortcuts.includes('Ctrl+Shift+') &&
      shortcuts.includes('PET_SHORTCUTS') &&
      app.includes("import { matchViewShortcut, viewShortcut, type ViewId } from './lib/shortcuts'") &&
      app.includes('matchViewShortcut(event)') &&
      app.includes("event.key.toLowerCase() === 'k'") &&
      app.includes("event.code === 'Comma'") &&
      app.includes("event.key.toLowerCase() === 't'") &&
      app.includes("event.key === '?'") &&
      app.includes('let helpOpen = $state(false);') &&
      app.includes('<ShortcutHelp') &&
      app.includes('use:tip={{') &&
      app.includes('<UiIcon name="menu"') && app.includes('<UiIcon name="keyboard"') &&
      app.includes('<UiIcon name="theme"') && app.includes('<UiIcon name="close"') &&
      !app.includes('>☰<') && !app.includes('>⋯<') && !app.includes('>▶<') &&
      tooltip.includes("LAYER_ID = 'fh-tip-layer'") &&
      tooltip.includes('position(node, opts.placement') &&
      tooltip.includes("node.addEventListener('pointerenter', onEnter)") &&
      tooltip.includes("node.addEventListener('focus', onFocus)") &&
      shellCss.includes('.fh-tip {') && shellCss.includes('.fh-tip[data-show="1"]') &&
      uiIcon.includes("'menu' | 'more' | 'play' | 'pause' | 'theme' | 'info' | 'search' | 'keyboard'") &&
      uiIcon.includes("'chevron-left' | 'chevron-right' | 'filter' | 'download' | 'upload' | 'density'") &&
      help.includes('role="dialog"') && help.includes('aria-modal="true"') &&
      help.includes('use:modalFocus') &&
      help.includes('GLOBAL_SHORTCUTS') && help.includes('PET_SHORTCUTS') && help.includes('viewShortcut(view)') &&
      settings.includes('use:tip={{') && settings.includes('<UiIcon name="search"') &&
      epg.includes('<UiIcon name="chevron-left"') && player.includes("use:tip={{ text: '关闭播放'");
  })(),
  'shortcuts.ts 单一真值表 + App 全局键 + ShortcutHelp 面板 + UiIcon 扩展 + fixed tooltip 浮层 + 各视图替换');

// 首帧防御：chronoSearchRequest 初值 null，App 的 $effect 必须空值安全，否则首帧 TypeError。
check('chrono search effect null-safe at first frame',
  app.includes('const seq = $chronoSearchRequest?.seq ?? 0;') &&
  read('src/lib/stores/chronoSearch.ts').includes('writable<ChronoSearchRequest | null>(null)'),
  '$chronoSearchRequest?.seq ?? 0 防止首帧 null.seq');

// 桌宠 P3 收官（v0.11）：按住果果说话 —— 宿主复用 ASR 链路（route:false 只取文本）+ 本机回环模型作答。
const petTalk = read('windows-shell/src/pet_talk.rs');
const petContent = read('windows-shell/src/pet_content.rs');
const asrSrc = read('windows-shell/src/asr.rs');
const petWake = read('windows-shell/src/pet_wake.rs');
check('pet P3 talk: hold-to-talk reuses ASR (route:false) and answers via local loopback model',
  mainRs.includes('mod pet_talk;') &&
  petIpc.includes('"talk_start" => crate::pet_talk::on_start(app, &v),') &&
  petIpc.includes('"talk_stop" => crate::pet_talk::on_stop(app, &v),') &&
  petTalk.includes('pub const TASK: &str = "pet";') && petTalk.includes('pub const SYSTEM: &str = "你是「果果」') &&
  petTalk.includes('let mut args = json!({ "route": false });') &&
  petTalk.includes('crate::ai_voice::local_cfg()') && petTalk.includes('crate::ai_derived::infer_cached_with_cfg(') &&
  petTalk.includes('crate::asr::voice_start(app, &json!({}))') && petTalk.includes('crate::asr::voice_stop(&app, &args)') &&
  petTalk.includes('#[ignore = "live: 需要本机 llama-server 在 127.0.0.1:8080 运行（Qwen3-4B）"]') &&
  asrSrc.includes('fn route_wanted(args: &Value) -> bool') && asrSrc.includes('recognized && route_wanted(args)') &&
  petApp.includes('function beginTalk(pointerId: number)') && petApp.includes('const TALK_HOLD_MS = 600;') &&
  petApp.includes("case 'talk.reply': {") && petApp.includes("case 'talk.error': {") &&
  // R45：喊「果果」唤醒 —— 常听一轮（tap 自动收尾）→ 命中 → talk.wake 应答 + 一轮问答（复用 pet_talk::converse）。
  mainRs.includes('mod pet_wake;') && mainRs.includes('pet_wake::spawn(') &&
  mainRs.includes('pet_wake::apply_settings(settings);') && mainRs.includes('pet_wake::stand_down();') &&
  petWake.includes('pub fn wake_hit(heard: &str, word: &str) -> Option<String>') &&
  petWake.includes('crate::asr::voice_wait_ended(') && petWake.includes('crate::asr::voice_busy()') &&
  petWake.includes('crate::pet_ipc::notify("talk.wake"') && petWake.includes('crate::pet_talk::converse(') &&
  petWake.includes('json!({ "route": false, "id": id, "voiceEpoch": epoch })') &&
  asrSrc.includes('pub fn voice_wait_ended(id: u64, timeout: std::time::Duration) -> bool') &&
  asrSrc.includes('pub fn voice_busy() -> bool') &&
  petApp.includes("case 'talk.wake': {") && petApp.includes("speakAloud(msg, 'talk.wake');") &&
  settingsStore.includes('wake: { enabled: false, word:') && settingsStore.includes('function sanitizeVoiceWake(') &&
  settingsView.includes('voice.wake.enabled') && settingsView.includes('voice.wake.word') &&
  // R48：唐诗 / 宋词 / 儿歌 / 故事离线语料（include_str! 四份 JSON）→ talk.recite；按住说话与唤醒两条路径都直出。
  mainRs.includes('mod pet_content;') &&
  petContent.includes('const TANGSHI_JSON: &str = include_str!("../assets/corpus/tangshi.json");') &&
  petContent.includes('const SONGCI_JSON: &str = include_str!("../assets/corpus/songci.json");') &&
  petContent.includes('const ERGE_JSON: &str = include_str!("../assets/corpus/erge.json");') &&
  petContent.includes('const GUSHI_JSON: &str = include_str!("../assets/corpus/gushi.json");') &&
  petContent.includes('pub fn answer(heard: &str) -> Option<Piece>') && petContent.includes('pub fn recite_event(piece: &Piece, seq: u64) -> Value') &&
  petContent.includes('fn title_keys(title: &str) -> Vec<String>') && petContent.includes('fn detect_author(text: &str) -> Option<String>') &&
  petContent.includes('fn detect_sub(text: &str) -> Option<String>') && petContent.includes('fn wants_more(text: &str) -> bool') &&
  petContent.includes('fn follow_up_words_continue_last_request()') &&
  petTalk.includes('fn deliver_recite(') && petTalk.includes('crate::pet_ipc::notify("talk.recite"') &&
  petWake.includes('crate::pet_content::answer(&clipped)') &&
  petWake.includes('pub fn hold_quiet(ms: u64)') && petTalk.includes('crate::pet_wake::hold_quiet(') &&
  petContent.includes('pub fn recite_wait_ms(chars: usize) -> u64') &&
  petTalk.includes('crate::pet_wake::hold_quiet(crate::pet_content::recite_wait_ms(text.chars().count()))') &&
  petWake.includes('quiet_sleep(wait.max(WAKE_QUIET_MS))') && petApp.includes('if (bubble.sticky) stopAloud();') &&
  petApp.includes("case 'talk.recite': {") && petApp.includes('function speakRecite(') && petApp.includes('function reciteChunks('),
  'talk_start/talk_stop 管道命令 → asr::voice_start/voice_stop(route:false) → 本机回环 LLM（pet 命名空间、人设 SYSTEM）→ talk.reply/talk.error；桌宠页按住 600ms 触发；R45 默认关的唤醒常听 → talk.wake 应答 + 一轮问答；R48 离线语料 → talk.recite');

// TVBox（runtime=quickjs）：内核已支持 builtin + quickjs 两种运行时（rquickjs 跨平台），
// 市场按 SUPPORTED_RUNTIMES 放行、对其它运行时提前判 blocked；宿主安装器/注册表能装载并重建脚本插件。
const marketModel = read('src/lib/stores/marketModel.ts');
const marketView = read('src/lib/components/MarketView.svelte');
const pluginsMod = read('src-tauri/src/plugins/mod.rs');
check('market accepts builtin/quickjs runtimes and blocks others',
  marketModel.includes('runtimeUnsupported') &&
  marketModel.includes("export const SUPPORTED_RUNTIMES: readonly string[] = ['builtin', 'quickjs'];") &&
  marketModel.includes('export function runtimeLabel') &&
  marketModel.includes("const rt = (entry.runtime ?? 'builtin')") &&
  marketModel.includes('if (!SUPPORTED_RUNTIMES.includes(rt))') &&
  marketView.includes("if (d.reason.kind === 'runtimeUnsupported') return `需 ${runtimeLabel(d.reason.runtime)}`;") &&
  marketView.includes('需要 ${runtimeLabel(d.reason.runtime)} 运行时，当前内核只支持 builtin / QuickJS 插件') &&
  marketView.includes('runtime: it.runtime') &&
  marketView.includes("e.runtime.toLowerCase() !== 'builtin'") &&
  marketView.includes('运行时 · {runtimeLabel(e.runtime)}') &&
  read('src-tauri/src/kernel/installer.rs').includes('plugin_from_files') &&
  pluginsMod.includes('pub fn plugin_from_files') &&
  pluginsMod.includes('Runtime::QuickJs') &&
  hostApi.includes('entry_script') &&
  hostApi.includes('plugins::quickjs_plugin'),
  'marketModel.SUPPORTED_RUNTIMES → runtimeUnsupported；MarketView 文案/徽标；内核 plugin_from_files 可装载 quickjs 并经 entry_script 重启重建');

// 接入宿主：s4_tvbox / load_s4_sources 去掉 unix-only 门控，TVBox 脚本经 QuickJS 真执行、
// live 传输桥接宿主网络，vodhub 新增 tvbox 品牌。
check('s4 tvbox host wiring: quickjs script source, live transport bridge, vodhub tvbox provider',
  read('src-tauri/src/plugins/s4_tvbox.rs').includes('LIVE_TRANSPORT') &&
  read('src-tauri/src/plugins/s4_tvbox.rs').includes('LiveNetGuard') &&
  !read('src-tauri/src/plugins/s4_tvbox.rs').includes('#[cfg(unix)]') &&
  !read('src-tauri/src/kernel/script.rs').includes('#[cfg(not(unix))]') &&
  read('src-tauri/src/plugins/vodhub.rs').includes('Provider::TvBox') &&
  read('src-tauri/src/plugins/vodhub.rs').includes('BoxSource::new(&e.script)') &&
  pluginsMod.includes('pub fn load_s4_sources') &&
  pluginsMod.includes('TVBOX_MANIFEST'),
  's4_tvbox/script.rs 跨平台 QuickJS；LIVE_TRANSPORT 桥接真实网络；vodhub tvbox 走 BoxSource；load_s4_sources 装载三源');

// 接入宿主：Windows 壳的播放路径经 PlayerSession（组合根）驱动 core.mpv，不再直调 mpv 后端。
check('windows shell play path goes through PlayerSession composition root',
  playerRs.includes('use fluxhub::plugins::player::PlayerSession;') &&
  playerRs.includes('struct ShellPlayEngine') &&
  playerRs.includes('impl PlayEngine for ShellPlayEngine') &&
  playerRs.includes('PlayEngineHandle::spawn(') &&
  playerRs.includes('PlayerSession::with_engine_and_disabled(') &&
  playerRs.includes('session.open_channel_at(&item, start_ms)') &&
  playerRs.includes('session.open_channel(&item)') &&
  playerRs.includes('session.command(PlayCmd::') &&
  playerRs.includes('spawn_session_tick') &&
  !playerRs.includes('player.backend') &&
  !playerRs.includes('p.backend'),
  'player.rs: ShellPlayEngine/PlayEngineHandle → PlayerSession::with_engine_and_disabled → open_channel_at/open_channel/command(PlayCmd)');

// AI 增强（0.6.96 第 23 次）：直播 AI 摘要上屏 + 派生态 TTL/版本化/延迟指标 + 桌宠多轮记忆。
const aiDerivedSrc = read('windows-shell/src/ai_derived.rs');
const aiSummarySrc = read('windows-shell/src/ai_summary.rs');
const aiEpgSrc = read('windows-shell/src/ai_epg.rs');
const aiVoiceSrc = read('windows-shell/src/ai_voice.rs');
const backendRouterSrc = read('windows-shell/src/backend_router.rs');
check('AI summary strip: live dual polls ai_summary_status and shows 摘要 in banner slot',
  playerView.includes("sendCommand<{ last?: { text?: string } | null }>('ai_summary_status')") &&
  playerView.includes('if (liveDual.on && ++aiSummaryTick % 3 === 0) void pollAiSummary();') &&
  playerView.includes('class="banner v-banner ai-sum"') &&
  playerView.includes('AI 摘要 · {aiSummary}') &&
  playerView.includes('.banner-slot .banner.ai-sum') &&
  playerView.includes("if (!liveDual.on) {") &&
  playerView.includes("aiSummary = '';") &&
  playerView.includes("aiSummary = '';"),
  'PlayerView 每 3 秒轮询只读摘要并显示在 banner 槽；关双轨/切台清空');

// 直播双语可用性（0.6.96 第 24 次）：上屏按「当前播放位置」锚定显示槽 + 换台/重连自动续上。
const liveBilingualSrc = read('windows-shell/src/live_bilingual.rs');
check('live dual-track subtitles anchor display slots to current play position',
  liveBilingualSrc.includes('pub(crate) fn schedule_slots(') &&
  liveBilingualSrc.includes('pub(crate) fn schedule_slots('.slice(0,0) + 'const SLOT_LEAD_MS: i64 = 200;') &&
  liveBilingualSrc.includes('const SLOT_DENSE_PENDING: usize = 4;') &&
  liveBilingualSrc.includes('fn render_ass_slots(') &&
  liveBilingualSrc.includes('fn player_now_ms() -> Option<i64>') &&
  liveBilingualSrc.includes('let rendered = match player_now_ms()') &&
  liveBilingualSrc.includes('None => render_ass_live(cues),') &&
  liveBilingualSrc.includes('pub shown: Mutex<HashMap<u64, ShownSlot>>,') &&
  liveBilingualSrc.includes('pub fn new(ipc: Arc<Mutex<File>>, ass: PathBuf) -> Self') &&
  liveBilingualSrc.includes('fn slots_anchor_to_now_and_sequence_without_overlap()') &&
  liveBilingualSrc.includes('fn burst_of_many_cues_uses_compact_hold_to_keep_up()'),
  'AssSink 按 player position_ms 重排显示槽：过期音频时间轴不再永不上屏；无播放位置时退回原时间轴');

check('asr_stream job token prevents stale thread from clearing a re-armed job',
  asrStreamRs.includes('static NEXT_JOB_TOKEN') && asrStreamRs.includes('fn clear_job_if_token(') &&
  asrStreamRs.includes('if clear_job_if_token(token) {'),
  '换台重排识别流时旧线程晚退不会清掉新作业的 JOB/状态');

check('AI round: live batch translation (one request per batch) + health probe renewal',
  backendRouterSrc.includes('pending.len() > 1 && b.cfg().provider == "openai"') &&
  backendRouterSrc.includes('batch_len:') &&
  backendRouterSrc.includes('fn multi_sentence_live_batch_is_one_request_and_maps_in_order()') &&
  backendRouterSrc.includes('fn batch_length_mismatch_degrades_and_caches_nothing()') &&
  backendRouterSrc.includes('fn health_probe_marks_unhealthy_loopback_without_listener()') &&
  backendRouterSrc.includes('探活失败：无条件续期'),
  '直播攒批 4 句走 1 次批量请求（libre 等非 openai 通道仍逐句）；探活失败续期冷却，不再每 15s 白等 ~2s 本地连接拒绝');

check('AI round: ASR tail-confirm normalized prefix + coarse fallback + current-window only',
  asrStreamRs.includes('pub fn consistent_prefix(shown: &str, hyp: &str) -> bool') &&
  asrStreamRs.includes('pub fn norm_tokens(text: &str) -> Vec<String>') &&
  asrStreamRs.includes('final_fallbacks') &&
  asrStreamRs.includes('for i in first_new..n {') &&
  asrStreamRs.includes('fn tail_confirmation_only_runs_for_segments_of_the_current_window()') &&
  asrStreamRs.includes('fn punctuation_and_case_differences_do_not_block_finalization()') &&
  asrStreamRs.includes('fn empty_prefix_falls_back_to_coarse_text()') &&
  asrStreamRs.includes('fallbacks={}'),
  '识别定稿：只确认本窗口段（calls 不再随窗口数爆炸）；标点/大小写差异不再判回跳；确认不可用时粗筛全文兜底定稿');

check('live dual-track auto re-arms after channel switch / reconnect',
  playerView.includes('async function rearmLive()') &&
  playerView.includes('liveRearmPending = liveDual.on || liveAsr.on;') &&
  playerView.includes('if (liveRearmPending) {') &&
  playerView.includes('void rearmLive();') &&
  playerView.includes("feedback('live_dual', true, '线路恢复，直播双语已自动续上');") &&
  playerView.includes('liveDual = { on: false, phase: \'off\', translated: 0 };') &&
  playerView.includes("liveAsr = { on: false, phase: 'off', finals: liveAsr.finals };"),
  '切台/断线重连后新首帧自动续开双轨+识别流；关双轨/关播把页面开关复位，不再挂假「开」');

check('AI P3: versioned prompt keys, derived-domain TTL and aux disk TTL',
  aiEpgSrc.includes('pub const PROMPT_VERSION: &str = "epg-v2"') &&
  aiEpgSrc.includes('{PROMPT_VERSION}|{title}|{start_ms}|{stop_ms}') &&
  aiSummarySrc.includes('pub const PROMPT_VERSION: &str = "summary-v2"') &&
  aiSummarySrc.includes('{PROMPT_VERSION}\\u{1f}') &&
  aiVoiceSrc.includes('pub const PROMPT_VERSION: &str = "voice-v2"') &&
  petTalk.includes('pub const PROMPT_VERSION: &str = "pet-v2"') &&
  aiDerivedSrc.includes('pub const EPG_TTL_MS') && aiDerivedSrc.includes('pub const SUMMARY_TTL_MS') &&
  aiDerivedSrc.includes('fn is_expired(') &&
  backendRouterSrc.includes('pub const AUX_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;') &&
  backendRouterSrc.includes('now.saturating_sub(r.created_at) > AUX_CACHE_TTL_MS'),
  '提示词版本进缓存键；派生域 epg 24h / summary 30min 过期；aux 持久缓存 7 天不回灌');

check('AI P3: inference latency metrics shown in settings',
  aiDerivedSrc.includes('static LAST_LATENCY_MS') && aiDerivedSrc.includes('"avgLatencyMs": avg') &&
  aiDerivedSrc.includes('"expired": EXPIRED') &&
  settingsView.includes('平均耗时 {aiSnap.derived?.avgLatencyMs ?? 0} ms') &&
  settingsView.includes('过期 {aiSnap.derived?.expired ?? 0}') &&
  settingsView.includes('lastMs?: number'),
  'ai_derived.status 暴露 lastLatencyMs/avgLatencyMs/expired，设置页只读展示');

check('pet P3 v0.12: multi-turn memory (3 rounds, 5 min idle TTL) feeds context and keys cache',
  petTalk.includes('pub const HISTORY_ROUNDS: usize = 3;') &&
  petTalk.includes('pub const HISTORY_TTL_MS: u64 = 5 * 60 * 1000;') &&
  petTalk.includes('pub fn history_snapshot(now_ms: u64) -> Vec<(String, String)>') &&
  petTalk.includes('pub fn build_user(heard: &str, history: &[(String, String)]) -> String') &&
  petTalk.includes('刚才聊过的几句：') &&
  petTalk.includes('static HISTORY: Mutex<VecDeque<Turn>>') &&
  petTalk.includes('turns={}'),
  'pet_talk 记最近 3 轮对话（静置 5 分钟过期），拼进 user 提示并进缓存键；日志带 turns');

// ASR 段尾确认切片起点对齐段首 + 退出路径跳过跨线程 DestroyWindow（兜底率 / 退出挂起回归）。
check('ASR prefix confirm slices from segment start + exit path skips cross-thread DestroyWindow',
  playerRs.includes('static EXITING: AtomicBool = AtomicBool::new(false);') &&
  playerRs.includes('if !EXITING.load(Ordering::SeqCst)') &&
  playerRs.includes('EXITING.store(true, Ordering::SeqCst);') &&
  playerRs.includes('fn exiting_guard_skips_destroy_window_only_on_app_exit()') &&
  mainRs.includes('player::shutdown_from_app(app);') &&
  asrSrc.includes('pub(crate) fn stream_prefix(wav: &Path, from_ms: u64, upto_ms: u64) -> Result<String, String>') &&
  asrSrc.includes('wav_window(wav, a, take)') &&
  asrSrc.includes('fn stream_prefix_empty_slice_returns_empty_without_engine()') &&
  asrStreamRs.includes('pub fn seg_start_rel(&self, idx: usize) -> u64') &&
  asrStreamRs.includes('let from = slicer.seg_start_rel(i);') &&
  asrStreamRs.includes('let next_from = if i + 1 < n {') &&
  asrStreamRs.includes('Some(nx) if nx > from && nx < bound => nx,') &&
  asrStreamRs.includes('prefix.prefix(&wav, from, eff)') &&
  asrStreamRs.includes('fn seg_start_rel_is_window_relative_and_saturates()') &&
  asrStreamRs.includes('fn multi_segment_window_confirms_each_segment_from_its_own_start()') &&
  asrStreamRs.includes('fn gap_under_confirm_pad_clamps_last_bound_to_next_segment_start()'),
  '退出路径跳过跨线程 DestroyWindow，main.rs 退出接线锁住；ASR 前缀确认切片起点对齐段首，末窗钳到下一段起点不串段');

// 本地离线翻译服务（llama-server @8080）随宿主自动启停：单模型 Qwen3-4B（双击桌面图标只拉起它），在线只做兜底。
const localTranslateRs = read('windows-shell/src/local_translate.rs');
check('local translate server auto-starts with host and stops on host exit',
  mainRs.includes('mod local_translate;') &&
  mainRs.includes('local_translate::spawn_service();') &&
  mainRs.includes('local_translate::shutdown();') &&
  localTranslateRs.includes('D:\\llama.cpp\\bin\\llama-server.exe') &&
  localTranslateRs.includes('Qwen3-4B-Instruct-2507-Q5_K_M.gguf') &&
  localTranslateRs.includes('FLUXHUB_LOCAL_TRANSLATE') &&
  localTranslateRs.includes('crate::util::CREATE_NO_WINDOW') &&
  localTranslateRs.includes('crate::pet_ipc::assign_to_job(&child, pid, "local-translate")') &&
  petIpc.includes('pub(crate) fn assign_to_job(child: &std::process::Child, pid: u32, tag: &str)') &&
  localTranslateRs.includes('pub fn build_args(spec: &LaunchSpec) -> Vec<String>') &&
  localTranslateRs.includes('if spec.ngl == 0 { "off".into() } else { "on".into() }') &&
  localTranslateRs.includes('if port_in_use(spec.port)') &&
  localTranslateRs.includes('process_running("llama-server.exe")') &&
  localTranslateRs.includes('spawn_checked(&general)') &&
  !localTranslateRs.includes('resolve_mt') &&
  !localTranslateRs.includes('DEFAULT_MT_PORT') &&
  !localTranslateRs.includes('local-translate-mt.log') &&
  !localTranslateRs.includes('spawn_checked("mt"') &&
  localTranslateRs.includes('fn single_model_mode_only_spawns_qwen3_on_8080()') &&
  localTranslateRs.includes('pub fn process_running(exe_name: &str) -> bool') &&
  localTranslateRs.includes('外部实例：不接管、退出时不停止') &&
  localTranslateRs.includes('pub fn shutdown()') &&
  localTranslateRs.includes('child.kill()') &&
  localTranslateRs.includes('pub fn pick_model(default_path: &Path, dir: &Path)') &&
  localTranslateRs.includes('fn picks_default_model_else_first_sorted_gguf()') &&
  localTranslateRs.includes('fn cpu_mode_sets_zero_layers_and_flash_attention_off()') &&
  localTranslateRs.includes('fn port_probe_detects_listener_and_free_port()'),
  'main.rs setup/Exit 接线；local_translate.rs 只拉 8080 Qwen3-4B 单实例（与脚本同参、入宿主 Job、外部实例不接管、退出只杀自启子进程、多模型兜底）；不再自动拉 8081 Hy-MT3');

// 单本地模型：翻译与电脑端 aux（AI 摘要/EPG/桌宠/语音语义）共用 8080 Qwen3-4B。
check('single local model 8080 Qwen3 serves translation and aux (no 8081 Hy-MT3 autostart)',
  backendRouterSrc.includes('pub fn default_local_cfg() -> CloudCfg') &&
  backendRouterSrc.includes('env_port("FLUXHUB_LLAMA_PORT", 8080)') &&
  backendRouterSrc.includes('Qwen3-4B-Instruct-2507-Q5_K_M') &&
  !backendRouterSrc.includes('default_aux_local_cfg') &&
  !backendRouterSrc.includes('aux_local: Option<B>') &&
  !backendRouterSrc.includes('.with_aux_local(') &&
  !backendRouterSrc.includes('"auxLocal":') &&
  backendRouterSrc.includes('fn single_local_endpoint_defaults_to_qwen3_on_8080_for_aux_and_translation()') &&
  !backendRouterSrc.includes('fn dual_local_endpoints_default_to_mt_and_general_ports()') &&
  !backendRouterSrc.includes('fn aux_uses_general_model_while_translation_uses_mt_model()') &&
  aiVoiceSrc.includes('backend_router::prod().local_cfg()') &&
  !aiVoiceSrc.includes('aux_local_cfg'),
  'default_local_cfg→8080 Qwen3 单实例；翻译与 aux 同走 local；无 aux_local 独立通道/双口探活/auxLocal；ai_voice 回到 prod().local_cfg()');

// 我的播放列表（第十七轮）：永久保存「来源引用」而非频道副本；路径/目录默认保存、拖入文件仅本次；
// 重启恢复最近打开、失效标记、重命名/移除（只删记录）、重新加载同步条数。
check('R13: playlist library stores source refs (not channels), temp opt-out, restore and failure marks',
  (() => {
    const lib = read('src/lib/stores/playlistLibrary.ts');
    const playlist = read('src/lib/components/PlaylistImport.svelte');
    const probe = read('scripts/stores-probe.mjs');
    return lib.includes("export const LIBRARY_STORAGE_KEY = 'fluxhub.playlist.library';") &&
      lib.includes('export const LIBRARY_MAX = 20;') &&
      lib.includes('export function normalizeLibrary(') &&
      lib.includes('export function upsertLibraryEntry(') &&
      lib.includes('export function removeLibraryEntry(') &&
      lib.includes('export function renameLibraryEntry(') &&
      lib.includes('export function markLibraryOpened(') &&
      lib.includes('export function markLibraryFailed(') &&
      lib.includes('export function syncLibraryCount(') &&
      lib.includes('export const playlistLibrary = writable<PlaylistLibraryEntry[]>(loadLibrary());') &&
      lib.includes('export function savePlaylistToLibrary(') &&
      lib.includes('export function deletePlaylistFromLibrary(') &&
      playlist.includes("from '../stores/playlistLibrary'") &&
      playlist.includes('let saveToLibrary = $state(true);') &&
      playlist.includes('let libAutoRestored = false;') &&
      playlist.includes('const first = get(playlistLibrary)[0];') &&
      playlist.includes('if (first) void openLibraryEntry(first);') &&
      playlist.includes("kind: urlImport ? 'url' : 'm3u',") &&
      playlist.includes("savePlaylistToLibrary({ kind: 'local', source: libSource, count: result.count })") &&
      playlist.includes('syncPlaylistLibraryCount(') &&
      playlist.includes('markPlaylistLibraryOpened(entry.id, result.count)') &&
      playlist.includes('markPlaylistLibraryFailed(entry.id, reason)') &&
      playlist.includes('renamePlaylistInLibrary(id, next)') &&
      playlist.includes('deletePlaylistFromLibrary(entry.id)') &&
      playlist.includes('仅本次使用：拖入/选择的文件没有固定路径；永久保存请用路径或目录导入') &&
      playlist.includes('class="lib-panel"') &&
      playlist.includes('我的播放列表') &&
      playlist.includes('源不可用') &&
      playlist.includes('源文件未删除') &&
      playlist.includes('class="lib-save"') &&
      playlist.includes('bind:checked={saveToLibrary}') &&
      playlist.includes('openLibraryEntry(entry)') &&
      probe.includes("lib/stores/playlistLibrary") &&
      probe.includes('M.normalizeLibrary(') &&
      readmeBaseline();
  })(),
  'R13：playlistLibrary 存来源引用（m3u/local 路径、上限 20、去重排序、坏数据隔离、失效标记、重命名/移除只删记录）；PlaylistImport 默认保存 + 可取消勾选仅本次使用、拖入 File 仅本次提示、重启自动恢复最近一条、打开失败标「源不可用」不清当前列表、重新加载同步条数');

// 播放列表库续（第十八轮）：网络订阅地址存 URL 引用（不存频道）；敏感 token 默认仅本次；
// 当前项标记与刷新复用重新加载；上限 20 淘汰最久未打开时提示；Windows 壳 WinHTTP 下载 + 同一解析器。
check('R14: playlist library supports URL subscriptions, sensitive-token opt-out, active refresh and eviction notice',
  (() => {
    const lib = read('src/lib/stores/playlistLibrary.ts');
    const playlist = read('src/lib/components/PlaylistImport.svelte');
    const session = read('src/lib/stores/playlistSession.ts');
    const bridge = read('src/lib/bridge/index.ts');
    const mainRs = read('windows-shell/src/main.rs');
    const m3uUrl = read('windows-shell/src/m3u_url.rs');
    const net = read('windows-shell/src/net_transport.rs');
    return lib.includes("export type PlaylistLibKind = 'm3u' | 'local' | 'url';") &&
      lib.includes('export function isPlaylistUrl(') &&
      lib.includes('export function isSensitivePlaylistUrl(') &&
      lib.includes("if (kind === 'url') return '订阅地址';") &&
      lib.includes("if (kind === 'url' && !isPlaylistUrl(source)) return null;") &&
      lib.includes('export interface SavePlaylistResult') &&
      lib.includes('evicted: evicted?.name ?? null,') &&
      session.includes("export type PlaylistSourceKind = 'm3u' | 'local' | 'url' | 'file' | 'download';") &&
      playlist.includes('isPlaylistUrl(') &&
      playlist.includes('isSensitivePlaylistUrl(') &&
      playlist.includes("urlImport ? 'm3u_url_import' : 'm3u_import'") &&
      playlist.includes("'m3u_url_import', { url: sourcePath }") &&
      playlist.includes("'m3u_url_import', { url: source }") &&
      playlist.includes('仅本次使用：地址含 token/密钥参数，默认不保存到我的播放列表') &&
      playlist.includes('已移除最久未打开的') &&
      playlist.includes('function isActiveEntry(') &&
      playlist.includes('function onLibraryClick(') &&
      playlist.includes('class:current={active}') &&
      playlist.includes('lib-current') &&
      playlist.includes('粘贴播放列表路径或 http(s) 订阅地址…') &&
      bridge.includes("name === 'm3u_url_import'") &&
      bridge.includes('private previewPlaylist(path: string)') &&
      mainRs.includes('mod m3u_url;') &&
      mainRs.includes('"m3u_url_import" => m3u_url::fetch_and_import(&args),') &&
      m3uUrl.includes('download_bytes_with(url, "FluxHub/1.0", MAX_BYTES as usize, true)') &&
      m3uUrl.includes('from_bytes(url, &bytes)') &&
      m3uUrl.includes('fn fetches_and_parses_m3u_from_http_url()') &&
      net.includes('pub fn download_bytes_with(') &&
      net.includes('fn fetch_following_with<F>(') &&
      read('scripts/stores-probe.mjs').includes('isSensitivePlaylistUrl') &&
      read('scripts/stores-probe.mjs').includes('evicted') &&
      readmeBaseline();
  })(),
  'R14：PlaylistImport/playlistLibrary 支持订阅地址（url 类型、名称取路径末段、敏感 token 默认仅本次、当前项标记与刷新、20 上限淘汰提示）；windows-shell m3u_url_import 走 WinHTTP + 内核同一 m3u 解析；浏览器预览同形 mock');

// 播放列表库再续（第十九轮）：库备份导出/合并导入（按来源去重、不覆盖现有、上限不挤占）；
// 设置备份只附带来源元数据（不含频道副本），旧文件兼容、坏字段跳过；合并导入后现有库不变。
check('R15: playlist library backup export/merge import and settings-backup metadata (no channel copies)',
  (() => {
    const lib = read('src/lib/stores/playlistLibrary.ts');
    const playlist = read('src/lib/components/PlaylistImport.svelte');
    const settingsBackup = read('src/lib/stores/settingsBackup.ts');
    const settingsView = read('src/lib/components/SettingsView.svelte');
    const probe = read('scripts/stores-probe.mjs');
    return lib.includes('export const LIBRARY_BACKUP_MAX_BYTES = 256 * 1024;') &&
      lib.includes('export interface PlaylistLibraryBackup') &&
      lib.includes("kind: 'playlist-library';") &&
      lib.includes('export function buildLibraryBackup(') &&
      lib.includes('export function mergeLibraryEntries(') &&
      lib.includes('export function libraryImportNote(') &&
      lib.includes('export function importPlaylistLibrary(raw: unknown): LibraryImportResult') &&
      lib.includes('export interface LibraryImportResult') &&
      playlist.includes('buildLibraryBackup(list, __APP_VERSION__)') &&
      playlist.includes("downloadJson('fluxhub-playlists.json',") &&
      playlist.includes('importPlaylistLibrary(p.raw)') &&
      playlist.includes('libraryImportNote(res)') &&
      playlist.includes('async function pickLibraryFile(') &&
      playlist.includes('LIBRARY_BACKUP_MAX_BYTES') &&
      playlist.includes('class="lib-tools"') &&
      playlist.includes('导出我的播放列表到 fluxhub-playlists.json（只含来源引用元数据）') &&
      playlist.includes('导入 fluxhub-playlists.json（按来源去重合并，不覆盖现有库）') &&
      settingsBackup.includes('playlistLibrary: PlaylistLibraryEntry[];') &&
      settingsBackup.includes('playlistLibrary: unknown[] | null;') &&
      settingsBackup.includes('playlistLibraryInvalid: boolean;') &&
      settingsBackup.includes("'playlistLibrary' in rec") &&
      settingsView.includes('importPlaylistLibrary(p.playlistLibrary)') &&
      settingsView.includes('播放列表库：${libraryImportNote(res)}（现有库未清空）') &&
      settingsView.includes('playlistLibraryInvalid') &&
      settingsView.includes('附带 {pendingImport.playlistLibrary.length} 个播放列表来源（按来源去重合并，不覆盖现有库）') &&
      probe.includes('M.mergeLibraryEntries(') &&
      probe.includes('M.importPlaylistLibrary(') &&
      probe.includes('M.buildLibraryBackup(') &&
      readmeBaseline();
  })(),
  'R15：playlistLibrary 备份/合并导入纯函数 + 落盘；PlaylistImport 面板导出/导入 fluxhub-playlists.json（256KB 限制、去重、不覆盖、不挤占）；settingsBackup 附带来源元数据且旧文件/坏字段兼容，SettingsView 确认后合并导入');

// 播放列表库备份验收（第二十轮）：含 token/密钥地址的备份导出前先确认明文落盘；
// 覆盖恢复二次确认并提示将被移除的现有来源；读取备份期间禁用面板；确认条关闭后焦点回归。
check('R16: playlist library backup export/restore confirmations and focus handling',
  (() => {
    const lib = read('src/lib/stores/playlistLibrary.ts');
    const playlist = read('src/lib/components/PlaylistImport.svelte');
    const probe = read('scripts/stores-probe.mjs');
    return lib.includes('export function sensitiveLibraryCount(') &&
      lib.includes('export function libraryExportNote(') &&
      lib.includes('export function libraryReplaceImpact(') &&
      lib.includes('export function libraryRestoreNote(') &&
      lib.includes('function entriesForMerge(') &&
      playlist.includes('libExportConfirm') &&
      playlist.includes('libReplaceConfirm') &&
      playlist.includes('armLibConfirmReset') &&
      playlist.includes('role="alertdialog" aria-label="确认导出我的播放列表"') &&
      playlist.includes('个订阅地址带 token/密钥参数，请妥善保管备份文件') &&
      playlist.includes('sensitiveLibraryCount(list) > 0 && !libExportConfirm') &&
      playlist.includes('libPending.replaceDropped') &&
      playlist.includes('确认覆盖') &&
      playlist.includes('if (!libReplaceConfirm) {') &&
      playlist.includes('libBusy') &&
      playlist.includes('async function focusLibraryImport(') &&
      playlist.includes('bind:this={libImportBtn}') &&
      playlist.includes('bind:this={libToggleBtn}') &&
      playlist.includes('(libToggleBtn ?? helpBtn)?.focus()') &&
      playlist.includes('<div class="banner v-banner ok flush" role="status">{notice}</div>') &&
      playlist.includes('if (libExportConfirm || libReplaceConfirm) {') &&
      probe.includes('M.libraryExportNote(') &&
      probe.includes('M.libraryReplaceImpact(') &&
      probe.includes('M.libraryRestoreNote(') &&
      probe.includes('M.sensitiveLibraryCount(') &&
      readmeBaseline() &&
      readmeBaseline();
  })(),
  'R16：库备份导出前敏感确认（token 明文）、覆盖恢复二次确认与移除数提示、读取备份禁用面板、确认条焦点回归与通知 role=status；纯函数 + 探针锁定');

// 播放页几何与音量（第三十二轮）：换台/最大化抖动、音量调不动、有时没声音。
// 三类症状各自锁定一条结构性不变量（不是文案），避免下次改布局时又悄悄引回来。
check('R17: player_area is coalesced per frame, forced after open/fullscreen, and the channel OSD no longer reflows the grid',
  (() => {
    const area = read('src/lib/playerArea.ts');
    return has('src/lib/playerArea.ts') &&
      area.includes('export function normalizeArea(') &&
      area.includes('export function areaChanged(') &&
      area.includes('export function createAreaCoalescer(') &&
      area.includes('if (!force && !areaChanged(last, next)) return;') &&
      playerView.includes("import { createAreaCoalescer, normalizeArea, type StageArea } from '../playerArea';") &&
      playerView.includes('const areaSync = createAreaCoalescer(') &&
      playerView.includes('{ quietMs: 200, maxWaitMs: 700 },') &&
      area.includes('const quietMs = Math.max(0, opts.quietMs ?? 0);') &&
      playerView.includes('areaSync.submit(area, force);') &&
      playerView.includes('areaSync.submit(a, true);') &&
      playerView.includes('function reportArea(force = false) {') &&
      playerView.includes('function beginAreaHold(ms: number) {') &&
      playerView.includes('beginAreaHold(700);') &&
      playerView.includes('beginAreaHold(260);') &&
      playerView.includes('heldArea = area;') &&
      playerView.includes('reportArea(true);') &&
      !playerView.includes("bridge.sendCommand('player_area', { x: r.x, y: r.y, w: r.width, h: r.height })") &&
      playerView.includes('const slotActive = $derived(!!playerBanner || !!aiSummary || streamInfoOpen || aiBarOpen);') &&
      playerView.includes('<div class="ch-osd-layer">') &&
      playerView.includes('.ch-osd-layer {') &&
      playerView.includes('position: relative;   /* 调台 OSD 的定位锚') &&
      read('scripts/stores-probe.mjs').includes('M.createAreaCoalescer(');
  })(),
  'R17：player_area 走同帧合并器（一帧一条 + 0.5px 去重）；起播/全屏切换后强制补报；调台 OSD 移进控制条浮层，不再占用 banner 行高（换台不再改视频区几何）');

check('R18: volume slider keeps a local draft while dragging instead of being reset by the 10Hz snapshot',
  (() => {
    return playerView.includes('let volDraft = $state<number | null>(null);') &&
      playerView.includes('const volumeShown = $derived(volDraft ?? volume);') &&
      playerView.includes('function onVolumeInput(e: Event)') &&
      playerView.includes('volDraftTimer = setTimeout(dropVolDraft, 1500);') &&
      playerView.includes('if (!ok) dropVolDraft();') &&
      playerView.includes('if (volDraft !== null && volume === volDraft) dropVolDraft();') &&
      playerView.includes('value={volumeShown}') &&
      playerView.includes('oninput={onVolumeInput}') &&
      !playerView.includes("oninput={(e) => { yieldVoiceDuck(); void send('volume'");
  })(),
  'R18：音量滑杆两段式（拖动期本地草稿 → 引擎回读同值才交还），1.5s 兜底与命令失败回滚；10Hz player:state 不再把滑块顶回去');

check('R19: raising volume clears engine mute and the snapshot default volume matches mpv (100)',
  (() => {
    const coreMpv = read('src-tauri/src/plugins/core_mpv.rs');
    const engine = read('windows-shell/src/engine.rs');
    return coreMpv.includes('if self.state.muted {') &&
      coreMpv.includes('h.send(EngineCmd::Mute(false))') &&
      engine.includes('impl Default for Snapshot {') &&
      engine.includes('volume: 100,') &&
      !engine.includes('#[derive(Debug, Clone, Default)]\npub(crate) struct Snapshot') &&
      read('src-tauri/tests/audio_gate.rs').includes('fn volume_while_muted_also_clears_engine_mute()');
  })(),
  'R19：静音中调音量同时下发 EngineCmd::Mute(false)（否则快照回写 muted=true → 调了听不见）；Windows 快照默认音量 100，首个 volume 回报前不再先报 0');

check('R20: shell reports the audio output backend (mpv ao) so silent playback is explainable',
  (() => {
    const playerRs = read('windows-shell/src/player.rs');
    const engine = read('windows-shell/src/engine.rs');
    return playerRs.includes('(19, "ao"),') &&
      playerRs.includes('"ao" => {') &&
      playerRs.includes('ao: s.ao.clone(),') &&
      engine.includes('pub ao: Option<String>,') &&
      engine.includes('ao: None,') &&
      engine.includes('"ao": self.ao,') &&
      playerView.includes('ao?: string | null;') &&
      playerView.includes('无音频输出（设备不可用）');
  })(),
  'R20：Windows 壳观察 mpv `ao` 并透传到 `player:state.stream.ao`；播放页流信息如实显示「无音频输出（设备不可用）」，让「有时没声音」可解释');

check('R21: one volume entry for slider/keyboard, percent readback, and transient layout changes held before re-reporting area',
  (() => {
    return playerView.includes('function applyVolume(v: number) {') &&
      playerView.includes('applyVolume(Number((e.currentTarget as HTMLInputElement).value));') &&
      playerView.includes("applyVolume(volumeShown + (e.key === 'ArrowUp' ? 5 : -5));") &&
      playerView.includes('`${extra.value ?? \'\'}%`') &&
      playerView.includes('void chromeHidden;') &&
      playerView.includes('void drawerOpen;') &&
      playerView.includes('void slotActive;') &&
      playerView.includes('beginAreaHold(280);');
  })(),
  'R21：音量只有 applyVolume 一个入口（滑杆/键盘 ±5 同步进、OSD 回显百分比）；沉浸条/抽屉/横幅这类一过性布局变化整段 hold 后只报最终矩形');

check('R22: remote OSD and channel overlay share one surface spec (tokens + countdown), no per-theme shadow copies',
  (() => {
    const chStart = playerView.indexOf('.ch-osd-layer .banner.ch-osd {');
    const chBlock = chStart >= 0 ? playerView.slice(chStart, playerView.indexOf('}', chStart)) : '';
    return shellCss.includes('--osd-bg: var(--surface-2);') &&
      shellCss.includes('--osd-border: var(--card-border-strong);') &&
      shellCss.includes('--osd-shadow: 0 10px 26px rgba(11, 18, 32, .16);') &&
      remoteOsdSource.includes('border: 1px solid var(--osd-border);') &&
      remoteOsdSource.includes('border-radius: var(--osd-radius);') &&
      remoteOsdSource.includes('background: var(--osd-bg);') &&
      remoteOsdSource.includes('box-shadow: var(--osd-shadow);') &&
      remoteOsdSource.includes('box-shadow: var(--osd-shadow-hover);') &&
      !remoteOsdSource.includes(':global([data-theme="C"]) .osd') &&
      chBlock.includes('background: var(--osd-bg);') &&
      chBlock.includes('border-left: 3px solid var(--accent);') &&
      chBlock.includes('box-shadow: var(--osd-shadow);') &&
      playerView.includes('.ch-osd-layer .banner.ch-osd::after {') &&
      playerView.includes('animation: fh-pv-countdown var(--ch-ms, 2800ms) linear forwards;') &&
      playerView.includes('style="--ch-ms: {CHANNEL_BANNER_MS}ms"') &&
      playerView.includes('{#key channelBanner}') &&
      playerView.includes('.ch-osd-layer .banner.ch-osd::after { display: none; }') &&
      !stripCssComments(playerView).includes('box-shadow: 0 8px 24px rgba(0, 0, 0, .35);') &&
      !stripCssComments(playerView).includes(':global([data-theme="C"]) .ch-osd-layer');
  })(),
  'R22：遥控 OSD / 调台浮层共用 --osd-* 表面令牌（底/边/圆角/主题分档阴影），调台浮层补同款倒计时细条并按换台重建；浅色主题描边不再看不见');

check('R23: media drawer hierarchy — group divider, accent-tinted playing row, thicker recent progress with count',
  (() => {
    return playerView.includes('border-right: 1px solid var(--divider); }') &&
      playerView.includes('.md-row.on { background: var(--accent-soft); box-shadow: inset 3px 0 0 var(--accent); }') &&
      playerView.includes('.md-row.on .md-name { font-weight: 600; }') &&
      playerView.includes('.md-row.on .md-num { color: var(--accent); }') &&
      /bottom: 3px;[\s\S]{0,40}height: 3px;/.test(playerView) &&
      playerView.includes('共 {watchItems.length} 条 · 点条目从上次位置续播') &&
      playerView.includes('.md-recent-head .md-meta {');
  })(),
  'R23：频道分组列加分隔线；「正在播」行改强调淡底 + 3px 色条（悬停不再盖掉选中底色）；最近观看进度条 3px 且带条数说明');

check('R24: notification / empty-state / disabled specs live in shell.css instead of per-view copies',
  (() => {
    return shellCss.includes('border-left: 3px solid currentColor;') &&
      shellCss.includes('.v-empty {') &&
      shellCss.includes('border: 1px dashed var(--card-border);') &&
      /\.v-btn:disabled,\s+\.v-select:disabled \{/.test(shellCss) &&
      playerView.includes('class="md-empty v-empty"') &&
      !stripCssComments(playerView).includes('.md-empty {');
  })(),
  'R24：语义提示条统一左侧 3px 等级色条；空态卡收成 .v-empty（播放页空态直接复用）；禁用按钮/下拉统一退描边不投影');

check('R25: mute/volume OSD states are not duplicated (text override + percent on both entries)',
  (() => {
    const remote = read('src/lib/stores/remote.ts');
    return remote.includes('export function feedback(action: string, ok: boolean, detail?: string, text?: string): void {') &&
      remote.includes('const label = text ?? FEEDBACK_TEXT[action];') &&
      remote.includes('feedback(\'volume\', true, `${v}%`);') &&
      remote.includes("feedback('mute', true, value ? '' : `音量 ${state.volume}%`, value ? '静音' : '取消静音');") &&
      playerView.includes('const on = extra.value === true;') &&
      playerView.includes("feedback(action, true, on ? '' : `音量 ${volumeShown}%`, on ? '静音' : '取消静音');");
  })(),
  'R25：静音回显不再「静音 / 静音」重复；取消静音改成说「取消静音」并回显音量；遥控调音量副行补 %，与控制条同一口径');

check('R26: empty-state family + one-line notices are global (views keep only icons/actions)',
  (() => {
    const vod = stripCssComments(vodHubSvelte);
    const epg = stripCssComments(read('src/lib/components/EpgGrid.svelte'));
    const playlist = stripCssComments(playlistImport);
    const market = stripCssComments(read('src/lib/components/MarketView.svelte'));
    const settings = stripCssComments(settingsView);
    const sources = stripCssComments(sourceManager);
    const downloads = stripCssComments(read('src/lib/components/DownloadPanel.svelte'));
    return shellCss.includes('.v-empty-ico {') &&
      shellCss.includes('.v-empty-title {') &&
      shellCss.includes('.v-empty-sub {') &&
      shellCss.includes('.v-empty-ops {') &&
      shellCss.includes('.v-empty-inline {') &&
      shellCss.includes('.v-empty.fill {') &&
      shellCss.includes('.v-banner.flush { margin: 0; }') &&
      vod.includes('class="v-empty lg"') &&
      vod.includes('class="v-empty-title"') &&
      vod.includes('class="v-banner {notice.kind} flush"') &&
      !vod.includes('.empty {') &&
      !vod.includes('.bar.ok {') &&
      epg.includes('class="v-empty lg"') &&
      epg.includes('class="v-empty-ico"') &&
      !epg.includes('.empty {') &&
      !epg.includes('.empty-ico {') &&
      playlist.includes('class="v-empty fill"') &&
      playlist.includes('class="banner v-banner err stage-banner"') &&
      !playlist.includes('.lib-empty {') &&
      !playlist.includes('.banner.err {') &&
      !playlist.includes('class="banner warn') &&
      market.includes('class="v-empty-inline"') &&
      !market.includes('.d-empty {') &&
      settings.includes('class="v-empty-inline"') &&
      !settings.includes('.plugins .empty') &&
      sources.includes('class="v-banner {noticeKind} flush"') &&
      !sources.includes('.bar.ok {') &&
      downloads.includes('class="banner v-banner err flush"') &&
      !downloads.includes('.banner.err {');
  })(),
  'R26：空态收成 shell 的 .v-empty 家族（卡面 lg/fill + 图标/标题/说明/操作行 + 一句话 .v-empty-inline），提示条统一 .v-banner（含 flush 边距修饰）；六个视图不再各写一套空态/提示条规则');

check('R27: buttons and form controls come from .v-btn / .v-input / .v-field (no per-view copies)',
  (() => {
    const app = read('src/App.svelte');
    const vod = stripCssComments(vodHubSvelte);
    const epg = stripCssComments(read('src/lib/components/EpgGrid.svelte'));
    const sources = stripCssComments(sourceManager);
    const playlist = stripCssComments(playlistImport);
    const settings = stripCssComments(settingsView);
    const market = stripCssComments(read('src/lib/components/MarketView.svelte'));
    return shellCss.includes('.v-btn.danger {') &&
      shellCss.includes('.v-btn.big {') &&
      shellCss.includes('.v-input {') &&
      shellCss.includes('.v-input.mono {') &&
      shellCss.includes('.v-input.area {') &&
      shellCss.includes('.v-field {') &&
      shellCss.includes('.v-field:focus-within {') &&
      shellCss.includes('.v-input, .v-select { color-scheme: dark; }') &&
      vod.includes('class="grow v-input"') &&
      vod.includes('class="v-input area mono"') &&
      !vod.includes('.btn {') &&
      sources.includes('class="v-input"') &&
      !sources.includes('.btn {') &&
      epg.includes('class="search-box v-field"') &&
      epg.includes('class="url-input v-input mono"') &&
      !epg.includes('.ch-search') &&
      app.includes('class="search v-field"') &&
      settings.includes('class="search-box v-field"') &&
      settings.includes('class="focus-corner v-chip"') &&
      !settings.includes('.seg button {') &&
      settings.includes('class="v-input area"') &&
      market.includes('class="search-box v-field"') &&
      playlist.includes('class="path v-input mono"') &&
      !playlist.includes('.path::placeholder');
  })(),
  'R27：按钮家族（primary/ghost/danger/big/on）与输入控件（.v-input / .v-field / .mono / .area）统一在 shell.css；顶栏与六个视图不再各写一套描边、底色与焦点环，原生控件 color-scheme 跟随主题');

check('R28: segmented control and filter chips come from .v-seg / .v-chip',
  (() => {
    const vod = stripCssComments(vodHubSvelte);
    const market = stripCssComments(read('src/lib/components/MarketView.svelte'));
    const subtitle = stripCssComments(read('src/lib/components/SubtitleDemo.svelte'));
    return shellCss.includes('.v-seg {') &&
      shellCss.includes('.v-seg > .v-btn {') &&
      shellCss.includes('.v-seg > .v-btn.sm {') &&
      shellCss.includes('.v-seg > .v-btn:hover:not(:disabled):not(.on) {') &&
      shellCss.includes('.v-seg > .v-btn.on {') &&
      shellCss.includes('.v-chip {') &&
      shellCss.includes('.v-chip:hover {') &&
      shellCss.includes('.v-chip.on {') &&
      vod.includes('class="v-seg" role="tablist"') &&
      vod.includes('class="v-chip" class:on={$vodBrowse.category') &&
      !vod.includes('.seg-btn {') &&
      !vod.includes('.chip {') &&
      market.includes('class="v-seg" role="group"') &&
      !market.includes('.seg {') &&
      subtitle.includes('class="v-seg" role="group"') &&
      !subtitle.includes('.seg {');
  })(),
  'R28：分段控件（页签）与筛选胶囊统一到 shell 的 .v-seg / .v-chip；容器底色与三种选中态不再各写一套（选中态统一为强调软底 + 内侧 1px 环，实底 accent 只留给主操作）');

check('R29: read-only tags and list rows come from .v-tag / .v-row / .v-tile',
  (() => {
    const vod = stripCssComments(vodHubSvelte);
    const market = stripCssComments(read('src/lib/components/MarketView.svelte'));
    const sources = stripCssComments(sourceManager);
    const settings = stripCssComments(settingsView);
    const playlist = stripCssComments(playlistImport);
    const epg = stripCssComments(read('src/lib/components/EpgGrid.svelte'));
    const crash = stripCssComments(read('src/lib/components/CrashNotice.svelte'));
    const subtitle = stripCssComments(read('src/lib/components/SubtitleDemo.svelte'));
    return shellCss.includes('.v-tag {') &&
      shellCss.includes('.v-tag.pill {') &&
      shellCss.includes('.v-tag.outline {') &&
      shellCss.includes('.v-tag.accent {') &&
      shellCss.includes('.v-tag.muted {') &&
      shellCss.includes('.v-tag.tap::after {') &&
      shellCss.includes('.v-row {') &&
      shellCss.includes('.v-row.on, .v-row.active {') &&
      shellCss.includes('.v-tile {') &&
      shellCss.includes('.v-tile.on {') &&
      shellCss.includes('.v-tile.plain {') &&
      shellCss.includes('.v-tile:focus-visible { outline: none; box-shadow: inset 0 0 0 2px var(--focus-ring); }') &&
      market.includes('class="v-tag pill"') &&
      market.includes('class="v-tag pill outline {ti.tone}"') &&
      !market.includes('.trust.ok {') &&
      sources.includes('class="v-tag"') &&
      sources.includes('class="badge v-tag pill err tap"') &&
      !sources.includes('.trust.high {') &&
      settings.includes('class="badge v-tag pill num warn"') &&
      playlist.includes('class="v-tag pill accent"') &&
      playlist.includes('class="row v-row"') &&
      epg.includes('class="channel v-row"') &&
      vod.includes('class="ep v-tile"') &&
      vod.includes('class="hist-row v-tile"') &&
      !vod.includes('.ep.on {') &&
      crash.includes('class="v-tag pill err"') &&
      subtitle.includes('class="v-tag pill ok"');
  })(),
  'R29：只读标签统一 .v-tag（base 方角描边 / pill 胶囊软底 / outline 描边语义 / accent 强调 / num 等宽）；列表行按语义分两派——行派 .v-row（灰底 + 左侧 3px）、卡片派 .v-tile（软底 + 强调描边）；七个视图不再各写一套');

check('R30: sub-24px text buttons get a vertical hit area extension',
  (() => {
    const playlist = stripCssComments(playlistImport);
    return playlist.includes('.recent-clear::after {') &&
      playlist.includes('height: var(--ctl-h-sm);') &&
      playlist.includes('.recent-clear { position: relative; }');
  })(),
  'R30：播放列表「清空」这类 19px 次级文字按钮不改视觉尺寸，用 ::after 把命中区纵向扩到 --ctl-h-sm（与 .v-tag.tap / .qclear 同法），保证手指可点');

check('R31: library panel closes on Escape, restores focus after rename/remove, and undoes a removal within 6s',
  (() => {
    const lib = read('src/lib/stores/playlistLibrary.ts');
    const playlist = stripCssComments(playlistImport);
    return lib.includes('export function restoreLibraryEntry(') &&
      lib.includes('export function undoRemoveFromLibrary(') &&
      lib.includes('if (list.length >= LIBRARY_MAX) return null;') &&
      playlistImport.includes('const LIB_UNDO_MS = 6000;') &&
      playlistImport.includes('function libRowEl(') &&
      playlistImport.includes('data-lib-id={entry.id}') &&
      playlistImport.includes('onkeydown={onLibraryKey}') &&
      playlistImport.includes("row?.scrollIntoView({ block: 'nearest' })") &&
      playlistImport.includes('input?.focus();') &&
      playlistImport.includes('input?.select();') &&
      playlistImport.includes('class="v-btn sm ghost lib-rename-btn"') &&
      playlistImport.includes('从我的播放列表移除 ${entry.name}') &&
      playlistImport.includes('已移除「{libUndo.name}」（源文件未删除）') &&
      playlistImport.includes('undoRemoveFromLibrary(entry)') &&
      playlistImport.includes('libUndoTimer = setTimeout(') &&
      playlistImport.includes('onDestroy(() => {') &&
      playlist.includes('.lib-undo {') &&
      playlist.includes('.lib-undo-text {') &&
      read('scripts/stores-probe.mjs').includes('移除后撤销恢复') &&
      readmeBaseline() &&
      readmeBaseline();
  })(),
  'R31：库面板 Esc 收起（先收确认条、再退出重命名）、重命名/移除后焦点交回相邻行、移除后 6 秒撤销条（按原时间戳恢复原槽位，满库或重复来源拒绝）、打开面板自动定位当前条目；纯函数 + 落盘入口 + 探针锁定');

check('R32: global search covers playlist-library sources and jumps to open them',
  (() => {
    const model = read('src/lib/stores/globalSearchModel.ts');
    const gs = read('src/lib/stores/globalSearch.ts');
    const app = read('src/App.svelte');
    const playlist = read('src/lib/components/PlaylistImport.svelte');
    return model.includes("| 'library'") &&
      model.includes("library: { label: '我的播放列表', order: 3 }") &&
      model.includes('export function libraryEntries(') &&
      model.includes('我的播放列表 来源库 播放列表') &&
      gs.includes('playlistLibrary, libraryKindLabel') &&
      gs.includes('...libraryEntries(') &&
      gs.includes("kind: 'library'; id: string; name: string") &&
      app.includes("case 'library':") &&
      app.includes("requestGlobalJump({ kind: 'library', id: action.id, name: action.name })") &&
      playlist.includes("$globalJump?.kind !== 'library'") &&
      playlist.includes('我的播放列表里已没有「${j.name}」') &&
      playlist.includes('已定位当前来源「${entry.name}」') &&
      read('scripts/stores-probe.mjs').includes('来源库条目字段、副标题与动作') &&
      readmeBaseline();
  })(),
  'R32：全局搜索新增「我的播放列表」来源库分类（名称/路径/订阅地址/类型可搜，命中即独立成组）；点击结果走 library 跳转，在播放列表展开来源库并重新读取该来源，当前工作台已是它时只定位不重读；模型纯函数 + 探针锁定');

check('R33: EPG fling keeps per-frame work bounded and the now-line only spans the virtual window',
  (() => {
    const epg = read('src/lib/components/EpgGrid.svelte');
    const bench = read('scripts/bench-epg-fling.mjs');
    return epg.includes('const X_BUFFER = HOUR_W / 2;') &&
      epg.includes('const left = scrollLeftState - X_BUFFER;') &&
      epg.includes('const right = scrollLeftState + viewportW + X_BUFFER;') &&
      epg.includes('const bx = Math.floor(el.scrollLeft / 30);') &&
      epg.includes('.grid-inner { position: relative; will-change: transform; }') &&
      epg.includes('top:{AXIS_H + first * ROW_H}px; height:{(last - first) * ROW_H}px') &&
      epg.includes('<span class="now-dot" style="left:{nowX - 3.5}px; top:{AXIS_H - 4}px" aria-hidden="true"></span>') &&
      !epg.includes('height:{shownChannels.length * ROW_H}px') &&
      read('package.json').includes('"bench:epg"') &&
      bench.includes("entryTypes: ['longtask']") &&
      bench.includes('const PAGE_CHECK = String.raw`') &&
      bench.includes('PAGE_SETUP') &&
      readmeBaseline();
  })(),
  'R33：节目单极端 fling 的每帧工作量受控——横向渲染缓冲 HOUR_W/2 + 30px 分桶（常驻节目块 560→504），grid-inner 提升为独立合成层（Layerize 单次尖峰 40ms→2.5ms），「现在」竖线只画虚拟窗口高度、圆点独立固定在时间轴下方；scripts/bench-epg-fling.mjs 提供无头 Edge + CDP 的可复现基准与交互冒烟');

check('R34: global search keystroke path reuses index and precomputed lowercased titles',
  (() => {
    const model = read('src/lib/stores/globalSearchModel.ts');
    const gs = read('src/lib/stores/globalSearch.ts');
    const app = read('src/App.svelte');
    const bench = read('scripts/bench-gsearch.mjs');
    return model.includes('titleLower: string;') &&
      model.includes('const title = entry.titleLower ?? entry.title.toLowerCase();') &&
      // 两段扫描：先用检索串判命中，命中后才读标题算分。
      model.includes('if (!matched) continue;') &&
      model.indexOf('if (!matched) continue;') < model.indexOf('const title = entry.titleLower') &&
      !model.includes('titleLowerCache') &&
      gs.split('titleLower:').length - 1 >= 12 &&
      app.includes('function gsearchIndexView(base: GlobalEntry[], epg: GlobalEntry[], withEpg: boolean): GsearchIndexView {') &&
      app.includes('if (cached && cached.base === base && cached.epg === epg && cached.withEpg === withEpg) return cached;') &&
      app.includes('const gsearchAllEntries = $derived(gsearchView.list);') &&
      app.includes('const globalScopeStats = $derived(gsearchView.stats);') &&
      read('package.json').includes('"bench:gsearch"') &&
      bench.includes('function legacySearchGlobal(') &&
      readmeBaseline() &&
      readmeBaseline();
  })(),
  'R34：顶栏全局搜索的按键路径收敛——索引条目预存小写标题（不再对 2.9 万条做 WeakMap 查找）+ 先用检索串判命中再读标题计分，searchGlobal 单次 7.30ms→3.53ms；App 侧「拼接索引数组 + 分类条数统计」按引用三键缓存（约 1.2ms/按键 → 0），整条按键路径 7.33ms→3.88ms；scripts/bench-gsearch.mjs 用冻结的旧实现做对照');

check('R35: windows shell has a one-way telemetry entry for boot timeline and theme',
  (() => {
    const tel = read('src/lib/telemetry.ts');
    const bootMain = read('src/main.ts');
    const perf = read('src/lib/perf.ts');
    return mainRs.includes('fn ui_telemetry') &&
      perm.includes('"ui_telemetry"') &&
      /generate_handler!\[[\s\S]*?ui_telemetry/.test(mainRs) &&
      // 四个名字与 Linux C shim 的截获分支逐字一致。
      mainRs.includes('"ui_first_frame" =>') &&
      mainRs.includes('"boot.report" =>') &&
      mainRs.includes('"perf.report" =>') &&
      mainRs.includes('"theme.report" =>') &&
      // 共享层 crash_hook 是 cfg(unix)，Windows 壳不装崩溃钩子：主题只落一行日志。
      mainRs.includes('fluxhub::elog!("[theme] {theme}")') &&
      !mainRs.includes('crash_hook::note_theme(theme)') &&
      // 前端只有一条出口：webkit 优先，Tauri 回落，调用点不再各自摸 messageHandlers。
      tel.includes('export function postTelemetry(') &&
      tel.includes("invoke('ui_telemetry', { name, args })") &&
      tel.includes('window.webkit?.messageHandlers?.fluxhub') &&
      bootMain.includes("postTelemetry('ui_first_frame')") &&
      bootMain.includes("postTelemetry('boot.report', {") &&
      !bootMain.includes('messageHandlers') &&
      perf.includes("postTelemetry('perf.report'") &&
      !perf.includes('messageHandlers') &&
      readmeBaseline();
  })(),
  'R35：Windows 壳补上单向遥测入口 `ui_telemetry`——此前 `ui_first_frame` / `boot.report` / `perf.report` / `theme.report` 只发 webkit handler（Linux C shim 才有），Windows 上全部静默丢弃，boot.log 看不到 JS 启动分段与首帧、主题切换不留痕；现在前端统一走 `postTelemetry`（webkit 优先、Tauri 回落，fire-and-forget），宿主只落盘、不回包不进命令表');

check('R36: remote arrow keys move focus spatially and per-group; back/home walk one layer at a time',
  (() => {
    const spatial = read('src/lib/a11y/spatialFocus.ts');
    const app = read('src/App.svelte');
    const remote = read('src/lib/stores/remote.ts');
    const nav = read('src/lib/stores/remoteNav.ts');
    return has('src/lib/a11y/spatialFocus.ts') &&
      // 纯几何打分与 DOM 胶水分离：打分能被 node 探针直接断言。
      spatial.includes('export function pickDirectional') &&
      spatial.includes('export function moveFocusSpatial') &&
      spatial.includes('export function jumpFocusGroup') &&
      spatial.includes('export function focusGroups') &&
      // 浮层优先于主区：遥控不能把焦点挪到被 aria-modal 盖住的背景里。
      spatial.includes('[aria-modal="true"]') &&
      spatial.includes("querySelector<HTMLElement>('main')") &&
      // 分组跳的落点是组内首个可聚焦项（产品决定），几何给不出答案才按 DOM 顺序兜底。
      spatial.includes('function focusFirstIn') &&
      spatial.includes('function domNeighbor') &&
      // App：方向键兜底 + Esc/返回共用一套逐层出口 + 视图返回栈。
      app.includes("import { jumpFocusGroup, moveFocusSpatial, cycleFocusGroup, type Dir } from './lib/a11y/spatialFocus';") &&
      app.includes('const ARROW_DIR: Record<string, Dir | undefined>') &&
      app.includes('jumpFocusGroup(dir) || moveFocusSpatial(dir)') &&
      app.includes('moveFocusSpatial(dir) || jumpFocusGroup(dir)') &&
      app.includes('!event.defaultPrevented && !gsearchOpen') &&
      app.includes('let viewHistory = $state<ViewId[]>([])') &&
      app.includes('function goBack(fromRemote = false, synthComponents = fromRemote): boolean') &&
      app.includes('function goHome(): void') &&
      // 组件级浮层自己收 Esc：它们在 window 上注册得比 App 晚，App 不让路就会一按退两层。
      app.includes('function overlayVisible(): boolean') &&
      app.includes('const OVERLAY_SELECTOR =') &&
      !app.includes('if (!overlayVisible()) goBack();') &&
      app.includes("if ((event as KeyboardEvent & { __fluxhubSynth?: boolean }).__fluxhubSynth) return;") &&
      app.includes('function dispatchEscapeToComponents(): void') &&
      app.includes('if (overlayVisible()) {') &&
      // 空分组不做落点：焦点扔到 tabindex=-1 的容器上看不见焦点环，等于死路。
      !spatial.includes("group.setAttribute('tabindex', '-1')") &&
      // 目标分组没有可聚焦项时停住，不回退线性移动（回退会把焦点甩到页面另一头）。
      !spatial.includes('return target ? focusFirstIn(target) : false;') &&
      // 导航里选中视图后把焦点交给内容区，否则方向键困在导航组里出不来。
      app.includes("active.closest('.rail')") &&
      // 原生滑杆：←/→ 调值、↑/↓ 离开控件，否则遥控停上去就出不来。
      app.includes("el?.closest('input[type=\"range\"]')") &&
      // 回退后旧视图节点已卸载：焦点会掉到 body，必须交接给新视图的首个可聚焦项。
      app.includes("active === (document.body as HTMLElement)") &&
      app.includes('go(prev, false)') &&
      // 旧的抽屉 Esc 监听已并入 goBack：两处都拦会让一次按键关两层。
      !app.includes('const onEsc = (e: KeyboardEvent) =>') &&
      // 遥控层只写请求，不认识视图栈与浮层层级。
      nav.includes('export const remoteHomeRequest') &&
      nav.includes('export const remoteBackRequest') &&
      app.includes('$remoteHomeRequest?.seq') &&
      app.includes('$remoteBackRequest?.seq') &&
      remote.includes("import { requestRemoteBack, requestRemoteHome } from './remoteNav';") &&
      remote.includes('case \'back\':') &&
      remote.includes('requestRemoteHome();') &&
      !remote.includes("show('首页', undefined, 'home')") &&
      // 分组标记落在主要视图的块上，否则整组跳没有目标。
      read('src/lib/components/SettingsView.svelte').includes('data-focus-group') &&
      read('src/lib/components/MarketView.svelte').includes('data-focus-group="market-grid"') &&
      read('src/lib/components/SourceManager.svelte').includes('data-focus-group="source-candidates"') &&
      read('src/lib/components/PlaylistImport.svelte').includes('data-focus-group="playlist-rows"') &&
      readmeBaseline() &&
      readmeBaseline();
  })(),
  'R36：遥控四方向键此前只有几个视图各自为战，其余页面按方向键毫无反应；「返回」在宿主已翻译成 back 却落到 apply 的 default 分支报「尚未落地」，「主页」只弹 OSD 不导航。现在：方向键走统一空间导航（`aria-modal` 浮层优先、组件处理过的不重复抢），←/→ 整组跳、↑/↓ 组内挪、到边再换组；返回/主页与 Esc 共用一套逐层出口（面板 → 搜索 → 抽屉 → 播放页 → 视图栈），遥控层只写 seq 请求、页面层才是真值');

// R37/R38 快捷键扩容：新键必须在真值表里有展示、在 App 的按键层真有分支，且旧键的顺序与
// 「输入态让路」的前后关系不能被打乱（顺序一乱，Esc / 方向键就会先被单键吃掉）。
check('R37/R38 shortcuts expanded: view cycle / back / home / appearance / focus groups',
  (() => {
    const shortcuts = read('src/lib/shortcuts.ts');
    const appSrc = read('src/App.svelte');
    const spatial = read('src/lib/a11y/spatialFocus.ts');
    // 顺序链：面板收口 → Ctrl 组合 → 输入态让路 → 方向键 → Esc → ? → 调试壳单键。
    const order = [
      'if (helpOpen) {',
      'const jump = matchViewShortcut(event);',
      'if (typing) return;',
      'jumpFocusGroup(dir) || moveFocusSpatial(dir)',
      "if (event.key === 'Escape' && !mod && !event.altKey && !event.shiftKey && !event.defaultPrevented)",
      "event.code === 'Slash' && event.shiftKey",
      "if (view !== 'debug') return;",
    ];
    const keptOrder = order.every((marker, i) => i === 0 || appSrc.indexOf(order[i - 1]) < appSrc.indexOf(marker));
    return shortcuts.includes("{ keys: '[ / ]'") &&
      shortcuts.includes("{ keys: 'Alt+←'") &&
      shortcuts.includes("{ keys: 'Alt+Home'") &&
      shortcuts.includes("{ keys: 'Ctrl+Shift+D'") &&
      shortcuts.includes("{ keys: 'Ctrl+Shift+M'") &&
      shortcuts.includes("{ keys: 'Alt+= / Alt+-'") &&
      shortcuts.includes("{ keys: 'Alt+0'") &&
      shortcuts.includes("{ keys: '? / F1'") &&
      // 桌宠 Ctrl+Alt+W 早就注册在壳体里，面板一直漏列；这次补齐。
      shortcuts.includes("{ keys: 'Ctrl+Alt+W'") &&
      appSrc.includes('function cycleView(delta: 1 | -1): void') &&
      appSrc.includes("event.code === 'BracketRight'") &&
      appSrc.includes("event.key === 'ArrowLeft'") &&
      appSrc.includes("event.key === 'Home'") &&
      appSrc.includes('function setTextScale(next: (typeof TEXT_SCALES)[number]): void') &&
      appSrc.includes('function stepTextScale(delta: 1 | -1): void') &&
      appSrc.includes('function toggleDensity(): void') &&
      appSrc.includes('function toggleMotion(): void') &&
      appSrc.includes("event.key === 'F1'") &&
      // Alt+← 也走逐层返回：组件浮层只认自己的 keydown，这一路必须补合成 Esc。
      appSrc.includes('goBack(false, true);') &&
      appSrc.includes('if (synthComponents) dispatchEscapeToComponents();') &&
      appSrc.includes("import { getSettings, setSettings } from './lib/stores/settingsStore'") &&
      // 外观键只走设置唯一写入点：自己改 dataset 就会出现「设置页与快捷键各写一份」。
      !appSrc.includes('documentElement.dataset.density') &&
      !appSrc.includes('documentElement.dataset.textScale') &&
      // 不抢 WebView2 自带加速键（Ctrl+ +/- / Ctrl+0 缩放、F5 / Ctrl+R 刷新）。
      !appSrc.includes("event.key === 'r' || event.key === 'R'") &&
      // R38 焦点跳转：真值表 1 行 + 组间循环函数 + 无标记视图的兜底分组；组内不另设键。
      shortcuts.includes("{ keys: 'F6 / Shift+F6'") &&
      spatial.includes('export function cycleFocusGroup(delta: 1 | -1): boolean') &&
      spatial.includes('function autoGroups(scope: HTMLElement): HTMLElement[]') &&
      spatial.includes('const auto = autoGroups(scope);') &&
      spatial.includes('return auto.length >= 2 ? auto : list;') &&
      appSrc.includes("import { jumpFocusGroup, moveFocusSpatial, cycleFocusGroup, type Dir }") &&
      appSrc.includes("event.key === 'F6' && !mod && !event.altKey") &&
      appSrc.includes('cycleFocusGroup(event.shiftKey ? -1 : 1)') &&
      // 键位要精简：组内不再占用 Ctrl+↑/↓（Tab 与方向键已经够用）。
      !shortcuts.includes("{ keys: 'Ctrl+↑ / Ctrl+↓'") &&
      !appSrc.includes('stepFocusInGroup') &&
      !spatial.includes('export function stepFocusInGroup') &&
      // 四方向的空间导航不变：←/→ 整组跳、↑/↓ 组内挪，一次按键只移动一次。
      appSrc.includes('jumpFocusGroup(dir) || moveFocusSpatial(dir)') &&
      keptOrder &&
      readmeBaseline() &&
      readmeBaseline();
  })(),
  'R37/R38：主窗口原只有 7 条全局键，导航只能靠 Ctrl+数字硬记、外观只能在设置页点、焦点分组只有遥控的几何整组跳。R37 补到 14 条（`[` / `]` 循环视图、Alt+← 逐层返回、Alt+Home 回主页、F1 等同 `?`、Ctrl+Shift+D / M 切密度与减少动效、Alt+= / Alt+- / Alt+0 文字缩放——避开 WebView2 的整页缩放加速键，桌宠补列 Ctrl+Alt+W）；R38 再加 F6 / Shift+F6 做焦点分组跳转（按 DOM 顺序循环、首尾绕回），并给没有 `[data-focus-group]` 的视图加「视图根顶层块」兜底分组；组内移动不另设键（Tab 与四方向已够用，键位保持精简）；外观键只经 setSettings 写，旧键顺序不变');

finish();
