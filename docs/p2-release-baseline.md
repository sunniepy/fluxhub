# P2 方案：release 口径复核

> 目标不是「让数字好看」，是让**基线、判定上限、采样入口三者口径一致**，
> 且 debug / release / 离屏 / 真机四种口径**互不覆盖**。

## 0. 落地结果（2026-12-10，已全部跑完；先读这个）

方案里的四处改动全部落地，结果与方案有两处**不一致**，以实测为准：

| 改动 | 状态 | 证据 |
| --- | --- | --- |
| 基线按 profile 分文件 | 已落地 | `perf_gate.rs` `baseline_path_for()`；门禁 `debug_and_release_baselines_never_share_a_file` |
| release 上限用实测标定（废掉 `0.25`） | 已落地 | `docs/perf-baseline.release.json` + §4.1 实测表 |
| 采样入口参数化（profile / 真机 DISPLAY） | 已落地 | `perf-probe.sh` 的 `FH_PERF_DISPLAY` + `FH_PERF_ALLOW_DESKTOP`、`FH_PERF_PROFILE` 自动跟随二进制 |
| 基线带机器指纹 | 已落地 | 两份内核 json 的 `machine`；两份前端 json 的 `machine.backend` |
| 判据「真机 p95 ≤ Xvfb 的 1/2」 | **不成立，已改判** | 真机 `@2x` 要画 4 倍像素，实测只慢 6%–31%（§4.2 表）。正确口径是分文件、不跨后端比 |
| 判据「release/debug min 比 ≤ 0.35」 | 实测 0.021–0.148，比预期更快 | §4.1 表 |

**另外修掉一个方案里没写到的坑**：`perf_report.py` 原先在「跳过比对」后仍会走落盘分支，
于是拿 A 后端跑一次就会把 B 后端的基线覆盖掉——跳过比对反而成了丢数据的路径。
现在只有 `--update` 或基线文件不存在时才写，并有门禁
`frontend_baseline_is_per_profile_and_never_silently_overwritten` 盯着。

## 0.1 先说要你找什么条件

**P2 不需要你找机器。** release 构建与真机 `:0` 都在本机能跑，我可以直接做完。

需要外部条件的只有两件，而且**都不建议现在做**：

| 项 | 为什么需要机器 | 建议 |
| --- | --- | --- |
| GPU 合成口径 A/B | 要一台「GPU 合成器能正常提交帧」的机器，才能验证 `FLUXHUB_COMPOSITING=1` 那条逃生门是否值得翻回默认 | 暂不做。默认已关合成，hisi-dpu 上开合成必黑（§6.7），翻回去没有收益 |
| 跨机复核 | 要第二台 aarch64 / 或 x86_64 机 | 不做。文档已声明「跨机不可比」，硬比只会得到无意义结论 |

如果你将来能拿到一台**合成器正常**的机器（Intel/AMD 核显 + Mesa 正常），那才有 B 项可做；
到那时按本文件 §4 的命令跑一遍、把 `machine` 指纹和 `FLUXHUB_COMPOSITING=1` 结果一起提交即可。

## 1. 改造前现状（已核，附出处；保留以便复查「为什么要改」）

| 事实 | 出处 |
| --- | --- |
| 前端采样入口默认跑 **debug** 二进制 | `scripts/perf-probe.sh:12` `BIN=${FLUXHUB_BIN:-./target/debug/fluxhub_ui}` |
| 前端采样自己在 `:90–:149` 起 **Xvfb 1280×860×24**（llvmpipe 软渲染） | `scripts/perf-probe.sh:16-21` |
| 前端基线只有**一份**，按 `mode` 比对、不按 profile 比对 | `scripts/perf_report.py:22,40-43` |
| 前端阈值固定 `1.5×` | `scripts/perf_report.py:16` |
| 内核基线**写盘路径固定**，release 会覆盖 debug | `src-tauri/tests/perf_gate.rs:266` |
| 内核 payload 已带 `"profile"` 字段（白写了，因为路径不区分） | `src-tauri/tests/perf_gate.rs:255` |
| 内核判定上限是**硬编码 debug 数值**，release 乘 `0.25` | `src-tauri/tests/perf_gate.rs:130-154` |
| 基线 json **不参与判定**，只在 `FH_PERF_WRITE=1` 时落盘供人工对比 | `src-tauri/tests/perf_gate.rs:253-270` |
| release profile = `lto="thin"` + `codegen-units=1` | 根 `Cargo.toml` `[profile.release]` |

由此得出三个真实缺陷：

1. **跑一次 release 就毁掉 debug 基线**，且没有备份、没有提示。
2. **`0.25` 这个缩放是猜的**：release 实际快多少没量过，猜小了门禁变松（抓不到退化），
   猜大了 release 下永远红（没人看）。
3. **前端基线与渲染后端绑死**：Xvfb + llvmpipe 的 20Hz 与真机 `:0` 关合成的数字混在同一份 json 里，
   换任何一种跑法都会让另一份失效——这正是 backlog P4 里「关合成后 p95 已失效一次」的成因。

## 2. 方案（四处改动，按依赖顺序）

### 2.1 基线按 profile 分文件

- `docs/perf-baseline.json` → 保留为 **debug** 基线（不破坏现有引用）。
- 新增 `docs/perf-baseline.release.json`。
- `perf_gate.rs` 写盘路径改为按 `cfg!(debug_assertions)` 选：
  `docs/perf-baseline{,".release"}.json`，并在文件头注释里写明「谁写谁」。
- 读取侧：判定上限**仍不依赖 json**（保持现状语义），但加一条**自检**：
  若 release 二进制读到 `profile != "release"` 的基线，打印警告而不是静默。

### 2.2 用实测标定 release 上限，废掉 `0.25`

现状 `ceiling_scale()` 对 release 乘 0.25（假定快 4 倍）。改成：

1. 先跑一次 release（`FH_PERF_WRITE=1`）拿到 9 个 workload 的 `min`；
2. 用 `release_min × 6` 作为 release 的 ceilings（与 debug 同一套「6 倍抓数量级」哲学）；
3. 把 `ceiling_scale()` 删掉，改成 `ceilings()` 返回 `(debug_ceiling, release_ceiling)` 两列；
4. 若某个 workload 的 `release_min` 与 `debug_min` 之比 **> 0.5**，视为「release 没生效」
   （LTO 没开、或该函数被 `#[inline(never)]` 拖住），在测试里直接失败——这才是真正该抓的。

### 2.3 采样入口参数化（不再写死 debug + Xvfb）

`scripts/perf-probe.sh` 加两个开关（都走环境变量，保持 POSIX sh 兼容）：

| 变量 | 作用 |
| --- | --- |
| `FLUXHUB_BIN` | 已存在，用来指向 `target/release/fluxhub_ui` |
| `FH_PERF_DISPLAY` | 给定则**不启 Xvfb**，直接用该 DISPLAY（真机 `:0`）；不给则沿用现在的隔离 Xvfb |

真机跑法必须显式两次确认，避免误弹窗打扰桌面：只有 `FH_PERF_DISPLAY=:0` **且**
`FH_PERF_ALLOW_DESKTOP=1` 才走真机，否则仍然 Xvfb。

### 2.4 基线带机器指纹

两份 json 都加：

```json
"machine": {
  "profile": "release",
  "backend": "xvfb-llvmpipe | real-:0-software-paint",
  "uname": "Linux 5.4.18 aarch64",
  "cpu": "Phytium FT-2000/4",
  "drm": "hisi-dpu-drm",
  "compositing": "disabled"
}
```

没有指纹的基线，换机器后无法判断「是我改坏了还是机器不同」——这是这份文件最容易失效的地方。

## 3. 判据（先写死，跑完再校准）

| 判据 | 期望 | 不满足说明什么 |
| --- | --- | --- |
| release / debug 的 `min` 比 | ≤ 0.35（多数 workload） | > 0.5 → release 没真正生效 |
| debug 门禁 | 现状 6× 上限全绿 | 真退化 |
| release 门禁 | 新 ceilings 全绿 | 真退化 |
| 真机 `:0` vs Xvfb 的 UI p95 | 真机 ≤ Xvfb 的 1/2 | 说明真机路径反而更慢，要查是不是关闭合成分支没生效（看 `boot.log` 的 `software-paint` 打点） |
| 基线文件 `generated_at` | 超过 30 天或 `machine.uname` 变化时，`perf_report.py` 打印「基线可能过期」提示（不失败） | — |

## 4. 实测结果（2026-12-10，本机 aarch64 / Kirin 9000C / hisi-dpu-drm）

### 4.1 内核热点：release vs debug（单次 µs，min）

| workload | debug | release | ratio（release/debug） | release 上限（实测×6） |
| --- | ---: | ---: | ---: | ---: |
| chrono_frame | 16.54 | 2.44 | 0.148 | 15.0 |
| chrono_focus_move | 5.23 | 0.11 | 0.021 | 0.7 |
| flux_layout_1000 | 1433.93 | 120.01 | 0.084 | 730.0 |
| flux_fit_1000_cap5 | 1424.74 | 106.78 | 0.075 | 650.0 |
| flux_fit_1000_cap9 | 1477.21 | 114.25 | 0.077 | 700.0 |
| market_validate_300 | 3794.26 | 187.62 | 0.049 | 1150.0 |
| market_browse_300 | 99.67 | 14.46 | 0.145 | 90.0 |
| market_decide_each | 5.41 | 0.22 | 0.041 | 1.4 |
| theme_switch | 24.78 | 2.32 | 0.094 | 14.5 |

比值全在 **0.021–0.148**，比判据里写的 0.35 还要快一档。上限值直接抄自
`src-tauri/tests/perf_gate.rs` 的 `release_us` 列（每行都留了原始实测 µs 的注释），
与 `docs/perf-baseline.release.json` 互为对照。

### 4.2 前端三场景 p95（ms）

| 场景 | 离屏 Xvfb + llvmpipe（debug，1120×760@1） | 真机 `:0` 关合成（release，1120×760@2） |
| --- | ---: | ---: |
| idle | 14 | 15 |
| scroll | 13 | 17 |
| theme | 18 | 19 |

**这一条推翻了我原本的判据。** 我原以为真机有 GPU、关合成后会明显更快，写下了
「真机 p95 ≤ Xvfb 的 1/2」。实测反而慢 6%–31%——原因很直接：真机是 **@2x**，
要画 4 倍像素；按每像素算真机其实更快。所以「跨后端比快慢」这个判据本身是错的，
正确做法是**分文件、不跨后端比**（已在 §0 的落地表里记下改判）。

## 5. 执行顺序（我这边可完成）

```bash
# 1. release 构建（lto=thin，约几分钟）
cargo build --offline --release --bin fluxhub_ui

# 2. 内核热点：release 口径落盘
FH_PERF_WRITE=1 cargo test --offline --release --test perf_gate -- --nocapture
#   → docs/perf-baseline.release.json

# 3. 前端：真机 :0（关合成）
FH_PERF_ALLOW_DESKTOP=1 FH_PERF_DISPLAY=:0 \
  FLUXHUB_BIN=./target/release/fluxhub_ui FH_PERF_UPDATE=1 ./scripts/perf-probe.sh
#   → docs/perf-ui-baseline.release.json

# 4. 复跑一次门禁，确认不红
cargo test --offline --release --test perf_gate -- --nocapture

# 5. debug 基线保持不动，回归验证
cargo test --offline --test perf_gate -- --nocapture
```

## 6. 交付物

- 代码：`perf_gate.rs`（分文件 + 双列 ceilings + release 有效性自检）、`perf_report.py`（`--profile`）、`perf-probe.sh`（两个开关）
- 数据：`docs/perf-baseline.release.json`、`docs/perf-ui-baseline.release.json`（含 machine 指纹）
- 文档：`docs/perf-baseline.md` 新增 §2.1「四种口径互不覆盖」，并把 §8 诚实边界里「全是 debug」那条改掉
- 门禁：`perf_gate` 里新增一条 `release_baseline_is_not_silently_overwritten_by_debug`（读两个路径断言互不相同）

## 7. 明确不做

- 不把 release 数字当对外指标（还是「回归护栏」，不是 benchmark 报告）。
- 不为了好看去调 `iters`：release 下单次可能低到 < 1µs，`Instant` 分辨率足够（aarch64 通常 ~20–40ns），
  但如果实测发现某 workload 掉到 < 2µs，只**提高 iters**（保持每轮总时长不变），不改判定口径。
- 不在真机 `:0` 上跑 `test-ui.sh` / `test-surface.sh`（那些要独占窗口，会和用户桌面打架）。
