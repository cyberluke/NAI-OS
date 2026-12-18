#[cfg(target_os = "windows")]
pub mod apps;
#[cfg(target_os = "windows")]
pub mod clipboard;
#[cfg(target_os = "windows")]
pub mod focus_assist;
#[cfg(target_os = "windows")]
pub mod fonts;
#[cfg(target_os = "windows")]
pub mod media;
#[cfg(target_os = "windows")]
pub mod media_host;
#[cfg(target_os = "windows")]
pub mod monitors;
pub mod packages;
#[cfg(target_os = "windows")]
pub mod network;
#[cfg(target_os = "windows")]
pub mod notifications;
#[cfg(target_os = "windows")]
pub mod power;
#[cfg(target_os = "windows")]
pub mod power_optimization;
#[cfg(target_os = "windows")]
pub mod radios;
#[cfg(target_os = "windows")]
pub mod start;
#[cfg(target_os = "windows")]
pub mod system;
#[cfg(target_os = "windows")]
pub mod system_settings;
#[cfg(target_os = "windows")]
pub mod system_tray;
#[cfg(target_os = "windows")]
pub mod trash_bin;
#[cfg(target_os = "windows")]
pub mod user;
#[cfg(target_os = "windows")]
pub mod weg_core;

// `#[macro_export]` places the bus-building macros at the crate root; the
// `event_manager!`/`event_manager_reliable!` front-ends reference the shared
// `event_manager_internal!` by the `$crate::modules::...` path, so it must be
// re-exported here for that path to resolve.
pub(crate) use crate::event_manager_internal;
pub(crate) use crate::event_manager_internal_cap;

#[macro_export]
macro_rules! event_manager {
    ($name:ident, $event:ty) => {
        $crate::modules::event_manager_internal!(
            $name,
            $event,
            $crate::modules::event_manager_send_signal
        );
    };
    // Optional capacity override (default 4096). HookManager uses a larger bus:
    // native WinEvents from many concurrent Chromium/Electron windows burst far
    // past 4096 under load, and dropping them left the shell unresponsive (the
    // 42k-drops/Hr storm seen live). A deeper signal bus absorbs the bursts so
    // critical events (SystemForeground, ObjectDestroy, move/size) reach the
    // dispatcher instead of being dropped.
    ($name:ident, $event:ty, $cap:literal) => {
        $crate::modules::event_manager_internal_cap!(
            $name,
            $event,
            $crate::modules::event_manager_send_signal,
            $cap
        );
    };
}

/// Command/task event bus: every event MUST be delivered (no drop).
///
/// Use for buses that carry work items or user actions (icon-extraction task
/// queue, preview clicks). A bounded channel plus a BLOCKING send provides
/// backpressure: the producer waits for the dispatcher to drain instead of
/// dropping the command. State/refresh buses should use `event_manager!`,
/// whose `try_send`-drop is the correct degradation for latest-state signals.
#[macro_export]
macro_rules! event_manager_reliable {
    ($name:ident, $event:ty) => {
        $crate::modules::event_manager_internal!(
            $name,
            $event,
            $crate::modules::event_manager_send_reliable
        );
    };
}

/// Internal shared implementation. `$send` selects the delivery policy:
/// signal (drop on full, latest-state) or reliable (blocking backpressure).
#[macro_export]
#[doc(hidden)]
macro_rules! event_manager_internal {
    ($name:ident, $event:ty, $send:path) => {
        $crate::modules::event_manager_internal_cap!($name, $event, $send, 4096);
    };
}

// Capacity-override variant of `event_manager_internal!`. Most per-manager buses
// stay at the default 4096 (signal) or blocking (reliable); HookManager gets a
// deeper bus because native WinEvents from many concurrent Chromium/Electron
// windows burst far past 4096 under real churn, and dropping them starved the
// shell (live: 42k drops/Hr, UI unresponsive). The bus is STILL bounded — the
// override only raises the ceiling; a true infinite storm still degrades by
// dropping (latest-state wins).
#[macro_export]
#[doc(hidden)]
macro_rules! event_manager_internal_cap {
    ($name:ident, $event:ty, $send:path, $cap:literal) => {
        // P0 containment: the per-manager event bus is BOUNDED. An event storm
        // (device changes, foreground hooks, package notifications) must never
        // grow memory without limit. The delivery policy (drop vs blocking) is
        // chosen by the bus kind: signals degrade by dropping (latest-state
        // wins), commands block the producer (backpressure) so work is never
        // lost.
        static CHANNEL: std::sync::LazyLock<(
            crossbeam_channel::Sender<$event>,
            crossbeam_channel::Receiver<$event>,
        )> = std::sync::LazyLock::new(|| crossbeam_channel::bounded($cap));

        static SUBSCRIBERS: std::sync::LazyLock<
            parking_lot::RwLock<
                Vec<(
                    String,
                    std::sync::Arc<dyn Fn($event) + Sync + Send + 'static>,
                    u32,
                )>,
            >,
        > = std::sync::LazyLock::new(|| parking_lot::RwLock::new(Vec::new()));

        static THREAD_INIT: std::sync::Once = std::sync::Once::new();

        #[allow(dead_code)]
        impl $name {
            fn _init_thread() {
                THREAD_INIT.call_once(|| {
                    let rx = CHANNEL.1.clone();
                    std::thread::spawn(move || {
                        for event in rx {
                            // Snapshot Arc callbacks and drop the RwLock read guard
                            // BEFORE invoking any subscriber so callbacks that
                            // acquire LazyLocks or call subscribe/priority/unsubscribe
                            // cannot deadlock against writers on SUBSCRIBERS.
                            let callbacks: Vec<
                                std::sync::Arc<dyn Fn($event) + Sync + Send + 'static>,
                            > = SUBSCRIBERS
                                .read()
                                .iter()
                                .map(|(_id, callback, _)| std::sync::Arc::clone(callback))
                                .collect();
                            for callback in callbacks {
                                callback(event.clone());
                            }
                        }
                    });
                });
            }

            pub fn event_tx() -> crossbeam_channel::Sender<$event> {
                Self::_init_thread();
                CHANNEL.0.clone()
            }

            pub fn send(event: $event) {
                Self::_init_thread();
                $send(&CHANNEL.0, event, stringify!($name));
            }

            pub fn subscribe<F>(callback: F) -> String
            where
                F: Fn($event) + Sync + Send + 'static,
            {
                Self::subscribe_with_priority(callback, 0)
            }

            pub fn subscribe_with_priority<F>(callback: F, priority: u32) -> String
            where
                F: Fn($event) + Sync + Send + 'static,
            {
                let id = uuid::Uuid::new_v4().to_string();
                let mut subscribers = SUBSCRIBERS.write();
                subscribers.push((id.clone(), std::sync::Arc::new(callback), priority));
                if priority != 0 {
                    subscribers.sort_by(|a, b| b.2.cmp(&a.2));
                }
                id
            }

            pub fn set_event_handler_priority(id: &str, priority: u32) {
                let mut subscribers = SUBSCRIBERS.write();
                for s in subscribers.iter_mut() {
                    if s.0 == id {
                        s.2 = priority;
                        break;
                    }
                }
                // Higher priority subscribers will be called first
                subscribers.sort_by(|a, b| b.2.cmp(&a.2));
            }

            pub fn unsubscribe(id: &str) {
                let mut subscribers = SUBSCRIBERS.write();
                subscribers.retain(|(i, _, _)| i != id);
            }
        }
    };
}

/// Signal delivery policy: drop the event when the bounded bus is full. Valid
/// for latest-state signals (refresh ticks, capability changes) — the next
/// event or an explicit refresh supersedes the dropped one.
#[doc(hidden)]
pub fn event_manager_send_signal<T>(tx: &crossbeam_channel::Sender<T>, event: T, name: &str) {
    match tx.try_send(event) {
        Ok(()) => {}
        Err(crossbeam_channel::TrySendError::Full(_)) => {
            log::warn!(
                "{name}: event bus full, dropping event (storm degraded, latest-state wins)"
            );
        }
        Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
            log::error!("{name}: failed to send event: channel disconnected");
        }
    }
}

/// Reliable delivery policy: block the producer until the dispatcher drains
/// (backpressure). Used for command/task buses where dropping would lose work
/// (icon extraction tasks, user clicks). The bus is bounded, so memory stays
/// capped — the producer waits instead of the queue growing.
#[doc(hidden)]
pub fn event_manager_send_reliable<T>(tx: &crossbeam_channel::Sender<T>, event: T, name: &str) {
    if let Err(e) = tx.send(event) {
        log::error!("{name}: failed to send event: channel disconnected ({e})");
    }
}
