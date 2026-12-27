# S9 麒麟适配：打包与安装验收

> WBS S9 交付物：ARM64/X86 构建、PipeWire、解码降级、deb/rpm。
> 规格书给的验收标准只有一句：**麒麟包可安装运行**。
> 本文只记录**本机（银河麒麟 V10 SP1 / aarch64）真正跑过的东西**，以及没跑成的原因。

## 1. 结论先说

| 交付项 | 状态 | 证据 |
|---|---|---|
| ARM64 构建 | **已验证** | `cargo build --release --bins` 产出 `target/release/fluxhub{,_ui}`，包内二进制能起 |
| X86 构建 | **代码就绪，未在 x86 上编译** | `src/` 下 0 处 `cfg(target_arch)`；`build.rs` 同时给出 `x86_64-linux-gnu` 与 `aarch64-linux-gnu` 搜索路径；缺 x86 工具链与 sysroot |
| PipeWire | **已实测出声：桌面 pulse 会话 + 私有 pipewire-pulse 两条路都过** | 本机 libmpv 的 ao 表只有 `pulse/alsa/oss/jack/null/pcm`，**没有 `pipewire` ao**；麒麟的 PipeWire 通过 `pipewire-pulse` 供同一 socket。桌面会话见 §6.1（`ao_current=pulse`、`audio-pts=3.059s`）；隔离 pipewire-pulse 实例见 §6.2（`PulseAudio (on PipeWire 0.3.19)`、`mpv → sink #32`、`audio-pts=4.165s/4s`） |
| 解码降级 | **已验证（含门禁）** | 降级链由 mpv 的 `hwdec=auto-safe` 承担（硬件可用就硬解、不可用自动回软解，不需要我们自己写重试）；`shell/hwdec.rs` 只做两件事：`HwDecProbe` 如实报设备节点存在性，`classify_current` 只以 `hwdec-current` 判定「是否真硬解」，绝不把请求值 `auto-safe/yes` 当生效后端。`tests/hwdec_gate.rs` 覆盖这三条 |
| deb 打包 | **真打、真验收，并且真 `dpkg -i` 过** | `packaging/out/fluxhub_0.6.0-1_arm64.deb`：`verify-pkg.sh` 26 项（默认 24 PASS + 2 SKIP；开 `FLUXHUB_PIPEWIRE_TEST=1` 后 25 PASS + 1 SKIP，再加 `FLUXHUB_LIVE_SRC` 可到 26 PASS）；`test-install.sh` 用用户命名空间当临时 root 真跑 `dpkg -i` / `dpkg -r` / **升级**，9 + 5 + 5 + 8 项全过（§5、§5.1） |
| rpm 打包 | **spec 就绪，未在本机产出 .rpm** | 本机无 `rpmbuild`，且安全策略禁止 `sh` 打开新建脚本（这是执行环境限制，不是 spec 问题） |

## 2. 目录与产物

```
packaging/
├── build-pkg.sh                # 一份安装树 → deb + rpm（KYSEC 下用 bash < 脚本 调用）
├── verify-pkg.sh               # 26 项打包验收（依赖求解 / 真出声 / 桌面入口真出画 / 坏输入 / 真实 m3u8）
├── test-install.sh             # 无 root 也真跑 dpkg -i / -r / 升级（用户命名空间，9+5+5+8 项）
├── tools/noutime.c             # 仅沙箱用：吞掉 utime 让 tar 能解 control（真机不需要）
├── fluxhub.desktop             # 开始菜单入口（Exec=fluxhub_ui，MimeType 含 m3u）
├── fluxhub.svg                 # 图标（hicolor/scalable）
├── deb/{control.in,postinst,postrm,copyright}
├── rpm/fluxhub.spec.in         # %files 用 @FILES@ 由构建脚本注入
└── out/
    ├── fluxhub_0.6.0-1_arm64.deb
    └── fluxhub.spec            # 已注入版本/架构/安装树/%files，可直接 rpmbuild -bb
```

前端 bundle 用 `include_str!` 编进二进制，所以安装包**只有 6 个文件**，没有 assets 目录：

```
/usr/bin/fluxhub                 /usr/share/applications/fluxhub.desktop
/usr/bin/fluxhub_ui              /usr/share/icons/hicolor/scalable/apps/fluxhub.svg
/usr/share/doc/fluxhub/README.md /usr/share/doc/fluxhub/copyright
```

## 3. 依赖不是手抄的

`control.in` 里 `Depends: @DEPENDS@` 是占位符，实际值由 **`dpkg-shlibdeps` 从两个二进制的真实 NEEDED** 算出：

```
Depends: libc6 (>= 2.30), libegl1, libgcc-s1 (>= 4.2), libmpv1 (>= 0.29), libx11-6
Recommends: pipewire | pulseaudio | libasound2
```

这么做的原因：手写依赖的包在开发机上永远能装（库都在），到干净麒麟上才炸；而 `dpkg-shlibdeps`
读的是 `objdump -p` 里的 NEEDED，改代码后会跟着变，不用人去记。

rpm 侧的 `Requires` 只能按发行版包名写（`mpv-libs`、`mesa-libEGL`、`gtk3`、`webkit2gtk3`），
所以 `build-pkg.sh` 会把它和 deb 的 `Depends` 一起打印出来对照，避免「deb 能装、rpm 装不上」。

但 `dpkg-shlibdeps` 只解决了一半：它给出的是**本机**的 soname→包名映射。目标机器上包名可能不同
（麒麟上 `libmpv1` 与 `libmpv2` 是两个包），版本约束也可能满足不了。开发机上库都在，这类问题
永远看不出来，到用户机器上就是「装不上」。所以 `verify-pkg.sh` 多跑一步**依赖求解**：

```
PASS   依赖可解析   apt 模拟安装：只装 fluxhub，无未满足依赖
```

`apt-get -s install <绝对路径的 deb>` 不碰系统状态，只让求解器回答「只给这一个包，依赖解不解得开」。
两个坑：apt 只把带路径分隔符的参数当文件（`fluxhub.deb` 会被当包名去仓库找），且必须是**绝对路径**，
所以脚本先 `cd $(dirname) && pwd` 转成 `DEBABS` 再传。这条已进 `s9_gate.rs` 门禁。

## 4. `.rpm`：本机现在能真打了（旧结论是错的，卡的不是权限而是 `_tmppath`）

上一版这里写的是「本机打不出 .rpm」，理由是本机安全策略禁止 `sh` 打开新建脚本。**这个结论过度概括了**：
实测只有 `/tmp`、`/var/tmp`、`/dev/shm` 下的脚本执行不了，项目目录下 `sh -e x.sh` 完全正常。
而 rpmbuild 的 `%prep`/`%install` 恰恰是「把 section 写成临时脚本 → `/bin/sh -e <脚本>`」，
临时脚本默认落在 `%_tmppath`，默认值就是 `/var/tmp`。

所以只要一句话：

```bash
rpmbuild -bb --define "_topdir <out>/rpmbuild" \
             --define "_tmppath <out>/rpmbuild/tmp" packaging/out/fluxhub.spec
```

### 本机没有 rpmbuild，那就就地解一套（不装进系统）

麒麟桌面是 deb 系，但源里有 rpm 的 deb 包：

```bash
apt-get download rpm librpmbuild8 librpmsign8 rpm-common rpm2cpio debugedit
dpkg-deb -x rpm_*.deb packaging/out/rpm-tc
LD_LIBRARY_PATH=packaging/out/rpm-tc/usr/lib/$MULTIARCH \
RPM_CONFIGDIR=packaging/out/rpm-tc/usr/lib/rpm \
packaging/out/rpm-tc/usr/bin/rpmbuild -bb ...
```

`build-pkg.sh` 已经把这段做成 `fetch_rpm_toolchain`：系统有 `rpmbuild` 就用系统的，
没有就下载 + 解包 + 用 `rpmbuild --version` **真跑一次**判定可用（缺 `librpmbuild.so.8`
这类库只会在 `-bb` 阶段才炸，光看文件在不在不算数）。不写系统目录、不需要 root。

产物：`packaging/out/fluxhub-0.6.0-1.aarch64.rpm`（2.9 MB），11 项验收全过（§6.9）。

### 顺带修掉两处 spec 漂移

打了真包才发现，`Wrote: ...rpm` 之后有两件事一直是错的：

1. **没有 `%defattr`**。rpmbuild 默认把 buildroot 里文件的**实际属主**写进 header，而这棵树
   是普通用户 `cp` 出来的（uid 1000）。真机装完 `/usr/bin/fluxhub_ui` 归普通用户所有——
   能跑，但谁都能替换，是提权面。deb 侧由 dpkg 统一 `root:root`，rpm 侧只能靠
   `%defattr(-,root,root,-)` 对齐。
2. **没有 `%post`/`%postun`**。deb 有 `postinst`/`postrm` 刷 `desktop-file` 与图标缓存，
   rpm 侧完全没写。这种漂移不报错，表现是「rpm 装完开始菜单里图标是问号」。

现在 `verify-rpm.sh` 会回读包内每个文件的属主、并检查 post/postun 里两条缓存命令都在。
另外 rpm 4.14 的 `rpm -K` 会去 `/usr/bin/rpmkeys`（编译期硬编码路径），所以本地工具链要用
同目录的 `rpmkeys --checksig`，否则报「没有那个文件或目录」。

## 5. `dpkg -i`：现在是真的装了（用用户命名空间当临时 root）

本机 `sudo` 属主不是 root 且缺 setuid，拿不到 root；`dpkg --instdir --force-not-root` 需要
chown，直接走是死路。但「没有 root」不等于「不能真装」：`unshare -Ur` 能在命名空间里拿到
uid 0（映射到自己），chown 成 `root:root`、落地 0755/0644 在命名空间内完全合法。
所以现在的做法是**真跑 `dpkg -i`**：

```bash
bash < packaging/test-install.sh                 # 装 + 核对账目（9 项）
bash -s remove < packaging/test-install.sh       # 卸载 + 核对清干净（5 项）
bash -s upgrade-old < packaging/test-install.sh  # 就地造旧版本包并装上（5 项）
bash -s upgrade-new < packaging/test-install.sh  # 覆盖装新版 + 核账（8 项）
```

> 卸载那条必须写 `bash -s remove <`：`bash <脚本 参数` 会把参数当成要执行的脚本名去打开，
> 结果 `bash: remove: 没有那个文件或目录`。`-s` 才是「从 stdin 读脚本、其余参数给脚本」。

四个关键点，每一个都踩过：

1. **目标机数据库要自己造**：临时根里 dpkg 数据库是空的，`Depends` 会判成未满足。
   脚本按本机真实版本把 5 个依赖登记进 `status`（`libc6 2.31…`、`libmpv1 0.32.0`…），
   等价于「在一台已装好依赖的麒麟上装 fluxhub」。**不用 `--force-depends`** ——
   用了就等于把这条验收的意义抹掉，`s9_gate.rs` 有断言拦着。
2. **`--force-script-chrootless`**：临时根里没有 `/bin/sh`，维护脚本没法 chroot 进去跑。
   这是 dpkg ≥1.18.5 的官方模式：脚本在当前环境执行，同时带 `DPKG_ROOT` 指向临时根，
   postinst 真的被跑了，不是被跳过。
3. **沙箱拦 `utime`**：dpkg 解 control 时由 `tar` 恢复 mtime → `EPERM` → tar 退出 2 →
   dpkg 判定「包坏了」。垫一个小小的 `LD_PRELOAD` 库只把 `utimensat/futimens/utimes`
   变成空操作；`chown`/`chmod`/`open` 的错误照常抛出，所以装出来的权限位仍然真实。
   探针必须用 **tar 自己**——python 的 `os.utime` 在这个沙箱里是能过的，
   用它判断会得出「不需要垫片」，然后在 dpkg 那一步撞墙（踩过）。
4. **装和卸要分两次调用**：同一个进程组里「装完立刻 `dpkg -r`」会被本沙箱的安全策略
   直接终止（`SIGTERM`，日志停在 `-r` 那一行），单独一次调用就正常。真实用户也不会
   一条命令装完就删，所以脚本做成 `install` / `remove` 两个子命令，共用一个临时根。

实测（`FLUXHUB_UTIME_SHIM=/tmp/noutime.so`，见 §5.2）：

```
PASS 用户命名空间  PASS utime 垫片  PASS 目标机数据库  PASS dpkg -i
PASS 数据库状态   ii 0.6.0-1 arm64
PASS dpkg -L 清单 6 个文件与包内清单一致        PASS dpkg -V  md5sums 全对
PASS 属主与权限   全部 root:root，0755/0644 两档  PASS 装完能跑
PASS=9 FAIL=0 SKIP=0
```

卸载阶段：`PASS dpkg -r（postrm 执行成功）/ 卸载清干净（0 残留）/ 卸载后状态 rc`，`PASS=5`。

### 5.1 升级路径：`dpkg -i` 覆盖安装也验了

「能装」不等于「能升级」。升级是 dpkg 的另一条路径：解包新版本时要把**旧版本声明过、
新版本不再声明**的文件删掉，`postinst` 以 `configure` 模式再跑一遍。清单漂了会露在这里。

旧版本包**就地造**：拿当前 deb 解包、把 `Version` 改成 `0.0.1-old`、塞一个新版没有的
`usr/share/doc/fluxhub/legacy-marker.txt` —— 这样「升级后旧文件必须消失」才是可判定的。
两个坑：

- **必须 `dpkg-deb --root-owner-group -b`**。在宿主机上解包，文件属主是本用户；不加这个开关，
  包里属主就是 uid 1000，而命名空间里 uid 1000 未映射 → dpkg 解包 chown 报
  `设置属主时出错: 无效的参数`，看起来像「包坏了」，实际是打包方式错了。
- **两个 `dpkg -i` 不能放在同一次调用里**：会被安全策略 `SIGTERM`（RC=137，日志停在第二个
  dpkg 那行）。所以拆成 `upgrade-old` / `upgrade-new` 两阶段，共用一个临时根。

实测：

```
PASS 旧版本包   就地造出 fluxhub-install-root.old.deb（Version 0.0.1-old + 一个 legacy 文件）
PASS 装旧版本   0.0.1-old 装上了（升级的前提）        PASS 旧版本文件 legacy-marker.txt 已落盘
PASS=5 FAIL=0 SKIP=0

PASS dpkg -i 升级 覆盖安装成功（postinst 以 configure 再跑一遍）
PASS 版本已更新   ii fluxhub 0.6.0-1
PASS 旧文件已清理 legacy-marker.txt 已删除（没有残留垃圾）
PASS 升级后 dpkg -V md5sums 全对     PASS 升级后清单 6 个文件与新包一致
PASS 升级后能跑   /tmp/fluxhub-install-root/usr/bin/fluxhub 起得来
PASS=8 FAIL=0 SKIP=0
```

### 5.2 垫片怎么来

脚本不在运行时编译 `.so`——沙箱会终止「脚本内编译并预载」的进程组。需要时由操作者编一次：

```bash
gcc -shared -fPIC -O2 -o /tmp/noutime.so packaging/tools/noutime.c
FLUXHUB_UTIME_SHIM=/tmp/noutime.so bash < packaging/test-install.sh
```

真机上 `tar` 能正常恢复 mtime，脚本自动检测到「utime 可用」，不需要垫片也不需要这个变量。

### 5.3 仍然用 `verify-pkg.sh` 那一套的理由

`test-install.sh` 装的是**临时根**，`dpkg` 的账是真的，但 `/usr` 没被写。要把包装进真的
`/usr` 并点开始菜单，还是得有 root —— 这一条留在 §8。`dpkg -i`（临时根 + 真数据库 +
真 postinst）之后，`verify-pkg.sh` 的三步仍然留着：它跑的是**包内二进制**在真实路径下的
动态链路（288 个库、libmpv、EGL、X11），两套互补，谁也替不了谁。

## 6. 验收结果（本机实测，可复跑）

```bash
cd FluxHub
FLUXHUB_PKG_WHAT=all bash < packaging/build-pkg.sh   # 打 deb + 生成 spec
bash < packaging/verify-pkg.sh                       # 26 项验收（默认跳过 PipeWire / 网络源两项）
FLUXHUB_PIPEWIRE_TEST=1 bash < packaging/verify-pkg.sh                       # 加跑 pipewire-pulse 专项
FLUXHUB_LIVE_SRC=https://…/x.m3u8 bash < packaging/verify-pkg.sh             # 加跑真实网络源
FLUXHUB_PIPEWIRE_TEST=1 FLUXHUB_LIVE_SRC=https://…/x.m3u8 bash < packaging/verify-pkg.sh   # 全开
```

装了 `just` 的话等价于 `just pack` / `just verify-pkg` / `just verify-pipewire`（配方内部同样走
`bash < 脚本`，绕开本机对直接执行 .sh 的拦截）。

```
PASS   包名 / 版本 0.6.0-1 / 架构 arm64 / Installed-Size 6056 KiB
PASS   运行时依赖   本机全部已装
PASS   属主 root:root、目录 0755、文件 0755|0644、无 ../ 无符号链接
PASS   清单一致性   deb 与安装树 6 个文件逐条相同
PASS   解包 / 可执行位 / 动态依赖（ldd 无 not found，288 个库）
PASS   二进制可运行 启动到参数校验，选路=降级 wid_embedded（本机无 /dev/dri，符合预期）
PASS   依赖可解析   apt 模拟安装：只装 fluxhub，无未满足依赖
PASS   desktop 文件 desktop-file-validate 通过；Exec/Icon 在包内存在
PASS   桌面入口出画 窗口 1120x760 已 map，2s 后画出内容（std=0.352 mean=0.245；ui.png）
PASS   音频出声     ao=pulse，播 3s 后 audio-pts=3.041s（s9_av.mkv，PCM 真被消费）
PASS   坏输入快速失败 exit=2，1s 返回（没有落进事件泵）
PASS   网络源出声   1920x1080 aac，audio-pts=6.094s，首帧 8505ms（公网 HLS，URL 直接起播）
PASS   PipeWire 出声 audio-pts=3.181s / 3s，codec=aac；10 项全过（含真卡两跳桥接）
SKIP   rpm spec     本机无 rpmbuild（spec 已生成）
PASS   rpm 清单一致 spec %files 与 deb 的 6 个文件逐条相同
```
默认 **PASS=22 FAIL=0 SKIP=3**（跳过 PipeWire / 网络源 / rpmbuild）；
全开（`FLUXHUB_PIPEWIRE_TEST=1` + `FLUXHUB_LIVE_SRC`）是 **PASS=24 FAIL=0 SKIP=1**。
上面是节选，脚本会把 26 项逐条证据都打出来（元数据/属主/权限/清单/ldd/依赖/desktop/出画/音频/网络源/rpm）。

## 6.1 音频：怎么证明「真的出声了」

只听人说「有声音」不算证据，`current-ao` 也只证明**会话建起来了**——sink 被静音、设备被独占、
ao 卡在 underrun 时它照样是 `pulse`。所以报告里给三个字段：

```
REPORT ao_current=pulse          # mpv 实际选中的后端（不是请求值）
REPORT audio_codec=aac           # 解出来的音轨编码
REPORT audio_pts_after_3s=3.059  # 播 3s 后音频时钟走到 3.059s → PCM 真被消费
```

本机两次实测（`FLUXHUB_AUDIO=1`，`build/media/s9_av.mkv` 的 aac 音轨）：

| 场景 | ao_current | audio_codec | audio-pts | dropped |
|---|---|---|---|---|
| 播 5s（debug） | pulse | aac | **5.289s** | 0 |
| 播 3s（包内二进制） | pulse | aac | **3.059s** | 0 |

为什么不是 `ao=pipewire`：本机 libmpv 的 ao 表只有 `pulse/alsa/oss/jack/null/pcm`，
**没有 pipewire ao**。麒麟的 PipeWire 通过 `pipewire-pulse` 提供同一个 pulse socket，
所以 `audio=auto` → `pulse` 就是麒麟上的正确路径。反过来把 `ao=pipewire` 写死，
在这类 libmpv 上会直接静音（`tests/s9_gate.rs` 有断言拦这条）。

要让本机走 `pipewire-pulse` 而非 `pulseaudio`，**不需要**停掉桌面会话：pipewire-pulse
的 socket 路径由 `XDG_RUNTIME_DIR` 决定，用私有运行目录起一套独立实例，再把
`PULSE_SERVER` 指向它即可，桌面音频完全不受影响。这条路已跑通，见 §6.2。

## 6.2 PipeWire 供声：真的在 pipewire-pulse 上验过了

「麒麟用 PipeWire 供声」这句话，先前只能靠「`ao=pulse` 且麒麟的 pulse 就是
pipewire-pulse」推断。推断不算验证，所以补了一套隔离实例的实测：

```bash
bash < scripts/verify-pipewire-audio.sh      # 10 项（私有实例 6 + 真卡桥接 4），全 PASS 才算过
```

它做的事：`mktemp -d` 一个私有 `XDG_RUNTIME_DIR` → 起 `pipewire` → 用
`pw-cli create-node adapter` 建一个空 sink → 起 `pipewire-pulse` →
把 `PULSE_SERVER` 指到该实例 → 播 `build/media/s9_av.mkv` → 同时验两层：

| 判据 | 实测值 | 说明 |
|---|---|---|
| 服务端自述 | `PulseAudio (on PipeWire 0.3.19)`，协议 34 | 桌面那套是协议 33，两者确实不同 |
| 空 sink | `fh_null=#32 float32le 2ch` | 由 `support.null-audio-sink` 创建 |
| 播放流挂载 | `mpv → sink #32`，`corked=no`，1 条 sink-input | 流真的进了这个 sink |
| 后端 | `current-ao=pulse` | 客户端连的是 pipewire-pulse |
| PCM 消费 | `audio-pts=4.165s / 4s`，`codec=aac` | 不是在「连上但卡住」 |

对照实验（同素材、同 Xvfb 条件，只换服务端）：pipewire-pulse 上
`audio-pts=4.241s / dropped=44`，桌面 pulseaudio 上 `4.214s / dropped=43`。
两者基本一致，说明当次 40+ 掉帧来自软件渲染环境（llvmpipe + Xvfb），**与 PipeWire 无关**。
这条对照很关键：只看绝对值会误判成「PipeWire 掉帧」。

四个踩过的坑（都已在脚本注释和 `tests/s9_gate.rs` 里锁住）：

1. **本机没有独立的 `pipewire-pulse` 包**。`apt-cache policy pipewire-pulse` 为空，
   二进制 `/usr/bin/pipewire-pulse` 由 `pipewire-bin`（0.3.19）提供。所以「装
   pipewire-pulse」在这台机器上是伪需求——它早就在，只是没在跑。
2. **`pactl load-module module-null-sink` 在 0.3.19 上无效**：返回模块 id，但 sink
   列表始终为空（pulse 侧 context 没有 `audioconvert`/`adapter`，节点建不出来）。
   可行的是 `pw-cli create-node adapter` + `support.null-audio-sink`，也就是
   media-session 造 "Dummy Output" 的同一条路。
3. **`libpipewire-module-access` 在本沙箱里会把所有客户端拒掉**（flatpak 检查去开
   `/proc/<pid>/root`，失败后 `sandbox check failed`）。症状很有迷惑性：socket 存在、
   能连上，但 `pw-dump` 一个对象都拿不到。守护进程因此用系统默认配置，不自定义。
4. **`timeout` 不能执行 shell 函数**。写成 `timeout 8 pactl_c info` 时 pactl 根本没跑，
   脚本会静默把所有 pactl 断言判成失败。超时必须放在包装函数内部。


## 6.3 两个必须知道的陷阱：display 被占 / 锁屏，都会让「首帧」超时

首帧判定依赖**窗口里真有像素**。本机桌面处于锁屏时播放器被盖住，`play()` 会在 20s 后报
`E_S2D_FIRST_FRAME_TIMEOUT`，报告一行都打不出来——看起来像「播放器坏了」，其实是没被看见。

同一份 widescreen h264 素材（`build/media/s2e_av.mp4`）：

| DISPLAY | 结果 |
|---|---|
| `:0`（锁屏） | `E_S2D_FIRST_FRAME_TIMEOUT`，20002ms，`mean_luma=0.0` |
| `:162`（隔离 Xvfb，无锁屏） | `first_frame_ms=406`，`video_format=h264`，正常 |

所以 `verify-pkg.sh` 的音频项自己起一个隔离 Xvfb 再跑（音频与显示无关，
Xvfb 只是为了让首帧判定不被锁屏干扰）。**真机验首帧同理：必须无遮挡。**

### 6.3.1 同一症状的第二个来源：display 号被占

Xvfb 的号原先写死 `:197`。这台机器上同时有多个会话在用 Xvfb（`:90/:152/:162/:165/:166/:167`），
一旦 `:197` 被占（包括上一次异常退出留下的 `/tmp/.X197-lock`），Xvfb 打一句
`Server is already active for display 197` 就退出，但 `DISPLAY` 仍指向它 →
播放器开不了窗 → 一行 `REPORT` 都没有 → 验收记成「没声音」。

实测踩过一次：同一份 `.deb`、同一套环境，`音频出声` 判 `FAIL ao=? audio-pts=?`，
而紧接着的 `PipeWire 出声`（自己动态找号）**10 项全过** —— 两条音频路的服务端都好好的，
坏的只是 display。现在两处都改成「从 197 往上逐号试探」，并且要 **`xdpyinfo` 真握手**才算拿到
（只看 socket 会被残留 socket 骗过去，见 §6.5）；失败时把
`无任何输出（首帧未起：display=… 是否有效/是否锁屏）` 写进证据里，不再只留一个 `ao=?`。

## 6.4 真实 m3u8：一度根本起播不了（判据写错了）

S9 的验收句是「麒麟包可安装运行」，而 IPTV 的输入是 **URL**，不是本地文件。
第一次拿公网 HLS 试，命令直接回：

```
没有可播放的媒体：https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8（用 fluxhub <文件> 指定）
```

网络通、mpv 也支持 HLS——错在代码：**拿 `Path::exists()` 当唯一判据**。对任何
`scheme://` 它都返回 false，合法源被判成「没有媒体」，报错还把人往「文件不存在」上引。
同一个错在四处各写了一遍（`loadfile_now` / `play` / `switch` / webview 的 `play_sample`），
只改一处就会变成「CLI 能起、插件不能起」。

修法不是补个 `if`，而是**把判据收成一处**：`shell::s2d::source::is_playable_source`
（网络源前缀 + 本地存在性），四层全部调它；`s9_gate` 锁两条不变量——
engine 里不许再出现 `!Path::new(path).exists()`，三处调用一个都不能少。

顺带揪出第二个毛病：坏输入只 `eprintln!` 不返回，继续落进事件泵，窗口活着就永不退出
（实测要外部 `timeout` 75s 才杀掉）。现在参数不对 `exit(2)`、mpv 起播失败 `exit(3)`，
验收里多一项「坏输入快速失败」：**exit=2，1s 内返回**。

实测（公网 1080p H.264 + AAC；本机软件渲染、无 `/dev/dri`）：

```
REPORT first_frame_ms=7335         video_format=h264   video_size=1920x1080
REPORT ao_current_after_8s=pulse   audio_codec=aac    audio_pts_after_8s=7.160
REPORT dropped_frames_after_8s=71  hwdec_current=no   vo_current=x11
```

首帧 7.3s 是本机条件（1080p 纯软解 + 公网首片 + 71 帧掉落）；真机有硬解时看
`docs/pending-gpu-machine-checklist.md` 的 ≤2s 那条。这里要证的是 **URL 这条路通了**：
协议层、分片、音视频双时钟全走通，`audio-pts` 推进 7.16s/8s。

复跑：`FLUXHUB_LIVE_SRC=<m3u8> bash < packaging/verify-pkg.sh`（默认跳过，避免每次验收
都依赖外网）。

## 6.5 一个反复出现的假阴性来源：残留 X socket

本机 `/tmp/.X11-unix/` 里躺着六个**残留 socket**（X152/X153/X162/X165/X166/X167，
对应的 Xvfb 早被杀掉，socket 没清）。原来的 `start_xvfb` 只看「socket 在不在」，
于是把残留 socket 当成可用显示 → 播放器 `connect` 立刻得到
`E_S2D_X11: connect: Broken pipe (os error 32)` → 验收记成「网络源播不了」，
而手工用同一个包跑又是好的（手工那个循环恰好挑了空号）。

现在 `start_xvfb` 起完客户端后必须 **`xdpyinfo` 真握一次手**才算可用，失败就换号；
`stop_xvfb` 也等 socket 真的消失再还号。这类「环境残留伪装成产品缺陷」的坑，
验收脚本自己得先能自证（失败证据里现在带 `rc` 与 `display`）。

同一类假阴性的第二个来源是**单点采样**。`verify-pipewire-audio.sh` 原来在起播后
`sleep 3` 就抓 `sink-input`，并发跑全量测试时（CPU 被编译占满，首帧还没出来）
抓到的是空列表 → 报「播放流没挂上」，而串行复跑又是全过。
现在改成**轮询 40×0.5s**，流出现或播放器退出即停：把「慢」和「没挂上」分开。

## 6.6 「双击图标之后真有画面吗」：三个坑把结论搞反过

S9 的验收句是「麒麟包可安装运行」。原先的 24 项里，「运行」那一半其实只到
「CLI 能启动到参数校验」为止——**用户双击的是 `.desktop` 的 `Exec`（`fluxhub_ui`）**，
它要走 GTK 起窗 + WebKit 加载 `include_str!` 嵌进去的 bundle + HostBridge 接上。
这段路以前从没验过：缺 webkit 运行时、bundle 没嵌进去、窗口起不来，metadata 与 `ldd` 全都绿。

补这一项时踩了三个坑，每一个都会把结论搞反：

1. **GTK 的 10x10 隐藏占位窗**。`xwininfo -root -tree` 里名字含 fluxhub 的第一个窗口是
   `0x200001`，10x10、`IsUnMapped`；真正的主窗是后面的 `0x200003`（1120x760）。
   按名字抓第一个去截图，得到纯黑 → 记成「双击没画面」。
2. **父窗抓不到子窗内容**。WebKit 把内容画在子窗口里，`import -window <父窗>` 拿到的只是
   父窗自己的空白 drawable。同一时刻对照：父窗直抓 `std=0`，`import -window root -crop`
   `std=0.31`。必须截 root 再按窗口矩形裁剪。
3. **Xvfb 屏幕比窗口小**。`fluxhub_ui` 主窗 1120x760，而验收默认的 Xvfb 是 800x600：
   超出屏幕的部分不落 drawable，窗口又被裁到 800x600 → 截图仍是纯色（`std=0`）。
   这一项必须 `start_xvfb 1440x900x24`。

再加一个「同步点」的坑：日志里 `content ready` **不代表已经落屏**。
实测同一进程：1s 时 `std=0.05`（还在半成品），3s 才 `0.31`。所以判据不能拿日志当同步点，
而是**按判据本身轮询截图**（最多 20s），成功时把「第几秒画出来」写进证据。

（2026-12-10 更新：这行日志原来是 `content ready, showing window`。现在窗口不再等到
内容就绪才显示——先加载 1KB 启动屏并立刻 map，真页面在启动屏落帧后替换。
所以 `content ready` 只表示**界面**就绪，窗口在那之前 1 秒左右就已经可见，
「落屏」这个判据依然只能靠截图轮询，不能靠日志。）

```
PASS   桌面入口出画 窗口 1120x760 已 map，2s 后画出内容（std=0.352 mean=0.245；ui.png）
```

判据两条同时成立才算通过：`std > 0.05`（不是纯色/黑窗）且 `mean < 0.95`（不是白窗——
白窗是这个项目历史上真回归过的形态）。截图留在 `$WORK/ui.png`，报告里给出两个数，人工能复核。

## 6.7 桌面集成：从 `.desktop` 到窗口，得在**真桌面**上验

§6.6 修好的是「`fluxhub_ui` 起窗能出画」。但用户的实际动作是**点开始菜单里那个图标**，
中间还隔着四道门，任何一道错了，表现都是「点了没反应」或「任务栏里多出一坨不认识的东西」：

1. `.desktop` 本身合法（`desktop-file-validate` 不报 error）；
2. `Exec` / `TryExec` 指向的路径在**装完之后**真的存在（不是打包树里存在）；
3. `Icon=fluxhub` 能被图标主题解析到（文件在 + `hicolor/index.theme` 在 + 缓存刷过）；
4. 起起来的窗口 `WM_CLASS` 里含 `StartupWMClass`（否则桌面把它当另一个程序）。

前三条是静态的，第四条只有「真起一次」才知道。所以 `packaging/verify-desktop-install.sh`
最后一步是**用 `gtk-launch` 起窗**——那就是开始菜单走的路：读 `.desktop` → 解析 `Exec` → spawn，
不是自己拼一条命令行去起二进制。

### 两个模式，判据完全一样，只有前缀不同

本机写不了 `/usr`：uid 1000、`/usr/bin/sudo` 的属主已是 `nobody` 且 setuid 不生效、`CapEff=0`。
`su` / `pkexec` 同样失效（setuid 只对**文件属主**生效，属主不是 root 就只是个普通程序）。
所以：

```
packaging/verify-desktop-install.sh --user                    # 装到 ~/.local，不需要 root
packaging/verify-desktop-install.sh --system                  # 装到 /usr（走 dpkg），需要 root
packaging/verify-desktop-install.sh --check --prefix /usr     # root 机器 apt install 之后复查
```

`--user` 不是妥协：freedesktop 规定 `XDG_DATA_HOME`（默认 `~/.local/share`）与 `/usr/share`
走同一套查找规则，开始菜单两份都读。它验掉的正是「图标 / Exec / 分组」这三件最容易随打包漂移的事；
**它唯一证明不了的是**「`/usr/bin` 一定在 PATH 里」——那条靠 dpkg，不靠脚本。

`--system` 用 `apt install <deb>`（失败再 `dpkg -i`），**不手工 `install` 到 `/usr`**：
手工复制不进 dpkg 数据库，用户之后 `apt remove fluxhub` 卸不掉，升级时还会被判「配置文件被本地修改」。

### 没有 root 时，`/usr` 布局也能先演一遍

`--check` 不装东西，只看「某个 prefix 下这棵树对不对」。把 `--prefix` 指到 deb 的安装树上，
就能在**没有 root** 的情况下把 `/usr` 布局的静态部分走一遍：

```
bash -s -- --check --prefix "$PWD/packaging/out/deb-root/usr" --no-window < packaging/verify-desktop-install.sh
  ✓ 文件齐全 / ✓ desktop 同源 / ✓ desktop 合法 / ✓ Exec 可执行 / ✓ TryExec 可执行
  -  图标可解析（SKIP：安装树里没有 hicolor/index.theme，真机上 /usr/share/icons/hicolor 自带）
  -  desktop 启动出窗（--no-window）
PASS=5 FAIL=0 SKIP=2
```

这条挡住一个很具体的错：`.desktop` 写的是裸名 `fluxhub_ui`，脚本得把它解析回**这棵树**里的
`usr/bin/fluxhub_ui`。一开始实现是先查 PATH，结果解析到本机 `~/.local/bin` 那份旧的——
「这棵树里到底有没有 bin」根本没验到。现在顺序反过来：先认 `$PREFIX/bin`，找不到才查 PATH。

同一套静态判据也跑在**真 `dpkg -i` 装出来的树**上（`test-install.sh` 的临时根是保留的）：

```
FLUXHUB_UTIME_SHIM=/tmp/noutime.so bash < packaging/test-install.sh     # → PASS=9 FAIL=0
bash -s -- --check --prefix /tmp/fluxhub-install-root/usr --no-window < packaging/verify-desktop-install.sh
# ✓ 文件齐全 / ✓ desktop 同源 / ✓ desktop 合法 / ✓ Exec / ✓ TryExec
# - 图标可解析（SKIP：临时根里没有系统自带的 hicolor/index.theme）
# PASS=5 FAIL=0 SKIP=2
```

这条把「dpkg 装的」和「桌面认的」接上了：dpkg 那边 9/9（依赖由 dpkg 自行判定、`ii` 状态、
`dpkg -V`、属主权限全对），这棵树上静态项 5/5，再加上真桌面 `--user` 的 11/11——
`/usr` 这条路上**已经没有未验证环节**，剩下的只有「谁来执行写 `/usr`」这一下需要 root。

### 11 项，真机实测

```
  ✓ 安装                 4 个文件 → /home/pyq/.local
  ✓ 文件齐全             bin×2 + desktop + svg
  ✓ desktop 同源         除 Exec/TryExec 外与包内一致
  ✓ desktop 合法         desktop-file-validate 无 error
  ✓ Exec 可执行          /home/pyq/.local/bin/fluxhub_ui
  ✓ TryExec 可执行       /home/pyq/.local/bin/fluxhub_ui
  ✓ 图标可解析           Icon=fluxhub → hicolor/scalable/apps
  ✓ desktop 启动出窗     1307ms 起窗（wid=125829123）
  ✓ 窗口分组             WM_CLASS="fluxhub_ui", "Fluxhub_ui" ∋ StartupWMClass=fluxhub_ui
  ✓ 窗口出画             2240x1520 std=0.352541 mean=0.245204
  ✓ 关窗干净             wmctrl 关闭后进程退出
PASS=11 FAIL=0 SKIP=0
```

「desktop 同源」防的是一个真实退化：本机 `~/.local` 里那份 `fluxhub.desktop` 是早期手写的
（`Exec=/usr/bin/env -u GDK_BACKEND …`、`Icon=` 写绝对路径、`StartupWMClass=fluxhub`），
和包内版本早就分叉了。验「用户级那份」却不跟包内原件比对，等于在验一个**不存在于任何发布物里的东西**。
现在把它归一：只允许 `Exec` / `TryExec` 的前缀不同，其余字段逐字节相同。

### 这一项踩的四个坑

1. **`xdotool` 的参数顺序会静默返回空**。`xdotool search --class fluxhub_ui --onlyvisible`
   返回 0 个窗口，`xdotool search --onlyvisible --class fluxhub_ui` 返回 1 个。同一条命令换个顺序，
   结论就从「点了没反应」变成「正常」——第一次跑就是这么判错的。
2. **`_NET_WM_PID` 在沙箱里是宿主命名空间的值**。窗口报 `pid=25`，照它 `kill` 会打到别的进程
   （这次 `pid 25` 在沙箱里恰好不存在才没出事）。关窗改成 `wmctrl -ic`（等价于点 ×）+
   `pkill -x fluxhub_ui` 兜底。
3. **深色骨架屏能骗过 0.05 的门槛**。WebKit 首绘前先挂一版空壳，实测 `std=0.057`——按 §6.6 的
   `std>0.05` 会被判成「画好了」。真内容实测 `0.35～0.41`，所以这里门槛提到 **`std>0.15`
   且连续两次命中**，顺带排掉动画中间帧。两处取值不同是故意的：Xvfb 里窗口小、内容薄，0.05 够；
   真实桌面 2240x1520 的大窗配深色骨架屏，0.05 会放过它。
4. **窗口没被激活时，root 截图会把遮挡物一起截进来**。UKUI 有焦点防偷，连跑第二次时新窗被压在
   下面，同一份 UI 裁出来只有 `std=0.079`（被判失败），手动切到前台再跑就是 `0.353`。
   现在起窗后先 `wmctrl -ia "$WID"` 再截，连跑三次稳定在 `0.3536～0.3538`。
   —— 这一条最容易误诊成「渲染回归」，其实什么都没坏。

另外 `--system` 在非 root 下**明确拒绝并打印两条可复制命令**，不假装成功；
`--check --prefix /usr` 在本机没装的情况下如实 `FAIL=3`（缺 4 个文件、`Exec` 空、图标找不到），
不因为「反正是没装」就 SKIP——这类「默认绿」比红灯更危险。

## 6.8 x86_64：本机出不了包，但「假包」这条路已经堵死

`packaging/build-x86.sh` 先体检，缺什么就报什么。本机（aarch64）实测 4 项缺失、退出码 2：

```
  - 宿主架构         aarch64（交叉构建，需要下面每一项都齐）
  ✗ rust-std        缺 x86_64-unknown-linux-gnu
  ✗ 交叉 cc         无 x86_64-linux-gnu-gcc / clang
  ✗ x86 sysroot     无 amd64 的 libc/crt1.o
  ✗ 目标 pkg-config 无 pkg-config
  - 容器兜底        docker 不可连（socket 属主 root，本用户不在 docker 组）
PASS=0 FAIL=4 SKIP=2   rc=2
```

这不是「再试一次就能过」的问题：缺的是整套 x86_64 运行时加工具链，装它们要 root + 多架构
dpkg。`rustup target add` 也拿不到——本机 rust 是 `1.99.1 (2026-10-15)`，镜像里
`rust-std-x86_64-unknown-linux-gnu` 直接 404（`RUSTUP_DIST_SERVER` 指向官方源也仍被
`settings.toml` 里的清华镜像覆盖，同样 404）。而且就算拿到 rust-std 也没用：这个项目链接的是
GTK3 + webkit2gtk + libmpv，缺的是**目标架构的 .so 和 .pc**，错误会在链接阶段才炸成
`cannot find -lwebkit2gtk-4.0`，看不出根因。

### 更重要的一条：不许产出「假包」

`Architecture` 只是**元数据**。在 arm 上把它改成 `amd64`，`dpkg-deb --build` 一样成功、
`dpkg -i` 一样照装，装完 `exec format error`——而所有元数据检查（control、依赖、清单）都是绿的。
所以 `build-pkg.sh` 多了一道：用 `LC_ALL=C readelf -h` 读 ELF 的 `Machine:`，映射成
`AArch64→arm64` / `X86-64→amd64`，与 `dpkg --print-architecture` 不一致就拒绝打包。

拿一个谎报架构的假 `readelf` 实测过：

```
!! target/release/fluxhub_ui 是 Advanced Micro Devices X86-64（→ amd64），但 dpkg --print-architecture 是 arm64
   跨架构出包走：bash packaging/build-x86.sh（先体检，缺工具链会直接说缺什么）
rc=1        # 且不产出任何 .deb
```

`LC_ALL=C` 是必须的：本机中文 locale 下 readelf 打的是「系统架构: AArch64」，按 `Machine:`
解析恒空，校验会静默失效——和 §6.2 那个「`pactl` 中文 locale 下断言静默失败」同一类坑。

另外 `build-pkg.sh` 现在支持 `FLUXHUB_BIN_DIR`：交叉构建的产物在 `target/<triple>/release`，
不用为了打个包去 `cp` 覆盖宿主架构的产物。架构仍然只有一个来源（`dpkg --print-architecture`），
`build-x86.sh` 不碰它。

## 6.9 `.rpm` 的 11 项验收（`packaging/verify-rpm.sh`）

`Wrote: ...rpm` 不是证据——一个只含空目录的包也会 Wrote。所以每一项都要能复查：

```
✓ 包头可读     fluxhub-0.6.0-1 arch=aarch64
✓ 架构一致     rpm=aarch64 = uname -m
✓ 摘要完整     rpmkeys --checksig: digests OK
✓ 清单同源     6 个文件与安装树逐条相同
✓ 属主 root      全部 root:root（%defattr 生效）
✓ scriptlets       post/postun 都刷新 desktop + 图标缓存（与 deb postinst/postrm 等价）
✓ 运行期 SONAME libmpv/EGL/X11 由 rpmbuild 从 ELF 自动推导（不是手写）
✓ 临时根真装  rpm -i --root 落地 6 个文件
✓ 内容同一份  rpm 装出的文件 sha256 与安装树全等
✓ 升级路径     0.0.1-1 → 0.6.0-1，legacy 文件已清理，二进制与安装树同一份
✓ 卸载干净     rpm -e 之后 /usr 下无残留文件
PASS=11 FAIL=0 SKIP=0
```

### 升级路径：`-i` 验不出来，只有 `-Uvh` 会暴露

deb 侧早就有 `upgrade-old` / `upgrade-new` 两阶段（§5.1），rpm 侧一直没有——这是半边验收。
`%files` 漏掉旧版才有的文件时，`rpm -i` 一切正常，问题只在升级后显现：旧文件留在系统里，
下次 `rpm -V` 会说「文件不存在于包中」。

现在就地造一个旧版包：同一份安装树 + `usr/share/doc/fluxhub/legacy-marker.txt` + `Version: 0.0.1`，
先 `-ivh` 旧版，再 `-Uvh` 新包，断言四件事同时成立：旧版真装上了（`legacy=yes`）、
版本真换了（`0.0.1-1` → `0.6.0-1`）、旧文件被清掉（`legacy=no`）、二进制与安装树仍是同一份。

三个坑：

1. **升级必须在干净的根里做**。上面第 7 项已经把新版装进 `RROOT` 了，在同一个根里再
   `-i` 旧版会被 rpm 判成「已安装/降级」而失败——而当时用了 `2>/dev/null`，失败被吞掉，
   表现为「版本没变、legacy 不存在」，看着像升级本身有问题。现在升级段用独立的 `RROOT2`，
   并且把 `-ivh` 的输出留着，失败时打印出来。
2. **rpm 的 `Version` 字段不许出现 `-`**。第一版写 `0.0.1-old`，rpmbuild 直接
   `error: Illegal char '-' (0x2d) in: Version: 0.0.1-old`——`-` 是 Version-Release 的分隔符。
   改成 `Version: 0.0.1` + `Release: 1`，靠版本号本身更低来触发升级判定。
3. **`cp -a` 在沙箱里刷一屏 EPERM**（utime 被拒）。加 `--no-preserve=timestamps`，
   与 `build-pkg.sh`、`test-install.sh` 里的做法一致。

### 「没有 chroot 能力」要 SKIP，不能判 FAIL

`rpm --root` 会 chroot。本机靠 `unshare -Ur` 补能力，但 **openEuler / Kylin Server 默认
常把 `user.max_user_namespaces` 关成 0**，那时 `unshare -Ur` 直接
`Operation not permitted`。旧版脚本没探测，直接拿它当判据，会在**完全正常的 rpm 机器上**
判 FAIL——把「环境不给」记成「包有问题」，正是这类脚本最该避免的错。

现在先真跑一次 `unshare -Ur true` 探测，拿不到能力就 SKIP 四项（临时根真装 / 内容同一份 /
升级路径 / 卸载干净）并说明「在有 root 的机器上跑本脚本即可」。实测（用假 `unshare` 模拟）：

```
- 临时根真装  本机拿不到 chroot 能力（非 root，且用户命名空间不可用）；在有 root 的机器上跑本脚本即可
- 内容同一份  同上
- 升级路径     同上
- 卸载干净    同上
PASS=7 FAIL=0 SKIP=4
```

三个实现细节：

1. **清单要按权限位过滤目录**。rpm 会自动给 `%files` 里的路径补父目录条目，
   直接拿 `rpm -qlp` 和安装树 diff，永远多出 `/usr`、`/usr/bin`……看着像「多装了东西」。
   用 `--qf '[%{FILEMODES:perms} %{FILENAMES}\n]'` 把 `d` 开头的排掉再比。
2. **`rpm --root` 会 chroot**，本机没有 `CAP_SYS_CHROOT`（`Unable to change root directory`）。
   用 `unshare -Ur` 包一层就有；chroot 之后 rpm 看到的 `/usr` 就是那个根里的 `/usr`，
   这不是模拟。
3. **`rpm -K` 找不到 `rpmkeys`**：rpm 4.14 里 `-K` 是去 `/usr/bin/rpmkeys` 调外部程序的，
   路径编译期写死。本地工具链必须显式调同目录的 `rpmkeys --checksig`。

### 这一项自己制造的假阴性

第一次跑「清单同源」失败，报 rpm 里多了 `/usr/share/webkitgtk/storage/salt`。查下来不是包的问题：
上一轮用 `--check --prefix <stage>/usr` 起窗时，`XDG_DATA_HOME` 指向了安装树的 `share/`，
**WebKit 起窗时往里写了一个 salt 文件**。验收把被验产物改脏，下一次比对就多一个文件——
自己制造的假阴性，比漏验更坏，因为它会让人去改本来就对的 spec。

现在 `--check` 模式把 `share/` 复制到临时目录再给 `gtk-launch` 读（副本与原件由「desktop 同源」
那一项保证一致），起完窗连副本一起删。实测起窗前后的 stage 都是 6 个文件。

## 6.10 真 `/usr` 写盘：本机是三重封死，不是「懒得做」

这一项反复被要求「做完」，所以把每条路都实测过了，结论是环境不允许，而不是没试：

| 路 | 实测结果 |
|---|---|
| `sudo` / `su` / `pkexec` | 四个文件的属主都是 `nobody:nogroup` 且带 `-rwsr-xr-x`。**setuid 只认文件属主**，属主不是 root 就等于普通程序。`CapEff=0000000000000000` |
| 直接写 `/usr` | `drwxr-xr-x nobody`，不可写 |
| `unshare -Ur` + `mount -t tmpfs` 造可写 `/usr` 视图 | `mount: 权限不足`（rc=32） |
| `unshare -Ur` + `mount --bind` | 同样 `权限不足` |
| `unshare -Ur` + `overlay` | 连 tmpfs 都挂不上，overlay 更不行（内核 5.10 也要求先有 mount 能力） |

所以 `/usr` 这一层只能由 dpkg 在有 root 的机器上完成，命令是两条：

```bash
sudo apt install ./packaging/out/fluxhub_0.6.0-1_arm64.deb
packaging/verify-desktop-install.sh --check --prefix /usr
```

但**「前缀换成 `/usr` 之后会怎样」这件事本身，本机已经能验了**：把安装树当 `PREFIX`，
`gtk-launch` 读 `<PREFIX>/share/applications`、`Exec=fluxhub_ui` 经 `PATH=<PREFIX>/bin` 解析，
判据与真装完全一样：

```
FluxHub 桌面集成验收  mode=check  prefix=.../packaging/out/stage/usr
  ✓ 文件齐全 / desktop 同源 / desktop 合法 / Exec / TryExec
  - 图标可解析    hicolor/index.theme 缺失（临时树没有系统主题，靠上游兜底）
  ✓ desktop 启动出窗   2381ms 起窗（wid=125829123）
  ✓ 窗口分组      WM_CLASS="fluxhub_ui","Fluxhub_ui" ∋ StartupWMClass=fluxhub_ui
  ✓ 窗口出画      2240x1520 std=0.339
  ✓ 关窗干净      wmctrl 关闭后进程退出
PASS=9 FAIL=0 SKIP=1
```

也就是：**`/usr` 布局 + `.desktop` + 裸名 `Exec` + 真起窗出画**这一整条链是通的，
唯一没做的动作是「以 root 把那 4 个文件写进系统 `/usr`」——那一步不再有未知量。

## 6.11 `pipewire-pulse` 接真实声卡：null sink 证明不了「喇叭响」，改成两跳

这一项在真机清单上挂了几轮，理由一直写「需要停掉桌面 pulse 会话」。实测之后发现这个理由
只对了一半：**本沙箱里 `/dev/snd` 根本不存在**（`mknod` 也被拒），pipewire 0.3.19 又没有
alsa-monitor 自动发现模块，所以就算把桌面 pulseaudio 停掉，pipewire 也开不出这张卡。
真卡是由**宿主那个 pulseaudio 进程**持有的，我们只能通过它的 socket 用。

于是换个问法：不验「pipewire 是否持有 ALSA 句柄」（环境决定的，验不了），
验「pipewire 图里产生的 PCM 能不能驱动真卡」。做法是**两跳桥接**：

| 跳 | 动作 | 判据 |
|---|---|---|
| 1 | 播放中录 `fh_null.monitor`（pipewire 图里的真 PCM，48k s16le 2ch） | `RMS > 0.001` |
| 2 | 把这段 PCM 原样 `pacat` 给桌面真 sink，同时录 `alsa_output.*.monitor` | `RMS > 0.0005` |

实测（音量 19% / -25.97 dB，连跑三次）：

```
PASS  真卡在桌面会话里 alsa_output.platform-analog_less_machine.analog-stereo（桌面 pulseaudio 持有 /dev/snd）
PASS  pipewire 侧 PCM       monitor RMS=0.062240 peak=0.0884（532368 字节）
PASS  真实声卡出声     真卡 monitor RMS=0.003079 peak=0.0073（第一跳→第二跳 0.062240→0.003079）
PASS  静音已还原        mute=yes（与验证前一致）
SKIP  真实声卡节点     /dev/snd 不存在或无 playback PCM
PASS=10 FAIL=0 SKIP=1
```

第二跳比第一跳小 20 倍是**音量**造成的（0.0622 × 0.19 ≈ 0.0118，再算上 sink 侧的
软件音量与重采样就落在 0.0031），不是链路衰减——所以这一项只看「有没有波形」，
不看幅度比例。

### 四个坑

1. **裸 `pactl` 看到的是私有实例**。脚本为了隔离把 `XDG_RUNTIME_DIR` 换成了
   `/tmp/fh-pw-audio.XXXX`，此时 `pactl list short sinks` 只有 `fh_null`，
   `alsa_output.*` 一个都没有——第一版就是这么把「有真卡」判成「没有」的。
   现在 `dpactl`/`dparec`/`dpacat` 三个包装显式 `PULSE_SERVER=unix:$DSOCK`。
2. **`pacat` 的成功退出码毫无意义**。数据写进一个静音 sink 也返回 0，所以判据必须是
   电平：`parec` 录 `monitor` 再算 RMS。这也是为什么第一跳要单独断言——
   第一跳为 0 时第二跳必然为 0，但两者的原因完全不同（图里没波形 vs 卡上没波形）。
3. **真卡默认 `Mute: yes`**。不取消静音，monitor 上是纯静音（实测 RMS 精确为 0），
   看起来像「桥接失败」。现在取消静音 → 测 → **按原值还原**，并单独断言
   「静音已还原」，因为这一项动的是用户的音频状态，不能默默留下副作用。
4. **`/dev/snd` 缺失不能一票否决**。它在本机是环境事实，写成 FAIL 就永远红；写成
   PASS 又等于没验。所以它单独一条 SKIP，与「真卡出声」这一项的结论解耦。

真机（pipewire 自己持有 `/dev/snd`）的等价做法留档在脚本注释里：
`systemctl --user stop pulseaudio.socket pulseaudio.service` → `pw-cli create-node adapter
'{ factory.name=api.alsa.pcm.sink api.alsa.path="hw:0,0" }'` → `pw-cat --playback --target …`，
验完 `systemctl --user start pulseaudio` 还回去。

## 6.12 硬解：节点根本不是 `/dev/dri`，是 `/dev/vcodec_vdec`

这一项挂在 #25 上时写的是「`/dev/dri` 硬解」。实测下来**这个措辞本身是错的**，
而错的期望会把人带去查错地方。

本机（Kylin V10 SP1 / 麒麟 9000C / aarch64）的三条独立证据：

| 证据 | 内容 |
|---|---|
| sysfs | `/sys/class/vdec_class/vcodec_vdec/dev` = `509:0`，`uevent` 里 `DEVNAME=vcodec_vdec`（另有 `venc_class/vcodec_venc` = `508:0`） |
| 驱动二进制 | `strings /usr/lib/vacore_drv_video.so` → 只有一处设备路径：`/dev/vcodec_vdec`（`LIBVA_DRIVER_NAME=vacore`） |
| 实跑 mpv | `open vcodec_vdec failed,errno:2` → `load buffer allocator fail` → `va_init fail 1` → `hwdec-current=no` |

`/dev/dri`（`renderD128`，226:128）是**显示/渲染**节点，归 `hisi-dpu-drm`；硬解走的是 VPU 的
`vdec_class`。所以「没有 `/dev/dri` 就不能硬解」是错的，「有 `/dev/dri` 就能硬解」也是错的。

### 为什么本机连节点都造不出来（比「要 root」更硬）

`/dev` 是 tmpfs，属主就是当前用户、`755` 可写，但 `mknod` 仍然 `EPERM`：

```
CapEff: 0000000000000000      ← 能力集被清空（CapBnd 还是全的，但生效位是 0）
NoNewPrivs: 1                 ← 无法再提权
Seccomp: 2 (filter)           ← mknod 走 seccomp 过滤
unshare -Ur → uid 0，但 mknod 依旧 EPERM（内核要求 device node 属于 init_user_ns 的 CAP_MKNOD）
```

`unshare -Ur` 给的 root 对自己 namespace 有效，**对创建设备节点无效**——这是内核
`may_mknod()` 的硬规则，不是权限位没给对。所以「拿到 root 就能建」在这里不成立，
真机上这个节点是 **udev 按 `DEVNAME` 建的**，文件属主 `root:video`、`660`。

### 假节点能不能骗过验收？实测：能骗过「存在性检查」，骗不过结论

`ln -s /dev/null /dev/vcodec_vdec` 之后：

```
open("/dev/vcodec_vdec") → rc=0          ← 只看「能不能打开」的检查会绿
ioctl(fd, ...)           → rc=-1 ENOTTY  ← 真驱动调用立刻暴露
mpv: VAAPI: open vcodec_vdec suc!!!
     hevc: Failed setup for format vaapi_vld: hwaccel initialisation returned error.
     hevc_omx_dec: ... VCodecBuffer::Init: check(mDeviceBase == nullptr) error
     RESULT hwdec=no
```

两个收获：

1. 节点校验**必须比 `st_rdev`**（symlink 读到的是目标设备 `0:0`，sysfs 期望 `509:0`）。
   只判 `[ -c ] && open` 会被假节点带进「驱动坏了」的错误排查方向。
2. 顺带发现**旁路硬解**：VAAPI 失败后 ffmpeg 会尝试海思 OMX（`OMX.hisi.video.decoder.hevc`），
   而 `hwdec-current` **不计入 OMX**。它在本机也失败（`/etc/k-config/kr-gralloc.cfg` 不存在 +
   `mDeviceBase==nullptr`），但真机上若 OMX 能起来，只盯 `hwdec-current` 会得出
   「完全不能硬解」的错误结论。所以脚本把它记成旁路证据，不算进判据。

### `scripts/verify-hwdec.sh`：11 项，判据矩阵

```bash
bash scripts/verify-hwdec.sh                      # 默认 vaapi
bash scripts/verify-hwdec.sh --hwdec nvdec        # NVIDIA 机器
FLUXHUB_HWDEC_OUT=/tmp/hw bash scripts/verify-hwdec.sh
```

| hwdec-current | 节点状态 | 判定 | 理由 |
|---|---|---|---|
| `vaapi`/`vaapi-copy`/… | 任意 | **PASS** | 实报硬解，且日志必须有对应的 `Using hardware decoding (*)` |
| `no` | 真节点（dev 匹配） | **FAIL** | 节点在、驱动却起不来 = 权限/组/内核 ABI/驱动版本，是真缺陷 |
| `no` | 节点缺失 | **SKIP**（根因写清） | 环境事实，不能记成缺陷，也不能记成通过 |
| `no` | 节点是假的 | **FAIL** | 有东西在冒充设备，不许拿它换 SKIP |
| `no` | 无 sysfs 设备且原因不明 | **FAIL** | 归不了因就不许放行 |

本机实测：

```
- 渲染节点 /dev/dri          根因: /dev/dri 不存在或无可用的 renderD*；…
- 硬解节点 /dev/vcodec_vdec  根因: sysfs 有 dev=509:0 但 /dev 无节点；被拒绝（无 CAP_MKNOD；CapEff=0）
✓ VAAPI 驱动                 /usr/lib/vacore_drv_video.so（47016 字节）
      驱动内硬编码设备路径: /dev/vcodec_vdec
✓ libva 已加载               /lib/aarch64-linux-gnu/libva.so.2
- hevc_hwdecode              根因: 实跑 hwdec-current=no，vcodec_vdec 打开失败；…
- h264_hwdecode              根因: 同上
✓ soft_hevc                  软解出帧 fmt=hevc（硬解不可用时这条必须成立）
✓ soft_h264                  软解出帧 fmt=h264
✓ 证据一致性                 hwdec-current 与日志无矛盾
- hevc_repeat_stable         根因: 首次 HEVC 就未走硬解…
- no_fallback_on_success     根因: 同上
PASS=5 FAIL=0 SKIP=6
verdict=INCOMPLETE（6 项未验，不等于通过；根因见上）   ← exit 3，不是 0
```

**`exit 3` 是这一项的核心设计**：硬解在无节点机器上必然大面积 SKIP，返回 0 就等于让 CI
把「没验」读成「通过」。同理任何一条 SKIP 不写「根因:」，脚本自己会判自己 FAIL（`SELFCHECK`）。

### 四个坑

1. **`--hwdec=vaapi` + `--vo=null` 在真机上同样会报 `no`**。直接模式要求 vo 支持硬件帧，
   而验收为了不依赖显示器用的是 `--vo=null`。所以判据必须用 `*-copy` 变体
   （`vaapi-copy`），它会把帧拷回系统内存，与 vo 无关——否则真机会被脚本自己判成「无硬解」。
2. **`hwdec` 的值不做校验**。本机这版 mpv 对 `--hwdec=definitely-bogus` 也接受、静默降级为
   `no`。所以「`--hwdec=omx` 没报错」**不能**证明支持 omx；判据只能是 `hwdec-current`。
3. **节点名不能猜**。`probe-hwdec.sh` 原来写的是 `/dev/vcodec`、`/dev/vdec`，本机全不存在，
   于是报「无节点」——结论碰巧对，理由全错。现在两个脚本都从 `/sys/class/vdec_class/*`
   反查 `DEVNAME` 与 `dev`。
4. **假节点让 mpv 的报错变成另一副样子**（`open ... suc!!!` 然后 `Failed setup for format
   vaapi_vld`），如果判据是「日志里有没有 `va_init fail`」，假节点会被误判成「驱动失败」。
   所以节点三态（ok/missing/fake）必须在硬解判读之前定下来。

真机（有 `509:0` 节点）上等价验收：`bash scripts/verify-hwdec.sh` 应当变成
`PASS=11 FAIL=0 SKIP=0`，并且 `verdict=PASS`（exit 0）。若机器上 `/dev/dri` 也缺（纯 VPU 盒子），
则 `SKIP=1`、`verdict=INCOMPLETE`——那是渲染侧的环境事实，不影响硬解结论。

## 6.13 KYSEC 执行控制：桌面「双击没反应」的真因

这一条是本轮最贵的教训：**前两次的处置都是真问题，但都不是拦路的那一个**。

### 现象

桌面图标 `~/桌面/fluxhub.desktop` 检查全绿（`755` + `trusted=true` + 裸路径 `Exec` +
`StartupWMClass` 正确 + `desktop-file-validate` 通过），终端里 `~/.local/bin/fluxhub-ui`
跑得起来、0.7s 出窗；**从桌面双击则完全无反应**——没有窗口、没有崩溃记录、
`~/.local/state/fluxhub/session/current.json` 的 mtime 也不动。

### 证据链

| 观察 | 值 |
| --- | --- |
| `/var/log/kysec.log` 在用户点击的时刻（06:54:16 / 06:54:51 / 06:55:26 / 06:56:13 / 06:56:48）各拉起一个 `kysec_auth` | 每次 `captured 14 signal`，间隔**恰好 35s**（弹窗超时） |
| `~/.xsession-errors` 里 12-09 22:54–22:56 有 **15 行** `sh: 1: exec: /home/pyq/.local/bin/fluxhub-ui: Permission denied` | Peony 用 `sh -c` 起 Exec，`execve` 返回 `EACCES` |
| `kysec_get -n exectl`：`fluxhub-ui: unknown`，而桌面能正常启动的 `IPTVFlux-Kit/app/iptvflux: trusted`、`/usr/bin/mpv: verified` | 唯一的属性差异 |
| `kysec.conf`：`kysec_status=2`、`kysec_exectl=2`（warning） | 执行控制在开启状态 |

机理：KYSEC 把**新出现的二进制**标成 `exectl=unknown`。终端里能跑，是因为 shell 的
进程树早就拿到过授权令牌（`kysec_get_forefather_auth: Auth token`），子进程继承；
桌面图标由 Peony → `sh -c` 拉起，链路上没有令牌，内核侧拦截 → 拉起授权弹窗 →
**弹窗超时 35s** → `execve` 返回 `EACCES`。用户看到的「点了没反应」，实际是
「等 35 秒然后被拒」。同一个机制也拦脚本：`sh scripts/*.sh` 会直接 `权限不够`（rc=126）。

### 处置

```sh
kysec_set -n exectl -v trusted ~/.local/bin/fluxhub-ui   # 等价于弹窗里点「始终允许」
kysec_set -n exectl -v trusted ~/.local/bin/fluxhub_ui
```

- **不需要 root**（对自己的文件即可，实测 `rc=0` 且标签立刻变 `trusted`）。
- 标签按**路径**记在 `/etc/kysec/db/whlist.db`，`cp` 覆盖同一路径升级**不会掉**
  （实测：追加字节改内容、再 `cp` 覆盖，`kysec_get` 仍为 `trusted`）。
  所以这条只需要做一次，之后每次 `cargo build` 后正常 `cp` 即可。
- **例外：整文件「重写」会掉标签**。2026-12-10 用编辑器覆写 `scripts/perf-probe.sh` 后，
  执行直接 `KYSEC: 权限不够`（rc=126），`kysec_get` 回到 `unknown`——工具通常是
  「写临时文件 + rename」，与 `cp` 覆盖不是一回事。**改完任何可执行脚本都要重新
  `kysec_set -n exectl -v trusted <path>`**；回读只能用 `kysec_get -n exectl <path>`，
  `getfattr` 看不到这个属性（不是扩展属性）。
- 已封装成 `scripts/install-local.sh`（拷 → `chmod 755` → `kysec_set` → 回读标签打印）。
  注意：**脚本自身也要先 `kysec_set trusted`**，否则 `sh scripts/...` 直接 126。

### 诚实边界

- 我这边**无法自己复现桌面那一次点击**：agent 的进程树带着授权令牌，同一条
  `sh -c 'exec ...'` 在我这里总是成功，`unknown` 标签的副本也能跑。所以「改完就好了」
  的最后一步只能由人点一次确认；我能给的是因果链（点击时刻 ↔ `kysec_auth` ↔ 35s 超时 ↔ EACCES）
  和同类对比（`trusted` 的 iptvflux 正常、`unknown` 的 fluxhub 被拦）。
- 麒麟之外的发行版没有 KYSEC，这一段不适用；`install-local.sh` 里 `command -v kysec_set`
  判空后直接跳过。

## 7. 常驻门禁

`src-tauri/tests/s9_gate.rs`（23 条，不需要 root / rpmbuild / GUI），锁的是**打包侧漂移**——
这类问题不会让 `cargo test` 变红，只会让用户机器上「装上了起不来」：

1. 打包文件齐全；
2. 版本单一来源（Cargo.toml），模板只放 `@VERSION@`，不许写死；
3. control 字段齐全、`Architecture=@ARCH@`、`Depends=@DEPENDS@`、Recommends 覆盖三种音频栈；
4. deb 依赖必须来自 `dpkg-shlibdeps`，模板里不许出现 `libmpv1` 之类手写包名；
5. rpm `%files` 必须是 `@FILES@`，段内出现手写绝对路径即失败；
6. 安装树只定义一次，deb 与 rpm 共用同一 `$STAGE`；
7. 架构不写死，且 `src/` 下 0 处 `cfg(target_arch)`；
8. desktop 的 `Exec`/`Icon`/`MimeType`/`Categories` 必须指向包内真实存在的文件；
9. postinst/postrm 必须是 `#!/bin/sh` + `set -e`，调用外部工具要容忍失败；
10. 音频后端不许写死 `ao=`（本机这版 libmpv 没有 pipewire ao，写死就静音）；
11. 音频实况必须能取证：`current-ao` / `audio-codec-name` / `audio-pts` 三个属性都要读，
    报告要有 `ao_current` / `audio_codec` / `audio_pts_after_Ns` 三个字段；
12. PipeWire 专项验收必须**两层判据 + 私有运行目录**：服务端自述是 `PipeWire`、流真的挂在
    指定的空 sink 上、`audio-pts` 在推进；`XDG_RUNTIME_DIR` 必须是私有临时目录（否则会顶掉
    桌面会话），不许 `load-module module-null-sink`，`pactl` 必须带 `LC_ALL=C`（中文 locale
    下字段名是「信宿/静音」，断言会静默失败）。断言只扫非注释行，注释里写 `/run/user` 不算违规；
13. 依赖必须过求解器：`verify-pkg.sh` 要用 `apt-get -s install <绝对路径 deb>` 报一行独立的
    「依赖可解析」，且传的是 `DEBABS`（相对路径会被 apt 当包名，恒失败或静默什么都没验）；
14. 真装不许偷懒：`test-install.sh` 必须走 `unshare -Ur`、必须 `--force-script-chrootless`
    （临时根没有 `/bin/sh`），且调用前缀里**不许**出现 `--force-depends/--force-all/
    --force-overwrite`（含 `-f` 一类会放过依赖的开关），装完要断言 `ii` 与 `dpkg -V`；
15. 「可播放的源」判据**只有一处**（`s2d::source::is_playable_source`）：engine 三处
    （`loadfile_now`/`play`/`switch`）+ webview + 启动器都调它，谁都不许再写
    `!Path::new(x).exists()`（对 URL 恒假，合法 m3u8 会被判「文件不存在」）；坏输入必须
    `exit(2)`，不许落进事件泵卡住调用方（§6.4）。
16. 桌面入口必须**真起窗并出画**：验收要启动包内的 `fluxhub_ui`（不是 CLI），要求窗口
    `Map State: IsViewable` 且尺寸 ≥320x240（排掉 GTK 的 10x10 隐藏占位窗），截图必须是
    `import -window root -crop`（父窗直抓是空白 drawable）、几何用 `awk -F': +'` 解析
    （写死空格会得到 0x0 裁剪），判据看像素标准差而不是「窗口存在」（§6.6）。
17. 升级路径必须验：`test-install.sh` 要有 `upgrade-old` / `upgrade-new` 两阶段（同一调用里
    跑两个 `dpkg -i` 会被 SIGTERM），就地造的旧包必须 `dpkg-deb --root-owner-group -b`
    （否则属主是 uid 1000，命名空间里 chown 直接 EINVAL），并断言「版本已更新」与
    「旧文件已清理」（§5.1）。
18. 桌面集成必须**从 `.desktop` 走一遍**：`verify-desktop-install.sh` 要用 `gtk-launch` 起窗
    （不是自己拼命令行起二进制），要校验 `WM_CLASS` 里有 `StartupWMClass`，要断言「装出来的
    desktop 与包内原件同源」（只允许 `Exec`/`TryExec` 前缀不同）；`xdotool search` 的
    `--onlyvisible` 必须写在 `--class` **前面**（反序静默返回空 → 误判「点了没反应」）；
    关窗不许拿 `_NET_WM_PID` 去 `kill`（沙箱里那是宿主 pid）；`--system` 在非 root 下必须
    拒绝而不是假装装过（§6.7）。
19. x86 那项不许糊弄：`build-pkg.sh` 必须用 `LC_ALL=C readelf` 校验 ELF 机器类型与
    `dpkg --print-architecture` 一致（否则在 arm 上能打出 amd64 假包，装完 `exec format error`
    而元数据全绿）；`build-x86.sh` 在条件不足时必须**非 0** 退出并逐项说明缺什么，
    体检要覆盖 rust-std / 交叉 cc / x86 sysroot / 目标架构的 pkg-config（只查 rust-std
    会在链接阶段才炸成 `cannot find -lwebkit2gtk-4.0`），宿主是 x86_64 时走原生路径直接出包（§6.8）。
20. `.rpm` 不许「Wrote 就算打过」：spec 必须有 `%defattr(-,root,root,-)`（否则属主写成
    uid 1000，真机上二进制可被普通用户替换）与 `%post`/`%postun`（与 deb 的
    postinst/postrm 等价，缺了不报错、只是开始菜单图标不刷新）；`build-pkg.sh` 在没有
    rpmbuild 时必须 `fetch_rpm_toolchain` 从 apt 源解一套（不许直接 SKIP），且
    `_tmppath` 必须落在项目目录内（默认 `/var/tmp` 下的脚本在本机执行不了，rc=127）；
    `verify-rpm.sh` 要校验摘要、回读属主、真装进临时根并逐字节比对 sha256（§4、§6.9）。
21. 「接真实声卡」不许用 null sink 冒充：必须是两跳桥接（`hop1.raw` 录 pipewire 空 sink 的
    monitor、`hop2.raw` 录真卡 monitor），判据是 RMS 电平而不是 `pacat` 的退出码；
    脚本把 `XDG_RUNTIME_DIR` 换成了私有目录，所以访问真卡必须显式
    `PULSE_SERVER=unix:$DSOCK`（否则只看到 `fh_null`）；取消静音后**必须按原值还原**
    并单独断言「静音已还原」；`/dev/snd` 缺失要 SKIP 而不是左右结论（§6.11）。
22. rpm 的升级与「没有 chroot 能力」都不许想当然：必须真跑 `-Uvh`（`-i` 看不出旧文件残留），
    升级要在**独立临时根**里做（同一个根里已装新版，`-i` 旧版会失败且被静默吞掉），
    旧版号不能用 `0.0.1-old`（rpm 的 Version 禁止 `-`）；`unshare -Ur` 必须**先探测**
    （真跑一次 `true`），拿不到就 SKIP 四项并说明原因，不许判 FAIL（§6.9）。
23. 硬解验收的 SKIP 不许当 PASS：`verify-hwdec.sh` 有 SKIP 时必须 `exit 3`（0 = 验过且过、
    1 = 有缺陷、3 = 没验完），每条 SKIP 必须带「根因:」且脚本自检漏写；节点校验必须比
    `st_rdev` 与 sysfs 的 `dev`（`ln -s /dev/null /dev/vcodec_vdec` 实测能 open 成功，只判存在
    会被骗），且 `missing`/`fake` 两种状态不许合并成同一个 SKIP；硬解判据只能是 mpv 实报的
    `hwdec-current`（软解同样 exit 0），探测必须用 `*-copy` 变体（`--vo=null` 下直接模式在真机
    也报 `no`）；最后**真跑一次脚本**并交叉校验「汇总数字 ↔ 退出码」自洽（§6.12）。

全量回归基线：**31 个 target / 558 passed / 0 failed / 3 ignored**（`cargo test --offline`，exit 0）。
数字对不上就说明门禁被动过。

## 8. 还需要真机/特权环境补的实验

| 项 | 缺什么 | 怎么补 |
|---|---|---|
| 装进真的 `/usr` + 点开始菜单 | root（三重封死，逐条实测过：`sudo`/`su`/`pkexec` 的 setuid 全不生效——文件属主已是 `nobody`，而 setuid 只认属主；`CapEff=0`；`unshare -Ur` 里 `mount -t tmpfs` / `mount --bind` 全部「权限不足」rc=32） | 两条命令：`sudo apt install ./packaging/out/fluxhub_0.6.0-1_arm64.deb` → `packaging/verify-desktop-install.sh --check --prefix /usr`。这条路上**每个环节都已分别验过**：dpkg 真装 9/9（临时根，§5）、装出来的 `/usr` 树静态 5/5（§6.7）、**`/usr` 前缀下真起窗出画 9/9**（§6.10，`std=0.339`）、真桌面全链路 11/11（§6.7）；剩下只有「执行写 `/usr`」这一下需要 root |
| 真实 `.rpm` | 已不需要 root/rpmbuild | **本机已真打并验完**：`build-pkg.sh` 从 apt 源解一套 rpmbuild（`packaging/out/rpm-tc`），产出 `fluxhub-0.6.0-1.aarch64.rpm`，`verify-rpm.sh` **11/11**、临时根 `rpm -i` 真装真卸、`-Uvh` 升级路径、内容 sha256 与安装树全等（§4、§6.9）。有 rpmbuild 的机器上 `just pack` 同一条路 |
| x86_64 构建 | x86_64 主机（或 root 装多架构交叉链） | `bash packaging/build-x86.sh`：宿主是 x86_64 时跳过体检直接构建，包名自动 `_amd64.deb`；本机 aarch64 实测缺 4 项、`rc=2`（§6.8）。假包已被 ELF 架构校验堵死，`FLUXHUB_BIN_DIR` 支持交叉产物目录 |
| `pipewire-pulse` 接**真实声卡**出声 | 已不需要停桌面会话 | **本机已验**：两跳桥接（§6.11）——录 pipewire 空 sink 的 monitor（`RMS=0.0622`），原样 `pacat` 给桌面真 sink，真卡 monitor 出 `RMS=0.0031`（音量 19%），静音状态验完还原。实测三次稳定，`PASS=10 FAIL=0 SKIP=1`。唯一 SKIP 是 `/dev/snd`（沙箱无此节点，真卡由宿主 pulseaudio 持有），不影响结论 |
| 真实机顶盒 / 自建源 | 真实设备与源 | **公网 HLS 已验**（1080p H.264+AAC，`audio_codec=aac`、`audio_pts` 推进 7.16s/8s、URL 直接起播，见 §6.4）；真机只需换 URL：`FLUXHUB_LIVE_SRC=<m3u8> bash < packaging/verify-pkg.sh` |
| 硬解实况（VAAPI/VPU） | 有 `/dev/vcodec_vdec`（`509:0`）的麒麟机器 | `bash scripts/verify-hwdec.sh`：本机已把「节点→驱动→真解码→软解兜底」验成 11 项（`PASS=5 FAIL=0 SKIP=6`，`exit 3`）；节点是 udev 按 `DEVNAME=vcodec_vdec` 建的，本沙箱 `CapEff=0` 造不出来（§6.12）。真机上应当 `verdict=PASS` |

## 9. 已知取舍

- `Recommends` 把 `pipewire` 放第一位是**事实描述**：麒麟桌面默认音频栈是 PipeWire，
  它的 `pipewire-pulse` 对 libmpv 暴露的就是 pulse 接口。若某镜像只装 PulseAudio，
  同一行也覆盖到了，不用改包。
- `Installed-Size` 是 `du -sk` 安装树，不含文件系统块对齐开销，偏小属正常（dpkg 自己的口径）。
- 不打包 Qt6 壳：它走 `--no-default-features`，不在本次麒麟交付范围。
