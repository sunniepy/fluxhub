//! 生成 FluxHub 插件签名密钥对（ED25519）。
//!
//! - 私钥 seed 写到仓库外路径（默认 `<workspace>/../.fluxhub-signing/dev.seed`），
//!   只用于本地给 .fxp 签名，**绝不入库**；
//! - stdout 打印 32 字节公钥 hex，把它填进 kernel/installer.rs 的 `TRUSTED_PUBKEY`。
//!
//! 用法：`cargo run --example gen_signing_key -- <seed输出路径>`
//! 换密钥时重跑本工具 → 更新公钥常量 → 用新私钥重签所有正式包。

use ed25519_dalek::{SigningKey, VerifyingKey};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "../.fluxhub-signing/dev.seed".to_string());
    let mut seed = [0u8; 32];
    if let Ok(f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let mut f = f;
        f.read_exact(&mut seed).expect("read urandom");
    } else {
        // Windows：用系统时间 + 进程 id 拼一个种子再哈希（仅开发密钥，非生产 CA）。
        use sha2::{Digest, Sha256};
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let input = format!("{}-{}", n, std::process::id());
        seed.copy_from_slice(&Sha256::digest(input.as_bytes())[..32]);
    }
    let sk = SigningKey::from_bytes(&seed);
    let vk: VerifyingKey = sk.verifying_key();
    if let Some(parent) = std::path::Path::new(&out).parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(&out, hex(&seed).as_bytes()).expect("write seed");
    println!("seed written to: {out} (KEEP IT OUT OF THE REPO)");
    println!("public key hex: {}", hex(vk.as_bytes()));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
