#[cfg(nai_feature_telemetry)]
use std::{sync::atomic::Ordering, time::Duration};

#[cfg(nai_feature_telemetry)]
use crate::get_tokio_handle;

#[cfg(nai_feature_telemetry)]
use serde::Serialize;
#[cfg(nai_feature_telemetry)]
use uuid::Uuid;
#[cfg(nai_feature_telemetry)]
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_ALL_ACCESS, KEY_READ},
};

#[cfg(nai_feature_telemetry)]
const REGISTRY_SUBKEY: &str = "Software\\NAI OS\\Analytics";
#[cfg(nai_feature_telemetry)]
const INSTALL_ID_VALUE: &str = "InstallId";

/// Telemetry is compiled out unless the `NAI_FEATURE_TELEMETRY` build flag is
/// set (default OFF). Even when compiled in, events are only sent after the
/// user explicitly opts in via the privacy toggle (`NaiPrefs.telemetry_opt_in`,
/// default OFF). This keeps the default build and default install private.
#[cfg(nai_feature_telemetry)]
const TELEMETRY_ENDPOINT: &str = {
    #[cfg(dev)]
    {
        "https://www.nai-haus.com/events"
    }
    #[cfg(not(dev))]
    {
        "https://www.nai-haus.com/events"
    }
};

/// Mirrors `TelemetryEventContext` from the sl-telemetry server.
/// Uses `tag = "eventName"` and `rename_all = "camelCase"` to match the server's serde config.
#[cfg(nai_feature_telemetry)]
#[derive(Debug, Serialize)]
#[serde(rename_all_fields = "camelCase", tag = "eventName")]
pub enum TelemetryEvent {
    NaiUsage {
        install_id: uuid::Uuid,
        os_version: String,
        app_version: String,
    },
}

/// Returns the persisted install ID from the registry, creating it if absent.
///
/// Stored at `HKCU\Software\NAI OS\Analytics` → `InstallId` (REG_SZ).
/// This key is NOT declared in the MSIX package manifest, so it survives
/// across reinstalls and package updates.
#[cfg(nai_feature_telemetry)]
fn get_or_create_install_id() -> crate::error::Result<Uuid> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);

    if let Ok(key) = hkcu.open_subkey_with_flags(REGISTRY_SUBKEY, KEY_READ)
        && let Ok(id_str) = key.get_value::<String, _>(INSTALL_ID_VALUE)
        && let Ok(id) = Uuid::parse_str(&id_str)
    {
        return Ok(id);
    }

    let new_id = Uuid::new_v4();
    let (key, _) = hkcu.create_subkey_with_flags(REGISTRY_SUBKEY, KEY_ALL_ACCESS)?;
    key.set_value(INSTALL_ID_VALUE, &new_id.to_string())?;
    log::debug!("Telemetry: generated new install_id {new_id}");
    Ok(new_id)
}

#[cfg(nai_feature_telemetry)]
fn os_version_string() -> String {
    let info = os_info::get();
    format!("{} {}", info.os_type(), info.version())
}

#[cfg(nai_feature_telemetry)]
async fn send_event(install_id: Uuid) {
    let event = TelemetryEvent::NaiUsage {
        install_id,
        os_version: os_version_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
    };

    let body = match serde_json::to_string(&event) {
        Ok(b) => b,
        Err(err) => {
            log::debug!("Telemetry: failed to serialize event: {err:?}");
            return;
        }
    };

    let client = reqwest::Client::new();
    match client
        .post(TELEMETRY_ENDPOINT)
        .header("Content-Type", "application/json")
        .body(body)
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            log::debug!("Telemetry: event sent (status {})", resp.status());
        }
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            log::debug!("Telemetry: server responded with {status}: {body}");
        }
        Err(err) => {
            log::debug!("Telemetry: request failed: {err:?}");
        }
    }
}

/// Spawns a background task that sends a `NaiUsage` telemetry event
/// immediately on startup and then every 10 minutes.
///
/// Telemetry is disabled unless the `nai_feature_telemetry` build flag is set
/// AND the user has enabled the privacy toggle (`telemetry_opt_in`). Both gate
/// conditions are checked at startup; the default build/install never sends.
pub fn start_telemetry() {
    #[cfg(nai_feature_telemetry)]
    {
        log::debug!("Telemetry: disabled (opt-in telemetry removed from OSS build)");
        return;
    }

    #[cfg(not(nai_feature_telemetry))]
    {
        log::debug!("Telemetry: disabled (NAI_FEATURE_TELEMETRY not set)");
    }
}
