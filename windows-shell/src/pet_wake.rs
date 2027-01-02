//! 桌宠 P3（v0.12 / R45）：喊「果果」唤醒 —— 常听一句，命中就应答，并自动接一轮对话。
//!
//! 链路（与「按住果果说话」共用同一套 ASR 会话、采集设备与多轮记忆）：
//! 1. 设置 `voice.wake.enabled` 打开后，后台单线程循环：`asr::voice_start` 起录 →
//!    立刻转 tap 自动收尾（`asr::voice_stop {mode:"tap"}`）→ [`crate::asr::voice_wait_ended`]
//!    等壳侧能量 VAD 判完一句 → `voice_stop {route:false}` 只取识别文本（不当遥控指令）；
//! 2. 命中唤醒词：`talk.wake` → 桌宠气泡 + 语音应答；同一句里已经带了问题就直接回答，
//!    只有名字就再听一轮问题；
//! 3. 问题命中唐诗 / 宋词 / 儿歌 / 故事离线语料（R48，[`crate::pet_content`]）→ `talk.recite` 直出；
//!    否则 → [`crate::pet_talk::converse`]（同一人设 / 同一多轮记忆）→ `talk.reply`。
//!
//! 约束：
//! - 默认关闭：常听会一直占着麦克风，只在用户明确打开后才开麦；
//! - 桌宠隐藏 / 用户按住果果说话时不抢麦（[`stand_down`] 让路，[`crate::pet_ipc::read_visible`] 判显隐）；
//! - 自己刚说完话的安静期不开麦，避免把自己的尾音当成唤醒词；
//! - 识别原文不落盘、不写日志（只记字数 / 用时 / 错误码）；失败按码退避，不刷屏。

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::AppHandle;

/// 默认唤醒词：与桌宠名字一致（设置页可改，1–6 个字）。
pub const DEFAULT_WORD: &str = "果果";
/// 唤醒应答（同一句里已带了问题时）：短、明亮，接上桌宠的柔声 / 童声音色。
pub const WAKE_ACK: &str = "诶，我在呀";
/// 只听到名字、没听清问题时的应答：主动请对方把话说完。
pub const WAKE_ASK: &str = "我在呀，你想聊点什么？";
/// 唤醒词长度上限（字）：太长容易和正常说话撞车。
pub const MAX_WORD_CHARS: usize = 6;
/// 「果果」之后至少还要有这么多字，才算「同一句里带了问题」。
pub const MIN_QUESTION_CHARS: usize = 2;

/// 每轮最久等多久（tap 上限 10s，留 2s 余量）。
const WAKE_ROUND_MS: u64 = 12_000;
/// 唤醒后单独听问题的上限（与上一轮同口径）。
const WAKE_QUESTION_MS: u64 = 12_000;
/// 关闭 / 隐藏时的轮询间隔。
const WAKE_IDLE_POLL_MS: u64 = 800;
/// 让路期间（用户正在按住说话）的轮询间隔。
const WAKE_YIELD_POLL_MS: u64 = 250;

/// R70：按住说话开始（`pet_talk::on_start` 起录前调用）：取消常听当前录音并让他整轮让路。
pub fn talk_begin() {
    TALK_ACTIVE.store(true, Ordering::SeqCst);
    stand_down();
}

/// R70：按住说话收尾（识别 / 作答完成、已挂上朗读静默窗口后调用）：放唤醒循环恢复常听。
pub fn talk_end() {
    TALK_ACTIVE.store(false, Ordering::SeqCst);
}

/// 按住说话是否仍在进行（含松手后的识别在途）。
pub fn talk_active() -> bool {
    TALK_ACTIVE.load(Ordering::SeqCst)
}
/// 这一轮什么都没听到：马上再来一轮（误唤醒代价低，迟滞才是问题）。
const WAKE_RETRY_MS: u64 = 300;
/// 别的会话占着麦克风：稍等再试。
const WAKE_BUSY_MS: u64 = 500;
/// 引擎 / 麦克风 / 插件不可用：长睡，避免每轮都打一行日志。
const WAKE_SLOW_MS: u64 = 20_000;
/// 自己说完话后的静音期：把自己的尾音挡在唤醒判定之外。
const WAKE_QUIET_MS: u64 = 2_600;
/// 让路窗口：按住说话开始后这段时间唤醒循环不开麦。
const YIELD_MS: u64 = 1_500;

/// 唤醒开关与唤醒词（设置页热更新；进程内单例）。
#[derive(Debug, Clone)]
struct WakeCfg {
    enabled: bool,
    word: String,
}

static CFG: OnceLock<Mutex<WakeCfg>> = OnceLock::new();
/// 唤醒循环是否正持有录音会话（[`stand_down`] 据此决定要不要取消）。
static OWNING: AtomicBool = AtomicBool::new(false);
/// 让路截止时刻（`util::now_ms` 口径）。
static YIELD_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
/// R50：桌宠正在朗读（唐诗 / 故事 / 长播报）时的静默截止时刻——期间不开麦，避免把外放当成提问。
static QUIET_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
/// R70：用户正按住桌宠说话（含松手后的识别 / 作答在途）。按住可能超过 [`YIELD_MS`]，
/// 只靠让路时间窗会在松手取识别结果的那几百毫秒里被唤醒循环插队 `voice_start`，
/// 把按住说话的 ASR 结果作废成 `cancelled`（真机表现为每次都说「没听清，靠近一点」）。
static TALK_ACTIVE: AtomicBool = AtomicBool::new(false);

fn cfg() -> std::sync::MutexGuard<'static, WakeCfg> {
    CFG.get_or_init(|| {
        Mutex::new(WakeCfg {
            enabled: false,
            word: DEFAULT_WORD.to_string(),
        })
    })
    .lock()
    .unwrap_or_else(|p| p.into_inner())
}

fn snapshot() -> (bool, String) {
    let c = cfg();
    (c.enabled, c.word.clone())
}

/// 唤醒词清洗：去空白与标点、ASCII 转小写，最多 [`MAX_WORD_CHARS`] 字；空串回默认。
pub fn normalize_word(raw: &str) -> String {
    let kept: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && !is_noise(*c))
        .flat_map(char::to_lowercase)
        .take(MAX_WORD_CHARS)
        .collect();
    if kept.is_empty() {
        DEFAULT_WORD.to_string()
    } else {
        kept
    }
}

/// 标点 / 引号 / 省略号这类不参与比对的字符（识别文本里经常夹着）。
fn is_noise(c: char) -> bool {
    matches!(
        c,
        ',' | '.'
            | '!'
            | '?'
            | ';'
            | ':'
            | '\''
            | '"'
            | '…'
            | '~'
            | '，'
            | '。'
            | '！'
            | '？'
            | '、'
            | '；'
            | '：'
            | '“'
            | '”'
            | '‘'
            | '’'
            | '「'
            | '」'
            | '『'
            | '』'
            | '（'
            | '）'
            | '《'
            | '》'
            | '～'
            | '·'
            | '—'
    )
}

/// 归一化一句识别文本：全角转半角、去空白与标点、ASCII 小写（只用于比对，不外显）。
fn squeeze(s: &str) -> String {
    crate::asr::norm_for_cache(s)
        .chars()
        .filter(|c| !c.is_whitespace() && !is_noise(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// R65：把一个归一化后的汉字串转成无声调拼音音节（非汉字给空串）。
fn pinyin_syllables(s: &str) -> Vec<String> {
    use pinyin::ToPinyin;
    s.chars()
        .map(|c| {
            c.to_pinyin()
                .map(|p| p.plain().to_string())
                .unwrap_or_default()
        })
        .collect()
}

/// 取一个无声调音节去掉声母后的韵母（`huo`→`uo`，`guo`→`uo`，`zhi`→`i`）。
/// R69b：零声母拼写先还原（`wo`→`uo`、`wu`→`u`、`yi`→`i`、`ya`→`ia`、`ye`→`ie`、`yue`→`ve`），
/// 否则实测把「果果」听成「我果」（wo/guo）时韵母对不上 o≠uo 而漏唤醒。
fn pinyin_final(syllable: &str) -> String {
    if let Some(rest) = syllable.strip_prefix('w') {
        return format!("u{rest}");
    }
    if let Some(rest) = syllable.strip_prefix('y') {
        // yi / yin / ying 的拼写就是韵母本身；其余 y- 是 i 介音（ya→ia、ye→ie、you→iou、yue→ve）。
        if rest.starts_with('i') {
            return rest.to_string();
        }
        return format!("i{rest}");
    }
    const INITIALS: &[&str] = &[
        "zh", "ch", "sh", "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h", "j", "q", "x",
        "r", "z", "c", "s",
    ];
    for initial in INITIALS {
        if let Some(rest) = syllable.strip_prefix(initial) {
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    syllable.to_string()
}

/// R65：近音容错——ASR 把短唤醒词听成别的字时兜底（实测「果果」被听成「火锅」）。
///
/// 条件：长度相同、每音节都有拼音；至少半数音节完全一致（g∶g），
/// 其余音节只允许声母不同、韵母相同（huo/guo 同韵 uo）。「苹果」= ping/guo 韵母不同 → 不误命中。
fn near_homophone(word_py: &[String], cand_py: &[String]) -> bool {
    if word_py.is_empty() || word_py.len() != cand_py.len() {
        return false;
    }
    let mut exact = 0usize;
    for (w, c) in word_py.iter().zip(cand_py.iter()) {
        if w.is_empty() || c.is_empty() {
            return false;
        }
        if w == c {
            exact += 1;
        } else if pinyin_final(w) != pinyin_final(c) {
            return false;
        }
    }
    exact * 2 >= word_py.len()
}

/// 在一句识别文本里找唤醒词（忽略空白 / 标点 / 大小写）。
///
/// 命中返回「把唤醒词挖掉之后剩下的部分」（原始字序，已归一化），没命中返回 `None`。
/// R65：精确字面找不到时，对 2–6 字的中文唤醒词走同音/近音兜底（见 [`near_homophone`]）。
pub fn wake_hit(heard: &str, word: &str) -> Option<String> {
    let text = squeeze(heard);
    let w = squeeze(word);
    if text.is_empty() || w.is_empty() {
        return None;
    }
    if let Some(idx) = text.find(&w) {
        let mut rest = String::with_capacity(text.len());
        rest.push_str(&text[..idx]);
        rest.push_str(&text[idx + w.len()..]);
        return Some(rest);
    }
    let word_chars: Vec<char> = w.chars().collect();
    let text_chars: Vec<char> = text.chars().collect();
    let n = word_chars.len();
    if n < 2 || n > 6 || text_chars.len() < n {
        return None;
    }
    let word_py = pinyin_syllables(&word_chars.iter().collect::<String>());
    if word_py.iter().any(|s| s.is_empty()) {
        return None;
    }
    for start in 0..=(text_chars.len() - n) {
        let cand: String = text_chars[start..start + n].iter().collect();
        let cand_py = pinyin_syllables(&cand);
        // 只认「完全同音（郭郭/锅锅）」或「近音（火锅）」；纯异音不命中。
        if cand_py == word_py || near_homophone(&word_py, &cand_py) {
            let mut rest = String::with_capacity(text.len());
            rest.extend(&text_chars[..start]);
            rest.extend(&text_chars[start + n..]);
            return Some(rest);
        }
    }
    // R65b：实测 SenseVoice 会把单独一声「果果」整句听成「老郭。」（两字、仅末字同音）。
    // 仅当整句恰好 2 字、唤醒词也是 2 个相同音节时，才接受「任一字与唤醒音节同音」；
    // 长句（如「吃个苹果」）不走这条，避免日常对话误唤醒。
    if n == 2
        && text_chars.len() == 2
        && word_py[0] == word_py[1]
        && pinyin_syllables(&text)
            .iter()
            .any(|s| s == &word_py[0])
    {
        return Some(String::new());
    }
    None
}

/// 「果果」之后的内容够不够当一个问题（至少 [`MIN_QUESTION_CHARS`] 个字）。
pub fn question_usable(rest: &str) -> bool {
    rest.trim().chars().count() >= MIN_QUESTION_CHARS
}

/// 设置页保存 / 启动对账时调用：把 `voice.wake {enabled, word}` 同步进常听循环。
pub fn apply_settings(settings: &Value) {
    let wake = settings.get("voice").and_then(|v| v.get("wake"));
    let enabled = wake
        .and_then(|w| w.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let word = normalize_word(
        wake.and_then(|w| w.get("word"))
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_WORD),
    );
    let word_chars = word.chars().count();
    let mut c = cfg();
    let changed = c.enabled != enabled || c.word != word;
    c.enabled = enabled;
    c.word = word;
    drop(c);
    if changed {
        fluxhub::elog!("[wake] config enabled={enabled} wordChars={word_chars}");
    }
}

/// 用户要录音（按住果果说话 / 遥控语音键）时调用：让出麦克风并静默一小段。
///
/// 只有唤醒循环正持有会话时才取消，绝不碰别人的录音。
pub fn stand_down() {
    YIELD_UNTIL_MS.store(
        crate::util::now_ms().saturating_add(YIELD_MS),
        Ordering::SeqCst,
    );
    // 用户主动打断朗读：清掉旧朗读的静默窗口，别让上一次长篇的估算挡住这一轮。
    clear_quiet();
    if OWNING.swap(false, Ordering::SeqCst) {
        let _ = crate::asr::voice_cancel(&json!({}));
        fluxhub::elog!("[wake] stand down (mic yielded)");
    }
}

/// R50：桌宠开始朗读一篇 / 一段长文时调用——接下来 `ms` 毫秒内不开麦。
pub fn hold_quiet(ms: u64) {
    let until = crate::util::now_ms().saturating_add(ms);
    QUIET_UNTIL_MS.fetch_max(until, Ordering::SeqCst);
}

fn clear_quiet() {
    QUIET_UNTIL_MS.store(0, Ordering::SeqCst);
}

fn quiet_now() -> bool {
    crate::util::now_ms() < QUIET_UNTIL_MS.load(Ordering::SeqCst)
}

fn in_yield() -> bool {
    crate::util::now_ms() < YIELD_UNTIL_MS.load(Ordering::SeqCst)
}

/// 分段睡眠：被用户按住说话（`stand_down`）打断时提前退出，别让长篇朗读的估算把唤醒循环卡死。
fn quiet_sleep(ms: u64) {
    let mut left = ms;
    while left > 0 {
        if in_yield() {
            return;
        }
        let step = left.min(250);
        sleep_ms(step);
        left -= step;
    }
}

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// 一轮听写的结局。
enum Round {
    /// 有识别文本（已去首尾空白）。
    Heard(String),
    /// 没听到 / 失败，带稳定错误码（`unrecognized` / `no-engine` / `timeout` ...）。
    Empty(String),
    /// 被让路打断（用户开始按住说话了）。
    Yielded,
}

/// 起录 → 转 tap 自动收尾 → 等 VAD 判完 → 取识别文本（不进指令路由）。
fn listen_round(app: &AppHandle, max_ms: u64) -> Round {
    if in_yield() {
        return Round::Yielded;
    }
    if crate::asr::voice_busy() {
        return Round::Empty("busy".into());
    }
    let start = match crate::asr::voice_start(app, &json!({})) {
        Ok(v) => v,
        Err(e) => return Round::Empty(crate::pet_talk::err_code(&e)),
    };
    let id = start.get("id").and_then(Value::as_u64);
    let epoch = start.get("voiceEpoch").and_then(Value::as_u64);
    OWNING.store(true, Ordering::SeqCst);
    // 松手语义：交给壳侧能量 VAD 判「一句说完」，到点看门狗停采集并置 ended。
    let armed = crate::asr::voice_stop(
        app,
        &json!({ "mode": "tap", "id": id, "voiceEpoch": epoch }),
    );
    if let Err(e) = armed {
        cancel_round(id, epoch);
        return Round::Empty(crate::pet_talk::err_code(&e));
    }
    let ended = id.is_some_and(|i| {
        crate::asr::voice_wait_ended(i, Duration::from_millis(max_ms))
    });
    if !ended {
        cancel_round(id, epoch);
        return if in_yield() {
            Round::Yielded
        } else {
            Round::Empty("timeout".into())
        };
    }
    let out = crate::asr::voice_stop(app, &json!({ "route": false, "id": id, "voiceEpoch": epoch }));
    own_release();
    match out {
        Ok(r) => {
            let recognized = r.get("recognized").and_then(Value::as_bool).unwrap_or(false);
            let text = r
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if recognized && !text.is_empty() {
                Round::Heard(text)
            } else {
                Round::Empty(
                    r.get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("unrecognized")
                        .to_string(),
                )
            }
        }
        Err(e) => Round::Empty(crate::pet_talk::err_code(&e)),
    }
}

/// 放掉「我正持有会话」的标记（取消 / 取结果之后都要放）。
fn own_release() {
    OWNING.store(false, Ordering::SeqCst);
}

/// 只取消**自己那一轮**（带 id/epoch）：绝不用无参取消——那会连带杀掉用户刚起的录音。
fn cancel_round(id: Option<u64>, epoch: Option<u64>) {
    own_release();
    let _ = crate::asr::voice_cancel(&json!({ "id": id, "voiceEpoch": epoch }));
}

/// 失败码 → 下一轮之前的等待。
fn backoff_ms(code: &str) -> u64 {
    match code {
        "unrecognized" | "too-short" | "no-speech" | "stale" | "cancelled" | "timeout" => {
            WAKE_RETRY_MS
        }
        "busy" => WAKE_BUSY_MS,
        "plugin-disabled" | "no-engine" | "no-ffmpeg" | "mic-unavailable" => WAKE_SLOW_MS,
        _ => 2_000,
    }
}

/// 启动常听线程（进程内只起一次；关闭状态只是空转轮询，不占麦克风）。
pub fn spawn(app: AppHandle) {
    let spawned = std::thread::Builder::new()
        .name("fluxhub-pet-wake".into())
        .spawn(move || run(app));
    if spawned.is_err() {
        fluxhub::elog!("[wake] thread spawn failed");
    }
}

fn run(app: AppHandle) {
    let mut last_fail = String::new();
    loop {
        let (enabled, word) = snapshot();
        // 隐藏时不听：麦克风只在桌宠确实在场、用户明确打开时才开；
        // 正在放视频（直播 / 本地文件）时同样不插嘴——画面优先。
        if !enabled || !crate::pet_ipc::read_visible() || crate::pet_ipc::playback_active() {
            last_fail.clear();
            sleep_ms(WAKE_IDLE_POLL_MS);
            continue;
        }
        if in_yield() || talk_active() || quiet_now() || crate::asr::voice_busy() {
            sleep_ms(WAKE_YIELD_POLL_MS);
            continue;
        }
        match listen_round(&app, WAKE_ROUND_MS) {
            Round::Heard(text) => {
                last_fail.clear();
                on_heard(&app, &text, &word);
            }
            Round::Empty(code) => {
                if code != last_fail {
                    fluxhub::elog!("[wake] listening paused code={code}");
                    last_fail = code.clone();
                }
                sleep_ms(backoff_ms(&code));
            }
            Round::Yielded => sleep_ms(WAKE_YIELD_POLL_MS),
        }
    }
}

/// 听到一句：判断唤没唤醒、要不要现在就答。
fn on_heard(app: &AppHandle, heard: &str, word: &str) {
    let heard_chars = heard.chars().count();
    // R71b：真机 SenseVoice 偶尔把「果果，背首唐诗」吞/听成「给我背首唐诗」「背首宋词」——唤醒词丢了但整句
    // 就是桌宠离线语料的明确命令（背诗 / 念词 / 儿歌 / 故事）。这句在常听窗口里直接按带问题命中处理，
    // 不让用户因为识别吞字反复重喊；普通闲聊文本不会命中 pet_content::answer，不会误唤醒。
    let rest = match wake_hit(heard, word) {
        Some(r) => r,
        None => {
            let cand = crate::pet_talk::clip_chars(heard, crate::pet_talk::MAX_HEARD_CHARS);
            if crate::pet_content::answer(&cand).is_some() {
                fluxhub::elog!("[wake] heard chars={heard_chars} wake=0 match=cmd");
                heard.to_string()
            } else {
                fluxhub::elog!("[wake] heard chars={heard_chars} wake=0");
                return;
            }
        }
    };
    let direct = question_usable(&rest).then_some(rest);
    let ack = if direct.is_some() { WAKE_ACK } else { WAKE_ASK };
    crate::pet_ipc::notify("talk.wake", json!({ "text": ack }));
    fluxhub::elog!(
        "[wake] hit chars={heard_chars} direct={}",
        if direct.is_some() { 1 } else { 0 }
    );
    // R69c：同一句里已经带问题（直问答）时先发预取事件：桌宠一边播「诶，我在呀」一边启动首段合成，
    // 应答与合成并行，开口等待从「应答 + 合成」降到「合成」。
    if let Some(q) = direct.as_ref() {
        let q_clipped = crate::pet_talk::clip_chars(q, crate::pet_talk::MAX_HEARD_CHARS);
        if let Some(piece) = crate::pet_content::answer(&q_clipped) {
            crate::pet_ipc::notify("talk.prefetch", crate::pet_content::recite_event(&piece, 0));
        }
    }
    // R51：等应答按字数念完再开麦（并同步静默窗口），否则会把果果自己的声音听成问题。
    let ack_wait = crate::pet_content::recite_wait_ms(ack.chars().count());
    hold_quiet(ack_wait);
    quiet_sleep(ack_wait);
    let question = match direct {
        Some(q) => q,
        None => match listen_round(app, WAKE_QUESTION_MS) {
            Round::Heard(t) => t,
            Round::Empty(code) => {
                fluxhub::elog!("[wake] followup none code={code}");
                sleep_ms(WAKE_QUIET_MS);
                return;
            }
            Round::Yielded => return,
        },
    };
    let started = std::time::Instant::now();
    let clipped = crate::pet_talk::clip_chars(&question, crate::pet_talk::MAX_HEARD_CHARS);
    let question_chars = clipped.chars().count();
    // R48：唐诗 / 宋词 / 儿歌 / 故事命中离线语料 —— 直出 talk.recite（seq=0 同唤醒路径），不占模型。
    if let Some(piece) = crate::pet_content::answer(&clipped) {
        crate::pet_ipc::notify("talk.recite", crate::pet_content::recite_event(&piece, 0));
        fluxhub::elog!(
            "[wake] recite kind={} chars={} lines={} questionChars={question_chars} ms={}",
            piece.kind.key(),
            piece.chars(),
            piece.lines.len(),
            started.elapsed().as_millis()
        );
        // 等它念完再开麦：长篇故事按字数估时，避免把自己的朗读当成唤醒词；
        // 用户中途按住果果说话时 `quiet_sleep` 会被 `stand_down` 打断。
        let wait = crate::pet_content::recite_wait_ms(piece.chars());
        hold_quiet(wait);
        quiet_sleep(wait);
        return;
    }
    let wait = match crate::pet_talk::converse(&clipped) {
        Ok(reply) => {
            let wait = crate::pet_content::recite_wait_ms(reply.chars().count());
            crate::pet_ipc::notify(
                "talk.reply",
                json!({ "seq": 0, "ok": true, "code": "ok", "text": reply }),
            );
            fluxhub::elog!(
                "[wake] reply ok chars={} questionChars={question_chars} turns={} ms={}",
                reply.chars().count(),
                crate::pet_talk::history_len(),
                started.elapsed().as_millis()
            );
            wait
        }
        Err(code) => {
            let text = reply_fail_text(code);
            let wait = crate::pet_content::recite_wait_ms(text.chars().count());
            crate::pet_ipc::notify(
                "talk.reply",
                json!({ "seq": 0, "ok": false, "code": code, "text": text }),
            );
            fluxhub::elog!("[wake] reply fail code={code} ms={}", started.elapsed().as_millis());
            wait
        }
    };
    // R51：按回复字数等它念完（不再固定 2.6s，长回答不会说到一半就被自己的麦克风听到）。
    hold_quiet(wait);
    quiet_sleep(wait.max(WAKE_QUIET_MS));
}

/// 模型 / 识别失败时的口语兜底（与按住说话同一套文案）。
fn reply_fail_text(code: &str) -> &'static str {
    if code == "unavailable" {
        crate::pet_talk::MSG_NO_MODEL
    } else {
        crate::pet_talk::MSG_THINK_FAIL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_word_is_cleaned_and_bounded() {
        assert_eq!(normalize_word("  果果 "), "果果");
        assert_eq!(normalize_word("小果果，"), "小果果");
        assert_eq!(normalize_word(""), DEFAULT_WORD, "空串回默认");
        assert_eq!(normalize_word("。。。"), DEFAULT_WORD, "全是标点也回默认");
        assert_eq!(normalize_word("一二三四五六七八"), "一二三四五六", "超过 6 字截断");
        assert_eq!(normalize_word("HEY"), "hey", "ASCII 统一小写");
    }

    #[test]
    fn wake_hit_ignores_punctuation_and_returns_rest() {
        assert_eq!(wake_hit("果果", "果果").as_deref(), Some(""));
        assert_eq!(wake_hit("果果，今天天气怎么样？", "果果").as_deref(), Some("今天天气怎么样"));
        assert_eq!(wake_hit("喂，果果！讲个故事吧", "果果").as_deref(), Some("喂讲个故事吧"));
        assert_eq!(wake_hit(" 果 果 ", "果果").as_deref(), Some(""), "空白不参与比对");
        assert_eq!(wake_hit("今天有点热", "果果"), None);
        assert_eq!(wake_hit("", "果果"), None);
        assert_eq!(wake_hit("果果", ""), None, "空唤醒词不命中");
    }

    #[test]
    fn wake_hit_tolerates_homophones_from_asr() {
        // R65：真机 SenseVoice 把「果果」听成「火锅。」「郭郭」时仍应唤醒。
        assert_eq!(wake_hit("火锅。", "果果").as_deref(), Some(""));
        assert_eq!(wake_hit("火锅，背首唐诗", "果果").as_deref(), Some("背首唐诗"));
        assert_eq!(wake_hit("郭郭，讲个故事", "果果").as_deref(), Some("讲个故事"));
        assert_eq!(wake_hit("锅锅", "果果").as_deref(), Some(""));
        // 长句里的「苹果 / 水果」不因含 guo 音节而误命中。
        assert_eq!(wake_hit("吃个苹果", "果果"), None, "长句里的苹果不误唤醒");
        assert_eq!(wake_hit("买点水果回来", "果果"), None, "长句里的水果不误唤醒");
        assert_eq!(wake_hit("2个0车回来。", "果果"), None);
        // R69b：真机 SenseVoice 把「果果」听成「我果」（wo/guo，零声母 w 还原成 u 后韵母同为 uo）。
        assert_eq!(wake_hit("我果背首唐诗。", "果果").as_deref(), Some("背首唐诗"));
        assert_eq!(
            wake_hit("没反应，我果背首唐诗。", "果果").as_deref(),
            Some("没反应背首唐诗")
        );
        assert_eq!(wake_hit("我过，讲个故事", "果果").as_deref(), Some("讲个故事"));
        assert_eq!(wake_hit("如果，背首唐诗", "果果"), None, "如果 ru/guo 韵母不同不误唤醒");
        // R71b：唤醒词被识别吞掉时，整句命令由 pet_content 兜底命中（普通闲聊不命中）。
        assert!(crate::pet_content::answer("给我背首唐诗").is_some());
        assert!(crate::pet_content::answer("背首宋词").is_some());
        assert!(crate::pet_content::answer("今天天气不错").is_none());
        assert_eq!(wake_hit("火锅", "小果果"), None, "长度不同不套近音");
        assert_eq!(wake_hit("火锅", "果"), None, "单字唤醒词只认字面");
        // R65b：整句只有两字的极端误听（实测「老郭。」）也兜底；代价是单独说两字「苹果」会唤醒一次。
        assert_eq!(wake_hit("老郭。", "果果").as_deref(), Some(""));
        assert_eq!(wake_hit("苹果", "果果").as_deref(), Some(""), "整句两字按同音兜底");
    }

    #[test]
    fn question_needs_two_chars_after_the_name() {
        assert!(!question_usable(""));
        assert!(!question_usable("呀"));
        assert!(question_usable("几点了"));
        assert!(question_usable("背首唐诗"));
    }

    #[test]
    fn backoff_is_long_only_when_the_ear_is_missing() {
        assert_eq!(backoff_ms("unrecognized"), WAKE_RETRY_MS);
        assert_eq!(backoff_ms("timeout"), WAKE_RETRY_MS);
        assert_eq!(backoff_ms("busy"), WAKE_BUSY_MS);
        assert_eq!(backoff_ms("no-engine"), WAKE_SLOW_MS);
        assert_eq!(backoff_ms("plugin-disabled"), WAKE_SLOW_MS);
        assert_eq!(backoff_ms("weird"), 2_000);
    }

    #[test]
    fn reply_fail_text_matches_talk_copy() {
        assert_eq!(reply_fail_text("unavailable"), crate::pet_talk::MSG_NO_MODEL);
        assert_eq!(reply_fail_text("failed"), crate::pet_talk::MSG_THINK_FAIL);
    }

    #[test]
    fn hold_quiet_suppresses_wake_until_user_interrupts() {
        clear_quiet();
        assert!(!quiet_now());
        hold_quiet(60_000);
        assert!(quiet_now(), "朗读期间不开麦");
        // 用户按住果果说话：stand_down 清掉旧静默窗口，让这一轮能正常接话。
        stand_down();
        assert!(!quiet_now());
        clear_quiet();
        YIELD_UNTIL_MS.store(0, Ordering::SeqCst);
    }
}
