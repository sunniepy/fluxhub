default:
  @just --list

check:
  ./scripts/check.sh

test:
  cargo test --offline

# 性能基线（B 第一步）：内核热点 bench + 前端采样钩子（离屏 Xvfb，约 20s）
# 绿色只代表「没比基线差 1.5 倍以上」，不代表绝对性能；数值口径见 docs/perf-baseline.md
perf:
  cargo test --offline --test perf_gate -- --nocapture
  ./scripts/perf-probe.sh

# 重立前端基线（换机器 / 换渲染后端 / 有意改了渲染路径之后跑一次，并把 json 一起提交）
# release 二进制会自动写 perf-ui-baseline.release.json（profile 跟随 FLUXHUB_BIN）
perf-update:
  FH_PERF_UPDATE=1 ./scripts/perf-probe.sh

# 落盘内核基线（debug → docs/perf-baseline.json；release → docs/perf-baseline.release.json）
perf-write:
  FH_PERF_WRITE=1 cargo test --offline --test perf_gate -- --nocapture

# release 口径：实测上限、落 release 基线、跑 release 门禁（约 1 分钟）
perf-release:
  cargo test --offline --release --test perf_gate -- --nocapture

# 双宿主等价 diff：selftest-diff <windows 的 verify-selftest.json>
# 本机先用 `just selftest-json` 生成基准；退出码 0 = 只有白名单六项不同
selftest-diff win:
  cargo run --offline --no-default-features --release --bin fluxhub_selftest > /tmp/selftest-linux.json 2>/dev/null
  python3 scripts/selftest_diff.py /tmp/selftest-linux.json {{win}}

# 本机 selftest JSON（矩阵 diff 的基准侧）
selftest-json:
  cargo run --offline --no-default-features --release --bin fluxhub_selftest 2>/dev/null

# S2-D 真窗口门禁：起隔离 Xvfb（不碰用户桌面），跑真 libmpv 渲染
test-s2d:
  ./scripts/test-s2d.sh

# 插件驱动播放门禁：假引擎证链路 + 真窗口证出画（自动挑空闲 display）
test-player:
  ./scripts/test-player.sh

# 首帧 + 透明洞验收：纯像素证据，不需要显示器
test-surface:
  ./scripts/test-surface.sh

# 播放解码整链：插件层 → 真窗口真像素 → release 1080p（H.264/HEVC）→ 硬解实况。
# 有 SKIP 时 exit 3（没验完 ≠ 通过）；有 FAIL 时 exit 1。
decode-chain:
  bash < scripts/decode-chain.sh

# 休眠唤醒：**会真挂起整机**，醒来自动继续验（进程/窗口/硬解/崩溃记录）。
# 只想看挂起前阶段用 `just suspend-check-dry`。
suspend-check:
  bash < scripts/suspend-wake-check.sh

suspend-check-dry:
  bash < scripts/suspend-wake-check.sh --dry-run

# S0 桌面壳门禁：Svelte bundle + 原生 WebKit 窗口 + 关窗退出
test-ui:
  cargo build --offline --bin fluxhub_ui
  ./scripts/test-ui.sh

ui:
  npm run build
  cargo run --offline --bin fluxhub_ui

pack-fxp:
  python3 scripts/pack_fxp.py

# S9 打包：一份安装树 → deb + rpm（没有 rpmbuild 会从 apt 源解一套本地工具链）
pack:
  bash < packaging/build-pkg.sh

# S9 打包验收：逐项核对造好的 deb，含解包真跑与真出声（要 Xvfb）
verify-pkg:
  bash < packaging/verify-pkg.sh

# S9 rpm 验收：头/架构/摘要/清单/属主/scriptlets/SONAME + 临时根真装真卸
verify-rpm:
  bash < packaging/verify-rpm.sh

# S9 x86_64 出包：先体检交叉条件（缺什么直接说），宿主是 x86_64 时直接构建出包
build-x86:
  bash < packaging/build-x86.sh

# S9 x86_64 只体检，不动任何东西（退出码 2 = 本机没条件）
build-x86-check:
  bash -s -- --check < packaging/build-x86.sh

# S9 真装验收：确认 deb 真的能装、真能卸（无 root 时用用户命名空间造临时 root）
test-install:
  bash < packaging/test-install.sh

# S9 卸载阶段（与上面共用同一个临时根）
test-uninstall:
  bash -s remove < packaging/test-install.sh

# S9 升级验收 · 第一阶段：就地造旧版本包并装上
# 必须和下一阶段**分两次调用**：同一进程组里连跑两个 dpkg -i 会被安全策略 SIGTERM（RC=137）
test-upgrade-old:
  bash -s upgrade-old < packaging/test-install.sh

# S9 升级验收 · 第二阶段：覆盖装新版，验版本 / 旧文件清理 / dpkg -V
test-upgrade-new:
  bash -s upgrade-new < packaging/test-install.sh

# S9 桌面入口验收：装到 ~/.local，用 gtk-launch（= 点开始菜单那条路）真起窗，
# 验 desktop 同源 / 图标命中 / WM_CLASS 分组 / 出画 / 关窗。不需要 root。
verify-desktop:
  bash -s -- --user < packaging/verify-desktop-install.sh

# S9 系统级桌面验收：root 机器上 apt install 之后跑，验 /usr 里那份
verify-desktop-system:
  bash -s -- --check --prefix /usr < packaging/verify-desktop-install.sh

# S9 卸掉用户级安装（开始菜单里的条目一起消失）
uninstall-desktop:
  bash -s -- --user --uninstall < packaging/verify-desktop-install.sh

# S9 PipeWire 专项：私有 XDG_RUNTIME_DIR 起一套 pipewire+pipewire-pulse（不碰桌面会话）
verify-pipewire:
  bash < scripts/verify-pipewire-audio.sh

# S9 硬解专项 11 项：节点（/dev/vcodec_vdec，不是 /dev/dri）→ 驱动 → 真解码 → 软解兜底。
# 有 SKIP 时 exit 3（没验完 ≠ 通过）；有 FAIL 时 exit 1。
verify-hwdec:
  bash < scripts/verify-hwdec.sh

# 硬解最小探测：只回答「现在解一次是什么后端」，带驱动报错
probe-hwdec:
  bash < scripts/probe-hwdec.sh

# S9 网络源验收：给一个真实 m3u8，验 URL 起播 + 出声（依赖外网，约 20s）
verify-live url:
  FLUXHUB_LIVE_SRC={{url}} bash < packaging/verify-pkg.sh

fmt:
  cargo fmt
