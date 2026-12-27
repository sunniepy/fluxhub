# 变更说明：OSD-1～3、OSD-5～8 落地（2026-12-20 12:41）

基线：**0.6.56**（批 2.5 已编码待发版）｜ **未升版本、未出包、未发版** ｜ 改动仅前端 4 文件，无新增宿主命令 / crate / mpv 参数。

对应设计：`docs/design-osd-2026-12-20.md`（§5 D9/D10、§6 落地顺序、§9 D11–D16）。用户指令：「可以，按 OSD-1～8 落地并跑全量验证」。

---

## 1. 逐项落地

| 项 | 决策 | 落点 |
|----|------|------|
| OSD-1 | D9 分级契约 + cap=8 有界队列 + 同 key 合并 + `osdStatus()` | `remote.ts`：`OsdLevel`/`Osd{level,key,sticky}`、`showOsdLevel`/`clearOsd`/`osdExpired`/`setOsdModalOpen`、`drain()` 按 critical→sticky→transient 出队；`showOsd(text, detail?, key?)` 旧签名兼容 |
| OSD-2 | D10 时长分档 / 52px 限高 / fade / ARIA | `RemoteOsd.svelte`：transient 2200ms、critical 4000ms、sticky 不设定时器（`osdExpired(seq)` 回 store 出队）；`max-height:52px` + 单行 ellipsis + `title`；`transition:fade` 且 `prefers-reduced-motion` 时 duration=0；`role`/`aria-live` 按 level |
| OSD-3 | `source:alert` 升 critical；三白名单 topic 有消费方 | `App.svelte`：`showOsdLevel(..., 'critical', 'source:alert')`，`notified` 零写入；`remote.ts::consumeLiveTopic` 映射 `live.error`(critical) / `asr.state`(sticky) / `mt.state`(sticky)，停止态调 `clearOsd`；旧 gen 仍由 `tauri.ts` 单源丢弃 |
| OSD-4 | 去 `emit_live_state` 的 `allow(dead_code)` | **按设计留给批 1 编排者**（本批不动 Rust 侧，避免无调用点产生 dead_code 警告） |
| OSD-5 | D11 三族空间契约 | `.osd` z-index 60→**19**（低于 `.vscrim:20` / `.vsheet:21`）；`.osd.over-player` 改 `position:absolute` 相对 `.banner-slot`；`.banner-slot` 加 `position:relative; min-height:52px`，banner 右侧留 336px；播放页 `<RemoteOsd overPlayer />` 放进该槽，App 改为 `{#if !player}<RemoteOsd />{/if}` |
| OSD-6 | D12 模态静默 + D13 双入口反馈统一 | `remote.ts::installModalObserver()`（MutationObserver 查 `[aria-modal="true"]`）→ `setOsdModalOpen` 入队不显示、关闭后按优先级出队；`feedback(action, ok, detail)` 单一映射，`PlayerView` 的 `send`/`onTrackSelect`/`toggleBilingual` 与 `remote.ts::apply` 共用，key=action 同 key 合并 |
| OSD-7 | D14 焦点边界 + D15 全屏/断点分档 | `onKey` 补 `isContentEditable` 让位（与 `remote.ts::isTyping` 对齐）；C 相对 banner-slot 定位，全屏 `player_area` 重报后自动适配；<767px OSD 宽度收窄到 `min(320px, 56vw)`；`--fs-ks` 三档由固定 52px 限高兜住 |
| OSD-8 | D16 溢出浮层互斥 | `openSheet('voice'|'asr')` 打开弹层时 `clearOsd('transient')`；`PlayerView` 注释钉死 `set_hit_regions applied:false` / `HitRegion.passthrough` 不作设计依据 |

另：遥控语音「正在聆听…」改 `sticky`（key=`voice`），松开显式 `clearOsd('voice')`；内部 `show()` 全部显式给语义 key（volume / channel / voice / remote:key / player / action / menu / home），避免不同文案互相合并或覆盖。

## 2. 验证结果（全量）

| 项目 | 结果 |
|------|------|
| `npm run check`（tsc + vite build） | 通过，**191 modules**，0 类型错误 |
| `npm run probe:win` | **102 passed / 0 failed** |
| `npm run probe:playlist` | **ALL PASS** |
| windows-shell 单测（GNU 工具链） | **121 passed / 0 failed / 5 ignored**，无编译警告 |
| `s3_remote_gate`（`--no-default-features` + GNU） | **3/3**（`frontend_has_one_remote_entry_and_no_private_key_table` 仍通过，`<RemoteOsd` 断言成立） |
| 真实 store 语义机检 | **13 passed / 0 failed**：把第十轮 12s/20 事件喂给打包后的 `remote.ts`，critical 被低优先级覆盖 0、状态被覆盖 0、critical 可见 9600ms、新槽 5、队列 cap=8、合并 3 次、模态静默与优先级出队、feedback 同 key 合并、旧 seq 不误关、D16 清理 |
| CSS/契约静态机检 | **18 passed / 0 failed**：z 19<20<21、banner-slot 相对定位 + 52px、C 绝对定位、52px 限高/单行截断、移动端分档、挂载点、fade/ARIA、feedback/passthrough/focus 边界、白名单消费 |
| 乱码 / 模板占位符扫描 | 改动文件 0 命中；`App.svelte` 4 处命中均为合法 Svelte 表达式（`META[view]` / `THEME_NAMES[$theme]`） |

机检脚本（临时目录，不入库）：`.workbuddy/tmp/osd-check/osd_verify.mjs`、`osd_static_check.py`、`remote.ts` 替身与 esbuild 产物 `remote.mjs`。

## 3. 取舍与残留

- **OSD-4 未做**：设计本身写「批 1 编排者接入时去掉 `emit_live_state` 的 `allow(dead_code)`」；本批只钉死前端消费契约，机检用注入事件验证，不依赖真机状态源。
- **模态渐隐 120ms**：`setOsdModalOpen(true)` 立即把 store 置空（DOM 无新 OSD），Svelte `transition:fade` 的 outro 期间旧节点仍在但 `z=19` 已在遮罩之下，不倒挂；`prefers-reduced-motion` 下 duration=0。
- **banner 与 OSD 水平分工**：桌面 banner `margin-right:336px`，<767px 由既有 `@media` 覆盖回 `8px 10px` 且 OSD 收窄；真机 `getBoundingClientRect()` 与三档 `--fs-ks` 渲染复核留到发版验收（第十轮/十一轮量化均为离线模拟）。
- **队列取舍未变**：critical 4s 内的 transient 入队、出队时过期即弃（机检 `expired=5`）；关键提示优先，音量真值仍在 `player:state`。
- 缓存落盘、`temperature=0`、在线真实 Key、`translation_route` 前端入口、批 1 `live_bilingual.rs`、C4 `asr_stream`、批 5 `tts_queue` 均不在本批范围。

## 4. 文档同步

- `docs/design-osd-2026-12-20.md`：283 行，文档头状态改为「OSD-1～3、5～8 已编码」，§6 加落地状态段，§8 风险第 5 条更新。
- `docs/bilingual-scenario-design-2026-12-19.md`：1089 行，文档头、§11、§12 12:41 行同步。
- 记忆 `.workbuddy/memory/2026-12-20.md` 同步。
