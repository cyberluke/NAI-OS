use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

use seelen_core::{
    handlers::SeelenEvent,
    rect::Rect,
    resource::PluginId,
    state::{
        NodeId, TwmGlobalRuntimeTree, TwmRuntimeTree, WindowLocation, WorkspaceId,
        settings::WmPredictiveMode,
        twm::{TwmNodeKind, TwmPlugin, TwmReservation, TwmStackPolicy},
    },
};
use windows::Win32::UI::WindowsAndMessaging::{HWND_TOP, SW_FORCEMINIMIZE, SW_SHOWNOACTIVATE};

use crate::{
    app::emit_to_webviews,
    error::{Result, ResultLogExt},
    event_manager,
    hook::HookManager,
    modules::apps::application::UserAppsManager,
    state::application::FULL_STATE,
    tauri_handlers::Handlers,
    utils::lock_free::TracedMutex,
    virtual_desktops::SluWorkspacesManager2,
    widgets::window_manager::{
        WindowManagerV2,
        cli::{Axis, Direction, StepWay},
        handler::set_app_window_position,
    },
    windows_api::{WindowsApi, monitor::Monitor, window::Window},
};

/// The plugin id of the "Monocle + MRU" layout. When a workspace is using this
/// layout, stack cycling follows MRU (most-recently-used) order instead of the
/// plain insertion order, and the MRU succession stack feeds the predictive
/// dock so the highlighted next app matches what the monocle would switch to.
pub const WM_MONOCLE_MRU_LAYOUT: &str = "@default/wm-monocle-mru";

pub static MINIMIZED_BY_STACK: LazyLock<scc::HashSet<isize>> = LazyLock::new(scc::HashSet::new);

pub static WM_STATE: LazyLock<Arc<TracedMutex<TwmState>>> = LazyLock::new(|| {
    Arc::new(TracedMutex::new({
        let mut state = TwmState::default();
        state.initialize();
        state
    }))
});

pub struct PendingReservation {
    pub workspace_id: WorkspaceId,
    pub node_id: NodeId,
    pub side: TwmReservation,
}

/// Most-recently-focused window per workspace, most-recent-first.
///
/// Drives "Monocle [+ MRU]" behavior: when the user minimizes the currently
/// shown Monocle window, instead of leaving Windows' arbitrary foreground pick
/// (or the plain next-in-list order of a stack) to decide what takes over, we
/// restore the window the user was actually on just before — i.e. the previous
/// entry in this MRU history that is still tiled.
#[derive(Default)]
pub struct TwmState {
    pub state: TwmGlobalRuntimeTree,
    pub monocle: HashMap<WorkspaceId, bool>,
    pub mru: HashMap<WorkspaceId, Vec<isize>>,
    pub pending_reservation: Option<PendingReservation>,
    layout_cache: HashMap<WorkspaceId, PluginId>,
}

#[derive(Debug, Clone)]
pub enum TwmStateEvent {
    Changed,
}

event_manager!(TwmState, TwmStateEvent);

impl TwmState {
    fn initialize(&mut self) {
        let mut stored = super::storage::load_state();
        if let Some(ref s) = stored {
            self.state.paused = s.paused;
        }

        let vd = SluWorkspacesManager2::instance();
        vd.monitors.for_each(|(_, monitor)| {
            let active_workspace_id = monitor.active_workspace_id().clone();
            for row in monitor.workspaces.rows() {
                for workspace in row {
                    // Windows on inactive workspaces are minimized by the virtual desktop
                    // manager to hide them and must keep their slot; on the active workspace
                    // a minimized window was minimized by the user and must not get one,
                    // otherwise the layout shows an empty tile until the next re-render.
                    let should_be_managed = if workspace.id == active_workspace_id {
                        WindowManagerV2::should_be_managed
                    } else {
                        WindowManagerV2::should_be_managed_ignoring_minimized
                    };

                    let managed_windows: Vec<isize> = workspace
                        .windows
                        .iter()
                        .copied()
                        .filter(|&hwnd| should_be_managed(Window::from(hwnd).hwnd()))
                        .collect();
                    let live_set: std::collections::HashSet<isize> =
                        managed_windows.iter().copied().collect();

                    let mut tree = if let Some((restored, is_monocle)) = stored
                        .as_mut()
                        .and_then(|s| s.workspaces.remove(&workspace.id))
                        .and_then(|entry| super::storage::restore_workspace_tree(entry, &live_set))
                    {
                        if is_monocle {
                            self.monocle.insert(workspace.id.clone(), true);
                        }
                        restored
                    } else {
                        Self::create_tree(&workspace.id)
                    };

                    for hwnd in managed_windows {
                        if !tree.contains(&hwnd) {
                            let residual = tree.add_to_tiled(hwnd);
                            for w in residual {
                                tree.add_to_floating(w);
                            }
                        }
                    }
                    self.state.workspaces.insert(workspace.id.clone(), tree);
                }
            }
        });

        SluWorkspacesManager2::subscribe(|event| {
            WindowManagerV2::process_vd_event(event).log_error();
        });

        HookManager::subscribe(|(event, origin)| {
            WindowManagerV2::process_win_event(event, origin).log_error()
        });

        TwmState::subscribe(|event| match event {
            TwmStateEvent::Changed => super::storage::request_save(),
        });

        self.recompute_paused_by_monitor();
        UserAppsManager::subscribe(|_event| {
            let mut state = WM_STATE.lock();
            if state.recompute_paused_by_monitor() {
                TwmState::send(TwmStateEvent::Changed);
            }
        });

        let settings = FULL_STATE.load();
        for workspace_id in self.state.workspaces.keys() {
            self.layout_cache.insert(
                workspace_id.clone(),
                settings.get_wm_layout_id(workspace_id),
            );
        }
    }

    pub fn remove_workspace(&mut self, workspace_id: &WorkspaceId) {
        self.state.workspaces.remove(workspace_id);
        self.monocle.remove(workspace_id);
        self.mru.remove(workspace_id);
        self.layout_cache.remove(workspace_id);
        if self
            .pending_reservation
            .as_ref()
            .is_some_and(|r| &r.workspace_id == workspace_id)
        {
            self.pending_reservation = None;
        }
    }

    pub fn on_settings_changed(&mut self) {
        let settings = FULL_STATE.load();
        let workspace_ids: Vec<WorkspaceId> = self.state.workspaces.keys().cloned().collect();
        for workspace_id in workspace_ids {
            let new_id = settings.get_wm_layout_id(&workspace_id);
            if self.layout_cache.get(&workspace_id) == Some(&new_id) {
                continue;
            }

            self.layout_cache.insert(workspace_id.clone(), new_id);
            if self.monocle.get(&workspace_id).copied().unwrap_or(false) {
                continue;
            }

            let new_tree = Self::create_tree(&workspace_id);
            self.change_layout(&workspace_id, new_tree);
        }
    }

    fn create_tree(workspace_id: &WorkspaceId) -> TwmRuntimeTree {
        let settings = FULL_STATE.load();
        let layout = settings.get_wm_layout(workspace_id);
        TwmRuntimeTree::from_plugin(&layout)
    }

    fn get_or_insert_tree_mut(&mut self, workspace_id: &WorkspaceId) -> &mut TwmRuntimeTree {
        self.state
            .workspaces
            .entry(workspace_id.clone())
            .or_insert_with(|| Self::create_tree(workspace_id))
    }

    fn try_add_to_layout_categorized(window: &Window, tree: &mut TwmRuntimeTree) -> bool {
        if !FULL_STATE
            .load()
            .settings
            .by_widget
            .wm
            .auto_stacking_by_category
        {
            return false;
        }

        let Some(searching) = window.slu_category() else {
            return false;
        };

        let Some(found_node_id) = tree
            .iter()
            .find(|node| {
                matches!(node.kind, TwmNodeKind::Leaf | TwmNodeKind::Stack)
                    && node.windows.iter().any(|w| {
                        Window::from(*w)
                            .slu_category()
                            .is_some_and(|c| c == searching)
                    })
            })
            .map(|n| n.id)
        else {
            return false;
        };

        let node = tree.nodes.get_mut(&found_node_id).unwrap();

        if node.kind != TwmNodeKind::Stack {
            node.kind = TwmNodeKind::Stack;
            node.stack_policy = TwmStackPolicy::Manual;
        }

        node.windows.push(window.address());
        node.active_window = Some(window.address());
        tree.window_map.insert(
            window.address(),
            WindowLocation::Tiled(found_node_id, std::time::SystemTime::now()),
        );

        true
    }

    pub fn is_managed(&self, window: &Window) -> bool {
        let id = window.address();
        self.state.workspaces.values().any(|t| t.contains(&id))
    }

    pub fn is_tiled(&self, window: &Window) -> bool {
        let id = window.address();
        self.state.workspaces.values().any(|t| t.is_tiled(&id))
    }

    /// The workspace a window currently belongs to, if any.
    pub fn workspace_id_of(&self, window_id: isize) -> Option<WorkspaceId> {
        self.state
            .workspaces
            .iter()
            .find(|(_, t)| t.contains(&window_id))
            .map(|(id, _)| id.clone())
    }

    /// Whether the given workspace is currently in Monocle mode.
    pub fn is_monocle_workspace(&self, workspace_id: &WorkspaceId) -> bool {
        self.monocle.get(workspace_id).copied().unwrap_or(false)
    }

    /// Whether the given workspace's active layout is a single-stack Monocle
    /// configured to keep MRU succession — i.e. the `@default/wm-monocle` or
    /// `@default/wm-monocle-mru` layout (distinct from a raw `ToggleMonocle`).
    fn is_layout_monocle(&self, workspace_id: &WorkspaceId) -> bool {
        let Some(id) = self.layout_cache.get(workspace_id) else {
            return false;
        };
        let id = id.as_str();
        id == WM_MONOCLE_MRU_LAYOUT || id == "@default/wm-monocle"
    }

    /// Whether the given workspace maintains an MRU succession stack: either it
    /// is toggled into Monocle mode, or its layout is a monotonous Monocle
    /// layout (`@default/wm-monocle` / `@default/wm-monocle-mru`). MRU succession
    /// (and, for the MRU layout, MRU-aware stack cycling) applies in both cases.
    pub fn maintains_mru(&self, workspace_id: &WorkspaceId) -> bool {
        self.is_monocle_workspace(workspace_id) || self.is_layout_monocle(workspace_id)
    }

    /// Whether the given workspace is using the MRU-driven Monocle layout
    /// (`@default/wm-monocle-mru`). Such workspaces cycle their stack in MRU
    /// order and expose their succession stack to the predictive dock.
    ///
    /// NOTE: the layout cache only reflects the persisted `default_layout`
    /// (and any runtime layout the user picked in settings). A workspace that
    /// was toggled into raw Monocle via `ToggleMonocle` is *not* MRU-equipped —
    /// only the explicit `wm-monocle-mru` layout is.
    #[allow(dead_code)] // reserved: future Monocle-MRU integration callers
    pub fn is_monocle_mru_workspace(&self, workspace_id: &WorkspaceId) -> bool {
        self.layout_cache
            .get(workspace_id)
            .is_some_and(|id| id.as_str() == WM_MONOCLE_MRU_LAYOUT)
    }

    /// The window manager's focus-prediction mode (feedback vs autofocus).
    ///
    /// SAFETY-CRITICAL: this is read at every minimize to decide whether the WM
    /// may auto-activate a predicted successor. The DEFAULT is `Feedback`,
    /// which NEVER focuses a window the model suggests — it only records MRU /
    /// emits state so a visual layer (dock highlight / suggested-next border)
    /// can show it. Auto activation happens ONLY in `AutoFocus` mode, which the
    /// user must explicitly enable.
    pub fn predictive_mode(&self) -> WmPredictiveMode {
        FULL_STATE.load().settings.by_widget.wm.predictive
    }

    /// Record `window_id` as the most-recently-focused window of its workspace.
    ///
    /// Keeps the MRU list in sync with the live tree: dropping entries that are
    /// no longer tiled prevents stale windows (closed / floated / re-homed)
    /// from being picked as the minimization successor.
    pub fn record_focus(&mut self, window_id: isize) {
        let Some(workspace_id) = self.workspace_id_of(window_id) else {
            return;
        };
        // Only Monocle workspaces (toggled or via a Monocle layout) participate
        // in MRU succession.
        if !self.maintains_mru(&workspace_id) {
            return;
        }
        // Only windows that occupy a tiled slot can act as a successor. Resolve
        // tile membership and the current MRU list into owned data first so we
        // never hold overlapping borrows of `self` while mutating `self.mru`.
        let tiled_now: std::collections::HashSet<isize> = self
            .state
            .workspaces
            .get(&workspace_id)
            .map(|tree| {
                tree.iter()
                    .flat_map(|n| n.windows.iter().copied())
                    .collect()
            })
            .unwrap_or_default();
        let list = self.mru.entry(workspace_id.clone()).or_default();

        // Drop references to windows that are no longer tiled (closed / floated /
        // re-homed) so we never hand them out as a future successor.
        list.retain(|w| tiled_now.contains(w));
        list.retain(|&w| w != window_id);
        list.insert(0, window_id);
    }

    /// Removes a window from its workspace MRU list (e.g. after it was removed
    /// from the tiling tree). Returns nothing meaningful; kept simple.
    pub fn drop_from_mru(&mut self, window_id: isize) {
        for list in self.mru.values_mut() {
            list.retain(|&w| w != window_id);
        }
    }

    /// The most-recently-focused other window of `workspace_id` that is still
    /// tiled and is not `excluded`, in the order they should be considered
    /// (strictly MRU). Returns the first suitable candidate, if any.
    pub fn most_recent_tiled_sibling(
        &self,
        workspace_id: &WorkspaceId,
        excluded: isize,
    ) -> Option<isize> {
        let tree = self.state.workspaces.get(workspace_id)?;
        self.mru
            .get(workspace_id)
            .into_iter()
            .flatten()
            .copied()
            .find(|&w| w != excluded && tree.is_tiled(&w))
    }

    /// The MRU succession stack of the given workspace, oldest→newest, meaning
    /// the most-recently-focused still-tiled window is LAST (the first "hot to
    /// switch to" window is the head forwarded to the predictive dock).
    ///
    /// Only returned for workspaces that maintain MRU (Monocle / Monocle+MRU).
    /// Used by the predictive-dock bridge to seed candidates with the windows
    /// the user actually moved between, so the dock highlight matches the
    /// monocle's MRU succession instead of guessing from global habits.
    pub fn mru_succession(&self, workspace_id: &WorkspaceId) -> Vec<isize> {
        let Some(tree) = self.state.workspaces.get(workspace_id) else {
            return Vec::new();
        };
        self.mru
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|w| tree.is_tiled(w))
            .collect()
    }

    /// Flattened heads of every MRU succession stack that is still tiled,
    /// newest MRU head first. Used by the predictive dock to learn which window
    /// a Monocle / Monocle+MRU workspace would switch to next, independent of
    /// which monitor is currently active — the dock spans all monitors.
    pub fn succession_heads(&self) -> Vec<isize> {
        let mut heads = Vec::new();
        for workspace_id in self.state.workspaces.keys() {
            if !self.maintains_mru(workspace_id) {
                continue;
            }
            heads.extend(self.mru_succession(workspace_id));
        }
        heads
    }

    pub fn add_to_floating(&mut self, window: &Window, workspace_id: &WorkspaceId) {
        let tree = self.get_or_insert_tree_mut(workspace_id);
        tree.add_to_floating(window.address());
    }

    pub fn reserve(&mut self, side: TwmReservation) {
        let foreground = Window::get_foregrounded();
        if !self.is_tiled(&foreground) {
            return;
        }

        let window_id = foreground.address();
        for (ws_id, tree) in &self.state.workspaces {
            if let Some(node_id) = tree.node_of_window(&window_id) {
                self.pending_reservation = Some(PendingReservation {
                    workspace_id: ws_id.clone(),
                    node_id,
                    side,
                });
                emit_to_webviews(SeelenEvent::WMSetReservation, Some(side));
                return;
            }
        }
    }

    pub fn cancel_reservation(&mut self) {
        self.pending_reservation = None;
        emit_to_webviews(SeelenEvent::WMSetReservation, None::<TwmReservation>);
    }

    fn apply_reservation(
        &mut self,
        window: &Window,
        workspace_id: &WorkspaceId,
        node_id: NodeId,
        side: TwmReservation,
    ) {
        match side {
            TwmReservation::Float => {
                self.add_to_floating(window, workspace_id);
                twm_set_rect_to_float_initial_size(window, &window.monitor()).log_error();
            }
            TwmReservation::Stack => {
                let tree = self.get_or_insert_tree_mut(workspace_id);
                if let Some(node) = tree.nodes.get_mut(&node_id) {
                    if node.kind != TwmNodeKind::Stack {
                        node.kind = TwmNodeKind::Stack;
                        node.stack_policy = TwmStackPolicy::Manual;
                    }
                    node.windows.push(window.address());
                    node.active_window = Some(window.address());
                    tree.window_map.insert(
                        window.address(),
                        WindowLocation::Tiled(node_id, std::time::SystemTime::now()),
                    );
                } else {
                    let residual = tree.add_to_tiled(window.address());
                    for w in residual {
                        tree.add_to_floating(w);
                    }
                }
            }
            side => {
                let tree = self.get_or_insert_tree_mut(workspace_id);
                let placed = tree.split_node_for_reservation(node_id, side, window.address());
                if !placed {
                    let residual = tree.add_to_tiled(window.address());
                    for w in residual {
                        tree.add_to_floating(w);
                    }
                }
            }
        }
    }

    pub fn add_to_layout(&mut self, window: &Window, workspace_id: &WorkspaceId) {
        if let Some(reservation) = self.pending_reservation.take() {
            emit_to_webviews(SeelenEvent::WMSetReservation, None::<TwmReservation>);
            if &reservation.workspace_id == workspace_id {
                self.apply_reservation(window, workspace_id, reservation.node_id, reservation.side);
                return;
            }
            // workspace mismatch: reservation discarded, fall through to normal layout
        }

        let tree = self.get_or_insert_tree_mut(workspace_id);

        if Self::try_add_to_layout_categorized(window, tree) {
            return;
        }

        let residual = tree.add_to_tiled(window.address());
        for w in residual {
            tree.add_to_floating(w);
            twm_set_rect_to_float_initial_size(window, &window.monitor()).log_error();
        }
    }

    pub fn remove(&mut self, window: &Window) {
        let window_id = window.address();
        for tree in self.state.workspaces.values_mut() {
            if tree.contains(&window_id) {
                let residual = tree.remove_window(&window_id);
                for w in residual {
                    tree.add_to_floating(w);
                    twm_set_rect_to_float_initial_size(window, &window.monitor()).log_error();
                }
                break;
            }
        }
    }

    pub fn get_tree_for_window_mut(
        &mut self,
        window: &Window,
    ) -> Option<(WorkspaceId, &mut TwmRuntimeTree)> {
        let window_id = window.address();
        let workspace_id = self
            .state
            .workspaces
            .iter()
            .find(|(_, t)| t.contains(&window_id))
            .map(|(id, _)| id.clone())?;
        let tree = self.state.workspaces.get_mut(&workspace_id)?;
        Some((workspace_id, tree))
    }

    /// Updates cached `node.rect` for a window when layout positions are applied.
    /// Uses `try_lock` internally; call this from non-lock-holding contexts.
    pub fn set_cached_node_rect(&mut self, window_id: isize, rect: Rect) {
        for tree in self.state.workspaces.values_mut() {
            if let Some(node_id) = tree.node_of_window(&window_id)
                && let Some(node) = tree.nodes.get_mut(&node_id)
            {
                node.rect = Some(rect);
                return;
            }
        }
    }

    pub fn update_size(
        &mut self,
        window: &Window,
        axis: Axis,
        percentage: f32,
        relative: bool,
    ) -> Result<()> {
        let window_id = window.address();

        let workspace_id = self
            .state
            .workspaces
            .iter()
            .find(|(_, t)| t.contains(&window_id))
            .map(|(id, _)| id.clone());

        let Some(workspace_id) = workspace_id else {
            return Ok(());
        };

        let tree = self.state.workspaces.get(&workspace_id).unwrap();

        if tree.is_floating(&window_id) {
            let mut rect = window.inner_rect()?;
            match axis {
                Axis::Horizontal | Axis::Left | Axis::Right => {
                    let width = (rect.right - rect.left) as f32;
                    let center_x = rect.left + (width / 2.0) as i32;
                    let new_width = (width * (1.0 + percentage / 100.0)) as i32;
                    rect.left = center_x - new_width / 2;
                    rect.right = center_x + new_width / 2;
                }
                Axis::Vertical | Axis::Top | Axis::Bottom => {
                    let height = (rect.bottom - rect.top) as f32;
                    let center_y = rect.top + (height / 2.0) as i32;
                    let new_height = (height * (1.0 + percentage / 100.0)) as i32;
                    rect.top = center_y - new_height / 2;
                    rect.bottom = center_y + new_height / 2;
                }
            }
            let mut positions = HashMap::new();
            positions.insert(window_id, rect);
            return Handlers::set_app_windows_positions(positions);
        }

        let Some(leaf_node_id) = tree.node_of_window(&window_id) else {
            return Err("Trying to change size of an unmanaged window".into());
        };

        let wanted_kind = match axis {
            Axis::Horizontal | Axis::Left | Axis::Right => TwmNodeKind::Horizontal,
            Axis::Vertical | Axis::Top | Axis::Bottom => TwmNodeKind::Vertical,
        };

        // Walk up via parent links to find the first ancestor of matching kind
        // with ≥2 non-empty children, then filter siblings by side direction.
        let mut current_id = leaf_node_id;
        loop {
            let Some(parent_id) = tree.nodes[&current_id].parent else {
                log::warn!("Can't change size if the window is alone on axis");
                return Ok(());
            };
            let parent = &tree.nodes[&parent_id];
            if parent.kind == wanted_kind {
                let child_idx = parent
                    .children
                    .iter()
                    .position(|&c| c == current_id)
                    .unwrap();
                let non_empty_count = parent
                    .children
                    .iter()
                    .filter(|&&c| tree.has_any_windows(c))
                    .count();
                if non_empty_count >= 2 {
                    let sibling_ids: Vec<u64> = parent
                        .children
                        .iter()
                        .enumerate()
                        .filter(|&(idx, &c)| {
                            let correct_side = match axis {
                                Axis::Horizontal | Axis::Vertical => true,
                                Axis::Left | Axis::Top => idx < child_idx,
                                Axis::Right | Axis::Bottom => idx > child_idx,
                            };
                            idx != child_idx && correct_side && tree.has_any_windows(c)
                        })
                        .map(|(_, &c)| c)
                        .collect();

                    if sibling_ids.is_empty() {
                        log::warn!(
                            "Can't change size at {axis:?} if there are no other windows on that side"
                        );
                        return Ok(());
                    }

                    let node_of_window_id = parent.children[child_idx];
                    let tree_mut = self.state.workspaces.get_mut(&workspace_id).unwrap();

                    let total_pie: f32 = sibling_ids
                        .iter()
                        .map(|&id| tree_mut.nodes[&id].grow_factor)
                        .sum();
                    let window_portion = tree_mut.nodes[&node_of_window_id].grow_factor;
                    let to_grow =
                        if relative { window_portion } else { total_pie } * percentage / 100.0;
                    let to_reduce = to_grow / sibling_ids.len() as f32;

                    tree_mut
                        .nodes
                        .get_mut(&node_of_window_id)
                        .unwrap()
                        .grow_factor += to_grow;
                    for sib_id in sibling_ids {
                        tree_mut.nodes.get_mut(&sib_id).unwrap().grow_factor -= to_reduce;
                    }

                    Self::send(TwmStateEvent::Changed);
                    return Ok(());
                }
            }
            current_id = parent_id;
        }
    }

    pub fn change_layout(&mut self, workspace_id: &WorkspaceId, mut new_layout: TwmRuntimeTree) {
        let Some(old) = self.state.workspaces.get_mut(workspace_id) else {
            return;
        };

        let windows = old.drain_tiled();
        for floating in old.window_map.keys() {
            new_layout.add_to_floating(*floating);
        }

        for w in windows {
            let residuals = new_layout.add_to_tiled(w);
            for r in residuals {
                new_layout.add_to_floating(r);
            }
        }

        *old = new_layout;
        Self::send(TwmStateEvent::Changed);
    }

    pub fn toggle_paused(&mut self) {
        self.state.paused = !self.state.paused;
        Self::send(TwmStateEvent::Changed);
    }

    /// Recomputes `paused_by_monitor` from the live interactable-windows list.
    /// Returns `true` if the computed value changed.
    pub fn recompute_paused_by_monitor(&mut self) -> bool {
        let mut computed: HashMap<seelen_core::system_state::MonitorId, bool> = HashMap::new();
        for w in UserAppsManager::instance().interactable_windows.to_vec() {
            let flag = (w.is_zoomed || w.is_fullscreen) && !w.is_iconic;
            let entry = computed.entry(w.monitor.clone()).or_insert(false);
            *entry = *entry || flag;
        }

        if computed == self.state.paused_by_monitor {
            return false;
        }
        self.state.paused_by_monitor = computed;
        true
    }

    pub fn toggle_monocle(&mut self, workspace_id: &WorkspaceId) {
        let is_monocle = self.monocle.entry(workspace_id.clone()).or_insert(false);
        *is_monocle = !*is_monocle;

        let layout = if *is_monocle {
            TwmRuntimeTree::from_plugin(&TwmPlugin::monocle())
        } else {
            TwmRuntimeTree::from_plugin(&FULL_STATE.load().get_wm_layout(workspace_id))
        };
        self.change_layout(workspace_id, layout);
        Self::send(TwmStateEvent::Changed);
    }

    pub fn swap_tiled_windows(
        &mut self,
        a: &Window,
        b: &Window,
        workspace_id: &WorkspaceId,
    ) -> Result<()> {
        if a == b {
            return Ok(());
        }
        log::trace!("swapping windows ({:x}, {:x})", a.address(), b.address());
        let tree = self
            .state
            .workspaces
            .get_mut(workspace_id)
            .ok_or("Workspace not found")?;
        tree.swap_nodes_by_windows(a.address(), b.address());
        Self::send(TwmStateEvent::Changed);
        Ok(())
    }

    pub fn get_nearest_tiled_window_to_rect(
        &self,
        rect: &Rect,
        workspace_id: &WorkspaceId,
    ) -> Option<isize> {
        let tree = self.state.workspaces.get(workspace_id)?;
        let node_id = tree.get_nearest_leaf_to_rect(rect)?;
        tree.face_of_node(node_id)
    }

    pub fn get_nearest_tiled_window_at_side(
        &self,
        source_id: isize,
        source_rect: &Rect,
        workspace_id: &WorkspaceId,
        side: Direction,
    ) -> Option<isize> {
        fn horizontal_overlap(a: &Rect, b: &Rect) -> i32 {
            let left = a.left.max(b.left);
            let right = a.right.min(b.right);

            (right - left).max(0)
        }

        fn vertical_overlap(a: &Rect, b: &Rect) -> i32 {
            let top = a.top.max(b.top);
            let bottom = a.bottom.min(b.bottom);

            (bottom - top).max(0)
        }

        fn perpendicular_x_distance(a: &Rect, b: &Rect) -> i32 {
            if a.right < b.left {
                b.left - a.right
            } else if b.right < a.left {
                a.left - b.right
            } else {
                0
            }
        }

        fn perpendicular_y_distance(a: &Rect, b: &Rect) -> i32 {
            if a.bottom < b.top {
                b.top - a.bottom
            } else if b.bottom < a.top {
                a.top - b.bottom
            } else {
                0
            }
        }

        let tree = self.state.workspaces.get(workspace_id)?;
        tree.iter()
            .filter(|n| matches!(n.kind, TwmNodeKind::Leaf | TwmNodeKind::Stack))
            .filter_map(|n| {
                let rect = n.rect.as_ref()?;

                let (primary_distance, perpendicular_distance, overlap) = match side {
                    Direction::Right => {
                        if rect.left < source_rect.right {
                            return None;
                        }

                        (
                            rect.left - source_rect.right,
                            perpendicular_y_distance(source_rect, rect),
                            vertical_overlap(source_rect, rect),
                        )
                    }

                    Direction::Left => {
                        if rect.right > source_rect.left {
                            return None;
                        }

                        (
                            source_rect.left - rect.right,
                            perpendicular_y_distance(source_rect, rect),
                            vertical_overlap(source_rect, rect),
                        )
                    }

                    Direction::Down => {
                        if rect.top < source_rect.bottom {
                            return None;
                        }

                        (
                            rect.top - source_rect.bottom,
                            perpendicular_x_distance(source_rect, rect),
                            horizontal_overlap(source_rect, rect),
                        )
                    }

                    Direction::Up => {
                        if rect.bottom > source_rect.top {
                            return None;
                        }

                        (
                            source_rect.top - rect.bottom,
                            perpendicular_x_distance(source_rect, rect),
                            horizontal_overlap(source_rect, rect),
                        )
                    }
                };

                let perpendicular_penalty = perpendicular_distance * perpendicular_distance;
                let overlap_bonus = overlap * 100;
                let score = primary_distance * 1000 + perpendicular_penalty - overlap_bonus;

                Some((n.id, score))
            })
            .min_by_key(|&(_, score)| score)
            .and_then(|(node_id, _)| tree.face_of_node(node_id))
            .filter(|&face_id| face_id != source_id)
    }

    pub fn restore_stacks(&self) {
        let mut active_ids = std::collections::HashSet::new();
        SluWorkspacesManager2::instance()
            .monitors
            .for_each(|(_, monitor)| {
                active_ids.insert(monitor.active_workspace_id().clone());
            });

        for (workspace_id, tree) in &self.state.workspaces {
            if !active_ids.contains(workspace_id) {
                continue;
            }

            for node in tree {
                if !matches!(node.kind, TwmNodeKind::Leaf | TwmNodeKind::Stack) {
                    continue;
                }

                if let Some(active) = node.active_window {
                    MINIMIZED_BY_STACK.remove_sync(&active);
                    let window = Window::from(active);
                    // only sanitizes visibility, never activates: focus is the caller's job
                    // (see `reveal_stack_window`).
                    if window.is_minimized() {
                        window.show_window(SW_SHOWNOACTIVATE).log_error();
                        // a restored window can be drawn above the focused one even without
                        // activation, so keep the focused managed window on top.
                        let foreground = Window::get_foregrounded();
                        if self.is_managed(&foreground) {
                            WindowsApi::set_z_order(foreground.hwnd(), HWND_TOP).log_error();
                        }
                    }

                    for w in &node.windows {
                        if *w != active {
                            let _ = MINIMIZED_BY_STACK.insert_sync(*w);
                            Window::from(*w).show_window(SW_FORCEMINIMIZE).log_error();
                        }
                    }
                }
            }
        }
    }

    pub fn set_stack_active_window(&mut self, window: &Window) -> Result<()> {
        let window_id = window.address();
        let Some((_ws_id, tree)) = self.get_tree_for_window_mut(window) else {
            return Ok(());
        };
        let Some(node_id) = tree.node_of_window(&window_id) else {
            return Ok(());
        };
        let node = tree.nodes.get_mut(&node_id).ok_or("Node not found")?;

        // Already active: also covers the `WindowUnminimizedByUser` echo of `restore_stacks`
        // restoring it, which must not steal the focus.
        if node.kind != TwmNodeKind::Stack || node.active_window == Some(window_id) {
            return Ok(());
        }

        node.active_window = Some(window_id);
        Self::reveal_stack_window(window);
        Self::send(TwmStateEvent::Changed);
        Ok(())
    }

    /// Forces `window` to become the active window of its stack AND focuses it,
    /// even if it is already the recorded active window (but happened to lack
    /// keyboard/OS focus, as after a minimize). Used by MRU succession on
    /// Monocle workspaces: `set_stack_active_window` early-returns for an
    /// already-active window, but that window is often visible-but-unfocused
    /// after a minimize, and only focusing it gives the expected result.
    pub fn force_active_and_focus(&mut self, window: &Window) -> Result<()> {
        let window_id = window.address();
        let Some((_ws_id, tree)) = self.get_tree_for_window_mut(window) else {
            return Ok(());
        };
        let Some(node_id) = tree.node_of_window(&window_id) else {
            return Ok(());
        };
        let node = tree.nodes.get_mut(&node_id).ok_or("Node not found")?;
        if node.kind != TwmNodeKind::Stack {
            return Ok(());
        }
        node.active_window = Some(window_id);
        Self::reveal_stack_window(window);
        Self::send(TwmStateEvent::Changed);
        Ok(())
    }

    pub fn cycle_stack(&mut self, window: &Window, way: StepWay) -> Result<()> {
        let window_id = window.address();
        let Some(workspace_id) = self.workspace_id_of(window_id) else {
            return Ok(());
        };

        // Read the stack state without a mutable borrow so we can consult the
        // MRU list (a sibling field) in the same step.
        let (is_stack, active, node_id, stack_windows) = {
            let Some(tree) = self.state.workspaces.get(&workspace_id) else {
                return Ok(());
            };
            let Some(node_id) = tree.node_of_window(&window_id) else {
                return Ok(());
            };
            let Some(node) = tree.nodes.get(&node_id) else {
                return Ok(());
            };
            (
                node.kind == TwmNodeKind::Stack,
                node.active_window,
                node_id,
                node.windows.clone(),
            )
        };

        if !is_stack {
            return Ok(());
        }
        let Some(active) = active else {
            return Ok(());
        };

        // Decide the next stack face.
        let next = if self.maintains_mru(&workspace_id) {
            // Monocle (+ MRU) workspaces cycle in most-recently-used order:
            // `Next` restores the most-recent sibling; `Prev` walks back to the
            // least-recently-used still-tiled sibling (mirrors Alt+Tab).
            let tiled_siblings: std::collections::HashSet<isize> = self
                .state
                .workspaces
                .get(&workspace_id)
                .map(|t| t.iter().flat_map(|n| n.windows.iter().copied()).collect())
                .unwrap_or_default();
            let mut order: Vec<isize> = self
                .mru
                .get(&workspace_id)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|w| tiled_siblings.contains(w) && *w != active)
                .collect();
            if order.is_empty() {
                // MRU unknown or stale — fall back to plain insertion order.
                order = stack_windows
                    .iter()
                    .copied()
                    .filter(|w| *w != active)
                    .collect();
            }
            match way {
                StepWay::Next => order.first().copied(),
                StepWay::Prev => order.last().copied(),
            }
        } else {
            // Plain circular order (existing behavior for non-monocle stacks).
            let len = stack_windows.len();
            if len == 0 {
                return Ok(());
            }
            let pos = stack_windows.iter().position(|&w| w == active).unwrap_or(0);
            let next_pos = if way == StepWay::Next {
                (pos + 1) % len
            } else {
                (pos + len - 1) % len
            };
            Some(stack_windows[next_pos])
        };

        let Some(next) = next else {
            return Ok(());
        };
        let Some((_, tree)) = self.get_tree_for_window_mut(window) else {
            return Ok(());
        };
        let Some(node) = tree.nodes.get_mut(&node_id) else {
            return Ok(());
        };
        node.active_window = Some(next);
        Self::reveal_stack_window(&Window::from(next));
        Self::send(TwmStateEvent::Changed);
        Ok(())
    }

    /// Restores and focuses the new active window of a stack. The siblings are minimized
    /// afterwards by [`Self::restore_stacks`] on the `Changed` event.
    fn reveal_stack_window(window: &Window) {
        MINIMIZED_BY_STACK.remove_sync(&window.address());
        window.unminimize().log_error();
        window.focus().log_error();
    }
}

// keep in sync with the bounds enforced by the settings GUI (380p - 720p)
const FLOATING_MIN_WIDTH: f64 = 676.0;
const FLOATING_MAX_WIDTH: f64 = 1280.0;
const FLOATING_MIN_HEIGHT: f64 = 380.0;
const FLOATING_MAX_HEIGHT: f64 = 720.0;

pub fn twm_set_rect_to_float_initial_size(window: &Window, monitor: &Monitor) -> Result<()> {
    let guard = FULL_STATE.load();
    if !guard.settings.by_widget.wm.enabled {
        return Ok(());
    }
    let config = &guard.settings.by_widget.wm.floating;
    let width = config.width.clamp(FLOATING_MIN_WIDTH, FLOATING_MAX_WIDTH);
    let height = config
        .height
        .clamp(FLOATING_MIN_HEIGHT, FLOATING_MAX_HEIGHT);

    let monitor_dpi = monitor.scale_factor()?;
    let monitor_rect = monitor.rect()?;
    let monitor_width = monitor_rect.right - monitor_rect.left;
    let monitor_height = monitor_rect.bottom - monitor_rect.top;

    let window_width = (width * monitor_dpi) as i32;
    let window_height = (height * monitor_dpi) as i32;

    let x = monitor_rect.left + (monitor_width - window_width) / 2;
    let y = monitor_rect.top + (monitor_height - window_height) / 2;

    set_app_window_position(
        window,
        Rect {
            left: x,
            top: y,
            right: x + window_width,
            bottom: y + window_height,
        },
    )
}
