# C 崩溃上报：实现与验收（S11 收口项 C）

> 状态：已落地并真机验收。全量 `cargo test --offline --no-fail-fast` 覆盖在内。
> 相关文件：`src-tauri/src/shell/crash.rs`、`crash_hook.rs`、`src/lib/components/CrashNotice.svelte`、
> `src/lib/telemetry.ts`、`src-tauri/tests/crash_gate.rs`、`crash_hook_gate.rs`、`docs/crash-notice.png`

## 1. 问题：崩溃是静默的

改造前实测（2026-12-09，`target/debug/fluxhub_ui` 起来后 `kill -SEGV`）：

| 观察点 | 结果 |
| --- | --- |
| 进程 | 直接消失 |
| stderr | 只有 GTK/EGL 日志，**零崩溃字句** |
| 应用侧产物 | 无报告、无队列、无下次启动补传 |
| 系统侧 | 只有 systemd-coredump 的 core |

用户看到界面凭空消失、重启后毫不知情，我们也拿不到任何栈。**「不报错」本身就是 bug。**

## 2. 设计：三层，各管一件事

```
crash.rs（契约内核）        记录形状 / 脱敏 / 签名去重 / 轮转 / 一句人话 —— 纯函数 + 跨平台 fs
      ↑ 被调用
crash_hook.rs（运行时钩子）  panic::set_hook + sigaction + 心跳快照 —— 处理器内只许 async-signal-safe
      ↑ 推事件
CrashNotice.svelte（界面）   crash.notice 原生事件 → 顶部提示条，可关闭
```

分层理由：信号处理器里能做的事实极少（不能分配、不能加锁、不能格式化浮点），所以
**格式化全部提前**——`install()` 时按信号预生成 4 份完整 JSON，处理器只负责
`open → write → close → raise`。契约层因此可以随便写单测，不必进真崩现场。

### 落盘布局

```
$XDG_STATE_HOME/fluxhub/           （缺省 ~/.local/state/fluxhub，FLUXHUB_STATE_DIR 可覆盖）
├── crash/pending/crash-<13 位毫秒>-<pid>.json    还没告诉过用户的
├── crash/history/…                               已经弹过提示的（保留最近 10 条）
├── session/current.json                          心跳快照：版本 / 主题 / 最近 20 条命令
└── session/clean-exit                            正常退出的标记（每次启动先删）
```

文件名时间位**定长补零**，所以字典序 == 时间序，轮转不用解析时间。

### 三种崩溃来源

| 来源 | 谁写的 | 记录完整度 |
| --- | --- | --- |
| Rust panic | `panic::set_hook` | 完整：消息、`file:line:col`、线程、版本、主题、最近命令 |
| 致命信号（SEGV/ABRT/BUS/ILL） | `sigaction` 处理器 | **残缺**：只有信号名/版本/平台（处理器里不能格式化上下文） |
| 连信号都没有（`kill -9`、OOM、断电） | 下次启动推断 | 由心跳快照合成 `unclean_exit` |

残缺的两类都在**下次启动**补齐：`crash::boot_notice()` 读 pending → 与上次的
`session/current.json` 合并（主题/最近命令/uptime）→ 回写 history → 推事件。
`boot_notice` 必须在写本次心跳之前调用，所以 `crash_hook::install()` 的顺序不能换。

信号记录里 `occurred_at_ms = 0`（处理器不读时钟），启动时用**文件 mtime** 回填，
顺手把文件名改成真实时间——否则按名排序时它会被当成最旧的一条、在轮转第一步被删掉。

### 为什么信号处理器要 `raise` 而不是 `_exit`

写完记录后恢复默认处置并重新 `raise(sig)`：core dump 照旧产生、退出码仍是
`128+信号`、父进程/调试器看到的行为与没装钩子时一致。`_exit` 会吞掉 core。

### 去重与轮转

- 签名 = `kind|信号|位置|脱敏后消息` 的 FNV-1a。24h 内同签名只累加「同类 N 次」，界面显示成一个角标。
- history 保留 10 条；认不出名字的文件（`.corrupt`）优先删——它们是解析失败的残骸，不是报告。
- 崩一次只弹一次：记录搬进 history 就算「已告知」，同一份心跳快照用完即删，
  不会在下一次启动被二次解释成「没留记录的不正常退出」。

## 3. 隐私：三处都洗

崩溃报告最容易变成数据泄漏渠道，所以脱敏是硬约束：

1. **写盘时**：`redact()` 把每个含 `/` 或 `\` 的词砍到只剩最后一段，换行压平，超 240 字截断。
2. **读盘时**：`read_record()` 再洗一遍——文件可能来自旧版本、手工构造或第三方拷贝，
   报告的唯一出口不能默认内容可信。
3. **命令标签**：只记命令名 + 前 3 个**参数名**（`play_open(path)`），参数值一律不落盘。

实测效果：panic 消息 `... laying out /home/amy/私人影库/flux.graph` 在界面上显示为
`... laying out flux.graph`（文件名留着好定位，目录与用户名全没了）。

## 4. 界面

`crash.notice` 走既有的原生事件通道（`__FLUXHUB_EVENT__`）。宿主在 `on_view_ready`
（窗口上屏、DOM ready）时用一段自带重试的脚本推过去——前端 bridge 是异步初始化的，
脚本会等 `__FLUXHUB_EVENT__` 出现（最多 4s），比在 Rust 侧猜 sleep 可靠。

提示条放在 `<main>` 内部、`<header>` 之前：宽度和边距全部继承 main（含 `wide` 模式），
不用自己算，也不做浮层遮挡导航。正文最多两行，长 panic 消息不会把横幅撑成一面墙。

真机截图：`docs/crash-notice.png`（panic 路径，B 主题，含脱敏后的消息与报告文件名）。

## 5. 验收

### 门禁

`src-tauri/tests/crash_gate.rs`（17 条）：

| 覆盖点 | 断言 |
| --- | --- |
| 往返 | 写盘 → 读回，字段不丢；位置读回时只剩文件名 |
| 坏输入 | 半截 JSON / 空文件 / 未来 schema → 不进上报路径、不 panic、改名留证 |
| 信号集合 | 只接 4 个致命信号；SIGINT/SIGTERM/SIGHUP 绝不能当崩溃报 |
| 脱敏 | 消息、位置、命令标签三条路径都不漏 `/home/<user>` |
| 命令环 | 上限 20、旧条目被挤掉、连续重复折叠成 `×N` |
| 命名 | 13 位补零 → 字典序 == 时间序；位数不足的名字要拒绝 |
| 轮转 | 保留最近 10 条，认不出名字的先删 |
| 合并 | 信号记录被心跳补齐（主题/命令/uptime），报告落在 history 且内容完整 |
| 只报一次 | 同一次崩溃第二次启动必须返回 `None` |
| 干净退出 | `clean-exit` 标记存在时绝不弹提示 |
| 文案 | 含信号名、版本、相对时间；`report` 只给文件名不给路径 |

`src-tauri/tests/crash_hook_gate.rs`（1 条，独占一个测试二进制）：真装 hook、真 panic、
断言记录里有 `file:line:col`、版本、主题、脱敏后的消息，且 **panic 仍继续向上传播**。

### 真机

```bash
./target/debug/fluxhub_ui &            # 起来后随便点几下，攒命令上下文
kill -SEGV $(pgrep -x fluxhub_ui)      # pending 立刻落盘（0600，260 字节）
./target/debug/fluxhub_ui              # 重启 → 顶部提示条 + [crash] 日志
```

实测（本机 aarch64 麒麟 / Xvfb）：

| 观察点 | 结果 |
| --- | --- |
| 崩溃瞬间 | `crash/pending/crash-…-31.json`，260 字节，权限 0600 |
| 重启日志 | `[crash] 上次异常退出：signal · SIGSEGV · 0.6.0（1 条命令，同类 1 次）` |
| 合并后的报告 | `theme: "A"`、`uptime_ms: 6396`、`last_commands: ["plugin_scan_all"]`、`occurred_at_ms` 由 mtime 回填 |
| 界面 | 提示条显示「收到 SIGSEGV 信号（v0.6.0 · 刚刚）」，不遮挡任何内容 |
| 干净启动 | 无 `[crash]` 行、无提示条 |

## 6. 诚实边界

- **不上传**：报告只落本地盘，没有上报队列/端点/公钥。要不要远端上报是产品决定，机制留好了。
- **不符号化**：拿到的是 `file:line:col` 与消息，没有栈帧地址。Rust panic 的栈仍由
  `RUST_BACKTRACE=1` 打到 stderr，崩溃报告不重复存。
- **信号路径的上下文靠心跳**：如果进程在写心跳之后、崩溃之前的那 250ms 内崩，
  最近一两条命令会缺。这是异步安全的代价，不打算用「信号线程里加锁」去补。
- **主题靠遥测**：主题只活在前端 CSS 变量里，通过 `theme.report` 单向遥测同步给宿主；
  前端崩在 `watchTheme()` 之前的话，报告里的 `theme` 会是空。
- **Windows**：`crash_hook.rs` 是 `cfg(unix)`。Windows 侧要接到 Tauri2 的 crash handler
  或 `SetUnhandledExceptionFilter`，契约层（`crash.rs`）不用改。
- **mpv/VLC 子进程**：播放引擎在独立进程里崩，本模块抓不到（宿主只看到黑窗）。

## 6.5 假告警：日志写失败曾被记成崩溃（2026-12-10 修复）

**现象**：真机截图里弹出一条「上次没有正常退出 · 内部错误 · `内部断言失败: failed
printing to stderr: 断开的管道 (os error 32)`」。进程其实活得好好的。

**根因**：`eprintln!` 在 stderr 不可写时 **panic**（std 的 `print_to` 写失败即 panic）。
触发太容易了——`fluxhub-ui 2>&1 | head -1`（head 退出后管道断）、启动器提前关掉 stderr，
都会命中。启动路径上每 100ms 就有一行 `[boot]`，于是「日志写不出去」变成「应用崩溃」，
再被 panic hook 记成一次 `Panic`，下次启动就弹提示。

**处置（两层，缺一不可）**：

1. **不再制造这个 panic**：`lib.rs` 新增 `elog!` 宏（`writeln!(stderr).ok()`，用法与
   `eprintln!` 完全一致），把 `src/` 下 54 处 `eprintln!` 全部换掉；`crash_gate`
   新增 `startup_logging_never_panics_on_closed_pipes` 扫描 `src/**/*.rs` 禁止
   `eprintln!(` / `println!(`（CLI `fluxhub.rs` 例外——它的 stdout 就是 `REPORT` 协议）。
2. **钩子侧不再当真**：`crash_hook::is_logging_panic()` 识别 `failed printing to stderr|stdout`，
   这类 panic 跳过记录（仍走原 hook 打栈），避免别的库用 `println!` 时又冒假告警。

**验证**：`fluxhub-ui 2>&1 | head -1` —— 修复前：panic + pending 里多一条记录；
修复后：窗口 726ms 可见、`pending` 0 条。门禁 `logging_failure_panic_is_not_a_crash`
同时确认真 panic（`unwrap` on `None`、索引越界）**不会**被误判成日志问题而丢记录。

## 7. 怎么看一份报告
```bash
ls ~/.local/state/fluxhub/crash/history/     # 最近 10 次
jq '{kind, signal_name, location, theme, version, uptime_ms, last_commands}' \
   ~/.local/state/fluxhub/crash/history/$(ls -t ~/.local/state/fluxhub/crash/history | head -1)
```

`crash/pending/` 里还有文件 = 有一条崩溃**还没告诉用户**（正常路径不会有，除非
启动了但界面没起来就退了）。
