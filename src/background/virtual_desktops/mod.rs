pub mod cli;
pub mod events;
pub mod handlers;
pub mod wallpapers;

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};

use seelen_core::state::{DesktopWorkspace, VirtualDesktopMonitor, VirtualDesktops, WorkspaceId};
use seelen_core::system_state::MonitorId;
use slu_utils::{Debounce, debounce};
use windows::Win32::UI::WindowsAndMessaging::{SW_FORCEMINIMIZE, SW_MINIMIZE, SW_RESTORE};

use crate::error::{Result, ResultLogExt};
use crate::event_manager;
use crate::hook::HookManager;
use crate::modules::apps::application::{UserAppWinEvent, UserAppsManager};
use crate::modules::monitors::{MonitorManager, MonitorManagerEvent};
use crate::utils::constants::SEELEN_COMMON;
use crate::utils::lock_free::{SyncHashMap, SyncVec};
use crate::virtual_desktops::wallpapers::WorkspaceWallpapersManager;
use crate::windows_api::window::Window;
use crate::windows_api::window::event::WinEvent;

use events::VirtualDesktopEvent;

static WORKSPACES_MANAGER: LazyLock<SluWorkspacesManager2> =
    LazyLock::new(SluWorkspacesManager2::create);

/// Not a membership list — a window can belong to a workspace (be in its
/// `DesktopWorkspace.windows`) without being here. Tracks *why* a window is
/// currently minimized: only windows minimized by `hide()` because their
/// workspace got hidden are added here. Windows already minimized for another
/// reason (manually by the user, or by the WM as an inactive stack member) are
/// left out, so `restore()` knows not to touch them when their workspace comes
/// back — it only auto-`SW_RESTORE`s windows found in this set.
pub static MINIMIZED_BY_WORKSPACES: LazyLock<scc::HashSet<isize>> =
    LazyLock::new(scc::HashSet::new);

/// Addresses of windows that `restore()` is about to (or just did) `SW_RESTORE`
/// itself. `on_win_event`'s `SystemMinimizeEnd` handler consumes an entry here
/// to recognize "this unminimize was caused by our own workspace restore" and
/// ignore it, instead of misreading it as the user unminimizing the window
/// (which would otherwise re-trigger another `switch_to_id` in a loop).
pub static RESTORED_EVENT_QUEUE: LazyLock<SyncVec<isize>> = LazyLock::new(SyncVec::new);

pub struct SluWorkspacesManager2 {
    pub monitors: SyncHashMap<MonitorId, VirtualDesktopMonitor>,
    pub workspace_index: SyncHashMap<WorkspaceId, MonitorId>,
    pub window_index: SyncHashMap<isize, WorkspaceId>,
    pub pinned: SyncVec<isize>,
    /// Count of in-flight `switch_to_id` calls. Used instead of a bool so that
    /// concurrent switches (e.g. on different monitors) don't race: the last
    /// one to finish is the only one allowed to clear the "switching" state.
    switching: AtomicU32,
}

event_manager!(SluWorkspacesManager2, VirtualDesktopEvent);

impl SluWorkspacesManager2 {
    pub fn instance() -> &'static Self {
        &WORKSPACES_MANAGER
    }

    fn load_stored() -> Result<VirtualDesktops> {
        let path = SEELEN_COMMON.app_cache_dir().join("workspaces2.json");
        let file = File::open(path)?;
        file.lock()?;
        Ok(serde_json::from_reader(file)?)
    }

    fn request_save(&self) {
        static SAVE_DEBOUNCER: LazyLock<Debounce<()>> = LazyLock::new(|| {
            debounce(
                |_| {
                    let fun = || {
                        let state: VirtualDesktops = SluWorkspacesManager2::instance().into();
                        let path = SEELEN_COMMON.app_cache_dir().join("workspaces2.json");
                        let mut file = std::fs::File::create(path)?;
                        file.write_all(&serde_json::to_vec(&state)?)?;
                        file.flush()?;
                        log::trace!("desktop workspaces successfully saved");
                        Result::Ok(())
                    };
                    fun().log_error();
                },
                std::time::Duration::from_secs(2),
            )
        });

        SAVE_DEBOUNCER.call(());
    }

    fn create() -> Self {
        let mut manager = Self::from(match Self::load_stored() {
            Ok(mut state) => {
                state.sanitize();
                state
            }
            Err(_) => Default::default(),
        });
        manager.initialize().log_error();

        // Initialize wallpaper manager and set initial wallpapers
        wallpapers::WorkspaceWallpapersManager::init(&manager);
        manager
    }

    /// TODO: try to move windows on others native virtual desktops to only one,
    /// or add a warning message to users.
    fn initialize(&mut self) -> Result<()> {
        // Revalidate pinned windows before workspaces so stale HWNDs from a previous
        // session don't linger in `pinned`.
        self.pinned
            .retain(|w| Window::from(*w).is_interactable_and_not_hidden());

        // ensure saved windows are still valid.
        // todo: check if thery are on correct monitor
        self.for_each_workspace(|workspace| {
            workspace
                .windows
                .retain(|w| Window::from(*w).is_interactable_and_not_hidden());
        });

        // restore workspaces state
        self.monitors.for_each(|(_, monitor)| {
            for row in monitor.workspaces.rows() {
                for workspace in row {
                    if &workspace.id == monitor.active_workspace_id() {
                        workspace.restore();
                    } else {
                        // allow resume workspaces correctly on change
                        for addr in &workspace.windows {
                            let _ = MINIMIZED_BY_WORKSPACES.insert_sync(*addr);
                        }
                        workspace.hide(true);
                    }
                }
            }
        });

        // create monitors
        for id in MonitorManager::instance().get_cached_ids() {
            if self.monitors.contains_key(&id) {
                continue;
            }
            self.monitors.upsert(id, VirtualDesktopMonitor::create());
        }
        self.rebuild_indexes();

        // Collect interactable windows first so we never hold `interactable_windows`
        // lock while taking `monitors` lock inside `add_to_current_workspace`.
        let interactables: Vec<isize> = UserAppsManager::instance()
            .interactable_windows
            .map(|data| data.hwnd);
        for hwnd in interactables {
            let window = Window::from(hwnd);
            if !self.contains(&window) && !window.is_minimized() {
                self.add_to_current_workspace(&window);
            }
        }

        MonitorManager::subscribe(|e| match e {
            MonitorManagerEvent::ViewAdded(monitor_id) => {
                let manager = Self::instance();
                manager.monitors.with_lock(|monitors| {
                    if !monitors.contains_key(&monitor_id) {
                        monitors.insert(monitor_id.clone(), VirtualDesktopMonitor::create());
                        manager.replace_indexes(monitors);
                    }
                });
            }
            MonitorManagerEvent::ViewRemoved(_monitor_id) => {
                // Todo: move windows to another monitor, this is probably already done by windows events btw.
                // we don't remove the workspaces items to persist monitor workspaces configuration.
                // Self::instance().monitors.remove(&monitor_id);
            }
            _ => {}
        });

        UserAppsManager::subscribe(|event| match event {
            UserAppWinEvent::Added(addr) => {
                Self::instance().add_to_current_workspace(&Window::from(addr));
            }
            UserAppWinEvent::Removed(addr) => {
                Self::instance().remove(&Window::from(addr));
            }
            _ => {}
        });

        HookManager::subscribe_with_priority(
            |(event, origin)| {
                Self::on_win_event(event, origin).log_error();
            },
            2,
        );
        Ok(())
    }

    fn replace_indexes(&self, monitors: &HashMap<MonitorId, VirtualDesktopMonitor>) {
        let mut workspace_index = HashMap::new();
        let mut window_index = HashMap::new();
        for (mid, monitor) in monitors {
            for row in monitor.workspaces.rows() {
                for workspace in row {
                    workspace_index.insert(workspace.id.clone(), mid.clone());
                    for &hwnd in &workspace.windows {
                        window_index.insert(hwnd, workspace.id.clone());
                    }
                }
            }
        }
        self.workspace_index.replace(workspace_index);
        self.window_index.replace(window_index);
    }

    fn rebuild_indexes(&self) {
        self.monitors.with_lock(|monitors| {
            self.replace_indexes(monitors);
        });
    }

    fn on_win_event(event: WinEvent, window: Window) -> Result<()> {
        let window_id = window.address();
        match event {
            WinEvent::SystemMinimizeEnd => {
                // Check if the window was restored by our workspace system
                let mut found = false;
                RESTORED_EVENT_QUEUE.retain(|w| {
                    if !found && w == &window_id {
                        found = true;
                        return false;
                    }
                    true
                });

                // If found in the queue, it was restored by us, so ignore the event
                if found {
                    return Ok(());
                }

                // Genuine user action (taskbar click, alt-tab, etc.), not an echo of our own
                // restore(). Let other modules (e.g. the TWM) react to it without having to
                // listen to the raw, indiscriminate SystemMinimizeEnd hook event themselves.
                Self::send(VirtualDesktopEvent::WindowUnminimizedByUser { window: window_id });

                // A Dock relocation is already rebinding this HWND to the
                // *clicked Dock monitor*. The physical HWND can still report
                // the OLD monitor until async SW_RESTORE/SetWindowPos lands;
                // following that stale monitor here would send_to() back to
                // the old workspace and defeat the Dock's explicit intent.
                if crate::widgets::weg::handler::is_dock_relocating(window_id) {
                    log::trace!(
                        "VD deferred monitor follower for Dock relocation hwnd={window_id:x}"
                    );
                    return Ok(());
                }

                Self::instance().on_user_unminimize(&window)?;
            }
            WinEvent::SystemForeground | WinEvent::ObjectFocus => {
                Self::instance().move_to_top(window_id);
            }
            WinEvent::ObjectDestroy => {
                RESTORED_EVENT_QUEUE.retain(|w| w != &window_id);
                MINIMIZED_BY_WORKSPACES.remove_sync(&window_id);
            }
            WinEvent::SynDebouncedRectChange => {
                Self::instance().follow_window_monitor(&window)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn on_user_unminimize(&self, window: &Window) -> Result<()> {
        let window_id = window.address();
        // It may come back on another monitor than its workspace's (e.g. after a
        // display change); move it there instead of switching the old monitor.
        self.follow_window_monitor(window).log_error();

        let workspace_id = self
            .get_workspace_of_window(&window_id)
            .or_else(|| window.workspace_id());

        if let Some(workspace_id) = workspace_id {
            if let Some(monitor_id) = self.get_monitor_of_workspace(&workspace_id) {
                if MonitorManager::instance()
                    .get_cached_ids()
                    .contains(&monitor_id)
                {
                    self.move_to_top(window_id);
                    self.switch_to_id(&monitor_id, &workspace_id)?;
                } else {
                    // The window's recorded workspace lives on a disconnected monitor.
                    // Never switch that disconnected monitor or hide other monitors' windows;
                    // instead clear its workspace-minimized flag and move it to the active
                    // workspace of the physical monitor it actually restored onto.
                    MINIMIZED_BY_WORKSPACES.remove_sync(&window_id);
                    if let Ok(current_monitor_id) = window.monitor().stable_id()
                        && let Some(target_workspace_id) = self
                            .monitors
                            .get(&current_monitor_id, |m| m.active_workspace_id().clone())
                    {
                        self.send_to(window, &target_workspace_id)?;
                    }
                }
            }
        } else if !self.is_pinned(&window_id) && window.is_interactable_and_not_hidden() {
            // Add minimized windows during the scanning, to the current active workspace
            self.add_to_current_workspace(window);
        }
        Ok(())
    }

    fn move_to_top(&self, window_id: isize) {
        let mut updated = false;
        self.monitors.for_each(|(_, monitor)| {
            if let Some(workspace) = monitor.workspaces.get_by_window_id_mut(window_id)
                && workspace.windows.last() != Some(&window_id)
            {
                workspace.windows.retain(|w| w != &window_id);
                workspace.windows.push(window_id);
                updated = true;
            }
        });
        if updated {
            self.request_save();
        }
    }

    /// Moves `window` to the active workspace of the monitor it is on when its workspace
    /// belongs to another monitor. Does nothing for untracked or pinned windows.
    fn follow_window_monitor(&self, window: &Window) -> Result<()> {
        let window_id = window.address();
        // Includes SynDebouncedRectChange, not just SystemMinimizeEnd: both
        // can observe the old HMONITOR before a Dock relocation completes.
        if crate::widgets::weg::handler::is_dock_relocating(window_id) {
            return Ok(());
        }
        if self.is_pinned(&window_id) {
            return Ok(());
        }

        let Ok(current_monitor_id) = window.monitor().stable_id() else {
            return Ok(());
        };

        // Find the monitor whose workspace bookkeeping currently owns this window.
        let recorded_monitor_id = self.monitors.with_lock(|monitors| {
            monitors.iter().find_map(|(monitor_id, monitor)| {
                if monitor.workspaces.get_by_window_id(window_id).is_some() {
                    Some(monitor_id.clone())
                } else {
                    None
                }
            })
        });

        let Some(recorded_monitor_id) = recorded_monitor_id else {
            // window is not tracked by any workspace, nothing to reconcile
            return Ok(());
        };

        // Window's physical monitor still matches its workspace's monitor, as it
        // should be, so this is just a regular rect change, not a monitor move.
        if recorded_monitor_id == current_monitor_id {
            return Ok(());
        }

        let Some(target_workspace_id) = self
            .monitors
            .get(&current_monitor_id, |m| m.active_workspace_id().clone())
        else {
            return Ok(());
        };

        // Skip if the window is already recorded under the monitor's active
        // workspace (e.g. it was just moved there programmatically via `send_to`).
        // Otherwise this would unconditionally remove+re-add the window, emitting
        // redundant WindowRemoved/WindowAdded events for no actual change.
        let already_there = self
            .monitors
            .get(&current_monitor_id, |m| {
                m.active_workspace().windows.contains(&window_id)
            })
            .unwrap_or(false);

        if !already_there {
            self.send_to(window, &target_workspace_id)?;
        }
        Ok(())
    }

    pub fn for_each_workspace<F: Fn(&mut DesktopWorkspace)>(&mut self, f: F) {
        self.monitors.for_each(|(_, monitor)| {
            for row in monitor.workspaces.rows_mut() {
                for workspace in row {
                    f(workspace);
                }
            }
        });
    }

    /// The monitor a workspace belongs to, or `None` when the workspace is not
    /// known any more.
    ///
    /// A miss is not a bug in itself: removing a monitor drops its workspaces,
    /// while a window can still carry the id of one of them until it is
    /// retracked. Panicking here took the whole app down on a display change.
    pub fn get_monitor_of_workspace(&self, workspace_id: &WorkspaceId) -> Option<MonitorId> {
        self.workspace_index.get(workspace_id, |x| x.clone())
    }

    pub fn get_workspace_of_window(&self, window_id: &isize) -> Option<WorkspaceId> {
        self.window_index.get(window_id, |x| x.clone())
    }

    pub fn is_pinned(&self, window_id: &isize) -> bool {
        self.pinned.contains(window_id)
    }

    fn contains(&self, window: &Window) -> bool {
        let window_id = window.address();
        self.is_pinned(&window_id) || self.window_index.contains_key(&window_id)
    }

    fn add_to_current_workspace(&self, window: &Window) {
        if !window.is_window() || window.is_uac_prompt() {
            return;
        }
        // A window belongs to one workspace only. If it is already tracked, even on another
        // monitor, don't add it again (that left it listed on both monitors, and the window
        // manager kept pulling it back to the old one); just move it if its monitor changed.
        if self.contains(window) {
            self.follow_window_monitor(window).log_error();
            return;
        }

        let window_id = window.address();

        // Get monitor ID with fallback to pinned list
        let Ok(monitor_id) = window.monitor().stable_id() else {
            // As fallback we gonna add the window to the pinned list.
            // If getting monitor id continues to fail, this won't be able to be unpinned.
            if !self.pinned.contains(&window_id) {
                log::trace!("adding {window} to pinned list");
                self.pinned.push(window_id);
            }
            return;
        };

        // Get or create monitor and add window to active workspace under lock,
        // rechecking membership and UserAppsManager so concurrent remove/send_to
        // cannot interleave.
        let added = self.monitors.with_lock(|monitors| {
            if self.is_pinned(&window_id)
                || self.window_index.contains_key(&window_id)
                || !UserAppsManager::instance().contains_win(window)
            {
                return None;
            }

            let monitor = monitors
                .entry(monitor_id.clone())
                .or_insert_with(VirtualDesktopMonitor::create);
            let active_workspace = monitor.active_workspace_mut();
            if active_workspace.windows.contains(&window_id) {
                return None;
            }

            log::trace!("adding {window} to workspace {}", active_workspace.id);
            active_workspace.windows.push(window_id);
            let workspace_id = active_workspace.id.clone();
            self.replace_indexes(monitors);
            Some(workspace_id)
        });

        if let Some(workspace_id) = added {
            Self::send(VirtualDesktopEvent::WindowAdded {
                window: window_id,
                desktop: workspace_id,
            });
            self.request_save();
        }
    }

    fn remove(&self, window: &Window) {
        let window_id = window.address();
        log::trace!("Removing {window} from workspaces");

        let mut was_tracked = self.is_pinned(&window_id);
        self.pinned.retain(|w| w != &window_id);

        self.monitors.with_lock(|monitors| {
            for monitor in monitors.values_mut() {
                for row in monitor.workspaces.rows_mut() {
                    for workspace in row {
                        let before = workspace.windows.len();
                        workspace.windows.retain(|w| w != &window_id);
                        if workspace.windows.len() != before {
                            was_tracked = true;
                        }
                    }
                }
            }
            self.replace_indexes(monitors);
        });

        if was_tracked {
            Self::send(VirtualDesktopEvent::WindowRemoved { window: window_id });
            self.request_save();
        }
    }

    /// Switch to a workspace by ID on a specific monitor
    pub fn switch_to_id(&self, monitor_id: &MonitorId, workspace_id: &WorkspaceId) -> Result<()> {
        let switched = self.monitors.with_lock(|monitors| -> Result<bool> {
            let snapshot = monitors.clone();
            let monitor = monitors.get_mut(monitor_id).ok_or("Monitor not found")?;
            if monitor.active_workspace_id() == workspace_id {
                log::trace!("Already on workspace {workspace_id} on monitor {monitor_id}");
                return Ok(false);
            }

            // Validate and update active workspace BEFORE incrementing `switching` or
            // hiding windows, so an invalid workspace_id never wedges `switching`.
            let previous = monitor.active_workspace().clone();
            monitor.set_active_workspace(workspace_id)?;
            let next = monitor.active_workspace().clone();

            self.switching.fetch_add(1, Ordering::SeqCst);
            Self::send(VirtualDesktopEvent::SwitchingDesktop(VirtualDesktops {
                monitors: snapshot,
                pinned: self.pinned.to_vec(),
                switching: true,
            }));

            previous.hide(false);
            next.restore();

            log::trace!("Switched to workspace {workspace_id} on monitor {monitor_id}");
            Self::send(VirtualDesktopEvent::DesktopChanged {
                monitor: monitor_id.clone(),
                workspace: workspace_id.clone(),
            });

            self.request_save();
            Ok(true)
        })?;

        if switched {
            std::thread::sleep(std::time::Duration::from_millis(300));
            // Only the switch that brings the counter back to 0 is done switching;
            // if it's still > 0, another concurrent switch is still in flight and
            // the "switching" state must remain true.
            if self.switching.fetch_sub(1, Ordering::SeqCst) == 1 {
                Self::send(VirtualDesktopEvent::SwitchingFinished);
            }
        }

        Ok(())
    }

    /// Send a window to a specific workspace
    pub fn send_to(&self, window: &Window, workspace_id: &WorkspaceId) -> Result<()> {
        let window_id = window.address();
        if self.is_pinned(&window_id) {
            return Ok(());
        }

        let was_tracked = self.contains(window);
        // Only insert untracked windows when they are genuine interactable app
        // windows (e.g. a window that started minimized and was never added to a
        // workspace); skip tool/helper windows.
        if !was_tracked && !window.is_interactable_and_not_hidden() {
            return Ok(());
        }

        enum MoveResult {
            NoOp,
            Moved {
                hide: bool,
                was_tracked: bool,
            },
        }

        let outcome = self.monitors.with_lock(|monitors| -> Result<MoveResult> {
            let target_monitor_id = monitors
                .iter()
                .find_map(|(mid, m)| m.workspaces.contains(workspace_id).then(|| mid.clone()));
            let Some(target_monitor_id) = target_monitor_id else {
                return Ok(MoveResult::NoOp);
            };

            let current_workspace_id = monitors
                .values()
                .find_map(|m| m.workspaces.get_by_window_id(window_id).map(|w| w.id.clone()));

            if current_workspace_id.as_ref() == Some(workspace_id) {
                return Ok(MoveResult::NoOp);
            }

            if current_workspace_id.is_some() {
                for monitor in monitors.values_mut() {
                    for row in monitor.workspaces.rows_mut() {
                        for workspace in row {
                            workspace.windows.retain(|w| w != &window_id);
                        }
                    }
                }
            }

            let target_monitor = monitors
                .get_mut(&target_monitor_id)
                .ok_or("Monitor not found")?;
            let hide = target_monitor.active_workspace_id() != workspace_id;
            let target_workspace = target_monitor
                .workspaces
                .get_by_id_mut(workspace_id)
                .ok_or("Workspace not found in monitor")?;

            if !target_workspace.windows.contains(&window_id) {
                target_workspace.windows.push(window_id);
            }

            self.replace_indexes(monitors);
            Ok(MoveResult::Moved {
                hide,
                was_tracked: was_tracked || current_workspace_id.is_some(),
            })
        })?;

        if let MoveResult::Moved { hide, was_tracked } = outcome {
            if hide {
                // Insert before SW_MINIMIZE so SystemMinimizeStart subscribers
                // (e.g. TWM) recognize this as a workspace hide, not a user minimize.
                let _ = MINIMIZED_BY_WORKSPACES.insert_sync(window_id);
                window.show_window(SW_MINIMIZE).ok();
            }

            if was_tracked {
                Self::send(VirtualDesktopEvent::WindowMoved {
                    window: window_id,
                    desktop: workspace_id.clone(),
                });
            } else {
                Self::send(VirtualDesktopEvent::WindowAdded {
                    window: window_id,
                    desktop: workspace_id.clone(),
                });
            }
            self.request_save();
        }
        Ok(())
    }

    /// Create a new workspace column (or row) on a specific monitor
    pub fn create_desktop(&self, monitor_id: &MonitorId, as_row: bool) -> Result<WorkspaceId> {
        let workspace_id = self.monitors.with_lock(|monitors| -> Result<WorkspaceId> {
            let monitor = monitors.get_mut(monitor_id).ok_or("Monitor not found")?;
            let workspace_id = if as_row {
                monitor.add_workspace_row()
            } else {
                monitor.add_workspace_column()
            };
            // Column/row creation creates one cell per existing row/column; index all of them.
            self.replace_indexes(monitors);
            Ok(workspace_id)
        })?;

        // Set wallpaper to the new workspace
        WorkspaceWallpapersManager::update_workspace_wallpapers_internal(self);

        Self::send(VirtualDesktopEvent::DesktopCreated(workspace_id.clone()));
        self.request_save();
        Ok(workspace_id)
    }

    /// Destroy a workspace on a specific monitor
    pub fn destroy_desktop(
        &self,
        monitor_id: &MonitorId,
        workspace_id: &WorkspaceId,
    ) -> Result<()> {
        let (removed_ids, moved_windows, new_active_id) = self.monitors.with_lock(|monitors| {
            let monitor = monitors.get_mut(monitor_id).ok_or("Monitor not found")?;
            let before = monitor.clone();
            let prev_active_id = before.active_workspace_id().clone();

            monitor.remove_workspace(workspace_id)?;

            let active = monitor.active_workspace();
            let active_changed = active.id != prev_active_id;

            let removed_ids: Vec<WorkspaceId> = before
                .workspaces
                .rows()
                .iter()
                .flatten()
                .filter(|w| !monitor.workspaces.contains(&w.id))
                .map(|w| w.id.clone())
                .collect();

            let mut moved_windows: Vec<(isize, WorkspaceId)> = Vec::new();
            for row in before.workspaces.rows() {
                for old_ws in row {
                    if !monitor.workspaces.contains(&old_ws.id) {
                        for &hwnd in &old_ws.windows {
                            if let Some(target_ws) = monitor.workspaces.get_by_window_id(hwnd) {
                                moved_windows.push((hwnd, target_ws.id.clone()));
                            }
                        }
                    }
                }
            }

            if active_changed || moved_windows.iter().any(|(_, target)| target == &active.id) {
                active.restore();
            }

            let new_active_id = active_changed.then(|| active.id.clone());
            self.replace_indexes(monitors);
            Result::Ok((removed_ids, moved_windows, new_active_id))
        })?;

        for (window, desktop) in moved_windows {
            Self::send(VirtualDesktopEvent::WindowMoved { window, desktop });
        }
        for id in removed_ids {
            Self::send(VirtualDesktopEvent::DesktopDestroyed(id));
        }
        if let Some(workspace) = new_active_id {
            Self::send(VirtualDesktopEvent::DesktopChanged {
                monitor: monitor_id.clone(),
                workspace,
            });
        }
        self.request_save();
        Ok(())
    }

    /// Rename a workspace on a specific monitor
    pub fn rename_desktop(
        &self,
        monitor_id: &MonitorId,
        workspace_id: &WorkspaceId,
        name: Option<String>,
    ) -> Result<()> {
        self.monitors
            .get(monitor_id, |monitor| {
                monitor.rename_workspace(workspace_id, name)
            })
            .ok_or("Monitor not found")??;
        Self::send(VirtualDesktopEvent::StateChanged);
        self.request_save();
        Ok(())
    }
}

impl From<VirtualDesktops> for SluWorkspacesManager2 {
    fn from(value: VirtualDesktops) -> Self {
        let mut workspace_index = HashMap::new();
        let mut window_index = HashMap::new();
        for (mid, m) in &value.monitors {
            for row in m.workspaces.rows() {
                for w in row {
                    workspace_index.insert(w.id.clone(), mid.clone());
                    for &hwnd in &w.windows {
                        window_index.insert(hwnd, w.id.clone());
                    }
                }
            }
        }

        Self {
            monitors: SyncHashMap::from(value.monitors),
            workspace_index: SyncHashMap::from(workspace_index),
            window_index: SyncHashMap::from(window_index),
            pinned: SyncVec::from(value.pinned),
            switching: AtomicU32::new(0),
        }
    }
}

impl From<&SluWorkspacesManager2> for VirtualDesktops {
    fn from(value: &SluWorkspacesManager2) -> Self {
        Self {
            monitors: value.monitors.to_hash_map(),
            pinned: value.pinned.to_vec(),
            switching: value.switching.load(Ordering::SeqCst) > 0,
        }
    }
}

pub trait DesktopWorkspaceExt {
    fn hide(&self, force: bool);
    fn restore(&self);
}

impl DesktopWorkspaceExt for DesktopWorkspace {
    fn hide(&self, force: bool) {
        let mode = if force { SW_FORCEMINIMIZE } else { SW_MINIMIZE };
        for addr in &self.windows {
            let window = Window::from(*addr);
            if window.is_window() && !window.is_minimized() {
                let _ = MINIMIZED_BY_WORKSPACES.insert_sync(window.address());
                window.show_window(mode).log_error();
            }
        }
    }

    fn restore(&self) {
        let len = self.windows.len();
        for (idx, addr) in self.windows.iter().enumerate() {
            let window = Window::from(*addr);
            let is_minimized = window.is_minimized();

            // avoid restore windows manually minimized by the user
            if is_minimized && !MINIMIZED_BY_WORKSPACES.contains_sync(addr) {
                continue;
            }

            if is_minimized {
                // Push before show_window to avoid a race where SystemMinimizeEnd
                // fires on the hook thread before this thread reaches the push.
                RESTORED_EVENT_QUEUE.push(*addr);
                // use normal show instead async cuz it will keep the order of restoring
                window.show_window(SW_RESTORE).log_error();
            }
            MINIMIZED_BY_WORKSPACES.remove_sync(addr);

            // ensure correct focus
            if idx == len - 1 {
                window.focus().log_error();
            }
        }
    }
}
