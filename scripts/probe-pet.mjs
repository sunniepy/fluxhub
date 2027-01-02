#!/usr/bin/env node
/**
 * 桌宠契约静态探针（不需要 Rust / WebView2 / Tauri 运行时）。
 *
 * 为什么要有它：桌宠是独立 exe + 独立页面 + 宿主管道三方协作，改任一处都不会在
 * 另一处的编译里报错，只会在真机上表现为「不弹 / 不响 / 点不到」。这里把
 * design/windows/desktop-pet.md 的契约锁成可执行断言。
 *
 * 用法：npm run probe:pet
 * 退出码：0 = 全通过；1 = 至少一条契约断裂。
 */
import { createStaticProbe } from './probe/static-probe.mjs';

const { read, has, checks, check, finish } = createStaticProbe(46);

const mainRs = read('pet-shell/src/main.rs');
const sideIpc = read('pet-shell/src/ipc.rs');
const petApp = read('src/pet/PetApp.svelte');
const petToml = read('pet-shell/permissions/pet.toml');
const hostIpc = read('windows-shell/src/pet_ipc.rs');
const hostMain = read('windows-shell/src/main.rs');
const hostTalk = read('windows-shell/src/pet_talk.rs');
const hostContent = read('windows-shell/src/pet_content.rs');
const hostWake = read('windows-shell/src/pet_wake.rs');
const hostAsr = read('windows-shell/src/asr.rs');
const settingsView = read('src/lib/components/SettingsView.svelte');
const pkg = read('package.json');

check('probe:pet wired as npm script and pet sources exist',
  pkg.includes('"probe:pet": "node scripts/probe-pet.mjs"') &&
  has('pet-shell/src/main.rs') && has('pet-shell/src/ipc.rs') && has('src/pet/PetApp.svelte') &&
  has('pet-shell/permissions/pet.toml') && has('windows-shell/src/pet_ipc.rs'),
  'package.json probe:pet + 5 个契约文件');

check('pet states include listening/thinking/busy with progress ring',
  petApp.includes("type PetState = 'idle' | 'listening' | 'thinking' | 'speaking' | 'happy' | 'error' | 'sleeping' | 'dragging' | 'busy';") &&
  petApp.includes("{:else if mood === 'listening'}") && petApp.includes("{:else if mood === 'thinking'}") &&
  petApp.includes("{#if mood === 'busy'}") && petApp.includes('class="task-ring"') &&
  petApp.includes('class="ring-fill"') && petApp.includes('stroke-dasharray={taskPercent > 0') &&
  petApp.includes("case 'task.progress':") && petApp.includes('taskRunning = running;') &&
  petApp.includes('return taskRunning ? \'busy\' : \'idle\';'),
  'PetApp：busy 态 + 头顶进度环（已知画弧/未知转圈）+ baseState 回落 busy');

check('host wires voice.state from voice_session_update (recording/processing/idle)',
  hostMain.includes('"recording" => "listening"') && hostMain.includes('"processing" => "thinking"') &&
  hostMain.includes('"idle" => "idle"') &&
  hostMain.includes('pet_ipc::notify("voice.state", json!({ "state": phase }))') &&
  hostMain.includes('"voice_session_update" => announce::voice_session_update(&args)'),
  'main.rs：voice_session_update → 桌宠 voice.state（原共享命令路由保留）');

check('host task watch polls three engines and pushes task.progress',
  hostMain.includes('pet_ipc::spawn_task_watch();') &&
  hostIpc.includes('pub fn spawn_task_watch()') && hostIpc.includes('pub fn task_snapshot() -> (u32, u32)') &&
  hostIpc.includes('crate::download::list(&json!({}))') && hostIpc.includes('crate::fluxdown::list(&json!({}))') &&
  hostIpc.includes('crate::gallery_dl::list(&json!({}))') &&
  hostIpc.includes('"fluxhub-pet-tasks"') && hostIpc.includes('Duration::from_millis(900)') &&
  hostIpc.includes('"task.progress",') &&
  hostIpc.includes('json!({ "running": running, "percent": pct, "count": n })'),
  'pet_ipc.rs：约 900ms 巡检在跑任务数与平均进度 → task.progress{running,percent,count}');

check('bubble queue: 1 current + 1 queued slot; critical preempts and pushes transient back',
  petApp.includes('let queuedBubble: Bubble | null = null;') &&
  petApp.includes('const BUBBLE_TRANSIENT_MS = 2200;') && petApp.includes('const BUBBLE_CRITICAL_MS = 4200;') &&
  petApp.includes('function presentBubble(b: Bubble)') && petApp.includes('function finishBubble()') &&
  petApp.includes('const seq = ++bubbleSeq;') && petApp.includes('if (seq === bubbleSeq) finishBubble();') &&
  petApp.includes('const pending = queuedBubble;') && petApp.includes('if (next && (next.force ? bubbleOn : bubbleAllowed(next.critical))) {') &&
  petApp.includes('const displaced: Bubble | null = bubble.critical ? null : { ...bubble };') &&
  petApp.includes('if (displaced) queuedBubble = displaced;') &&
  petApp.includes('if (!queuedBubble || !queuedBubble.critical) queuedBubble = { ...next };') &&
  petApp.includes('function clearAllBubbles()') && petApp.includes('bubble show text=') && petApp.includes('bubble hide next='),
  'PetApp：当前+排队位、critical 抢占压回 transient、隐藏/关气泡全清');

check('bubble dedup: same eventKey (or text) within 2s merges; announce.visual carries eventKey',
  petApp.includes('const BUBBLE_DEDUP_MS = 2000;') &&
  petApp.includes('const key = eventKey || `text:${text}`;') &&
  petApp.includes('if (now - seenAt < BUBBLE_DEDUP_MS)') &&
  petApp.includes("showBubble(text || '重要提醒', '仅视觉提示', true, typeof d.eventKey === 'string' ? d.eventKey : '');") &&
  petApp.includes('lastKeys[key] = now;'),
  '同 eventKey 2s 合并（在显示/排队中更新文案，其余丢弃）');

check('bubble gate: pet.bubble switch + main-window foreground suppression (critical still shows)',
  petApp.includes('let bubbleOn = $state(true);') &&
  petApp.includes('if (!bubbleOn) {') && petApp.includes('if (!critical && !force && mainVisible) return;') &&
  petApp.includes('function showBubble(text: string, detail = \'\', critical = false, eventKey = \'\', force = false, sticky = false)') &&
  petApp.includes("case 'sys.bubble':") && petApp.includes('if (!bubbleOn) clearAllBubbles();') &&
  petApp.includes("case 'app.visibility':") && petApp.includes('mainVisible = !!d.visible;') &&
  petApp.includes('if (mainVisible) return;') && petApp.includes('showBubble(text, detail, false);'),
  'transient 主窗前台不出、critical 照出；bubble=false 全不出');

check('sync_state: pet pulls focus + task snapshot on boot and on show; host answers',
  petApp.includes("void invoke('pet_request', { cmd: 'sync_state' }).catch(() => {});") &&
  mainRs.includes('let allowed = ["show_main", "toggle_main", "hide_main", "open_settings", "sync_state"];') &&
  hostIpc.includes('"sync_state" => {') && hostIpc.includes('let _ = send_now("app.visibility"') &&
  hostIpc.includes('w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false)') &&
  hostMain.includes('pet_ipc::notify("app.visibility", json!({ "visible": *focused }));'),
  '起晚/唤回的桌宠主动同步前台态（隐藏期间事件丢弃后恢复不补播）');

check('sizes: three tiers 96/128/160, default large, tray + right-click + settings entry',
  mainRs.includes('enum PetSize {') && mainRs.includes('PetSize::Small => 96.0') &&
  mainRs.includes('PetSize::Medium => 128.0') && mainRs.includes('PetSize::Large => 160.0') &&
  mainRs.includes('"size": "large"') && mainRs.includes('fn pet_set_size(app: tauri::AppHandle, size: String)') &&
  mainRs.includes('("size_small", "大小：小", PetSize::Small)') &&
  mainRs.includes('("size_medium", "大小：中", PetSize::Medium)') &&
  mainRs.includes('("size_large", "大小：大", PetSize::Large)') &&
  mainRs.includes('"size_small" => {') && mainRs.includes('"size_large" => {') &&
  mainRs.includes('"name": "sys.size"') && mainRs.includes('"size": { "id": size.as_str(), "width": size.width() }') &&
  petApp.includes('--pet-scale:{petScale}; --pet-h:{petH}px') &&
  petApp.includes('const SIZE_ORDER: PetSize[] = [\'small\', \'medium\', \'large\'];') &&
  petApp.includes('function menuSize()') && petApp.includes('大小：{SIZE_LABEL[size]}') && !petApp.includes('（点击切换）') &&
  petApp.includes('transform: scale(var(--pet-scale, 1)); transform-origin: 50% 100%;') &&
  settingsView.includes("'small', label: '小', hint: '96'"),
  'PetSize + 托盘三项勾选 + 右键轮换 + 设置页分段；窗口恒 300×340 只缩放形象');

check('multi-monitor restore: save device name + normalized coords, restore or fallback primary',
  mainRs.includes('cfg["monitor"] = json!(name);') && mainRs.includes('cfg["fx"] = json!(round6(') &&
  mainRs.includes('cfg["fy"] = json!(round6(') && mainRs.includes('fn restore_on_monitor(') &&
  mainRs.includes('let mut restored = false;') && mainRs.includes('.find(|m| m.name().map(|n| n.as_str()) == Some(name))') &&
  mainRs.includes('if !restored && cfg["monitor"].as_str().is_none()') &&
  mainRs.includes('pub fn reset_position(app: &tauri::AppHandle)') &&
  mainRs.includes('o.remove("monitor");') && mainRs.includes('restored={restored}') &&
  mainRs.includes('fn commit_drag_landing(') && mainRs.includes('fn pet_begin_drag(') &&
  mainRs.includes('GetAsyncKeyState(') && mainRs.includes('fn pet_sizes_and_monitor_restore_contract()'),
  'pet_begin_drag 记 monitor/fx/fy；启动按设备名还原并夹在屏内，断开回主屏右下角；归位清记忆');

check('pet global hotkeys: Ctrl+Alt+ letters via RegisterHotKey + right-click menu hints',
  mainRs.includes('const HOTKEY_SHOW_MAIN: i32 = 0x464D;') && mainRs.includes('const HOTKEY_LOCK: i32 = 0x464C;') &&
  mainRs.includes('const HOTKEY_VOICE: i32 = 0x4656;') && mainRs.includes('const HOTKEY_BUBBLE: i32 = 0x4642;') &&
  mainRs.includes('const HOTKEY_SIZE: i32 = 0x4653;') && mainRs.includes('const HOTKEY_WALK: i32 = 0x4657;') &&
  mainRs.includes('(HOTKEY_WALK, "ctrl+alt+w", 0x57),') && mainRs.includes('apply_walk(&app, next, "hotkey")') &&
  mainRs.includes('RegisterHotKey(') &&
  mainRs.includes('MOD_CONTROL | MOD_ALT | MOD_NOREPEAT') && mainRs.includes('WM_HOTKEY') &&
  mainRs.includes('apply_visible(&app, !user_visible(), "hotkey")') && mainRs.includes('forward_to_main("show_main")') &&
  mainRs.includes('apply_bubble(&app, next, "hotkey")') && mainRs.includes('apply_size(&app, next, "hotkey")') &&
  mainRs.includes('voice={next} source=hotkey') && mainRs.includes('passThrough={next} source=hotkey') &&
  mainRs.includes('hotkey register failed {label}') && mainRs.includes('spawn_hotkey_toggle(app.handle().clone());') &&
  ['显示主界面', '隐藏桌宠', '<span>锁定位置</span>', 'Ctrl+Alt+M', 'Ctrl+Alt+H', 'Ctrl+Alt+L', 'Ctrl+Alt+V', 'Ctrl+Alt+B', 'Ctrl+Alt+S', 'Ctrl+Alt+W']
    .every((t) => petApp.includes(t)) &&
  petApp.includes('class="menu-key"') && settingsView.includes('Ctrl+Alt+H'),
  'pet-shell：RegisterHotKey 七项 Ctrl+Alt 快捷键（H/M/L/V/B/S/W）→ 显隐/主界面/穿透/语音/气泡/大小/漫步；右键菜单逐项标快捷键');

check('settings page pet extras: size/bubble/voice/passThrough/position/followApp wired to host commands',
  hostMain.includes('"pet_settings_get" => Ok(pet_ipc::settings()),') &&
  hostMain.includes('"pet_settings_set" => Ok(pet_ipc::set_settings(&args)),') &&
  hostMain.includes('"pet_position_reset" => Ok(pet_ipc::reset_position()),') &&
  hostIpc.includes('pub fn settings() -> Value') && hostIpc.includes('pub fn set_settings(args: &Value) -> Value') &&
  hostIpc.includes('pub fn reset_position() -> Value') && hostIpc.includes('send_now("pet.config"') &&
  sideIpc.includes('if name == "pet.config"') && sideIpc.includes('crate::apply_host_config(app, &data);') &&
  sideIpc.includes('if name == "pet.reset_position"') && mainRs.includes('pub fn apply_host_config(') &&
  settingsView.includes("'pet_settings_get'") && settingsView.includes("'pet_settings_set'") &&
  settingsView.includes("'pet_position_reset'") && settingsView.includes('桌宠大小') &&
  settingsView.includes('气泡提示') && settingsView.includes('语音提示') &&
  settingsView.includes('锁定位置（点击穿透）') && settingsView.includes('位置记忆（多显示器）') &&
  settingsView.includes('桌宠皮肤') && settingsView.includes('桌宠配饰') && settingsView.includes('桌面漫步') &&
  settingsView.includes('随 FluxHub 启动和关闭') && settingsView.includes('显示桌面宠物「果果」') &&
  settingsView.includes("'pet_visibility_get'") && settingsView.includes("'pet_visibility_set'"),
  'pet_settings_get/set + pet_position_reset ↔ pet.config/pet.reset_position 热同步；旧显隐命令保留');

check('startup voice greeting: only when pet shown + voice on, after voices warm-up',
  petApp.includes("const APP_GREET_TEXT = '果果来啦，嘿嘿，FluxHub 启动好啦～';") &&
  petApp.includes("'app.launch': { rate: 0.98, pitch: 1.18, volume: 0.9, tail: '今天也请多关照呀～' },") &&
  petApp.includes("'app.launch': { rate: 1.06, pitch: 1.58, volume: 1, tail: '嘻嘻，今天也请多关照呀～' },") &&
  petApp.includes('const GREET_DELAY_MS = 650;') && petApp.includes('let shownAtBoot = true;') &&
  petApp.includes('shownAtBoot = r.shown !== false;') && petApp.includes('if (shownAtBoot && voiceOn) {') &&
  petApp.includes("petLog('greet shown');") && petApp.includes("speakAloud(APP_GREET_TEXT, 'app.launch');") &&
  mainRs.includes('"shown": is_visible(),'),
  'pet_init 返回 shown（隐藏/全屏避让不问候）；页面 650ms 后 happy + 问候');

check('exit voice farewell: host hides main, sends app.exit, waits grace before pet.quit',
  hostIpc.includes('pub const FAREWELL_MS: u64 = 3000;') && hostIpc.includes('pub fn farewell() -> u64') &&
  hostIpc.includes('if !visible_from_text(&text) || !sound_from_text(&text)') &&
  hostIpc.includes('send_now("app.exit"') && hostIpc.includes('std::thread::sleep(Duration::from_millis(FAREWELL_MS))') &&
  hostMain.includes('let waited = pet_ipc::farewell();') && hostMain.includes('[pet] farewell grace ms={waited}') &&
  hostMain.includes('let _ = w.hide();') &&
  sideIpc.includes('if name == "app.exit"') && sideIpc.includes('if crate::is_visible() {') &&
  sideIpc.includes('log("farewell skipped (hidden)");') &&
  petApp.includes("const APP_BYE_TEXT = '果果拜拜啦～';") &&
  petApp.includes("'app.exit': { rate: 1.2, pitch: 1.45, volume: 1 },") &&
  petApp.includes("'app.exit': { rate: 1.16, pitch: 1.12, volume: 0.9 },") &&
  petApp.includes("case 'app.exit':") && petApp.includes("petLog('farewell requested');") &&
  petApp.includes("speakAloud(APP_BYE_TEXT, 'app.exit');"),
  'request_exit → hide → farewell(3.0s) → app.exit(0) → RunEvent::Exit → pet.quit；隐藏/静音/离线不等');

check('pet event whitelist handled in page + shell',
  ['announce.visual', 'announce.speak.start', 'announce.speak.end', 'voice.state', 'voice.result', 'task.progress',
    'task.done', 'playback.failed', 'live.error', 'intent.due', 'pet.preview', 'app.exit', 'app.visibility',
    'sys.passThrough', 'sys.visibility', 'sys.size', 'sys.bubble', 'sys.voice', 'sys.voiceTone', 'sys.skin', 'sys.accessory', 'sys.walk',
    'talk.reply', 'talk.error', 'talk.wake', 'talk.recite']
    .every((n) => petApp.includes(`case '${n}':`)) &&
  ['pet.quit', 'pet.visibility', 'pet.config', 'pet.reset_position', 'app.exit'].every((n) => sideIpc.includes(`name == "${n}"`)) &&
  // R46：播放让位走壳侧窗口显隐（不经过页面），管道事件与宿主侧边沿去重一起锁住。
  sideIpc.includes('if name == "sys.playback"') &&
  hostIpc.includes('pub fn playback_hide(hidden: bool)') && hostIpc.includes('pub fn playback_active() -> bool') &&
  mainRs.includes('static PLAYBACK_HIDDEN: AtomicBool = AtomicBool::new(false);'),
  'PetApp 26 个事件分支 + 壳 5 个管道事件 + R46 sys.playback 播放让位');

check('pet.json defaults cover voice/visible/size/bubble/passThrough',
  mainRs.includes('"enabled": true') && mainRs.includes('"passThrough": false') &&
  mainRs.includes('"voice": true') && mainRs.includes('"visible": true') &&
  mainRs.includes('"size": "large"') && mainRs.includes('"bubble": true') &&
  mainRs.includes('"skin": "classic"') && mainRs.includes('"accessory": "none"') && mainRs.includes('"voiceTone": "soft"') && mainRs.includes('"walk": false') &&
  mainRs.includes('fn pet_set_bubble(app: tauri::AppHandle, enabled: bool)') &&
  mainRs.includes('fn pet_set_voice_tone(app: tauri::AppHandle, tone: String)') &&
  mainRs.includes('fn pet_set_skin(app: tauri::AppHandle, skin: String)') &&
  mainRs.includes('fn pet_set_accessory(app: tauri::AppHandle, accessory: String)') &&
  mainRs.includes('fn pet_set_walk(app: tauri::AppHandle, enabled: bool)'),
  'default_config 九键 + 气泡/皮肤/配饰/音色/漫步开关命令');

// P3：皮肤换色（不换形象）+ 桌面漫步（默认关）。
check('P3 skin: four palettes via CSS vars, persisted in pet.json, synced from menu + settings page',
  mainRs.includes('enum PetSkin {') && mainRs.includes('PetSkin::Peach => "peach"') &&
  mainRs.includes('PetSkin::Ocean => "ocean"') && mainRs.includes('fn apply_skin(app: &tauri::AppHandle, raw: &str, source: &str) -> PetSkin') &&
  mainRs.includes('"name": "sys.skin"') && mainRs.includes('skin={} source={source}') &&
  mainRs.includes('if let Some(v) = data.get("skin").and_then(Value::as_str)') &&
  petApp.includes("type PetSkin = 'classic' | 'peach' | 'grape' | 'ocean';") &&
  petApp.includes("const SKIN_ORDER: PetSkin[] = ['classic', 'peach', 'grape', 'ocean'];") &&
  petApp.includes('function menuSkin()') && petApp.includes("invoke('pet_set_skin', { skin: next })") &&
  petApp.includes('data-skin={skin}') && petApp.includes("case 'sys.skin':") && petApp.includes('petLog(`skin applied ${skin}`);') &&
  ["classic", "peach", "grape", "ocean"].every((s) => petApp.includes(`.stage[data-skin='${s}'] {`)) &&
  ['--skin-0', '--skin-1', '--skin-2', '--skin-3', '--skin-l0', '--skin-l1', '--skin-f0', '--skin-f1', '--skin-line', '--skin-rim']
    .every((v) => petApp.includes(v)) && petApp.includes('.g0 { stop-color: var(--skin-0); }') &&
  petApp.includes('class="g3"') && petApp.includes('class="l1"') && petApp.includes('class="f0"') &&
  petApp.includes('皮肤：{SKIN_LABEL[skin]}</span>') &&
  hostIpc.includes("fn normalize_skin(raw: &str) -> &'static str") && hostIpc.includes('"skin": normalize_skin(') &&
  hostIpc.includes('"skin" => json!(normalize_skin(') &&
  settingsView.includes("const PET_SKINS = [") && settingsView.includes("petSkin = r?.skin === 'peach'") &&
  settingsView.includes('桌宠皮肤') && settingsView.includes("setPetField({ skin: s.v }"),
  'pet.json skin（classic/peach/grape/ocean）+ sys.skin 广播 + .stage[data-skin] CSS 变量换色；右键/设置页同源');

check('P3 walk: default off, work-area bounded bounce, pauses on drag/lock/hide, persists landing',
  mainRs.includes('static WALK: AtomicBool = AtomicBool::new(false);') && mainRs.includes('static WALK_DIR: AtomicI32') &&
  mainRs.includes('fn walk_step(x: i32, dir: i32, step: i32, w: i32, left: i32, right: i32) -> (i32, i32)') &&
  mainRs.includes('fn apply_walk(app: &tauri::AppHandle, enabled: bool, source: &str)') &&
  mainRs.includes('fn spawn_walk(app: tauri::AppHandle)') && mainRs.includes('spawn_walk(app.handle().clone());') &&
  mainRs.includes('spawn_walk(app.handle().clone())') && mainRs.includes('fn work_area_for_window(') &&
  mainRs.includes('!PASS_THROUGH.load(Ordering::SeqCst)') && mainRs.includes('&& !left_button_down()') &&
  mainRs.includes('is_visible()') && mainRs.includes('fn persist_position(window: &tauri::WebviewWindow, x: i32, y: i32)') &&
  mainRs.includes('"name": "sys.walk"') && mainRs.includes('walk stop x={} y={}') &&
  mainRs.includes('if let Some(v) = data.get("walk").and_then(Value::as_bool)') &&
  mainRs.includes('with_id(app, "walk", "桌面漫步", true, walk') && mainRs.includes('"walk" => {') &&
  mainRs.includes('fn skins_and_walk_step_contract()') && mainRs.includes('walk_step(1700, 1, 2, 300, 0, 1920), (1620, -1)') &&
  petApp.includes('function menuWalk()') && petApp.includes("invoke('pet_set_walk', { enabled: next })") &&
  petApp.includes("case 'sys.walk':") && petApp.includes('walking = d.walking === true;') && petApp.includes('petLog(`walk visual walking=${walking ? 1 : 0} dir=${walkDir}`);') &&
  petApp.includes('class:walking') && petApp.includes('class:dir-left={walkDir < 0}') &&
  petApp.includes('.pet.dir-left .rig { transform: scaleX(-1); }') && petApp.includes('@keyframes waddle') &&
  petApp.includes('.pet.walking svg { animation: waddle 0.44s ease-in-out infinite; }') &&
  petApp.includes('桌面漫步：{walkOn ?') && petApp.includes('class="menu" oncontextmenu=') &&
  hostIpc.includes('"walk": cfg_bool(&cfg, "walk", false)') && hostIpc.includes('"walk" => json!(v.as_bool().unwrap_or(false))') &&
  settingsView.includes('桌面漫步') && settingsView.includes("setPetField({ walk: !petWalk }"),
  '壳每拍 2px 水平挪窗、工作区边沿折返广播方向、锁定/隐藏/拖动暂停并写回落点；页面镜像转身 + waddle 摇摆；默认关');

// P3 第二批：配饰（蝴蝶结 / 小皇冠 / 围巾 / 小披风，默认无）——只加装饰，不改配色与表情。
check('P3 accessory: none/bow/crown/scarf/cape, fixed palette SVG pieces, synced from menu + settings page',
  mainRs.includes('enum PetAccessory {') && mainRs.includes('PetAccessory::Crown => "crown"') &&
  mainRs.includes('PetAccessory::Scarf => "scarf"') && mainRs.includes('PetAccessory::Cape => "cape"') &&
  mainRs.includes('PetAccessory::None => "none"') && mainRs.includes('fn apply_accessory(app: &tauri::AppHandle, raw: &str, source: &str) -> PetAccessory') &&
  mainRs.includes('"name": "sys.accessory"') && mainRs.includes('accessory={} source={source}') &&
  mainRs.includes('if let Some(v) = data.get("accessory").and_then(Value::as_str)') &&
  mainRs.includes('fn accessories_contract()') && mainRs.includes('PetAccessory::parse("bogus").as_str(), "none"') &&
  petApp.includes("type PetAccessory = 'none' | 'bow' | 'crown' | 'scarf' | 'cape';") &&
  petApp.includes("const ACCESSORY_ORDER: PetAccessory[] = ['none', 'bow', 'crown', 'scarf', 'cape'];") &&
  petApp.includes('function normalizeAccessory(raw: string): PetAccessory') &&
  petApp.includes('function menuAccessory()') && petApp.includes("invoke('pet_set_accessory', { accessory: next })") &&
  petApp.includes('let accessory = $state<PetAccessory>(\'none\');') &&
  petApp.includes("case 'sys.accessory':") && petApp.includes('petLog(`accessory applied ${accessory}`);') &&
  petApp.includes('配饰：{ACC_LABEL[accessory]}</span>') &&
  ['bow', 'crown', 'scarf', 'cape'].every((a) => petApp.includes(`accessory === '${a}'`)) &&
  ['acc-bow', 'acc-crown', 'acc-scarf', 'acc-cape', 'bowGrad', 'crownGrad', 'capeGrad', 'scarfClip', 'scarfTailClip']
    .every((s) => petApp.includes(s)) &&
  petApp.includes('{#snippet capeSide()}') && petApp.includes('{@render capeSide()}') &&
  petApp.includes('.pet.walking .cape-side { animation: capeFlutter 0.44s ease-in-out infinite; }') &&
  hostIpc.includes("fn normalize_accessory(raw: &str) -> &'static str") && hostIpc.includes('"accessory": normalize_accessory(') &&
  hostIpc.includes('"accessory" => json!(normalize_accessory(') &&
  settingsView.includes("const PET_ACCESSORIES = [") && settingsView.includes('petAccessory = typeof r?.accessory') &&
  settingsView.includes('桌宠配饰') && settingsView.includes("setPetField({ accessory: a.v }"),
  'pet.json accessory（none/bow/crown/scarf/cape）+ sys.accessory 广播 + 页面固定配色 SVG 配饰；右键轮换/设置页同源；披风带回风飘动'
);

// v0.10 / R68：语音音色（柔和默认 / 播音 / 儿童）+ 形象优化（小手套 / 小脚高光 / 天线底座）。
check('v0.10 voiceTone: soft(default)/broadcast/child presets, synced from settings page into voice start log',
  mainRs.includes('enum PetVoiceTone {') && mainRs.includes('PetVoiceTone::Child => "child"') &&
  mainRs.includes('PetVoiceTone::Broadcast => "broadcast"') &&
  mainRs.includes('PetVoiceTone::Soft => "soft"') &&
  mainRs.includes('fn apply_voice_tone(app: &tauri::AppHandle, raw: &str, source: &str) -> PetVoiceTone') &&
  mainRs.includes('"name": "sys.voiceTone"') && mainRs.includes('voiceTone={} source={source}') &&
  mainRs.includes('if let Some(v) = data.get("voiceTone").and_then(Value::as_str)') &&
  mainRs.includes('fn voice_tones_contract()') && mainRs.includes('PetVoiceTone::parse("bogus").as_str(), "soft"') &&
  petApp.includes("type VoiceTone = 'soft' | 'child' | 'broadcast';") &&
  petApp.includes("broadcast: '播音'") &&
  petApp.includes('function normalizeVoiceTone(raw: string): VoiceTone') &&
  petApp.includes('const VOICE_TONES: Record<VoiceTone, Record<string, VoiceStyle>> = {') &&
  petApp.includes('const VOICE_FALLBACK: Record<VoiceTone, VoiceStyle> = {') &&
  petApp.includes("let voiceTone = $state<VoiceTone>('soft');") &&
  petApp.includes("case 'sys.voiceTone':") && petApp.includes('petLog(`voice tone applied ${voiceTone}`);') &&
  petApp.includes('tone=${voiceTone}') &&
  petApp.includes('const style: VoiceStyle = VOICE_TONES[voiceTone][tag] ?? VOICE_FALLBACK[voiceTone];') &&
  hostIpc.includes("fn normalize_voice_tone(raw: &str) -> &'static str") &&
  hostIpc.includes('"voiceTone": normalize_voice_tone(') && hostIpc.includes('"voiceTone" => json!(normalize_voice_tone(') &&
  hostIpc.includes('"broadcast" => "broadcast"') &&
  hostIpc.includes('assert_eq!(normalize_voice_tone("robot"), "soft", "未知音色回落柔和");') &&
  settingsView.includes('const PET_VOICE_TONES = [') && settingsView.includes("{ v: 'broadcast', label: '播音' }") &&
  settingsView.includes("let petVoiceTone = $state('soft');") &&
  settingsView.includes("const tone = r?.voiceTone;") &&
  settingsView.includes("tone === 'child' || tone === 'broadcast' ? tone : 'soft'") &&
  settingsView.includes('桌宠音色') && settingsView.includes('setPetField({ voiceTone: t.v }'),
  'pet.json voiceTone（soft 柔和默认 / broadcast 播音 / child 儿童）+ sys.voiceTone 广播 + VOICE_TONES 三档语气；设置页分段同源，voice start 日志带 tone'
);

check('v0.10 look: mitten hands (arm+palm+thumb+creases), foot shine, antenna socket, hand animations',
  petApp.includes("{#snippet handSide(cls: string)}") && petApp.includes("{@render handSide('')}") &&
  petApp.includes("{@render handSide('hand-r')}") && petApp.includes('class="hand-arm"') &&
  petApp.includes('class="hand-palm"') && petApp.includes('class="hand-thumb"') &&
  petApp.includes('class="hand-crease"') && petApp.includes('class="foot-shine"') &&
  petApp.includes('class="antenna-base"') && petApp.includes('@keyframes handBob') &&
  petApp.includes('@keyframes handSwing') && petApp.includes('@keyframes handCheer') &&
  petApp.includes('.pet.walking .hand { animation: handSwing 0.44s ease-in-out infinite; }') &&
  petApp.includes('.state-happy .hand { animation: handCheer 0.55s ease-in-out 2; }') &&
  petApp.includes('.pet.walking .hand, .state-happy .hand { animation: none; }'),
  '小手套（手臂+手掌+拇指+指缝弧+高光）压在身体之上、配饰之下；小脚高光 / 天线底座；待机轻摆·走路摆臂·开心举手，减动效全关'
);

// P3 收官（v0.11）：按住果果说话 —— 复用 ASR 录音/识别链路 + 本机回环模型作答。
check('v0.11 talk: hold-to-talk on the pet reuses ASR + local loopback model, replies via talk.*', 
  mainRs.includes('fn pet_talk_start(seq: u64) -> Value') && mainRs.includes('fn pet_talk_stop(seq: u64) -> Value') &&
  mainRs.includes('ipc::send_request_with("talk_start"') && mainRs.includes('ipc::send_request_with("talk_stop"') &&
  sideIpc.includes('pub fn send_request_with(cmd: &str, extra: &Value)') &&
  hostIpc.includes('"talk_start" => crate::pet_talk::on_start(app, &v),') &&
  hostIpc.includes('"talk_stop" => crate::pet_talk::on_stop(app, &v),') &&
  hostMain.includes('mod pet_talk;') &&
  hostTalk.includes('pub const SYSTEM: &str = "你是「果果」，住在用户电脑桌面上的小桌宠') &&
  hostTalk.includes('pub fn on_start(app: &AppHandle, v: &Value)') && hostTalk.includes('pub fn on_stop(app: &AppHandle, v: &Value)') &&
  hostTalk.includes('pub fn converse(heard: &str) -> Result<String, &\'static str>') &&
  hostTalk.includes('pub fn sanitize_reply(raw: &str) -> String') && hostTalk.includes('fn live_local_model_answers()') &&
  hostTalk.includes('let mut args = json!({ "route": false });') && hostTalk.includes('"talk.reply"') && hostTalk.includes('"talk.error"') &&
  hostAsr.includes('fn route_wanted(args: &Value) -> bool') && hostAsr.includes('recognized && route_wanted(args)') &&
  petApp.includes("type TalkPhase = 'idle' | 'starting' | 'listening' | 'thinking';") &&
  petApp.includes('const TALK_HOLD_MS = 600;') && petApp.includes('const TALK_MAX_MS = 15000;') &&
  petApp.includes('function beginTalk(pointerId: number)') && petApp.includes('function endTalk()') &&
  petApp.includes('function onPointerCancel(e: PointerEvent)') && petApp.includes('onpointercancel={onPointerCancel}') &&
  petApp.includes('if (downId === e.pointerId && !moved) {') &&
  petApp.includes("invoke<{ ok?: boolean }>('pet_talk_start', { seq })") && petApp.includes("invoke<{ ok?: boolean }>('pet_talk_stop', { seq })") &&
  petApp.includes("case 'talk.reply': {") && petApp.includes("case 'talk.error': {") &&
  petApp.includes("function showTalkBubble(text: string, detail = '', sticky = false)") && petApp.includes("if (!critical && !force && mainVisible) return;") &&
  petApp.includes("'talk.reply': { rate: 1.0, pitch: 1.16, volume: 0.92 },") && petApp.includes("'talk.reply': { rate: 1.08, pitch: 1.5, volume: 1 },") &&
  petApp.includes("showTalkBubble('我在听，慢慢说～', '果果');") && petApp.includes("showTalkBubble('让我想想…', '果果');") &&
  petApp.includes("speakAloud(reply, ok ? 'talk.reply' : 'talk.error');") &&
  petApp.includes('petLog(`talk reply seq=${seq} ok=${ok ? 1 : 0} chars=${reply.length}`);') &&
  // R48：唐诗 / 宋词 / 儿歌 / 故事离线语料直出（include_str! 四份 JSON，不占模型、不改人设记忆）。
  hostTalk.includes('fn deliver_recite(') && hostTalk.includes('crate::pet_ipc::notify("talk.recite"') &&
  hostTalk.includes('crate::pet_content::answer(&clipped)') &&
  hostWake.includes('crate::pet_content::answer(&clipped)') &&
  // R50：朗读期间唤醒常听静默（按住说话起录也覆盖）、按住果果可打断朗读、气泡逐句跟读。
  hostWake.includes('pub fn hold_quiet(ms: u64)') && hostWake.includes('static QUIET_UNTIL_MS') &&
  hostTalk.includes('crate::pet_wake::hold_quiet(') && hostContent.includes('pub fn recite_wait_ms(chars: usize) -> u64') &&
  // R51：应答 / 回复 / 兜底同样让麦；点朗读气泡即停；新朗读接管普通气泡。
  hostTalk.includes('crate::pet_wake::hold_quiet(crate::pet_content::recite_wait_ms(text.chars().count()))') &&
  hostWake.includes('hold_quiet(ack_wait)') && hostWake.includes('quiet_sleep(wait.max(WAKE_QUIET_MS))') &&
  petApp.includes('if (bubble.sticky) stopAloud();') &&
  petApp.includes('function speakRecite(lines: string[], tag = \'talk.recite\', onChunk?: (index: number, total: number, chunk: string) => void): boolean {') &&
  petApp.includes('const showChunk = (idx: number, total: number, chunk: string) => {') &&
  hostContent.includes('const TANGSHI_JSON: &str = include_str!("../assets/corpus/tangshi.json");') &&
  hostContent.includes('const SONGCI_JSON: &str = include_str!("../assets/corpus/songci.json");') &&
  hostContent.includes('const ERGE_JSON: &str = include_str!("../assets/corpus/erge.json");') &&
  hostContent.includes('const GUSHI_JSON: &str = include_str!("../assets/corpus/gushi.json");') &&
  hostContent.includes('pub fn answer(heard: &str) -> Option<Piece>') && hostContent.includes('pub fn recite_event(piece: &Piece, seq: u64) -> Value') &&
  // R49：标题别名 / 作者 / 体裁收窄与「再来一首」续播。
  hostContent.includes('fn title_keys(title: &str) -> Vec<String>') && hostContent.includes('fn detect_author(text: &str) -> Option<String>') &&
  hostContent.includes('fn detect_sub(text: &str) -> Option<String>') && hostContent.includes('const SUB_ALIASES: &[(&str, &str)]') &&
  hostContent.includes('fn wants_more(text: &str) -> bool') && hostContent.includes('fn pick_filtered(filter: &Filter) -> Option<Piece>') &&
  hostContent.includes('fn title_alias_and_author_select_precisely()') && hostContent.includes('fn follow_up_words_continue_last_request()') &&
  petApp.includes("case 'talk.recite': {") && petApp.includes('function speakRecite(') && petApp.includes('function reciteChunks(') &&
  petApp.includes("'talk.recite': { rate: 0.94, pitch: 1.12, volume: 0.92 },"),
  '按住 ≥600ms 起录（同一 ASR 会话）→ route:false 只取识别文本 → 本机回环 Qwen 以果果人设作答 → talk.reply 气泡+语音；起录失败 talk.error；seq 丢弃旧轮；R48 离线语料 talk.recite 直出'
);

// P3 增强（v0.12）：桌宠多轮对话记忆 —— 最近 3 轮 / 静置 5 分钟过期，上文拼进 user 提示并进缓存键。
check('v0.12 talk memory: pet remembers last 3 rounds with idle TTL and feeds prompt/cache key',
  hostTalk.includes('pub const HISTORY_ROUNDS: usize = 3;') &&
  hostTalk.includes('pub const HISTORY_TTL_MS: u64 = 5 * 60 * 1000;') &&
  hostTalk.includes('pub fn history_snapshot(now_ms: u64) -> Vec<(String, String)>') &&
  hostTalk.includes('pub fn build_user(heard: &str, history: &[(String, String)]) -> String') &&
  hostTalk.includes('pub fn prompt_key(heard: &str, history: &[(String, String)]) -> String') &&
  hostTalk.includes('刚才聊过的几句：') && hostTalk.includes('remember(heard, &clean, crate::util::now_ms());') &&
  hostTalk.includes('fn live_local_model_remembers_previous_turn()') && hostTalk.includes('turns={}'),
  '成功一轮记 1 轮（≤3 轮 / 静置 5 分钟过期）；user 提示带「刚才聊过的几句」，缓存键含上文；live 用例验证追问接得上'
);

// 权限清单必须与 #[tauri::command] 函数逐一对应（Tauri 2 没授权就没有 IPC）。
const cmdFns = [...mainRs.matchAll(/#\[tauri::command\][\s\S]{0,80}?\n(?:async )?fn (\w+)/g)].map((m) => m[1]).sort();
const allowBlock = petToml.slice(petToml.indexOf('commands.allow'), petToml.indexOf(']', petToml.indexOf('commands.allow')));
const allowed = [...allowBlock.matchAll(/"(\w+)"/g)].map((m) => m[1]).sort();
check('pet permissions allow-list equals #[tauri::command] functions',
  cmdFns.length >= 12 && JSON.stringify(cmdFns) === JSON.stringify(allowed),
  `commands=${cmdFns.join(',')} allow=${allowed.join(',')}`);

check('pet voice UX: tone preview, adaptive bubble hold, synthesis feedback',
  hostIpc.includes('args.get("preview").and_then(Value::as_bool)') &&
  hostIpc.includes('send_now("pet.preview", json!({ "tone": tone }))') &&
  petApp.includes("case 'pet.preview':") &&
  petApp.includes('speakAloud(sample, \'pet.preview\');') &&
  settingsView.includes("'pet_settings_set', {") && settingsView.includes('preview: true') &&
  settingsView.includes('>试听</button>') &&
  petApp.includes('function bubbleHoldMs(b: Bubble): number') &&
  petApp.includes('}, bubbleHoldMs(cur));') &&
  petApp.includes('// 合成期间就亮起嘴边声波'),
  '设置页音色试听 pet.preview / 气泡长文案延时 / 神经合成期声波反馈');

check('pet menu hierarchy: grouped sections, toggle dots, settings summary badge',
  petApp.includes('class="menu-sep"') && petApp.includes('class="menu-row menu-toggle"') &&
  petApp.includes('class:on={voiceOn}') && petApp.includes('class:on={bubbleOn}') &&
  petApp.includes('class="menu-quit"') && !petApp.includes(':nth-last-child(2)') &&
  settingsView.includes('const petSummary = $derived.by') && settingsView.includes('{petSummary}'),
  '右键菜单分组细线 + 开关态圆点 + 退出独立成组；设置页桌宠抬头动态摘要');

check('existing probe:win locked pet strings still intact',
  petApp.includes("showTransient(text || '安排已到期', '时间轴');") &&
  petApp.includes("speakAloud(text || '安排已到期', 'intent.due');") &&
  petApp.includes("speakAloud(text || '下载完成', 'task.done');") &&
  petApp.includes("speakAloud(text || '播放失败，请检查播放源', ev.name);") &&
  petApp.includes("voiceOn ? '关闭语音提示' : '开启语音提示'") &&
  petApp.includes("invoke('pet_set_voice', { enabled: next })") &&
  !petApp.match(/case 'announce\.speak\.start':[\s\S]{0,400}speakAloud\(/),
  '主壳 SAPI 让位 / 语音预设 / 菜单文案保持不变');

finish();
