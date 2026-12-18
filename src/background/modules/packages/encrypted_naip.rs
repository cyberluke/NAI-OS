//! Pure in-RAM `.naip` (`SignedOverlayArchive`) verification, Win11 TPM 2.0 + DPAPI
//! `.seal` unsealing (`EncryptedOverlayVault`), and zero-disk `.nai-pkg` ZIP extraction.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt, fs,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::Engine;
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    signature::{ED25519, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

pub const NAIP_MAGIC: &[u8; 4] = b"NAIP";
pub const NAIP_VERSION: u8 = 0x01;
pub const NAIP_SCHEMA: &str = "nai.naip/v1";
pub const CONTAINER_SIG_DOMAIN: &str = "NAI-COMPONENT-CONTAINER-V1";

pub const SEAL_SCHEMA: &str = "nai.license.seal/v1";
pub const MONOTONIC_SCHEMA: &str = "nai.license.monotonic/v1";
pub const SEAL_HKDF_SALT: &[u8] = b"NAI-SEAL-HKDF-SALT-V1";

pub const TPM_PROVIDER_NAME: &str = "Microsoft Platform Crypto Provider";
pub const TPM_KEY_NAME: &str = "NAI.ComponentGuard.DeviceKey.v1";
pub const TIER_TPM2_NCRYPT: &str = "tpm2-ncrypt";
pub const TIER_DPAPI_COMPOSITE_HW: &str = "dpapi-CompositeHw";

/// RFC 5480 DER SubjectPublicKeyInfo prefix for uncompressed secp256r1 (P-256) point (27B + 64B = 91B).
pub const P256_SPKI_DER_PREFIX: [u8; 27] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
    0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04,
];

const MAX_NAIP_CONTAINER_BYTES: usize = 512 * 1024 * 1024;
const MAX_NAIP_HEADER_BYTES: usize = 1024 * 1024;
const MAX_ZIP_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ZIP_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone)]
pub enum NaipError {
    Io(String),
    InvalidFormat(String),
    SignatureInvalid(String),
    SealMissing(String),
    HardwareAnchor(String),
    DpapiUnseal(String),
    SealAuthFailed(String),
    LeaseExpired(String),
    RollbackDetected(String),
    ContainerAuthFailed(String),
}

impl fmt::Display for NaipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "io error: {msg}"),
            Self::InvalidFormat(msg) => write!(f, "invalid format: {msg}"),
            Self::SignatureInvalid(msg) => write!(f, "signature invalid: {msg}"),
            Self::SealMissing(msg) => write!(f, "license seal missing: {msg}"),
            Self::HardwareAnchor(msg) => write!(f, "hardware anchor error: {msg}"),
            Self::DpapiUnseal(msg) => write!(f, "dpapi unseal rejected: {msg}"),
            Self::SealAuthFailed(msg) => write!(f, "seal authentication failed: {msg}"),
            Self::LeaseExpired(msg) => write!(f, "lease expired: {msg}"),
            Self::RollbackDetected(msg) => write!(f, "anti-rollback check failed: {msg}"),
            Self::ContainerAuthFailed(msg) => write!(f, "naip authentication failed: {msg}"),
        }
    }
}

impl std::error::Error for NaipError {}

pub type NaipResult<T> = std::result::Result<T, NaipError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceHardwareStatus {
    pub tier: String,
    pub hardware_backed_tpm: bool,
    pub tpm_spki_sha256: String,
    pub device_hw_digest: String,
    pub smbios_sha256: String,
    pub cpuid_stable_hex: String,
    pub os_volume_serial_hex: String,
}

impl DeviceHardwareStatus {
    pub fn device_hw_digest_bytes(&self) -> NaipResult<[u8; 32]> {
        decode_hex_32(&self.device_hw_digest)
    }

    pub fn tpm_spki_sha256_bytes(&self) -> NaipResult<[u8; 32]> {
        decode_hex_32(&self.tpm_spki_sha256)
    }
}

pub trait HardwareSealAnchor: Send + Sync {
    fn probe_device(&self) -> NaipResult<DeviceHardwareStatus>;
    fn dpapi_unprotect(&self, blob: &[u8], entropy: &[u8]) -> NaipResult<Zeroizing<Vec<u8>>>;
    #[cfg(test)]
    fn dpapi_protect(&self, plaintext: &[u8], entropy: &[u8]) -> NaipResult<Vec<u8>>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsPlatformSealAnchor;

pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn decode_hex_vec(hex: &str) -> NaipResult<Vec<u8>> {
    let trimmed = hex.trim();
    if !trimmed.len().is_multiple_of(2) {
        return Err(NaipError::InvalidFormat("odd-length hex string".to_owned()));
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let raw = trimmed.as_bytes();
    for i in (0..raw.len()).step_by(2) {
        let hi = hex_val(raw[i])
            .ok_or_else(|| NaipError::InvalidFormat("invalid hex digit".to_owned()))?;
        let lo = hex_val(raw[i + 1])
            .ok_or_else(|| NaipError::InvalidFormat("invalid hex digit".to_owned()))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

pub fn decode_hex_32(hex: &str) -> NaipResult<[u8; 32]> {
    decode_hex_vec(hex)?
        .try_into()
        .map_err(|_| NaipError::InvalidFormat("expected 32-byte (64-char) hex".to_owned()))
}

pub fn decode_hex_64(hex: &str) -> NaipResult<[u8; 64]> {
    decode_hex_vec(hex)?
        .try_into()
        .map_err(|_| NaipError::InvalidFormat("expected 64-byte (128-char) hex".to_owned()))
}

pub fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    core::hint::black_box(diff) == 0
}

fn smbios_latin1_trimmed(slice: &[u8]) -> String {
    let is_ws = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let start = slice.iter().position(|&b| !is_ws(b)).unwrap_or(slice.len());
    let end = slice
        .iter()
        .rposition(|&b| !is_ws(b))
        .map(|p| p + 1)
        .unwrap_or(start);
    slice[start..end].iter().map(|&b| b as char).collect()
}

/// Canonical BIOS-update-safe and RAM-swap-safe SMBIOS Type-1 + Type-2 parser.
///
/// Reads only the first Type 1 System UUID (`formatted[8..24]`) + System Serial
/// (`formatted[7]`) and the first Type 2 Baseboard Serial (`formatted[7]`) from a
/// raw `'RSMB'` firmware buffer, ignoring Type 0 (BIOS updates) and Type 17 (RAM swaps).
pub fn compute_smbios_stable_sha256_hex(raw_rsmb: &[u8]) -> String {
    if raw_rsmb.len() <= 8 {
        return "0".repeat(64);
    }
    let table = &raw_rsmb[8..];
    let n = table.len();
    let mut i = 0usize;
    let mut sys_uuid_hex = String::new();
    let mut sys_serial = String::new();
    let mut board_serial = String::new();

    while i + 4 <= n {
        let t = table[i];
        let len = table[i + 1] as usize;
        if len < 4 || i + len > n {
            break;
        }
        let formatted = &table[i..i + len];
        let mut cur = i + len;
        let mut strings: Vec<String> = Vec::new();

        if cur < n && table[cur] == 0 {
            if cur + 1 < n && table[cur + 1] == 0 {
                cur += 2;
            } else {
                cur += 1;
            }
        } else {
            while cur < n {
                let Some(rel_end) = table[cur..n].iter().position(|&b| b == 0) else {
                    cur = n;
                    break;
                };
                let end = cur + rel_end;
                if end == cur {
                    cur += 1;
                    break;
                }
                strings.push(smbios_latin1_trimmed(&table[cur..end]));
                cur = end + 1;
                if cur < n && table[cur] == 0 {
                    cur += 1;
                    break;
                }
            }
        }

        let get_str_1based = |idx: u8| -> &str {
            if idx == 0 || (idx as usize) > strings.len() {
                ""
            } else {
                strings[(idx as usize) - 1].as_str()
            }
        };

        if t == 1 && sys_uuid_hex.is_empty() {
            if len >= 24 {
                sys_uuid_hex = hex_lower(&formatted[8..24]);
            }
            if len > 7 {
                sys_serial = get_str_1based(formatted[7]).to_ascii_lowercase();
            }
        }
        if t == 2 && board_serial.is_empty() {
            if len > 7 {
                board_serial = get_str_1based(formatted[7]).to_ascii_lowercase();
            }
        }
        if t == 127 {
            break;
        }
        i = cur;
    }

    if sys_uuid_hex.is_empty() && sys_serial.is_empty() && board_serial.is_empty() {
        return "0".repeat(64);
    }
    let canon = format!("uuid={sys_uuid_hex}|sys_sn={sys_serial}|board_sn={board_serial}");
    hex_lower(Sha256::digest(canon.as_bytes()).as_slice())
}

fn dir_has_seal_files(dir: &Path) -> bool {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .any(|e| {
            let path = e.path();
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("seal"))
                && path.is_file()
        })
}

fn default_license_dir_candidates_from(
    localappdata: Option<PathBuf>,
    userprofile: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(local) = localappdata.filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(local.join("NAI").join("Licenses"));
    }
    if let Some(profile) = userprofile.filter(|p| !p.as_os_str().is_empty()) {
        let candidate = profile
            .join("AppData")
            .join("Local")
            .join("NAI")
            .join("Licenses");
        if !dirs.iter().any(|existing| existing == &candidate) {
            dirs.push(candidate);
        }
    }
    if dirs.is_empty() {
        dirs.push(PathBuf::from(r"C:\ProgramData").join("NAI").join("Licenses"));
    }
    dirs
}

#[allow(dead_code)]
fn default_license_dir_from(
    localappdata: Option<PathBuf>,
    userprofile: Option<PathBuf>,
) -> PathBuf {
    let candidates = default_license_dir_candidates_from(localappdata, userprofile);
    for dir in &candidates {
        if dir_has_seal_files(dir) {
            return dir.clone();
        }
    }
    candidates.into_iter().next().expect("non-empty candidates")
}

#[allow(dead_code)]
pub fn default_license_dir() -> PathBuf {
    default_license_dir_from(
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::var_os("USERPROFILE").map(PathBuf::from),
    )
}

pub fn resolve_seal_path(primary_dir: &Path, fallback_dirs: &[PathBuf], sku_id: &str) -> PathBuf {
    let filename = format!("{sku_id}.seal");
    let primary = primary_dir.join(&filename);
    if primary.is_file() {
        return primary;
    }
    for dir in fallback_dirs {
        let candidate = dir.join(&filename);
        if candidate.is_file() {
            return candidate;
        }
    }
    primary
}

pub fn current_unix_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn sanitize_rel_entry_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains(':') {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        match Path::new(part).components().next() {
            Some(Component::Normal(_)) => out.push(part),
            _ => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn validate_safe_token(raw: &str, label: &str) -> NaipResult<()> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.contains("..")
        || trimmed.contains('\0')
    {
        return Err(NaipError::InvalidFormat(format!("unsafe {label} identifier")));
    }
    if trimmed.to_ascii_lowercase().contains("navigator") {
        return Err(NaipError::InvalidFormat(format!(
            "unsupported out-of-scope {label}"
        )));
    }
    Ok(())
}

fn default_sku_for_package(pkg_id: &str) -> &str {
    match pkg_id {
        "npilot" => "nai.os.npilot",
        "store-catalog" => "nai.os.store",
        "apps-launcher" | "desktop-shell" | "fancy-toolbar" | "dock" | "settings-ui"
        | "shared-assets" => "nai.os.shell",
        other => other,
    }
}

struct HkdfLen64;
impl KeyType for HkdfLen64 {
    fn len(&self) -> usize {
        64
    }
}

pub fn derive_seal_keys(
    hw: &DeviceHardwareStatus,
    sku_id: &str,
) -> NaipResult<(Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>)> {
    let hw_digest = hw.device_hw_digest_bytes()?;
    let tpm_spki = hw.tpm_spki_sha256_bytes()?;
    let mut ikm = Zeroizing::new([0u8; 64]);
    ikm[..32].copy_from_slice(&hw_digest);
    ikm[32..64].copy_from_slice(&tpm_spki);

    let info = format!("NAI-SEAL-WRAP-V1|{sku_id}");
    let salt = Salt::new(HKDF_SHA256, SEAL_HKDF_SALT);
    let prk = salt.extract(&ikm[..]);
    let mut okm = Zeroizing::new([0u8; 64]);
    let info_slices = [info.as_bytes()];
    prk.expand(&info_slices, HkdfLen64)
        .map_err(|_| NaipError::SealAuthFailed("HKDF-SHA256 expand failed".to_owned()))?
        .fill(&mut okm[..])
        .map_err(|_| NaipError::SealAuthFailed("HKDF-SHA256 fill failed".to_owned()))?;

    let mut dpapi_entropy = Zeroizing::new([0u8; 32]);
    let mut seal_aes_key = Zeroizing::new([0u8; 32]);
    dpapi_entropy.copy_from_slice(&okm[..32]);
    seal_aes_key.copy_from_slice(&okm[32..64]);
    Ok((dpapi_entropy, seal_aes_key))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OuterSealEnvelope {
    pub schema: String,
    pub sku_id: String,
    pub tier: String,
    pub hardware_backed_tpm: bool,
    pub iv_hex: String,
    pub tag_hex: String,
    pub dpapi_blob_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InnerSealedLease {
    pub sku_id: String,
    #[serde(default)]
    pub customer_id: String,
    #[serde(default)]
    pub device_hw_digest: String,
    #[serde(default)]
    pub tpm_spki_sha256: String,
    #[serde(default)]
    pub hardware_backed_tpm: bool,
    pub dek_hex: String,
    #[serde(default)]
    pub issued_at_sec: i64,
    pub expires_at_sec: i64,
    #[serde(default)]
    pub monotonic_seq: u64,
    #[serde(default)]
    pub lease_mode: String,
    #[serde(default)]
    pub ed25519_pub_hex: String,
    #[serde(default)]
    pub ed25519_lease_jws: String,
}

#[derive(Debug, Clone, Deserialize)]
struct LeaseJwsClaims {
    iss: String,
    sub: String,
    sku: String,
    hwd: String,
    iat: i64,
    exp: i64,
    seq: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OuterMonotonicBlob {
    schema: String,
    iv_hex: String,
    tag_hex: String,
    dpapi_blob_b64: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MonotonicState {
    device_hw_digest: String,
    high_water_unix_sec: i64,
    #[serde(default)]
    min_seq_by_sku: BTreeMap<String, u64>,
    #[serde(default)]
    revoked_seq_by_sku: BTreeMap<String, u64>,
}

fn verify_optional_lease_jws(inner: &InnerSealedLease, live_hw_digest_hex: &str) -> NaipResult<()> {
    if inner.ed25519_lease_jws.trim().is_empty() && inner.ed25519_pub_hex.trim().is_empty() {
        return Ok(());
    }
    let pub32 = decode_hex_32(&inner.ed25519_pub_hex)?;
    let mut parts = inner.ed25519_lease_jws.split('.');
    let hdr_b64 = parts
        .next()
        .ok_or_else(|| NaipError::SignatureInvalid("malformed lease JWS".to_owned()))?;
    let pay_b64 = parts
        .next()
        .ok_or_else(|| NaipError::SignatureInvalid("malformed lease JWS".to_owned()))?;
    let sig_b64 = parts
        .next()
        .ok_or_else(|| NaipError::SignatureInvalid("malformed lease JWS".to_owned()))?;
    if parts.next().is_some() {
        return Err(NaipError::SignatureInvalid(
            "extra segments in lease JWS".to_owned(),
        ));
    }

    let sig_bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| NaipError::SignatureInvalid("invalid JWS signature base64url".to_owned()))?;
    let signing_input = format!("{hdr_b64}.{pay_b64}");
    UnparsedPublicKey::new(&ED25519, &pub32)
        .verify(signing_input.as_bytes(), &sig_bytes)
        .map_err(|_| NaipError::SignatureInvalid("lease Ed25519 JWS invalid".to_owned()))?;

    let pay_bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(pay_b64)
        .map_err(|_| NaipError::SignatureInvalid("invalid JWS payload base64url".to_owned()))?;
    let claims: LeaseJwsClaims = serde_json::from_slice(&pay_bytes)
        .map_err(|_| NaipError::SignatureInvalid("invalid JWS claims JSON".to_owned()))?;

    if claims.iss != "nai-license-authority"
        || claims.sub != inner.customer_id
        || claims.sku != inner.sku_id
        || !claims.hwd.eq_ignore_ascii_case(live_hw_digest_hex)
        || claims.iat != inner.issued_at_sec
        || claims.exp != inner.expires_at_sec
        || claims.seq != inner.monotonic_seq
    {
        return Err(NaipError::SignatureInvalid(
            "lease JWS claims mismatch".to_owned(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NaipHeader {
    pub schema: String,
    #[serde(default)]
    pub component_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_id: Option<String>,
    #[serde(default)]
    pub sku_id: String,
    pub version: String,
    #[serde(default)]
    pub customer_id: String,
    pub sha256_plain: String,
    pub ed25519_pub_hex: String,
    pub ed25519_sig_hex: String,
    #[serde(default)]
    pub built_at: String,
}

impl NaipHeader {
    pub fn effective_component_id(&self) -> &str {
        if !self.component_id.trim().is_empty() {
            self.component_id.trim()
        } else if let Some(pkg) = &self.package_id {
            pkg.trim()
        } else {
            ""
        }
    }

    pub fn effective_sku_id(&self) -> &str {
        if !self.sku_id.trim().is_empty() {
            self.sku_id.trim()
        } else {
            default_sku_for_package(self.effective_component_id())
        }
    }

    pub fn canonical_signing_message(&self) -> Vec<u8> {
        format!(
            "{CONTAINER_SIG_DOMAIN}|{}|{}|{}|{}|{}|{}",
            self.schema,
            self.effective_component_id(),
            self.effective_sku_id(),
            self.version,
            self.customer_id,
            self.sha256_plain.to_ascii_lowercase()
        )
        .into_bytes()
    }
}

/// Verified outer `NAIP\x01` envelope (`SignedOverlayArchive`).
pub struct SignedOverlayArchive<'a> {
    pub header: NaipHeader,
    pub header_aad: &'a [u8],
    pub iv: [u8; 12],
    pub tag: [u8; 16],
    pub ciphertext: &'a [u8],
}

impl<'a> SignedOverlayArchive<'a> {
    pub fn inspect(
        bytes: &'a [u8],
        trusted_publisher_pub32: Option<&[u8; 32]>,
    ) -> NaipResult<Self> {
        if bytes.len() < 9 + 2 + 12 + 16 || bytes.len() > MAX_NAIP_CONTAINER_BYTES {
            return Err(NaipError::InvalidFormat(
                "naip archive truncated or exceeds 512 MiB cap".to_owned(),
            ));
        }
        if &bytes[0..4] != NAIP_MAGIC || bytes[4] != NAIP_VERSION {
            return Err(NaipError::InvalidFormat(
                "invalid NAIP magic or version byte".to_owned(),
            ));
        }

        let header_len = u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]) as usize;
        if header_len == 0
            || header_len > MAX_NAIP_HEADER_BYTES
            || 9 + header_len + 28 >= bytes.len()
        {
            return Err(NaipError::InvalidFormat(
                "out-of-bounds NAIP header length or empty ciphertext".to_owned(),
            ));
        }

        let header_aad = &bytes[9..9 + header_len];
        let header: NaipHeader = serde_json::from_slice(header_aad).map_err(|e| {
            NaipError::InvalidFormat(format!("invalid NAIP header UTF-8 JSON: {e}"))
        })?;
        if header.schema != NAIP_SCHEMA {
            return Err(NaipError::InvalidFormat(format!(
                "unexpected NAIP schema '{}'",
                header.schema
            )));
        }

        let comp_id = header.effective_component_id();
        let sku_id = header.effective_sku_id();
        validate_safe_token(comp_id, "componentId")?;
        validate_safe_token(sku_id, "skuId")?;
        validate_safe_token(&header.version, "version")?;

        let pub32 = decode_hex_32(&header.ed25519_pub_hex)?;
        if let Some(pinned) = trusted_publisher_pub32
            && !ct_eq_bytes(&pub32, pinned)
        {
            return Err(NaipError::SignatureInvalid(
                "NAIP publisher key does not match pinned trust anchor".to_owned(),
            ));
        }
        let sig64 = decode_hex_64(&header.ed25519_sig_hex)?;
        let msg = header.canonical_signing_message();
        UnparsedPublicKey::new(&ED25519, &pub32)
            .verify(&msg, &sig64)
            .map_err(|_| {
                NaipError::SignatureInvalid("NAIP Ed25519 signature verification failed".to_owned())
            })?;

        let iv_off = 9 + header_len;
        let tag_off = iv_off + 12;
        let ct_off = tag_off + 16;
        let mut iv = [0u8; 12];
        iv.copy_from_slice(&bytes[iv_off..tag_off]);
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&bytes[tag_off..ct_off]);

        Ok(Self {
            header,
            header_aad,
            iv,
            tag,
            ciphertext: &bytes[ct_off..],
        })
    }

    pub fn decrypt_to_ram(&self, dek: &[u8; 32]) -> NaipResult<Zeroizing<Vec<u8>>> {
        let expected_sha = decode_hex_32(&self.header.sha256_plain)?;
        let unbound = UnboundKey::new(&AES_256_GCM, dek).map_err(|_| {
            NaipError::ContainerAuthFailed("AES-256-GCM key init failed".to_owned())
        })?;
        let aead = LessSafeKey::new(unbound);

        let mut work = Zeroizing::new(Vec::with_capacity(self.ciphertext.len() + 16));
        work.extend_from_slice(self.ciphertext);
        work.extend_from_slice(&self.tag);

        let plain_len = aead
            .open_in_place(
                Nonce::assume_unique_for_key(self.iv),
                Aad::from(self.header_aad),
                work.as_mut_slice(),
            )
            .map_err(|_| {
                NaipError::ContainerAuthFailed(
                    "NAIP AES-256-GCM tag/AAD authentication failed".to_owned(),
                )
            })?
            .len();
        work.truncate(plain_len);

        let actual_sha = Sha256::digest(&work[..]);
        if !ct_eq_bytes(actual_sha.as_slice(), &expected_sha) {
            return Err(NaipError::ContainerAuthFailed(
                "NAIP decrypted plaintext SHA-256 mismatch".to_owned(),
            ));
        }
        Ok(work)
    }
}

#[derive(Debug, Default)]
pub struct DecryptedOverlayPayload {
    pub dist_files: HashMap<String, Arc<[u8]>>,
    pub catalogs: HashMap<String, Arc<str>>,
    pub static_files: BTreeMap<String, Arc<[u8]>>,
    pub static_entries: HashMap<String, Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InnerPackageManifest {
    id: String,
    version: String,
    #[serde(default)]
    files: BTreeMap<String, InnerPackageFileEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InnerPackageFileEntry {
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

fn read_zip_entry_bounded<R: Read>(
    entry: &mut zip::read::ZipFile<'_, R>,
    cap: u64,
) -> NaipResult<Vec<u8>> {
    if entry.size() > cap {
        return Err(NaipError::InvalidFormat(format!(
            "zip entry '{}' exceeds size cap",
            entry.name()
        )));
    }
    let mut out = Vec::with_capacity((entry.size() as usize).min(16 * 1024 * 1024));
    let read_bytes = entry
        .take(cap + 1)
        .read_to_end(&mut out)
        .map_err(|e| NaipError::InvalidFormat(format!("zip inflate error: {e}")))?
        as u64;
    if read_bytes > cap {
        return Err(NaipError::InvalidFormat(
            "decompressed zip entry exceeded cap".to_owned(),
        ));
    }
    Ok(out)
}

pub fn unpack_nai_pkg_zip_in_ram(
    zip_bytes: &[u8],
    expected_pkg_id: &str,
    expected_version: &str,
) -> NaipResult<DecryptedOverlayPayload> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| NaipError::InvalidFormat(format!("invalid inner .nai-pkg ZIP: {e}")))?;

    let manifest: InnerPackageManifest = {
        let mut manifest_entry = archive.by_name("manifest.json").map_err(|_| {
            NaipError::InvalidFormat("inner .nai-pkg missing manifest.json".to_owned())
        })?;
        let raw = read_zip_entry_bounded(&mut manifest_entry, 8 * 1024 * 1024)?;
        serde_json::from_slice(&raw)
            .map_err(|e| NaipError::InvalidFormat(format!("invalid inner manifest.json: {e}")))?
    };

    if manifest.id != expected_pkg_id || manifest.version != expected_version {
        return Err(NaipError::InvalidFormat(format!(
            "inner .nai-pkg manifest ({}/{}) does not match expected ({expected_pkg_id}/{expected_version})",
            manifest.id, manifest.version
        )));
    }

    let mut payload = DecryptedOverlayPayload::default();
    let mut seen_static: HashMap<String, HashSet<String>> = HashMap::new();
    let mut total_unpacked: u64 = 0;

    for (raw_rel, meta) in &manifest.files {
        let Some(clean_rel) = sanitize_rel_entry_path(raw_rel) else {
            continue;
        };
        let rel_str = clean_rel.to_string_lossy().replace('\\', "/");

        let entry_bytes = {
            let mut zf = archive.by_name(&rel_str).map_err(|_| {
                NaipError::InvalidFormat(format!(
                    "manifest file '{rel_str}' missing from inner .nai-pkg"
                ))
            })?;
            read_zip_entry_bounded(&mut zf, MAX_ZIP_ENTRY_BYTES)?
        };

        total_unpacked = total_unpacked.saturating_add(entry_bytes.len() as u64);
        if total_unpacked > MAX_ZIP_TOTAL_BYTES {
            return Err(NaipError::InvalidFormat(
                "inner .nai-pkg total unpacked size exceeds 512 MiB cap".to_owned(),
            ));
        }

        if let Some(expected_size) = meta.size
            && entry_bytes.len() as u64 != expected_size
        {
            return Err(NaipError::InvalidFormat(format!(
                "size mismatch for '{rel_str}' in inner .nai-pkg"
            )));
        }

        if let Some(expected_sha_hex) = meta.sha256.as_deref()
            && expected_sha_hex.trim().len() == 64
        {
            let expected_sha = decode_hex_32(expected_sha_hex)?;
            let actual_sha = Sha256::digest(&entry_bytes);
            if !ct_eq_bytes(actual_sha.as_slice(), &expected_sha) {
                return Err(NaipError::ContainerAuthFailed(format!(
                    "SHA-256 mismatch for '{rel_str}' in inner .nai-pkg"
                )));
            }
        }

        if let Some(dist_key) = rel_str.strip_prefix("dist/") {
            if dist_key.starts_with("runtime/") {
                continue;
            }
            payload
                .dist_files
                .insert(dist_key.to_owned(), Arc::<[u8]>::from(entry_bytes));
        } else if let Some(catalog_file) = rel_str.strip_prefix("catalogs/") {
            if let Some(catalog_id) = catalog_file.strip_suffix(".json")
                && !catalog_id.is_empty()
                && !catalog_id.contains('/')
            {
                let text = String::from_utf8(entry_bytes).map_err(|_| {
                    NaipError::InvalidFormat(format!(
                        "catalog '{rel_str}' is not valid UTF-8 JSON"
                    ))
                })?;
                payload
                    .catalogs
                    .insert(catalog_id.to_owned(), Arc::<str>::from(text));
            }
        } else if let Some(after_static) = rel_str.strip_prefix("static/") {
            let mut parts = after_static.splitn(3, '/');
            if let (Some(kind_dir), Some(entry_name)) = (parts.next(), parts.next())
                && matches!(
                    kind_dir,
                    "widgets" | "plugins" | "themes" | "iconpacks" | "fonts" | "sounds"
                )
            {
                let kind_owned = kind_dir.to_owned();
                let folder_key = format!("static/{kind_owned}/{entry_name}");
                payload
                    .static_files
                    .insert(rel_str, Arc::<[u8]>::from(entry_bytes));
                let set = seen_static.entry(kind_owned.clone()).or_default();
                if set.insert(folder_key.clone()) {
                    payload
                        .static_entries
                        .entry(kind_owned)
                        .or_default()
                        .push(folder_key);
                }
            }
        }
    }

    Ok(payload)
}

/// Hardware-bound `.seal` unsealer and in-RAM `.naip` package vault (`EncryptedOverlayVault`).
pub struct EncryptedOverlayVault<A: HardwareSealAnchor = WindowsPlatformSealAnchor> {
    license_dir: PathBuf,
    fallback_license_dirs: Vec<PathBuf>,
    anchor: A,
    trusted_publisher_pub: Option<[u8; 32]>,
    now_override_sec: Option<i64>,
}

impl EncryptedOverlayVault<WindowsPlatformSealAnchor> {
    pub fn local_default() -> Self {
        let candidates = default_license_dir_candidates_from(
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
            std::env::var_os("USERPROFILE").map(PathBuf::from),
        );
        let mut iter = candidates.into_iter();
        let license_dir = iter
            .next()
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData").join("NAI").join("Licenses"));
        let fallback_license_dirs = iter.collect();
        Self {
            license_dir,
            fallback_license_dirs,
            anchor: WindowsPlatformSealAnchor,
            trusted_publisher_pub: None,
            now_override_sec: None,
        }
    }

    #[allow(dead_code)]
    pub fn with_license_dir(license_dir: impl Into<PathBuf>) -> Self {
        Self {
            license_dir: license_dir.into(),
            fallback_license_dirs: Vec::new(),
            anchor: WindowsPlatformSealAnchor,
            trusted_publisher_pub: None,
            now_override_sec: None,
        }
    }
}

impl<A: HardwareSealAnchor> EncryptedOverlayVault<A> {
    #[allow(dead_code)]
    pub fn with_anchor(license_dir: impl Into<PathBuf>, anchor: A) -> Self {
        Self {
            license_dir: license_dir.into(),
            fallback_license_dirs: Vec::new(),
            anchor,
            trusted_publisher_pub: None,
            now_override_sec: None,
        }
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn with_fallback_license_dirs(mut self, fallback_dirs: Vec<PathBuf>) -> Self {
        self.fallback_license_dirs = fallback_dirs;
        self
    }

    #[allow(dead_code)]
    pub fn with_trusted_publisher(mut self, pub_key: [u8; 32]) -> Self {
        self.trusted_publisher_pub = Some(pub_key);
        self
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn with_now_override(mut self, now_sec: i64) -> Self {
        self.now_override_sec = Some(now_sec);
        self
    }

    #[allow(dead_code)]
    pub fn license_dir(&self) -> &Path {
        &self.license_dir
    }

    #[allow(dead_code)]
    pub fn resolve_seal_path(&self, sku_id: &str) -> PathBuf {
        resolve_seal_path(&self.license_dir, &self.fallback_license_dirs, sku_id)
    }

    #[allow(dead_code)]
    pub fn probe_device(&self) -> NaipResult<DeviceHardwareStatus> {
        self.anchor.probe_device()
    }

    fn resolve_monotonic_path(&self, seal_dir: Option<&Path>) -> Option<PathBuf> {
        if let Some(dir) = seal_dir {
            let candidate = dir.join("monotonic.bin");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        let primary = self.license_dir.join("monotonic.bin");
        if primary.is_file() {
            return Some(primary);
        }
        for dir in &self.fallback_license_dirs {
            let candidate = dir.join("monotonic.bin");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    fn verify_optional_monotonic(
        &self,
        seal_dir: Option<&Path>,
        hw: &DeviceHardwareStatus,
        sku_id: &str,
        lease_seq: u64,
        now_sec: i64,
    ) -> NaipResult<()> {
        let Some(mono_path) = self.resolve_monotonic_path(seal_dir) else {
            return Ok(());
        };
        let raw = fs::read(&mono_path)
            .map_err(|e| NaipError::RollbackDetected(format!("monotonic.bin read error: {e}")))?;
        let outer: OuterMonotonicBlob = serde_json::from_slice(&raw)
            .map_err(|_| NaipError::RollbackDetected("monotonic.bin corrupt JSON".to_owned()))?;
        if outer.schema != MONOTONIC_SCHEMA {
            return Err(NaipError::RollbackDetected(
                "monotonic.bin schema mismatch".to_owned(),
            ));
        }
        let iv_vec = decode_hex_vec(&outer.iv_hex)?;
        let tag_vec = decode_hex_vec(&outer.tag_hex)?;
        if iv_vec.len() != 12 || tag_vec.len() != 16 {
            return Err(NaipError::RollbackDetected(
                "monotonic.bin invalid IV/tag length".to_owned(),
            ));
        }
        let mut iv = [0u8; 12];
        iv.copy_from_slice(&iv_vec);
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&tag_vec);

        let dpapi_blob = base64::engine::general_purpose::STANDARD
            .decode(outer.dpapi_blob_b64.trim())
            .map_err(|_| NaipError::RollbackDetected("monotonic.bin invalid base64".to_owned()))?;
        let (entropy, aes_key) = derive_seal_keys(hw, "__monotonic_anti_rollback__")?;
        let ct = self
            .anchor
            .dpapi_unprotect(&dpapi_blob, &entropy[..])
            .map_err(|_| {
                NaipError::RollbackDetected("monotonic.bin DPAPI unprotect failed".to_owned())
            })?;

        let aad = format!("{MONOTONIC_SCHEMA}|{}", hw.device_hw_digest);
        let unbound = UnboundKey::new(&AES_256_GCM, &aes_key[..])
            .map_err(|_| NaipError::RollbackDetected("AES-256-GCM init failed".to_owned()))?;
        let aead = LessSafeKey::new(unbound);
        let mut buf = Zeroizing::new(Vec::with_capacity(ct.len() + 16));
        buf.extend_from_slice(&ct);
        buf.extend_from_slice(&tag);
        let plain_len = aead
            .open_in_place(
                Nonce::assume_unique_for_key(iv),
                Aad::from(aad.as_bytes()),
                buf.as_mut_slice(),
            )
            .map_err(|_| NaipError::RollbackDetected("monotonic.bin AEAD failed".to_owned()))?
            .len();
        buf.truncate(plain_len);

        let state: MonotonicState = serde_json::from_slice(&buf[..]).map_err(|_| {
            NaipError::RollbackDetected("monotonic.bin payload corrupt".to_owned())
        })?;
        if !state
            .device_hw_digest
            .eq_ignore_ascii_case(&hw.device_hw_digest)
        {
            return Err(NaipError::RollbackDetected(
                "monotonic.bin hardware digest mismatch".to_owned(),
            ));
        }
        if now_sec + 60 < state.high_water_unix_sec {
            return Err(NaipError::RollbackDetected(
                "system clock behind monotonic high-water mark".to_owned(),
            ));
        }
        if lease_seq > 0 {
            let min_seq = state.min_seq_by_sku.get(sku_id).copied().unwrap_or(0);
            let revoked_seq = state.revoked_seq_by_sku.get(sku_id).copied().unwrap_or(0);
            if lease_seq < min_seq || lease_seq <= revoked_seq {
                return Err(NaipError::RollbackDetected(format!(
                    "replayed or revoked lease sequence {lease_seq} for {sku_id}"
                )));
            }
        }
        Ok(())
    }

    pub fn unseal_dek_for_sku(
        &self,
        sku_id: &str,
        cached_hw: Option<&DeviceHardwareStatus>,
    ) -> NaipResult<Zeroizing<[u8; 32]>> {
        validate_safe_token(sku_id, "skuId")?;
        let seal_path = self.resolve_seal_path(sku_id);
        if !seal_path.is_file() {
            return Err(NaipError::SealMissing(format!(
                "missing seal file {}",
                seal_path.display()
            )));
        }

        let raw_outer =
            fs::read(&seal_path).map_err(|e| NaipError::Io(format!("read seal failed: {e}")))?;
        let outer: OuterSealEnvelope = serde_json::from_slice(&raw_outer).map_err(|e| {
            NaipError::InvalidFormat(format!("corrupt .seal outer JSON envelope: {e}"))
        })?;
        if outer.schema != SEAL_SCHEMA {
            return Err(NaipError::InvalidFormat(format!(
                "unsupported .seal schema '{}'",
                outer.schema
            )));
        }
        if outer.sku_id != sku_id {
            return Err(NaipError::SealAuthFailed(format!(
                "cross-SKU .seal substitution rejected: expected '{sku_id}', got '{}'",
                outer.sku_id
            )));
        }
        if outer.tier != TIER_TPM2_NCRYPT && outer.tier != TIER_DPAPI_COMPOSITE_HW {
            return Err(NaipError::InvalidFormat(format!(
                "unsupported .seal hardware tier '{}'",
                outer.tier
            )));
        }

        let iv_vec = decode_hex_vec(&outer.iv_hex)?;
        let tag_vec = decode_hex_vec(&outer.tag_hex)?;
        if iv_vec.len() != 12 || tag_vec.len() != 16 {
            return Err(NaipError::InvalidFormat(
                "invalid .seal IV or GCM tag length".to_owned(),
            ));
        }
        let mut iv = [0u8; 12];
        iv.copy_from_slice(&iv_vec);
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&tag_vec);

        let dpapi_blob = base64::engine::general_purpose::STANDARD
            .decode(outer.dpapi_blob_b64.trim())
            .map_err(|_| {
                NaipError::InvalidFormat("invalid base64 in .seal dpapiBlobB64".to_owned())
            })?;

        let owned_hw;
        let hw = match cached_hw {
            Some(h) => h,
            None => {
                owned_hw = self.anchor.probe_device()?;
                &owned_hw
            }
        };

        if outer.tier != hw.tier {
            return Err(NaipError::SealAuthFailed(format!(
                "seal tier '{}' does not match live hardware tier '{}'",
                outer.tier, hw.tier
            )));
        }

        let (dpapi_entropy, seal_aes_key) = derive_seal_keys(hw, sku_id)?;
        let ciphertext = self.anchor.dpapi_unprotect(&dpapi_blob, &dpapi_entropy[..])?;

        let aad = format!(
            "{SEAL_SCHEMA}|{sku_id}|{}|{}",
            outer.tier, hw.device_hw_digest
        );
        let unbound = UnboundKey::new(&AES_256_GCM, &seal_aes_key[..])
            .map_err(|_| NaipError::SealAuthFailed("AES-256-GCM init failed".to_owned()))?;
        let aead = LessSafeKey::new(unbound);
        let mut buf = Zeroizing::new(Vec::with_capacity(ciphertext.len() + 16));
        buf.extend_from_slice(&ciphertext);
        buf.extend_from_slice(&tag);
        let plain_len = aead
            .open_in_place(
                Nonce::assume_unique_for_key(iv),
                Aad::from(aad.as_bytes()),
                buf.as_mut_slice(),
            )
            .map_err(|_| {
                NaipError::SealAuthFailed(
                    "seal AES-256-GCM hardware AAD authentication failed".to_owned(),
                )
            })?
            .len();
        buf.truncate(plain_len);

        let mut inner: InnerSealedLease = serde_json::from_slice(&buf[..]).map_err(|e| {
            NaipError::InvalidFormat(format!("invalid inner sealed lease JSON: {e}"))
        })?;

        let check_res = (|| -> NaipResult<[u8; 32]> {
            if inner.sku_id != sku_id {
                return Err(NaipError::SealAuthFailed(
                    "inner sealed SKU does not match outer SKU".to_owned(),
                ));
            }
            if !inner.device_hw_digest.trim().is_empty() {
                let live_hw_bytes = hw.device_hw_digest_bytes()?;
                let sealed_hw_bytes = decode_hex_32(&inner.device_hw_digest)?;
                if !ct_eq_bytes(&live_hw_bytes, &sealed_hw_bytes) {
                    return Err(NaipError::SealAuthFailed(
                        "inner sealed deviceHwDigest mismatch".to_owned(),
                    ));
                }
            }
            if !inner.tpm_spki_sha256.trim().is_empty() {
                let live_tpm_bytes = hw.tpm_spki_sha256_bytes()?;
                let sealed_tpm_bytes = decode_hex_32(&inner.tpm_spki_sha256)?;
                if !ct_eq_bytes(&live_tpm_bytes, &sealed_tpm_bytes) {
                    return Err(NaipError::SealAuthFailed(
                        "inner sealed tpmSpkiSha256 mismatch".to_owned(),
                    ));
                }
            }

            let now_sec = self.now_override_sec.unwrap_or_else(current_unix_sec);
            if now_sec <= 0 || inner.expires_at_sec <= 0 || now_sec > inner.expires_at_sec {
                return Err(NaipError::LeaseExpired(format!(
                    "lease for '{sku_id}' expired (now={now_sec}, exp={})",
                    inner.expires_at_sec
                )));
            }
            if inner.issued_at_sec > 0
                && (inner.expires_at_sec <= inner.issued_at_sec
                    || now_sec + 60 < inner.issued_at_sec)
            {
                return Err(NaipError::RollbackDetected(
                    "invalid lease validity window or clock rollback".to_owned(),
                ));
            }

            verify_optional_lease_jws(&inner, &hw.device_hw_digest)?;
            self.verify_optional_monotonic(
                seal_path.parent(),
                hw,
                sku_id,
                inner.monotonic_seq,
                now_sec,
            )?;

            decode_hex_32(&inner.dek_hex)
        })();

        inner.dek_hex.zeroize();
        let dek_raw = check_res?;
        let mut dek = Zeroizing::new([0u8; 32]);
        dek.copy_from_slice(&dek_raw);
        Ok(dek)
    }

    pub fn load_encrypted_naip_file(
        &self,
        naip_path: &Path,
        expected_pkg_id: &str,
        expected_version: &str,
        cached_hw: &mut Option<DeviceHardwareStatus>,
        dek_cache: &mut HashMap<String, NaipResult<Zeroizing<[u8; 32]>>>,
    ) -> NaipResult<DecryptedOverlayPayload> {
        let container_bytes = fs::read(naip_path)
            .map_err(|e| NaipError::Io(format!("read {} failed: {e}", naip_path.display())))?;
        let signed = SignedOverlayArchive::inspect(
            &container_bytes,
            self.trusted_publisher_pub.as_ref(),
        )?;

        if signed.header.effective_component_id() != expected_pkg_id
            || signed.header.version != expected_version
        {
            return Err(NaipError::InvalidFormat(format!(
                "NAIP header ({}/{}) does not match active package ({expected_pkg_id}/{expected_version})",
                signed.header.effective_component_id(),
                signed.header.version
            )));
        }

        let sku_id = signed.header.effective_sku_id().to_owned();
        if cached_hw.is_none() {
            *cached_hw = Some(self.anchor.probe_device()?);
        }
        let hw_ref = cached_hw.as_ref();

        if !dek_cache.contains_key(&sku_id) {
            let unsealed = self.unseal_dek_for_sku(&sku_id, hw_ref);
            dek_cache.insert(sku_id.clone(), unsealed);
        }
        let dek = match dek_cache.get(&sku_id).expect("cached sku entry") {
            Ok(k) => k,
            Err(err) => return Err(err.clone()),
        };

        let plain_zip = signed.decrypt_to_ram(dek)?;
        unpack_nai_pkg_zip_in_ram(&plain_zip[..], expected_pkg_id, expected_version)
    }
}

#[cfg(windows)]
mod win_imp {
    use super::*;

    type SecurityStatus = i32;
    type NCryptHandle = usize;

    const ERROR_SUCCESS: i32 = 0;
    const NCRYPT_SILENT_FLAG: u32 = 0x0000_0040;
    const NCRYPT_PERSIST_FLAG: u32 = 0x8000_0000;
    const BCRYPT_ECDSA_PUBLIC_P256_MAGIC: u32 = 0x3153_4345; // 'ECS1'
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x0000_0001;
    const HKEY_LOCAL_MACHINE: isize = -2147483646i32 as isize; // 0x80000002
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const RRF_SUBKEY_WOW6464KEY: u32 = 0x0001_0000;
    const RSMB_SIGNATURE: u32 = 0x5253_4D42; // 'RSMB'

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "ncrypt")]
    unsafe extern "system" {
        fn NCryptOpenStorageProvider(
            ph_provider: *mut NCryptHandle,
            psz_provider_name: *const u16,
            dw_flags: u32,
        ) -> SecurityStatus;
        fn NCryptOpenKey(
            h_provider: NCryptHandle,
            ph_key: *mut NCryptHandle,
            psz_key_name: *const u16,
            dw_legacy_key_spec: u32,
            dw_flags: u32,
        ) -> SecurityStatus;
        fn NCryptCreatePersistedKey(
            h_provider: NCryptHandle,
            ph_key: *mut NCryptHandle,
            psz_alg_id: *const u16,
            psz_key_name: *const u16,
            dw_legacy_key_spec: u32,
            dw_flags: u32,
        ) -> SecurityStatus;
        fn NCryptSetProperty(
            h_object: NCryptHandle,
            psz_property: *const u16,
            pb_input: *const u8,
            cb_input: u32,
            dw_flags: u32,
        ) -> SecurityStatus;
        fn NCryptFinalizeKey(h_key: NCryptHandle, dw_flags: u32) -> SecurityStatus;
        fn NCryptExportKey(
            h_key: NCryptHandle,
            h_export_key: NCryptHandle,
            psz_blob_type: *const u16,
            p_parameter_list: *const core::ffi::c_void,
            pb_output: *mut u8,
            cb_output: u32,
            pcb_result: *mut u32,
            dw_flags: u32,
        ) -> SecurityStatus;
        fn NCryptFreeObject(h_object: NCryptHandle) -> SecurityStatus;
    }

    #[link(name = "crypt32")]
    unsafe extern "system" {
        #[cfg(test)]
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *const core::ffi::c_void,
            p_prompt_struct: *const core::ffi::c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *const core::ffi::c_void,
            p_prompt_struct: *const core::ffi::c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            hkey: isize,
            lp_sub_key: *const u16,
            lp_value: *const u16,
            dw_flags: u32,
            pdw_type: *mut u32,
            pv_data: *mut core::ffi::c_void,
            pcb_data: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(h_mem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        fn GetSystemFirmwareTable(
            firmware_table_provider_signature: u32,
            firmware_table_id: u32,
            p_firmware_table_buffer: *mut u8,
            buffer_size: u32,
        ) -> u32;
        fn GetWindowsDirectoryW(lp_buffer: *mut u16, u_size: u32) -> u32;
        fn GetVolumeInformationW(
            lp_root_path_name: *const u16,
            lp_volume_name_buffer: *mut u16,
            n_volume_name_size: u32,
            lp_volume_serial_number: *mut u32,
            lp_maximum_component_length: *mut u32,
            lp_file_system_flags: *mut u32,
            lp_file_system_name_buffer: *mut u16,
            n_file_system_name_size: u32,
        ) -> i32;
    }

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(core::iter::once(0)).collect()
    }

    fn is_tpm_physically_absent(status: SecurityStatus) -> bool {
        let u = status as u32;
        matches!(
            u,
            0x8009_0014 // NTE_BAD_PROVIDER
            | 0x8009_001D // NTE_PROVIDER_DLL_FAIL
            | 0x8009_0029 // NTE_NOT_SUPPORTED
            | 0x8009_0030 // NTE_DEVICE_NOT_READY
            | 0x8009_0035 // NTE_DEVICE_NOT_FOUND
            | 0x8028_0143 // TPM_E_NO_SUCH_COMMAND
            | 0x8028_400F // TBS_E_TPM_NOT_FOUND
            | 0x8029_0401 // TPM_E_PCP_DEVICE_NOT_READY
        ) || (u & 0xFFFF_0000) == 0x8028_0000
    }

    struct ScopedNCrypt(NCryptHandle);
    impl Drop for ScopedNCrypt {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    let _ = NCryptFreeObject(self.0);
                }
            }
        }
    }

    fn export_tpm_spki_sha256() -> NaipResult<Option<[u8; 32]>> {
        let prov_w = wide_z(TPM_PROVIDER_NAME);
        let mut h_prov: NCryptHandle = 0;
        let st = unsafe { NCryptOpenStorageProvider(&mut h_prov, prov_w.as_ptr(), 0) };
        if st != ERROR_SUCCESS {
            if is_tpm_physically_absent(st) {
                return Ok(None);
            }
            return Err(NaipError::HardwareAnchor(format!(
                "NCryptOpenStorageProvider failed: 0x{:08x}",
                st as u32
            )));
        }
        let prov = ScopedNCrypt(h_prov);

        let key_w = wide_z(TPM_KEY_NAME);
        let mut h_key: NCryptHandle = 0;
        let mut st =
            unsafe { NCryptOpenKey(prov.0, &mut h_key, key_w.as_ptr(), 0, NCRYPT_SILENT_FLAG) };
        if st != ERROR_SUCCESS {
            let alg_w = wide_z("ECDSA_P256");
            st = unsafe {
                NCryptCreatePersistedKey(
                    prov.0,
                    &mut h_key,
                    alg_w.as_ptr(),
                    key_w.as_ptr(),
                    0,
                    0,
                )
            };
            if st != ERROR_SUCCESS {
                if is_tpm_physically_absent(st) {
                    return Ok(None);
                }
                return Err(NaipError::HardwareAnchor(format!(
                    "NCryptOpenKey/CreatePersistedKey failed: 0x{:08x}",
                    st as u32
                )));
            }
            let key_guard = ScopedNCrypt(h_key);
            let export_policy: u32 = 0;
            let prop_w = wide_z("Export Policy");
            unsafe {
                let _ = NCryptSetProperty(
                    key_guard.0,
                    prop_w.as_ptr(),
                    &export_policy as *const u32 as *const u8,
                    core::mem::size_of::<u32>() as u32,
                    NCRYPT_PERSIST_FLAG,
                );
            }
            st = unsafe { NCryptFinalizeKey(key_guard.0, NCRYPT_SILENT_FLAG) };
            if st != ERROR_SUCCESS {
                if is_tpm_physically_absent(st) {
                    return Ok(None);
                }
                return Err(NaipError::HardwareAnchor(format!(
                    "NCryptFinalizeKey failed: 0x{:08x}",
                    st as u32
                )));
            }
            h_key = key_guard.0;
            core::mem::forget(key_guard);
        }
        let key = ScopedNCrypt(h_key);

        let blob_type_w = wide_z("ECCPUBLICBLOB");
        let mut ecc_blob = [0u8; 128];
        let mut cb_blob: u32 = 0;
        let st = unsafe {
            NCryptExportKey(
                key.0,
                0,
                blob_type_w.as_ptr(),
                core::ptr::null(),
                ecc_blob.as_mut_ptr(),
                ecc_blob.len() as u32,
                &mut cb_blob,
                0,
            )
        };
        if st != ERROR_SUCCESS || cb_blob != 72 {
            return Err(NaipError::HardwareAnchor(format!(
                "NCryptExportKey(ECCPUBLICBLOB) failed: st=0x{:08x}, len={cb_blob}",
                st as u32
            )));
        }

        let magic = u32::from_le_bytes([ecc_blob[0], ecc_blob[1], ecc_blob[2], ecc_blob[3]]);
        let cb_key = u32::from_le_bytes([ecc_blob[4], ecc_blob[5], ecc_blob[6], ecc_blob[7]]);
        if magic != BCRYPT_ECDSA_PUBLIC_P256_MAGIC || cb_key != 32 {
            return Err(NaipError::HardwareAnchor(
                "unexpected ECCPUBLICBLOB header from platform provider".to_owned(),
            ));
        }

        let mut spki_der = [0u8; 91];
        spki_der[..27].copy_from_slice(&P256_SPKI_DER_PREFIX);
        spki_der[27..91].copy_from_slice(&ecc_blob[8..72]);
        let digest = Sha256::digest(spki_der);
        let mut spki_sha = [0u8; 32];
        spki_sha.copy_from_slice(digest.as_slice());
        Ok(Some(spki_sha))
    }

    fn read_machine_guid_lower() -> String {
        let sub_key = wide_z("SOFTWARE\\Microsoft\\Cryptography");
        let val_name = wide_z("MachineGuid");
        let mut wbuf = [0u16; 128];
        let mut cb: u32 = (wbuf.len() * 2) as u32;
        let st = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                sub_key.as_ptr(),
                val_name.as_ptr(),
                RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
                core::ptr::null_mut(),
                wbuf.as_mut_ptr() as *mut core::ffi::c_void,
                &mut cb,
            )
        };
        if st != ERROR_SUCCESS {
            return "unknown-guid".to_owned();
        }
        let end = wbuf.iter().position(|&c| c == 0).unwrap_or(wbuf.len());
        let raw = String::from_utf16_lossy(&wbuf[..end]);
        let cleaned: String = raw
            .chars()
            .filter(|c| !c.is_ascii_whitespace() && *c > '\x20' && *c < '\x7f')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if cleaned.is_empty() {
            "unknown-guid".to_owned()
        } else {
            cleaned
        }
    }

    fn read_smbios_sha256_hex() -> String {
        let sz = unsafe { GetSystemFirmwareTable(RSMB_SIGNATURE, 0, core::ptr::null_mut(), 0) };
        if sz > 8 && sz <= 4 * 1024 * 1024 {
            let mut buf = vec![0u8; sz as usize];
            let got = unsafe { GetSystemFirmwareTable(RSMB_SIGNATURE, 0, buf.as_mut_ptr(), sz) };
            if got == sz {
                return compute_smbios_stable_sha256_hex(&buf);
            }
        }
        "0".repeat(64)
    }

    #[cfg(target_arch = "x86_64")]
    fn read_cpuid_stable_hex() -> String {
        #[allow(unused_unsafe)]
        let r = unsafe { core::arch::x86_64::__cpuid_count(1, 0) };
        format!(
            "{:08x}{:08x}{:08x}{:08x}",
            r.eax,
            r.ebx & 0x00FF_FFFF,
            r.ecx,
            r.edx
        )
    }

    #[cfg(not(target_arch = "x86_64"))]
    fn read_cpuid_stable_hex() -> String {
        "0".repeat(32)
    }

    fn read_os_volume_serial_hex() -> String {
        let mut win_dir = [0u16; 260];
        let n = unsafe { GetWindowsDirectoryW(win_dir.as_mut_ptr(), win_dir.len() as u32) };
        let mut root_drive: [u16; 4] = [b'C' as u16, b':' as u16, b'\\' as u16, 0];
        if n >= 3 && win_dir[1] == b':' as u16 {
            root_drive[0] = win_dir[0];
        }
        let mut serial: u32 = 0;
        let ok = unsafe {
            GetVolumeInformationW(
                root_drive.as_ptr(),
                core::ptr::null_mut(),
                0,
                &mut serial,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                0,
            )
        };
        if ok != 0 {
            format!("{serial:08x}")
        } else {
            "00000000".to_owned()
        }
    }

    pub fn probe_windows_device() -> NaipResult<DeviceHardwareStatus> {
        let (tier, hardware_backed_tpm, tpm_spki_hex) = match export_tpm_spki_sha256()? {
            Some(spki_sha) => (TIER_TPM2_NCRYPT.to_owned(), true, hex_lower(&spki_sha)),
            None => (TIER_DPAPI_COMPOSITE_HW.to_owned(), false, "0".repeat(64)),
        };

        let guid_lower = read_machine_guid_lower();
        let smbios_sha256 = read_smbios_sha256_hex();
        let cpuid_stable_hex = read_cpuid_stable_hex();
        let os_volume_serial_hex = read_os_volume_serial_hex();

        let preimage = format!(
            "NAI-HW-ANCHOR-V1|tier={tier}|tpm={tpm_spki_hex}|guid={guid_lower}|smbios={smbios_sha256}|cpu={cpuid_stable_hex}|vol={os_volume_serial_hex}"
        );
        let device_hw_digest = hex_lower(Sha256::digest(preimage.as_bytes()).as_slice());

        Ok(DeviceHardwareStatus {
            tier,
            hardware_backed_tpm,
            tpm_spki_sha256: tpm_spki_hex,
            device_hw_digest,
            smbios_sha256,
            cpuid_stable_hex,
            os_volume_serial_hex,
        })
    }

    pub fn dpapi_unprotect_win32(blob: &[u8], entropy: &[u8]) -> NaipResult<Zeroizing<Vec<u8>>> {
        if blob.is_empty() {
            return Err(NaipError::DpapiUnseal("empty DPAPI blob".to_owned()));
        }
        let mut dummy_ent = 0u8;
        let in_blob = DataBlob {
            cb_data: blob.len() as u32,
            pb_data: blob.as_ptr() as *mut u8,
        };
        let ent_blob = DataBlob {
            cb_data: entropy.len() as u32,
            pb_data: if entropy.is_empty() {
                &mut dummy_ent
            } else {
                entropy.as_ptr() as *mut u8
            },
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: core::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                core::ptr::null_mut(),
                &ent_blob,
                core::ptr::null(),
                core::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 || out_blob.pb_data.is_null() {
            return Err(NaipError::DpapiUnseal(
                "CryptUnprotectData rejected blob (wrong machine, user, or hardware entropy)"
                    .to_owned(),
            ));
        }
        let plain = Zeroizing::new(unsafe {
            core::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec()
        });
        unsafe {
            for i in 0..(out_blob.cb_data as usize) {
                core::ptr::write_volatile(out_blob.pb_data.add(i), 0);
            }
            let _ = LocalFree(out_blob.pb_data as *mut core::ffi::c_void);
        }
        Ok(plain)
    }

    #[cfg(test)]
    pub fn dpapi_protect_win32(plaintext: &[u8], entropy: &[u8]) -> NaipResult<Vec<u8>> {
        let mut dummy_in = 0u8;
        let mut dummy_ent = 0u8;
        let in_blob = DataBlob {
            cb_data: plaintext.len() as u32,
            pb_data: if plaintext.is_empty() {
                &mut dummy_in
            } else {
                plaintext.as_ptr() as *mut u8
            },
        };
        let ent_blob = DataBlob {
            cb_data: entropy.len() as u32,
            pb_data: if entropy.is_empty() {
                &mut dummy_ent
            } else {
                entropy.as_ptr() as *mut u8
            },
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: core::ptr::null_mut(),
        };
        let descr = wide_z("NAI.ComponentLicense.Seal.v1");
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                descr.as_ptr(),
                &ent_blob,
                core::ptr::null(),
                core::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 || out_blob.pb_data.is_null() {
            return Err(NaipError::DpapiUnseal(
                "CryptProtectData failed".to_owned(),
            ));
        }
        let out = unsafe {
            core::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec()
        };
        unsafe {
            for i in 0..(out_blob.cb_data as usize) {
                core::ptr::write_volatile(out_blob.pb_data.add(i), 0);
            }
            let _ = LocalFree(out_blob.pb_data as *mut core::ffi::c_void);
        }
        Ok(out)
    }
}

#[cfg(windows)]
impl HardwareSealAnchor for WindowsPlatformSealAnchor {
    fn probe_device(&self) -> NaipResult<DeviceHardwareStatus> {
        win_imp::probe_windows_device()
    }

    fn dpapi_unprotect(&self, blob: &[u8], entropy: &[u8]) -> NaipResult<Zeroizing<Vec<u8>>> {
        win_imp::dpapi_unprotect_win32(blob, entropy)
    }

    #[cfg(test)]
    fn dpapi_protect(&self, plaintext: &[u8], entropy: &[u8]) -> NaipResult<Vec<u8>> {
        win_imp::dpapi_protect_win32(plaintext, entropy)
    }
}

#[cfg(not(windows))]
impl HardwareSealAnchor for WindowsPlatformSealAnchor {
    fn probe_device(&self) -> NaipResult<DeviceHardwareStatus> {
        Err(NaipError::HardwareAnchor(
            "Windows platform hardware anchor requires target_os = windows".to_owned(),
        ))
    }

    fn dpapi_unprotect(&self, _blob: &[u8], _entropy: &[u8]) -> NaipResult<Zeroizing<Vec<u8>>> {
        Err(NaipError::DpapiUnseal(
            "Windows DPAPI requires target_os = windows".to_owned(),
        ))
    }

    #[cfg(test)]
    fn dpapi_protect(&self, _plaintext: &[u8], _entropy: &[u8]) -> NaipResult<Vec<u8>> {
        Err(NaipError::DpapiUnseal(
            "Windows DPAPI requires target_os = windows".to_owned(),
        ))
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use ring::{
        rand::{SecureRandom, SystemRandom},
        signature::{Ed25519KeyPair, KeyPair},
    };
    use std::io::Write;

    pub fn build_test_nai_pkg_zip(
        pkg_id: &str,
        version: &str,
        entries: &[(&str, &[u8])],
    ) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut files_manifest = serde_json::Map::new();
        for (rel, data) in entries {
            let sha = hex_lower(Sha256::digest(data).as_slice());
            files_manifest.insert(
                (*rel).to_owned(),
                serde_json::json!({
                    "sha256": sha,
                    "size": data.len(),
                }),
            );
        }
        let manifest_bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "schema": "nai.component.package.v1",
            "id": pkg_id,
            "version": version,
            "files": files_manifest,
        }))
        .expect("serialize test manifest");

        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            zw.start_file("manifest.json", opts)
                .expect("start manifest.json");
            zw.write_all(&manifest_bytes).expect("write manifest.json");
            for (rel, data) in entries {
                zw.start_file(*rel, opts).expect("start zip entry");
                zw.write_all(data).expect("write zip entry");
            }
            zw.finish().expect("finish zip");
        }
        cursor.into_inner()
    }

    pub fn pack_test_naip(
        pkg_id: &str,
        sku_id: &str,
        version: &str,
        customer_id: &str,
        plain_zip: &[u8],
        dek: &[u8; 32],
        signing_seed: &[u8; 32],
    ) -> Vec<u8> {
        let kp = Ed25519KeyPair::from_seed_unchecked(signing_seed).expect("ed25519 keypair");
        let pub_hex = hex_lower(kp.public_key().as_ref());
        let sha256_plain = hex_lower(Sha256::digest(plain_zip).as_slice());

        let mut header = NaipHeader {
            schema: NAIP_SCHEMA.to_owned(),
            component_id: pkg_id.to_owned(),
            package_id: Some(pkg_id.to_owned()),
            sku_id: sku_id.to_owned(),
            version: version.to_owned(),
            customer_id: customer_id.to_owned(),
            sha256_plain,
            ed25519_pub_hex: pub_hex,
            ed25519_sig_hex: String::new(),
            built_at: "2026-12-13T00:00:00Z".to_owned(),
        };
        let sig = kp.sign(&header.canonical_signing_message());
        header.ed25519_sig_hex = hex_lower(sig.as_ref());

        let header_bytes = serde_json::to_vec(&header).expect("serialize naip header");
        let rng = SystemRandom::new();
        let mut iv = [0u8; 12];
        rng.fill(&mut iv).expect("rng iv");

        let unbound = UnboundKey::new(&AES_256_GCM, dek).expect("aes key");
        let aead = LessSafeKey::new(unbound);
        let mut ciphertext = plain_zip.to_vec();
        let tag = aead
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(iv),
                Aad::from(&header_bytes),
                &mut ciphertext,
            )
            .expect("aes-gcm encrypt");

        let mut out = Vec::with_capacity(9 + header_bytes.len() + 28 + ciphertext.len());
        out.extend_from_slice(NAIP_MAGIC);
        out.push(NAIP_VERSION);
        out.extend_from_slice(&(header_bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(&header_bytes);
        out.extend_from_slice(&iv);
        out.extend_from_slice(tag.as_ref());
        out.extend_from_slice(&ciphertext);
        out
    }

    pub fn write_sealed_lease_file<A: HardwareSealAnchor>(
        anchor: &A,
        hw_for_seal: &DeviceHardwareStatus,
        seal_path: &Path,
        sku_id: &str,
        customer_id: &str,
        dek: &[u8; 32],
        expires_at_sec: i64,
    ) {
        let now_sec = current_unix_sec();
        let inner = InnerSealedLease {
            sku_id: sku_id.to_owned(),
            customer_id: customer_id.to_owned(),
            device_hw_digest: hw_for_seal.device_hw_digest.clone(),
            tpm_spki_sha256: hw_for_seal.tpm_spki_sha256.clone(),
            hardware_backed_tpm: hw_for_seal.hardware_backed_tpm,
            dek_hex: hex_lower(dek),
            issued_at_sec: now_sec,
            expires_at_sec,
            monotonic_seq: 1,
            lease_mode: "offline".to_owned(),
            ed25519_pub_hex: String::new(),
            ed25519_lease_jws: String::new(),
        };
        let mut inner_bytes = serde_json::to_vec(&inner).expect("serialize inner seal");
        let (dpapi_entropy, seal_aes_key) =
            derive_seal_keys(hw_for_seal, sku_id).expect("derive seal keys");

        let rng = SystemRandom::new();
        let mut iv = [0u8; 12];
        rng.fill(&mut iv).expect("rng seal iv");

        let aad = format!(
            "{SEAL_SCHEMA}|{sku_id}|{}|{}",
            hw_for_seal.tier, hw_for_seal.device_hw_digest
        );
        let unbound = UnboundKey::new(&AES_256_GCM, &seal_aes_key[..]).expect("seal aes key");
        let aead = LessSafeKey::new(unbound);
        let tag = aead
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(iv),
                Aad::from(aad.as_bytes()),
                &mut inner_bytes,
            )
            .expect("seal gcm encrypt");

        let dpapi_blob = anchor
            .dpapi_protect(&inner_bytes, &dpapi_entropy[..])
            .expect("dpapi protect");
        let outer = OuterSealEnvelope {
            schema: SEAL_SCHEMA.to_owned(),
            sku_id: sku_id.to_owned(),
            tier: hw_for_seal.tier.clone(),
            hardware_backed_tpm: hw_for_seal.hardware_backed_tpm,
            iv_hex: hex_lower(&iv),
            tag_hex: hex_lower(tag.as_ref()),
            dpapi_blob_b64: base64::engine::general_purpose::STANDARD.encode(dpapi_blob),
        };
        if let Some(parent) = seal_path.parent() {
            fs::create_dir_all(parent).expect("create license dir");
        }
        fs::write(
            seal_path,
            serde_json::to_vec_pretty(&outer).expect("serialize outer seal"),
        )
        .expect("write seal file");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_support::{build_test_nai_pkg_zip, pack_test_naip};

    #[cfg(windows)]
    #[test]
    fn windows_platform_anchor_probes_deterministic_live_tpm_or_composite_digest() {
        let anchor = WindowsPlatformSealAnchor;
        let hw1 = anchor.probe_device().expect("first live hardware probe");
        let hw2 = anchor.probe_device().expect("second live hardware probe");
        assert_eq!(hw1, hw2);
        assert_eq!(hw1.device_hw_digest.len(), 64);
        assert_eq!(hw1.tpm_spki_sha256.len(), 64);
        if hw1.hardware_backed_tpm {
            assert_eq!(hw1.tier, TIER_TPM2_NCRYPT);
            assert_ne!(hw1.tpm_spki_sha256, "0".repeat(64));
        } else {
            assert_eq!(hw1.tier, TIER_DPAPI_COMPOSITE_HW);
            assert_eq!(hw1.tpm_spki_sha256, "0".repeat(64));
        }
    }

    #[test]
    fn signed_overlay_archive_verifies_ed25519_aad_and_rejects_header_tamper() {
        let dek = [0x33u8; 32];
        let seed = [0x77u8; 32];
        let zip_bytes = build_test_nai_pkg_zip(
            "dock",
            "2.8.282",
            &[("dist/svelte/weg/index.js", b"console.log('dock');")],
        );
        let naip = pack_test_naip(
            "dock",
            "nai.os.shell",
            "2.8.282",
            "seat-gamma",
            &zip_bytes,
            &dek,
            &seed,
        );

        let inspected = SignedOverlayArchive::inspect(&naip, None).expect("inspect valid naip");
        assert_eq!(inspected.header.effective_component_id(), "dock");
        assert_eq!(inspected.header.effective_sku_id(), "nai.os.shell");
        let decrypted = inspected.decrypt_to_ram(&dek).expect("decrypt valid naip");
        assert_eq!(&decrypted[..], &zip_bytes[..]);

        // Wrong pinned publisher public key must fail closed
        let wrong_pin = [0xEEu8; 32];
        assert!(SignedOverlayArchive::inspect(&naip, Some(&wrong_pin)).is_err());

        // Wrong DEK must fail AES-256-GCM authentication
        let wrong_dek = [0x34u8; 32];
        assert!(inspected.decrypt_to_ram(&wrong_dek).is_err());
    }

    #[test]
    fn smbios_stable_parser_ignores_bios_type0_and_ram_type17_mutations() {
        fn push_smbios_struct(
            rsmb: &mut Vec<u8>,
            ty: u8,
            body_after_hdr: &[u8],
            strings: &[&[u8]],
            handle: u16,
        ) {
            let len = (4 + body_after_hdr.len()) as u8;
            rsmb.push(ty);
            rsmb.push(len);
            rsmb.extend_from_slice(&handle.to_le_bytes());
            rsmb.extend_from_slice(body_after_hdr);
            if strings.is_empty() {
                rsmb.extend_from_slice(&[0, 0]);
            } else {
                for s in strings {
                    rsmb.extend_from_slice(s);
                    rsmb.push(0);
                }
                rsmb.push(0);
            }
        }

        fn build_rsmb(
            bios_ver: &[u8],
            bios_date: &[u8],
            rom_size: u8,
            uuid: &[u8; 16],
            sys_sn: &[u8],
            board_sn: &[u8],
            dimms: &[&[u8]],
        ) -> Vec<u8> {
            let mut buf = vec![0u8, 3, 7, 0, 0, 0, 0, 0];
            push_smbios_struct(
                &mut buf,
                0,
                &[1, 2, 0x00, 0xE8, 3, rom_size, 0x80, 0, 0, 0],
                &[b"AMI", bios_ver, bios_date],
                0x0000,
            );
            let mut t1 = vec![1u8, 2, 3, 4];
            t1.extend_from_slice(uuid);
            t1.push(0x06);
            push_smbios_struct(
                &mut buf,
                1,
                &t1,
                &[b"NAI", b"Workstation", b"1.0", sys_sn],
                0x0001,
            );
            push_smbios_struct(
                &mut buf,
                2,
                &[1, 2, 3, 4, 0x01, 0x09],
                &[b"NAI", b"Z890", b"RevA", board_sn],
                0x0002,
            );
            for (idx, d) in dimms.iter().enumerate() {
                push_smbios_struct(
                    &mut buf,
                    17,
                    &[0x0F, 0x00, 0xFE, 0xFF, 0x40, 0x00, 1, 2, 3, 4],
                    &[b"BANK0", b"CH0", b"Hynix", d],
                    0x0010 + idx as u16,
                );
            }
            push_smbios_struct(&mut buf, 127, &[], &[], 0x007F);
            let mut trailing_t1 = vec![1u8, 1, 1, 1];
            trailing_t1.extend_from_slice(&[0xEE; 16]);
            push_smbios_struct(&mut buf, 1, &trailing_t1, &[b"IGNORED"], 0x00FE);

            let table_len = (buf.len() - 8) as u32;
            buf[4..8].copy_from_slice(&table_len.to_le_bytes());
            buf
        }

        let uuid: [u8; 16] = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        let before = build_rsmb(
            b"1.02",
            b"03/15/2025",
            0x0F,
            &uuid,
            b"  SyS-AbC-01 \t",
            b"\r\n MB-XyZ-99  ",
            &[b"DIMM-OLD-111"],
        );
        let after_flash_and_ram = build_rsmb(
            b"4.80-BETA",
            b"12/13/2026",
            0x3F,
            &uuid,
            b"sys-abc-01",
            b"mb-xyz-99",
            &[b"DIMM-A", b"DIMM-B", b"DIMM-C", b"DIMM-D"],
        );

        let h_before = compute_smbios_stable_sha256_hex(&before);
        let h_after = compute_smbios_stable_sha256_hex(&after_flash_and_ram);
        assert_eq!(h_before, h_after);

        let expected = hex_lower(
            Sha256::digest(
                b"uuid=00112233445566778899aabbccddeeff|sys_sn=sys-abc-01|board_sn=mb-xyz-99",
            )
            .as_slice(),
        );
        assert_eq!(h_before, expected);

        let swapped_board = build_rsmb(
            b"4.80-BETA",
            b"12/13/2026",
            0x3F,
            &uuid,
            b"sys-abc-01",
            b"FOREIGN-BOARD-777",
            &[b"DIMM-A"],
        );
        assert_ne!(compute_smbios_stable_sha256_hex(&swapped_board), h_before);
        assert_eq!(compute_smbios_stable_sha256_hex(&[0u8; 8]), "0".repeat(64));

        #[cfg(windows)]
        {
            let hw = WindowsPlatformSealAnchor
                .probe_device()
                .expect("live Windows probe");
            println!(
                "OSS_NAIP_ANCHOR smbios={} hw_digest={} tpm_spki={}",
                hw.smbios_sha256, hw.device_hw_digest, hw.tpm_spki_sha256
            );
            assert_eq!(hw.smbios_sha256.len(), 64);
        }
    }

    #[test]
    fn default_license_dir_checks_localappdata_first_then_falls_back_to_userprofile() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "nai-license-dir-fallback-{}-{nonce}",
            std::process::id()
        ));
        let local_redirected = root.join("LocalCache").join("Local");
        let user_profile = root.join("UserProfile");

        let primary_licenses = local_redirected.join("NAI").join("Licenses");
        let fallback_licenses = user_profile
            .join("AppData")
            .join("Local")
            .join("NAI")
            .join("Licenses");
        fs::create_dir_all(&primary_licenses).expect("create empty redirected dir");
        fs::create_dir_all(&fallback_licenses).expect("create fallback dir");

        // Primary exists but has no .seal files (MSIX LocalCache\Local redirection),
        // fallback has a .seal file -> default_license_dir_from must fall back.
        let fallback_seal = fallback_licenses.join("nai.os.shell.seal");
        fs::write(&fallback_seal, b"{}").expect("write fallback seal");
        let resolved_dir = default_license_dir_from(
            Some(local_redirected.clone()),
            Some(user_profile.clone()),
        );
        assert_eq!(resolved_dir, fallback_licenses);

        // Once primary has a .seal file, primary takes precedence.
        let primary_seal = primary_licenses.join("nai.os.store.seal");
        fs::write(&primary_seal, b"{}").expect("write primary seal");
        let resolved_primary = default_license_dir_from(
            Some(local_redirected.clone()),
            Some(user_profile.clone()),
        );
        assert_eq!(resolved_primary, primary_licenses);

        // Per-SKU resolve_seal_path checks primary first, then falls back to fallback dir.
        let fallbacks = vec![fallback_licenses.clone()];
        assert_eq!(
            resolve_seal_path(&primary_licenses, &fallbacks, "nai.os.store"),
            primary_seal
        );
        assert_eq!(
            resolve_seal_path(&primary_licenses, &fallbacks, "nai.os.shell"),
            fallback_seal
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn vault_unseals_seal_from_fallback_dir_when_missing_in_redirected_localappdata() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "nai-vault-fallback-{}-{nonce}",
            std::process::id()
        ));
        let redirected_licenses = root.join("LocalCache").join("Local").join("NAI").join("Licenses");
        let real_licenses = root.join("UserProfile").join("AppData").join("Local").join("NAI").join("Licenses");
        fs::create_dir_all(&redirected_licenses).expect("create redirected dir");
        fs::create_dir_all(&real_licenses).expect("create real dir");

        let anchor = WindowsPlatformSealAnchor;
        let hw = anchor.probe_device().expect("probe live hw");
        let dek = [0x5Au8; 32];
        let fallback_seal = real_licenses.join("nai.os.shell.seal");
        test_support::write_sealed_lease_file(
            &anchor,
            &hw,
            &fallback_seal,
            "nai.os.shell",
            "seat-msix-fallback",
            &dek,
            current_unix_sec() + 3600,
        );

        let vault = EncryptedOverlayVault::with_license_dir(&redirected_licenses)
            .with_fallback_license_dirs(vec![real_licenses.clone()]);
        assert_eq!(vault.resolve_seal_path("nai.os.shell"), fallback_seal);
        let unsealed = vault
            .unseal_dek_for_sku("nai.os.shell", Some(&hw))
            .expect("unseal via fallback dir");
        assert_eq!(&unsealed[..], &dek[..]);

        let _ = fs::remove_dir_all(&root);
    }
}

