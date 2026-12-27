# FluxHub 0.6.56 变更说明（2026-12-20）

> 类型：批 2 双通道调度层落地（功能新增）｜基于 0.6.55；无接口破坏，原有翻译路径与命令行为不变。
> 对应设计：`docs/bilingual-scenario-design-2026-12-19.md` §9.2 / §9.3、§7.16 原型 T1–T13、§7.17 F7/F8 落地要求。

## 改动

| 文件 | 改动 |
|------|------|
| `windows-shell/src/backend_router.rs`（新增，约 950 行） | `Scene`/`Choice`/`Backend` trait/`HttpBackend`/`Router<B>`/`RouteRequest`/`RouteOutcome`；共享 LRU 缓存（默认 2048 条）、场景路由、force 不回退、仅超时重试（movie 才重试 1 次）、连接层立即熔断（冷却 15s）、429/5xx 三连熔断（冷却 30s + 半开）、代次隔离（在途响应丢弃且不写缓存）、空项保留、双失败 degraded；`scene_timeout`（本地 6s / 直播在线 1.4s / 电影在线 8s）、`cache_key`（复用 `asr::norm_for_cache`，含 backend 名 + provider/model/endpoint）、`probe_health_once`/`spawn_health_probe`、`prod()` 静态实例、`translate_route`；17 个常规单测 + 1 个真机 ignored 自检。 |
| `windows-shell/src/main.rs` | `mod backend_router`；setup 里启动 5s 后台 `/health` 探活（`app.manage` 持有句柄，退出即停）；新增 `translation_route` / `translation_status` / `translation_cache_clear` / `translation_breaker_reset` 四条宿主命令。 |
| `windows-shell/src/asr.rs` | `norm_for_cache` 由私有改为 `pub(crate)`，供调度层复用同一把归一化尺（无语义变化）。 |
| `docs/bilingual-scenario-design-2026-12-19.md` | §5 批 2 标已落地 + 落地注记、§6 F8 标已解除/已消费、§9.3 前置约束更新、§11 新增已编码条目与未编码清单、§12 修订记录、文档头状态/版本同步。 |

## 规则落地对照（原型 → Rust）

| 原型用例 | 规则 | Rust 侧 |
|----------|------|---------|
| T1/T2/T3 | 直播本地、电影在线、同句缓存 0 推理 | `route_batch` 候选顺序 + 共享缓存池优先 |
| T4 | 换 model/后端不串译文 | `cache_key` 含 backend 名 + provider/model/endpoint |
| T5/T9/T10 | 5xx 立即换通道、超时 movie 才重试一次、直播首次超时即切 | `fail_kind` + `allow_retry` |
| T6 | 429 三连熔断、冷却后半开 | `FAIL_THRESHOLD=3` / `COUNT_COOLDOWN=30s` / `half_open_tried` |
| T7 | 连接被拒 ~2.0s → 立即熔断、不重试 | `FailKind::Connect` → `CONNECT_COOLDOWN=15s`；`spawn_health_probe` 提前开熔断 |
| T8/T13 | 双失败保留原文、force 不回退 | `degraded` 默认原文；`Choice::Local/Online` 单候选 |
| T11 | 换台在途丢弃且不写缓存 | `cache_insert_if_gen` 与开工检查共同校验 |
| T12 | 空项保留、不占缓存 | `pending` 过滤 `trim().is_empty()` |

## 验证

- GNU 工具链 `cargo test --bin fluxhub --offline`：**109 passed / 0 failed / 5 ignored**（0.6.55 为 92/0/4；新增 17 个常规单测）。
- 真机 ignored 全过（临时启动本机 Hy-MT3 `llama-server 127.0.0.1:8080`）：新增 `backend_router_real_dual_channel`（真实 WinHTTP + 真实模型 + 本地 mock 注入 200/500/429：直播本地、二次缓存、电影在线、500 回落、429 三连熔断，5 项断言 + 调用计数全过），原有 4 个 ignored 未受影响。
- `npm run check`（tsc + vite build）通过；`probe:win` **102/0**；`probe:playlist` ALL PASS；`cargo test` 无编译警告。
- 发布：`release.ps1 -Bump patch -SkipInstall` → `FluxHub_0.6.56_x64_en-US.msi`（94.85 MiB / 99,459,072 B，SHA-256 `1E78F2B6…68A`）；`user-install.ps1 -Msi` 覆盖 0.6.55 → 0.6.56 全项 PASS（exe SHA `CEC861F6…`），安装版 exe 文件版本 0.6.56。
- 环境：临时 llama-server 已停、8080/8090 无监听、无残留进程、显存 338 MiB。

## 使用方式（宿主命令，前端入口待批 1）

```
host_command('translation_route', {
  texts: ["Good morning, everyone."],  // 或 text: "..."
  from: "en", to: "zh", scene: "live|movie", backend: "auto|local|online", gen: 0
})
→ { texts, backend, cached, degraded, discarded, attempts, gen, scene, choice, time }
```

`translation_status` 返回缓存条数、代次与各后端熔断状态；`bumpGen: true` 可模拟换台；`translation_cache_clear` / `translation_breaker_reset` 用于运维复位。

## 未完成

- 业务层尚未切到 `backend_router`（`bilingual.rs` 仍走 `translate_batch_auto`）；按设计由批 1 `live_bilingual.rs` 双轨接入，避免改动现有播放字幕状态机。
- C4 流式切窗（`asr_stream` 路线 A + mask-k）、批 1 直播双轨、批 5 声音翻译（定稿才 TTS + ducking）、`translation_route` 前端界面。
- 译文缓存仍为进程内 LRU（无落盘），转写缓存（O5 音频 hash）未做；`temperature=0` 流式重译、在线免费模型真实 Key 实测。
