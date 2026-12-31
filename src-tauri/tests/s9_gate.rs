//! S9 门禁（WBS S9「麒麟适配」）：ARM64/X86 构建、PipeWire、解码降级、deb/rpm。
//!
//! 验收标准只有一句「麒麟包可安装运行」。这句话真正会被打穿的方式不是编译不过，
//! 而是**打包侧漂移**：版本号写了两处、依赖手抄、deb 与 rpm 装的文件不一样、
//! 桌面入口指向不存在的二进制。这些都不会让 `cargo test` 变红，也不会让
//! `dpkg-deb -b` 报错，只会在用户机器上表现为「装上了但起不来」。
//!
//! 所以本门禁只锁这几条不变量（都是纯文件/纯逻辑，不需要 GUI、不需要 root、
//! 不需要 rpmbuild）：
//!
//! 1. 版本号单一来源（`src-tauri/Cargo.toml`），两个模板都只放占位符；
//! 2. deb 的 `Depends` 由 `dpkg-shlibdeps` 从真实 NEEDED 算，不手抄；
//! 3. 安装树只有一份，deb 与 rpm 都从 `$STAGE` 取；rpm 的 `%files` 由构建脚本
//!    从安装树注入（写成 `@FILES@`），不允许手写路径；
//! 4. 架构不写死：模板用占位符，`src/` 下没有 `cfg(target_arch)` 分支；
//! 5. 桌面入口的 `Exec`/`Icon` 指向包内真实存在的文件（麒麟开始菜单能不能点开）；
//! 6. 音频不写死 `ao=`：麒麟上 PipeWire 通过 pulse 兼容层供声，写死 pipewire
//!    会在没有 pipewire ao 的 libmpv 上直接静音（本机这版就没有）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("读不到 {}：{e}", p.display()))
}

fn exists(rel: &str) -> bool {
    root().join(rel).is_file()
}

/// 解析 Debian control 风格的 `Field: value`（续行以空格开头，这里用不到续行）。
fn control_fields(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            // 只在字段名合法时收（避免把描述里的 "Video is rendered through..." 当字段）
            if k.is_empty() || k.contains(' ') {
                return None;
            }
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

#[test]
fn packaging_files_are_all_present() {
    for rel in [
        "packaging/build-pkg.sh",
        "packaging/verify-pkg.sh",
        "packaging/verify-desktop-install.sh",
        "packaging/build-x86.sh",
        "packaging/verify-rpm.sh",
        "packaging/rpm/fluxhub.spec.in",
        "packaging/fluxhub.desktop",
        "packaging/fluxhub.svg",
        "packaging/deb/control.in",
        "packaging/deb/postinst",
        "packaging/deb/postrm",
        "packaging/deb/copyright",
    ] {
        assert!(exists(rel), "S9 打包缺文件：{rel}");
    }
}

#[test]
fn version_has_a_single_source() {
    // 内核 crate 属于根 workspace：版本号只落在根 Cargo.toml 的 [workspace.package]，
    // src-tauri/Cargo.toml 必须继承，不能再硬编码第二份。
    let crate_cargo = read("src-tauri/Cargo.toml");
    assert!(
        crate_cargo.lines().any(|l| l.trim() == "version.workspace = true"),
        "src-tauri/Cargo.toml 必须使用 version.workspace = true（单源在根 Cargo.toml）"
    );
    let root_cargo = read("Cargo.toml");
    let mut in_workspace_pkg = false;
    let version = root_cargo
        .lines()
        .find_map(|l| {
            let t = l.trim();
            if t == "[workspace.package]" {
                in_workspace_pkg = true;
                return None;
            }
            if in_workspace_pkg && t.starts_with('[') {
                in_workspace_pkg = false;
            }
            if in_workspace_pkg {
                t.strip_prefix("version = \"")
                    .and_then(|rest| rest.split('"').next())
            } else {
                None
            }
        })
        .expect("Cargo.toml [workspace.package] 里找不到 version");
    assert!(version.split('.').count() >= 2, "版本号形状可疑：{version}");

    let script = read("packaging/build-pkg.sh");
    assert!(
        script.contains("Cargo.toml") && script.contains("workspace\\.package"),
        "build-pkg.sh 必须从根 Cargo.toml [workspace.package] 取版本，否则版本会有第二个来源"
    );

    // 模板里不许出现具体版本号：一旦有人写死，改 Cargo.toml 就漏改这里。
    for tpl in ["packaging/deb/control.in", "packaging/rpm/fluxhub.spec.in"] {
        let text = read(tpl);
        assert!(text.contains("@VERSION@"), "{tpl} 必须用 @VERSION@ 占位");
        assert!(
            !text.contains(&format!("{}", version)),
            "{tpl} 里写死了版本 {version}；应只用 @VERSION@"
        );
    }
}

#[test]
fn deb_control_declares_what_an_installable_package_needs() {
    let f = control_fields(&read("packaging/deb/control.in"));
    for key in [
        "Package",
        "Version",
        "Architecture",
        "Maintainer",
        "Installed-Size",
        "Depends",
        "Section",
        "Priority",
        "Description",
    ] {
        assert!(f.contains_key(key), "control.in 缺字段 {key}");
    }
    assert_eq!(f["Package"], "fluxhub");
    assert_eq!(f["Architecture"], "@ARCH@", "架构必须由构建机注入");
    assert_eq!(
        f["Depends"], "@DEPENDS@",
        "Depends 必须是占位符（由 dpkg-shlibdeps 填）；手写就会与真实 NEEDED 漂移"
    );
    // 麒麟上三种音频栈都可能存在，缺一不可。
    let rec = f.get("Recommends").map(|s| s.as_str()).unwrap_or("");
    for stack in ["pipewire", "pulseaudio", "libasound2"] {
        assert!(
            rec.contains(stack),
            "Recommends 应覆盖 {stack}，实际：{rec}"
        );
    }
}

#[test]
fn deb_depends_are_derived_from_real_sonames() {
    let script = read("packaging/build-pkg.sh");
    assert!(
        script.contains("dpkg-shlibdeps"),
        "deb 依赖必须用 dpkg-shlibdeps 从二进制真实 NEEDED 推导"
    );
    assert!(
        script.contains("shlibs:Depends="),
        "要截取 dpkg-shlibdeps 的 shlibs:Depends 输出，否则拿到的是调试信息"
    );
    // 反向断言：不许把包名手写进 control 模板（出现过就会覆盖占位符）
    let control = read("packaging/deb/control.in");
    for hand in ["libmpv1", "libegl1", "libx11-6"] {
        assert!(
            !control.contains(hand),
            "control.in 手写了依赖 {hand}；应由 dpkg-shlibdeps 生成"
        );
    }
}

#[test]
fn depends_are_resolvable_by_a_clean_solver() {
    // dpkg-shlibdeps 保证的是 soname → 包名的映射对，不保证「装得上」：
    // 目标发行版里包名变了（麒麟上 libmpv1 / libmpv2 就是两个包）或版本约束满足不了，
    // 只有依赖求解器能发现。开发机上库都在，这类问题永远看不出来。
    let script = read("packaging/verify-pkg.sh");
    assert!(
        script.contains("apt-get") && script.contains(" -s install "),
        "verify-pkg.sh 必须用 `apt-get -s install <deb>` 证明依赖可解析，而不只是 ldd 过"
    );
    assert!(
        script.contains("依赖可解析"),
        "依赖可解析要单独占一行证据，混在「运行时依赖」里就没人看了"
    );
    // apt 只把带路径分隔符的参数当文件，且必须是绝对路径：相对路径会退化成按包名去仓库找。
    assert!(
        script.contains("DEBABS") && script.contains("install \"$DEBABS\""),
        "模拟安装必须传绝对路径，否则 apt 会把 packaging/out/x.deb 当包名"
    );
}

#[test]
fn real_dpkg_install_runs_without_root() {
    // 「装得上」不能只靠 ldd + 解包推断：depends 的版本约束要由 dpkg 自己判，
    // postinst/postrm 要真被执行，dpkg 数据库要真的记成 ii。
    // 本机没有 root，所以走用户命名空间 —— 但**不许**用 --force-depends 绕过依赖检查，
    // 那等于把这条验收的意义抹掉。
    let s = read("packaging/test-install.sh");
    // 只看被执行的代码行：脚本注释里写着「不许用 --force-depends」不算违规。
    let code: Vec<&str> = s
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    assert!(
        s.contains("unshare -Ur"),
        "test-install.sh 必须用 `unshare -Ur` 造临时 root（本机 sudo 缺 setuid）"
    );
    assert!(
        !code.iter().any(|l| l.contains("--force-depends")),
        "不许用 --force-depends：依赖满不满足必须让 dpkg 自己判"
    );
    // 真正要盯的是 dpkg 的调用方式：DPKGX 是唯一的调用前缀。
    // 允许 --force-script-chrootless（临时根里没有 /bin/sh，这是 dpkg 官方的解法），
    // 但不许出现放过依赖/覆盖冲突的 force。
    let dpkgx = code
        .iter()
        .find(|l| l.starts_with("DPKGX="))
        .expect("test-install.sh 里应有统一的 DPKGX 调用前缀");
    for forbidden in [
        "--force-depends",
        "--force-all",
        "--force-overwrite",
        "--force-badpath",
    ] {
        assert!(
            !dpkgx.contains(forbidden),
            "dpkg 调用前缀里出现了 {forbidden}：那会把「装不上」变成「假装装上了」"
        );
    }
    assert!(
        dpkgx.contains("--force-script-chrootless"),
        "临时根里没有 /bin/sh，postinst 必须走 dpkg 官方的 chrootless 模式"
    );
    assert!(
        s.contains("--force-script-chrootless") && s.contains("DPKG_ROOT"),
        "维护脚本要在当前环境跑（临时根里没有 /bin/sh），走 dpkg 官方的 chrootless 模式"
    );
    // 装与卸必须分两次调用：同一个进程组里「装完立刻删」在本沙箱会被安全策略终止，
    // 而且卸载本来就该是独立一步（真实用户也不会同一条命令装完就删）。
    assert!(
        s.contains("remove") && s.contains("INSTALL_ROOT"),
        "卸载要作为独立子命令，并复用同一个临时根"
    );
    assert!(
        s.contains("ii") && s.contains("dpkg -V"),
        "装完至少要断言 dpkg 的 ii 状态与 md5sums（dpkg -V）"
    );
    // 反向断言：临时根不许是 / 或 /usr —— 这个脚本会 rm -rf 它
    assert!(
        !s.contains("/usr/lib/dpkg") && !s.contains("R=/"),
        "临时根不能指向系统路径"
    );
}

#[test]
fn rpm_file_list_is_injected_from_the_install_tree() {
    let spec = read("packaging/rpm/fluxhub.spec.in");
    assert!(
        spec.contains("@FILES@"),
        "rpm 的 %files 必须用 @FILES@ 由构建脚本注入"
    );

    // %files 段内不允许出现手写绝对路径：那是「deb 多装一个文件、rpm 静默少装」的入口。
    let mut in_files = false;
    for line in spec.lines() {
        let t = line.trim();
        if t.starts_with("%files") {
            in_files = true;
            continue;
        }
        if in_files && t.starts_with('%') {
            in_files = false;
        }
        if in_files && t.starts_with('/') {
            panic!("%files 里出现手写路径 `{t}`；清单只能从安装树注入");
        }
    }
}

#[test]
fn both_formats_share_one_install_tree() {
    let script = read("packaging/build-pkg.sh");
    assert_eq!(
        script.matches("STAGE=$OUT/stage").count(),
        1,
        "安装树只能定义一次（两份安装树必然漂移）"
    );
    assert!(
        script.matches("\"$STAGE\"").count() >= 4,
        "deb 与 rpm 都应从同一份 $STAGE 取文件"
    );
    // rpm 的 %files 生成必须真的读 $STAGE
    assert!(
        script.contains("find . -type f") && script.contains("$STAGE"),
        "生成 %files 时要遍历 $STAGE 实际内容"
    );
}

#[test]
fn architecture_is_injected_not_hardcoded() {
    let spec = read("packaging/rpm/fluxhub.spec.in");
    assert!(
        spec.contains("@RPMARCH@"),
        "spec 的 BuildArch 必须由构建机注入（麒麟桌面是 arm64，服务器可能是 x86_64）"
    );
    let script = read("packaging/build-pkg.sh");
    assert!(
        script.contains("dpkg --print-architecture") && script.contains("uname -m"),
        "deb 用 dpkg 的三元组、rpm 用 uname -m 的机器名，两套口径都要有"
    );

    // 源码里不该有架构分支：一旦有，另一架构就不是"同一份代码"
    let src = root().join("src-tauri/src");
    let mut hits = Vec::new();
    walk(&src, &mut |p| {
        if p.extension().and_then(|e| e.to_str()) != Some("rs") {
            return;
        }
        let text = std::fs::read_to_string(p).unwrap_or_default();
        if text.contains("cfg(target_arch") || text.contains("cfg!(target_arch") {
            hits.push(p.display().to_string());
        }
    });
    assert!(
        hits.is_empty(),
        "以下文件出现架构条件编译，ARM64/X86 会走不同代码路径：{hits:?}"
    );
}

fn walk(dir: &Path, f: &mut impl FnMut(&Path)) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, f);
        } else {
            f(&p);
        }
    }
}

#[test]
fn desktop_entry_points_at_files_that_are_actually_installed() {
    let desk = read("packaging/fluxhub.desktop");
    let kv: BTreeMap<&str, &str> = desk
        .lines()
        .filter(|l| !l.starts_with('[') && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect();

    assert_eq!(
        kv.get("Type"),
        Some(&"Application"),
        "desktop 必须 Type=Application"
    );
    let exec = kv.get("Exec").copied().unwrap_or_default();
    let bin = exec.split_whitespace().next().unwrap_or_default();
    assert!(!bin.is_empty(), "desktop 缺 Exec");

    // 包内真的装了这个二进制（build-pkg.sh 的 install 行）。
    // 产物目录可被 FLUXHUB_BIN_DIR 覆盖（交叉构建时在 target/<triple>/release），
    // 所以两种写法都算数 —— 但必须有一个。
    let script = read("packaging/build-pkg.sh");
    assert!(
        script.contains(&format!("$BIN_DIR/{bin}"))
            || script.contains(&format!("target/release/{bin}")),
        "Exec={bin}，但 build-pkg.sh 没有安装 $BIN_DIR/{bin}"
    );

    let icon = kv.get("Icon").copied().unwrap_or_default();
    assert!(!icon.is_empty(), "desktop 缺 Icon");
    assert!(
        exists(&format!("packaging/{icon}.svg")),
        "Icon={icon}，但 packaging/{icon}.svg 不存在"
    );
    assert!(
        script.contains(&format!("packaging/{icon}.svg")),
        "图标文件存在但没被装进包"
    );

    // MIME 关联：文件管理器里双击 m3u/mkv 要能唤起
    let mime = kv.get("MimeType").copied().unwrap_or_default();
    assert!(
        mime.contains("x-mpegurl") || mime.contains("m3u"),
        "desktop 应声明 m3u 关联，实际 MimeType={mime}"
    );
    assert!(
        kv.get("Categories")
            .is_some_and(|c| c.contains("AudioVideo")),
        "desktop 的 Categories 要含 AudioVideo，否则开始菜单归类错"
    );
}

#[test]
fn desktop_startup_wm_class_matches_the_binary_it_launches() {
    // `StartupWMClass` 必须等于 `Exec` 的 basename：窗口的 WM_CLASS 取自 argv[0]，
    // Exec 换了名字而 WM_CLASS 不跟着换，任务栏就会把窗口当成另一个程序（图标分裂、
    // 点击 dock 不激活已有窗口）。
    //
    // 这条是 2026-12-10 误判的更正：本机 `~/.local/bin` 下 `fluxhub-ui` 与 `fluxhub_ui`
    // **都被 install-local.sh 装了**（同一个二进制两个名字），所以看到 Exec=fluxhub_ui
    // 就断言「文件不存在」是错的；包内只装 `/usr/bin/fluxhub_ui`，包内 desktop 也用
    // 这个名字。真正该锁的是「两者一致」，不是「必须叫某个名字」。
    let desk = read("packaging/fluxhub.desktop");
    let kv: BTreeMap<&str, &str> = desk
        .lines()
        .filter(|l| !l.starts_with('[') && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect();

    let exec = kv.get("Exec").copied().unwrap_or_default();
    let bin = exec.split_whitespace().next().unwrap_or_default();
    let base = bin.rsplit('/').next().unwrap_or(bin);
    assert!(!base.is_empty(), "desktop 缺 Exec");

    let try_exec = kv.get("TryExec").copied().unwrap_or_default();
    assert_eq!(
        try_exec.rsplit('/').next().unwrap_or(&try_exec),
        base,
        "TryExec={try_exec} 与 Exec={bin} 不是同一个程序"
    );

    let wm = kv.get("StartupWMClass").copied().unwrap_or_default();
    assert_eq!(
        wm, base,
        "StartupWMClass={wm} 与 Exec 的 basename={base} 不一致：WM_CLASS 取自 argv[0]，\
         不一致会让任务栏把窗口当作另一个程序"
    );

    // 安装侧也要覆盖这个名字：本地安装脚本装的名字集合必须含它。
    let local = read("scripts/install-local.sh");
    assert!(
        local.contains(base),
        "install-local.sh 没有安装 {base}，本机 ~/.local/bin 下会缺这个入口"
    );
}

#[test]
fn maintainer_scripts_are_posix_and_fail_fast() {
    for rel in ["packaging/deb/postinst", "packaging/deb/postrm"] {
        let text = read(rel);
        let first = text.lines().next().unwrap_or_default();
        assert_eq!(
            first, "#!/bin/sh",
            "{rel} 必须是 POSIX sh（麒麟不带 bash 依赖）"
        );
        assert!(
            text.contains("set -e"),
            "{rel} 要 set -e：维护脚本里命令失败不能继续往下走"
        );
        // 维护脚本跑在安装/卸载期，不该调用任何本期还没装好的东西
        for forbidden in ["systemctl", "update-desktop-database"] {
            if text.contains(forbidden) {
                // 允许调用但必须容忍失败
                assert!(
                    text.contains(&format!("{forbidden} || true")) || text.contains("|| true"),
                    "{rel} 调用了 {forbidden}，但没容忍失败"
                );
            }
        }
    }
}

#[test]
fn audio_backend_is_not_hardcoded() {
    let engine = read("src-tauri/src/shell/s2d/engine.rs");
    // mpv 的 ao 由它自己按平台能力挑（麒麟上 PipeWire 通过 pulse 兼容层供声）。
    // 写死 ao=pipewire 会在这版 libmpv（只有 pulse/alsa/oss/jack/null）上直接没声音。
    for bad in [
        "(\"ao\", \"pipewire\")",
        "(\"ao\", \"pulse\")",
        "ao=pipewire",
    ] {
        assert!(
            !engine.contains(bad),
            "engine.rs 写死了音频后端 {bad}；应交给 mpv 的 auto 选择"
        );
    }
    assert!(
        engine.contains("(\"audio\", audio)"),
        "engine.rs 应通过 audio=auto|no 开关音频，而不是指定 ao"
    );
    assert!(
        engine.contains("current-ao"),
        "必须能回读 current-ao，否则没法判断「没声音」到底卡在哪一层"
    );
}

#[test]
fn audio_report_exposes_backend_and_clock() {
    // 「有声」不能靠听或猜：`current-ao` 只证明会话建起来了，`audio-pts` 才证明
    // 样本真被消费。两者都必须能进报告，否则真机上「没声音」无法定位。
    let engine = read("src-tauri/src/shell/s2d/engine.rs");
    for prop in ["current-ao", "audio-codec-name", "audio-pts"] {
        assert!(
            engine.contains(prop),
            "engine.rs 缺少 {prop} 的读取；音频实况无法取证"
        );
    }
    let bin = read("src-tauri/src/bin/fluxhub.rs");
    for key in [
        "REPORT ao_current=",
        "REPORT audio_codec=",
        "audio_pts_after_",
    ] {
        assert!(bin.contains(key), "验收报告缺字段 {key}");
    }
    // 音频默认关（headless 不依赖声卡），必须由显式开关打开
    assert!(
        bin.contains("FLUXHUB_AUDIO") && bin.contains("cfg.audio = "),
        "音频要用 FLUXHUB_AUDIO 显式打开，不能默认开"
    );
}

#[test]
fn pipewire_acceptance_is_isolated_and_proves_both_layers() {
    // PipeWire 专项验收脚本必须同时满足两件事，少一条就会变成"假通过"或者"伤到用户"：
    //   1. 判据两层：current-ao=pulse（协议通）**且** audio-pts 推进（PCM 真被消费）。
    //      只看第一层，会在 sink 挂起/underrun 时把"没出声"判成通过。
    //   2. 私有运行目录：自己 mktemp 一个 XDG_RUNTIME_DIR，绝不碰 /run/user/<uid>，
    //      否则会把用户桌面正在用的 pulseaudio/pipewire 顶掉。
    let s = read("scripts/verify-pipewire-audio.sh");
    for key in ["ao_current_after_", "audio_pts_after_", "audio_codec"] {
        assert!(s.contains(key), "验收脚本缺判据 {key}");
    }
    assert!(
        s.contains("mktemp -d") && s.contains("XDG_RUNTIME_DIR"),
        "必须用私有 XDG_RUNTIME_DIR 跑，不能复用用户会话"
    );
    // 注意只看「被执行的代码行」，注释里解释「不要碰 /run/user」本身不算违规。
    let code: Vec<&str> = s
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    assert!(
        !code.iter().any(|l| l.contains("XDG_RUNTIME_DIR=/run/user")),
        "不许把 XDG_RUNTIME_DIR 指到 /run/user/<uid>：那是用户真实音频会话，碰了会打断桌面音频"
    );
    assert!(
        s.contains("support.null-audio-sink"),
        "sink 应走 support.null-audio-sink：ALSA 声卡通常被桌面会话独占，去抢只会 busy"
    );
    // `pactl load-module module-null-sink` 在 pipewire 0.3.19 上返回模块 id 但不建节点，
    // 已被实测证伪；脚本若改回那条路，这里要拦住。
    assert!(
        !code.iter().any(|l| l.contains("load-module")),
        "pipewire 0.3.19 上 load-module module-null-sink 建不出节点，别再改回去"
    );
    // pactl 必须强制 C locale：中文环境下字段名是「信宿/静音」，grep 英文会全落空。
    assert!(
        s.contains("LC_ALL=C") && s.contains("pactl_c"),
        "pactl 调用必须固定 C locale，否则中文字段名会让断言静默失败"
    );
    // 抓 sink-input 必须轮询：起播要先解出首帧，机器忙时固定 sleep 后单点采样会抓到空列表，
    // 把「慢」记成「流没挂上」（本机并发跑全量测试时真出现过一次假阴性）。
    assert!(
        s.contains("for _ in $(seq 1 40)") && !code.iter().any(|l| *l == "sleep 3"),
        "挂载流必须轮询等（40×0.5s），不许回到 sleep 3 单点采样"
    );
}

/// 「可播放的源」只有一处判据 —— 这条不变量是被真实 m3u8 验收打出来的：
///
/// 原先四处各写一句 `Path::new(x).exists()`（`loadfile_now`/`play`/`switch`/webview），
/// 对本地文件没问题；但 IPTV 的输入是 URL，`exists()` 对 URL 永远为假 → 合法源被判
/// `media not found`，报错还把人往「文件不存在」上引。判据必须收在 `s2d::source`，
/// 各层只调用，不再各写一份（两份必然会漂，漏一处就又是不通）。
#[test]
fn playable_source_judgement_has_exactly_one_home() {
    let src_mod = read("src-tauri/src/shell/s2d/source.rs");
    assert!(
        src_mod.contains("pub fn is_network_source")
            && src_mod.contains("pub fn is_playable_source"),
        "s2d::source 必须提供 is_network_source / is_playable_source 两个判据"
    );
    for scheme in ["\"http://\"", "\"https://\"", "\"rtsp://\"", "\"udp://\""] {
        assert!(src_mod.contains(scheme), "网络源前缀表缺 {scheme}");
    }
    // 注释里解释「不能只用 exists()」不算违规，只看代码行。
    fn code_of(s: &str) -> String {
        s.lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }
    let engine = code_of(&read("src-tauri/src/shell/s2d/engine.rs"));
    assert!(
        !engine.contains("!Path::new(path).exists()"),
        "engine 不许自己判文件存在性：URL 会被判成 media not found"
    );
    assert!(
        engine.matches("is_playable_source(path)").count() >= 3,
        "loadfile_now / play / switch 三处都必须走同一判据"
    );
    let web = code_of(&read("src-tauri/src/shell/webview.rs"));
    assert!(
        !web.contains("!media.exists()"),
        "webview 的 play_sample 也要走统一判据"
    );
    let cli = code_of(&read("src-tauri/src/bin/fluxhub.rs"));
    assert!(
        cli.contains("is_playable_source(&media)"),
        "启动器要复用同一判据，不许自建前缀表"
    );
    assert!(
        !cli.contains("!Path::new(&media).exists()"),
        "启动器不许只剩文件存在性判断"
    );
    // 参数不对必须立刻退：报完错落进事件泵后，窗口活着就永不返回（表现为卡死）。
    let after: String = cli
        .split("没有可播放的媒体")
        .nth(1)
        .expect("应有「没有可播放的媒体」提示")
        .chars()
        .take(400)
        .collect();
    assert!(
        after.contains("exit(2)"),
        "报完错必须 exit(2)：落进事件泵会卡住调用方（桌面双击看到的是「没反应」）"
    );
}

/// 「双击图标之后真的有窗口、真的画出内容」——S9 验收句里「运行」那一半。
///
/// 这条也是被实际观察打出来的：本机装好的 `fluxhub_ui` 起窗后，`xwininfo -root -tree`
/// 里第一个名字含 fluxhub 的窗口是 **0x200001，10x10，IsUnMapped**（GTK 的隐藏占位窗）。
/// 只按名字抓它去截图，得到的是一片黑 → 会被记成「双击没画面」，而真实窗口
/// （1120x720，`content ready, showing window` 之后）明明是好的。所以判据必须同时管三件事：
/// 窗口已 map 且尺寸正常、不是白窗、不是纯色空屏（标准差）。
#[test]
fn desktop_entry_must_really_open_a_painted_window() {
    let s = read("packaging/verify-pkg.sh");
    assert!(
        s.contains("\"$WORK/usr/bin/fluxhub_ui\""),
        "验收必须真的启动包内的 fluxhub_ui（desktop 的 Exec 就是它），不能只验 CLI"
    );
    assert!(
        s.contains("Map State: IsViewable"),
        "必须要求窗口已 map：只看「窗口存在」会抓到 GTK 的 10x10 隐藏占位窗"
    );
    assert!(
        s.contains("[ \"$w\" -ge 320 ]") && s.contains("[ \"$h\" -ge 240 ]"),
        "必须按尺寸排掉占位窗（本机实测占位窗 10x10，截出来是黑的）"
    );
    assert!(
        s.contains("standard_deviation") && s.contains("$WORK/ui.png"),
        "判「真画出内容」必须看像素标准差并留存截图，不能拿窗口存在当出画证据"
    );
    // 截图必须「截 root 再按窗口矩形裁剪」：GTK 把 WebKit 内容画在子窗口里，
    // `import -window $WID` 抓父窗只会得到它自己的空白 drawable（实测 std=0）。
    assert!(
        s.contains("import -window root -crop"),
        "截图必须走 root + 裁剪，直接抓父窗口拿到的是空白 drawable"
    );
    // 几何解析必须按 `: +` 切：xwininfo 字段间空格数不一致，写死两个空格会全落空
    // → CROP 退化成 0x0+0+0 → 截成整屏，黑边把 std 稀释到 0.04（实测）。
    assert!(
        s.contains("awk -F': +'"),
        "窗口几何必须用 awk 按 `: +` 解析，写死空格数会得到 0x0 裁剪"
    );
    assert!(
        !s.contains("sed -n 's/^  Absolute upper-left X:"),
        "别再用固定空格数的 sed 解析 xwininfo 几何"
    );
    // 屏幕要容得下 1120x760 主窗：800x600 时超出部分不落 drawable，截出来纯色。
    assert!(
        s.contains("start_xvfb 1440x900x24"),
        "截 GUI 的 Xvfb 屏幕必须够大（1120x760 主窗），否则窗口被裁、截图纯色"
    );
    assert!(
        s.contains("kill \"$UIPID\""),
        "起过的 GUI 进程必须收掉，否则验收会留一堆窗口在跑"
    );
    // 缺 Xvfb / import / convert 时要 SKIP，不许默认记 PASS（假绿比红灯更危险）。
    let section = s
        .split("# ---------- 5.1 ")
        .nth(1)
        .expect("verify-pkg.sh 里应有「5.1 桌面入口真的起窗并出画」这一节")
        .split("# ---------- 5.5 ")
        .next()
        .unwrap_or("");
    assert!(
        section.contains("skip \"桌面入口出画\""),
        "工具缺失时该项应 SKIP 并写明缺什么"
    );
}

/// 「能装」不等于「能升级」：覆盖安装走的是 dpkg 的另一条路径（要删掉旧版本独有文件、
/// postinst 以 configure 再跑一遍）。这条门禁锁住升级验收的两个真实坑：
///
/// 1. **就地造的旧包必须带 `--root-owner-group`**：在宿主机上解包，文件属主是本用户，
///    直接 `dpkg-deb -b` 打出来的包里属主是 uid 1000；命名空间里 uid 1000 未映射，
///    dpkg 解包时 chown 会报 EINVAL（「设置属主时出错: 无效的参数」），
///    看起来像「包坏了」，实际是打包方式错了。
/// 2. **必须分两次调用**：同一次调用里连跑两个 `dpkg -i`，本沙箱会 SIGTERM 掉
///    （RC=137，日志停在第二个 dpkg 那行）。所以是 upgrade-old / upgrade-new 两阶段。
#[test]
fn upgrade_path_is_verified_end_to_end() {
    let s = read("packaging/test-install.sh");
    assert!(
        s.contains("upgrade-old") && s.contains("upgrade-new"),
        "升级验收必须拆成 upgrade-old / upgrade-new 两阶段（同一调用里跑两个 dpkg -i 会被终止）"
    );
    assert!(
        s.contains("dpkg-deb --root-owner-group -b"),
        "就地造的旧包必须带 --root-owner-group，否则包内属主是 uid 1000，dpkg 解包 chown 直接 EINVAL"
    );
    assert!(
        s.contains("legacy-marker.txt"),
        "旧包要塞一个新版没有的文件，否则「升级后旧文件必须消失」这条无法判定"
    );
    assert!(
        s.contains("旧文件已清理"),
        "升级验收必须断言旧版本独有文件被删掉（dpkg 的升级语义，不是「装上了」就够）"
    );
    assert!(
        s.contains("版本已更新"),
        "升级验收必须断言数据库里的版本真的变成新包版本"
    );
}

/// 「双击图标」这件事本身也要验，不能只验「二进制能起窗」。
///
/// §6.6 那项是在 Xvfb 里直接 exec `fluxhub_ui`，证明的是「窗口能出画」；
/// 用户真实路径是 `.desktop` → `Exec` → 窗口，中间还有 desktop 解析、图标主题命中、
/// `StartupWMClass` 分组三道门。这条门禁锁住 `verify-desktop-install.sh` 的四个关键点：
///
/// 1. **必须用 `gtk-launch` 起窗**，那是开始菜单的实现方式；自己拼命令行起二进制，
///    等于把 `.desktop` 里最可能写错的 `Exec` 绕过去了。
/// 2. **`xdotool search --onlyvisible --class`** 的顺序不能反：本机实测
///    `search --class fluxhub_ui --onlyvisible` 返回 0 个窗口（同一时刻换顺序返回 1 个），
///    反序会把「正常」判成「点了没反应」。
/// 3. **装出来的 desktop 必须与包内原件同源**（只允许 Exec/TryExec 前缀不同）。
///    本机 `~/.local` 曾经有一份手写分叉版本，验它等于验一个不存在于任何发布物里的东西。
/// 4. `--system` 在非 root 下要**明确拒绝**，不许假装装过。
#[test]
fn desktop_integration_is_verified_through_the_real_entry() {
    let s = read("packaging/verify-desktop-install.sh");

    assert!(
        s.contains("gtk-launch fluxhub"),
        "桌面集成验收必须用 gtk-launch 起窗（开始菜单走的就是这条路），不能自己拼 Exec"
    );
    assert!(
        s.contains("search --onlyvisible --class"),
        "xdotool 的 --onlyvisible 必须写在 --class 前面；反序会静默返回空，误判「点了没反应」"
    );
    assert!(
        s.contains("StartupWMClass") && s.contains("WM_CLASS"),
        "必须校验窗口 WM_CLASS 里含 StartupWMClass，否则任务栏会把窗口当另一个程序"
    );
    assert!(
        s.contains("desktop 同源"),
        "必须比对「装出来的 desktop」与「包内原件」，否则验的是别处拷来的分叉版本"
    );
    assert!(
        s.contains("--check --prefix /usr"),
        "--system 在非 root 下要给出可复制的 root 复查命令（apt install + --check --prefix /usr）"
    );
    assert!(
        s.contains("需要 root"),
        "--system 在非 root 下必须明确拒绝，不许静默跳过或假装装过"
    );
    assert!(
        s.contains("wmctrl -ic"),
        "关窗要用 WM 的关闭请求（等价点 ×）；不许拿 _NET_WM_PID 去 kill——沙箱里那是宿主 pid"
    );
    // 骨架屏实测 std=0.057，0.05 的门槛会把它当「画好了」。
    assert!(
        s.contains("s>0.15"),
        "真实桌面大窗的出画门槛要 0.15（深色骨架屏能到 0.057），0.05 会假绿"
    );
    // 不支持进程替换（本机 /dev/fd 不可用），也不许再写回去。
    // 只扫非注释行：注释里正是在解释这个坑，出现 `diff <(` 字样是应该的。
    let code: String = s
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !code.contains("diff <("),
        "别用 diff <(a) <(b)：本机 /dev/fd 不可用，会永远判「不一致」"
    );

    let just = read("justfile");
    assert!(
        just.contains("verify-desktop:") && just.contains("verify-desktop-system:"),
        "justfile 要暴露 verify-desktop / verify-desktop-system，验收不能只存在于文档里"
    );
}

/// 没有 x86 机器时，「x86 那项」最常见的两种糊弄方式：**产出假包**、**假装验过了**。
///
/// 1. 假包：在 arm 上把 `Architecture` 字段改成 amd64 也能打出一个 `_amd64.deb`，
///    dpkg 照装（架构只是元数据），装完 `exec format error`。所以 `build-pkg.sh`
///    必须拿 `readelf` 读 ELF 机器类型，与 `dpkg --print-architecture` 对上才允许打包。
///    这一条必须是 `LC_ALL=C readelf`：本机中文 locale 下字段名是「系统架构:」，
///    按 `Machine:` 解析会恒空 → 校验永远「读不出架构」，等于没校验。
/// 2. 假装验过：`build-x86.sh` 在本机（aarch64、无交叉工具链）必须以**非 0** 退出，
///    并逐项说明缺什么；不许静默跳过、不许只打印一句「请在有 x86 的机器上跑」。
#[test]
fn x86_package_cannot_be_faked_or_silently_skipped() {
    let pkg = read("packaging/build-pkg.sh");
    assert!(
        pkg.contains("LC_ALL=C readelf"),
        "ELF 架构校验必须带 LC_ALL=C：中文 locale 下 readelf 的字段名是「系统架构:」，解析恒空"
    );
    assert!(
        pkg.contains("file_arch") && pkg.contains("DEB_ARCH"),
        "build-pkg.sh 必须比对「二进制真实架构」与「dpkg 架构」，否则在 arm 上能打出 amd64 假包"
    );
    assert!(
        pkg.contains("FLUXHUB_BIN_DIR"),
        "交叉构建的产物在 target/<triple>/release，build-pkg.sh 要能用 FLUXHUB_BIN_DIR 指过去"
    );

    let x86 = read("packaging/build-x86.sh");
    assert!(
        x86.contains("--check"),
        "build-x86.sh 要支持只体检（--check），否则每次都得先真跑一遍才知道缺什么"
    );
    assert!(
        x86.contains("exit 2"),
        "条件不足时必须非 0 退出：把「本机没条件」记成成功，x86 那项就永远是绿的"
    );
    assert!(
        x86.contains("pkg-config") && x86.contains("webkit2gtk-4.0"),
        "体检必须查目标架构的 GUI 依赖（gtk/webkit/mpv）；只查 rust-std 会在链接阶段才炸"
    );
    assert!(
        x86.contains("uname -m") && x86.contains("build-pkg.sh"),
        "宿主是 x86_64 时要走原生路径直接构建出包，不能也去要求交叉工具链"
    );
}

/// .rpm 这一项最容易被「打过」两个字糊过去：`rpmbuild` 只要跑完就会打印
/// `Wrote: ...rpm`，一个只含空目录、属主是 uid 1000、没有 scriptlets 的包同样 Wrote。
///
/// 麒麟桌面是 deb 系，本机没有 rpmbuild —— 旧版本在这里直接 SKIP，于是「rpm 能装」
/// 永远是句没验过的话。现在改成：**从 apt 源把 rpm 的 deb 解出来就地用**
/// （`fetch_rpm_toolchain`），打出来的是真 rpmbuild 打的包；同时把「打过」拆成
/// 十条可复查的判据。这条门禁锁住四个关键点：
///
/// 1. `_tmppath` 必须在项目目录内。rpmbuild 把每个 section 写成临时脚本再
///    `/bin/sh -e <脚本>` 执行，本机安全策略不允许执行 /tmp、/var/tmp 下的新建脚本
///    （rc=127），默认值恰好是 /var/tmp —— 不覆盖就永远打不出来。
/// 2. `%defattr(-,root,root,-)` 必须写。不写时 rpmbuild 把 buildroot 文件的实际属主
///    （uid 1000）写进 header，真机装完 `/usr/bin/fluxhub_ui` 归普通用户，谁都能替换。
/// 3. rpm 侧要有 `%post`/`%postun`，与 deb 的 postinst/postrm 等价。deb 有、rpm 没有
///    是典型的「两边漂移」，表现是 rpm 装完开始菜单不刷新（还不报错）。
/// 4. 验收脚本不许用 `diff <(a) <(b)`：本机 /dev/fd 不可用，会永远判「不一致」。
#[test]
fn rpm_is_actually_built_and_verified_not_just_wrote() {
    let spec = read("packaging/rpm/fluxhub.spec.in");
    assert!(
        spec.contains("%defattr(-,root,root,-)"),
        "spec 缺 %defattr：rpmbuild 会写 uid 1000 当属主，真机装完二进制可被普通用户替换"
    );
    assert!(
        spec.contains("%post") && spec.contains("%postun"),
        "rpm 缺 %post/%postun：deb 有 postinst/postrm 刷桌面缓存，rpm 没有就是两边漂移"
    );
    assert!(
        spec.contains("update-desktop-database") && spec.contains("gtk-update-icon-cache"),
        "%post/%postun 要真的刷新 desktop 与图标缓存，不能是空壳"
    );

    let pkg = read("packaging/build-pkg.sh");
    assert!(
        pkg.contains("fetch_rpm_toolchain"),
        "没有 rpmbuild 时必须先从 apt 源解一套本地工具链，不能直接 SKIP——\
         那等于把「rpm 能装」永远留成没验过的话"
    );
    assert!(
        pkg.contains("rpm_toolchain_ready"),
        "解出来的工具链要真跑一次 rpmbuild --version 才算可用：缺 librpmbuild.so.8 \
         这类库只会在 -bb 阶段才炸"
    );
    assert!(
        pkg.contains("_tmppath $OUT/rpmbuild/tmp"),
        "_tmppath 必须落在项目目录内：默认 /var/tmp 下新建脚本在本机执行不了（rc=127）"
    );
    assert!(
        pkg.contains("属主一致") && pkg.contains("%{FILEUSERNAME}"),
        "打完必须回读包内文件属主，否则 %defattr 写错也没人发现"
    );

    let ver = read("packaging/verify-rpm.sh");
    assert!(
        ver.contains("rpmkeys") && ver.contains("digests OK"),
        "rpm 验收必须校验 payload 摘要；只看 Wrote 一行等于没验"
    );
    assert!(
        ver.contains("unshare") && ver.contains("--root"),
        "rpm 的「能装」要真装进临时根（rpm --root 会 chroot，本机靠 unshare -Ur 拿到能力）"
    );
    assert!(
        ver.contains("sha256sum"),
        "rpm 装出来的文件要与安装树逐字节比对：同一个安装树出 deb 和 rpm，必须是同一份二进制"
    );
    assert!(
        !ver.contains("diff <("),
        "别用 diff <(a) <(b)：本机 /dev/fd 不可用，会永远判「不一致」"
    );
}

/// 「pipewire-pulse 接真实声卡」最容易被糊成两句话：**「pipewire 里能看到声卡吗」**、
/// **「用 null sink 播过了」**。前者在本机恒否（沙箱没有 `/dev/snd`，pipewire 0.3.19
/// 也没有 alsa-monitor 自动发现模块），后者只证明到「图里产生了 PCM」为止——
/// 一个 null sink 永远不会有声音，用它的 monitor 电平冒充「卡响了」是自欺。
///
/// 所以验收改成**两跳桥接**：跳 1 录 pipewire 空 sink 的 monitor（图里的真 PCM），
/// 跳 2 把这段 PCM 原样 `pacat` 给桌面的真 sink（宿主 pulseaudio 持有 `/dev/snd`），
/// 同时录真卡的 monitor。两跳都有电平才算接上。这条门禁锁住四个关键点：
///
/// 1. **必须显式指向桌面 socket**。脚本把 `XDG_RUNTIME_DIR` 改成了私有目录，
///    裸 `pactl`/`parec` 只会打到私有实例，看到的是 `fh_null`，永远找不到 `alsa_output.*`。
/// 2. 判据是 `RMS` 电平，不是「命令返回 0」。`pacat` 把数据写进一个静音 sink 也返回 0。
/// 3. **必须还原静音状态**。真卡默认 mute=yes，不取消静音 monitor 上没波形；
///    但验完不还原，用户就会莫名其妙多出一路声音（或反过来被静音）。
/// 4. `/dev/snd` 缺失是**环境事实**，要如实 SKIP，不能因为它把整项判成 PASS 或 FAIL。
#[test]
fn real_sound_card_is_proven_by_two_hop_pcm_not_by_a_null_sink() {
    let s = read("scripts/verify-pipewire-audio.sh");

    assert!(
        s.contains("DSOCK") && s.contains("PULSE_SERVER=\"unix:$DSOCK\""),
        "验真卡必须显式指定桌面 pulse socket：脚本把 XDG_RUNTIME_DIR 换成了私有目录，\
         裸 pactl 只会看到 fh_null"
    );
    assert!(
        s.contains("hop1.raw") && s.contains("hop2.raw"),
        "两跳要各自落一份 PCM：第一跳证明图里有波形，第二跳证明真卡上有波形"
    );
    assert!(
        s.contains("fh_null.monitor"),
        "第一跳必须录 pipewire 空 sink 的 monitor（图里真实产生的 PCM），不能录别处"
    );
    assert!(
        s.contains("dpacat --playback --device=\"$DSINK_NAME\""),
        "第二跳必须把第一跳的 PCM 原样送给真 sink；换素材或重新合成就不叫「同一段声音」"
    );
    assert!(
        s.contains("pcm_rms") && s.contains("HOP2_RMS"),
        "判据必须是电平（RMS），不是命令退出码：pacat 写进静音 sink 同样返回 0"
    );
    assert!(
        s.contains("set-sink-mute @DEFAULT_SINK@ 0")
            && s.contains("set-sink-mute @DEFAULT_SINK@ 1"),
        "真卡默认 mute=yes，不取消静音 monitor 上没波形；但验完必须按原值还原"
    );
    assert!(
        s.contains("静音已还原"),
        "必须独立断言「静音状态与验证前一致」，否则用户机器上会留下被改过的音频状态"
    );
    assert!(
        s.contains("PCMN") && s.contains("/dev/snd"),
        "必须如实报告 /dev/snd 是否存在：沙箱里没有是环境事实，不能因此把整项判成通过"
    );
    // 这条容易写反：把「/dev/snd 不存在」写成一票否决，真机上有 /dev/snd 才过，
    // 于是本机永远红；或者写成一票通过，等于没验。
    assert!(
        s.contains("skp \"真实声卡节点\""),
        "/dev/snd 缺失要 SKIP（环境事实），不能左右「真卡出声」这一项的结论"
    );
    // 取消静音之后如果脚本被 kill / 超时 / 提前 exit，正常路径上的「恢复」那行根本不执行，
    // 用户的机器会留一个不静音的桌面。所以还原必须挂在 EXIT trap 上。
    let pkg = read("packaging/verify-pkg.sh");
    assert!(
        pkg.contains("MUTE_RESTORE") && pkg.contains("trap 'restore_mute"),
        "verify-pkg.sh 的静音还原必须挂在 EXIT trap 上（异常退出也要还原），不能只在正常路径做"
    );
    assert!(
        pkg.contains("trap 'exit 130' INT TERM HUP"),
        "被 kill 时要走 exit 130，才会触发 EXIT trap；直接默认终止不会"
    );
}

/// rpm 侧两项都吃过「看起来绿、其实没验」的亏：
///
/// 1. **升级路径**：`rpm -i` 验不出 `%files` 漂移。旧版才有的文件在升级后是否被清掉，
///    只有 `-Uvh` 能暴露。而且升级必须在**干净的根**里做——上面已经把新版装进去了，
///    再 `-i` 旧版会被 rpm 判成「已安装/降级」直接失败，而 `2>/dev/null` 会把它吞掉，
///    后面「版本没变、legacy 不存在」看起来像升级本身有问题（本机就是这么踩的）。
/// 2. **用户命名空间**：`rpm --root` 要 chroot。openEuler / Kylin Server 默认常把
///    `user.max_user_namespaces` 关成 0，`unshare -Ur` 直接 "Operation not permitted"。
///    不先探测就拿它当判据，会在**完全正常的 rpm 机器上**判 FAIL——把环境不给记成包有问题。
#[test]
fn rpm_upgrade_and_missing_userns_are_verified_not_assumed() {
    let v = read("packaging/verify-rpm.sh");

    assert!(
        v.contains("-Uvh"),
        "rpm 必须验升级（-Uvh）：只验 -i 看不出「旧版文件升级后没被清掉」"
    );
    assert!(
        v.contains("RROOT2"),
        "升级要在独立临时根里做：同一个根里已装新版，再 -i 旧版会被判「已安装」而失败"
    );
    assert!(
        v.contains("legacy-marker"),
        "升级用例必须放一个只在旧版存在的文件，否则「旧文件已清理」无从断言"
    );
    assert!(
        v.contains("CANCHROOT") && v.contains("unshare -Ur true"),
        "必须**探测**用户命名空间（真跑一次 unshare -Ur true），不能假定它可用"
    );
    assert!(
        v.contains("skip \"升级路径\"") && v.contains("skip \"临时根真装\""),
        "拿不到 chroot 能力时要 SKIP 并说明，不许判 FAIL（目标机器上 userns 常被关掉）"
    );
    // rpm 的 Version 字段不许带 '-'，写成 0.0.1-old 会直接 Illegal char 构建失败。
    assert!(
        !v.contains("OLDVER=0.0.1-old"),
        "旧版号不能用 0.0.1-old：rpm 的 Version 字段禁止 '-'（会被当成 Version-Release 分隔符）"
    );
}

/// 硬解验收（#25 的 hwdec 项）有两条特别容易「看起来绿」的路，都必须堵死：
///
/// 1. **拿 SKIP 当 PASS**：本机没有 `/dev/vcodec_vdec`（海思 VPU 的节点，不是 `/dev/dri`），
///    硬解项天然全部 SKIP。若脚本在这种情况返回 0，CI 会把「没验」读成「通过」。
///    所以退出码必须三分：0 = 验过且过，1 = 有缺陷，3 = 没验完。
/// 2. **拿假节点糊弄设备检查**：`ln -s /dev/null /dev/vcodec_vdec` 之后 `open` 会成功
///    （实测 rc=0），只有 `ioctl` 才 ENOTTY。只看「节点存在 + 能打开」的脚本会被骗；
///    必须比 `st_rdev` 与 sysfs 的 dev（本机 sysfs 报 509:0，symlink 报 0:0）。
///
/// 顺带锁住两个事实性判据：节点名必须从 sysfs 反查（本机是 `/dev/vcodec_vdec`，
/// 不是 `/dev/vcodec`/`/dev/vdec`），硬解码判据必须是 mpv 实报的 `hwdec-current`，
/// 不能用命令退出码（软解同样 exit 0）。
#[test]
#[cfg_attr(
    not(unix),
    ignore = "Linux-only：实跑 scripts/verify-hwdec.sh 依赖 bash 与 /sys/class/vdec_class 设备节点"
)]
fn hwdecode_skips_are_not_passes_and_fake_device_nodes_are_rejected() {
    let s = read("scripts/verify-hwdec.sh");

    // ① 退出码三分：有 SKIP 时不能返回 0
    assert!(
        s.contains("verdict=INCOMPLETE") && s.contains("exit 3"),
        "有 SKIP 必须用独立退出码（3）表示「没验完」，不能返回 0 让 CI 当绿"
    );
    assert!(
        s.contains("verdict=FAIL") && s.contains("exit 1"),
        "有 FAIL 必须 exit 1"
    );

    // ② SKIP 必须写根因，且脚本自检有没有漏写
    assert!(
        s.contains("根因:"),
        "SKIP 必须带「根因:」文字，否则读的人分不清「环境不给」和「缺陷」"
    );
    assert!(
        s.contains("SELFCHECK") && s.contains("*\"根因:\"*"),
        "必须自检每个 SKIP 都写了根因；漏写要判自己失败，不能静默"
    );

    // ③ 假节点防御：比 st_rdev，不只看存在/可打开
    assert!(
        s.contains("dev_of_stat") && s.contains("st_rdev"),
        "节点校验必须比对 st_rdev 与 sysfs dev —— 指向 /dev/null 的 symlink 同样能 open 成功"
    );
    assert!(
        s.contains("HW_NODE_STATE") && s.contains("= fake"),
        "必须区分 missing（环境）与 fake（有节点但不是那个设备）：fake 不许当 SKIP"
    );

    // ④ 节点名从 sysfs 反查，不写死
    assert!(
        s.contains("/sys/class/vdec_class"),
        "硬解节点名必须从 sysfs 的 vdec_class 反查（本机 DEVNAME=vcodec_vdec，写死 /dev/vcodec 会误判）"
    );
    assert!(
        !s.contains("/dev/vcodec /dev/vdec"),
        "不许把猜出来的节点名当成期望清单"
    );

    // ⑤ 判据是 hwdec-current，不是退出码
    assert!(
        s.contains("hwdec-current") && s.contains("Using hardware decoding"),
        "硬解判据必须是 mpv 实报的 hwdec-current，并用日志里的 Using hardware decoding 作第二证据"
    );
    // ⑥ copy 变体：--vo=null 下直接模式会被 mpv 判成不可用，真机也会假红
    assert!(
        s.contains("copy_variant") && s.contains("-copy"),
        "必须用 *-copy 变体探测：直接模式要求 vo 支持硬件帧，--vo=null 下真机同样报 no"
    );
    // ⑦ 节点在但起不来是 FAIL（最常见真缺陷），不许降级成 SKIP
    assert!(
        s.contains("节点在但硬解没起来"),
        "节点存在且 dev 匹配却仍 hwdec=no，是驱动/权限缺陷，必须 FAIL"
    );
    // ⑧ 软解兜底必须单独验：硬解不可用时还得能解
    assert!(
        s.contains("soft_hevc") && s.contains("软解出帧"),
        "必须验「硬解不可用时软解仍能出帧」，否则适配等于没做"
    );

    // ⑨ 真跑一次，交叉验证「汇总数字」与「退出码」自洽。
    //    这一步比只读文本强：脚本自己算错 PASS/FAIL/SKIP 时，只有实跑能发现。
    //
    //    注意调用方式：麒麟的 KYSEC 会拒「解释器 + 项目目录里的脚本路径」，
    //    exit 126（本机踩过）。项目里所有验收脚本都约定用 `bash < 脚本`（走 stdin），
    //    这里也必须照办，否则测试在麒麟上必然红——而且是红在调用方式上，不是逻辑。
    let out = std::env::temp_dir().join(format!("fluxhub-hwdec-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let script = std::fs::File::open(root().join("scripts/verify-hwdec.sh"))
        .expect("打不开 scripts/verify-hwdec.sh");
    let run = std::process::Command::new("bash")
        .current_dir(root())
        .stdin(std::process::Stdio::from(script))
        .env("FLUXHUB_HWDEC_OUT", &out)
        .env("FLUXHUB_HWDEC_FRAMES", "2")
        .output()
        .expect("跑不起来 bash");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    let code = run.status.code().unwrap_or(-1);

    assert!(
        matches!(code, 0 | 1 | 3),
        "退出码只能是 0/1/3，实际 {code}\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    // 汇总行必须存在且可解析
    let line = stdout
        .lines()
        .find(|l| l.starts_with("PASS=") && l.contains("FAIL=") && l.contains("SKIP="))
        .unwrap_or_else(|| panic!("没有汇总行 PASS=/FAIL=/SKIP=\n{stdout}"));
    let num = |k: &str| -> i32 {
        line.split_whitespace()
            .find_map(|f| f.strip_prefix(&format!("{k}=")))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("汇总行解析不出 {k}：{line}"))
    };
    let (p, f, sk) = (num("PASS"), num("FAIL"), num("SKIP"));
    assert!(p + f + sk > 0, "一项都没跑：{line}");

    match code {
        1 => assert!(f > 0, "exit 1 但 FAIL=0：汇总与退出码矛盾\n{stdout}"),
        3 => {
            assert!(f == 0, "exit 3 表示没验完，不该同时有 FAIL={f}\n{stdout}");
            assert!(sk > 0, "exit 3 但 SKIP=0：退出码没依据\n{stdout}");
        }
        0 => {
            assert_eq!((f, sk), (0, 0), "exit 0 却带 FAIL/SKIP：假绿\n{stdout}");
        }
        _ => {}
    }

    // 本机（无节点）必须给出「设备节点」这条根因，而不是一句「跳过」
    if sk > 0 {
        assert!(
            stdout.contains("根因:"),
            "有 SKIP 却没有任何根因行\n{stdout}"
        );
    }

    let _ = std::fs::remove_dir_all(&out);
}
/// 「双击图标之后多久才有窗口」——S9 验收句里「运行」的体感那一半。
///
/// 2026-12-10 真机实测（:0，aarch64 麒麟，hisi-dpu）：`dom-ready` 热缓存 1.8–2.1s、
/// 冷缓存 3.5s、换新二进制后首次运行 5.2s；`show_all` 之后还要 1.1s 窗口才
/// `IsViewable`。旧逻辑把 `show_all` 挂在 load-changed FINISHED 上，于是双击图标后
/// 3–6 秒屏幕上什么都没有——实际进程活得好好的，但用户（和我）都记成「桌面不能打开」。
///
/// 而**先 show 空 WebView** 也不是答案：内容缓冲还没画，合成器把空缓冲当透明窗画，
/// 用户会看到桌面和背后窗口的文字透过窗口（真机截图复现），再突然变成完整界面。
///
/// 所以锁三件事：启动屏必须真的轻、必须在真页面之前加载、窗口必须在主路径上 map。
#[test]
fn window_shows_a_splash_before_the_app_is_ready() {
    let webview = read("src-tauri/src/shell/webview.rs");
    let compact: String = webview.split_whitespace().collect();
    assert!(
        compact.contains(
            "fh_show_staged(view,window,splash_c.as_ptr(),content.as_ptr(),on_view_ready,)"
        ),
        "主路径必须走两段加载：先启动屏、后真页面。一次 load 整包 HTML 时，\
         双击后 3–6s 内没有首绘，窗口即使 map 了也是透明空窗"
    );
    assert!(
        webview.contains(r#"boot_mark("splash")"#)
            && webview.contains(r#"boot_mark("window-shown")"#),
        "启动分段里要能分别看到「启动屏开始加载」和「窗口已 map」，否则这条体感指标无法回归量测"
    );
    assert!(
        webview.matches("fh_show_all(window);").count() >= 1,
        "主路径必须显式 map 窗口，不能只靠回调（回调要等主页面 FINISHED）"
    );
    assert!(
        !webview.contains("内容就绪后再显示"),
        "旧的「等内容就绪再显示」策略不能回归（那是 3–6s 无反应的根因）"
    );

    // 启动屏本身：轻、无脚本。带脚本或外链就失去「一帧可绘制」的意义。
    let splash = read("src-tauri/assets/splash.html");
    assert!(
        splash.len() < 4096,
        "启动屏必须足够小（实测 {} 字节）：它要在主页面 175KB bundle 之前抢到首绘",
        splash.len()
    );
    assert!(
        !splash.contains("<script") && !splash.contains("src="),
        "启动屏不能有脚本或外链资源：任何阻塞都会把首绘推迟到「没反应」那一档"
    );
    assert!(
        splash.contains("#0F141C"),
        "启动屏底色必须与主界面一致（#0F141C），否则切换时会闪一下"
    );

    // C 侧顺序：真页面**只能**由「启动屏 FINISHED 之后的定时器」触发。
    // 注意不能按函数定义的文本位置比大小——`staged_load_app` 定义在
    // `fh_show_staged` 之前，比位置会得到相反结论（这条门禁最初就这么错过一次）。
    let shim = read("src-tauri/src/shell/webview_shim.c");
    assert!(
        shim.contains("fn_load_html(view, splash"),
        "shim 必须自己加载启动屏"
    );
    assert!(
        shim.contains("fn_g_timeout_add(120, (void *)staged_load_app, view)"),
        "真页面必须在启动屏 FINISHED 后由一个 120ms 定时器触发换页，\
         否则启动屏来不及落帧就被替换，等于没画"
    );
    assert!(
        shim.contains("staged_stage == 0") && shim.contains("staged_stage == 2"),
        "两段加载必须用状态机区分「启动屏完成」与「真页面完成」，\
         否则 dom-ready 会被启动屏的 FINISHED 提前打点"
    );
    assert!(
        shim.contains("staged_timeout") && shim.contains("8000"),
        "两段加载要留超时兜底：主页面异常时窗口仍有启动屏 + 崩溃提示能收尾"
    );
}

/// 软件绘制必须是**默认**，不能拿「有没有 GPU」当开关。
///
/// 2026-12-10 真机（:0，hisi-dpu-drm）：开合成时 WebKit 照常报
/// `ui first frame painted`，但**新帧永远不提交上屏**——窗口停在启动屏不动，
/// 冷启动连启动屏都上不去，只剩一片近黑的底色（用户报的「黑屏」）。
/// 更糟的是它把验收变成了两条路：开发机看不到 `/dev/dri` 就自动关合成，
/// 所以本地永远绿，实际会话永远黑。
///
/// 所以锁三条：不许再有 `/dev/dri` 条件、必须无条件设软件绘制、必须留逃生门。
#[test]
fn software_paint_is_the_default_regardless_of_gpu() {
    let webview = read("src-tauri/src/shell/webview.rs");
    assert!(
        !webview.contains("&& !std::path::Path::new(\"/dev/dri\").exists()"),
        "不许再拿 /dev/dri 当合成器开关：本机有 GPU 但合成器不提交帧，\
         结局是「窗口出来但黑屏」，而且开发机与真机走两条不同渲染路径，验收必然失真"
    );
    assert!(
        webview.contains("std::env::set_var(\"WEBKIT_DISABLE_COMPOSITING_MODE\", \"1\");"),
        "必须无条件设 WEBKIT_DISABLE_COMPOSITING_MODE=1"
    );
    assert!(
        webview.contains("FLUXHUB_COMPOSITING"),
        "要留逃生门 FLUXHUB_COMPOSITING=1：将来换到合成器正常的机器或做对比实验还得能开回去"
    );
    assert!(
        webview.contains(r#"boot_mark(if std::path::Path::new("/dev/dri").exists()"#),
        "仍然要记录「有没有 GPU」这个事实，只是它不再决定渲染路径——\
         排查时要能一眼看出这台机器属于哪一类"
    );
}
