use std::sync::{
    LazyLock,
    atomic::{AtomicBool, Ordering},
};

use seelen_core::{
    resource::WidgetId,
    state::{WidgetLoader, WidgetStatus},
};

use crate::{
    error::{Result, ResultLogExt},
    modules::monitors::MonitorManager,
    resources::RESOURCES,
    state::application::FULL_STATE,
    utils::lock_free::SyncHashMap,
    widgets::{WidgetWebviewLabel, loader::WidgetDeployment},
};

pub static WIDGET_MANAGER: LazyLock<WidgetManager> = LazyLock::new(WidgetManager::create);
pub static GAME_MODE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Webview creation is deferred until the Tauri event loop is actually pumping.
/// `SeelenUI::start()` runs inside `setup()` (before `app.run`), and the widget
/// webviews are created on a background thread dispatched through the event loop
/// (`RuntimeOrDispatch::Dispatch`). When those creations land before the loop
/// starts processing them, WebView2 fails with HRESULT 0x80070490 ("Element not
/// found") → `RawHandleError(Unavailable)` and every first-touch widget crashes on
/// creation — while the service has already hidden the native taskbar, leaving the
/// desktop with no taskbar at all. Cleared once `RunEvent::Ready` fires so the very
/// first webview creation happens after the loop is ready.
pub static EVENT_LOOP_READY: AtomicBool = AtomicBool::new(false);

pub struct WidgetManager {
    /// group of widgets instances by widget resource id
    pub deployments: SyncHashMap<WidgetId, WidgetDeployment>,
}

impl WidgetManager {
    fn create() -> Self {
        let sub_id = MonitorManager::subscribe(|_event| {
            WIDGET_MANAGER.reconcile().log_error();
        });
        MonitorManager::set_event_handler_priority(&sub_id, 1);
        Self {
            deployments: SyncHashMap::new(),
        }
    }

    pub fn is_ready(&self, label: &WidgetWebviewLabel) -> bool {
        self.deployments
            .get(&label.widget_id, |deploy| {
                deploy.pods.any(|(key, pod)| key == label && pod.is_ready())
            })
            .unwrap_or(false)
    }

    /// True when the given widget has at least one `Ready` pod.
    ///
    /// The startup taskbar hand-over uses this for `WidgetId::known_weg()`: the
    /// native taskbar must stay visible until the NAI OS dock can actually
    /// replace it. A dock that never mounts keeps the native taskbar, so the
    /// desktop is never left without one.
    pub fn is_widget_ready(&self, widget_id: &WidgetId) -> bool {
        self.deployments
            .get(widget_id, |deploy| {
                deploy.pods.any(|(_, pod)| pod.is_ready())
            })
            .unwrap_or(false)
    }

    /// True when at least one widget pod has reached `Ready`.
    ///
    /// Served to the service watchdog (`AppMessage::HealthQuery`): a shell whose
    /// IPC pipe is up while every widget webview failed to create (boot-time
    /// WebView2 failure, native taskbar already hidden) reports `false`, letting
    /// the service restore the taskbar and restart the app instead of leaving a
    /// taskbar-less zombie running forever.
    pub fn has_any_ready(&self) -> bool {
        let mut any_ready = false;
        self.deployments.for_each(|(_, deploy)| {
            if deploy.pods.any(|(_, pod)| pod.is_ready()) {
                any_ready = true;
            }
        });
        any_ready
    }

    pub fn set_status(&self, label: &WidgetWebviewLabel, status: WidgetStatus) {
        self.deployments.get(&label.widget_id, |deploy| {
            deploy.pods.get(label, |instance| {
                instance.set_status(status);
            });
        });
    }

    pub fn restart_widgets(&self, widget_ids: &[WidgetId]) {
        let mut targets = Vec::new();
        for id in widget_ids {
            self.deployments.get(id, |deployment| {
                targets.extend(deployment.collect_restart_targets());
            });
        }
        // All deployment & pod bucket locks are dropped before native WebView ops.
        for (label, handle, is_popup, pod_id) in targets {
            super::loader::WidgetPod::finish_restart_target(&label, handle, is_popup, pod_id);
        }
    }

    pub fn restart_all_running_pods(&self) {
        let mut targets = Vec::new();
        self.deployments.for_each(|(_, deployment)| {
            targets.extend(deployment.collect_restart_targets());
        });
        // All deployment & pod bucket locks are dropped before native WebView ops.
        for (label, handle, is_popup, pod_id) in targets {
            super::loader::WidgetPod::finish_restart_target(&label, handle, is_popup, pod_id);
        }
    }

    pub fn suspend_all(&self) {
        GAME_MODE_ACTIVE.store(true, Ordering::Release);
        self.deployments.for_each(|(_, deploy)| {
            deploy.pods.clear();
        });
    }

    pub fn resume_all(&self) -> Result<()> {
        GAME_MODE_ACTIVE.store(false, Ordering::Release);
        self.reconcile()
    }

    pub fn reconcile(&self) -> Result<()> {
        // remove deleted resources
        self.deployments
            .retain(|(key, _)| RESOURCES.widgets.contains_sync(key));

        let mut filtered = Vec::new();
        RESOURCES.widgets.iter_sync(|k, w| {
            if w.loader != WidgetLoader::Legacy {
                filtered.push((k.clone(), w.clone()));
            }
            true
        });

        let state = FULL_STATE.load();
        for (id, widget) in filtered {
            if !state.is_widget_enabled(&id) {
                self.deployments.remove(&id);
                continue;
            }

            if !self.deployments.contains_key(&id) {
                self.deployments
                    .upsert(id.clone(), WidgetDeployment::new(widget));
            }
        }

        // lazy creation of webviews to reduce startup time
        std::thread::spawn(|| {
            fn is_prewarmed_lazy(id: &WidgetId) -> bool {
                matches!(id.as_str(), "@seelen/weg-preview" | "@seelen/tooltip")
            }

            fn reconcile(deployment: &WidgetDeployment) {
                deployment.reconcile();
                // Defer the very first webview creation until the Tauri event loop
                // is pumping (RunEvent::Ready). During setup the webviews are
                // dispatched through a loop that isn't running yet, so WebView2
                // fails each one with 0x80070490 and the dock/toolbar never appear
                // while the native taskbar is already hidden.
                if EVENT_LOOP_READY.load(Ordering::Acquire)
                    && (!deployment.definition.lazy
                        || is_prewarmed_lazy(&deployment.definition.id))
                    && !GAME_MODE_ACTIVE.load(Ordering::Acquire)
                {
                    deployment.start_all_webviews();
                }
            }

            // More visual widgets load first.
            let priority = [
                WidgetId::known_wall(),
                WidgetId::known_toolbar(),
                WidgetId::known_weg(),
            ];
            for id in priority.iter() {
                WIDGET_MANAGER.deployments.get(id, |deployment| {
                    reconcile(deployment);
                });
            }

            // All other eager widgets first, then pre-warmed lazy dock popups
            // (`@seelen/weg-preview`, `@seelen/tooltip`) last so they never compete
            // with the initial dock/toolbar paint yet are warm before first hover.
            const SECONDARY_MOUNT_GAP: std::time::Duration =
                std::time::Duration::from_millis(140);
            let secondary: Vec<WidgetId> = WIDGET_MANAGER
                .deployments
                .key_snapshot()
                .into_iter()
                .filter(|id| !priority.contains(id) && !is_prewarmed_lazy(id))
                .collect();
            for id in secondary {
                WIDGET_MANAGER.deployments.get(&id, |deployment| {
                    reconcile(deployment);
                });
                std::thread::sleep(SECONDARY_MOUNT_GAP);
            }

            for id in [
                WidgetId::from("@seelen/weg-preview"),
                WidgetId::from("@seelen/tooltip"),
            ] {
                WIDGET_MANAGER.deployments.get(&id, |deployment| {
                    reconcile(deployment);
                });
                std::thread::sleep(SECONDARY_MOUNT_GAP);
            }
        });

        Ok(())
    }

    /// Create the webviews that were deferred because the Tauri event loop was not
    /// yet pumping when `reconcile()` first ran. Invoked once the loop is ready
    /// (`RunEvent::Ready`), in the same visual-priority order as the deferred path
    /// so the shell chrome (wallpaper, toolbar, dock) appears first.
    pub fn start_all(&self) {
        EVENT_LOOP_READY.store(true, Ordering::Release);
        std::thread::spawn(|| {
            fn start(deployment: &WidgetDeployment) {
                if !deployment.definition.lazy && !GAME_MODE_ACTIVE.load(Ordering::Acquire) {
                    deployment.start_all_webviews();
                }
            }

            let priority = [
                WidgetId::known_wall(),
                WidgetId::known_toolbar(),
                WidgetId::known_weg(),
            ];
            for id in priority.iter() {
                WIDGET_MANAGER.deployments.get(id, |deployment| {
                    start(deployment);
                });
            }

            for id in WIDGET_MANAGER.deployments.key_snapshot() {
                if priority.contains(&id) {
                    continue;
                }
                WIDGET_MANAGER.deployments.get(&id, |deployment| {
                    start(deployment);
                });
            }

            // Pre-warm lazy dock popups/tooltips after the shell chrome is up so
            // hovering or clicking the dock never blocks the UI thread on a cold
            // WebView2 creation (`builder.build()`). They remain `lazy: true`,
            // so `Widget.self.ready()` keeps them hidden until triggered.
            let prewarm_lazy = [
                WidgetId::from("@seelen/weg-preview"),
                WidgetId::from("@seelen/tooltip"),
            ];
            for id in prewarm_lazy.iter() {
                if GAME_MODE_ACTIVE.load(Ordering::Acquire) {
                    break;
                }
                WIDGET_MANAGER.deployments.get(id, |deployment| {
                    deployment.start_all_webviews();
                });
            }
        });
    }
}
