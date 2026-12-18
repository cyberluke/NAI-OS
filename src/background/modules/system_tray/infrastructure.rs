use std::collections::HashSet;
use std::sync::{
    Once,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use seelen_core::{
    handlers::SeelenEvent,
    system_state::{SysTrayIcon, SysTrayIconId, SystrayIconAction, TrayIconInfo, TrayPinState},
};

use crate::{
    app::emit_to_webviews,
    error::Result,
    modules::system_tray::application::{SystemTrayEvent, SystemTrayManager},
    state::application::FULL_STATE,
};

/// Coalesce tray-changed broadcasts. A single app (e.g. TotalMix FX) can flip
/// its icon state every second, and broadcasting the full tray list to the dock
/// webview on EACH change staggers the bar under sustained churn (on top of the
/// dock's own render work). A burst of changes is collapsed into one emit of the
/// final state ~250 ms after the last change.
const TRAY_EMIT_DEBOUNCE: Duration = Duration::from_millis(250);
static TRAY_EMIT_PENDING: AtomicBool = AtomicBool::new(false);

fn debounced_emit_tray_changed() {
    if TRAY_EMIT_PENDING.swap(true, Ordering::AcqRel) {
        return; // a coalescing broadcast is already in flight
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(TRAY_EMIT_DEBOUNCE).await;
        // Reset before emitting: any change that lands during the emit schedules
        // a fresh broadcast instead of being dropped. The flag is cleared first so
        // a concurrent change re-arms a follow-up emit.
        TRAY_EMIT_PENDING.store(false, Ordering::Release);
        emit_to_webviews(
            SeelenEvent::SystemTrayChanged,
            SystemTrayManager::instance().icons(),
        );
    });
}

fn get_system_tray_manager() -> &'static SystemTrayManager {
    static TAURI_EVENT_REGISTRATION: Once = Once::new();
    TAURI_EVENT_REGISTRATION.call_once(|| {
        SystemTrayManager::subscribe(|_event| {
            debounced_emit_tray_changed();
        });
    });
    SystemTrayManager::instance()
}

impl crate::tauri_handlers::Handlers {
    pub fn get_system_tray_icons() -> Vec<SysTrayIcon> {
        let manager = get_system_tray_manager();
        if manager.prune_dead_icons() {
            // keep every other tray consumer in sync, not only this caller
            SystemTrayManager::send(SystemTrayEvent::Changed);
        }
        manager.icons()
    }

    pub fn send_system_tray_icon_action(
        id: SysTrayIconId,
        action: SystrayIconAction,
    ) -> Result<()> {
        get_system_tray_manager().send_action(&id, &action)?;
        Ok(())
    }

    // ── Semantic desktop integration ────────────────────────────────────────

    pub fn list_tray_icons() -> Vec<TrayIconInfo> {
        build_info_list()
    }

    pub fn list_pinned_tray_icons() -> Vec<TrayIconInfo> {
        build_info_list()
            .into_iter()
            .filter(|info| info.pinned)
            .collect()
    }

    pub fn get_tray_pin_state() -> TrayPinState {
        current_pin_state()
    }

    pub fn pin_tray_icon(logical_id: String) -> Result<()> {
        let mut pins = current_pin_state();
        if pins.order.contains(&logical_id) {
            return Ok(());
        }
        pins.order.push(logical_id);
        write_pin_state(pins.order)?;
        log::trace!("Tray pinned via semantic API");
        Ok(())
    }

    pub fn unpin_tray_icon(logical_id: String) -> Result<()> {
        let mut pins = current_pin_state();
        pins.order.retain(|k| *k != logical_id);
        write_pin_state(pins.order)?;
        log::trace!("Tray unpinned via semantic API");
        Ok(())
    }

    pub fn set_tray_pin_order(order: Vec<String>) -> Result<()> {
        let mut seen: HashSet<String> = HashSet::new();
        let dedup: Vec<String> = order
            .into_iter()
            .filter(|k| seen.insert(k.clone()))
            .collect();
        write_pin_state(dedup.clone())?;
        log::trace!("Tray pin order updated, n={}", dedup.len());
        Ok(())
    }

    pub fn send_tray_action(logical_id: String, action: SystrayIconAction) -> Result<()> {
        let info = Self::list_tray_icons().into_iter().find(|entry| {
            entry.logical_id == logical_id || entry.runtime_id.to_string() == logical_id
        });
        let Some(info) = info else {
            return Err("Icon not found".into());
        };
        get_system_tray_manager().send_action(&info.runtime_id, &action)?;
        log::trace!("Tray action forwarded: {:?} -> {}", action, info.logical_id);
        Ok(())
    }
}

fn current_pin_state() -> TrayPinState {
    TrayPinState {
        order: FULL_STATE
            .load()
            .settings
            .by_widget
            .fancy_toolbar
            .tray
            .pinned
            .clone(),
    }
}

fn write_pin_state(order: Vec<String>) -> Result<()> {
    let mut settings = FULL_STATE.load().settings.clone();
    settings.by_widget.fancy_toolbar.tray.pinned = order;
    settings.sanitize()?;
    FULL_STATE.rcu(move |state| {
        let mut next = state.cloned();
        next.settings = settings.clone();
        next
    });
    FULL_STATE.load().write_settings()?;
    crate::backups::application::on_settings_saved();
    Ok(())
}

fn make_info(icon: &SysTrayIcon, pinned: &TrayPinState) -> TrayIconInfo {
    let order = pinned
        .order
        .iter()
        .position(|k| *k == icon.logical_id)
        .map(|i| (i + 1) as u32);
    TrayIconInfo {
        logical_id: icon.logical_id.clone(),
        runtime_id: icon.stable_id.clone(),
        tooltip: icon.tooltip.clone(),
        application_display_name: icon.application_display_name.clone(),
        process_id: icon.process_id,
        process_path: icon.process_path.clone(),
        process_name: icon.process_name.clone(),
        app_user_model_id: icon.app_user_model_id.clone(),
        order,
        pinned: order.is_some(),
        online: icon.is_visible,
        icon_path: icon.icon_path.clone(),
        icon_image_hash: icon.icon_image_hash.clone(),
        is_glyph: icon.is_glyph,
        is_blinking: icon.is_blinking,
    }
}

/// Build info for every currently visible icon, respecting the persisted
/// pin order (pinned first, then any remaining visible icons in enumeration
/// order).
fn build_info_list() -> Vec<TrayIconInfo> {
    let manager = get_system_tray_manager();
    let icons = manager.icons();
    let pins = current_pin_state();

    let mut result: Vec<TrayIconInfo> = Vec::with_capacity(icons.len());
    let mut seen: HashSet<String> = HashSet::new();

    for key in &pins.order {
        if let Some(icon) = icons.iter().find(|i| &i.logical_id == key)
            && seen.insert(icon.logical_id.clone())
        {
            result.push(make_info(icon, &pins));
        }
    }

    let visible: Vec<&SysTrayIcon> = icons.iter().filter(|i| i.is_visible).collect();
    for icon in &visible {
        if seen.contains(&icon.logical_id) {
            continue;
        }
        seen.insert(icon.logical_id.clone());
        result.push(make_info(icon, &pins));
    }
    for icon in icons.iter().filter(|i| !i.is_visible) {
        if seen.contains(&icon.logical_id) {
            continue;
        }
        seen.insert(icon.logical_id.clone());
        result.push(make_info(icon, &pins));
    }
    result
}
