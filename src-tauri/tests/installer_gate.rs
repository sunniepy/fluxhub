//! installer 门禁（§4.10.2 九步 / §4.10.4 包结构 / §4.10.5 安全细则）。
use fluxhub::kernel::installer::{
    commit, inspect, pack_fxp, verify_ed25519, AllowUnsignedDevVerifier, InstallError,
    Sha256DevVerifier, SignatureVerifier, TrustedVerifier,
};
use fluxhub::kernel::manifest::TrustLevel;
use fluxhub::kernel::registry::Registry;
use fluxhub::kernel::zip_reader::{read_zip, write_zip_stored};

const PKGS: &[(&str, &str, &str)] = &[
    (
        "acme.subtitle-parser",
        include_str!("../../plugins/acme.subtitle-parser/flux.plugin.json"),
        include_str!("../../plugins/acme.subtitle-parser/icon.svg"),
    ),
    (
        "acme.translate",
        include_str!("../../plugins/acme.translate/flux.plugin.json"),
        include_str!("../../plugins/acme.translate/icon.svg"),
    ),
    (
        "acme.tts",
        include_str!("../../plugins/acme.tts/flux.plugin.json"),
        include_str!("../../plugins/acme.tts/icon.svg"),
    ),
    (
        "acme.local-file",
        include_str!("../../plugins/acme.local-file/flux.plugin.json"),
        include_str!("../../plugins/acme.local-file/icon.svg"),
    ),
    (
        "acme.epg-xmltv",
        include_str!("../../plugins/acme.epg-xmltv/flux.plugin.json"),
        include_str!("../../plugins/acme.epg-xmltv/icon.svg"),
    ),
    (
        "acme.download-direct",
        include_str!("../../plugins/acme.download-direct/flux.plugin.json"),
        include_str!("../../plugins/acme.download-direct/icon.svg"),
    ),
];

/// .fxp 打包 ↔ 读取往返（stored），manifest 在 zip 根、sig 与 icon 同级。
#[test]
fn fxp_roundtrip() {
    let (id, m, icon) = PKGS[0];
    let fxp = pack_fxp(m, icon);
    let entries = read_zip(&fxp).expect("read back");
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["flux.plugin.json", "flux.plugin.sig", "icon.svg"],
        "{id}"
    );
    assert_eq!(entries[0].data, m.as_bytes());
    assert!(entries[1].data.starts_with(b"sha256:"));
}

/// 九步安装：6 个 acme 包全部成功、默认禁用、清单缓存、信任等级 Signed。
#[test]
fn install_all_six_default_disabled() {
    let mut reg = Registry::new().unwrap();
    let before = reg.ids().len(); // 12 常用集为空仓时为 0；用空仓验证
    for (id, m, icon) in PKGS {
        let fxp = pack_fxp(m, icon);
        let pending = inspect(&fxp, &Sha256DevVerifier, &reg.ids()).expect(*id);
        assert_eq!(pending.trust, TrustLevel::Signed);
        assert!(!pending.needs_second_confirm);
        let report = commit(&mut reg, pending, false, &Sha256DevVerifier).expect(*id);
        assert!(!report.enabled, "{id} must be disabled by default");
        assert!(reg.ids().contains(&format!("com.{id}")));
    }
    assert_eq!(reg.ids().len(), before + 6);
    assert!(reg
        .enabled_ids()
        .iter()
        .all(|i| !i.starts_with("com.acme.")));
    // 清单缓存（步骤⑨）
    assert!(reg
        .storage()
        .ns_get("market.catalog", "com.acme.translate.version")
        .unwrap()
        .is_some());
    // 启用后可正常 on_enable
    reg.enable("com.acme.translate").unwrap();
    assert!(reg.is_enabled("com.acme.translate"));
    // 卸载零残留
    reg.uninstall("com.acme.translate").unwrap();
    assert_eq!(reg.storage().ns_count("com.acme.translate").unwrap(), 0);
}

/// 篡改拒装：manifest 字节被改后签名不匹配 → E_TAMPERED，注册表零变化。
#[test]
fn tampered_package_rejected() {
    let (_, m, icon) = PKGS[0];
    let forged = m.replace("\"version\": \"0.6.0\"", "\"version\": \"9.9.9\"");
    assert_ne!(forged, m);
    let fxp = write_zip_stored(&[
        ("flux.plugin.json", forged.as_bytes()),
        ("flux.plugin.sig", "sha256:deadbeef".as_bytes()),
        ("icon.svg", icon.as_bytes()),
    ]);
    let reg = Registry::new().unwrap();
    let n = reg.ids().len();
    let err = inspect(&fxp, &Sha256DevVerifier, &reg.ids()).unwrap_err();
    assert!(matches!(err, InstallError::Tampered(_)), "{err}");
    assert_eq!(reg.ids().len(), n, "no side effects on reject");
}

/// 防穿越：zip 条目带 `..` 直接拒绝。
#[test]
fn traversal_entry_rejected() {
    let (_, m, _) = PKGS[1];
    let fxp = write_zip_stored(&[
        ("flux.plugin.json", m.as_bytes()),
        ("flux.plugin.sig", "sha256:deadbeef".as_bytes()),
        ("icon.svg", "<svg/>".as_bytes()),
        ("../../../etc/passwd", b"evil"),
    ]);
    let err = inspect(&fxp, &Sha256DevVerifier, &[]).unwrap_err();
    assert!(
        matches!(err, InstallError::PackageRead(_, ref msg) if msg.contains("unsafe")),
        "{err}"
    );
}

/// 同名冲突：同一 id 装两次 → E_CONFLICT（提示覆盖/取消由 UI 层处理）。
#[test]
fn duplicate_id_conflict() {
    let (_, m, icon) = PKGS[2];
    let fxp = pack_fxp(m, icon);
    let mut reg = Registry::new().unwrap();
    let pending = inspect(&fxp, &Sha256DevVerifier, &reg.ids()).unwrap();
    commit(&mut reg, pending, false, &Sha256DevVerifier).unwrap();
    let err = inspect(&fxp, &Sha256DevVerifier, &reg.ids()).unwrap_err();
    assert!(matches!(err, InstallError::Conflict(_, _)), "{err}");
}

/// 未签名包：必须用户二次确认；未确认即拒绝（零副作用）。
#[test]
fn unsigned_requires_second_confirm() {
    let (_, m, icon) = PKGS[3];
    let fxp = write_zip_stored(&[
        ("flux.plugin.json", m.as_bytes()),
        ("flux.plugin.sig", b"unsigned"),
        ("icon.svg", icon.as_bytes()),
    ]);
    let mut reg = Registry::new().unwrap();
    let pending = inspect(&fxp, &AllowUnsignedDevVerifier, &reg.ids()).unwrap();
    assert_eq!(pending.trust, TrustLevel::Unsigned);
    assert!(pending.needs_second_confirm);
    let err = commit(&mut reg, pending, false, &AllowUnsignedDevVerifier).unwrap_err();
    assert!(matches!(err, InstallError::NeedConfirm(_)), "{err}");
    // 确认后可装
    let pending = inspect(&fxp, &AllowUnsignedDevVerifier, &reg.ids()).unwrap();
    let report = commit(&mut reg, pending, true, &AllowUnsignedDevVerifier).unwrap();
    assert_eq!(report.trust, TrustLevel::Unsigned);
}

/// 缺 icon / 缺 manifest → 校验步拒绝。
#[test]
fn missing_root_files_rejected() {
    let (_, m, icon) = PKGS[4];
    let no_icon = write_zip_stored(&[
        ("flux.plugin.json", m.as_bytes()),
        ("flux.plugin.sig", b"unsigned"),
    ]);
    assert!(inspect(&no_icon, &AllowUnsignedDevVerifier, &[]).is_err());
    let no_manifest = write_zip_stored(&[("icon.svg", icon.as_bytes())]);
    assert!(inspect(&no_manifest, &AllowUnsignedDevVerifier, &[]).is_err());
}

/// 交叉验证：scripts/pack_fxp.py 打的 deflate .fxp 可被读取、验签通过、id 与文件名一致。
#[test]
fn python_packed_fxps_readable_and_signed() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../build/fxp");
    if !dir.exists() {
        return; // 未打包环境跳过（打包脚本可重建）
    }
    for (id, m, _icon) in PKGS {
        let path = dir.join(format!("com.{id}.fxp"));
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let pending = inspect(&bytes, &Sha256DevVerifier, &[]).expect(*id);
        assert_eq!(
            pending.manifest.id,
            format!("com.{id}"),
            "id must match filename"
        );
        assert_eq!(
            pending.manifest.id,
            serde_json::from_str::<fluxhub::kernel::Manifest>(m)
                .unwrap()
                .id
        );
    }
}

/// ED25519 正式验签（双轨过渡的三轨）：
/// ① ed25519 签名用正确公钥验过 → Signed；换错误公钥/篡改字节 → Tampered；
/// ② sha256 旧自签包仍走兼容通道 → Signed（不破坏已发版的 10 个包）；
/// ③ unsigned → Unsigned；未知 sig 格式 → Tampered（不静默放行）。
#[test]
fn trusted_verifier_three_tracks_and_tamper_rejection() {
    use ed25519_dalek::{Signer, SigningKey};

    let payload = b"{\"id\":\"com.acme.demo\",\"version\":\"1.0.0\"}";
    // 测试密钥对（不入库、不碰仓库外的开发 seed）。
    let seed = [7u8; 32];
    let sk = SigningKey::from_bytes(&seed);
    let pub_hex: String = sk
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let sig_bytes = sk.sign(payload).to_bytes();
    let sig_hex: String = sig_bytes.iter().map(|b| format!("{b:02x}")).collect();

    // ① 正向：正确公钥验过。
    assert!(matches!(
        verify_ed25519(payload, &sig_hex, &pub_hex),
        Ok(TrustLevel::Signed)
    ));
    // 换一个公钥 → Tampered；篡改 payload → Tampered。
    let other_pub: String = SigningKey::from_bytes(&[9u8; 32])
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(matches!(
        verify_ed25519(payload, &sig_hex, &other_pub),
        Err(InstallError::Tampered(_))
    ));
    assert!(matches!(
        verify_ed25519(b"tampered", &sig_hex, &pub_hex),
        Err(InstallError::Tampered(_))
    ));
    // 非法签名 hex → Tampered（不是 panic）。
    assert!(matches!(
        verify_ed25519(payload, "zzzz", &pub_hex),
        Err(InstallError::Tampered(_))
    ));

    // ② sha256 兼容通道 + ③ unsigned + 未知格式：走生产 TrustedVerifier。
    let v = TrustedVerifier;
    let sha_sig = format!("sha256:{}", {
        use sha2::{Digest, Sha256};
        Sha256::digest(payload)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    });
    assert!(matches!(
        v.verify(payload, &sha_sig),
        Ok(TrustLevel::Signed)
    ));
    assert!(matches!(
        v.verify(payload, "unsigned"),
        Ok(TrustLevel::Unsigned)
    ));
    assert!(matches!(
        v.verify(payload, "garbage"),
        Err(InstallError::Tampered(_))
    ));
    // 内置公钥与测试公钥不同：用测试签名喂生产 verifier 应被拒（证明它确实用内置公钥）。
    assert!(matches!(
        v.verify(payload, &format!("ed25519:{sig_hex}")),
        Err(InstallError::Tampered(_))
    ));
}
