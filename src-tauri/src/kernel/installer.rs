//! 九步安装流程（§4.10.2）+ 签名插槽（§4.10.5 ED25519 信任模型）。
//! 任一步失败原子回滚：不触碰注册表、不留临时态。
use crate::kernel::manifest::{self, Manifest, TrustLevel};
use crate::kernel::registry::Registry;
use crate::kernel::zip_reader::{read_zip, write_zip_stored};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};


#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallStep {
    SelectPackage,
    TempExtract,
    ValidateManifest,
    ConflictCheck,
    SignatureCheck,
    StaticPrecheck,
    UserConfirm,
    CommitDisabled,
    CatalogCache,
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("E_PACKAGE_READ at {0:?}: {1}")]
    PackageRead(InstallStep, String),
    #[error("E_MANIFEST_INVALID at {0:?}: {1}")]
    ManifestInvalid(InstallStep, String),
    #[error("E_CONFLICT at {0:?}: same id installed v{1}")]
    Conflict(InstallStep, String),
    #[error("E_TAMPERED at {0:?}: signature mismatch")]
    Tampered(InstallStep),
    #[error("E_UNSAFE_ENTRY at {0:?}: {1}")]
    UnsafeEntry(InstallStep, String),
    #[error("E_NEED_CONFIRM at {0:?}: unsigned/permission escalation requires user confirm")]
    NeedConfirm(InstallStep),
    #[error("E_KERNEL at {0:?}: {1}")]
    Kernel(InstallStep, String),
}

/// 签名验证插槽：正式 ED25519 内置可信公钥在壳体层接入（S1.8）；
/// 开发期用 SHA-256 摘要比对（sig = "sha256:<hex>"），错值即 tampered。
pub trait SignatureVerifier: Send {
    fn verify(&self, payload: &[u8], sig: &str) -> Result<TrustLevel, InstallError>;
}

pub struct Sha256DevVerifier;

impl SignatureVerifier for Sha256DevVerifier {
    fn verify(&self, payload: &[u8], sig: &str) -> Result<TrustLevel, InstallError> {
        if sig == format!("sha256:{}", super::sha256_hex(payload)) {
            Ok(TrustLevel::Signed)
        } else {
            Err(InstallError::Tampered(InstallStep::SignatureCheck))
        }
    }
}

/// 未签名包：sig 文件缺失或写 "unsigned"。
pub struct AllowUnsignedDevVerifier;

impl SignatureVerifier for AllowUnsignedDevVerifier {
    fn verify(&self, payload: &[u8], sig: &str) -> Result<TrustLevel, InstallError> {
        if sig == "unsigned" {
            return Ok(TrustLevel::Unsigned);
        }
        Sha256DevVerifier.verify(payload, sig)
    }
}

/// 正式信任根：内置 ED25519 公钥（开发期密钥对，见 `examples/gen_signing_key.rs`）。
/// 私钥在仓库外，仅用于给正式包签名；这里只嵌公钥，验签不需要私钥。
const TRUSTED_PUBKEY_HEX: &str = "97de951c10b3f459e8f3f86f6206bf1a26cd834b5ab22f83db8259fe24043f59";

fn hex_to_bytes(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// 用给定公钥验一段 `ed25519:<128 hex>` 签名。公开以便门禁用测试密钥验证算法链路
/// （生产调用方用内置 [`TRUSTED_PUBKEY_HEX`]）。失败一律 Tampered，不静默放行。
pub fn verify_ed25519(
    payload: &[u8],
    sig_hex: &str,
    pubkey_hex: &str,
) -> Result<TrustLevel, InstallError> {
    let pub_bytes =
        hex_to_bytes(pubkey_hex).ok_or(InstallError::Tampered(InstallStep::SignatureCheck))?;
    let sig_bytes =
        hex_to_bytes(sig_hex).ok_or(InstallError::Tampered(InstallStep::SignatureCheck))?;
    let vk = VerifyingKey::from_bytes(
        pub_bytes
            .as_slice()
            .try_into()
            .map_err(|_| InstallError::Tampered(InstallStep::SignatureCheck))?,
    )
    .map_err(|_| InstallError::Tampered(InstallStep::SignatureCheck))?;
    let signature = Signature::from_slice(&sig_bytes)
        .map_err(|_| InstallError::Tampered(InstallStep::SignatureCheck))?;
    vk.verify(payload, &signature)
        .map(|()| TrustLevel::Signed)
        .map_err(|_| InstallError::Tampered(InstallStep::SignatureCheck))
}

/// 生产验签器（双轨过渡）：
/// - `ed25519:<128 hex>`：用内置公钥验 manifest 字节 → Signed，验不过即 Tampered（正式轨道）；
/// - `sha256:<64 hex>`：开发期自签包兼容通道 → Signed（不破坏已发布的 10 个包）；
/// - `unsigned` → Unsigned（强制二次确认 + 默认禁用）；
/// - 其余格式一律 Tampered（不静默放行）。
///
/// 为何双轨：现有 10 个仓库包都是 sha256 自签，硬切 ED25519 会让所有老包升级被拒。
/// 新包签名工具产 `ed25519:` 签名，逐步替换；sha256 通道留作 legacy，将来可按需摘除。
pub struct TrustedVerifier;

impl SignatureVerifier for TrustedVerifier {
    fn verify(&self, payload: &[u8], sig: &str) -> Result<TrustLevel, InstallError> {
        if sig == "unsigned" {
            return Ok(TrustLevel::Unsigned);
        }
        if let Some(hex) = sig.strip_prefix("ed25519:") {
            return verify_ed25519(payload, hex, TRUSTED_PUBKEY_HEX);
        }
        // 兼容通道：旧 sha256 自签包。
        Sha256DevVerifier.verify(payload, sig)
    }
}

/// inspect 产物（步骤 1–6）：待确认的安装计划，未触碰注册表。
#[derive(Debug)]
pub struct PendingInstall {
    pub manifest: Manifest,
    pub trust: TrustLevel,
    pub needs_second_confirm: bool,
    pub files: Vec<(String, Vec<u8>)>,
}

/// 步骤 7–9 的产物。
#[derive(Debug, Clone, PartialEq)]
pub struct InstallReport {
    pub id: String,
    pub version: String,
    pub trust: TrustLevel,
    pub enabled: bool,
}

fn sig_of(files: &[(String, Vec<u8>)]) -> Option<String> {
    files
        .iter()
        .find(|(n, _)| n == "flux.plugin.sig")
        .map(|(_, d)| String::from_utf8_lossy(d).trim().to_string())
}

/// 步骤 1–6：选包 → 临时解压 → 校验 → 冲突 → 验签 → 静态预检。
/// `existing_ids` 用于同名冲突检测；全程只读内存，失败零副作用。
pub fn inspect(
    bytes: &[u8],
    verifier: &dyn SignatureVerifier,
    existing_ids: &[String],
) -> Result<PendingInstall, InstallError> {
    // ① 选包（zip 头）—— 由 read_zip 承担
    // ② 隔离目录临时解压（内存暂存）
    let files: Vec<(String, Vec<u8>)> = read_zip(bytes)
        .map_err(|e| InstallError::PackageRead(InstallStep::TempExtract, e))?
        .into_iter()
        .map(|e| (e.name, e.data))
        .collect();
    // ③ 校验根目录 flux.plugin.json + schema + ID；icon 同级
    let manifest_idx = files
        .iter()
        .position(|(n, _)| n == "flux.plugin.json")
        .ok_or_else(|| {
            InstallError::ManifestInvalid(
                InstallStep::ValidateManifest,
                "missing root flux.plugin.json".into(),
            )
        })?;
    let manifest_bytes = files[manifest_idx].1.clone();
    if !files
        .iter()
        .any(|(n, _)| n == "icon.svg" || n == "icon.png")
    {
        return Err(InstallError::ManifestInvalid(
            InstallStep::ValidateManifest,
            "missing icon.svg/png".into(),
        ));
    }
    // 一个 zip 只含一个插件：仅允许根文件 + assets/entry/resources 子目录
    let bad = files.iter().find(|(n, _)| {
        n.contains('/')
            && !n.starts_with("assets/")
            && !n.starts_with("entry/")
            && !n.starts_with("resources/")
    });
    if let Some((name, _)) = bad {
        return Err(InstallError::ManifestInvalid(
            InstallStep::ValidateManifest,
            format!("unexpected entry outside plugin root: {name}"),
        ));
    }
    let m: Manifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| InstallError::ManifestInvalid(InstallStep::ValidateManifest, e.to_string()))?;
    manifest::validate(&m)
        .map_err(|e| InstallError::ManifestInvalid(InstallStep::ValidateManifest, e.to_string()))?;
    // ④ 同名冲突
    if existing_ids.contains(&m.id) {
        return Err(InstallError::Conflict(
            InstallStep::ConflictCheck,
            m.version,
        ));
    }
    // ⑤ 签名校验得信任等级（未签名 = 需二次确认）
    let sig = sig_of(&files).unwrap_or_else(|| "unsigned".into());
    let trust = verifier.verify(&manifest_bytes, &sig)?;
    // ⑥ 静态预检：slot 白名单 + manifest 完整性（validate 已查一遍，这里是安装口的二次拦截）
    for slot in &m.contributes.slots {
        if !crate::kernel::slots::SLOT_WHITELIST.contains(&slot.slot()) {
            return Err(InstallError::Kernel(
                InstallStep::StaticPrecheck,
                crate::kernel::KernelError::SlotNotWhitelisted(slot.slot().to_string()).to_string(),
            ));
        }
    }
    let needs_second_confirm = trust == TrustLevel::Unsigned;
    Ok(PendingInstall {
        manifest: m,
        trust,
        needs_second_confirm,
        files,
    })
}

/// 步骤 ⑦：用户确认 + 复核签名（确认期间包内容可能被替换）。
fn confirm_and_recheck(
    pending: &PendingInstall,
    user_confirmed: bool,
    verifier: &dyn SignatureVerifier,
) -> Result<TrustLevel, InstallError> {
    if pending.needs_second_confirm && !user_confirmed {
        return Err(InstallError::NeedConfirm(InstallStep::UserConfirm));
    }
    let manifest_bytes = &pending
        .files
        .iter()
        .find(|(n, _)| n == "flux.plugin.json")
        .unwrap()
        .1;
    let sig = sig_of(&pending.files).unwrap_or_else(|| "unsigned".into());
    let trust = verifier.verify(manifest_bytes, &sig)?;
    if trust != pending.trust {
        return Err(InstallError::Tampered(InstallStep::UserConfirm));
    }
    Ok(trust)
}

/// 步骤 7–9：用户确认 → 移入正式目录写清单缓存（默认禁用）→ 清临时目录。
/// 原子性：load 失败时注册表由 load_with 内部保证不进入半状态。
pub fn commit(
    reg: &mut Registry,
    pending: PendingInstall,
    user_confirmed: bool,
    verifier: &dyn SignatureVerifier,
) -> Result<InstallReport, InstallError> {
    // ⑦ 用户确认：未签名二次确认；确认缺失即拒绝（安装后零残留）
    let trust = confirm_and_recheck(&pending, user_confirmed, verifier)?;
    // ⑧ 移入正式目录写清单缓存、默认禁用
    let plugin = pending.builtin_plugin()?;
    let id = plugin.manifest().id.clone();
    let version = plugin.manifest().version.clone();
    reg.load_disabled(plugin)
        .map_err(|e| InstallError::Kernel(InstallStep::CommitDisabled, e.to_string()))?;
    reg.storage()
        .ns_set("market.catalog", &format!("{id}.version"), &version)
        .map_err(|e| InstallError::Kernel(InstallStep::CatalogCache, e.to_string()))?;
    // ⑨ 清临时目录 = PendingInstall drop（files 随作用域释放）
    Ok(InstallReport {
        id,
        version,
        trust,
        enabled: false,
    })
}

/// 步骤 7–9（升级路径）：确认与签名复核同 [`commit`]；步骤⑧ 用同 id 新包替换旧插件，
/// 并保留旧插件原本的启停状态（升级不该把用户启用中的插件悄悄关掉）。
pub fn commit_replace(
    reg: &mut Registry,
    pending: PendingInstall,
    user_confirmed: bool,
    verifier: &dyn SignatureVerifier,
) -> Result<InstallReport, InstallError> {
    let trust = confirm_and_recheck(&pending, user_confirmed, verifier)?;
    let plugin = pending.builtin_plugin()?;
    let id = plugin.manifest().id.clone();
    let version = plugin.manifest().version.clone();
    let was_enabled = reg
        .replace_disabled(plugin)
        .map_err(|e| InstallError::Kernel(InstallStep::CommitDisabled, e.to_string()))?;
    if was_enabled {
        reg.set_enabled(&id, true)
            .map_err(|e| InstallError::Kernel(InstallStep::CommitDisabled, e.to_string()))?;
    }
    reg.storage()
        .ns_set("market.catalog", &format!("{id}.version"), &version)
        .map_err(|e| InstallError::Kernel(InstallStep::CatalogCache, e.to_string()))?;
    Ok(InstallReport {
        id,
        version,
        trust,
        enabled: was_enabled,
    })
}

/// 打 .fxp（测试与打包脚本共用逻辑）：manifest + sig + icon，根目录平铺。
pub fn pack_fxp(manifest_json: &str, icon_svg: &str) -> Vec<u8> {
    let sig = format!("sha256:{}", super::sha256_hex(manifest_json));
    write_zip_stored(&[
        ("flux.plugin.json", manifest_json.as_bytes()),
        ("flux.plugin.sig", sig.as_bytes()),
        ("icon.svg", icon_svg.as_bytes()),
    ])
}

impl PendingInstall {
    /// 第 ⑧ 步构造插件：支持 `builtin`（通用资源壳 / 已知 S4 源适配器）与
    /// `quickjs`（入口脚本取自包内 `manifest.entry`，跨平台 vendored QuickJS）。
    /// 其余运行时（process / resource）明确拒装，不假装装成功。
    fn builtin_plugin(&self) -> Result<Box<dyn crate::kernel::Plugin>, InstallError> {
        crate::plugins::plugin_from_files(&self.manifest, &self.files)
            .map_err(|e| InstallError::Kernel(InstallStep::CommitDisabled, e.to_string()))
    }
}

/// 通用资源插件壳：按 manifest 贡献装载，无业务逻辑（资源型/待绑缝）。
pub struct GenericResourcePlugin {
    manifest: Manifest,
}

impl GenericResourcePlugin {
    pub fn new(manifest: Manifest) -> Self {
        Self { manifest }
    }
}

impl crate::kernel::Plugin for GenericResourcePlugin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(
        &mut self,
        host: &mut crate::kernel::Host,
    ) -> Result<(), crate::kernel::KernelError> {
        host.events
            .emit(&self.manifest.id, "plugin:enabled", serde_json::json!({}));
        Ok(())
    }

    fn on_disable(
        &mut self,
        _host: &mut crate::kernel::Host,
    ) -> Result<(), crate::kernel::KernelError> {
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
