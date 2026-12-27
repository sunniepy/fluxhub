# FluxHub Qt6 壳

同一份 Svelte bundle（`src-tauri/assets/index.html`）的 Qt6 宿主：
`QWebEngineView` 渲染界面，`QWebChannel` 暴露 `hostBridge`，命令语义委托给 Rust。

## 状态（诚实标注）

| 项 | 状态 |
|---|---|
| C++ 源码 + CMake | 已完成 |
| Rust C ABI（`shell/capi.rs`） | 已完成，`cargo build --release` 后 `nm -D` 可见三个符号 |
| 本机编译验证 | **未做** —— 本机没有 Qt6 开发包、没有 g++/cmake |
| `play_open` | **未实现** —— 返回明确错误，不伪造播放 |

## 构建（在有 Qt6 的机器上）

```bash
# 1. 先构建 Rust 内核（产出 libfluxhub.so）
cd ../src-tauri && cargo build --release

# 2. 构建 Qt6 壳
cd ../qt6-shell
cmake -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build -j

# 3. 跑起来（bundle 路径可省略，会依次找源码树相对路径）
./build/fluxhub-qt6 ../src-tauri/assets/index.html
```

依赖：`Qt6 >= 6.2` 的 `Widgets / WebEngineWidgets / WebChannel`。Debian/Ubuntu：
`qt6-base-dev qt6-webengine-dev libqt6webchannel6-dev`。

## 已验证 / 待验证

已验证（不需要 Qt6 就能跑的部分）：

```bash
cd ../src-tauri
cargo test --offline --test host_contract_gate   # 11 条：命令名/slot 签名/bundle 路径
cargo build --release --lib
nm -D --defined-only target/release/libfluxhub.so | grep fh_host_
# 0000000000048678 T fh_host_commands
# 0000000000048870 T fh_host_dispatch
# 0000000000048e88 T fh_host_free
```

待验证（必须在 Qt6 机器上）：

1. `cmake --build` 能否通过（本机无法执行）；
2. 窗口出现后 `window.QWebChannel` 是否就绪、`hostBridge.ready()` 是否返回 `version`；
3. 插件列表能否拿到 12 项；
4. 关窗后进程退出、无残留。

## 已知待办

- **播放面**：内核侧的附着入口已经就绪并真窗口验过——把 Qt widget 的 `winId()`
  作为 `NativeParent` 传给 `S2dEngine::open_attached(parent, rect, cfg)` 或组合根
  `spawn_player_engine_on_surface(parent, viewport, cfg)`，即可复用同一播放内核与
  `PlayerSession → core.mpv` 驱动链（Linux 侧见 `tests/attached_gate.rs` 4 条门禁）。
  Qt 壳这边还没接线，所以 `play_open` 仍返回未实现，**不能**声称可播。
  注意生命周期硬契约：销毁 widget / `winId` 前必须先 drop 引擎。
- **透明洞**：需要 RGBA visual + 透明 page + 与视频子窗口的合成，参照 Linux WebKit 壳的同一待办。
- **DPI**：逻辑/物理坐标换算要用 Qt 的 `devicePixelRatio`，与 `shell::hole::to_physical` 对齐。
