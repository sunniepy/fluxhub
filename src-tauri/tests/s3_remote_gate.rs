//! S3 遥控器接入门禁。
//!
//! 遥控器"接进来了"要有三条可判定的事实，缺一条就等于没接：
//! ① **翻译在宿主**：前端只报按了哪个键，动作由宿主的键表算出——否则停用插件对按键无效；
//! ② **键表随启用集走**：停用遥控器 profile → 该键表消失；停用核心键表 → 遥控彻底失效，
//!    且必须给出原因（不能静默吞键）；
//! ③ **前端只有一个入口**：`installedRemote` 装监听、`input_key` 上报、OSD 回显，
//!    不另存一张私有键表（那是把真值复制一份，停用插件对它毫无影响）。
//!
//! 与 `s3_input_gate.rs` 的分工：那边测五层内部（手势/帧桶/evdev），这里测**接线**。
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

fn call(name: &str, args: serde_json::Value) -> serde_json::Value {
    let r = host_api::dispatch_shared(HostShell::LinuxWebKit, name, &args)
        .unwrap_or_else(|| panic!("{name} 不在共享命令表里"));
    assert!(r.ok, "{name} 失败：{:?}", r.error);
    r.result
}

#[test]
fn input_key_is_a_shared_command_on_all_three_shells() {
    // 三壳共用同一份命令表：任何一壳少了它，遥控在那一壳上就是哑的。
    let all = host_api::all_commands();
    for cmd in ["input_key", "input_commit", "input_state"] {
        assert!(all.contains(&cmd), "{cmd} 必须在共享命令表里");
    }
}

#[test]
fn remote_keys_are_translated_by_the_host_and_follow_the_enable_set() {
    // 一台机器一个进程：本测试独占库与注册表单例，串行跑完即可。
    let key = "FLUXHUB_DATA_DIR";
    let prev = std::env::var_os(key);
    let dir = std::env::temp_dir().join(format!("fluxhub-remote-gate-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::env::set_var(key, &dir);
    host_api::storage_shutdown();
    assert!(host_api::storage_init().is_ok());

    // ① 默认启用遥控器 profile：诊断里能看到它的键表。
    let s = call("input_state", json!({}));
    assert_eq!(s["keyboard"], true, "{s}");
    assert!(
        s["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["plugin"] == "com.acme.g23pro"),
        "遥控器 profile 必须来自已启用插件：{s}"
    );

    // ② 音量键 → volume_up；数字键累计后一次提交（不是两次动作）。
    let r = call("input_key", json!({"key":"AudioVolumeUp","state":"down"}));
    assert_eq!(r["actions"][0]["id"], "volume_up", "{r}");
    for k in ["1", "2"] {
        let r = call("input_key", json!({"key":k,"state":"down"}));
        assert_eq!(
            r["actions"][0]["id"], "x.fluxhub.player.channel_digit",
            "{r}"
        );
    }
    assert_eq!(call("input_commit", json!({}))["channel"], 12);

    // ③ 前端不能凭这条命令伪造动作：不认的键不产生动作。
    let r = call("input_key", json!({"key":"F13","state":"down"}));
    assert!(r["actions"].as_array().unwrap().is_empty(), "{r}");

    // ④ 停用遥控器 profile → 键表消失，但核心键表兜底仍在（不静默失灵）。
    call(
        "plugin_set_enabled",
        json!({"pluginId":"com.acme.g23pro","enabled":false}),
    );
    let s = call("input_state", json!({}));
    assert!(
        s["profiles"].as_array().unwrap().is_empty(),
        "停用后不该再有键表：{s}"
    );
    let r = call("input_key", json!({"key":"AudioVolumeMute","state":"down"}));
    assert_eq!(r["actions"][0]["id"], "x.fluxhub.player.volume_mute", "{r}");

    // ⑤ 停用核心键表 → 遥控映射一并失效，且必须说明原因。
    call(
        "plugin_set_enabled",
        json!({"pluginId":"com.fluxhub.core.keyboard","enabled":false}),
    );
    let r = call("input_key", json!({"key":"AudioVolumeUp","state":"down"}));
    assert!(r["actions"].as_array().unwrap().is_empty(), "{r}");
    assert!(
        r["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("核心键表已停用"),
        "失效必须给原因：{r}"
    );

    host_api::storage_shutdown();
    // 单例里还留着停用态：不丢会给同进程后续用例留下一份脏启用集。
    host_api::plugins_shutdown();
    match prev {
        Some(v) => std::env::set_var(key, v),
        None => std::env::remove_var(key),
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn frontend_has_one_remote_entry_and_no_private_key_table() {
    let remote = read("src/lib/stores/remote.ts");
    assert!(remote.contains("'input_key'"), "前端必须把按键上报给宿主");
    assert!(
        remote.contains("'input_commit'"),
        "数字键要靠宿主提交，前端不自己拼频道号"
    );
    assert!(
        remote.contains("installRemote"),
        "遥控监听必须有单一安装入口"
    );
    // 私有键表 = 把真值复制一份：停用插件对它无效。这里断言前端没有硬编码按键→动作。
    for hardcoded in [
        "'AudioVolumeUp': 'volume_up",
        "\"AudioVolumeUp\": \"volume_up\"",
    ] {
        assert!(
            !remote.contains(hardcoded),
            "前端不得自建键表（{hardcoded}）"
        );
    }

    // 频道号必须有真实落点：提交后交 channelSwitch，不得退回「仅回显」。
    let channel = read("src/lib/stores/channelSwitch.ts");
    let fold = read("src/lib/stores/channelFold.ts");
    assert!(
        remote.contains("switchToChannel"),
        "数字键提交必须落到 channelSwitch"
    );
    assert!(
        remote.contains("stepChannel"),
        "上一/下一个频道键必须走同一落点"
    );
    assert!(!remote.contains("尚未接入频道"), "频道号不得停在仅回显");
    assert!(!remote.contains("尚未接入频道切换"), "频道键不得停在仅回显");
    // 口径在 R80/R82 改过一次，这里的断言跟着换：频道号是**按台编号**（一台一号，
    // 空 id 或同 id 的多条线路折成一台），不再是「播放列表原始条目序号」——
    // 折叠之后条目序号会跳号（同台 3 条线占 3 个号），拿它当台号和 OSD 上的数字对不上。
    assert!(
        fold.contains("return foldChannels(items)[n - 1] ?? null;"),
        "频道号口径 = 按台编号（1 起，跨过同台备线）"
    );
    assert!(
        channel.contains("channelByNo(items, n)?.main ?? null"),
        "数字键选台必须走 channelByNo，拿到的是该台主线路"
    );
    assert!(
        channel.contains("const no = channelNoOf(items, item);"),
        "切台时台号必须由 channelNoOf 统一给出（不要在调用点另算一套）"
    );
    assert!(
        channel.contains("setPlayQueue(queueOf(items), no === null ? 0 : no - 1);"),
        "队列先换、再发 load：台号 1 起，队列下标 0 起"
    );
    assert!(
        channel.contains("action: 'load'"),
        "在播切台走 player_cmd load（原地切，不重挂播放页）"
    );
    assert!(
        channel.contains("'play_open'"),
        "未在播按默认播放形态 play_open 起播"
    );

    let app = read("src/App.svelte");
    assert!(
        app.contains("installRemote()"),
        "App 必须在挂载时装遥控监听"
    );
    // 允许带 prop（overPlayer：播放页把 OSD 收进底部控制条，避免被视频子窗口盖住）。
    assert!(
        app.contains("<RemoteOsd"),
        "遥控要有 OSD 回显（按了看不见就是没接）"
    );

    let settings = read("src/lib/components/SettingsView.svelte");
    assert!(
        settings.contains("queryRemoteState"),
        "设置页要把遥控事实显示出来（模式/键表/核心键表）"
    );

    // 键表必须来自已启用插件，而不是宿主里的另一份硬编码。
    let api = read("src-tauri/src/shell/host_api.rs");
    assert!(
        api.contains("reg.device_profiles()"),
        "input_key 的键表必须取自注册表的启用集"
    );
}

/// P0-6：语音键错误码是壳与前端共享的契约——任何一边改了码，另一边必须同步映射。
#[test]
fn voice_error_codes_match_between_shell_and_frontend() {
    let asr = read("windows-shell/src/asr.rs");
    let remote = read("src/lib/stores/remote.ts");
    for code in [
        "plugin-disabled",
        "no-engine",
        "no-ffmpeg",
        "mic-unavailable",
        "busy",
        "too-short",
        "unrecognized",
        "stale",
    ] {
        assert!(
            asr.contains(&format!("\"{code}\"")),
            "壳侧缺少语音错误码 {code}"
        );
        assert!(
            remote.contains(&format!("'{code}':")),
            "前端缺少语音错误码映射 {code}"
        );
    }
    // 错误串必须是结构化 `{code,message}`（旧壳纯文本由前端 parseVoiceError 兜底）。
    assert!(
        asr.contains("fn voice_error("),
        "壳侧错误必须走结构化 voice_error"
    );
    assert!(
        remote.contains("parseVoiceError"),
        "前端必须解析壳侧结构化错误"
    );
    // 结果码与 no-session 同形回包：前端靠 code 区分，不靠 reason 文案猜。
    assert!(
        asr.contains("fn voice_result_code("),
        "voice_stop 结果码必须由纯函数产出"
    );
    assert!(
        remote.contains("VOICE_ERR_TEXT"),
        "前端必须有错误码 → 人话映射表"
    );
}

/// P0-3/P0-7：手势判定单源在钩子（阈值 + `mode`/`heldMs` 随 Voice up 下发）；前端只消费 mode，不建第二份阈值表。
#[test]
fn voice_gesture_is_classified_in_hook_and_consumed_by_frontend() {
    let hook = read("windows-shell/src/remote_keys.rs");
    let remote = read("src/lib/stores/remote.ts");
    let asr = read("windows-shell/src/asr.rs");
    assert!(
        hook.contains("pub const VOICE_HOLD_MIN_MS"),
        "手势阈值必须单源在钩子"
    );
    assert!(
        hook.contains("classify_voice_gesture"),
        "钩子必须按按住时长判 hold/tap"
    );
    assert!(
        hook.contains("\"mode\"") && hook.contains("\"heldMs\""),
        "Voice up 必须带 mode/heldMs"
    );
    assert!(
        hook.contains("voice_gesture mode="),
        "P0-7：手势计时必须写日志供真机核对"
    );
    // 前端不得出现阈值常量或自行做时长比较。
    for banned in ["VOICE_HOLD_MIN_MS", "heldMs >=", "heldMs <"] {
        assert!(!remote.contains(banned), "前端不得自建手势阈值（{banned}）");
    }
    assert!(remote.contains("'tap'"), "前端必须消费 tap 模式");
    assert!(
        remote.contains("mode: 'tap'"),
        "tap 必须走 asr_voice_stop 的 mode=tap 自动收尾"
    );
    assert!(
        remote.contains("'voice.ended'"),
        "tap 自动收尾靠 voice.ended 取结果"
    );
    // 壳侧 tap VAD 参数与自动收尾入口单源。
    for token in [
        "VOICE_MAX_TAP_MS",
        "VOICE_TAP_SILENCE_MS",
        "VOICE_TAP_MIN_SPEECH_MS",
        "VOICE_TAP_IDLE_MS",
        "arm_voice_auto_end",
        "no_speech",
    ] {
        assert!(asr.contains(token), "壳侧缺少 tap 自动收尾要素 {token}");
    }
}

/// P0-4：钩子自愈契约——宽限可配（140–250 钳制）、非前台 `GetAsyncKeyState` 复位并补发 `Voice up`、
/// 钩子失败按 `HOOK_RETRY_MS` 由 100ms housekeeping 重试（运行中不卸载重装，避免漏 Win+H 首键）、
/// 自愈动作写日志；前端对 `Voice up` 的 `healed:true` 只消费既有字段。
#[test]
fn hook_self_heal_keeps_single_config_and_logs() {
    let hook = read("windows-shell/src/remote_keys.rs");
    let remote = read("src/lib/stores/remote.ts");
    for token in [
        "FLUXHUB_WIN_TAP_GRACE_MS",
        "parse_grace_ms",
        "win_tap_grace_ms",
        "GetAsyncKeyState",
        "heal_step",
        "VOICE_HEAL_MAX_HOLD_MS",
        "WIN_SWALLOW_MAX_MS",
        "WIN_REPLAY_MAX_MS",
        "PENDING_TAP_MAX_MS",
        "hook_heal voice_up",
        "InjectLwinUp",
        "InjectComboUp",
        "InjectWinTap",
        "UnhookWindowsHookEx",
        "SetTimer",
        "HOOK_HEAL_POLL_MS",
        "HOOK_RETRY_MS",
        "try_install_hook",
    ] {
        assert!(hook.contains(token), "钩子自愈缺少要素 {token}");
    }
    // 宽限只能从环境变量进钩子一处，前端不得再出现自己的宽限表。
    assert!(
        !remote.contains("FLUXHUB_WIN_TAP_GRACE_MS"),
        "前端不得复制钩子宽限配置"
    );
    // 自愈补发的 Voice up 与正常手势同形（mode/heldMs 单源在钩子），另带 healed 标记供日志/排查。
    assert!(
        hook.contains("\"healed\""),
        "自愈补发的 Voice up 必须带 healed 标记"
    );
    assert!(
        !remote.contains("'healed'") && !remote.contains("\"healed\""),
        "前端不依赖 healed 字段（与正常 Voice up 同一条消费路径）"
    );
}
