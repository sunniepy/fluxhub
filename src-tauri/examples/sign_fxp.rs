//! 给 flux.plugin.json 生成 ED25519 签名（正式轨道）。
//!
//! 用法：`cargo run --no-default-features --example sign_fxp -- <seed文件> <manifest文件>`
//! 输出 `ed25519:<128 hex>`，把它写进 .fxp 包内的 `flux.plugin.sig`。
//! seed 文件由 `gen_signing_key` 生成，必须留在仓库外。

use ed25519_dalek::{Signer, SigningKey};

fn main() {
    let mut args = std::env::args().skip(1);
    let seed_path = args
        .next()
        .expect("用法: sign_fxp <seed文件> <manifest文件>");
    let manifest_path = args.next().expect("缺少 manifest 文件参数");
    let seed_hex = std::fs::read_to_string(&seed_path).expect("读不到 seed 文件");
    let seed_hex = seed_hex.trim();
    let seed: [u8; 32] = (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&seed_hex[i..i + 2], 16).expect("seed 不是 64 位 hex"))
        .collect::<Vec<_>>()
        .try_into()
        .expect("seed 必须是 32 字节");
    let sk = SigningKey::from_bytes(&seed);
    let manifest = std::fs::read(&manifest_path).expect("读不到 manifest");
    let signature = sk.sign(&manifest);
    // 同时打印 manifest 的 sha256 便于核对（与 sig 格式无关）。
    let digest = fluxhub::kernel::sha256_hex(&manifest);
    let sig_hex: String = signature
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    println!("manifest sha256: {digest}");
    println!("signature:       ed25519:{sig_hex}");
}
