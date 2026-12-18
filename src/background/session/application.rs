use std::{
    path::{Path, PathBuf},
    sync::{LazyLock, OnceLock},
    time::Duration,
};

use parking_lot::Mutex;
use seelen_core::{
    chrono::Utc,
    system_state::{NaiAccountSnapshot, NaiAuthState, SeelenSession},
};
use serde::Deserialize;
use serde_json::Value;

use super::domain::{
    AccountEndpoints, PendingPkceFlow, PersistedAccountRecord, PKCE_FLOW_TTL_SECS,
    anonymous_snapshot, build_authorize_url, build_public_commercial_config_path,
    build_public_merchant_disclosure_path, compat_session_from_snapshot, compute_s256_challenge,
    delete_dpapi_record, generate_code_verifier, generate_oauth_state, is_expires_at_past,
    load_dpapi_record, normalize_and_validate_compute_api_request,
    normalize_and_validate_portal_path, now_epoch_secs, parse_allocations_from_value,
    parse_supporter_from_value, parse_user_from_me, parse_wallet_from_value,
    resolve_account_endpoints, save_dpapi_record,
};
use crate::{
    error::{Result, ResultLogExt},
    event_manager,
    utils::constants::SEELEN_COMMON,
};

const CREDENTIAL_RESOURCE: &str = "NAI_OS_SESSION";
const LEGACY_ACCESS_TOKEN_KEY: &str = "access_token";
const LEGACY_REFRESH_TOKEN_KEY: &str = "refresh_token";
const BACKGROUND_REFRESH_INTERVAL_SECS: u64 = 300;

static HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

static REFRESH_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

#[derive(Debug, Clone)]
pub enum SessionManagerEvent {
    Changed(Option<SeelenSession>),
    AccountChanged(NaiAccountSnapshot),
}

pub struct SessionManager {
    session: Option<SeelenSession>,
    snapshot: NaiAccountSnapshot,
    persisted: Option<PersistedAccountRecord>,
    pending_pkce: Option<PendingPkceFlow>,
    refresh_loop_running: bool,
}

event_manager!(SessionManager, SessionManagerEvent);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PkceExchangeResponse {
    access_token: String,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    expires_at: Option<String>,
    #[serde(default)]
    user: Option<PkceExchangeUser>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PkceExchangeUser {
    id: String,
    email: String,
    #[serde(default)]
    name: Option<String>,
}

enum EndpointFetchOutcome {
    Ok(Value),
    Unauthorized,
    Failed(String),
}

impl SessionManager {
    fn account_dir() -> PathBuf {
        SEELEN_COMMON.app_data_dir().join("account")
    }

    fn dpapi_file_for(account_dir: &Path) -> PathBuf {
        account_dir.join("session.dpapi.json")
    }

    fn current_endpoints() -> AccountEndpoints {
        resolve_account_endpoints(&Self::account_dir())
    }

    fn load_from_dir(account_dir: &Path, endpoints: AccountEndpoints) -> Self {
        let dpapi_path = Self::dpapi_file_for(account_dir);

        let loaded = match load_dpapi_record(&dpapi_path) {
            Ok(rec) => rec,
            Err(err) => {
                log::warn!("Failed to unseal account session DPAPI file; starting anonymous: {err}");
                None
            }
        };

        let (persisted, mut snapshot) = match loaded {
            Some(mut rec) => {
                rec.cached_snapshot.base_url = endpoints.website_base_url.clone();
                if rec.access_token.is_some() {
                    if is_expires_at_past(rec.expires_at.as_deref()) {
                        rec.cached_snapshot.auth_state = NaiAuthState::Expired;
                    } else if rec.cached_snapshot.user.is_some()
                        && rec.cached_snapshot.auth_state == NaiAuthState::Anonymous
                    {
                        rec.cached_snapshot.auth_state = NaiAuthState::SignedIn;
                    }
                } else if rec.cached_snapshot.auth_state == NaiAuthState::SignedIn {
                    rec.cached_snapshot.auth_state = NaiAuthState::Expired;
                }
                let snap = rec.cached_snapshot.clone();
                (Some(rec), snap)
            }
            None => (None, anonymous_snapshot(endpoints.website_base_url)),
        };

        let has_token = persisted
            .as_ref()
            .and_then(|r| r.access_token.as_deref())
            .is_some();

        if has_token {
            snapshot.last_error = None;
        }

        let session = compat_session_from_snapshot(&snapshot);
        Self {
            session,
            snapshot,
            persisted,
            pending_pkce: None,
            refresh_loop_running: false,
        }
    }

    fn load() -> Mutex<Self> {
        let account_dir = Self::account_dir();
        let endpoints = resolve_account_endpoints(&account_dir);
        let manager = Mutex::new(Self::load_from_dir(&account_dir, endpoints));
        let has_token = manager
            .lock()
            .persisted
            .as_ref()
            .and_then(|r| r.access_token.as_deref())
            .is_some();
        if has_token {
            Self::ensure_background_sync_scheduled(&manager);
        }
        manager
    }

    pub fn instance() -> &'static Mutex<Self> {
        static INSTANCE: OnceLock<Mutex<SessionManager>> = OnceLock::new();
        INSTANCE.get_or_init(Self::load)
    }

    pub fn session(&self) -> Option<SeelenSession> {
        self.session.clone()
    }

    pub fn account_snapshot(&self) -> NaiAccountSnapshot {
        self.snapshot.clone()
    }

    pub fn get_account_snapshot() -> NaiAccountSnapshot {
        Self::instance().lock().account_snapshot()
    }

    /// Returns `true` when the active session grants premium theme/widget/plugin access.
    pub fn has_premium_access(&self) -> bool {
        self.snapshot.supporter.as_ref().is_some_and(|s| s.active)
            || self
                .session
                .as_ref()
                .is_some_and(|s| s.permissions.iter().any(|p| p == "resource-premium"))
    }

    /// Returns `true` when the active session grants cloud backup sync access.
    pub fn has_cloud_backup_access(&self) -> bool {
        self.snapshot.auth_state == NaiAuthState::SignedIn
            || self
                .session
                .as_ref()
                .is_some_and(|s| s.permissions.iter().any(|p| p == "cloud-backup"))
    }

    /// Clears any legacy WinRT `PasswordVault` entries so no old tokens linger across login/switch/logout.
    fn clear_legacy_password_vault() {
        #[cfg(target_os = "windows")]
        {
            use windows::Security::Credentials::PasswordVault;
            use windows::core::HSTRING;

            let Ok(vault) = PasswordVault::new() else {
                return;
            };
            let resource = HSTRING::from(CREDENTIAL_RESOURCE);
            for key in [LEGACY_ACCESS_TOKEN_KEY, LEGACY_REFRESH_TOKEN_KEY] {
                if let Ok(cred) = vault.Retrieve(&resource, &HSTRING::from(key)) {
                    let _ = vault.Remove(&cred);
                }
            }
        }
    }

    fn read_legacy_password_vault_access_token() -> Option<String> {
        #[cfg(target_os = "windows")]
        {
            use windows::Security::Credentials::PasswordVault;
            use windows::core::HSTRING;

            let vault = PasswordVault::new().ok()?;
            let cred = vault
                .Retrieve(
                    &HSTRING::from(CREDENTIAL_RESOURCE),
                    &HSTRING::from(LEGACY_ACCESS_TOKEN_KEY),
                )
                .ok()?;
            cred.RetrievePassword().ok()?;
            let secret = cred.Password().ok()?.to_string();
            if secret.trim().is_empty() {
                None
            } else {
                Some(secret)
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    /// Returns the stored bearer token strictly for internal background Rust use.
    pub fn get_access_token() -> Result<String> {
        if let Some(tok) = Self::instance()
            .lock()
            .persisted
            .as_ref()
            .and_then(|r| r.access_token.clone())
        {
            return Ok(tok);
        }
        if let Some(tok) = Self::read_legacy_password_vault_access_token() {
            return Ok(tok);
        }
        Err("Not signed in to NAI Cloud Account".into())
    }

    fn ensure_background_sync_scheduled(manager: &Mutex<Self>) {
        let Some(handle) = crate::try_tokio_handle() else {
            return;
        };
        {
            let mut guard = manager.lock();
            if guard.refresh_loop_running {
                return;
            }
            guard.refresh_loop_running = true;
        }
        handle.spawn(async {
            if let Err(err) = Self::refresh_account().await {
                log::warn!("Initial NAI account sync failed: {err}");
            }
            loop {
                tokio::time::sleep(Duration::from_secs(BACKGROUND_REFRESH_INTERVAL_SECS)).await;
                let has_token = {
                    let guard = Self::instance().lock();
                    guard
                        .persisted
                        .as_ref()
                        .and_then(|r| r.access_token.as_ref())
                        .is_some()
                };
                if !has_token {
                    Self::instance().lock().refresh_loop_running = false;
                    break;
                }
                if let Err(err) = Self::refresh_account().await {
                    log::debug!("Periodic NAI account sync deferred: {err}");
                }
            }
        });
    }

    fn emit_state_change(
        emit_events: bool,
        snapshot: NaiAccountSnapshot,
        compat: Option<SeelenSession>,
    ) {
        if emit_events {
            SessionManager::send(SessionManagerEvent::AccountChanged(snapshot));
            SessionManager::send(SessionManagerEvent::Changed(compat));
        }
    }

    fn prepare_login_flow(
        manager: &Mutex<SessionManager>,
        endpoints: AccountEndpoints,
        switch_account: bool,
        mode: Option<String>,
    ) -> Result<String> {
        let code_verifier = generate_code_verifier()?;
        let code_challenge = compute_s256_challenge(&code_verifier);
        let state = generate_oauth_state()?;
        let url = build_authorize_url(
            &endpoints.website_base_url,
            &code_challenge,
            &state,
            switch_account,
            mode.as_deref(),
        )?;

        manager.lock().pending_pkce = Some(PendingPkceFlow {
            state,
            code_verifier,
            redirect_uri: super::domain::NAI_AUTH_REDIRECT_URI.to_owned(),
            website_base_url: endpoints.website_base_url,
            pay_base_url: endpoints.pay_base_url,
            created_at_secs: now_epoch_secs(),
        });
        Ok(url)
    }

    /// Initiates PKCE OAuth2 login in the system browser.
    pub fn login() -> Result<()> {
        Self::login_with_options(false, None)
    }

    /// Initiates PKCE OAuth2 login/signup/account-switch in the system browser.
    pub fn login_with_options(switch_account: bool, mode: Option<String>) -> Result<()> {
        let endpoints = Self::current_endpoints();
        let url = Self::prepare_login_flow(Self::instance(), endpoints, switch_account, mode)?;
        open::that_detached(&url)
            .map_err(|e| format!("Failed to open browser for NAI account sign-in: {e}"))?;
        Ok(())
    }

    /// Handles `nai-os://auth/callback?code=...&state=...`, exchanging PKCE code for a bearer session.
    pub async fn handle_auth_callback(code: String, state: String) -> Result<NaiAccountSnapshot> {
        let account_dir = Self::account_dir();
        let snapshot = Self::handle_auth_callback_with(
            Self::instance(),
            &account_dir,
            true,
            code,
            state,
        )
        .await?;
        Self::ensure_background_sync_scheduled(Self::instance());
        Ok(snapshot)
    }

    async fn handle_auth_callback_with(
        manager: &Mutex<SessionManager>,
        account_dir: &Path,
        emit_events: bool,
        code: String,
        state: String,
    ) -> Result<NaiAccountSnapshot> {
        let pending = manager
            .lock()
            .pending_pkce
            .take()
            .ok_or("No active PKCE sign-in flow; please start sign-in from NAI OS again")?;

        if pending.state != state {
            return Err("OAuth2 state mismatch; rejecting callback".into());
        }
        if now_epoch_secs().saturating_sub(pending.created_at_secs) > PKCE_FLOW_TTL_SECS {
            return Err("OAuth2 sign-in session expired; please try signing in again".into());
        }

        let exchange_url = format!("{}/api/pay/api/nai/v1/auth/pkce/exchange", pending.pay_base_url);
        let response = HTTP_CLIENT
            .post(&exchange_url)
            .json(&serde_json::json!({
                "code": code,
                "codeVerifier": pending.code_verifier,
                "redirectUri": pending.redirect_uri,
            }))
            .send()
            .await
            .map_err(|e| format!("Failed to reach NAI account service for PKCE exchange: {e}"))?;

        if !response.status().is_success() {
            let status = response.status();
            let err_text = response.text().await.unwrap_or_default();
            return Err(format!("PKCE token exchange failed ({status}): {err_text}").into());
        }

        let exchange: PkceExchangeResponse = response
            .json()
            .await
            .map_err(|e| format!("Invalid PKCE exchange payload: {e}"))?;
        if exchange.access_token.trim().is_empty() {
            return Err("PKCE exchange returned empty access token".into());
        }

        let user = exchange.user.map(|u| seelen_core::system_state::NaiAccountUser {
            id: u.id,
            email: u.email,
            name: u.name,
            avatar_url: None,
            email_verified: false,
            passkey_count: 0,
        });

        let initial_snapshot = NaiAccountSnapshot {
            auth_state: NaiAuthState::SignedIn,
            user,
            wallet: None,
            supporter: None,
            active_compute_count: 0,
            allocations: Vec::new(),
            last_synced_at: Some(Utc::now().to_rfc3339()),
            last_error: None,
            base_url: pending.website_base_url.clone(),
            merchant: None,
            commercial_config: None,
        };

        let endpoints = AccountEndpoints {
            website_base_url: pending.website_base_url.clone(),
            pay_base_url: pending.pay_base_url.clone(),
        };

        let record = PersistedAccountRecord {
            access_token: Some(exchange.access_token),
            session_id: exchange.session_id,
            expires_at: exchange.expires_at,
            base_url: pending.website_base_url.clone(),
            cached_snapshot: initial_snapshot.clone(),
        };

        save_dpapi_record(&Self::dpapi_file_for(account_dir), &record)?;
        if emit_events {
            Self::clear_legacy_password_vault();
        }

        let compat = compat_session_from_snapshot(&initial_snapshot);
        {
            let mut guard = manager.lock();
            guard.persisted = Some(record);
            guard.snapshot = initial_snapshot.clone();
            guard.session = compat.clone();
        }
        Self::emit_state_change(emit_events, initial_snapshot.clone(), compat);

        match Self::refresh_account_with(manager, account_dir, endpoints, emit_events).await {
            Ok(synced) => Ok(synced),
            Err(err) => {
                log::warn!("Post-login snapshot sync deferred: {err}");
                Ok(manager.lock().account_snapshot())
            }
        }
    }

    /// Refreshes `/api/pay/me`, wallet, compute allocations, and supporter status using the DPAPI token.
    pub async fn refresh_account() -> Result<NaiAccountSnapshot> {
        let _refresh_guard = REFRESH_LOCK.lock().await;
        let account_dir = Self::account_dir();
        let endpoints = resolve_account_endpoints(&account_dir);
        Self::refresh_account_with(Self::instance(), &account_dir, endpoints, true).await
    }

    async fn refresh_account_with(
        manager: &Mutex<SessionManager>,
        account_dir: &Path,
        endpoints: AccountEndpoints,
        emit_events: bool,
    ) -> Result<NaiAccountSnapshot> {
        let dpapi_path = Self::dpapi_file_for(account_dir);
        let (token_opt, mut working_record) = {
            let guard = manager.lock();
            let rec = guard.persisted.clone();
            let tok = rec.as_ref().and_then(|r| r.access_token.clone());
            (tok, rec)
        };

        let Some(token) = token_opt else {
            let mut snap = manager.lock().snapshot.clone();
            snap.base_url = endpoints.website_base_url;
            return Ok(snap);
        };

        let me_url = format!("{}/api/pay/me", endpoints.pay_base_url);
        let wallet_url = format!("{}/api/pay/me/wallet-summary", endpoints.pay_base_url);
        let allocs_url = format!("{}/api/pay/api/nai/v1/compute/allocations", endpoints.pay_base_url);
        let supporter_url = format!("{}/api/pay/api/nai/v1/supporter/status", endpoints.pay_base_url);
        let auth_session_url = format!("{}/api/auth/get-session", endpoints.pay_base_url);
        let commercial_cfg_url =
            format!("{}/api/pay/api/nai/v1/commercial-config", endpoints.pay_base_url);

        let (me_res, wallet_res, allocs_res, supporter_res, auth_session_res, commercial_cfg_res) =
            tokio::join!(
                fetch_authed_json(&me_url, &token),
                fetch_authed_json(&wallet_url, &token),
                fetch_authed_json(&allocs_url, &token),
                fetch_authed_json(&supporter_url, &token),
                fetch_authed_json(&auth_session_url, &token),
                fetch_public_json(&commercial_cfg_url),
            );

        let unauthenticated = matches!(me_res, EndpointFetchOutcome::Unauthorized)
            || matches!(wallet_res, EndpointFetchOutcome::Unauthorized)
            || matches!(allocs_res, EndpointFetchOutcome::Unauthorized)
            || matches!(supporter_res, EndpointFetchOutcome::Unauthorized)
            || matches!(
                &me_res,
                EndpointFetchOutcome::Ok(val)
                    if val.get("authenticated").and_then(Value::as_bool) == Some(false)
            );

        if unauthenticated {
            let expired = is_expires_at_past(
                working_record.as_ref().and_then(|r| r.expires_at.as_deref()),
            );
            let next_auth_state = if expired {
                NaiAuthState::Expired
            } else {
                NaiAuthState::Revoked
            };
            let msg = if expired {
                "Session expired — please sign in again".to_owned()
            } else {
                "Session revoked — please sign in again".to_owned()
            };

            let updated_snapshot = {
                let mut snap = working_record
                    .as_ref()
                    .map(|r| r.cached_snapshot.clone())
                    .unwrap_or_else(|| manager.lock().account_snapshot());
                snap.auth_state = next_auth_state;
                snap.last_error = Some(msg);
                snap.base_url = endpoints.website_base_url.clone();
                snap
            };

            if let Some(rec) = working_record.as_mut() {
                rec.access_token = None;
                rec.session_id = None;
                rec.base_url = endpoints.website_base_url;
                rec.cached_snapshot = updated_snapshot.clone();
                save_dpapi_record(&dpapi_path, rec).log_error();
            }

            {
                let mut guard = manager.lock();
                guard.persisted = working_record;
                guard.snapshot = updated_snapshot.clone();
                guard.session = None;
            }
            Self::emit_state_change(emit_events, updated_snapshot.clone(), None);
            return Ok(updated_snapshot);
        }

        let me_val = match me_res {
            EndpointFetchOutcome::Ok(val) => val,
            EndpointFetchOutcome::Unauthorized => unreachable!("handled above"),
            EndpointFetchOutcome::Failed(err_msg) => {
                // Network or upstream outage: preserve DPAPI session token + cached read-only summary.
                let mut snap = working_record
                    .as_ref()
                    .map(|r| r.cached_snapshot.clone())
                    .unwrap_or_else(|| manager.lock().account_snapshot());
                snap.auth_state = NaiAuthState::Offline;
                snap.last_error = Some(err_msg);
                snap.base_url = endpoints.website_base_url.clone();

                if let Some(rec) = working_record.as_mut() {
                    rec.base_url = endpoints.website_base_url;
                    rec.cached_snapshot = snap.clone();
                    save_dpapi_record(&dpapi_path, rec).log_error();
                }

                let compat = compat_session_from_snapshot(&snap);
                {
                    let mut guard = manager.lock();
                    guard.persisted = working_record;
                    guard.snapshot = snap.clone();
                    guard.session = compat.clone();
                }
                Self::emit_state_change(emit_events, snap.clone(), compat);
                return Ok(snap);
            }
        };

        let auth_session_val = match &auth_session_res {
            EndpointFetchOutcome::Ok(v) => Some(v),
            _ => None,
        };

        let prev_snapshot = working_record
            .as_ref()
            .map(|r| r.cached_snapshot.clone())
            .unwrap_or_else(|| anonymous_snapshot(endpoints.website_base_url.clone()));

        let user = parse_user_from_me(&me_val, auth_session_val, prev_snapshot.user.as_ref());

        let wallet = match &wallet_res {
            EndpointFetchOutcome::Ok(val) => {
                parse_wallet_from_value(val).or_else(|| {
                    me_val
                        .get("walletSummary")
                        .and_then(parse_wallet_from_value)
                })
            }
            _ => me_val
                .get("walletSummary")
                .and_then(parse_wallet_from_value)
                .or(prev_snapshot.wallet.clone()),
        };

        let supporter = match &supporter_res {
            EndpointFetchOutcome::Ok(val) => Some(parse_supporter_from_value(val)),
            _ => prev_snapshot.supporter.clone(),
        };

        let (allocations, active_compute_count) = match &allocs_res {
            EndpointFetchOutcome::Ok(val) => parse_allocations_from_value(val),
            _ => (
                prev_snapshot.allocations.clone(),
                prev_snapshot.active_compute_count,
            ),
        };

        let commercial_config = match &commercial_cfg_res {
            EndpointFetchOutcome::Ok(val) if val.is_object() => Some(val.clone()),
            _ => prev_snapshot.commercial_config.clone(),
        };
        let merchant = commercial_config
            .as_ref()
            .and_then(|cfg| cfg.get("merchant"))
            .filter(|v| v.is_object())
            .cloned()
            .or_else(|| prev_snapshot.merchant.clone());

        let updated_snapshot = NaiAccountSnapshot {
            auth_state: NaiAuthState::SignedIn,
            user,
            wallet,
            supporter,
            active_compute_count,
            allocations,
            last_synced_at: Some(Utc::now().to_rfc3339()),
            last_error: None,
            base_url: endpoints.website_base_url.clone(),
            merchant,
            commercial_config,
        };

        let record = PersistedAccountRecord {
            access_token: Some(token),
            session_id: working_record.as_ref().and_then(|r| r.session_id.clone()),
            expires_at: working_record.as_ref().and_then(|r| r.expires_at.clone()),
            base_url: endpoints.website_base_url,
            cached_snapshot: updated_snapshot.clone(),
        };

        save_dpapi_record(&dpapi_path, &record).log_error();
        let compat = compat_session_from_snapshot(&updated_snapshot);
        {
            let mut guard = manager.lock();
            guard.persisted = Some(record);
            guard.snapshot = updated_snapshot.clone();
            guard.session = compat.clone();
        }
        Self::emit_state_change(emit_events, updated_snapshot.clone(), compat);
        Ok(updated_snapshot)
    }

    /// Signs out ONLY of the NAI Cloud Account (never Windows!), clearing DPAPI + legacy vault state.
    pub async fn logout() -> Result<NaiAccountSnapshot> {
        let account_dir = Self::account_dir();
        let endpoints = resolve_account_endpoints(&account_dir);
        Self::logout_with(Self::instance(), &account_dir, endpoints, true).await
    }

    async fn logout_with(
        manager: &Mutex<SessionManager>,
        account_dir: &Path,
        endpoints: AccountEndpoints,
        emit_events: bool,
    ) -> Result<NaiAccountSnapshot> {
        let token_and_sid = {
            let guard = manager.lock();
            guard
                .persisted
                .as_ref()
                .map(|r| (r.access_token.clone(), r.session_id.clone()))
        };

        if let Some((Some(token), session_id)) = token_and_sid {
            let signout_url = format!("{}/api/auth/sign-out", endpoints.pay_base_url);
            let _ = HTTP_CLIENT
                .post(&signout_url)
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({}))
                .send()
                .await;
            if let Some(sid) = session_id {
                let revoke_url =
                    format!("{}/api/pay/me/sessions/{sid}/revoke", endpoints.pay_base_url);
                let _ = HTTP_CLIENT
                    .post(&revoke_url)
                    .header("Authorization", format!("Bearer {token}"))
                    .json(&serde_json::json!({}))
                    .send()
                    .await;
            }
        }

        delete_dpapi_record(&Self::dpapi_file_for(account_dir));
        if emit_events {
            Self::clear_legacy_password_vault();
        }

        let anon = anonymous_snapshot(endpoints.website_base_url);
        {
            let mut guard = manager.lock();
            guard.persisted = None;
            guard.pending_pkce = None;
            guard.snapshot = anon.clone();
            guard.session = None;
        }
        Self::emit_state_change(emit_events, anon.clone(), None);
        Ok(anon)
    }

    /// Safely opens a validated portal route (e.g. `/account/`, `/support/`, `/account/#wallet`) in the browser.
    pub fn open_url(path: String) -> Result<()> {
        let normalized = normalize_and_validate_portal_path(&path)?;
        let endpoints = Self::current_endpoints();
        let target = format!("{}{}", endpoints.website_base_url, normalized);
        open::that_detached(&target)
            .map_err(|e| format!("Failed to open browser URL '{target}': {e}"))?;
        Ok(())
    }

    /// Authenticated desktop proxy to CyberPay `/api/pay/api/nai/v1/compute/*`, `/api/pay/me/wallet-summary`,
    /// `/api/pay/api/nai/v1/compliance/accept`, and `/api/pay/api/nai/v1/supporter/*` using the DPAPI-unsealed
    /// bearer token strictly in Rust RAM (tokens never enter WebView2 storage).
    pub async fn compute_api(method: String, path: String, body: Option<Value>) -> Result<Value> {
        let account_dir = Self::account_dir();
        let endpoints = resolve_account_endpoints(&account_dir);
        Self::compute_api_with(
            Self::instance(),
            &account_dir,
            endpoints,
            true,
            method,
            path,
            body,
        )
        .await
    }

    async fn compute_api_with(
        manager: &Mutex<SessionManager>,
        account_dir: &Path,
        endpoints: AccountEndpoints,
        emit_events: bool,
        method: String,
        path: String,
        body: Option<Value>,
    ) -> Result<Value> {
        let (http_method, normalized_path) =
            normalize_and_validate_compute_api_request(&method, &path)?;
        let url = format!("{}{}", endpoints.pay_base_url, normalized_path);

        let path_only = normalized_path.split('?').next().unwrap_or(&normalized_path);
        let is_public_read = http_method == reqwest::Method::GET
            && (path_only == "/api/pay/api/nai/v1/merchant-disclosure"
                || path_only == "/api/pay/api/nai/v1/commercial-config"
                || path_only == "/api/pay/public/merchant"
                || path_only == "/api/pay/api/nai/v1/supporter/tiers"
                || path_only == "/api/pay/api/nai/v1/oss-campaigns"
                || path_only.starts_with("/api/pay/api/nai/v1/oss-campaigns/"));

        let token_opt = manager
            .lock()
            .persisted
            .as_ref()
            .and_then(|r| r.access_token.clone());

        if token_opt.is_none() && !is_public_read {
            return Err("Not signed in to NAI Cloud Account".into());
        }

        let mut req = HTTP_CLIENT.request(http_method.clone(), &url);
        if let Some(tok) = token_opt.as_deref() {
            req = req.header("Authorization", format!("Bearer {tok}"));
        }
        if let Some(payload) = body {
            req = req.json(&payload);
        }

        let response = match req.send().await {
            Ok(resp) => resp,
            Err(err) => {
                if token_opt.is_some() {
                    Self::mark_offline(
                        manager,
                        account_dir,
                        emit_events,
                        format!("Network unreachable: {err}"),
                    );
                }
                return Err(format!("NAI Cloud API request failed: {err}").into());
            }
        };

        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            if token_opt.is_some() {
                Self::mark_unauthorized(manager, account_dir, emit_events);
            }
            return Err("Unauthorized (401): NAI account session expired or revoked".into());
        }

        let raw_text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            let detail = serde_json::from_str::<Value>(&raw_text)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .or_else(|| v.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| raw_text.clone());
            return Err(format!("NAI Cloud API error ({status}): {detail}").into());
        }

        let parsed = if raw_text.trim().is_empty() {
            serde_json::json!({ "ok": true })
        } else {
            serde_json::from_str::<Value>(&raw_text)
                .map_err(|e| format!("Invalid JSON response from {normalized_path}: {e}"))?
        };

        if emit_events
            && matches!(
                http_method,
                reqwest::Method::POST
                    | reqwest::Method::PUT
                    | reqwest::Method::PATCH
                    | reqwest::Method::DELETE
            )
        {
            if let Some(handle) = crate::try_tokio_handle() {
                handle.spawn(async {
                    Self::refresh_account().await.log_error();
                });
            }
        }

        Ok(parsed)
    }

    /// Fetches public merchant disclosure (`GET /api/pay/api/nai/v1/merchant-disclosure`)
    /// and caches `snapshot.merchant` in the local NAI Account snapshot.
    pub async fn merchant_disclosure(mode: Option<String>) -> Result<Value> {
        let account_dir = Self::account_dir();
        let endpoints = resolve_account_endpoints(&account_dir);
        Self::merchant_disclosure_with(Self::instance(), endpoints, true, mode).await
    }

    async fn merchant_disclosure_with(
        manager: &Mutex<SessionManager>,
        endpoints: AccountEndpoints,
        emit_events: bool,
        mode: Option<String>,
    ) -> Result<Value> {
        let path = build_public_merchant_disclosure_path(mode.as_deref())?;
        let url = format!("{}{}", endpoints.pay_base_url, path);
        let parsed = match fetch_public_json(&url).await {
            EndpointFetchOutcome::Ok(val) => val,
            EndpointFetchOutcome::Unauthorized => {
                return Err("Merchant disclosure endpoint rejected request".into());
            }
            EndpointFetchOutcome::Failed(err) => {
                return Err(format!("Failed to load NAI merchant disclosure: {err}").into());
            }
        };

        let merchant_val = parsed
            .get("merchant")
            .filter(|v| v.is_object())
            .cloned()
            .or_else(|| parsed.is_object().then(|| parsed.clone()));
        let mut updated_snapshot = None;
        {
            let mut guard = manager.lock();
            if guard.snapshot.merchant != merchant_val {
                guard.snapshot.merchant = merchant_val.clone();
                if let Some(rec) = guard.persisted.as_mut() {
                    rec.cached_snapshot.merchant = merchant_val;
                }
                updated_snapshot = Some(guard.snapshot.clone());
            }
        }
        if let Some(snap) = updated_snapshot {
            let compat = compat_session_from_snapshot(&snap);
            Self::emit_state_change(emit_events, snap, compat);
        }

        Ok(parsed)
    }

    /// Fetches public commercial catalog & merchant config (`GET /api/pay/api/nai/v1/commercial-config`)
    /// and caches `snapshot.commercial_config` + `snapshot.merchant` in the local NAI Account snapshot.
    pub async fn commercial_config(mode: Option<String>) -> Result<Value> {
        let account_dir = Self::account_dir();
        let endpoints = resolve_account_endpoints(&account_dir);
        Self::commercial_config_with(Self::instance(), endpoints, true, mode).await
    }

    async fn commercial_config_with(
        manager: &Mutex<SessionManager>,
        endpoints: AccountEndpoints,
        emit_events: bool,
        mode: Option<String>,
    ) -> Result<Value> {
        let path = build_public_commercial_config_path(mode.as_deref())?;
        let url = format!("{}{}", endpoints.pay_base_url, path);
        let parsed = match fetch_public_json(&url).await {
            EndpointFetchOutcome::Ok(val) => val,
            EndpointFetchOutcome::Unauthorized => {
                return Err("Commercial config endpoint rejected request".into());
            }
            EndpointFetchOutcome::Failed(err) => {
                return Err(format!("Failed to load NAI commercial config: {err}").into());
            }
        };

        let merchant_val = parsed
            .get("merchant")
            .filter(|v| v.is_object())
            .cloned();
        let mut updated_snapshot = None;
        {
            let mut guard = manager.lock();
            let cfg_opt = parsed.is_object().then(|| parsed.clone());
            if guard.snapshot.commercial_config != cfg_opt
                || (merchant_val.is_some() && guard.snapshot.merchant != merchant_val)
            {
                guard.snapshot.commercial_config = cfg_opt.clone();
                if let Some(ref m) = merchant_val {
                    guard.snapshot.merchant = Some(m.clone());
                }
                if let Some(rec) = guard.persisted.as_mut() {
                    rec.cached_snapshot.commercial_config = cfg_opt;
                    if let Some(m) = merchant_val {
                        rec.cached_snapshot.merchant = Some(m);
                    }
                }
                updated_snapshot = Some(guard.snapshot.clone());
            }
        }
        if let Some(snap) = updated_snapshot {
            let compat = compat_session_from_snapshot(&snap);
            Self::emit_state_change(emit_events, snap, compat);
        }

        Ok(parsed)
    }

    fn mark_offline(
        manager: &Mutex<SessionManager>,
        account_dir: &Path,
        emit_events: bool,
        reason: String,
    ) {
        let dpapi_path = Self::dpapi_file_for(account_dir);
        let mut guard = manager.lock();
        if let Some(rec) = guard.persisted.as_mut() {
            rec.cached_snapshot.auth_state = NaiAuthState::Offline;
            rec.cached_snapshot.last_error = Some(reason.clone());
            save_dpapi_record(&dpapi_path, rec).log_error();
        }
        guard.snapshot.auth_state = NaiAuthState::Offline;
        guard.snapshot.last_error = Some(reason);
        let snap = guard.snapshot.clone();
        let compat = compat_session_from_snapshot(&snap);
        guard.session = compat.clone();
        drop(guard);
        Self::emit_state_change(emit_events, snap, compat);
    }

    fn mark_unauthorized(manager: &Mutex<SessionManager>, account_dir: &Path, emit_events: bool) {
        let dpapi_path = Self::dpapi_file_for(account_dir);
        let mut guard = manager.lock();
        let expired = guard
            .persisted
            .as_ref()
            .is_some_and(|r| is_expires_at_past(r.expires_at.as_deref()));
        let next_state = if expired {
            NaiAuthState::Expired
        } else {
            NaiAuthState::Revoked
        };
        let msg = if expired {
            "Session expired — please sign in again".to_owned()
        } else {
            "Session revoked — please sign in again".to_owned()
        };
        if let Some(rec) = guard.persisted.as_mut() {
            rec.access_token = None;
            rec.session_id = None;
            rec.cached_snapshot.auth_state = next_state;
            rec.cached_snapshot.last_error = Some(msg.clone());
            save_dpapi_record(&dpapi_path, rec).log_error();
        }
        guard.snapshot.auth_state = next_state;
        guard.snapshot.last_error = Some(msg);
        guard.session = None;
        let snap = guard.snapshot.clone();
        drop(guard);
        Self::emit_state_change(emit_events, snap, None);
    }

    /// Returns a GET request builder without any auth headers.
    /// Use this for direct CDN/S3 asset URLs that do not accept the Bearer scheme.
    pub fn plain_get(url: &str) -> reqwest::RequestBuilder {
        HTTP_CLIENT.get(url)
    }

    /// Returns a GET request builder with `Authorization: Bearer <token>` set if a
    /// session is active. Use this for all authenticated background HTTP requests.
    pub fn authed_get(url: &str) -> reqwest::RequestBuilder {
        let mut req = HTTP_CLIENT.get(url);
        if let Ok(token) = Self::get_access_token() {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        req
    }

    /// Returns a POST request builder with `Authorization: Bearer <token>` set if a
    /// session is active.
    pub fn authed_post(url: &str) -> reqwest::RequestBuilder {
        let mut req = HTTP_CLIENT.post(url);
        if let Ok(token) = Self::get_access_token() {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        req
    }
}

async fn fetch_public_json(url: &str) -> EndpointFetchOutcome {
    let resp = match HTTP_CLIENT.get(url).send().await {
        Ok(r) => r,
        Err(err) => return EndpointFetchOutcome::Failed(format!("Network unreachable: {err}")),
    };

    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return EndpointFetchOutcome::Unauthorized;
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return EndpointFetchOutcome::Failed(format!("HTTP {status}: {body}"));
    }
    match resp.json::<Value>().await {
        Ok(val) => EndpointFetchOutcome::Ok(val),
        Err(err) => EndpointFetchOutcome::Failed(format!("Invalid JSON payload: {err}")),
    }
}

async fn fetch_authed_json(url: &str, bearer_token: &str) -> EndpointFetchOutcome {
    let resp = match HTTP_CLIENT
        .get(url)
        .header("Authorization", format!("Bearer {bearer_token}"))
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => return EndpointFetchOutcome::Failed(format!("Network unreachable: {err}")),
    };

    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return EndpointFetchOutcome::Unauthorized;
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return EndpointFetchOutcome::Failed(format!("HTTP {status}: {body}"));
    }
    match resp.json::<Value>().await {
        Ok(val) => EndpointFetchOutcome::Ok(val),
        Err(err) => EndpointFetchOutcome::Failed(format!("Invalid JSON payload: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    async fn spawn_mock_cyberpay(mode: Arc<AtomicU8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mode_now = mode.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let mut parts = first_line.split_whitespace();
                    let _method = parts.next().unwrap_or("GET");
                    let path = parts.next().unwrap_or("/");

                    let has_bearer = req.lines().any(|l| {
                        l.to_ascii_lowercase()
                            .starts_with("authorization: bearer tok_live_abc")
                    });

                    let (status_line, body) = if mode_now == 1 {
                        ("HTTP/1.1 401 Unauthorized", r#"{"error":"revoked"}"#.to_owned())
                    } else if path == "/api/pay/api/nai/v1/auth/pkce/exchange" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "tokenType": "Bearer",
                                "accessToken": "tok_live_abc",
                                "sessionId": "sid_1",
                                "expiresAt": "2099-01-01T00:00:00Z",
                                "scope": "desktop",
                                "user": {
                                    "id": "usr_1",
                                    "email": "cto@nai-haus.com",
                                    "name": "Luke"
                                }
                            })
                            .to_string(),
                        )
                    } else if !has_bearer
                        && !path.starts_with("/api/pay/api/nai/v1/merchant-disclosure")
                        && !path.starts_with("/api/pay/api/nai/v1/commercial-config")
                    {
                        ("HTTP/1.1 401 Unauthorized", r#"{"error":"unauthorized"}"#.to_owned())
                    } else if path == "/api/pay/me" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "authenticated": true,
                                "user": {
                                    "id": "usr_1",
                                    "email": "cto@nai-haus.com",
                                    "name": "Luke"
                                }
                            })
                            .to_string(),
                        )
                    } else if path == "/api/pay/me/wallet-summary" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "availableCredits": "12500000",
                                "reservedCredits": "500000",
                                "pendingPaymentCredits": "0",
                                "purchasedCredits": "13000000",
                                "promotionalCredits": "0",
                                "consumedCredits": "0",
                                "disputedCredits": "0",
                                "outstandingLiabilityCredits": "0",
                                "currency": "USD",
                                "status": "active"
                            })
                            .to_string(),
                        )
                    } else if path == "/api/pay/api/nai/v1/compute/allocations" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "allocations": [
                                    { "id": "alloc_1", "state": "running", "gpu": "H100" }
                                ]
                            })
                            .to_string(),
                        )
                    } else if path == "/api/pay/api/nai/v1/supporter/status" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "active": {
                                    "tierSlug": "founder-supporter",
                                    "status": "active",
                                    "currentPeriodEnd": "2027-06-01T00:00:00Z"
                                },
                                "walletImpact": "none"
                            })
                            .to_string(),
                        )
                    } else if path == "/api/auth/get-session" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "user": {
                                    "id": "usr_1",
                                    "email": "cto@nai-haus.com",
                                    "name": "Luke",
                                    "emailVerified": true,
                                    "image": "https://www.nai-haus.com/avatar.png"
                                }
                            })
                            .to_string(),
                        )
                    } else if path == "/api/pay/api/nai/v1/compute/tiers" {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({ "tiers": [{ "id": "h100" }] }).to_string(),
                        )
                    } else if path.starts_with("/api/pay/api/nai/v1/merchant-disclosure") {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "merchant": {
                                    "legalName": "Nanotrik s.r.o.",
                                    "ico": "12345678",
                                    "country": "CZ",
                                    "supportEmail": "support@nai-haus.com",
                                    "termsVersion": "2026-12"
                                }
                            })
                            .to_string(),
                        )
                    } else if path.starts_with("/api/pay/api/nai/v1/commercial-config") {
                        (
                            "HTTP/1.1 200 OK",
                            serde_json::json!({
                                "currency": "USD",
                                "creditsPerUsd": 1_000_000,
                                "merchant": {
                                    "legalName": "Nanotrik s.r.o.",
                                    "ico": "12345678",
                                    "country": "CZ",
                                    "supportEmail": "support@nai-haus.com",
                                    "termsVersion": "2026-12"
                                }
                            })
                            .to_string(),
                        )
                    } else if path == "/api/auth/sign-out" || path.starts_with("/api/pay/me/sessions/") {
                        ("HTTP/1.1 200 OK", r#"{"ok":true}"#.to_owned())
                    } else {
                        ("HTTP/1.1 404 Not Found", r#"{"error":"not_found"}"#.to_owned())
                    };

                    let resp = format!(
                        "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        format!("http://127.0.0.1:{}", addr.port())
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn full_pkce_dpapi_sync_proxy_offline_revoked_and_logout_lifecycle() {
        let mode = Arc::new(AtomicU8::new(0));
        let base_url = spawn_mock_cyberpay(mode.clone()).await;
        let account_dir = std::env::temp_dir().join(format!(
            "nai_session_e2e_{}_{}",
            std::process::id(),
            now_epoch_secs()
        ));
        let _ = std::fs::create_dir_all(&account_dir);
        let endpoints = AccountEndpoints {
            website_base_url: base_url.clone(),
            pay_base_url: base_url.clone(),
        };

        let mgr = Mutex::new(SessionManager::load_from_dir(&account_dir, endpoints.clone()));
        assert_eq!(mgr.lock().account_snapshot().auth_state, NaiAuthState::Anonymous);

        let login_url =
            SessionManager::prepare_login_flow(&mgr, endpoints.clone(), true, Some("signin".into()))
                .expect("prepare login");
        let parsed = url::Url::parse(&login_url).expect("url");
        let state = parsed
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.to_string())
            .expect("state param");
        assert!(login_url.contains("switch_account=1"));
        assert!(!state.is_empty());

        // Mismatched state is rejected without consuming valid session.
        assert!(
            SessionManager::handle_auth_callback_with(
                &mgr,
                &account_dir,
                false,
                "code_1".into(),
                "wrong_state".into()
            )
            .await
            .is_err()
        );

        // Re-prepare login flow after rejection consumed pending_pkce, then complete callback.
        let login_url2 =
            SessionManager::prepare_login_flow(&mgr, endpoints.clone(), false, None).unwrap();
        let state2 = url::Url::parse(&login_url2)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.to_string())
            .unwrap();

        let snap = SessionManager::handle_auth_callback_with(
            &mgr,
            &account_dir,
            false,
            "code_ok".into(),
            state2,
        )
        .await
        .expect("callback ok");

        assert_eq!(snap.auth_state, NaiAuthState::SignedIn);
        assert_eq!(snap.user.as_ref().unwrap().email, "cto@nai-haus.com");
        assert!(snap.user.as_ref().unwrap().email_verified);
        assert_eq!(snap.wallet.as_ref().unwrap().available_credits, 12_500_000);
        assert_eq!(
            snap.supporter.as_ref().unwrap().tier_slug.as_deref(),
            Some("founder-supporter")
        );
        assert_eq!(snap.active_compute_count, 1);
        assert_eq!(
            snap.merchant.as_ref().and_then(|m| m.get("legalName")).and_then(Value::as_str),
            Some("Nanotrik s.r.o.")
        );
        assert_eq!(
            snap.commercial_config
                .as_ref()
                .and_then(|c| c.get("currency"))
                .and_then(Value::as_str),
            Some("USD")
        );

        let disclosure = SessionManager::merchant_disclosure_with(
            &mgr,
            endpoints.clone(),
            false,
            Some("sandbox".into()),
        )
        .await
        .expect("merchant disclosure ok");
        assert_eq!(disclosure["merchant"]["legalName"], "Nanotrik s.r.o.");

        let commercial = SessionManager::commercial_config_with(
            &mgr,
            endpoints.clone(),
            false,
            None,
        )
        .await
        .expect("commercial config ok");
        assert_eq!(commercial["creditsPerUsd"], 1_000_000);

        // Reload from DPAPI disk file in a fresh SessionManager instance.
        let reloaded = Mutex::new(SessionManager::load_from_dir(&account_dir, endpoints.clone()));
        assert_eq!(
            reloaded.lock().account_snapshot().auth_state,
            NaiAuthState::SignedIn
        );
        assert_eq!(
            reloaded
                .lock()
                .account_snapshot()
                .wallet
                .as_ref()
                .unwrap()
                .available_credits,
            12_500_000
        );

        // Unauthenticated compute rates read MUST be rejected (anti-scraping / DDoS gate).
        let signed_out_mgr = Mutex::new(SessionManager::load_from_dir(&account_dir.join("signed_out_empty"), endpoints.clone()));
        let unauth_tiers = SessionManager::compute_api_with(
            &signed_out_mgr,
            &account_dir,
            endpoints.clone(),
            false,
            "GET".into(),
            "/api/pay/api/nai/v1/compute/tiers".into(),
            None,
        )
        .await;
        assert!(unauth_tiers.is_err(), "unauthenticated compute/tiers read must fail closed");

        // Compute API proxy uses DPAPI-unsealed bearer token in Rust RAM.
        let tiers = SessionManager::compute_api_with(
            &reloaded,
            &account_dir,
            endpoints.clone(),
            false,
            "GET".into(),
            "/api/pay/api/nai/v1/compute/tiers".into(),
            None,
        )
        .await
        .expect("tiers ok");
        assert_eq!(tiers["tiers"][0]["id"], "h100");

        // Network outage -> transitions to Offline while preserving DPAPI token + cached summary.
        let dead_endpoints = AccountEndpoints {
            website_base_url: "http://127.0.0.1:1".into(),
            pay_base_url: "http://127.0.0.1:1".into(),
        };
        let offline_snap = SessionManager::refresh_account_with(
            &reloaded,
            &account_dir,
            dead_endpoints,
            false,
        )
        .await
        .expect("offline handled");
        assert_eq!(offline_snap.auth_state, NaiAuthState::Offline);
        assert_eq!(
            offline_snap.wallet.as_ref().unwrap().available_credits,
            12_500_000
        );
        assert!(offline_snap.last_error.is_some());

        // 401 -> transitions to Revoked and clears dead token.
        mode.store(1, Ordering::SeqCst);
        let revoked_snap = SessionManager::refresh_account_with(
            &reloaded,
            &account_dir,
            endpoints.clone(),
            false,
        )
        .await
        .expect("401 handled");
        assert_eq!(revoked_snap.auth_state, NaiAuthState::Revoked);

        // Logout wipes DPAPI file and transitions to Anonymous.
        let anon_snap = SessionManager::logout_with(&reloaded, &account_dir, endpoints, false)
            .await
            .expect("logout ok");
        assert_eq!(anon_snap.auth_state, NaiAuthState::Anonymous);
        assert!(!SessionManager::dpapi_file_for(&account_dir).exists());

        let _ = std::fs::remove_dir_all(&account_dir);
    }
}
