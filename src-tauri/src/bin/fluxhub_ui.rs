//! S0 正式桌面入口：原生 WebKit 加载同一份 Svelte bundle。
fn main() {
    #[cfg(target_os = "linux")]
    {
        if let Err(error) = fluxhub::shell::webview::run() {
            fluxhub::elog!("FluxHub 启动失败：{error}");
            std::process::exit(2);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        fluxhub::elog!("FluxHub UI: Windows Tauri2 适配器尚未实现（S11）");
        std::process::exit(2);
    }
}
