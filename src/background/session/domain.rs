use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use seelen_core::{
    chrono::{DateTime, Utc},
    system_state::{
        NaiAccountSnapshot, NaiAccountSupporter, NaiAccountUser, NaiAccountWallet, NaiAuthState,
        SeelenSession,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroize;

use crate::error::Result;

pub const DEFAULT_ACCOUNT_BASE_URL: &str = "http://127.0.0.1:8790";
pub const DEFAULT_PAY_BASE_URL: &str = "http://127.0.0.1:8788";
pub const NAI_AUTH_REDIRECT_URI: &str = "nai-os://auth/callback";
pub const PKCE_FLOW_TTL_SECS: u64 = 15 * 60;

const DPAPI_SESSION_SCHEMA: u32 = 1;
const DPAPI_ENTROPY: &[u8] = b"NAI.OS.DesktopAccount.Session.v1";
const ACTIVE_COMPUTE_STATES: &[&str] = &[
    "reserved",
    "provisioning",
    "booting",
    "ready",
    "running",
    "stopping",
];

/// Claims extracted from the access token JWT payload (legacy/optional token introspection).
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JwtPayload {
    /// Subject (user id)
    pub sub: String,
    pub email: String,
    pub username: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    pub plan: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub roles: Vec<String>,
    /// Expiration timestamp in Unix seconds.
    pub exp: u64,
}

/// Decodes the payload segment of a JWT without re-verifying its signature.
/// Signature verification is handled by the issuing server; we only inspect claims
/// on tokens obtained directly from our auth service over TLS.
#[allow(dead_code)]
pub fn decode_jwt_payload(token: &str) -> Result<JwtPayload> {
    let payload_b64 = token
        .split('.')
        .nth(1)
        .ok_or("Invalid JWT format: missing payload segment")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|e| format!("Failed to decode JWT payload base64: {e}"))?;
    let payload = serde_json::from_slice::<JwtPayload>(&bytes)
        .map_err(|e| format!("Failed to parse JWT payload JSON: {e}"))?;
    Ok(payload)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEndpoints {
    pub website_base_url: String,
    pub pay_base_url: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndpointConfigFile {
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    website_base_url: Option<String>,
    #[serde(default)]
    pay_base_url: Option<String>,
}

/// Validates and normalizes an account/CyberPay base URL.
/// Permits HTTPS anywhere, and HTTP strictly for local loopback hosts (`localhost`, `127.0.0.1`, `::1`).
pub fn validate_account_base_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Account base URL cannot be empty".into());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("Invalid account URL '{trimmed}': {e}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Account URL must not embed credentials".into());
    }
    let scheme = parsed.scheme();
    let host = parsed.host_str().ok_or("Account URL missing host")?;
    let is_loopback = matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]");
    match scheme {
        "https" => {}
        "http" if is_loopback => {}
        "http" => {
            return Err("Plaintext http:// is allowed only for localhost/loopback sandbox testing".into());
        }
        other => {
            return Err(format!("Unsupported account URL scheme: {other}").into());
        }
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("Account base URL must not include query parameters or fragments".into());
    }
    let mut normalized = format!("{scheme}://");
    if host.contains(':') && !host.starts_with('[') {
        normalized.push('[');
        normalized.push_str(host);
        normalized.push(']');
    } else {
        normalized.push_str(host);
    }
    if let Some(port) = parsed.port() {
        normalized.push(':');
        normalized.push_str(&port.to_string());
    }
    let path = parsed.path().trim_end_matches('/');
    if !path.is_empty() && path != "/" {
        normalized.push_str(path);
    }
    Ok(normalized)
}

pub fn resolve_account_endpoints_from(
    env_account_base: Option<&str>,
    env_pay_base: Option<&str>,
    endpoint_file: &Path,
) -> AccountEndpoints {
    let file_cfg = std::fs::read_to_string(endpoint_file)
        .ok()
        .and_then(|raw| serde_json::from_str::<EndpointConfigFile>(&raw).ok());

    let website_base_url = env_account_base
        .and_then(|v| validate_account_base_url(v).ok())
        .or_else(|| {
            file_cfg
                .as_ref()
                .and_then(|cfg| cfg.website_base_url.as_deref().or(cfg.base_url.as_deref()))
                .and_then(|v| validate_account_base_url(v).ok())
        })
        .unwrap_or_else(|| DEFAULT_ACCOUNT_BASE_URL.to_owned());

    let pay_base_url = env_pay_base
        .and_then(|v| validate_account_base_url(v).ok())
        .or_else(|| {
            file_cfg
                .as_ref()
                .and_then(|cfg| cfg.pay_base_url.as_deref())
                .and_then(|v| validate_account_base_url(v).ok())
        })
        .unwrap_or_else(|| {
            if website_base_url == DEFAULT_ACCOUNT_BASE_URL {
                DEFAULT_PAY_BASE_URL.to_owned()
            } else {
                website_base_url.clone()
            }
        });

    AccountEndpoints {
        website_base_url,
        pay_base_url,
    }
}

pub fn resolve_account_endpoints(account_dir: &Path) -> AccountEndpoints {
    let env_account = std::env::var("NAI_ACCOUNT_BASE_URL").ok();
    let env_pay = std::env::var("NAI_PAY_BASE_URL").ok();
    let endpoint_file = account_dir.join("endpoint.json");
    resolve_account_endpoints_from(env_account.as_deref(), env_pay.as_deref(), &endpoint_file)
}

pub fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Generates a 32-byte (43 base64url char) RFC 7636 PKCE `code_verifier`.
pub fn generate_code_verifier() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "OS CSPRNG failure generating PKCE verifier")?;
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    bytes.zeroize();
    Ok(verifier)
}

/// Generates a 24-byte random base64url OAuth2 CSRF `state` token.
pub fn generate_oauth_state() -> Result<String> {
    let mut bytes = [0u8; 24];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "OS CSPRNG failure generating OAuth state")?;
    let state = URL_SAFE_NO_PAD.encode(bytes);
    bytes.zeroize();
    Ok(state)
}

/// Computes RFC 7636 S256 `code_challenge = BASE64URL(SHA256(ASCII(code_verifier)))`.
pub fn compute_s256_challenge(verifier: &str) -> String {
    let hash = digest(&SHA256, verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(hash.as_ref())
}

#[derive(Debug, Clone)]
pub struct PendingPkceFlow {
    pub state: String,
    pub code_verifier: String,
    pub redirect_uri: String,
    pub website_base_url: String,
    pub pay_base_url: String,
    pub created_at_secs: u64,
}

impl Drop for PendingPkceFlow {
    fn drop(&mut self) {
        self.state.zeroize();
        self.code_verifier.zeroize();
    }
}

pub fn normalize_login_mode(mode: Option<&str>, switch_account: bool) -> (bool, Option<&'static str>) {
    let normalized = mode.map(|m| m.trim().to_ascii_lowercase());
    match normalized.as_deref() {
        Some("signup") => (switch_account, Some("signup")),
        Some("switch") => (true, Some("switch")),
        Some("signin") => (switch_account, Some("signin")),
        _ => (switch_account, None),
    }
}

pub fn build_authorize_url(
    website_base_url: &str,
    code_challenge: &str,
    state: &str,
    switch_account: bool,
    mode: Option<&str>,
) -> Result<String> {
    let base = validate_account_base_url(website_base_url)?;
    let (effective_switch, norm_mode) = normalize_login_mode(mode, switch_account);
    let mut parsed = url::Url::parse(&format!("{base}/sign-in/"))
        .map_err(|e| format!("Failed to construct sign-in URL: {e}"))?;
    {
        let mut pairs = parsed.query_pairs_mut();
        pairs.append_pair("app_redirect", NAI_AUTH_REDIRECT_URI);
        pairs.append_pair("code_challenge", code_challenge);
        pairs.append_pair("code_challenge_method", "S256");
        pairs.append_pair("state", state);
        if effective_switch {
            pairs.append_pair("switch_account", "1");
        }
        if norm_mode == Some("signup") {
            pairs.append_pair("mode", "signup");
        }
    }
    Ok(parsed.to_string())
}

pub fn anonymous_snapshot(base_url: String) -> NaiAccountSnapshot {
    NaiAccountSnapshot {
        auth_state: NaiAuthState::Anonymous,
        user: None,
        wallet: None,
        supporter: None,
        active_compute_count: 0,
        allocations: Vec::new(),
        last_synced_at: None,
        last_error: None,
        base_url,
        merchant: None,
        commercial_config: None,
    }
}

pub fn compat_session_from_snapshot(snapshot: &NaiAccountSnapshot) -> Option<SeelenSession> {
    if !matches!(
        snapshot.auth_state,
        NaiAuthState::SignedIn | NaiAuthState::Offline
    ) {
        return None;
    }
    let user = snapshot.user.as_ref()?;
    let supporter_active = snapshot.supporter.as_ref().is_some_and(|s| s.active);
    let plan = snapshot
        .supporter
        .as_ref()
        .and_then(|s| if s.active { s.tier_slug.clone() } else { None })
        .unwrap_or_else(|| "Free".to_owned());
    let mut permissions = vec!["cloud-backup".to_owned()];
    if supporter_active {
        permissions.push("resource-premium".to_owned());
    }
    let username = user
        .email
        .split('@')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&user.id)
        .to_owned();
    Some(SeelenSession {
        id: user.id.clone(),
        email: user.email.clone(),
        username,
        display_name: user.name.clone(),
        avatar: user.avatar_url.clone(),
        plan,
        permissions,
        roles: Vec::new(),
    })
}

pub fn is_expires_at_past(expires_at: Option<&str>) -> bool {
    let Some(raw) = expires_at else {
        return false;
    };
    let Ok(parsed) = DateTime::parse_from_rfc3339(raw) else {
        return false;
    };
    parsed.with_timezone(&Utc) <= Utc::now()
}

// ─── DPAPI Persistence ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedAccountRecord {
    pub access_token: Option<String>,
    pub session_id: Option<String>,
    pub expires_at: Option<String>,
    pub base_url: String,
    pub cached_snapshot: NaiAccountSnapshot,
}

impl Drop for PersistedAccountRecord {
    fn drop(&mut self) {
        if let Some(tok) = self.access_token.as_mut() {
            tok.zeroize();
        }
        if let Some(sid) = self.session_id.as_mut() {
            sid.zeroize();
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DpapiSessionFile {
    schema: u32,
    dpapi_protected_b64: String,
}

#[cfg(target_os = "windows")]
struct LocalAllocGuard {
    ptr: *mut u8,
    len: usize,
}

#[cfg(target_os = "windows")]
impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        if !self.ptr.is_null() {
            unsafe {
                std::ptr::write_bytes(self.ptr, 0, self.len);
                let _ = LocalFree(Some(HLOCAL(self.ptr.cast())));
            }
            self.ptr = std::ptr::null_mut();
            self.len = 0;
        }
    }
}

#[cfg(target_os = "windows")]
pub fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    if plaintext.is_empty() {
        return Err("Refusing to DPAPI-protect empty payload".into());
    }

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plaintext.len()).map_err(|_| "DPAPI payload too large")?,
        pbData: plaintext.as_ptr().cast_mut(),
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(DPAPI_ENTROPY.len()).unwrap_or(0),
        pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptProtectData(
            &in_blob,
            None,
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| format!("CryptProtectData failed: {e}"))?;
    }

    let _guard = LocalAllocGuard {
        ptr: out_blob.pbData,
        len: out_blob.cbData as usize,
    };
    if out_blob.pbData.is_null() || out_blob.cbData == 0 {
        return Err("CryptProtectData returned empty buffer".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    Ok(slice.to_vec())
}

#[cfg(target_os = "windows")]
pub fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    if cipher.is_empty() {
        return Err("Empty DPAPI ciphertext".into());
    }

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(cipher.len()).map_err(|_| "DPAPI ciphertext too large")?,
        pbData: cipher.as_ptr().cast_mut(),
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(DPAPI_ENTROPY.len()).unwrap_or(0),
        pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| format!("CryptUnprotectData failed: {e}"))?;
    }

    let _guard = LocalAllocGuard {
        ptr: out_blob.pbData,
        len: out_blob.cbData as usize,
    };
    if out_blob.pbData.is_null() || out_blob.cbData == 0 {
        return Err("CryptUnprotectData returned empty plaintext".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
    Ok(slice.to_vec())
}

#[cfg(not(target_os = "windows"))]
pub fn dpapi_protect(_plaintext: &[u8]) -> Result<Vec<u8>> {
    Err("Win32 DPAPI is only available on Windows".into())
}

#[cfg(not(target_os = "windows"))]
pub fn dpapi_unprotect(_cipher: &[u8]) -> Result<Vec<u8>> {
    Err("Win32 DPAPI is only available on Windows".into())
}

pub fn save_dpapi_record(path: &Path, record: &PersistedAccountRecord) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut plaintext = serde_json::to_vec(record)?;
    let protected = dpapi_protect(&plaintext);
    plaintext.zeroize();
    let protected = protected?;

    let envelope = DpapiSessionFile {
        schema: DPAPI_SESSION_SCHEMA,
        dpapi_protected_b64: base64::engine::general_purpose::STANDARD.encode(&protected),
    };
    let json_bytes = serde_json::to_vec_pretty(&envelope)?;
    let tmp_path = temp_path_for(path);
    std::fs::write(&tmp_path, json_bytes)?;
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

pub fn load_dpapi_record(path: &Path) -> Result<Option<PersistedAccountRecord>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read(path)?;
    let envelope: DpapiSessionFile = serde_json::from_slice(&raw)
        .map_err(|e| format!("Failed to parse session.dpapi.json envelope: {e}"))?;
    if envelope.schema != DPAPI_SESSION_SCHEMA {
        return Err(format!("Unsupported DPAPI session schema {}", envelope.schema).into());
    }
    let cipher = base64::engine::general_purpose::STANDARD
        .decode(envelope.dpapi_protected_b64.trim())
        .map_err(|e| format!("Failed to decode DPAPI session ciphertext: {e}"))?;
    let mut plaintext = dpapi_unprotect(&cipher)?;
    let parsed = serde_json::from_slice::<PersistedAccountRecord>(&plaintext)
        .map_err(|e| format!("Failed to parse unsealed DPAPI session record: {e}"));
    plaintext.zeroize();
    Ok(Some(parsed?))
}

pub fn delete_dpapi_record(path: &Path) {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}

fn temp_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("session.dpapi.json");
    let pid = std::process::id();
    path.with_file_name(format!(".{name}.{pid}.tmp"))
}

// ─── CyberPay Response Parsers ───────────────────────────────────────────────

pub fn parse_u64_flexible(val: Option<&Value>) -> u64 {
    let Some(v) = val else {
        return 0;
    };
    match v {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_i64().map(|i| i.max(0) as u64))
            .unwrap_or(0),
        Value::String(s) => s.trim().parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

pub fn parse_wallet_from_value(val: &Value) -> Option<NaiAccountWallet> {
    let obj = val.as_object()?;
    let has_wallet_shape = obj.contains_key("availableCredits")
        || obj.contains_key("available_credits")
        || obj.contains_key("purchasedCredits");
    if !has_wallet_shape {
        return None;
    }
    Some(NaiAccountWallet {
        available_credits: parse_u64_flexible(
            obj.get("availableCredits").or_else(|| obj.get("available_credits")),
        ),
        reserved_credits: parse_u64_flexible(
            obj.get("reservedCredits").or_else(|| obj.get("reserved_credits")),
        ),
        pending_payment_credits: parse_u64_flexible(
            obj.get("pendingPaymentCredits")
                .or_else(|| obj.get("pending_payment_credits")),
        ),
        purchased_credits: parse_u64_flexible(
            obj.get("purchasedCredits").or_else(|| obj.get("purchased_credits")),
        ),
        promotional_credits: parse_u64_flexible(
            obj.get("promotionalCredits")
                .or_else(|| obj.get("promotional_credits")),
        ),
        consumed_credits: parse_u64_flexible(
            obj.get("consumedCredits").or_else(|| obj.get("consumed_credits")),
        ),
        disputed_credits: parse_u64_flexible(
            obj.get("disputedCredits").or_else(|| obj.get("disputed_credits")),
        ),
        outstanding_liability_credits: parse_u64_flexible(
            obj.get("outstandingLiabilityCredits")
                .or_else(|| obj.get("outstanding_liability_credits")),
        ),
        currency: obj
            .get("currency")
            .and_then(Value::as_str)
            .unwrap_or("USD")
            .to_owned(),
        status: obj
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("active")
            .to_owned(),
    })
}

pub fn parse_supporter_from_value(val: &Value) -> NaiAccountSupporter {
    let active_obj = val.get("active").and_then(Value::as_object);
    if let Some(obj) = active_obj {
        let status = obj.get("status").and_then(Value::as_str).map(str::to_owned);
        let tier_slug = obj
            .get("tierSlug")
            .or_else(|| obj.get("tier_slug"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let current_period_end = obj
            .get("currentPeriodEnd")
            .or_else(|| obj.get("current_period_end"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let is_active = !matches!(status.as_deref(), Some("canceled" | "cancelled" | "expired"));
        NaiAccountSupporter {
            active: is_active,
            tier_slug,
            status,
            current_period_end,
        }
    } else {
        NaiAccountSupporter {
            active: false,
            tier_slug: None,
            status: None,
            current_period_end: None,
        }
    }
}

pub fn parse_allocations_from_value(val: &Value) -> (Vec<Value>, u32) {
    let allocations = val
        .get("allocations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let active_count = allocations
        .iter()
        .filter(|item| {
            item.get("state")
                .and_then(Value::as_str)
                .is_some_and(|state| ACTIVE_COMPUTE_STATES.contains(&state))
        })
        .count();
    (allocations, u32::try_from(active_count).unwrap_or(u32::MAX))
}

pub fn parse_user_from_me(
    me_val: &Value,
    auth_session_val: Option<&Value>,
    fallback_user: Option<&NaiAccountUser>,
) -> Option<NaiAccountUser> {
    if me_val.get("authenticated").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let me_user = me_val.get("user").and_then(Value::as_object)?;
    let auth_user = auth_session_val
        .and_then(|v| v.get("user"))
        .and_then(Value::as_object);

    let id = me_user
        .get("id")
        .and_then(Value::as_str)
        .or_else(|| auth_user.and_then(|u| u.get("id")).and_then(Value::as_str))
        .or_else(|| fallback_user.map(|u| u.id.as_str()))?
        .to_owned();

    let email = me_user
        .get("email")
        .and_then(Value::as_str)
        .or_else(|| auth_user.and_then(|u| u.get("email")).and_then(Value::as_str))
        .or_else(|| fallback_user.map(|u| u.email.as_str()))
        .unwrap_or_default()
        .to_owned();

    let name = me_user
        .get("name")
        .and_then(Value::as_str)
        .or_else(|| auth_user.and_then(|u| u.get("name")).and_then(Value::as_str))
        .map(str::to_owned)
        .or_else(|| fallback_user.and_then(|u| u.name.clone()));

    let avatar_url = me_user
        .get("avatarUrl")
        .or_else(|| me_user.get("avatar_url"))
        .or_else(|| me_user.get("image"))
        .and_then(Value::as_str)
        .or_else(|| {
            auth_user
                .and_then(|u| {
                    u.get("image")
                        .or_else(|| u.get("avatarUrl"))
                        .or_else(|| u.get("avatar_url"))
                })
                .and_then(Value::as_str)
        })
        .map(str::to_owned)
        .or_else(|| fallback_user.and_then(|u| u.avatar_url.clone()));

    let email_verified = me_user
        .get("emailVerified")
        .or_else(|| me_user.get("email_verified"))
        .and_then(Value::as_bool)
        .or_else(|| {
            auth_user
                .and_then(|u| u.get("emailVerified").or_else(|| u.get("email_verified")))
                .and_then(Value::as_bool)
        })
        .unwrap_or_else(|| fallback_user.is_some_and(|u| u.email_verified));

    let passkey_count = me_user
        .get("passkeyCount")
        .or_else(|| me_user.get("passkey_count"))
        .and_then(Value::as_u64)
        .or_else(|| {
            me_val
                .get("passkeyCount")
                .or_else(|| me_val.get("passkey_count"))
                .and_then(Value::as_u64)
        })
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        .unwrap_or_else(|| fallback_user.map_or(0, |u| u.passkey_count));

    Some(NaiAccountUser {
        id,
        email,
        name,
        avatar_url,
        email_verified,
        passkey_count,
    })
}

// ─── Safe URL / API Proxy Path Validation ────────────────────────────────────

pub fn normalize_and_validate_portal_path(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("/account/".to_owned());
    }
    if trimmed.contains("://")
        || trimmed.contains('\\')
        || trimmed.contains('@')
        || trimmed.chars().any(char::is_control)
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err("Portal path contains forbidden URL characters".into());
    }
    let normalized = if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    };
    let path_only = normalized
        .split(['?', '#'])
        .next()
        .unwrap_or(&normalized);
    if path_only.split('/').any(|seg| seg == "..") {
        return Err("Portal path traversal is not allowed".into());
    }
    Ok(normalized)
}

pub fn normalize_disclosure_mode(mode: Option<&str>) -> Result<Option<&'static str>> {
    let Some(raw) = mode.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    match raw.to_ascii_lowercase().as_str() {
        "sandbox" => Ok(Some("sandbox")),
        "production" => Ok(Some("production")),
        other => Err(format!("Unsupported disclosure mode '{other}'; expected sandbox or production").into()),
    }
}

pub fn build_public_merchant_disclosure_path(mode: Option<&str>) -> Result<String> {
    match normalize_disclosure_mode(mode)? {
        Some(m) => Ok(format!("/api/pay/api/nai/v1/merchant-disclosure?mode={m}")),
        None => Ok("/api/pay/api/nai/v1/merchant-disclosure".to_owned()),
    }
}

pub fn build_public_commercial_config_path(mode: Option<&str>) -> Result<String> {
    match normalize_disclosure_mode(mode)? {
        Some(m) => Ok(format!("/api/pay/api/nai/v1/commercial-config?mode={m}")),
        None => Ok("/api/pay/api/nai/v1/commercial-config".to_owned()),
    }
}

pub fn normalize_and_validate_compute_api_request(
    method: &str,
    raw_path: &str,
) -> Result<(reqwest::Method, String)> {
    let upper = method.trim().to_ascii_uppercase();
    let http_method = match upper.as_str() {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        "PUT" => reqwest::Method::PUT,
        "PATCH" => reqwest::Method::PATCH,
        "DELETE" => reqwest::Method::DELETE,
        other => return Err(format!("Unsupported HTTP method for nai_compute_api: {other}").into()),
    };

    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("API path cannot be empty".into());
    }
    if trimmed.contains("://")
        || trimmed.contains('\\')
        || trimmed.contains('@')
        || trimmed.contains('#')
        || trimmed.chars().any(char::is_control)
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err("API path contains forbidden characters".into());
    }
    let normalized = if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    };
    let path_only = normalized.split('?').next().unwrap_or(&normalized);
    if path_only.split('/').any(|seg| seg == "..") {
        return Err("API path traversal is not allowed".into());
    }

    let is_public_disclosure_get = path_only == "/api/pay/api/nai/v1/merchant-disclosure"
        || path_only == "/api/pay/api/nai/v1/commercial-config"
        || path_only == "/api/pay/public/merchant";
    if is_public_disclosure_get && http_method != reqwest::Method::GET {
        return Err(format!("Public endpoint requires GET: {path_only}").into());
    }

    let allowed = is_public_disclosure_get
        || path_only == "/api/pay/me/wallet-summary"
        || path_only == "/api/pay/api/nai/v1/compliance/accept"
        || path_only == "/api/pay/api/nai/v1/compute"
        || path_only.starts_with("/api/pay/api/nai/v1/compute/")
        || path_only == "/api/pay/api/nai/v1/supporter"
        || path_only.starts_with("/api/pay/api/nai/v1/supporter/")
        || path_only == "/api/pay/api/nai/v1/oss-campaigns"
        || path_only.starts_with("/api/pay/api/nai/v1/oss-campaigns/");
    if !allowed {
        return Err(format!("API path not allowlisted for desktop proxy: {path_only}").into());
    }
    Ok((http_method, normalized))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pkce_s256_challenge_matches_rfc7636() {
        let verifier = generate_code_verifier().expect("verifier");
        assert_eq!(verifier.len(), 43);
        assert!(
            verifier
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
        );
        let challenge = compute_s256_challenge(&verifier);
        assert_eq!(challenge.len(), 43);
        assert!(!challenge.contains('='));
        assert_ne!(challenge, verifier);
    }

    #[test]
    fn authorize_url_supports_signin_signup_and_switch_account() {
        let signin = build_authorize_url(
            "https://www.nai-haus.com/",
            "CHALLENGE123",
            "STATE456",
            false,
            Some("signin"),
        )
        .expect("signin url");
        assert!(signin.starts_with("https://www.nai-haus.com/sign-in/?"));
        assert!(signin.contains("app_redirect=nai-os%3A%2F%2Fauth%2Fcallback"));
        assert!(signin.contains("code_challenge=CHALLENGE123"));
        assert!(signin.contains("code_challenge_method=S256"));
        assert!(signin.contains("state=STATE456"));
        assert!(!signin.contains("switch_account=1"));

        let switched = build_authorize_url(
            "http://localhost:8788",
            "CHALLENGE123",
            "STATE456",
            true,
            Some("switch"),
        )
        .expect("switch url");
        assert!(switched.starts_with("http://localhost:8788/sign-in/?"));
        assert!(switched.contains("switch_account=1"));

        let signup = build_authorize_url(
            "https://www.nai-haus.com",
            "CHALLENGE123",
            "STATE456",
            false,
            Some("signup"),
        )
        .expect("signup url");
        assert!(signup.contains("mode=signup"));
    }

    #[test]
    fn endpoint_resolution_defaults_and_allows_localhost_override() {
        let tmp = std::env::temp_dir().join(format!("nai_ep_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let ep_file = tmp.join("endpoint.json");

        let defaults = resolve_account_endpoints_from(None, None, &ep_file);
        assert_eq!(defaults.website_base_url, "http://127.0.0.1:8790");
        assert_eq!(defaults.pay_base_url, "http://127.0.0.1:8788");

        let explicit_local =
            resolve_account_endpoints_from(Some("http://127.0.0.1:8790/"), None, &ep_file);
        assert_eq!(explicit_local.website_base_url, DEFAULT_ACCOUNT_BASE_URL);
        assert_eq!(explicit_local.pay_base_url, DEFAULT_PAY_BASE_URL);

        let explicit_remote =
            resolve_account_endpoints_from(Some("https://www.nai-haus.com/"), None, &ep_file);
        assert_eq!(explicit_remote.website_base_url, "https://www.nai-haus.com");
        assert_eq!(explicit_remote.pay_base_url, "https://www.nai-haus.com");

        std::fs::write(
            &ep_file,
            r#"{"websiteBaseUrl":"http://localhost:4321","payBaseUrl":"http://localhost:8788"}"#,
        )
        .unwrap();
        let from_file = resolve_account_endpoints_from(None, None, &ep_file);
        assert_eq!(from_file.website_base_url, "http://localhost:4321");
        assert_eq!(from_file.pay_base_url, "http://localhost:8788");

        let from_env = resolve_account_endpoints_from(Some("http://127.0.0.1:8788/"), None, &ep_file);
        assert_eq!(from_env.website_base_url, "http://127.0.0.1:8788");
        assert_eq!(from_env.pay_base_url, "http://localhost:8788");

        assert!(validate_account_base_url("http://example.com").is_err());
        assert!(validate_account_base_url("https://user:pass@www.nai-haus.com").is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn dpapi_round_trip_seals_record_without_plaintext_leak() {
        let tmp = std::env::temp_dir().join(format!("nai_dpapi_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let file_path = tmp.join("session.dpapi.json");

        let secret_token = "tok_super_secret_betterauth_bearer_value";
        let snapshot = NaiAccountSnapshot {
            auth_state: NaiAuthState::SignedIn,
            user: Some(NaiAccountUser {
                id: "usr_123".into(),
                email: "cto@nai-haus.com".into(),
                name: Some("Luke".into()),
                avatar_url: None,
                email_verified: true,
                passkey_count: 1,
            }),
            wallet: None,
            supporter: None,
            active_compute_count: 0,
            allocations: vec![],
            last_synced_at: Some("2026-12-13T12:00:00Z".into()),
            last_error: None,
            base_url: DEFAULT_ACCOUNT_BASE_URL.into(),
            merchant: None,
            commercial_config: None,
        };
        let record = PersistedAccountRecord {
            access_token: Some(secret_token.into()),
            session_id: Some("sess_999".into()),
            expires_at: Some("2099-01-01T00:00:00Z".into()),
            base_url: DEFAULT_ACCOUNT_BASE_URL.into(),
            cached_snapshot: snapshot.clone(),
        };

        save_dpapi_record(&file_path, &record).expect("save dpapi");
        let raw_on_disk = std::fs::read_to_string(&file_path).expect("read dpapi file");
        assert!(!raw_on_disk.contains(secret_token));
        assert!(!raw_on_disk.contains("cto@nai-haus.com"));
        assert!(!raw_on_disk.contains("sess_999"));

        let loaded = load_dpapi_record(&file_path)
            .expect("load dpapi")
            .expect("present");
        assert_eq!(loaded.access_token.as_deref(), Some(secret_token));
        assert_eq!(loaded.cached_snapshot.user.as_ref().unwrap().email, "cto@nai-haus.com");

        delete_dpapi_record(&file_path);
        assert!(!file_path.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cyberpay_parsers_handle_string_and_number_credits_and_active_allocations() {
        let me = json!({
            "authenticated": true,
            "user": {
                "id": "usr_1",
                "email": "dev@nai-haus.com",
                "name": "Dev",
                "emailVerified": true
            },
            "walletSummary": {
                "availableCredits": "5250000",
                "reservedCredits": 250000,
                "pendingPaymentCredits": "0",
                "purchasedCredits": "5500000",
                "promotionalCredits": "0",
                "consumedCredits": "0",
                "disputedCredits": "0",
                "outstandingLiabilityCredits": "0",
                "currency": "USD",
                "status": "active"
            }
        });
        let user = parse_user_from_me(&me, None, None).expect("user");
        assert_eq!(user.id, "usr_1");
        assert!(user.email_verified);

        let wallet = parse_wallet_from_value(&me["walletSummary"]).expect("wallet");
        assert_eq!(wallet.available_credits, 5_250_000);
        assert_eq!(wallet.reserved_credits, 250_000);

        let allocs = json!({
            "allocations": [
                { "id": "a1", "state": "running" },
                { "id": "a2", "state": "provisioning" },
                { "id": "a3", "state": "terminated" }
            ]
        });
        let (list, active_count) = parse_allocations_from_value(&allocs);
        assert_eq!(list.len(), 3);
        assert_eq!(active_count, 2);

        let sup = parse_supporter_from_value(&json!({
            "active": {
                "tierSlug": "supporter-pro",
                "status": "active",
                "currentPeriodEnd": "2027-01-01T00:00:00Z"
            }
        }));
        assert!(sup.active);
        assert_eq!(sup.tier_slug.as_deref(), Some("supporter-pro"));
    }

    #[test]
    fn path_validation_blocks_ssrf_and_traversal() {
        assert!(normalize_and_validate_compute_api_request("GET", "/api/pay/api/nai/v1/compute/tiers").is_ok());
        assert!(normalize_and_validate_compute_api_request("POST", "/api/pay/api/nai/v1/compute/allocations").is_ok());
        assert!(normalize_and_validate_compute_api_request("GET", "/api/pay/me/wallet-summary").is_ok());
        assert!(normalize_and_validate_compute_api_request("POST", "/api/pay/api/nai/v1/compliance/accept").is_ok());
        assert!(normalize_and_validate_compute_api_request("GET", "/api/pay/api/nai/v1/merchant-disclosure").is_ok());
        assert!(normalize_and_validate_compute_api_request("GET", "/api/pay/api/nai/v1/commercial-config?mode=sandbox").is_ok());
        assert!(normalize_and_validate_compute_api_request("GET", "/api/pay/public/merchant").is_ok());
        assert!(normalize_and_validate_compute_api_request("GET", "/api/pay/api/nai/v1/oss-campaigns").is_ok());
        assert!(normalize_and_validate_compute_api_request("POST", "/api/pay/api/nai/v1/merchant-disclosure").is_err());

        assert_eq!(
            build_public_merchant_disclosure_path(None).unwrap(),
            "/api/pay/api/nai/v1/merchant-disclosure"
        );
        assert_eq!(
            build_public_commercial_config_path(Some("sandbox")).unwrap(),
            "/api/pay/api/nai/v1/commercial-config?mode=sandbox"
        );
        assert!(build_public_merchant_disclosure_path(Some("evil")).is_err());

        assert!(normalize_and_validate_compute_api_request("GET", "/api/pay/admin/users").is_err());
        assert!(normalize_and_validate_compute_api_request("GET", "https://evil.example/api/pay/api/nai/v1/compute").is_err());
        assert!(normalize_and_validate_compute_api_request("GET", "/api/pay/api/nai/v1/compute/../../admin").is_err());
        assert!(normalize_and_validate_compute_api_request("TRACE", "/api/pay/me/wallet-summary").is_err());

        assert_eq!(
            normalize_and_validate_portal_path("account/#wallet").unwrap(),
            "/account/#wallet"
        );
        assert!(normalize_and_validate_portal_path("https://evil.example").is_err());
        assert!(normalize_and_validate_portal_path("/account/../../etc/passwd").is_err());
    }
}
