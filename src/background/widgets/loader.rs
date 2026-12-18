use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use seelen_core::state::{Widget, WidgetInstanceMode, WidgetPreset, WidgetStatus};
use tauri::{Emitter, Listener, Manager};
use uuid::Uuid;

use crate::{
    app::get_app_handle,
    boot,
    error::ResultLogExt,
    get_tokio_handle,
    modules::monitors::MonitorManager,
    resources::RESOURCES,
    state::application::FULL_STATE,
    utils::lock_free::SyncHashMap,
    widgets::{
        WidgetWebviewLabel,
        manager::{GAME_MODE_ACTIVE, WIDGET_MANAGER},
        notify_widget_statuses_change,
        webview::{self, WidgetWebview},
    },
    windows_api::event_window::IS_INTERACTIVE_SESSION,
};

pub enum PodSource {
    Static,
    Runtime,
}

const LIVENESS_PROVE_INTERVAL: Duration = Duration::from_secs(8);
// Settings/wallpaper pages can take several seconds to hydrate at 4K while
// the machine is under load; a 3s timeout caused a remount storm that ended in
// a whole-app hang. 8s gives the renderer room to answer before declaring it dead.
const LIVENESS_PROVE_WAIT_TIMEOUT: Duration = Duration::from_secs(8);
const LIVENESS_PROVE_MAX_RETRIES: u8 = 5;
// Grace period after session resume or soft_restart to let the webview finish reloading.
const LIVENESS_RELOAD_GRACE_PERIOD: Duration = Duration::from_secs(10);
/// After the watchdog gives up (mount or liveness), wait this long before
/// attempting the widget again. A temporarily unresponsive app (capture
/// storm, heavy load, IPC stall) can then self-heal instead of leaving the
/// widget dead until the next app restart.
const WATCHDOG_RETRY_COOLDOWN: Duration = Duration::from_secs(30);
// Widgets sit occluded/background almost all the time, so the OS never signals real
// memory pressure to their renderer and the JS heap balloons unchecked. Simulating it
// periodically forces WebView2 to actually release freed pages back to the OS.
const MEMORY_PRESSURE_INTERVAL: Duration = Duration::from_secs(30);
/// WebView2 can fail a window creation with 0x8007139F ("group or resource is
/// not in the correct state") when a browser process from another environment
/// (the startup probe, a previous widget configuration, a reload) is still
/// settling on the same user-data folder. The failure is transient: once the
/// stale browser process exits, the exact same creation succeeds. Retry a few
/// times with a short delay instead of leaving the widget dead on first error.
const CREATION_MAX_RETRIES: u8 = 3;
const CREATION_RETRY_DELAY: Duration = Duration::from_millis(2000);
/// A Tauri `WebviewWindowBuilder::build()` is not atomic: if the native window
/// is created but the WebView2 controller initialization then fails, Tauri
/// still registers the window/webview label in its manager. Any later retry with
/// the *same* label then fails permanently with `WebviewLabelAlreadyExists` /
/// `WindowLabelAlreadyExists`, so the pod can never recover. Before retrying we
/// must destroy (or close) the leftover native window to free its label and wait
/// for the event loop to actually release it.
const CREATION_CLEANUP_POLL: Duration = Duration::from_millis(25);
const CREATION_CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);
/// After the bounded creation retries are exhausted, wait this long before
/// attempting the widget once more. Unlike the transient 0x8007139F / 0x80070490
/// conditions the short-delay retries target, a slow WebView2 settle or a cold
/// environment can take longer; stopping after 3 fast attempts left the dock
/// permanently dead until an app restart. A cooldown keeps the widget self-healing
/// instead, matching the watchdog's approach.
const CREATION_GIVE_UP_COOLDOWN: Duration = Duration::from_secs(30);

pub struct WidgetDeployment {
    pub definition: Arc<Widget>,
    pub pods: SyncHashMap<WidgetWebviewLabel, WidgetPod>,
}

impl WidgetDeployment {
    pub fn new(definition: Arc<Widget>) -> Self {
        log::trace!("Registering widget: {}", definition.id);
        Self {
            definition,
            pods: SyncHashMap::new(),
        }
    }

    /// Snapshot restart handles for every running pod in this deployment
    /// without performing any native WebView operations while map guards are held.
    pub(crate) fn collect_restart_targets(
        &self,
    ) -> Vec<(WidgetWebviewLabel, tauri::WebviewWindow, bool, u64)> {
        let mut targets = Vec::new();
        self.pods.for_each(|(_, pod)| {
            if let Some((handle, is_popup, pod_id)) = pod.prepare_restart() {
                targets.push((pod.label.clone(), handle, is_popup, pod_id));
            }
        });
        targets
    }

    /// Will revaluate all widget instances and remove or add them based on current user settings
    pub fn reconcile(&self) {
        match self.definition.instances {
            WidgetInstanceMode::Single => {
                if self.pods.is_empty() {
                    let label = WidgetWebviewLabel::new(&self.definition.id, None, None);
                    let instance = WidgetPod::create(label, None, PodSource::Static);
                    self.pods.upsert(instance.label.clone(), instance);
                }
            }
            WidgetInstanceMode::Multiple => {
                let nil_id = Uuid::nil();
                if !self.definition.lazy && self.pods.is_empty() {
                    let label = WidgetWebviewLabel::new(&self.definition.id, None, Some(&nil_id));
                    let instance = WidgetPod::create(label, None, PodSource::Static);
                    self.pods.upsert(instance.label.clone(), instance);
                }

                let replicas_ids = FULL_STATE
                    .load()
                    .get_widget_instances_ids(&self.definition.id);

                // Remove deleted static instances; runtime pods are never evicted by reconcile.
                self.pods.retain(|(label, pod)| {
                    if matches!(pod.source, PodSource::Runtime) {
                        return true;
                    }
                    let instance_id = label.instance_id.expect("Missing instance id");
                    instance_id == nil_id || replicas_ids.contains(&instance_id)
                });

                // Add new instances
                for replica_id in replicas_ids {
                    if !self
                        .pods
                        .any(|(label, _)| label.instance_id == Some(replica_id))
                    {
                        let label =
                            WidgetWebviewLabel::new(&self.definition.id, None, Some(&replica_id));
                        let instance = WidgetPod::create(label, None, PodSource::Static);
                        self.pods.upsert(instance.label.clone(), instance);
                    }
                }
            }
            WidgetInstanceMode::ReplicaByMonitor => {
                let configs = FULL_STATE.load();
                let connected_ids = MonitorManager::instance().get_cached_ids();

                // Remove disabled or disconnected instances
                self.pods.retain(|(label, _)| {
                    let monitor_id = label.monitor_id.as_ref().expect("Missing monitor id");
                    connected_ids.contains(monitor_id)
                        && configs.is_widget_enable_on_monitor(&self.definition.id, monitor_id)
                });

                // Add new/enabled instances
                for monitor_id in connected_ids {
                    if self
                        .pods
                        .any(|(label, _)| label.monitor_id.as_ref() == Some(&monitor_id))
                    {
                        continue;
                    }

                    if !configs.is_widget_enable_on_monitor(&self.definition.id, &monitor_id) {
                        continue;
                    }

                    let label =
                        WidgetWebviewLabel::new(&self.definition.id, Some(&monitor_id), None);
                    let instance = WidgetPod::create(label, None, PodSource::Static);
                    self.pods.upsert(instance.label.clone(), instance);
                }
            }
        }
    }

    pub fn start_all_webviews(&self) {
        self.pods.for_each(|(_k, pod)| {
            pod.run(&self.definition);
        });
    }

    pub fn start_webview(&self, label: &WidgetWebviewLabel) {
        self.pods.get(label, |pod| {
            pod.run(&self.definition);
        });
    }

    pub fn create_runtime_instance(&self, instance_id: &Uuid, owner_hwnd: Option<isize>) {
        let label = WidgetWebviewLabel::new(&self.definition.id, None, Some(instance_id));
        let instance = WidgetPod::create(label, owner_hwnd, PodSource::Runtime);
        self.pods.upsert(instance.label.clone(), instance);
    }

    #[allow(dead_code)]
    pub fn kill_pod(&self, label: &WidgetWebviewLabel) {
        self.pods.remove(label);
    }

    /// Remove the pod for `label` only if it is still the exact instance
    /// (`pod_id`) whose native window fired `WindowEvent::Destroyed`.
    ///
    /// Without this generation guard, a monitor hotplug (`ViewRemoved` ->
    /// `ViewAdded`) drops old Pod A (queuing `DestroyWindow`), then creates new
    /// Pod B under the same `(widget_id, monitor_id)` key before Pod A's
    /// asynchronous `Destroyed` callback runs. Unconditionally calling
    /// `kill_pod(&label)` then destroys Pod B, whose `Drop` queues another
    /// `Destroyed` event, trapping the widget in an infinite
    /// `Creating -> Mounting -> dropped` storm.
    pub fn kill_pod_if_matches(&self, label: &WidgetWebviewLabel, pod_id: u64) -> bool {
        self.pods
            .remove_if(label, |pod| pod.pod_id == pod_id)
            .is_some()
    }
}

/// Generation + nonce ping/pong payloads. Anonymous pings are not accepted:
/// a pong only counts when both the renderer generation and the nonce match
/// the outstanding request, so stale answers from a previous generation can
/// never mask (or fake) liveness of the current one.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct LivenessPing {
    generation: u64,
    nonce: u64,
    /// monotonic microseconds from process t0
    sent_at: u64,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct LivenessPong {
    generation: u64,
    nonce: u64,
}

static NEXT_POD_ID: AtomicU64 = AtomicU64::new(1);

pub struct WidgetPod {
    pub pod_id: u64,
    pub label: WidgetWebviewLabel,
    pub source: PodSource,

    window: Option<WidgetWebview>,
    /// The ACTUAL Tauri window label this pod was created with. Usually equal to
    /// `label.raw`; after a zombie label collision it is a unique parseable
    /// retry label. Every routing path (triggers, dismissal, liveness) must use
    /// this, never the canonical key, or a recovered widget is unreachable.
    native_label: Option<String>,
    _status: WidgetStatus,
    owner_hwnd: Option<isize>,
    preset: WidgetPreset,

    live: Arc<tokio::sync::Notify>,
    /// renderer generation: incremented on every soft restart
    generation: Arc<AtomicU64>,
    /// the ping currently awaiting a pong: (nonce, sent instant)
    outstanding: Arc<std::sync::Mutex<Option<(u64, std::time::Instant)>>>,
    liveness_prove_handle: Option<tokio::task::JoinHandle<()>>,
    memory_pressure_handle: Option<tokio::task::JoinHandle<()>>,
    retries: Arc<AtomicU8>,
    /// Bounded counter for native-window creation retries (0x8007139F is transient).
    creation_retries: Arc<AtomicU8>,
}

impl WidgetPod {
    fn create(label: WidgetWebviewLabel, owner_hwnd: Option<isize>, source: PodSource) -> Self {
        let preset = RESOURCES
            .widgets
            .read_sync(&label.widget_id, |_, w| w.preset)
            .unwrap_or(WidgetPreset::None);
        Self {
            pod_id: NEXT_POD_ID.fetch_add(1, Ordering::Relaxed),
            label,
            source,
            window: None,
            native_label: None,
            _status: WidgetStatus::Pending,
            owner_hwnd,
            preset,
            live: Arc::new(tokio::sync::Notify::new()),
            generation: Arc::new(AtomicU64::new(1)),
            outstanding: Arc::new(std::sync::Mutex::new(None)),
            liveness_prove_handle: None,
            memory_pressure_handle: None,
            retries: Arc::new(AtomicU8::new(0)),
            creation_retries: Arc::new(AtomicU8::new(0)),
        }
    }

    pub fn status(&self) -> &WidgetStatus {
        &self._status
    }

    pub fn hwnd(&self) -> Option<isize> {
        self.window.as_ref()?.0.hwnd().ok().map(|h| h.0 as isize)
    }

    /// The label the native window is registered under (retry label after a
    /// zombie collision, canonical label otherwise).
    pub fn native_raw_label(&self) -> String {
        self.native_label
            .clone()
            .unwrap_or_else(|| self.label.raw.clone())
    }

    pub fn set_status(&mut self, status: WidgetStatus) {
        log::trace!(target: &self.label.decoded, "status changed to: {status:?}");
        self._status = status;
        notify_widget_statuses_change();
    }

    /// Destroys any leftover native window Tauri still holds registered under a
    /// widget label after a failed `WebviewWindowBuilder::build()`. Tauri's build
    /// is not atomic: a WebView2 controller creation failure leaves the window
    /// (and/or webview) label registered in its manager, so a retry with the same
    /// label fails with `WebviewLabelAlreadyExists`/`WindowLabelAlreadyExists`
    /// forever. `destroy()` posts the close to the event loop, so the label is only
    /// freed a short, bounded moment later — we wait for it to actually disappear
    /// so the subsequent create cannot collide on a not-yet-released label.
    fn release_stale_window(label: &WidgetWebviewLabel, raw: &str) {
        let app = get_app_handle();

        // A failed `WebviewWindowBuilder::build()` can register the WINDOW in
        // Tauri's WindowManager while the WebView2 controller init fails
        // (0x8007139F) — leaving NO webview and NO webview-window. In that
        // state `get_webview_window` and `get_webview` both return None, so the
        // cleanup below would skip it entirely and every retry collides with
        // `WindowLabelAlreadyExists` forever (observed live: @seelen/system-tray,
        // @seelen/tooltip and @seelen settings wedged on every 30s retry after a
        // single transient 0x8007139F). Destroy/close the orphaned Window too.
        if let Some(window) = app.get_window(raw) {
            log::warn!("Cleaning up stale native window for {label} left over from a failed creation.");
            if window.destroy().is_err() && app.get_window(raw).is_some() {
                window.close().log_error();
            }
        }

        if let Some(window) = app.get_webview_window(raw) {
            log::warn!(
                "Cleaning up stale webview-window for {label} left over from a failed creation."
            );
            // `destroy` can be rejected while the window is in a bad state; a
            // close is the next best way to free the label.
            if window.destroy().is_err()
                && let Some(window) = app.get_webview_window(raw)
            {
                window.close().log_error();
            }
        }

        // A failed `WebviewWindowBuilder::build()` can register the WEBVIEW label
        // without ever registering a window (the observed 0x80070490 boot failure
        // leaves exactly this state). The window cleanup above cannot free that
        // entry, so the retry's `prepare_webview` keeps failing with
        // `WebviewLabelAlreadyExists` forever — the transient boot condition
        // becomes a permanent zombie. `Webview::close()` synchronously removes
        // the registry entry (`on_webview_close`), so the label is immediately
        // reusable for the next create attempt.
        if let Some(webview) = app.get_webview(raw) {
            log::warn!("Cleaning up stale webview for {label} left over from a failed creation.");
            webview.close().log_error();
        }

        // Wait (bounded) for the event loop to remove the window/webview labels
        // before the caller recreates the webview under the same name. Polling
        // is cheap and only runs on this rare failure path. All THREE registries
        // (window, webview-window, webview) must clear — the 0x8007139F case
        // leaves only the Window entry, so checking just the webview registries
        // would falsely report success and the retry would collide forever.
        let still_registered = || {
            app.get_window(raw).is_some()
                || app.get_webview_window(raw).is_some()
                || app.get_webview(raw).is_some()
        };
        let deadline = std::time::Instant::now() + CREATION_CLEANUP_TIMEOUT;
        while std::time::Instant::now() < deadline && still_registered() {
            std::thread::sleep(CREATION_CLEANUP_POLL);
        }
        if still_registered() {
            log::warn!(
                "{label}: stale window/webview did not release within timeout; retry may hit a label collision."
            );
        }
    }

    pub fn is_ready(&self) -> bool {
        self.window.is_some() && self.status() == &WidgetStatus::Ready
    }

    #[allow(dead_code)]
    pub fn soft_restart(&mut self) {
        if let Some((handle, is_popup, pod_id)) = self.prepare_restart() {
            // Guards are already released at this point: perform native ops.
            if is_popup {
                let _ = handle.hide();
            }
            if let Err(err) = handle.reload() {
                log::warn!(
                    "{}: webview reload failed ({err}); scheduling pod recreation",
                    self.label.decoded
                );
                let label = self.label.clone();
                std::thread::spawn(move || {
                    WidgetPod::recreate_pod(&label, Some(pod_id));
                });
                return;
            }
            self.set_status(WidgetStatus::Mounting);
            boot::record_pod(&self.label.raw, "widget.mounting");
        }
    }

    /// Frontend started a new document on its own (`location.reload`, HMR).
    /// Bump generation and return to Mounting so the watchdog waits for the
    /// new Ready instead of treating a silent document swap as a hang.
    pub fn note_frontend_reload(&mut self) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        boot::bump_generation(&self.label.raw);
        boot::record_reload(&self.label.raw);
        self.set_status(WidgetStatus::Mounting);
        boot::record_pod(&self.label.raw, "widget.mounting");
        log::trace!(
            "frontend-initiated generation {generation} for {}",
            self.label.decoded
        );
    }

    /// Mutation part of a soft restart (runs under the map guard): stop old
    /// state by incrementing the renderer generation, mark `Restarting`, and
    /// snapshot the cheap handles so the caller can perform the native
    /// reload/hidden ops AFTER the guards are dropped.
    pub(crate) fn prepare_restart(&mut self) -> Option<(tauri::WebviewWindow, bool, u64)> {
        // Pod was never started: leave it in Pending so run() can initialize it.
        self.window.as_ref()?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        boot::bump_generation(&self.label.raw);
        boot::record_reload(&self.label.raw);
        self.set_status(WidgetStatus::Restarting);
        log::trace!(
            "renderer generation {generation} started for {}",
            self.label.decoded
        );
        let handle = self.window.as_ref().map(|w| w.handle());
        let is_popup = matches!(self.preset, WidgetPreset::Popup);
        let pod_id = self.pod_id;
        handle.map(|handle| (handle, is_popup, pod_id))
    }

    fn run(&mut self, definition: &Widget) {
        if self.status() != &WidgetStatus::Pending {
            return;
        }

        self.set_status(WidgetStatus::Creating);
        // The canonical label may be a zombie Tauri entry that cannot be freed
        // (destroy accepted, registry entry never removed). Give this attempt a
        // fresh parseable label when it is occupied, so one wedged creation can
        // never keep the widget dead until restart.
        let native_label = WidgetWebview::native_label_for(&self.label);
        let window = match WidgetWebview::create(
            definition,
            &self.label,
            self.owner_hwnd,
            &native_label,
        ) {
            Ok(window) => window,
            Err(err) => {
                log::error!("Failed to create webview: {}", err);
                self.set_status(WidgetStatus::CrashedOnCreation);

                // 0x8007139F (WebView2 "group or resource is not in the correct
                // state") and 0x80070490 ("Element not found") are transient while
                // a browser process from another environment settles on the same
                // user-data folder / a valid parent HWND. Re-arm the pod (Pending)
                // after a short delay so `run` can create the window again; a stale
                // browser process exits within a couple of seconds and the retry
                // then succeeds.
                //
                // Tauri's `WebviewWindowBuilder::build()` is NOT atomic: when the
                // native window is created but WebView2 then fails, Tauri still
                // registers the window/webview LABEL. Retrying with the same label
                // then hits `WebviewLabelAlreadyExists`/`WindowLabelAlreadyExists`
                // forever, which is exactly the "RawHandleError(Unavailable)" →
                // "giving up" cascade that left the dock dead with the native
                // taskbar already hidden. Every retry therefore first frees any
                // leftover native window carrying the same label.
                //
                // Bounded: the pod gives up for real after CREATION_MAX_RETRIES
                // failed attempts, then re-arms after a cooldown so a slow settle
                // can still self-heal instead of leaving the widget dead until an
                // app restart. Any success resets the counter.
                let attempt = self.creation_retries.fetch_add(1, Ordering::SeqCst);
                if attempt >= CREATION_MAX_RETRIES {
                    log::error!(
                        "Widget creation failed {} times for {}; backing off for {}s before retrying.",
                        attempt,
                        self.label.decoded,
                        CREATION_GIVE_UP_COOLDOWN.as_secs()
                    );

                    let label = self.label.clone();
                    let native_label = native_label.clone();
                    let widget_id = self.label.widget_id.clone();
                    let definition = definition.clone();
                    let retries = self.creation_retries.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(CREATION_GIVE_UP_COOLDOWN);
                        // Same label-freeing as the short-delay retry, required here
                        // too: the 30s cooldown gives a wedged WebView2 browser process
                        // time to exit, so a release that FAILED moments ago can now
                        // succeed and finally free the colliding label. Without this the
                        // cooldown re-arm goes straight back into `WindowLabelAlreadyExists`
                        // (observed live: npilot-flyout + tooltip looped forever on
                        // CrashedOnCreation because only the short-delay path freed the
                        // leftover label, never the cooldown path).
                        Self::release_stale_window(&label, &native_label);
                        WIDGET_MANAGER.deployments.get(&widget_id, |deployment| {
                            deployment.pods.get(&label, |pod| {
                                if matches!(pod.status(), WidgetStatus::CrashedOnCreation) {
                                    // Keep backing off on repeated failures so a
                                    // permanently broken WebView2 environment doesn't
                                    // spin the CPU; the counter is reset on success.
                                    let give_ups =
                                        retries.load(Ordering::SeqCst).saturating_sub(1);
                                    retries.store(give_ups, Ordering::SeqCst);
                                    log::info!(
                                        "{label}: creation cooldown expired, retrying ({give_ups} prior attempts)."
                                    );
                                    pod.set_status(WidgetStatus::Pending);
                                    pod.run(&definition);
                                }
                            });
                        });
                    });
                    return;
                }

                let label = self.label.clone();
                let native_label = native_label.clone();
                let widget_id = self.label.widget_id.clone();
                let definition = definition.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(CREATION_RETRY_DELAY);
                    // Free any leftover native window Tauri registered under this
                    // label before the WebView2 controller creation failed. Without
                    // this the retry collides on the label and can never succeed.
                    // The cleanup waits for the label to actually be released.
                    Self::release_stale_window(&label, &native_label);

                    let mut refreshed_definition = definition;
                    if attempt == 2
                        && crate::modules::packages::overlay::rollback_package_for_widget(
                            &widget_id,
                            "repeated webview CrashedOnCreation",
                        )
                    {
                        log::warn!(
                            "packages: rolled back active package overlay for {label} after repeated creation failure; refreshing overlay."
                        );
                        crate::modules::packages::overlay::initialize_overlay_from_disk();
                        get_tokio_handle().block_on(crate::resources::RESOURCES.reload());
                        if let Some(updated) = crate::resources::RESOURCES
                            .widgets
                            .read_sync(&widget_id, |_, w| (**w).clone())
                        {
                            refreshed_definition = updated;
                        }
                    }

                    WIDGET_MANAGER.deployments.get(&widget_id, |deployment| {
                        deployment.pods.get(&label, |pod| {
                            // Only retry if nothing else (reconcile, user action)
                            // already moved the pod past the crashed state.
                            if matches!(pod.status(), WidgetStatus::CrashedOnCreation) {
                                log::info!("Retrying webview creation for {label}...");
                                pod.set_status(WidgetStatus::Pending);
                                pod.run(&refreshed_definition);
                            }
                        });
                    });
                });
                return;
            }
        };
        self.set_status(WidgetStatus::Mounting);
        self.creation_retries.store(0, Ordering::SeqCst);

        let label = self.label.clone();
        let pod_id = self.pod_id;
        window.0.on_window_event(move |event| {
            if let tauri::WindowEvent::Destroyed = event {
                // Defer window creation off the UI message-loop thread.
                // Calling start_all_webviews() (→ WidgetWebview::create → builder.build)
                // synchronously here triggers a re-entrant ZwUserDestroyWindow while the
                // message pump is still inside the destruction handler, which causes the
                // APPLICATION_HANG_ENDTASK_HungThreadIsIdle crash.
                let label = label.clone();
                std::thread::spawn(move || {
                    WIDGET_MANAGER.deployments.get(&label.widget_id, |deploy| {
                        // Ignore stale Destroyed events from an earlier pod that was
                        // already evicted by reconcile()/suspend_all()/reload.
                        if !deploy.kill_pod_if_matches(&label, pod_id) {
                            return;
                        }
                        deploy.reconcile();
                        // suspend_all() destroys every widget when game mode starts; respawning
                        // here would bring them back on top of the game. resume_all() starts
                        // them again once game mode ends.
                        if !deploy.definition.lazy
                            && !GAME_MODE_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
                        {
                            deploy.start_all_webviews();
                        }
                    });
                });
            }
        });

        webview::install_process_failed_handler(&window.0, self.label.clone(), self.pod_id);

        if definition.debug && crate::utils::webview_security::are_devtools_authorized() {
            window.0.open_devtools();
        }

        self.window = Some(window);
        self.native_label = Some(native_label);
        boot::record_pod(&self.label.raw, "widget.native_window.created");
        notify_widget_statuses_change();
        boot::record_pod(&self.label.raw, "widget.mounting");
        self.start_liveness_prove();
        self.start_memory_pressure_simulation();
    }

    fn start_memory_pressure_simulation(&mut self) {
        if is_shell_hot_widget(&self.label.widget_id) {
            return;
        }
        let Some(window) = &self.window else {
            return;
        };
        let webview = window.handle();

        let handle = get_tokio_handle().spawn(async move {
            loop {
                tokio::time::sleep(MEMORY_PRESSURE_INTERVAL).await;
                webview::simulate_memory_pressure(&webview);
            }
        });

        self.memory_pressure_handle = Some(handle);
    }

    fn start_liveness_prove(&mut self) {
        let generation = self.generation.clone();
        let outstanding = self.outstanding.clone();
        let live = self.live.clone();
        // Liveness pings must target the actual native window label.
        let native_raw = self.native_raw_label();

        if let Some(window) = &self.window {
            let label_raw = self.label.raw.clone();
            window.0.listen("internal::liveness-pong", move |event| {
                let Ok(pong) = serde_json::from_str::<LivenessPong>(event.payload()) else {
                    return;
                };
                let current = generation.load(Ordering::SeqCst);
                if pong.generation != current {
                    return; // stale pong from an older renderer generation
                }
                let mut pending = outstanding.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((nonce, sent)) = *pending
                    && pong.nonce == nonce
                {
                    let rtt_us = sent.elapsed().as_micros() as u64;
                    *pending = None;
                    drop(pending);
                    boot::record_rtt(&label_raw, rtt_us);
                    live.notify_waiters();
                }
            });
        }

        let live = self.live.clone();
        let generation = self.generation.clone();
        let outstanding = self.outstanding.clone();
        let label = self.label.clone();
        let retries = self.retries.clone();

        let handle = get_tokio_handle().spawn(async move {
            let app = get_app_handle();
            let mut was_suspended = false;
            // Two phases, so failures are not conflated:
            // `!mounted` -> frontend boot never reached `Ready`;
            // `mounted`  -> widget was ready once, then stopped responding.
            // A soft restart puts the pod back into the mount phase.
            let mut mounted = false;
            let mut nonce: u64 = 0;
            // After the watchdog gives up: when to attempt the mount again.
            let mut dead_retry_until: Option<Instant> = None;
            // The dead-widget dialog is shown once per watchdog lifetime.
            let mut dead_reported = false;

            loop {
                tokio::time::sleep(LIVENESS_PROVE_INTERVAL).await;
                if !IS_INTERACTIVE_SESSION.load(std::sync::atomic::Ordering::Acquire) {
                    was_suspended = true;
                    continue;
                }

                // After session resume, reset state and wait for webview to finish reloading.
                if was_suspended {
                    was_suspended = false;
                    retries.store(0, Ordering::SeqCst);
                    tokio::time::sleep(LIVENESS_RELOAD_GRACE_PERIOD).await;
                    continue;
                }

                // A backend soft-restart or a frontend-initiated document swap
                // drops the pod out of Ready. Leave the ping phase immediately
                // so we do not count expected missed pongs as hangs.
                if mounted {
                    let still_ready = WIDGET_MANAGER
                        .deployments
                        .get(&label.widget_id, |deployment| {
                            deployment.pods.get(&label, |pod| pod.is_ready())
                        })
                        .flatten()
                        == Some(true);
                    if !still_ready {
                        mounted = false;
                        retries.store(0, Ordering::SeqCst);
                    }
                }

                // Mount watchdog: until the widget reaches `Ready` we only poll its status,
                // because the ping/pong handshake can't get an answer before the frontend
                // entrypoint registered the `liveness-pong` listener.
                if !mounted {
                    let is_ready = WIDGET_MANAGER
                        .deployments
                        .get(&label.widget_id, |deployment| {
                            deployment.pods.get(&label, |pod| pod.is_ready())
                        })
                        .flatten()
                        == Some(true);

                    if is_ready {
                        mounted = true;
                        retries.store(0, Ordering::SeqCst);
                        dead_reported = false;
                        continue;
                    }

                    // Frontend is still evaluating (entry module, top-level
                    // awaits). Reloading now would abort that boot and start
                    // the race over — wait for the next interval instead.
                    if boot::frontend_boot_in_progress(&label.raw, LIVENESS_RELOAD_GRACE_PERIOD)
                    {
                        log::debug!(
                            "Mount prove deferred for {label}: frontend still progressing."
                        );
                        continue;
                    }

                    // Post-give-up cooldown: wait before the next mount cycle
                    // so a temporarily hung app can recover instead of
                    // reload-looping forever.
                    if let Some(until) = dead_retry_until {
                        if Instant::now() < until {
                            continue;
                        }
                        dead_retry_until = None;
                        retries.store(0, Ordering::SeqCst);
                        log::info!(
                            "Mount retry for {label}: watchdog cooldown expired, retrying."
                        );
                        Self::perform_restart(&label);
                        continue;
                    }

                    let attempt = retries.fetch_add(1, Ordering::SeqCst);
                    log::warn!(
                        "Mount prove failed for {label}: frontend never reached Ready (attempt {}/{LIVENESS_PROVE_MAX_RETRIES}), reloading webview.",
                        attempt + 1
                    );

                    // Before blaming and rolling back a healthy package overlay,
                    // replace the native WebView2 window once on attempt 2: if the
                    // renderer/controller died silently, reload() is a no-op and
                    // only full pod recreation recovers the widget.
                    if attempt == 2 {
                        log::warn!(
                            "Mount prove failed for {label} on attempt 3/{LIVENESS_PROVE_MAX_RETRIES}; recreating native webview before package rollback."
                        );
                        boot::record_mount_failure(&label.raw);
                        let label_bg = label.clone();
                        let pod_id = WIDGET_MANAGER
                            .deployments
                            .get(&label.widget_id, |deployment| {
                                deployment.pods.get(&label, |pod| pod.pod_id)
                            })
                            .flatten();
                        std::thread::spawn(move || {
                            Self::recreate_pod(&label_bg, pod_id);
                        });
                        continue;
                    }

                    if attempt >= 3
                        && crate::modules::packages::overlay::rollback_package_for_widget(
                            &label.widget_id,
                            "mount watchdog timeout",
                        )
                    {
                        log::warn!(
                            "packages: rolled back active package overlay for {label} after mount timeout; refreshing overlay and reloading resources."
                        );
                        crate::modules::packages::overlay::initialize_overlay_from_disk();
                        crate::resources::RESOURCES.reload().await;
                        boot::record_mount_failure(&label.raw);
                        Self::perform_restart(&label);
                        continue;
                    }

                    if attempt < LIVENESS_PROVE_MAX_RETRIES {
                        boot::record_mount_failure(&label.raw);
                        Self::perform_restart(&label);
                        continue;
                    }

                    log::error!(
                        "Mount prove failed for {label} too many times, giving up (will retry in {}s).",
                        WATCHDOG_RETRY_COOLDOWN.as_secs()
                    );
                    WIDGET_MANAGER.deployments.get(&label.widget_id, |deployment| {
                        deployment.pods.get(&label, |pod| {
                            pod.set_status(WidgetStatus::MountFailed);
                        });
                    });
                    boot::record_gave_up(&label.raw);
                    if !dead_reported {
                        dead_reported = true;
                        Self::report_dead_widget(&label).await;
                    }
                    dead_retry_until = Some(Instant::now() + WATCHDOG_RETRY_COOLDOWN);
                    continue;
                }

                // Runtime liveness watchdog. Ping carries {generation, nonce};
                // the pong is matched by both before counting as a success.
                nonce = nonce.wrapping_add(1);
                let sent_at = crate::boot::mono_us();
                {
                    let mut pending = outstanding.lock().unwrap_or_else(|e| e.into_inner());
                    *pending = Some((nonce, std::time::Instant::now()));
                    let _ = sent_at;
                }

                // `enable` registers the waiter before the ping is emitted, so a
                // pong that arrives before the `select!` polls the future is stored
                // as a permit instead of being dropped by `notify_waiters`.
                let mut waiter = std::pin::pin!(live.notified());
                waiter.as_mut().enable();

                let ping = LivenessPing {
                    generation: generation.load(Ordering::SeqCst),
                    nonce,
                    sent_at,
                };
                let _ = app.emit_to(&native_raw, "internal::liveness-ping", &ping);

                tokio::select! {
                    _ = waiter.as_mut() => {
                        // Widget is healthy: reset consecutive failure counter.
                        retries.store(0, Ordering::SeqCst);
                    }
                    _ = tokio::time::sleep(LIVENESS_PROVE_WAIT_TIMEOUT) => {
                        {
                            let mut pending = outstanding.lock().unwrap_or_else(|e| e.into_inner());
                            *pending = None;
                        }
                        // Mid-reload: the document is swapping. A missed pong
                        // here is expected, not a hang.
                        let current = WIDGET_MANAGER
                            .deployments
                            .get(&label.widget_id, |deployment| {
                                deployment.pods.get(&label, |pod| *pod.status())
                            })
                            .flatten();
                        if matches!(current, Some(WidgetStatus::Restarting | WidgetStatus::Mounting))
                        {
                            log::debug!(
                                "Liveness prove deferred for {label}: reload in flight (status={current:?})."
                            );
                            continue;
                        }
                        let attempt = retries.fetch_add(1, Ordering::SeqCst);
                        log::warn!("Liveness prove failed for {label}: widget stopped responding (attempt {}/{LIVENESS_PROVE_MAX_RETRIES}), reloading webview.", attempt + 1);

                        if attempt < LIVENESS_PROVE_MAX_RETRIES {
                            boot::record_liveness_failure(&label.raw);
                            Self::perform_restart(&label);
                            // back into the mount phase: wait for the new generation
                            // to reach `Ready` before resuming ping/pong.
                            mounted = false;
                        } else {
                            log::error!(
                                "Liveness prove failed for {label} too many times, giving up (will retry in {}s).",
                                WATCHDOG_RETRY_COOLDOWN.as_secs()
                            );
                            WIDGET_MANAGER.deployments.get(&label.widget_id, |deployment| {
                                deployment.pods.get(&label, |pod| {
                                    pod.set_status(WidgetStatus::MountFailed);
                                });
                            });
                            boot::record_gave_up(&label.raw);
                            if !dead_reported {
                                dead_reported = true;
                                Self::report_dead_widget(&label).await;
                            }
                            dead_retry_until = Some(Instant::now() + WATCHDOG_RETRY_COOLDOWN);
                            // Back into the mount phase: the cooldown branch
                            // above re-attempts the mount after the wait, so a
                            // recovered app gets the widget back without a
                            // restart.
                            mounted = false;
                        }
                    }
                }
            }
        });

        self.liveness_prove_handle = Some(handle);
    }

    /// Execute the native phase of a restart after ALL map guards have been
    /// released. Escalates a failed `reload()` (dead WebView2 controller) to a
    /// full pod recreation so the widget never gets stuck in `Mounting`.
    pub(crate) fn finish_restart_target(
        label: &WidgetWebviewLabel,
        handle: tauri::WebviewWindow,
        is_popup: bool,
        pod_id: u64,
    ) {
        if is_popup {
            let _ = handle.hide();
        }
        if let Err(err) = handle.reload() {
            log::warn!(
                "{}: webview reload failed ({err}); recreating native webview pod",
                label.decoded
            );
            let label_bg = label.clone();
            std::thread::spawn(move || {
                Self::recreate_pod(&label_bg, Some(pod_id));
            });
            return;
        }
        WIDGET_MANAGER
            .deployments
            .get(&label.widget_id, |deployment| {
                deployment.pods.get(label, |pod| {
                    if pod.pod_id == pod_id {
                        pod.set_status(WidgetStatus::Mounting);
                        boot::record_pod(&pod.label.raw, "widget.mounting");
                    }
                });
            });
    }

    /// Tear down a dead/wedged pod (matching `expected_pod_id` when provided),
    /// release its stale Tauri window label outside any map lock, and recreate
    /// a fresh pod + WebView2 controller.
    pub fn recreate_pod(label: &WidgetWebviewLabel, expected_pod_id: Option<u64>) {
        let evicted_native_label: Option<String> = WIDGET_MANAGER
            .deployments
            .get(&label.widget_id, |deployment| {
                let native_raw = deployment.pods.get(label, |pod| {
                    if expected_pod_id.is_some_and(|expected| pod.pod_id != expected) {
                        None
                    } else {
                        Some((pod.pod_id, pod.native_raw_label()))
                    }
                })??;
                if deployment.kill_pod_if_matches(label, native_raw.0) {
                    Some(native_raw.1)
                } else {
                    None
                }
            })
            .flatten();

        let Some(native_raw) = evicted_native_label else {
            return;
        };

        Self::release_stale_window(label, &native_raw);

        if GAME_MODE_ACTIVE.load(Ordering::Acquire) {
            return;
        }

        WIDGET_MANAGER
            .deployments
            .get(&label.widget_id, |deployment| {
                deployment.reconcile();
                if !deployment.definition.lazy {
                    deployment.start_webview(label);
                }
            });
    }

    /// Triggered off the UI thread by WebView2's `ProcessFailed` callback.
    pub fn recreate_after_process_failed(label: &WidgetWebviewLabel, pod_id: u64, kind: i32) {
        log::warn!(
            "{}: recreating widget pod {pod_id} after WebView2 ProcessFailed (kind={kind})",
            label.decoded
        );
        // Brief pause lets the crashed renderer release profile/window handles
        // before the replacement controller attaches.
        std::thread::sleep(Duration::from_millis(250));
        Self::recreate_pod(label, Some(pod_id));
    }

    /// Restart in the snapshot pattern: mutate under the map guards, drop the
    /// guards, then perform the native webview operations (hide / reload).
    fn perform_restart(label: &WidgetWebviewLabel) {
        let snapshot: Option<(tauri::WebviewWindow, bool, u64)> = WIDGET_MANAGER
            .deployments
            .get(&label.widget_id, |deployment| {
                deployment
                    .pods
                    .get(label, |pod| pod.prepare_restart())
                    .flatten()
            })
            .flatten();

        if let Some((handle, is_popup, pod_id)) = snapshot {
            Self::finish_restart_target(label, handle, is_popup, pod_id);
        }
    }

    /// Report a widget whose watchdog gave up, without blocking the user.
    /// The condition is transient and self-heals (the watchdog re-arms after
    /// WATCHDOG_RETRY_COOLDOWN), so this surfaces as a runtime-log warning
    /// instead of a modal error dialog.
    async fn report_dead_widget(label: &WidgetWebviewLabel) {
        let lang = rust_i18n::locale();
        let widget_name = RESOURCES
            .widgets
            .read_async(&label.widget_id, |_, w| {
                w.metadata.display_name.get(&lang).to_string()
            })
            .await
            .unwrap_or_else(|| label.widget_id.to_string());

        // Non-blocking reporting: this condition is transient and self-heals
        // (the watchdog retries the mount after WATCHDOG_RETRY_COOLDOWN), so a
        // modal error dialog only interrupts the user and reads as a spurious
        // "too many calls" popup. Surface it in the runtime log instead, and
        // keep the widget alive for the automatic retry.
        log::warn!(
            "{} — {} (will retry automatically).",
            t!("widget_liveness.failed_title"),
            t!("widget_liveness.failed_description", widget_name = widget_name)
        );
    }
}

/// Latency-critical shell surfaces must stay warm in V8/Blink instead of being
/// forced into a `"critical"` memory-pressure GC/purge every 30 seconds.
fn is_shell_hot_widget(id: &seelen_core::resource::WidgetId) -> bool {
    matches!(
        id.as_str(),
        "@seelen/weg"
            | "@seelen/fancy-toolbar"
            | "@seelen/weg-preview"
            | "@seelen/apps-menu"
            | "@seelen/context-menu"
            | "@seelen/tooltip"
            | "@seelen/npilot-flyout"
            | "@seelen/lusi-widgets"
    )
}

impl Drop for WidgetPod {
    fn drop(&mut self) {
        log::trace!(target: &self.label.decoded, "dropped");
        if let Some(handle) = self.liveness_prove_handle.take() {
            handle.abort();
        }
        if let Some(handle) = self.memory_pressure_handle.take() {
            handle.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use seelen_core::resource::WidgetId;

    use super::*;

    #[test]
    fn shell_hot_widgets_skip_critical_memory_pressure_purge() {
        assert!(is_shell_hot_widget(&WidgetId::known_weg()));
        assert!(is_shell_hot_widget(&WidgetId::known_toolbar()));
        assert!(is_shell_hot_widget(&"@seelen/weg-preview".into()));
        assert!(is_shell_hot_widget(&"@seelen/tooltip".into()));
        assert!(is_shell_hot_widget(&"@seelen/npilot-flyout".into()));
        assert!(is_shell_hot_widget(&"@seelen/lusi-widgets".into()));
        assert!(!is_shell_hot_widget(&WidgetId::known_settings()));
    }
}
