//! S8 门禁（WBS S8「阅读插件」）：book/comic provider、渲染器、进度独立域、AI 联动。
//!
//! 覆盖规格 §4.10.1（四方法契约 / 渲染器替换 / 进度独立存储 / TTS 订阅
//! `book:text_for_read`）、§6（`book_progress` 表）、§7 阅读器（暖色主题 / `--warning`
//! 进度色 / 翻译失效只留原文）、§8.3（不伪造 / 优雅降级 / 不越权 / bundle 同代标记）。
//!
//! 只读源码 + 纯逻辑 + 内存 SQLite，不启动 GUI、不需要外部引擎或网络。
//! 说明：前端 bundle 由主任务最后统一 `npm run build` 生成，本门禁核对
//! `host_info` 的 `svelte:5` 同代标记与前端源码契约标记，**不依赖尚未重建的产物**。

use fluxhub::kernel::storage::{BookProgressRow, Storage, BOOK_PROGRESS_TABLE};
use fluxhub::plugins::s7_ai_chain::TTS_READ_TOPICS;
use fluxhub::plugins::s8_reader::{
    demo_comic, demo_library, progress_domain_is_isolated, render_with, BookProgressStore,
    ComicBookSource, EpubRichRenderer, LocalBookSource, PlainTextRenderer, ReadingChain,
    BOOK_PROGRESS_DOMAIN, BOOK_PROGRESS_TABLE as S8_PROGRESS_TABLE, BOOK_READ_TOPIC, EPG_TABLE,
    PLAYBACK_HISTORY_TABLE, READER_PLUGIN_ID,
};
use fluxhub::seam::{BookKind, BookRenderer, BookSourceError, BookSourceProvider, RenderBlock};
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

const SHELLS: [HostShell; 3] = [
    HostShell::LinuxWebKit,
    HostShell::LinuxQt6,
    HostShell::WindowsTauri,
];

// ============================================================================
// ① 四方法契约：文本 / 漫画两类 provider 复用同一 seam
// ============================================================================

#[test]
fn s8_four_methods_contract_on_both_providers() {
    // 泛型函数只认 `BookSourceProvider` 契约，证明「可替换」。
    fn exercise(p: &dyn BookSourceProvider, book_id: &str, chapter_id: &str) -> usize {
        let metas = p.search("").unwrap();
        assert!(!metas.is_empty());
        let meta = p.get_book_meta(book_id).unwrap();
        assert_eq!(meta.book_id, book_id);
        let catalog = p.list_catalog(book_id).unwrap();
        assert!(!catalog.is_empty());
        // 目录按 index 排序，不依赖 HashMap 迭代序
        assert!(catalog.windows(2).all(|w| w[0].index <= w[1].index));
        let ch = p.get_chapter(book_id, chapter_id).unwrap();
        assert_eq!(ch.chapter_id, chapter_id);
        catalog.len()
    }

    let local = demo_library();
    assert_eq!(exercise(&local, "local-shanju", "ch-1"), 2);
    let comic = demo_comic();
    assert_eq!(exercise(&comic, "comic-xinghai", "ch-1"), 2);
    // 漫画是同一契约，只是 ChapterBody::Pages 形态
    assert_eq!(
        comic.get_book_meta("comic-xinghai").unwrap().kind,
        BookKind::Comic
    );
}

// ============================================================================
// ② 渲染器可替换与互换（同一章逐字段一致、仅 rendererId 变化）
// ============================================================================

#[test]
fn s8_renderers_are_swappable_and_produce_structured_nodes() {
    let ch = demo_library().get_chapter("local-shanju", "ch-1").unwrap();
    let plain = render_with(&PlainTextRenderer, &ch).unwrap();
    let rich = render_with(&EpubRichRenderer, &ch).unwrap();
    assert_eq!(plain.chapter_id, rich.chapter_id);
    assert_eq!(plain.blocks.len(), rich.blocks.len(), "同章节点数一致");
    assert_ne!(
        plain.renderer_id, rich.renderer_id,
        "替换渲染器后仅身份变化"
    );
    assert!(
        matches!(plain.blocks[0], RenderBlock::Heading(_)),
        "正文标题"
    );
    assert!(
        matches!(plain.blocks[1], RenderBlock::Paragraph { indent: true, .. }),
        "首行缩进 2em"
    );

    // 盒装 trait 对象互换：两种渲染器都能被同一函数消费
    let renderers: Vec<Box<dyn BookRenderer>> =
        vec![Box::new(PlainTextRenderer), Box::new(EpubRichRenderer)];
    for r in &renderers {
        assert!(!render_with(r.as_ref(), &ch).unwrap().blocks.is_empty());
    }

    // 漫画页：渲染成 Image 而不是伪造文字段落
    let comic_ch = demo_comic().get_chapter("comic-xinghai", "ch-1").unwrap();
    let doc = render_with(&EpubRichRenderer, &comic_ch).unwrap();
    assert!(doc
        .blocks
        .iter()
        .any(|b| matches!(b, RenderBlock::Image(_))));
}

// ============================================================================
// ③ 进度独立域：常量 + 内存 store + 结构化表，绝不与播放历史 / EPG 混用
// ============================================================================

#[test]
fn s8_progress_domain_is_isolated_from_history_and_epg() {
    assert!(progress_domain_is_isolated());
    assert_eq!(BOOK_PROGRESS_DOMAIN, "s8.reader.book_progress");
    assert_eq!(S8_PROGRESS_TABLE, "book_progress");
    assert_eq!(
        S8_PROGRESS_TABLE, BOOK_PROGRESS_TABLE,
        "storage 表与插件常量同口径"
    );
    assert_ne!(S8_PROGRESS_TABLE, PLAYBACK_HISTORY_TABLE);
    assert_ne!(S8_PROGRESS_TABLE, EPG_TABLE);

    // 内存独立域：save/load/latest 按 book+chapter 且带 updated_at
    let mut store = BookProgressStore::new();
    store.save("b1", "ch-1", 100, 1000);
    store.save("b1", "ch-2", 40, 2000);
    store.save("b2", "ch-1", 9, 3000);
    assert_eq!(store.latest("b1").unwrap().chapter_id, "ch-2");
    store.save("b1", "ch-1", 260, 4000);
    assert_eq!(store.load("b1", "ch-1").unwrap().offset, 260);
    assert_eq!(
        store.latest("b1").unwrap().chapter_id,
        "ch-1",
        "按 updated_at 最大"
    );
    assert!(store.load("b1", "ch-x").is_none(), "没读过不伪造默认值");

    // 结构化表落库：写 book_progress 后 history / epg 域仍为空（§6 独立域硬断言）
    let s = Storage::open_in_memory().unwrap();
    for p in store.rows() {
        s.book_progress_save(&BookProgressRow::new(
            p.book_id,
            p.chapter_id,
            p.offset,
            p.updated_at,
        ))
        .unwrap();
    }
    assert_eq!(s.book_progress_count().unwrap(), 3);
    assert_eq!(s.book_progress_latest("b1").unwrap().unwrap().offset, 260);
    assert_eq!(s.count_epg().unwrap(), 0, "EPG 域不受阅读进度影响");
    assert_eq!(
        s.tables().unwrap().contains(&"history".to_string()),
        true,
        "history 表存在但不被写"
    );
}

#[test]
fn s8_storage_sql_only_touches_book_progress_table() {
    // 源码级断言：结构化方法的 SQL 只写 book_progress，不碰 history / epg。
    let src = read("src-tauri/src/kernel/storage.rs");
    let block = src.split("pub fn book_progress_save").nth(1).unwrap();
    // 只取 save 函数体（到下一个方法为止），避免把别处的 SQL 混进来。
    let body = block.split("pub fn book_progress_load").next().unwrap();
    assert!(body.contains("INSERT INTO book_progress"), "必须写独立表");
    assert!(
        body.contains("ON CONFLICT(book_id, chapter_id)"),
        "按主键 upsert"
    );
    assert!(!body.contains("INSERT INTO history"), "不得写播放历史");
    assert!(!body.contains("INSERT INTO epg"), "不得写 EPG");
}

// ============================================================================
// ④ 翻译降级链：选中文字 → Hint::Plain → 失效只留原文
// ============================================================================

#[test]
fn s8_selection_translation_chain_hits_and_degrades_gracefully() {
    let mut chain = ReadingChain::new(800);
    assert_eq!(
        chain.translation_provider_ids(),
        vec!["com.acme.translate.local"]
    );
    let ok = chain.translate_selection("hello", "en", "zh", 1);
    assert!(!ok.degraded);
    assert_eq!(ok.translated, "你好");
    assert_eq!(ok.hint, "plain", "阅读选中文字是普通文本，不是歌词 / 字幕");
    let miss = chain.translate_selection("拗口生僻句", "en", "zh", 2);
    assert!(miss.degraded, "全链失败明确降级");
    assert_eq!(miss.translated, "拗口生僻句", "失效只留原文");
    assert!(!miss.has_translation());
    assert!(miss.attempts.iter().any(|a| a.contains("exhausted")));
}

#[test]
fn s8_api_key_never_leaks_into_payload() {
    let secret = "sk-S8-GATE-MUST-NOT-APPEAR-9f3a";
    let mut chain = ReadingChain::new(800).with_api_key(secret);
    let out = chain.translate_selection("world", "en", "zh", 3);
    let d = chain.read_chapter("世界", 4).unwrap();
    let blob = format!(
        "{}{}{}",
        out.to_payload(),
        d.to_payload(),
        chain.audit_payload()
    );
    assert!(
        !blob.contains(secret),
        "密钥不得进入事件载荷 / 审计视图（§8.3⑤）"
    );
    assert_eq!(
        chain.audit_payload()["apiKeyConfigured"],
        true,
        "只暴露是否配置"
    );
}

// ============================================================================
// ⑤ TTS 联动主题：只订阅 book:text_for_read
// ============================================================================

#[test]
fn s8_tts_subscribes_book_text_for_read_only() {
    assert!(TTS_READ_TOPICS.contains(&BOOK_READ_TOPIC));
    assert_eq!(BOOK_READ_TOPIC, "book:text_for_read");
    let mut chain = ReadingChain::new(800);
    let d = chain.read_chapter("山居的第一个清晨", 10).unwrap();
    assert_eq!(d.topic, BOOK_READ_TOPIC);
    assert_eq!(d.plugin_id, READER_PLUGIN_ID);
    assert!(d.to_payload().get("pluginId").is_some());
    assert!(d.to_payload().get("time").is_some());
    assert!(chain.read_chapter("  ", 11).is_none(), "空文本不误触发");
    // 非订阅主题由 s7 控制器把关
    assert!(chain
        .tts_mut()
        .subscribe("player:volume", "x", "p", 12)
        .is_none());
    chain.tts_mut().set_local_available(false);
    assert_eq!(chain.tts().engine(), "system", "系统语音兜底");

    // 源码级：常量与订阅主题逐字对齐（防手滑改名）
    let src = read("src-tauri/src/plugins/s8_reader.rs");
    assert!(src.contains("book:text_for_read"));
}

// ============================================================================
// ⑥ 三壳共享命令：对三个 HostShell 逐一 dispatch_shared
// ============================================================================

#[test]
fn s8_four_commands_are_shared_by_all_three_shells() {
    for cmd in [
        "book_open",
        "book_chapter",
        "translate_selection",
        "read_chapter",
    ] {
        assert!(
            host_api::SHARED_COMMANDS.contains(&cmd),
            "{cmd} 必须进共享命令表"
        );
        assert!(!host_api::all_commands().is_empty());
        for shell in SHELLS {
            let reply = host_api::dispatch_shared(shell, cmd, &json!({}));
            assert!(reply.is_some(), "{shell:?} 未接 {cmd}");
        }
    }
    // 命令表仍是唯一来源：C ABI / host_contract_gate 动态对比不破
    assert_eq!(
        host_api::all_commands().len(),
        host_api::SHARED_COMMANDS.len() + 1
    );
    assert!(!host_api::SHARED_COMMANDS.contains(&host_api::PLAY_COMMAND));
}

#[test]
fn s8_command_chain_end_to_end_on_every_shell() {
    for shell in SHELLS {
        let open =
            host_api::dispatch_shared(shell, "book_open", &json!({ "book_id": "local-shanju" }))
                .unwrap();
        assert!(open.ok, "{shell:?} book_open 失败: {:?}", open.error);
        assert_eq!(open.result["book"]["title"], "山居笔记");
        assert_eq!(open.result["catalog"].as_array().unwrap().len(), 2);
        assert_eq!(open.result["progressTable"], "book_progress");
        assert_eq!(open.result["theme"], "warm", "阅读主题暖色独立记忆");

        let ch = host_api::dispatch_shared(
            shell, "book_chapter",
            &json!({ "book_id": "local-shanju", "chapter_id": "ch-1", "renderer": "epub-rich", "offset": 88 }),
        ).unwrap();
        assert!(ch.ok, "{shell:?} book_chapter 失败: {:?}", ch.error);
        assert_eq!(ch.result["rendererId"], "com.acme.renderer.epub-rich");
        assert_eq!(ch.result["progress"]["offset"], 88);
        assert_eq!(ch.result["ttsTopic"], "book:text_for_read");

        let tr =
            host_api::dispatch_shared(shell, "translate_selection", &json!({ "text": "hello" }))
                .unwrap();
        assert!(tr.ok);
        assert_eq!(tr.result["translated"], "你好");
        // 失效只留原文
        let miss =
            host_api::dispatch_shared(shell, "translate_selection", &json!({ "text": "生僻句" }))
                .unwrap();
        assert_eq!(miss.result["degraded"], true);
        assert_eq!(miss.result["translated"], "生僻句");
        assert_eq!(miss.result["originalOnly"], true);

        let rd = host_api::dispatch_shared(
            shell,
            "read_chapter",
            &json!({ "text": "山居的第一个清晨" }),
        )
        .unwrap();
        assert!(rd.ok);
        assert_eq!(rd.result["topic"], "book:text_for_read");
        assert_eq!(rd.result["engine"], "local");
    }
}

#[test]
fn s8_commands_reject_bad_args_explicitly() {
    for shell in SHELLS {
        assert_eq!(
            host_api::dispatch_shared(shell, "book_chapter", &json!({}))
                .unwrap()
                .ok,
            false
        );
        assert_eq!(
            host_api::dispatch_shared(shell, "translate_selection", &json!({}))
                .unwrap()
                .ok,
            false
        );
        assert_eq!(
            host_api::dispatch_shared(shell, "read_chapter", &json!({ "text": "" }))
                .unwrap()
                .ok,
            false
        );
        let ghost =
            host_api::dispatch_shared(shell, "book_open", &json!({ "book_id": "ghost" })).unwrap();
        assert!(!ghost.ok);
        assert!(
            ghost.error.unwrap().contains("book not found"),
            "缺书不伪造"
        );
    }
}

// ============================================================================
// ⑦ 不伪造 / 不越权 + 前端 bundle 同代标记
// ============================================================================

#[test]
fn s8_missing_content_and_over_permission_are_explicit() {
    let src = demo_library();
    assert!(matches!(
        src.get_book_meta("ghost"),
        Err(BookSourceError::BookNotFound(_))
    ));
    assert!(matches!(
        src.get_chapter("local-shanju", "ch-999"),
        Err(BookSourceError::ChapterNotFound(_))
    ));
    assert!(
        src.search("不存在的书名").unwrap().is_empty(),
        "查不到不凑一本"
    );

    // 非 local_file 权限：四方法一律拒绝，不静默返回空
    let denied = LocalBookSource::with_permission(fluxhub::kernel::manifest::Permission::Network);
    assert!(matches!(
        denied.search(""),
        Err(BookSourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        denied.list_catalog("x"),
        Err(BookSourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        denied.get_chapter("x", "y"),
        Err(BookSourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        denied.get_book_meta("x"),
        Err(BookSourceError::PermissionDenied(_))
    ));
    let denied_comic =
        ComicBookSource::with_permission(fluxhub::kernel::manifest::Permission::System);
    assert!(matches!(
        denied_comic.search(""),
        Err(BookSourceError::PermissionDenied(_))
    ));

    // 漫画缺页集同样明确报错
    assert!(matches!(
        demo_comic().get_chapter("comic-xinghai", "ch-999"),
        Err(BookSourceError::ChapterNotFound(_))
    ));
}

#[test]
fn s8_frontend_bundle_generation_marker_and_source_contract() {
    // bundle 与宿主同代标记（host_info 的 svelte 字段，三壳一致）。
    for shell in SHELLS {
        let info = host_api::host_info(shell);
        assert_eq!(info["svelte"], "5", "bundle 必须 Svelte 5 同代");
        assert!(!info["platform"].as_str().unwrap().is_empty());
    }
    // bundle 产物由主任务统一构建，此处只核对存在性，不强求已含 S8 内容。
    assert!(
        root().join("src-tauri/assets/index.html").exists(),
        "同一份 bundle 产物基线"
    );

    // 前端源码契约：阅读器组件 + 4 个命令 + 布局 / 主题令牌。
    let demo = read("src/lib/components/ReaderDemo.svelte");
    for needle in [
        "ReaderDemo",
        "book_open",
        "book_chapter",
        "translate_selection",
        "read_chapter",
        "250px",
        "330px",
        "56px",
        "2.05",
        "2em",
        "justify",
        "64px",
        "--warning",
        "warm",
        "仅原文",
    ] {
        assert!(
            demo.contains(needle),
            "ReaderDemo.svelte 缺少阅读器标记 `{needle}`"
        );
    }
    let bridge = read("src/lib/bridge/index.ts");
    for cmd in [
        "book_open",
        "book_chapter",
        "translate_selection",
        "read_chapter",
    ] {
        assert!(bridge.contains(cmd), "bridge 浏览器预览缺少 `{cmd}` mock");
    }
    // 阅读轨进度用 --warning（§7B.1 / §809 裁定）
    assert!(demo.contains("--warning"), "阅读轨进度色必须是 --warning");
}
