//! FluxHub Windows 壳（Tauri 2 + WebView2）。
//!
//! 只做四件事：开窗、打开持久库、加载与 Linux 壳同一份 Svelte bundle、把前端
//! invoke 翻成 [`host_api`] 调用。**播放面**（`play_open` / `player_cmd` /
//! `player_area` / `player_state`）由 [`player`] 模块实现：Win32 子窗口 + mpv
//! `--wid` 嵌入 + JSON IPC，与 Linux 壳同一份命令/事件契约。
//!
//! 命令签名必须与 `src/lib/bridge/tauri.ts` 一一对应：
//! - `invoke('host_info')`                          → `{ version, platform, renderer, svelte }`
//! - `invoke('host_command', { name, args })`        → `result` / reject(`error`)
//! - `invoke('set_hit_regions', { regions })`        → `{ ok, accepted, applied, input_capture }`
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai_derived;
mod ai_epg;
mod ai_guard;
mod ai_summary;
mod ai_voice;
mod announce;
mod announce_producer;
mod audio_session;
mod fault_monitor;
mod asr;
mod asr_arbiter;
mod asr_stream;
mod backend_router;
mod bilingual;
mod download;
mod engine;
mod epg_fetch;
mod m3u_url;
mod external_task;
mod fluxdown;
mod gallery_dl;
mod hit_region_host;
mod input_common;
mod instance;
mod live_bilingual;
mod live_state;
mod local_translate;
mod native_menu;
mod neural_tts;
mod net_transport;
mod pet_ipc;
#[path = "../../shared/pet_pipe.rs"]
mod pet_pipe;
mod pet_content;
mod pet_talk;
mod pet_wake;
mod player;
mod raw_mouse;
mod relay;
mod remote_keys;
mod translate_online;
mod tts;
mod tts_queue;
mod util;
mod voice_osd;
mod volume_controller;

use fluxhub::shell::host_api::{self, HostReply, HostShell};
use serde_json::{json, Value};
use tauri::{Emitter, Manager};
#[cfg(windows)]
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

/// 本壳的标识。`host_api` 会把它映射成 `windows-tauri`，与前端 Platform 联合类型一致。
const SHELL: HostShell = HostShell::WindowsTauri;

/// 后端→前端的事件频道。必须与 `src/lib/bridge/tauri.ts` 的 `NATIVE_EVENT` 逐字相同，
/// 由 `host_contract_gate` 与 `scripts/probe-windows-contract.mjs` 双重锁定。
const NATIVE_EVENT: &str = "fluxhub://native-event";
const PROBE_TOPIC: &str = "host:ready";

/// 把 `HostReply` 折成 Tauri 的 `Result`：成功只回 `result`，
/// 失败回 `Err(error)`，让前端 Promise 走 reject 而不是拿到一个"看起来成功了"的对象。
fn finish(reply: HostReply) -> Result<Value, String> {
    if reply.ok {
        Ok(reply.result)
    } else {
        Err(reply.error.unwrap_or_else(|| "unsupported".into()))
    }
}

#[tauri::command]
fn host_info() -> Value {
    host_api::host_info(SHELL)
}

/// 在线翻译配置的只读视图（设置页「翻译与 AI」）：只回 `apiKeySet` + 脱敏预览，
/// **绝不回传 api_key 原文**。未配置时给硅基流动 Hunyuan-MT-7B 预设作占位。
fn translation_backend_get() -> Result<Value, String> {
    let reply = host_api::plugin_config_get(&json!({ "pluginId": translate_online::PLUGIN_ID }));
    if !reply.ok {
        return Err(reply
            .error
            .unwrap_or_else(|| "translation_backend_get 失败".into()));
    }
    let mut out = translate_online::backend_public(reply.result.get("config"));
    out["storage"] = reply.result.get("storage").cloned().unwrap_or(Value::Null);
    out["problem"] = reply.result.get("problem").cloned().unwrap_or(Value::Null);
    Ok(out)
}

/// `settings_set` 回包后是否该换在线配置：只看 `ai.cloudEnabled` 的**真值翻转**。
///
/// 为什么这么严：`refresh_online` 会复位在线熔断，主题 / 音量等无关 settings 保存
/// 绝不能把真实的在线故障计数清掉；开关没翻转时在线 cfg 也没变，刷新纯属白做。
fn settings_need_online_cfg_refresh(name: &str, cloud_before: bool, cloud_after: bool) -> bool {
    name == "settings_set" && cloud_before != cloud_after
}

/// 保存在线翻译配置：纯函数合并校验（空白 api_key 保留旧密钥、`clearKey` 显式清除）→
/// 写插件配置 → 热刷新调度层在线后端并复位在线熔断。回包同样是脱敏视图。
fn translation_backend_set(args: &Value) -> Result<Value, String> {
    let cur = host_api::plugin_config_get(&json!({ "pluginId": translate_online::PLUGIN_ID }));
    let existing = cur
        .result
        .get("config")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let merged = translate_online::merge_backend_config(&existing, args)?;
    let saved = host_api::plugin_config_set(&json!({
        "pluginId": translate_online::PLUGIN_ID,
        "config": merged,
    }));
    if !saved.ok {
        return Err(saved
            .error
            .unwrap_or_else(|| "translation_backend_set: 保存失败".into()));
    }
    let online_ready = backend_router::refresh_online();
    let mut out = translate_online::backend_public(Some(&merged));
    out["saved"] = json!(true);
    out["onlineReady"] = json!(online_ready);
    out["storage"] = saved.result.get("storage").cloned().unwrap_or(Value::Null);
    out["problem"] = saved.result.get("problem").cloned().unwrap_or(Value::Null);
    Ok(out)
}

/// 必须是异步命令：同步命令在 UI 线程执行，而 `play_open` 里的视频子窗口
/// 创建需要主线程继续抽消息（`CreateWindowExW` 会同步通知父窗口）——同步写法会
/// 互相等待直到 3s 超时，表现为页面点「播放」必报「创建视频子窗口超时」。
#[tauri::command(async)]
fn host_command(app: tauri::AppHandle, name: String, args: Option<Value>) -> Result<Value, String> {
    let args = args.unwrap_or_else(|| json!({}));
    // 唯一音量控制器的播放器句柄（幂等，早于任何 duck 申请或外部音量写入）。
    volume_controller::init(&app);
    // 播报调度器的宿主事件出口（P0 visualRequired → 前端 OSD；幂等）。
    announce::bind_app(&app);
    // 语音 OSD 胶囊（仅焦点在 FluxHub 时展示）：主窗 OSD store 经此镜像到顶部透明浮窗。
    if name == "osd_overlay" {
        return Ok(voice_osd::mirror(&app, &args));
    }
    if name == "osd_overlay_get" {
        return Ok(voice_osd::snapshot(&app));
    }
    // 在线翻译（com.acme.translate 的云端引擎）：命中才抢先返回；未配置/失败回落共享层本地链。
    if name == "translate_selection" {
        if let Some(result) = translate_online::translate_selection(&args) {
            return result;
        }
    }
    if name == "subtitle_query" {
        if let Some(result) = translate_online::subtitle_query(&args) {
            return result;
        }
    }
    // 候选 A（EPG 语义整理）：派生域只读投影，必须抢在共享写入口之前处理。
    // 未配置 / 失败只返回一条不显示的汇总，不抛错给 EPG 面板。
    if name == "ai_epg_enrich" {
        return ai_epg::enrich(&args);
    }
    if name == "ai_epg_status" {
        return Ok(ai_epg::status(&args));
    }
    // 候选 E：摘要只在 final 定稿后异步生成，不属于共享命令。
    if name == "ai_summary_submit" {
        return ai_summary::submit_from_args(&args);
    }
    if name == "ai_summary_status" {
        return Ok(ai_summary::status());
    }
    if name == "ai_summary_reset" {
        return Ok(ai_summary::reset());
    }
    // §9.4 在线翻译配置（Key 脱敏只读视图 + 合并保存 + 在线后端热刷新）。
    if name == "translation_backend_get" {
        return translation_backend_get();
    }
    if name == "translation_backend_set" {
        return translation_backend_set(&args);
    }
    // 命中区域：本壳真正应用窗口 region，必须抢在共享兜底（applied:false）之前。
    if name == "set_hit_regions" {
        return hit_region_host::apply(&app, &args);
    }
    // 共享命令先走 host_api（三壳语义唯一一份）。
    // P1-1：`settings_set` 改 `ai.cloudEnabled` 不走插件配置那条刷新，在线后端的 cfg
    // 快照会停在旧的兜底公网端点（默认关 → 开后 aux 仍按占位配置算键/发请求）。
    // 这里只读「开关真值」的翻转：主题 / 音量等无关设置不动（`refresh_online` 会复位
    // 在线熔断，绝不能被无关 settings 清掉），也不回写设置，无递归。
    let cloud_before = (name == "settings_set").then(ai_guard::cloud_enabled);
    if let Some(reply) = host_api::dispatch_shared(SHELL, &name, &args) {
        // P3a R4 / D10：意图到期 → 桌宠 `intent.due`（独立轻量通道，非 P0 播报）。
        if reply.ok && name == "chrono_intent_due" {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("安排");
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let time_ms = args.get("time_ms").and_then(Value::as_i64).unwrap_or(0);
            pet_ipc::notify(
                "intent.due",
                json!({
                    "text": format!("安排已到期：{action}"),
                    "eventKey": format!("intent:{id}:{time_ms}"),
                }),
            );
        }
        // 启停贯穿播放链路：运行中停用播放驱动，必须连带停掉内置播放器。
        if reply.ok
            && name == "plugin_set_enabled"
            && player::is_open()
            && !host_api::playback_admission().admissible
        {
            let _ = player::command(&app, &json!({ "action": "stop" }));
        }
        // 在线翻译配置也可能从插件市场表单/配置导入被改：同步热刷新在线后端。
        if reply.ok {
            let translate_id = translate_online::PLUGIN_ID;
            let touches_translate = match name.as_str() {
                "plugin_config_set" | "plugin_config_delete" => {
                    args.get("pluginId").and_then(Value::as_str) == Some(translate_id)
                }
                "plugin_set_enabled" => {
                    args.get("pluginId").and_then(Value::as_str) == Some(translate_id)
                }
                "plugin_config_import" => true,
                _ => false,
            };
            if touches_translate {
                backend_router::refresh_online();
            } else if let Some(before) = cloud_before {
                if settings_need_online_cfg_refresh(&name, before, ai_guard::cloud_enabled()) {
                    // 只换 cfg、不复位在线熔断：开关翻转只说明门禁变了，不代表后端已恢复。
                    backend_router::refresh_online_cfg_only();
                }
            }
            // P1：设置页保存后立即把 voice.announcements 策略（总开关/预设/场景/免打扰）同步进调度器。
            // R45：voice.wake（喊「果果」唤醒）与唤醒词同一处热更新。
            if name == "settings_set" {
                if let Some(settings) = args.get("settings") {
                    let _ = announce::apply_settings(settings);
                    pet_wake::apply_settings(settings);
                }
            }
        }
        return finish(reply);
    }
    // 桌宠 P2（listening / thinking 态）：与语音键会话同源——recording → listening、processing → thinking、idle → idle。
    if name == "voice_session_update" {
        let phase = match args.get("state").and_then(Value::as_str).unwrap_or("") {
            "recording" => "listening",
            "processing" => "thinking",
            "idle" => "idle",
            _ => "",
        };
        if !phase.is_empty() {
            pet_ipc::notify("voice.state", json!({ "state": phase }));
        }
    }
    // 播放面命令（平台相关，不进共享层）：契约与 Linux 壳逐字段一致。
    match name.as_str() {
        // EPG 地址导入：WinHTTP 下载（系统 TLS / 系统代理）后交给内核同一份导入逻辑。
        // 放在壳侧而不是共享层：共享层没有 HTTP 客户端，下载能力属于平台。
        "epg_fetch" => epg_fetch::fetch_and_import(&args),
        // 播放列表订阅地址：WinHTTP 下载后交给内核同一份 m3u 解析（前端「我的播放列表」存 URL 引用）。
        "m3u_url_import" => m3u_url::fetch_and_import(&args),
        // 直播源爬取两条联网命令（壳侧：共享层没有 HTTP 客户端，网络由本壳注入）。
        "source_discover" => net_transport::source_discover(&args),
        "source_refresh" => {
            let app_emit = app.clone();
            net_transport::source_refresh(&args, move |ev| {
                let payload = json!({
                    "topic": ev.topic(),
                    "payload": ev.payload(),
                    "gen": live_state::current_gen(),
                });
                let _ = app_emit.emit(NATIVE_EVENT, payload);
            })
        }
        // R59：Relay 中枢输出 M3U 在线探测（在线 / 频道数 / HTTP 状态），密钥不落日志。
        "source_relay_probe" => net_transport::source_relay_probe(&args),
        // 点播源（com.acme.vodhub）7 条联网命令：壳侧注入 WinHTTP；共享层没有 HTTP 客户端，
        // 7 条均不进 SHARED_COMMANDS（D10），路由由单测 source_vod_commands_are_routed 锁住。
        "source_vod_discover" => net_transport::source_vod_discover(&args),
        "source_vod_probe" => net_transport::source_vod_probe(&args),
        "source_vod_commit" => net_transport::source_vod_commit(&args),
        "source_vod_list" => net_transport::source_vod_list(&args),
        "source_vod_search" => net_transport::source_vod_search(&args),
        "source_vod_detail" => net_transport::source_vod_detail(&args),
        "source_vod_resolve" => net_transport::source_vod_resolve(&args),
        // 直播入口预解析：把 301/302 轮询池的短链解析成真实落地地址，失败回退原 URL。
        "live_resolve" => net_transport::live_resolve(&args),
        // FFmpeg 本地中继诊断：当前是否有中继会话、源/落地地址/进程状态。
        "relay_status" => Ok(relay::status()),
        // 语音朗读（com.acme.tts 的平台发声）：系统 SAPI，本壳真正出声。
        "tts_speak" => tts::speak(&args),
        // tts_stop 必须连带清播报调度器、TTS 队列并恢复 ducking 原音量（D5 / F15）。
        "tts_stop" => {
            let _ = announce::cancel_all();
            let _ = tts_queue::stop();
            tts::stop(&args)
        }
        "tts_status" => tts::status(&args),
        "tts_voices" => tts::voices(&args),
        // 通用语音播报（P0-A：策略门禁 + 单线程 Action Executor）。
        "announcement_enqueue" => announce::enqueue(&args),
        "announcement_cancel" => announce::cancel(&args),
        "announcement_status" => Ok(announce::status()),
        "announcement_test" => announce::test(&args),
        // P1：业务事件生产者（语音指令结果 / 任务完成 / 播放失败 / 直播错误 → 统一入队）。
        "announcement_produce" => announce_producer::command(&args),
        // P1：自动播报策略（总开关 / 预设 / 场景 / 免打扰）热更新与回显。
        "announcement_config_update" => announce::config_update(&args),
        // P0-B：语音会话门禁（recording/processing/captureDrain/cooldown）。
        "voice_session_update" => announce::voice_session_update(&args),
        // P0-B：唯一音量所有者与 volumeVersion 令牌（语音键 / 播报 / 翻译共用）。
        "volume_acquire" => volume_controller::acquire(&args),
        "volume_apply" => volume_controller::apply(&args),
        "volume_release" => volume_controller::release(&args),
        "volume_status" => Ok(volume_controller::status()),
        // 批 5 / D5：声音翻译（只接 final 定稿译文 + ducking 四态）。
        "tts_queue_start" => tts_queue::start(&app, &args),
        "tts_queue_stop" => tts_queue::stop(),
        "tts_queue_status" => Ok(tts_queue::status()),
        "tts_queue_submit" => Ok(tts_queue::submit_final(
            live_state::current_gen(),
            args.get("seq").and_then(Value::as_u64).unwrap_or(0),
            args.get("final").and_then(Value::as_bool).unwrap_or(true),
            args.get("text").and_then(Value::as_str).unwrap_or(""),
        )),
        // 桌宠显隐（P2）：设置页开关读写 pet.json 并同步桌宠进程（托盘菜单是同一实现的另一入口）。
        "pet_visibility_get" => Ok(pet_ipc::visibility()),
        "pet_visibility_set" => Ok(pet_ipc::set_visibility(&args)),
        // 桌宠 P2 设置页余项：大小 / 气泡 / 穿透 / 语音 / 多屏位置（pet.json 为真值，在线热同步）。
        "pet_settings_get" => Ok(pet_ipc::settings()),
        "pet_settings_set" => Ok(pet_ipc::set_settings(&args)),
        "pet_position_reset" => Ok(pet_ipc::reset_position()),
        // 直链下载（com.acme.download-direct 的平台落盘）：WinHTTP 流式 + Range 续传。
        "download_start" => download::start(&args),
        "download_pause" => download::pause(&args),
        "download_resume" => download::resume(&args),
        "download_cancel" => download::cancel(&args),
        "download_undo" => download::undo(&args),
        "download_list" => download::list(&args),
        "download_remove" => download::remove(&args),
        // FluxDown（com.acme.fluxdown）：HLS/m3u8 经 FFmpeg（或外部 fluxdown）落盘成 mp4。
        "fluxdown_probe" => fluxdown::probe(&args),
        "fluxdown_start" => fluxdown::start(&args),
        "fluxdown_cancel" => fluxdown::cancel(&args),
        "fluxdown_list" => fluxdown::list(&args),
        "fluxdown_remove" => fluxdown::remove(&args),
        // gallery-dl（com.acme.gallery-dl）：图站/图集交给外部 gallery-dl 进程下载。
        "gallerydl_probe" => gallery_dl::probe(&args),
        "gallerydl_start" => gallery_dl::start(&args),
        "gallerydl_cancel" => gallery_dl::cancel(&args),
        "gallerydl_list" => gallery_dl::list(&args),
        "gallerydl_remove" => gallery_dl::remove(&args),
        // 本地语音识别（com.acme.asr）：FunASR（SenseVoice 主 + Fun-ASR-Nano 托底）/ whisper-cli / SAPI。
        "asr_probe" => asr::probe(&args),
        "asr_listen" => asr::listen(&app, &args),
        "asr_recognize_file" => asr::recognize_file(&app, &args),
        // 候选 D：多 ASR 候选并发仲裁（双引擎→唯一胜者；换台候选全丢弃）只读状态/复位。
        "asr_arbitrate_status" => Ok(asr_arbiter::status()),
        "asr_arbitrate_reset" => Ok(asr_arbiter::reset()),
        // 候选 C：语音意图语义兜底（只接规则未命中的文本；后台线程推理，不阻塞返回）。
        "ai_voice_request" => ai_voice::request_from_args(&app, &args),
        "ai_voice_status" => Ok(ai_voice::status()),
        // ASR→MT 串联（C5）：SenseVoice --srt 出真时间轴段 → 逐段翻译（降级保留原文）。
        "asr_translate_file" => asr::translate_file(&args),
        // 批 2：在线+本地双通道统一调度（缓存 / 场景路由 / 熔断 / 代次隔离，设计 §9.2）。
        "translation_route" => backend_router::translate_route(&args),
        "translation_status" => Ok(backend_router::prod().status()),
        "translation_cache_clear" => {
            backend_router::prod().clear_cache();
            Ok(backend_router::prod().status())
        }
        "translation_breaker_reset" => {
            backend_router::prod().reset_breakers();
            Ok(backend_router::prod().status())
        }
        // 批 3-pre / 候选 B：AI 统一状态视图（分桶在途 + 缓存分区 + gen + 通道水位 + 声音路）。
        // 候选 A 落地后并入派生域只读视图，验收入口仍只有这一个命令。
        "ai_status" => {
            let mut v = backend_router::ai_status();
            if let Some(obj) = v.as_object_mut() {
                obj.insert("derived".into(), ai_derived::status());
                obj.insert("epg".into(), ai_epg::status(&json!({})));
                obj.insert("summary".into(), ai_summary::status());
                // 候选 C：语音语义兜底（白名单枚举 + 置信度 + task=voice）只读状态。
                obj.insert("voiceIntent".into(), ai_voice::status());
                // 候选 D：多 ASR 候选并发仲裁（双引擎/快通/胜者/换台丢弃计数）只读状态。
                obj.insert("asrArbitrate".into(), asr_arbiter::status());
                // P0-1 / P0-3：云端 AI 开关与当日用量只读视图（设置页直接显示）。
                for (k, val) in ai_guard::status_view().as_object().cloned().unwrap_or_default() {
                    obj.insert(k, val);
                }
            }
            Ok(v)
        }
        // 批 1 / D6：直播双轨唯一编排者（原文轨恒真 + 攒批超时译文轨 + 换台代次隔离）。
        "live_bilingual_start" => live_bilingual::start(&app, &args),
        "live_bilingual_stop" => live_bilingual::stop(Some(&app)),
        "live_bilingual_status" => Ok(live_bilingual::status()),
        "live_bilingual_segment" => live_bilingual::push_segment(&args),
        // 批 4 / C4 路线 A：直播无字幕语音的段事件生产者（只写 SegmentBus，不 emit）。
        "asr_stream_start" => asr_stream::start(&app, &args),
        "asr_stream_stop" => asr_stream::stop(),
        "asr_stream_status" => Ok(asr_stream::status()),
        // 批 2.5 / D1+D2：唯一代次源的运维 bump 与内部通道水位自检。
        "live_gen_bump" => Ok(json!({ "gen": live_state::bump_live_gen() })),
        "live_state_status" => Ok(live_state::status()),
        // 遥控语音键「按住说话」：按下开录、松开停录并识别；取消不识别、看门狗兜底收尾。
        // R45：遥控语音键 / 前端起录优先——唤醒常听若正占着麦克风先让出来。
        "asr_voice_start" => {
            pet_wake::stand_down();
            asr::voice_start(&app, &args)
        }
        "asr_voice_stop" => asr::voice_stop(&app, &args),
        "asr_voice_cancel" => asr::voice_cancel(&args),
        // 取消等待中的起播：只递增取消令牌、不取 PLAYER 锁（在途 play_open 自行收尾）。
        "play_cancel" => Ok(player::cancel_play()),
        // 换台/换片：先停流与双轨并 bump 唯一代次，让 router 在途响应一律失效（§4.2 第 5 条）。
        // P0-A：起播前先取消在听的语音会话（bump 语音纪元 + 停录），耗时操作期间不再有旧录音/回包。
        "play_open" => {
            let _ = asr::voice_cancel(&json!({}));
            let _ = asr_stream::stop();
            let _ = live_bilingual::stop(Some(&app));
            // 换台/换片：作废旧 volumeVersion 与在途 ducking 恢复（§5.2）。
            volume_controller::session_switch();
            player::play_open(&app, &args)
        }
        "player_cmd" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("");
            if matches!(action, "volume" | "mute") {
                // 手动音量/静音：递增 volumeVersion，令所有在途恢复自动失效。
                volume_controller::external_write(action);
            }
            player::command(&app, &args)
        }
        "player_area" => player::set_area(&app, &args),
        "player_state" => Ok(player::info()),
        // 原生右键菜单：Win32 弹出菜单自身阻塞到关闭，选中项复用 player_cmd。
        "native_menu" => native_menu::show_player_menu(
            &app,
            args.get("kind").and_then(Value::as_str).unwrap_or(""),
        ),
        // 字幕切换别名：与 player_cmd track(sub) 同一套校验与执行，供桥的 setSubtitle 使用。
        "set_subtitle" => {
            let track = host_api::subtitle_track_args(&args)?;
            let index = args.get("index").and_then(Value::as_i64).unwrap_or(0);
            player::command(&app, &track)?;
            Ok(json!({ "ok": true, "index": index }))
        }
        _ => Err(format!("unknown command: {name}")),
    }
}

#[tauri::command]
fn set_hit_regions(app: tauri::AppHandle, regions: Option<Value>) -> Result<Value, String> {
    // 前端按 `{ regions }` 传参，Tauri 会把字段解到形参上；应用由 Windows 壳完成。
    let args = json!({ "regions": regions.unwrap_or_else(|| json!([])) });
    hit_region_host::apply(&app, &args)
}

/// 诊断命令：让前端在**订阅建立之后**主动触发一次真实事件。
///
/// 为什么不用 `RunEvent::Ready`：那条事件早于页面里的 `listen` 注册，
/// 第一帧必然丢，验证时只能靠"看起来连上了"。这里由前端显式探测，
/// 后端真发一次 Tauri 事件；事件到不了就是到不了，不伪造。
/// 无人工点击的真机冒烟（仅由 `FLUXHUB_AUTOPLAY` 环境变量开启，生产零行为）：
/// - 默认：内置起播 → 暂停 → 回读 `player_state`；
/// - `FLUXHUB_AUTOSEQ=1`：再对 `seek` / `seek_rel` / `volume` / `mute` / `track` /
///   `fullscreen` 逐条下发并回读快照，最后验证两条拒绝路径；
/// - `FLUXHUB_AUTOEXT=1`：只起外置 mpv 窗口，供验收脚本查独立窗口与进程回收。
mod smoke {
    use super::*;
    use std::time::Duration;

    fn cmd(handle: &tauri::AppHandle, label: &str, args: Value) {
        match player::command(handle, &args) {
            Ok(v) => fluxhub::elog!("[autoseq] {label} → {v}"),
            Err(e) => fluxhub::elog!("[autoseq] {label} 失败：{e}"),
        }
        std::thread::sleep(Duration::from_millis(350));
    }

    fn snap(label: &str) {
        let st = player::info();
        let s = &st["state"];
        let tracks: Vec<String> = s["tracks"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|t| {
                        format!(
                            "{}:{}:{}",
                            t["kind"].as_str().unwrap_or("?"),
                            t["id"].as_i64().unwrap_or(-1),
                            t["selected"].as_bool().unwrap_or(false)
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        fluxhub::elog!(
            "[autoseq] {label} state paused={} pos={} dur={} vol={} muted={} eof={} fs={} tracks=[{}]",
            s["paused"],
            s["position_ms"],
            s["duration_ms"],
            s["volume"],
            s["muted"],
            s["eof"],
            st["fullscreen"],
            tracks.join(",")
        );
    }

    /// 往视频子窗口投一条左键按下+抬起的消息（真机无人工点击冒烟用）。
    /// STATIC 子窗口不走 `WM_LBUTTONDBLCLK`，两次抬起由壳侧双击窗判定。
    #[cfg(windows)]
    fn post_click(hwnd: isize, x: i32, y: i32) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PostMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP,
        };
        let lp = (((y as i16 as u16) as isize) << 16) | ((x as i16 as u16) as isize);
        unsafe {
            PostMessageW(hwnd as _, WM_LBUTTONDOWN, 0, lp);
            std::thread::sleep(Duration::from_millis(20));
            PostMessageW(hwnd as _, WM_LBUTTONUP, 0, lp);
        }
    }

    #[cfg(not(windows))]
    fn post_click(_hwnd: isize, _x: i32, _y: i32) {}

    #[cfg(windows)]
    fn post_wheel(hwnd: isize, delta: i16) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_MOUSEWHEEL};
        let wp = (delta as u16 as usize) << 16;
        let lp = ((100u16 as isize) << 16) | 100u16 as isize;
        unsafe {
            PostMessageW(hwnd as _, WM_MOUSEWHEEL, wp, lp);
        }
    }

    #[cfg(not(windows))]
    fn post_wheel(_hwnd: isize, _delta: i16) {}

    /// `FLUXHUB_AUTOPTR=1`：滚轮两格 → 两次单击 → 双击全屏 → 双击退全屏 → 单击暂停，
    /// 每步回读 `player_state`，验证「泵截获 → 判定 worker → player_cmd」整条链路。
    fn pointer_suite() {
        let Some(hwnd) = player::video_hwnd() else {
            fluxhub::elog!("[autoptr] 没有视频子窗口，跳过");
            return;
        };
        fluxhub::elog!("[autoptr] hwnd=0x{hwnd:x}");
        snap("base");
        post_wheel(hwnd, 120);
        std::thread::sleep(Duration::from_millis(500));
        snap("wheel-up");
        post_wheel(hwnd, -120);
        std::thread::sleep(Duration::from_millis(500));
        snap("wheel-down");
        // 两次「独立单击」间隔 700ms > 300ms 双击窗：各自兑现为播放/暂停切换
        post_click(hwnd, 400, 300);
        std::thread::sleep(Duration::from_millis(700));
        snap("single-1");
        post_click(hwnd, 400, 300);
        std::thread::sleep(Duration::from_millis(700));
        snap("single-2");
        // 双击：两次抬起间隔 ~110ms、同位置 → 全屏开
        post_click(hwnd, 420, 320);
        std::thread::sleep(Duration::from_millis(90));
        post_click(hwnd, 423, 322);
        std::thread::sleep(Duration::from_millis(1200));
        snap("double-on");
        // 留足时间给验收脚本量全屏窗口矩形 / 截图（双击退全屏之前保持全屏）。
        std::thread::sleep(Duration::from_millis(1800));
        // 再双击 → 全屏关
        post_click(hwnd, 420, 320);
        std::thread::sleep(Duration::from_millis(90));
        post_click(hwnd, 421, 321);
        std::thread::sleep(Duration::from_millis(1200));
        snap("double-off");
        // 收尾：单击暂停，留截图
        post_click(hwnd, 400, 300);
        std::thread::sleep(Duration::from_millis(700));
        snap("final");
    }

    pub fn run(
        handle: tauri::AppHandle,
        media: String,
        external: bool,
        suite: bool,
        pointer: bool,
    ) {
        std::thread::sleep(Duration::from_millis(3000));
        let args = json!({ "path": media, "embedded": !external });
        match player::play_open(&handle, &args) {
            Ok(v) => fluxhub::elog!("[autoplay] play_open → {v}"),
            Err(e) => {
                fluxhub::elog!("[autoplay] play_open 失败：{e}");
                return;
            }
        }
        if external {
            return;
        }
        // 等首帧（~0.85s）与页面把视频区报上来。
        std::thread::sleep(Duration::from_millis(2500));
        if pointer {
            pointer_suite();
            return;
        }
        if !suite {
            cmd(
                &handle,
                "pause",
                json!({ "action": "pause", "value": true }),
            );
            std::thread::sleep(Duration::from_millis(250));
            snap("pause");
            return;
        }
        snap("t0");
        cmd(
            &handle,
            "pause",
            json!({ "action": "pause", "value": true }),
        );
        snap("paused");
        cmd(
            &handle,
            "seek-5000",
            json!({ "action": "seek", "ms": 5000 }),
        );
        snap("seek-5000");
        cmd(
            &handle,
            "seek_rel+1000",
            json!({ "action": "seek_rel", "ms": 1000 }),
        );
        snap("seek_rel+1000");
        cmd(
            &handle,
            "volume-55",
            json!({ "action": "volume", "value": 55 }),
        );
        snap("volume-55");
        cmd(
            &handle,
            "mute-on",
            json!({ "action": "mute", "value": true }),
        );
        snap("mute-on");
        // 静音中调音量必须同时解除引擎静音（否则 mpv 的 mute 仍为真 → 用户听到「调了没反应」）。
        cmd(
            &handle,
            "volume-60-while-muted",
            json!({ "action": "volume", "value": 60 }),
        );
        snap("volume-60-while-muted");
        cmd(
            &handle,
            "mute-off",
            json!({ "action": "mute", "value": false }),
        );
        snap("mute-off");
        cmd(
            &handle,
            "track-audio-off",
            json!({ "action": "track", "kind": "audio", "id": 0 }),
        );
        snap("audio-off");
        cmd(
            &handle,
            "track-sub-noop",
            json!({ "action": "track", "kind": "sub", "id": 0 }),
        );
        cmd(
            &handle,
            "fullscreen-on",
            json!({ "action": "fullscreen", "value": true }),
        );
        snap("fullscreen-on");
        // 留足时间给验收脚本量全屏窗口矩形。
        std::thread::sleep(Duration::from_millis(1500));
        cmd(
            &handle,
            "fullscreen-off",
            json!({ "action": "fullscreen", "value": false }),
        );
        snap("fullscreen-off");
        cmd(
            &handle,
            "pause-off",
            json!({ "action": "pause", "value": false }),
        );
        snap("playing");
        std::thread::sleep(Duration::from_millis(700));
        snap("playing+700");
        // 定住画面，留给截图脚本。
        cmd(
            &handle,
            "pause",
            json!({ "action": "pause", "value": true }),
        );
        snap("final");
        // 拒绝路径：未知动作 / 未知轨道类型必须明确报错，不能静默成功。
        match player::command(&handle, &json!({ "action": "nope" })) {
            Ok(v) => fluxhub::elog!("[autoseq] unknown-action 未报错：{v}"),
            Err(e) => fluxhub::elog!("[autoseq] unknown-action 拒绝：{e}"),
        }
        match player::command(
            &handle,
            &json!({ "action": "track", "kind": "video", "id": 1 }),
        ) {
            Ok(v) => fluxhub::elog!("[autoseq] unknown-track 未报错：{v}"),
            Err(e) => fluxhub::elog!("[autoseq] unknown-track 拒绝：{e}"),
        }
    }
}

/// 前端单向遥测入口（`ui_first_frame` / `boot.report` / `perf.report` / `theme.report`）。
///
/// Linux 壳在 C shim 的消息回调里截住这四类名字（`src-tauri/src/shell/webview.rs::on_message`），
/// 只落盘、回包都没有。Tauri 壳没有那条回调，早先这些上报在 Windows 上**全部静默丢弃**：
/// boot.log 里只有宿主的 `[window] setup ...`，JS 的启动分段与首帧永远看不到（「启动慢」
/// 无从定位），主题切换也不留痕。
///
/// 语义必须与 Linux 一致：**单向**。不回业务数据、不因未知名字失败，前端发完就走
/// （见 `src/lib/telemetry.ts::postTelemetry`），所以这里不需要 `app` 句柄。
///
/// 注意：共享层的 `shell::crash_hook` 是 `#[cfg(unix)]`，Windows 壳不装崩溃钩子，
/// 所以主题这条只落日志（崩溃报告侧要等 Windows 也接上 crash_hook 才谈得上）。
#[tauri::command]
fn ui_telemetry(name: String, args: Option<Value>) -> Value {
    let args = args.unwrap_or_else(|| json!({}));
    match name.as_str() {
        // 与 Linux 的 boot_mark("first-paint") 同一语义：窗口显示不押在前端回调上，
        // 这条只用于把「JS 侧看到首帧」这一时刻写进 boot.log。
        "ui_first_frame" => fluxhub::elog!("[boot] ui first frame painted"),
        // JS 启动分段（module eval → mount → 双 rAF 首帧），与宿主的 [boot] 行同一条时间线。
        "boot.report" => fluxhub::elog!("[boot] js {args}"),
        // 前端性能探针：只落盘，不进命令分发。
        "perf.report" => fluxhub::elog!("[perf] {args}"),
        // 当前主题：主题只活在前端 CSS 变量里，宿主侧只留一行痕迹便于回溯「崩/卡在哪个主题下」。
        "theme.report" => {
            if let Some(theme) = args.get("theme").and_then(Value::as_str) {
                fluxhub::elog!("[theme] {theme}");
            }
        }
        _ => {}
    }
    json!({ "ok": true })
}

#[tauri::command]
fn native_event_probe(app: tauri::AppHandle) -> Result<Value, String> {
    let payload = json!({
        "topic": PROBE_TOPIC,
        "payload": {
            "probe": true,
            "platform": SHELL.platform(),
            "renderer": SHELL.renderer(),
        },
    });
    // 前端监听已就绪：允许 P0 严重故障监测做首次检查（避免 announcement:visual 早于订阅丢失）。
    fault_monitor::note_page_ready();
    app.emit(NATIVE_EVENT, payload)
        .map_err(|e| format!("native event emit failed: {e}"))?;
    Ok(json!({ "ok": true, "event": NATIVE_EVENT, "topic": PROBE_TOPIC }))
}

/// 主窗关闭 → 退出整个应用（只请求一次：CloseRequested 与随后的 Destroyed 都会调用）。
fn request_exit(app: &tauri::AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    if REQUESTED.swap(true, Ordering::SeqCst) {
        return;
    }
    fluxhub::elog!("[window] 主窗关闭 → 退出应用");
    // 退出声音回应（v0.7）：先收主窗，再让桌宠念一句告别并留出播报时间（离线/隐藏/静音不等）。
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    let waited = pet_ipc::farewell();
    if waited > 0 {
        fluxhub::elog!("[pet] farewell grace ms={waited}");
    }
    // 兜底看门狗：正常情况下 app.exit(0) 让事件循环立即返回、进程毫秒级退出；
    // 若退出被挂起的后台线程/子进程拖住（曾出现主窗关闭后进程残留、占着单实例互斥量，
    // 再点快捷方式起不来的现场），2s 后强制结束进程，保证下次启动能过单实例自愈。
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(2000));
        fluxhub::elog!("[window] 退出看门狗触发 → 强制结束进程");
        std::process::exit(0);
    });
    app.exit(0);
}

fn main() {
    // 必须先于任何窗口/显示 API：声明 Per-Monitor V2，让 WindowConfig 的
    // logical 1120x760 在高 DPI 屏上真的落成 1400x950 物理像素。
    // 返回 false 表示系统已设置过（或不支持），不是错误，继续启动。
    #[cfg(windows)]
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    // 单实例：桌面快捷方式在已运行（或已被桌宠/托盘隐藏、最小化）时再点一次，
    // 只唤醒已有主窗并退出，不再起第二个进程重复初始化存储/桌宠。
    if !instance::claim() {
        return;
    }

    // 启动即清本进程遗留的一次性 SAPI 临时文本，并起通用播报 Action Executor（幂等）。
    announce::init();

    // 持久库必须在窗口/前端起来之前打开：前端首帧就会问 `settings_get`，
    // 晚一步会先拿到 `ephemeral` 再拿到 `persistent`，等于闪一次「设置丢了」。
    // 失败只告警不阻断——库坏了不该让应用起不来（与 Linux 壳同策略）。
    match host_api::storage_init() {
        Ok(path) => {
            fluxhub::elog!("[storage] 持久库 {}", path.display());
        }
        Err(reason) => {
            fluxhub::elog!("[storage] {reason}（本次运行不落盘）");
        }
    }

    // P1：启动即把库里的 voice.announcements 策略同步进调度器（免打扰/场景/预设/总开关），
    // 避免「设置里开着免打扰，但刚启动的宿主仍按默认关闭」的口径不一致。
    let saved = host_api::settings_get(&json!({}));
    if saved.ok {
        if let Some(settings) = saved.result.get("settings") {
            let _ = announce::apply_settings(settings);
            // R45：唤醒开关默认关，库里开着就按库里的来（常听线程在 setup 里起）。
            pet_wake::apply_settings(settings);
        }
    }

    tauri::Builder::default()
        .setup(|app| {
            fluxhub::elog!("[window] setup begin");
            // P1：绑定播报 OSD 事件出口（P0 visualRequired → 前端 OSD）；host_command 也会兜底绑定。
            announce::bind_app(app.handle());
            // P0 严重故障（磁盘严重不足 / 关键组件损坏）：页面订阅就绪后做首次检查，之后按周期采样；
            // 仅在「正常→故障」边沿提交一次 P0（P0 绕过去重/限流，不做边沿会刷屏）。
            fault_monitor::install();
            // D4 落盘：挂载译文缓存写穿透并回灌上次进程的 LRU（storage_init 已在前一步完成）。
            backend_router::attach_cache_disk();
            // 媒体键/音量键在 Windows 会被系统吃掉、到不了页面：装低级键盘钩子转成
            // `remote:key` 事件送给前端（仅 FluxHub 在前台时生效）。
            remote_keys::install(app.handle().clone());
            fluxhub::elog!("[window] media keys installed");
            // 批 2 / F7：本机 /health 后台异步探活（5s 一次），只更新熔断状态；
            // 绝不放在译文请求路径上同步探测（否则探活自己也要付 ~2s 连接拒绝代价）。
            app.manage(backend_router::spawn_health_probe(
                backend_router::prod(),
                std::time::Duration::from_secs(5),
            ));
            // G23 飞鼠：Raw Input 只认 G23 的鼠标集合（滚轮=音量、右键=菜单，仅前台）。
            raw_mouse::install(app.handle().clone());
            // 全局语音 OSD 浮窗：后台按遥控语音键时把聆听/识别/结果提示画到顶层小窗。
            voice_osd::install(app.handle());
            // tao 在本机把配置里的 width/height 直接当物理像素；这里按 Tauri schema
            // 的 logical 语义再设一次，确保 120 DPI 下 client area 是 1400×875。
            // 高度必须与 tauri.conf.json 的 700 一致：早先这里写 760 把配置覆盖了，
            // 外框 791 CSS 放不进 125% 屏的工作区（~765），底部控制条被任务栏盖住。
            if let Some(window) = app.get_webview_window("main") {
                window.set_size(tauri::LogicalSize::new(1120.0, 700.0))?;
                // R63：主窗按 tauri.conf 的 `visible:false` 创建，等事件循环就绪（RunEvent::Ready）
                // 再显示：早于事件循环可见的窗口收到 WM_CLOSE 会被 DefWindowProc 直接销毁，
                // Tauri 的 CloseRequested 收不到，窗口消失而进程残留到二次关闭才退。
            }
            fluxhub::elog!("[window] setup ready");
            // 桌宠：宿主侧命名管道服务端（收 show_main / toggle_main / hide_main / open_settings）
            // + 已安装则拉起桌宠进程（随宿主生命周期：入 Job、宿主退出发 pet.quit、桌宠侧看门狗兜底）。
            pet_ipc::spawn_listener(app.handle().clone());
            pet_ipc::spawn_pet();
            // 本地离线翻译（默认引擎、在线只做兜底）：随宿主自动拉起 llama-server（入同一 Job），
            // 退出时由 RunEvent::Exit 的 local_translate::shutdown() 停止；端口已有外部实例则跳过不接管。
            local_translate::spawn_service();
            // 桌宠 busy 态（P2）：巡检三引擎在跑任务数与平均进度 → task.progress。
            pet_ipc::spawn_task_watch();
            // R45：喊「果果」唤醒（默认关；开着才会占麦克风，隐藏 / 按住说话时自动让路）。
            pet_wake::spawn(app.handle().clone());
            // P3b R2 / D8：上次进程遗留的「未结束」播放会话按开始时刻收口，不再冒充正在播。
            match host_api::audio_session_close_stale() {
                Ok(n) if n > 0 => fluxhub::elog!("[audio_session] 启动收口未结束会话 {n} 条"),
                Err(e) => fluxhub::elog!("[audio_session] 启动收口失败：{e}"),
                _ => {}
            }
            // 桌宠 `app.visibility`：主窗口前台可见时抑制 transient 气泡（critical 不禁）。
            if let Some(w) = app.get_webview_window("main") {
                pet_ipc::notify(
                    "app.visibility",
                    json!({ "visible": w.is_focused().unwrap_or(false) }),
                );
            }
            // 冒烟开关：`FLUXHUB_AUTOPLAY=1`（或直接给媒体路径）时，等页面与事件桥就绪后
            // 自动发一次内置起播，用于无人工点击的真机出画验证。不设该环境变量时零行为。
            if let Ok(on) = std::env::var("FLUXHUB_AUTOPLAY") {
                if !on.is_empty() {
                    let handle = app.handle().clone();
                    let media = if on == "1" { String::new() } else { on };
                    // FLUXHUB_AUTOEXT=1 → 走外置 mpv 窗口；FLUXHUB_AUTOSEQ=1 → 跑完整控制条序列。
                    let external = std::env::var("FLUXHUB_AUTOEXT")
                        .map(|v| !v.is_empty())
                        .unwrap_or(false);
                    let suite = std::env::var("FLUXHUB_AUTOSEQ")
                        .map(|v| !v.is_empty())
                        .unwrap_or(false);
                    let pointer = std::env::var("FLUXHUB_AUTOPTR")
                        .map(|v| !v.is_empty())
                        .unwrap_or(false);
                    std::thread::spawn(move || smoke::run(handle, media, external, suite, pointer));
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // 主窗关闭 = 退出整个应用（连同桌宠）。全局语音浮窗 voice-osd 是常驻隐藏窗口，
            // 只关主窗会把进程留成「无主窗僵尸」：再点桌面快捷方式既唤不回主窗，又被单实例挡住 = 没反应。
            if window.label() == "main" {
                match event {
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        request_exit(window.app_handle());
                    }
                    tauri::WindowEvent::Destroyed => {
                        request_exit(window.app_handle());
                    }
                    tauri::WindowEvent::Focused(focused) => {
                        // P3a R4 / D10：桌宠遵循 app.visibility 抑制规则——主窗口可见（聚焦）时只做表情不弹泡。
                        pet_ipc::notify("app.visibility", json!({ "visible": *focused }));
                        // 焦点在 FluxHub 时语音 OSD 走顶部胶囊；失焦立即收胶囊（Win+H 交还系统微软语音输入）。
                        voice_osd::on_main_focus(&window.app_handle(), *focused);
                    }
                    tauri::WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                        // R61：跨屏 DPI 变化（WM_DPICHANGED）由宿主主动通知页面，不等页面
                        // ResizeObserver 碰运气重排；页面收到后强制重报 player_area。
                        engine::emit(
                            window.app_handle(),
                            "player:dpi",
                            json!({ "scale": *scale_factor }),
                        );
                    }
                    _ => {}
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            host_info,
            host_command,
            set_hit_regions,
            native_event_probe,
            ui_telemetry
        ])
        .build(tauri::generate_context!())
        .expect("FluxHub: Tauri runtime failed")
        .run(|app, event| {
            match event {
                tauri::RunEvent::Ready => {
                    // R63：事件循环已开始泵消息，此时显示主窗才安全——这时到达的 WM_CLOSE
                    // 会走 tao 的 CloseRequested 分支（api.prevent_close + request_exit），
                    // 不会在启动瞬间被 DefWindowProc 销毁成无主窗进程。
                    use tauri::Manager;
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.unminimize();
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
                // 正常退出时主动关库：让 WAL 有机会 checkpoint，
                // 也保证下一次 `Exit` 之前的命令不会看到半开状态。
                tauri::RunEvent::Exit => {
                    // 桌宠随软件关闭而关闭：先同步通知桌宠退出（正常关闭路径），Job 强杀兜底。
                    pet_ipc::shutdown();
                    // 本地翻译服务随软件退出：只停宿主自己拉起的 llama-server（外部手动实例不碰）。
                    local_translate::shutdown();
                    // 先收播放器：把 mpv 子进程与视频子窗口清掉，不留孤儿进程。
                    // 先停播报执行器（丢弃在途动作），再停声音队列（清队列 + 恢复 ducking 原音量），
                    // 最后杀 SAPI 子进程并收播放器。
                    announce::shutdown();
                    volume_controller::shutdown();
                    tts_queue::shutdown();
                    tts::shutdown();
                    asr_stream::shutdown();
                    asr::shutdown();
                    player::shutdown_from_app(app);
                    host_api::storage_shutdown();
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod tests {
    use super::{host_api, settings_need_online_cfg_refresh};

    /// P1-1 闸门：只有 `settings_set` 里 `ai.cloudEnabled` 真值翻转才换在线 cfg。
    /// 主题 / 音量等无关设置（开关没变）绝不触发刷新 → 在线熔断不会被无关保存清掉。
    #[test]
    fn only_cloud_switch_flip_refreshes_online_cfg() {
        // 无关设置的保存：开关前后都是 false（或都是 true）→ 不刷新
        assert!(!settings_need_online_cfg_refresh("settings_set", false, false));
        assert!(!settings_need_online_cfg_refresh("settings_set", true, true));
        // 开关翻转：关→开 / 开→关 都要换 cfg（否则 aux 仍按占位公网端点算键）
        assert!(settings_need_online_cfg_refresh("settings_set", false, true));
        assert!(settings_need_online_cfg_refresh("settings_set", true, false));
        // 其它命令即便传了「翻转」也不算（走各自的刷新分支）
        assert!(!settings_need_online_cfg_refresh("settings_get", false, true));
        assert!(!settings_need_online_cfg_refresh("plugin_config_get", false, true));
    }

    /// D10 / P2b 闸门：7 条 `source_vod_*` 必须恰好各有一条壳侧路由臂，且均不在共享命令表。
    ///
    /// 规格见 `design/windows/vod.md` §5.2 R1：
    /// 先在测试模块标记处截断正文（断言源码自身含锚点字符串，不能对全文 `rfind`）→
    /// 取最后一个路由 match 到唯一 unknown-command 出口之间为路由区 →
    /// 锚点唯一性 → 逐行取以 `source_vod_` 引号开头的臂名排序比对 → 不在 `SHARED_COMMANDS`。
    /// 注意：本模块内的注释/字面量都不要出现那两个锚点原文，否则截断点会被它们抢走。
    #[test]
    fn source_vod_commands_are_routed() {
        let src = include_str!("main.rs");
        let cut = src
            .rfind("#[cfg(test)]")
            .expect("cfg(test) module not found");
        let body = &src[..cut];
        assert_eq!(
            body.matches("unknown command:").count(),
            1,
            "正文里 unknown-command 出口必须唯一（锚点没落错）"
        );
        // 先锚唯一 unknown-command 出口，再往前找最近的路由 match：
        // 文件里还有别的 `match name.as_str()`（如 `ui_telemetry` 的遥测分派），
        // 直接 rfind 会抓到它们、找不到 unknown-command 臂而假失败。
        let end_at = body
            .find("_ => Err(format!(\"unknown command: {name}\"))")
            .expect("unknown-command arm not found");
        let start = body[..end_at]
            .rfind("match name.as_str() {")
            .expect("route match arm not found");
        let region = &body[start..end_at];
        assert_eq!(
            region.matches("match name.as_str()").count(),
            1,
            "路由区内 match name.as_str() 必须恰 1 次"
        );

        let mut got: Vec<String> = Vec::new();
        for line in region.lines() {
            let t = line.trim();
            if !t.starts_with("\"source_vod_") {
                continue;
            }
            assert!(t.contains("=>"), "source_vod_* 臂缺少 =>：{t}");
            let name = t
                .split('"')
                .nth(1)
                .expect("source_vod_* arm name")
                .to_string();
            got.push(name);
        }
        got.sort();
        let mut want: Vec<String> = [
            "source_vod_discover",
            "source_vod_probe",
            "source_vod_commit",
            "source_vod_list",
            "source_vod_search",
            "source_vod_detail",
            "source_vod_resolve",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        want.sort();
        assert_eq!(
            got, want,
            "7 条 source_vod_* 必须恰好各落一条路由臂（不漏、不重、不多；实得 {got:?}）"
        );

        for name in &want {
            assert!(
                !host_api::SHARED_COMMANDS.iter().any(|c| c == name),
                "{name} 不能进 SHARED_COMMANDS（壳侧联网命令不进共享表）"
            );
        }
    }

    /// P2b 实测（默认 `#[ignore]`）：用本地 Xtream 兼容 mock（`.workbuddy/tmp/xtream-mock/server.py`）
    /// 走一遍壳侧 7 条 `source_vod_*` 背后的核心链路：分片探活（真实 WinHTTP）→ 入库 → 默认 vod 列表 →
    /// 三类搜索 → 剧集详情（meta + 分集排序）→ episode 解析 → 电影详情。不碰真实数据库/配置。
    ///
    /// ```text
    /// VOD_GATE_ALLOW_PRIVATE=1 VOD_GATE_XTREAM_BASE="http://127.0.0.1:8781" \
    /// VOD_GATE_XTREAM_USER=gate VOD_GATE_XTREAM_PASS=gate-pass \
    ///   cargo test --offline --bin fluxhub p2b_vodhub_flow -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore]
    fn p2b_vodhub_flow_against_local_mock() {
        use crate::net_transport::{WinHttpTransport, CRAWL_MAX_TEXT};
        use fluxhub::plugins::vodhub::{VodHub, VodHubConfig, VodSourceEntry};
        use serde_json::json;
        use std::time::Instant;

        let base = std::env::var("VOD_GATE_XTREAM_BASE").expect("VOD_GATE_XTREAM_BASE");
        let user = std::env::var("VOD_GATE_XTREAM_USER").expect("VOD_GATE_XTREAM_USER");
        let pass = std::env::var("VOD_GATE_XTREAM_PASS").expect("VOD_GATE_XTREAM_PASS");
        let allow_private = std::env::var("VOD_GATE_ALLOW_PRIVATE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let mut cfg = VodHubConfig::default();
        cfg.probe.interval_ms = 0;
        cfg.probe.sample_size = 12;
        cfg.sources.push(VodSourceEntry {
            id: "x1".into(),
            brand: "xtream".into(),
            base_url: base.clone(),
            username: user,
            password: pass,
            script: String::new(),
            label: String::new(),
            priority: 0,
            enabled: true,
        });

        // 1a) 合规底线：产品路径默认拒绝回环/内网地址（vodhub_probe_run 固定 allow_private=false）
        let t0 = Instant::now();
        let rep = crate::net_transport::vodhub_probe_run(&cfg, Some(&["x1".to_string()]));
        let p0 = &rep.probes[0];
        println!(
            "[p2b] probe(default policy) probes={} ok={} code={:?} msg={:?}",
            rep.probes.len(),
            p0.ok,
            p0.code,
            p0.message
        );
        assert!(!p0.ok, "默认策略必须拒绝 127.0.0.1 目标");
        assert_eq!(p0.code.as_deref(), Some("E_SOURCE_NETWORK"));
        assert!(
            p0.message.as_deref().unwrap_or("").contains("内网"),
            "拒绝原因应点明内网地址：{:?}",
            p0.message
        );

        // 1b) 本机 mock 放行（仅测试）：probe_one 走真实 WinHTTP 探活
        let entry = cfg.sources[0].clone();
        let mut tp = WinHttpTransport::new(allow_private, "FluxHub/0.6", 20_000, CRAWL_MAX_TEXT);
        let tp0 = Instant::now();
        let p1 = fluxhub::plugins::vodhub::probe_one(&entry, &mut tp, cfg.probe.sample_size);
        println!(
            "[p2b] probe(allow_private) ok={} categories={} sample={} latency={}ms elapsed={}ms",
            p1.ok,
            p1.categories.len(),
            p1.sample_count,
            p1.latency_ms,
            tp0.elapsed().as_millis()
        );
        assert!(p1.ok, "探活失败：{:?}", p1);
        assert!(!p1.categories.is_empty(), "探活应报告分类");

        // 2) 入库（片库进程内投影）
        let mut hub = VodHub::new(cfg);
        let mut t = WinHttpTransport::new(allow_private, "FluxHub/0.6", 20_000, CRAWL_MAX_TEXT);
        let c = hub.commit(&mut t, &["x1".into()]);
        println!(
            "[p2b] commit committed={} failed={} library={}",
            c.committed,
            c.failed.len(),
            c.libraries.sources.len()
        );
        assert_eq!(c.committed, 1);
        assert!(c.failed.is_empty(), "入库失败：{:?}", c.failed);
        assert_eq!(c.libraries.active_source_id.as_deref(), Some("x1"));

        // 3) 默认列表：Xtream 省略分类取 vod（电影）
        let page = hub.list(&mut t, Some("x1"), None, 1).unwrap();
        let items = page["items"].as_array().unwrap();
        let first_title = items[0]["title"].as_str().unwrap_or("").to_string();
        let movie_id = items[0]["id"].as_str().unwrap_or("").to_string();
        println!(
            "[p2b] list(default=vod) items={} total={:?} first={}",
            items.len(),
            page["total"],
            first_title
        );
        assert!(!items.is_empty());
        assert!(items.iter().all(|i| i["kind"] == "vod"));

        // 4) 三类搜索（跨源带 sourceId；单源无 errors）
        let kw: String = first_title.chars().take(2).collect();
        let hit = hub.search(&mut t, &kw, 1).unwrap();
        let hits = hit["items"].as_array().unwrap();
        let n_live = hits
            .iter()
            .filter(|i| i["id"].as_str().unwrap_or("").starts_with("xtream-live-"))
            .count();
        let n_vod = hits
            .iter()
            .filter(|i| i["id"].as_str().unwrap_or("").starts_with("xtream-vod-"))
            .count();
        let n_series = hits
            .iter()
            .filter(|i| i["id"].as_str().unwrap_or("").starts_with("xtream-series-"))
            .count();
        println!(
            "[p2b] search kw={kw} hits={} live={n_live} vod={n_vod} series={n_series} total={:?}",
            hits.len(),
            hit["total"]
        );
        assert!(n_live > 0 && n_vod > 0 && n_series > 0, "三类都应有命中");
        assert!(hits.iter().all(|i| i["sourceId"] == "x1"));
        assert!(hit["errors"].as_array().unwrap().is_empty());

        // 5) 剧集详情：meta + 分集按 (season, number) 有序
        let series = hub.list(&mut t, Some("x1"), Some("series"), 1).unwrap();
        let sid = series["items"][0]["id"].as_str().unwrap().to_string();
        let d = hub.detail(&mut t, "x1", &sid).unwrap();
        let eps = d["episodes"].as_array().unwrap();
        println!(
            "[p2b] detail series={sid} title={} episodeCount={:?} episodes={}",
            d["meta"]["title"],
            d["meta"]["episodeCount"],
            eps.len()
        );
        assert!(!d["meta"]["title"].as_str().unwrap_or("").is_empty());
        assert!(!eps.is_empty());
        let mut sorted = eps.clone();
        sorted.sort_by_key(|e| {
            (
                e["season"].as_u64().unwrap_or(0),
                e["number"].as_u64().unwrap_or(0),
            )
        });
        assert_eq!(eps, &sorted, "分集必须按季、集有序");

        // 6) episode target 解析 → 直链 + UA 头（R4）
        let target = json!({
            "type": "episode",
            "episode": eps[0],
            "seriesId": sid,
            "title": "P2b 验收集",
        });
        let pt = hub.resolve(&mut t, "x1", &target).unwrap();
        let url = pt["url"].as_str().unwrap_or("");
        let nh = pt["headers"].as_array().map(|a| a.len()).unwrap_or(0);
        println!("[p2b] resolve episode url={url} headers={nh}");
        assert!(url.contains("/series/"), "分集直链应在 series 路径：{url}");
        assert!(nh >= 1, "解析结果应带请求头");

        // 7) 电影详情：meta 来自 get_vod_info，无分集
        let md = hub.detail(&mut t, "x1", &movie_id).unwrap();
        println!(
            "[p2b] detail movie={movie_id} title={} year={:?} episodes={}",
            md["meta"]["title"],
            md["meta"]["year"],
            md["episodes"].as_array().map(|a| a.len()).unwrap_or(0)
        );
        assert!(!md["meta"]["title"].as_str().unwrap_or("").is_empty());
        assert!(md["episodes"].as_array().unwrap().is_empty());

        println!("[p2b] flow ok elapsed={}ms", t0.elapsed().as_millis());
    }

    /// P2 开场闸门实测（默认 `#[ignore]`，手工联网验证时跑）：
    /// 真实 LibreTV 源探活 + 搜索；给了 Xtream 环境变量时再做探活、三类搜索与 `get_series` 体量实测。
    ///
    /// ```text
    /// VOD_GATE_LIBRETV="https://<cms>/api.php/provide/vod/?ac=videolist" \
    /// VOD_GATE_XTREAM_BASE="http://<host>:<port>" VOD_GATE_XTREAM_USER=... VOD_GATE_XTREAM_PASS=... \
    ///   cargo test --offline --bin fluxhub p2_gate_real_source -- --ignored --nocapture
    /// ```
    ///
    /// 无真实 Xtream 账号时，可指向 `.workbuddy/tmp/xtream-mock/server.py` 起的本地兼容服务，
    /// 并设 `VOD_GATE_ALLOW_PRIVATE=1` 放行回环地址（**仅本测试有效**，产品路径仍 `allow_private=false`）。
    #[test]
    #[ignore]
    fn p2_gate_real_source_probe_and_three_kind_search() {
        use crate::net_transport::{WinHttpTransport, CRAWL_MAX_TEXT};
        use fluxhub::plugins::s4_sources::{LibreTvSource, XtreamConfig, XtreamSource};
        use fluxhub::seam::source::{HttpRequest, ListRequest, SourceProvider, SourceTransport};
        use std::time::Instant;

        let allow_private = std::env::var("VOD_GATE_ALLOW_PRIVATE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if allow_private {
            println!("[gate] allow_private=true (仅本地 mock 实测用)");
        }
        let mut t = WinHttpTransport::new(
            allow_private,
            concat!("FluxHub/", env!("FLUXHUB_VERSION")),
            20_000,
            CRAWL_MAX_TEXT,
        );

        if let Ok(base) = std::env::var("VOD_GATE_LIBRETV") {
            let mut src = LibreTvSource::new(base.trim());
            let t0 = Instant::now();
            let page = src
                .list(
                    &mut t,
                    &ListRequest {
                        category: None,
                        page: 1,
                        page_size: 20,
                    },
                )
                .expect("libretv list 探活");
            let first = page.items.first().map(|i| i.title.clone()).unwrap_or_default();
            assert!(!page.items.is_empty(), "探活返回空片单");
            println!(
                "[gate][libretv] list ok items={} total={:?} has_more={} elapsed_ms={} first={}",
                page.items.len(),
                page.total,
                page.has_more,
                t0.elapsed().as_millis(),
                first
            );
            let kw: String = first.chars().take(2).collect();
            let t1 = Instant::now();
            let hit = src.search(&mut t, &kw, 1).expect("libretv search");
            println!(
                "[gate][libretv] search kw={kw} hits={} has_more={} elapsed_ms={}",
                hit.items.len(),
                hit.has_more,
                t1.elapsed().as_millis()
            );
            assert!(!hit.items.is_empty(), "LibreTV 当前页搜索无命中（kw={kw}）");
        } else {
            println!("[gate][libretv] skipped (VOD_GATE_LIBRETV unset)");
        }

        let (Ok(base), Ok(user), Ok(pass)) = (
            std::env::var("VOD_GATE_XTREAM_BASE"),
            std::env::var("VOD_GATE_XTREAM_USER"),
            std::env::var("VOD_GATE_XTREAM_PASS"),
        ) else {
            println!("[gate][xtream] skipped (VOD_GATE_XTREAM_* unset)");
            return;
        };
        let base = base.trim().to_string();
        let mut src = XtreamSource::new(XtreamConfig {
            base: base.clone(),
            username: user.clone(),
            password: pass.clone(),
            live_ext: "ts".into(),
            vod_ext: "mkv".into(),
            series_ext: "mkv".into(),
        });

        // 1) 探活 = list() 首屏（live 分类 + live 列表）
        let t0 = Instant::now();
        let live = src
            .list(&mut t, &ListRequest::default())
            .expect("xtream list(live) 探活");
        println!(
            "[gate][xtream] list(live) ok items={} total={:?} elapsed_ms={}",
            live.items.len(),
            live.total,
            t0.elapsed().as_millis()
        );

        // 2) get_series 体量实测：响应体字节 / 条目数 / 耗时
        let series_url = format!(
            "{}/player_api.php?username={}&password={}&action=get_series",
            base.trim_end_matches('/'),
            user,
            pass
        );
        let t1 = Instant::now();
        let resp = t
            .fetch(&HttpRequest::get(series_url))
            .expect("xtream get_series 原始请求");
        let series_bytes = resp.body.len();
        let series_json: serde_json::Value =
            serde_json::from_str(&resp.body).expect("get_series 非 JSON");
        let series_n = series_json.as_array().map(|a| a.len()).unwrap_or(0);
        let series_ms = t1.elapsed().as_millis();
        println!(
            "[gate][xtream] get_series status={} bytes={} items={} elapsed_ms={series_ms}",
            resp.status, series_bytes, series_n
        );
        assert_eq!(resp.status, 200);
        assert!(series_n > 0, "get_series 为空，无法做三类搜索验证");

        // 3) 三类搜索：每类各取一条真实条目标题的片段做 kw，各自命中该类
        let mut probes: Vec<(&str, String)> = Vec::new();
        if let Some(i) = live.items.first() {
            probes.push(("live", i.title.clone()));
        }
        let vod = src
            .list(
                &mut t,
                &ListRequest {
                    category: Some("vod".into()),
                    ..Default::default()
                },
            )
            .expect("xtream list(vod)");
        println!("[gate][xtream] list(vod) ok items={}", vod.items.len());
        if let Some(i) = vod.items.first() {
            probes.push(("vod", i.title.clone()));
        }
        let series = src
            .list(
                &mut t,
                &ListRequest {
                    category: Some("series".into()),
                    ..Default::default()
                },
            )
            .expect("xtream list(series)");
        println!("[gate][xtream] list(series) ok items={}", series.items.len());
        if let Some(i) = series.items.first() {
            probes.push(("series", i.title.clone()));
        }
        for (kind, title) in &probes {
            // 取前 2 个字符：太短会把整库都匹配上，太长可能因标点/后缀不命中
            let kw: String = title.chars().take(2).collect();
            let t2 = Instant::now();
            let hit = src.search(&mut t, &kw, 1).expect("xtream 三类搜索");
            let (mut n_live, mut n_vod, mut n_series) = (0, 0, 0);
            for it in &hit.items {
                if it.id.starts_with("xtream-live-") {
                    n_live += 1;
                } else if it.id.starts_with("xtream-vod-") {
                    n_vod += 1;
                } else if it.id.starts_with("xtream-series-") {
                    n_series += 1;
                }
            }
            println!(
                "[gate][xtream] search({kind} kw={kw}) hits={} live={n_live} vod={n_vod} series={n_series} total={:?} elapsed_ms={}",
                hit.items.len(),
                hit.total,
                t2.elapsed().as_millis()
            );
            assert!(!hit.items.is_empty(), "三类搜索 kw={kw} 无命中");
            assert_eq!(hit.total, Some(hit.items.len() as u64));
            match *kind {
                "live" => assert!(n_live > 0, "kw={kw} 未命中 live"),
                "vod" => assert!(n_vod > 0, "kw={kw} 未命中 vod"),
                _ => assert!(n_series > 0, "kw={kw} 未命中 series"),
            }
        }
        assert_eq!(probes.len(), 3, "三类都要有可测条目");

        // 4) 协议链收尾：剧集分集解析（get_series_info）、剧集条目 resolve_play、点播详情（get_vod_info）
        let first_series = &series.items[0];
        let sid = first_series
            .id
            .strip_prefix("xtream-series-")
            .unwrap_or(&first_series.id)
            .to_string();
        let t3 = Instant::now();
        let eps = src
            .get_episodes(&mut t, &sid)
            .expect("xtream get_episodes");
        println!(
            "[gate][xtream] get_episodes series_id={sid} episodes={} elapsed_ms={}",
            eps.len(),
            t3.elapsed().as_millis()
        );
        assert!(!eps.is_empty(), "get_series_info 解析出 0 集");
        let t4 = Instant::now();
        let target = src
            .resolve_play(&mut t, first_series)
            .expect("xtream resolve_play(series)");
        println!(
            "[gate][xtream] resolve_play(series) url_ok={} headers={} elapsed_ms={}",
            target.url.contains("/series/"),
            target.headers.len(),
            t4.elapsed().as_millis()
        );
        assert!(
            target.url.contains("/series/"),
            "剧集首集直链不是 series 路径：{}",
            target.url
        );
        let t5 = Instant::now();
        let meta = src
            .get_meta(&mut t, &vod.items[0].id)
            .expect("xtream get_vod_info");
        println!(
            "[gate][xtream] get_meta title={} year={:?} elapsed_ms={}",
            meta.title,
            meta.year,
            t5.elapsed().as_millis()
        );
        assert!(!meta.title.is_empty(), "get_vod_info 标题为空");
    }
}
