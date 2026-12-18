/// Seelen cloud session data exposed to the UI.
/// Tokens are intentionally excluded — the background manages them exclusively.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
pub struct SeelenSession {
    pub id: String,
    pub email: String,
    pub username: String,
    pub display_name: Option<String>,
    pub avatar: Option<String>,
    pub plan: String,
    pub permissions: Vec<String>,
    pub roles: Vec<String>,
}

/// Authentication state for the unified NAI Cloud Account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
pub enum NaiAuthState {
    #[default]
    Anonymous,
    SignedIn,
    Offline,
    Expired,
    Revoked,
}

/// Authenticated NAI Cloud user identity exposed to desktop UIs (tokens never included).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
pub struct NaiAccountUser {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub email_verified: bool,
    pub passkey_count: u32,
}

/// CyberPay wallet summary (credits use CyberPay scale: 1,000,000 credits = $1.00 USD).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
pub struct NaiAccountWallet {
    pub available_credits: u64,
    pub reserved_credits: u64,
    pub pending_payment_credits: u64,
    pub purchased_credits: u64,
    pub promotional_credits: u64,
    pub consumed_credits: u64,
    pub disputed_credits: u64,
    pub outstanding_liability_credits: u64,
    pub currency: String,
    pub status: String,
}

/// Optional open-source supporter membership summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
pub struct NaiAccountSupporter {
    pub active: bool,
    pub tier_slug: Option<String>,
    pub status: Option<String>,
    pub current_period_end: Option<String>,
}

/// Unified desktop NAI Cloud Account snapshot broadcast to all webviews.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
pub struct NaiAccountSnapshot {
    pub auth_state: NaiAuthState,
    pub user: Option<NaiAccountUser>,
    pub wallet: Option<NaiAccountWallet>,
    pub supporter: Option<NaiAccountSupporter>,
    pub active_compute_count: u32,
    pub allocations: Vec<serde_json::Value>,
    pub last_synced_at: Option<String>,
    pub last_error: Option<String>,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(optional = nullable))]
    pub merchant: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(optional = nullable))]
    pub commercial_config: Option<serde_json::Value>,
}

/// Status of the cloud backup sync, exposed to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
pub struct BackupStatus {
    /// RFC-3339 timestamp of the last successful sync, or `None` if never synced.
    pub last_sync: Option<String>,
}
