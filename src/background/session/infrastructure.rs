use std::sync::Once;

use parking_lot::Mutex;
use seelen_core::{
    handlers::SeelenEvent,
    system_state::{NaiAccountSnapshot, SeelenSession},
};
use serde_json::Value;

use crate::{app::emit_to_webviews, error::Result, state::application::FULL_STATE};

use super::application::{SessionManager, SessionManagerEvent};

fn redact_email(email: &str) -> String {
    let domain = email.split('@').nth(1).unwrap_or("www.nai-haus.com");
    format!("***@{domain}")
}

fn maybe_redact_session(session: Option<SeelenSession>) -> Option<SeelenSession> {
    if FULL_STATE.load().settings.streaming_mode {
        session.map(|mut s| {
            if !s.email.is_empty() {
                s.email = redact_email(&s.email);
            }
            s
        })
    } else {
        session
    }
}

pub(crate) fn maybe_redact_account_snapshot(
    mut snapshot: NaiAccountSnapshot,
) -> NaiAccountSnapshot {
    if FULL_STATE.load().settings.streaming_mode {
        if let Some(user) = snapshot.user.as_mut() {
            if !user.email.is_empty() {
                user.email = redact_email(&user.email);
            }
        }
    }
    snapshot
}

fn get_session_manager() -> &'static Mutex<SessionManager> {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        SessionManager::subscribe(|event| match event {
            SessionManagerEvent::Changed(session) => {
                emit_to_webviews(SeelenEvent::SeelenSessionChanged, maybe_redact_session(session));
            }
            SessionManagerEvent::AccountChanged(snapshot) => {
                emit_to_webviews(
                    SeelenEvent::NaiAccountChanged,
                    maybe_redact_account_snapshot(snapshot),
                );
            }
        });
    });
    SessionManager::instance()
}

pub fn ensure_session_events_registered() {
    let _ = get_session_manager();
}

pub fn reemit_session() {
    let (session, snapshot) = {
        let guard = get_session_manager().lock();
        (guard.session(), guard.account_snapshot())
    };
    emit_to_webviews(
        SeelenEvent::SeelenSessionChanged,
        maybe_redact_session(session),
    );
    emit_to_webviews(
        SeelenEvent::NaiAccountChanged,
        maybe_redact_account_snapshot(snapshot),
    );
}

impl crate::tauri_handlers::Handlers {
    pub fn get_seelen_session() -> Option<SeelenSession> {
        let session = get_session_manager().lock().session();
        maybe_redact_session(session)
    }

    pub fn seelen_login() -> Result<()> {
        let _ = get_session_manager();
        SessionManager::login()
    }

    pub async fn seelen_logout() -> Result<()> {
        let _ = get_session_manager();
        let _ = SessionManager::logout().await?;
        Ok(())
    }

    pub fn nai_account_snapshot() -> NaiAccountSnapshot {
        let snapshot = get_session_manager().lock().account_snapshot();
        maybe_redact_account_snapshot(snapshot)
    }

    pub fn nai_account_login(
        switch_account: Option<bool>,
        mode: Option<String>,
    ) -> Result<()> {
        let _ = get_session_manager();
        SessionManager::login_with_options(switch_account.unwrap_or(false), mode)
    }

    pub async fn nai_account_logout() -> Result<NaiAccountSnapshot> {
        let _ = get_session_manager();
        let snapshot = SessionManager::logout().await?;
        Ok(maybe_redact_account_snapshot(snapshot))
    }

    pub async fn nai_account_refresh() -> Result<NaiAccountSnapshot> {
        let _ = get_session_manager();
        let snapshot = SessionManager::refresh_account().await?;
        Ok(maybe_redact_account_snapshot(snapshot))
    }

    pub fn nai_account_open_url(path: String) -> Result<()> {
        let _ = get_session_manager();
        SessionManager::open_url(path)
    }

    pub async fn nai_compute_api(
        method: String,
        path: String,
        body: Option<Value>,
    ) -> Result<Value> {
        let _ = get_session_manager();
        SessionManager::compute_api(method, path, body).await
    }

    pub async fn nai_merchant_disclosure(mode: Option<String>) -> Result<Value> {
        let _ = get_session_manager();
        SessionManager::merchant_disclosure(mode).await
    }

    pub async fn nai_commercial_config(mode: Option<String>) -> Result<Value> {
        let _ = get_session_manager();
        SessionManager::commercial_config(mode).await
    }
}
