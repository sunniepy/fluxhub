//! 链接 libmpv。
//!
//! 本机只装了运行时 `libmpv.so.1`（无 `libmpv.so` 开发软链、无 mpv/client.h），
//! 所以不能走 pkg-config / libmpv2-sys 预生成绑定，改用精确文件名链接，
//! 配合自写最小 FFI（只声明 0.32 实际导出的函数）。
include!("../shared/build_version.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../shared/build_version.rs");
    root_version();

    // libmpv 与 GTK/WebKit 都只在 Linux 真窗口后端用得上。
    // Windows/Qt6 壳链接本库时（--no-default-features）不该在这里要求 .so。
    #[cfg(target_os = "linux")]
    {
        // 显式给出搜索路径（Debian/Ubuntu aarch64 多架构目录），再按实体名链接。
        for dir in [
            "/usr/lib/aarch64-linux-gnu",
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib",
            "/usr/local/lib",
        ] {
            if std::path::Path::new(dir).is_dir() {
                println!("cargo:rustc-link-search=native={dir}");
            }
        }
        println!("cargo:rustc-link-arg=-l:libmpv.so.1");
        // EGL 运行时（Linux 真 GL 后端）。用实体名而不是 -lEGL：运行时环境通常
        // 没有 libEGL.so 开发软链，但一定有 libEGL.so.1。只在 platform-linux
        // 下链接，避免 Qt6/Windows 壳的 --no-default-features 构建被 EGL 拖累。
        if std::env::var_os("CARGO_FEATURE_PLATFORM_LINUX").is_some() {
            println!("cargo:rustc-link-arg=-l:libEGL.so.1");
            // EGL 显式使用 X11 platform display；同时把该 Display 交给 mpv 做硬解。
            println!("cargo:rustc-link-arg=-l:libX11.so.6");
        }

        // S0 Linux WebKit 壳：C shim 只负责系统库加载与稳定 C ABI，不包含业务逻辑。
        cc::Build::new()
            .file("src/shell/webview_shim.c")
            .compile("fluxhub-webview-shim");
        println!("cargo:rerun-if-changed=src/shell/webview_shim.c");
        println!("cargo:rerun-if-changed=assets/index.html");
    }
}
