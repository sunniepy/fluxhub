//! S7 门禁（WBS S7「AI 链」）：ASR / 翻译 / TTS / 双语字幕 / 语音指令。
//!
//! 覆盖规格 §4.3（降级 continue）、§4.10.1（AI 链实现参数）、§7.5/§858（pill 数值
//! 冲突纠偏）、§8.3（AI 插件化硬规则：可替换 / 优雅降级 / 载荷含 pluginId+time /
//! 密钥不落日志 / 仲裁唯一）、§9.7.11（门禁条目）。
//!
//! 只读源码 + 纯逻辑，不启动 GUI、不需要 GPU 或外部引擎二进制。

use fluxhub::kernel::device_profile::InputMode;
use fluxhub::kernel::input::action::{Action, CoreAction};
use fluxhub::plugins::s7_ai_chain::{
    arbitrate, build_bilingual, normalize_voice, pill_geometry, window_context, AsrCandidate,
    CloudTranslateProvider, LocalDictProvider, TranslationChain, TtsController, VoiceRouter,
    CONTEXT_WINDOW, TTS_READ_TOPICS,
};
use fluxhub::plugins::s7_asr::{LocalAsr, WHISPER_BINARY};
use fluxhub::seam::asr::{
    clamp_slice, AsrBrand, AsrCommand, AsrError, AsrProvider, AsrReply, AsrRequest, AsrSegment,
    AsrTransport, NoopAsrTransport, SLICE_MAX_S, SLICE_MIN_S,
};
use fluxhub::seam::{Cue, Hint, TranslateCtx};
use fluxhub::shell::host_api::{self, HostShell};
use serde_json::json;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}
fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}: {e}", p.display()))
}

fn ctx() -> TranslateCtx {
    TranslateCtx {
        from: "en".into(),
        to: "zh".into(),
        hint: Hint::Subtitle,
    }
}

// ============================================================================
// ① ASR provider：能力探测不伪造、切片 2–4s 时间轴
// ============================================================================

#[test]
fn asr_slice_is_clamped_and_noop_never_fakes_recognition() {
    assert_eq!(clamp_slice(0), SLICE_MIN_S);
    assert_eq!(clamp_slice(99), SLICE_MAX_S);
    assert_eq!(AsrRequest::new("zh", 1).slice_s, 2, "请求构造即钳制");
    let t = NoopAsrTransport;
    let AsrReply::Probe(p) = t
        .execute(&AsrCommand::Probe {
            binary: WHISPER_BINARY.into(),
        })
        .unwrap()
    else {
        panic!("probe 必须回 Probe");
    };
    assert!(!p.is_available());
    assert!(
        matches!(
            t.execute(&AsrCommand::Recognize {
                pcm_base64: "AAAA".into(),
                language: "zh".into()
            }),
            Err(AsrError::Unavailable(_))
        ),
        "无引擎绝不伪造识别结果"
    );
}

#[test]
fn asr_provider_missing_engine_does_not_build_ghost_capture() {
    let mut p = LocalAsr::new();
    assert!(!p.probe_engine().available);
    assert!(p.last_error().unwrap().contains("unavailable"));
    // 未 start_capture 不许识别；带时间轴条目由真实引擎产生，此处只需证明不伪造。
    assert!(matches!(
        p.recognize("AAAA"),
        Err(AsrError::CaptureFailed(_))
    ));
    assert_eq!(p.brand(), AsrBrand::Local);
}

#[test]
fn asr_segment_partial_and_final_distinguishable_with_timeline() {
    let partial = AsrSegment {
        seq: 1,
        start_ms: 100,
        end_ms: 900,
        text: "打开".into(),
        language: "zh".into(),
        final_result: false,
    };
    assert!(partial.is_partial());
    assert!(partial.start_ms < partial.end_ms && partial.end_ms <= SLICE_MAX_S as i64 * 1000);
    assert!(!AsrSegment {
        final_result: true,
        ..partial
    }
    .is_partial());
}

// ============================================================================
// ② 翻译：降级链 / 缓存 / 上下文 / hint / 密钥不落日志
// ============================================================================

#[test]
fn translation_chain_cache_degrade_and_context() {
    let mut chain = TranslationChain::new(800);
    chain.push(Box::new(LocalDictProvider::new()));
    let hist: Vec<String> = (1..=6).map(|i| format!("s{i}")).collect();
    assert_eq!(window_context(&hist).len(), CONTEXT_WINDOW);

    let o = chain.translate("hello", &hist, &ctx(), None, 1000);
    assert_eq!(o.translated, "你好");
    assert_eq!(o.plugin_id, "com.acme.translate.local");
    assert!(o.to_payload().get("pluginId").is_some() && o.to_payload().get("time").is_some());

    let hit = chain.translate("hello", &hist, &ctx(), None, 1001);
    assert!(hit.from_cache, "句级缓存命中");
    assert_eq!(chain.cache_hits, 1);

    let miss = chain.translate("totally-unknown", &hist, &ctx(), None, 1002);
    assert!(miss.degraded, "全链失败只显示原文");
    assert_eq!(miss.translated, "totally-unknown");
    assert!(miss.attempts.iter().any(|a| a.contains("exhausted")));
}

#[test]
fn translation_timeout_and_unsupported_pair_continue_without_abort() {
    let mut chain = TranslationChain::new(50);
    chain.push(Box::new(
        CloudTranslateProvider::new("https://api.example.invalid")
            .with_api_key("sk-SECRET")
            .with_engine_ready(true)
            .with_latency(200),
    ));
    chain.push(Box::new(LocalDictProvider::new()));
    let o = chain.translate("hello", &[], &ctx(), None, 1);
    assert!(
        o.attempts.iter().any(|a| a.contains("skip")),
        "超时 provider 跳过"
    );
    assert_eq!(o.translated, "你好", "降级到本地词典，链不中断");

    let fr = TranslateCtx {
        from: "fr".into(),
        to: "zh".into(),
        hint: Hint::Plain,
    };
    assert!(
        chain.translate("bonjour", &[], &fr, None, 2).degraded,
        "语种对不支持 → 降级"
    );
}

#[test]
fn translation_hint_and_api_key_never_leak() {
    let mut chain = TranslationChain::new(800);
    let secret = "sk-MUST-NOT-LEAK-77ab";
    chain.push(Box::new(
        CloudTranslateProvider::new("https://api.example.invalid")
            .with_api_key(secret)
            .with_engine_ready(true)
            .with_reply("hello", "你好云"),
    ));
    chain.push(Box::new(LocalDictProvider::new()));
    let o = chain.translate("hello", &[], &ctx(), None, 3);
    assert_eq!(o.translated, "你好云", "按语种对切换到云端");
    let payload = o.to_payload().to_string();
    assert!(
        !payload.contains(secret),
        "密钥不得进入事件载荷/日志（§8.3⑤）"
    );

    let lyric = TranslateCtx {
        from: "en".into(),
        to: "zh".into(),
        hint: Hint::Lyric,
    };
    let mut local_only = TranslationChain::new(800);
    local_only.push(Box::new(LocalDictProvider::new()));
    assert!(
        local_only.translate("hello", &[], &lyric, None, 4).degraded,
        "歌词本地不直译 → 只留原文（hint 区分生效）"
    );
}

// ============================================================================
// ③ TTS：订阅主题 / 参数钳制 / 系统语音兜底
// ============================================================================

#[test]
fn tts_subscribes_known_topics_clamps_and_falls_back_to_system() {
    let mut t = TtsController::new();
    t.set_rate(99.0);
    t.set_pause_ms(999_999);
    assert!(t.rate <= 3.0, "语速钳制");
    assert_eq!(t.pause_ms, 5000, "停顿上限钳制");
    assert!(TTS_READ_TOPICS.contains(&"book:text_for_read"));
    assert!(
        t.subscribe("player:volume", "x", "p", 1).is_none(),
        "非订阅主题不误触发"
    );
    let d = t
        .subscribe("book:text_for_read", "第一段", "com.acme.tts", 2)
        .unwrap();
    assert!(d.to_payload().get("pluginId").is_some() && d.to_payload().get("time").is_some());
    assert_eq!(t.pending(), 1);
    assert!(t.tick().is_some());
    t.set_local_available(false);
    assert_eq!(t.engine(), "system", "本地不可用 → 系统语音兜底（§8.3）");
}

// ============================================================================
// ④ 双语字幕：对齐 / 失效降级 / pill 权威几何
// ============================================================================

#[test]
fn bilingual_aligns_and_degrades_to_original_only() {
    let cues = vec![
        Cue {
            start_ms: 1000,
            end_ms: 3000,
            text: "hello".into(),
        },
        Cue {
            start_ms: 3000,
            end_ms: 5000,
            text: "world".into(),
        },
        Cue {
            start_ms: 5000,
            end_ms: 7000,
            text: "obscure".into(),
        },
    ];
    let mut chain = TranslationChain::new(800);
    chain.push(Box::new(LocalDictProvider::new()));
    let b = build_bilingual(&cues, &mut chain, &ctx(), None, 42);
    assert_eq!(b.len(), 3);
    assert_eq!(b[0].start_ms, 1000, "译文与原文字幕同时间轴对齐");
    assert_eq!(b[0].translated.as_deref(), Some("你好"));
    assert_eq!(b[1].translated.as_deref(), Some("世界"));
    assert!(b[2].translated.is_none(), "AI 失效只留原文、不阻塞播放");
    assert_eq!(b[2].original, "obscure");
    assert_eq!(b[2].to_payload()["hasTranslation"], false);
}

#[test]
fn pill_geometry_resolves_7a3_vs_7_5_conflict_to_authoritative() {
    let g = pill_geometry();
    // §858：数值冲突一律以 §7.5 为准；旧值保留供审计但不生效。
    assert_eq!(g.effective()["radius"], 6);
    assert_eq!(g.effective()["maxWidthPct"], 60);
    assert_eq!(g.effective()["gapToControlsPx"], 8);
    assert_eq!(g.legacy_7a3["radius"], 4);
}

// ============================================================================
// ⑤ 语音指令：归一化 / 优雅降级 / 并发仲裁唯一
// ============================================================================

#[test]
fn voice_normalizes_to_core_and_registered_ext_actions() {
    assert_eq!(
        normalize_voice("请 音量加 一点"),
        Some(Action::Core(CoreAction::VolumeUp))
    );
    assert_eq!(
        normalize_voice("返回"),
        Some(Action::Core(CoreAction::Back))
    );
    assert_eq!(
        normalize_voice("下一个"),
        Some(Action::Core(CoreAction::PageNext))
    );
    assert_eq!(
        normalize_voice("播放"),
        Action::parse("x.fluxhub.player.play_pause").ok(),
        "播放/暂停走已注册命名空间动作，不直改本地字段"
    );
    assert!(
        normalize_voice("嗯…随便说点什么").is_none(),
        "无法识别不猜、不误触发"
    );
}

#[test]
fn asr_unavailable_disables_voice_but_keeps_keyboard_remote() {
    let up = VoiceRouter::new(true, InputMode::Remote);
    let intent = up.route("下一个", "com.acme.asr", 9).unwrap();
    assert!(intent.to_payload().get("pluginId").is_some());
    assert_eq!(intent.action, Action::Core(CoreAction::PageNext));
    let down = VoiceRouter::new(false, InputMode::Remote);
    let d = down.route("下一个", "com.acme.asr", 10).unwrap_err();
    assert!(
        d.voice_disabled && d.keyboard_remote_available,
        "ASR 失效关语音指令，键盘/遥控仍可用（§8.3②）"
    );
}

#[test]
fn concurrent_asr_providers_arbitrate_to_exactly_one() {
    let c = vec![
        AsrCandidate {
            plugin_id: "com.acme.asr.a".into(),
            text: "播放".into(),
            confidence: 70,
            time_ms: 10,
            input_mode: InputMode::Remote,
        },
        AsrCandidate {
            plugin_id: "com.acme.asr.b".into(),
            text: "播放".into(),
            confidence: 90,
            time_ms: 12,
            input_mode: InputMode::Remote,
        },
        AsrCandidate {
            plugin_id: "com.acme.asr.win".into(),
            text: "暂停".into(),
            confidence: 90,
            time_ms: 11,
            input_mode: InputMode::Remote,
        },
    ];
    let winner = arbitrate(&c, InputMode::Remote).unwrap();
    assert_eq!(
        c[winner].plugin_id, "com.acme.asr.win",
        "同置信度按 time 早者唯一胜出"
    );
    // 重复调用确定性一致
    assert_eq!(arbitrate(&c, InputMode::Remote), Some(winner));
    assert!(
        arbitrate(&c, InputMode::AirMouse).is_none()
            || c[arbitrate(&c, InputMode::AirMouse).unwrap()]
                .input_mode
                .matches(InputMode::AirMouse)
    );
}

// ============================================================================
// ⑥ 宿主命令契约：subtitle_query 三壳共享 + 端到端 + 前端 bundle
// ============================================================================

#[test]
fn subtitle_query_is_shared_by_all_three_shells() {
    assert!(host_api::SHARED_COMMANDS.contains(&"subtitle_query"));
    for shell in [
        HostShell::LinuxWebKit,
        HostShell::LinuxQt6,
        HostShell::WindowsTauri,
    ] {
        let r = host_api::dispatch_shared(shell, "subtitle_query", &json!({ "text": "x" }));
        assert!(r.is_some(), "{:?} 未接 subtitle_query", shell);
    }
}

#[test]
fn subtitle_query_end_to_end_parses_translates_and_reports_degradation() {
    let srt = "1\n00:00:01,000 --> 00:00:03,000\nhello\n\n2\n00:00:03,000 --> 00:00:05,000\nworld\n\n3\n00:00:05,000 --> 00:00:07,000\nmystery phrase\n";
    let r = host_api::dispatch_shared(
        HostShell::LinuxWebKit,
        "subtitle_query",
        &json!({ "text": srt, "filename": "demo.srt", "hint": "subtitle", "from": "en", "to": "zh" }),
    ).unwrap();
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.result["count"], 3);
    assert_eq!(r.result["translated"], 2);
    assert_eq!(r.result["originalOnly"], 1, "翻不出的只留原文");
    assert_eq!(r.result["pill"]["radius"], 6, "pill 用 §7.5 权威几何");
    let cues = r.result["cues"].as_array().unwrap();
    assert_eq!(cues[0]["start_ms"], 1000);
    assert_eq!(cues[0]["translated"], "你好");
    assert!(cues[2]["translated"].is_null(), "第 3 句降级只留原文");

    // 缺参数必须明确报错，不静默
    let bad = host_api::dispatch_shared(HostShell::LinuxQt6, "subtitle_query", &json!({})).unwrap();
    assert!(!bad.ok && bad.error.is_some());
}

#[test]
fn frontend_bundle_contains_bilingual_subtitle_view() {
    let html = read("src-tauri/assets/index.html");
    for needle in ["双语字幕", "subtitle_query", "AI 未译出", "仅原文"] {
        assert!(
            html.contains(needle),
            "bundle 缺少字幕视图关键内容: {needle}"
        );
    }
}
