include!("../shared/build_version.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../shared/build_version.rs");
    let version = root_version();
    assert_tauri_conf_version("tauri.conf.json", &version);
    tauri_build::build()
}
