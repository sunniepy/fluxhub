// 构建脚本共用：仓库根 `VERSION` 是版本号的唯一来源。
//
// 由各 crate 的 `build.rs` 通过 `include!("../shared/build_version.rs")` 引入：
// - `root_version` 读取并校验 `VERSION`，注入编译期环境变量 `FLUXHUB_VERSION`；
// - `assert_tauri_conf_version` 供 Tauri 壳校验 `tauri.conf.json` 与 `VERSION` 一致
//   （Tauri 打包与窗口资源版本读的是配置文件，不能像 Rust 常量那样运行时取 env）。

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR 未设置"));
    manifest_dir
        .parent()
        .expect("crate 应位于仓库一级子目录")
        .to_path_buf()
}

fn read_semver(path: &Path) -> String {
    println!("cargo:rerun-if-changed={}", path.display());
    let text = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("无法读取版本单一来源 {}：{e}", path.display()));
    let version = text.trim().to_string();
    let valid = version.split('.').count() == 3
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
    if !valid {
        panic!("{} 不是合法的 x.y.z 版本号：{version:?}", path.display());
    }
    version
}

#[allow(dead_code)]
pub fn root_version() -> String {
    let version = read_semver(&repo_root().join("VERSION"));
    println!("cargo:rustc-env=FLUXHUB_VERSION={version}");
    version
}

fn tauri_conf_version(text: &str) -> Option<String> {
    let key = "\"version\"";
    let after_key = &text[text.find(key)? + key.len()..];
    let after_colon = after_key.split_once(':')?.1.trim_start();
    let after_quote = after_colon.strip_prefix('"')?;
    let end = after_quote.find('"')?;
    Some(after_quote[..end].to_string())
}

#[allow(dead_code)]
pub fn assert_tauri_conf_version(conf_rel: &str, expected: &str) {
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR 未设置"));
    let path = manifest_dir.join(conf_rel);
    println!("cargo:rerun-if-changed={}", path.display());
    let text =
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("无法读取 {}：{e}", path.display()));
    let actual = tauri_conf_version(&text)
        .unwrap_or_else(|| panic!("{} 缺少 version 字段", path.display()));
    if actual != expected {
        panic!(
            "{} 的 version={actual} 与 VERSION={expected} 不一致；请运行 `node scripts/sync-version.mjs`",
            path.display()
        );
    }
}