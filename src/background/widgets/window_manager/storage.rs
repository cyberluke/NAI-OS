use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::LazyLock,
    time::SystemTime,
};

use seelen_core::state::{
    NodeId, TwmRuntimeNode, TwmRuntimeTree, WindowId, WindowLocation, WorkspaceId,
    twm::TwmNodeKind,
};
use serde::{Deserialize, Serialize};
use slu_utils::{Debounce, debounce};
use windows::Win32::{
    Foundation::{CloseHandle, FILETIME, HWND},
    System::{
        RemoteDesktop::{ProcessIdToSessionId, WTSFreeMemory, WTSINFOW, WTSQuerySessionInformationW, WTSSessionInfo},
        Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

use crate::{
    error::ResultLogExt,
    utils::{atomic_write_file, constants::SEELEN_COMMON},
};

use super::state_v2::{TwmState, WM_STATE};

/// Process identity `(pid, creation_time_100ns)` used to avoid misattributing
/// a recycled Win32 `HWND` across an app restart within the same logon session.
pub type ProcessIdentity = (u32, u64);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TwmStoredState {
    pub paused: bool,
    pub workspaces: HashMap<WorkspaceId, TwmStoredWorkspace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwmStoredWorkspace {
    pub root: NodeId,
    pub nodes: HashMap<NodeId, TwmRuntimeNode>,
    #[serde(default)]
    pub floating: Vec<WindowId>,
    #[serde(default)]
    pub monocle: bool,
    #[serde(default)]
    pub window_identities: HashMap<WindowId, ProcessIdentity>,
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub fn window_process_identity(hwnd: WindowId) -> Option<ProcessIdentity> {
    let mut pid = 0u32;
    let thread_id = unsafe { GetWindowThreadProcessId(HWND(hwnd as _), Some(&mut pid)) };
    if thread_id == 0 || pid == 0 {
        return None;
    }

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe {
        GetProcessTimes(
            handle,
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    ok.ok()?;
    Some((pid, filetime_to_u64(creation)))
}

/// Stable identifier for the current OS logon session (`"<session_id>_<logon_time>"`).
/// Changes across logouts and reboots so persisted TWM layouts only survive app restarts
/// within the same Windows logon session.
fn logon_key() -> Option<String> {
    let mut session_id = 0u32;
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session_id).ok()? };

    let mut buffer = windows_core::PWSTR::null();
    let mut bytes = 0u32;
    unsafe {
        WTSQuerySessionInformationW(
            None,
            session_id,
            WTSSessionInfo,
            &mut buffer,
            &mut bytes,
        )
        .ok()?;
    }

    let result = if !buffer.is_null() && bytes as usize >= std::mem::size_of::<WTSINFOW>() {
        let info = unsafe { &*(buffer.as_ptr() as *const WTSINFOW) };
        Some(format!("{}_{}", session_id, info.LogonTime))
    } else {
        None
    };

    if !buffer.is_null() {
        unsafe { WTSFreeMemory(buffer.as_ptr().cast()) };
    }

    result
}

fn state_file_path() -> Option<PathBuf> {
    let key = logon_key()?;
    Some(SEELEN_COMMON.app_temp_dir().join(format!("twm_{key}.json")))
}

pub fn load_state() -> Option<TwmStoredState> {
    let path = state_file_path()?;
    let bytes = std::fs::read(&path).ok()?;
    match serde_json::from_slice::<TwmStoredState>(&bytes) {
        Ok(state) => Some(state),
        Err(err) => {
            log::warn!("Ignoring invalid persisted TWM state {}: {err}", path.display());
            None
        }
    }
}

pub fn request_save() {
    static SAVE_DEBOUNCER: LazyLock<Debounce<()>> = LazyLock::new(|| {
        debounce(
            |_| {
                let save = || -> crate::error::Result<()> {
                    let Some(path) = state_file_path() else {
                        return Ok(());
                    };
                    let snapshot = WM_STATE.lock().to_stored();
                    let bytes = serde_json::to_vec(&snapshot)?;
                    atomic_write_file(&path, &bytes)?;
                    log::trace!("Persisted TWM session state to {}", path.display());
                    Ok(())
                };
                save().log_error();
            },
            std::time::Duration::from_secs(2),
        )
    });

    SAVE_DEBOUNCER.call(());
}

impl TwmState {
    pub fn to_stored(&self) -> TwmStoredState {
        let mut workspaces = HashMap::with_capacity(self.state.workspaces.len());
        for (workspace_id, tree) in &self.state.workspaces {
            let floating: Vec<WindowId> = tree
                .window_map
                .iter()
                .filter_map(|(hwnd, loc)| matches!(loc, WindowLocation::Floating).then_some(*hwnd))
                .collect();

            let mut window_identities = HashMap::new();
            for &hwnd in tree.window_map.keys() {
                if let Some(ident) = window_process_identity(hwnd) {
                    window_identities.insert(hwnd, ident);
                }
            }

            workspaces.insert(
                workspace_id.clone(),
                TwmStoredWorkspace {
                    root: tree.root,
                    nodes: tree.nodes.clone(),
                    floating,
                    monocle: self.monocle.get(workspace_id).copied().unwrap_or(false),
                    window_identities,
                },
            );
        }

        TwmStoredState {
            paused: self.state.paused,
            workspaces,
        }
    }
}

/// Validates and repairs tree parent/child links reachable from `root`.
/// Returns `false` if the tree has no valid root node and must be discarded.
pub fn sanitize_structure(tree: &mut TwmRuntimeTree) -> bool {
    if tree.root == 0 || !tree.nodes.contains_key(&tree.root) {
        return false;
    }

    let mut visited = HashSet::new();
    let mut stack = vec![(tree.root, None)];

    while let Some((node_id, expected_parent)) = stack.pop() {
        if !visited.insert(node_id) {
            continue;
        }
        let existing_children = {
            let Some(node) = tree.nodes.get_mut(&node_id) else {
                continue;
            };
            node.parent = expected_parent;
            node.children.clone()
        };

        let mut deduped = Vec::with_capacity(existing_children.len());
        let mut seen_children = HashSet::new();
        for child_id in existing_children {
            if child_id != node_id
                && tree.nodes.contains_key(&child_id)
                && !visited.contains(&child_id)
                && seen_children.insert(child_id)
            {
                deduped.push(child_id);
                stack.push((child_id, Some(node_id)));
            }
        }

        if let Some(node) = tree.nodes.get_mut(&node_id) {
            node.children = deduped;
        }
    }

    tree.nodes.retain(|id, _| visited.contains(id));
    tree.nodes.contains_key(&tree.root)
}

/// Recomputes `next_id` and `window_map` from deserialized nodes and floating window IDs.
pub fn restore_runtime_indexes(tree: &mut TwmRuntimeTree, floating: &[WindowId]) {
    tree.next_id = tree.nodes.keys().copied().max().unwrap_or(0) + 1;
    tree.window_map.clear();

    let base_time = SystemTime::now();
    let mut order = 0u64;
    let node_ids: Vec<NodeId> = tree.iter().map(|n| n.id).collect();
    for node_id in node_ids {
        if let Some(node) = tree.nodes.get_mut(&node_id) {
            node.rect = None;
            if !matches!(node.kind, TwmNodeKind::Leaf | TwmNodeKind::Stack) {
                node.windows.clear();
                node.active_window = None;
                continue;
            }
            for &hwnd in &node.windows {
                let ts = base_time + std::time::Duration::from_nanos(order);
                order += 1;
                tree.window_map
                    .insert(hwnd, WindowLocation::Tiled(node_id, ts));
            }
            if node
                .active_window
                .is_some_and(|active| !node.windows.contains(&active))
            {
                node.active_window = node.windows.first().copied();
            }
        }
    }

    for &hwnd in floating {
        tree.window_map.entry(hwnd).or_insert(WindowLocation::Floating);
    }
}

/// Retains only windows present in `valid_windows`, repairing active stack members
/// and normalizing/reindexing any overflow back to floating.
pub fn retain_windows(tree: &mut TwmRuntimeTree, valid_windows: &HashSet<WindowId>) {
    for node in tree.nodes.values_mut() {
        node.windows.retain(|hwnd| valid_windows.contains(hwnd));
        if node
            .active_window
            .is_some_and(|active| !node.windows.contains(&active))
        {
            node.active_window = node.windows.first().copied();
        }
    }

    tree.window_map
        .retain(|hwnd, _| valid_windows.contains(hwnd));
    tree.normalize();
    let overflow = tree.reindex_windows();
    for hwnd in overflow {
        tree.add_to_floating(hwnd);
    }
}

/// Restores a stored workspace tree against `live_windows`, rejecting any HWND whose
/// `(pid, process_creation_time)` no longer matches the recorded identity.
pub fn restore_workspace_tree(
    stored: TwmStoredWorkspace,
    live_windows: &HashSet<WindowId>,
) -> Option<(TwmRuntimeTree, bool)> {
    restore_workspace_tree_with_probe(stored, live_windows, window_process_identity)
}

fn restore_workspace_tree_with_probe(
    stored: TwmStoredWorkspace,
    live_windows: &HashSet<WindowId>,
    probe_identity: impl Fn(WindowId) -> Option<ProcessIdentity>,
) -> Option<(TwmRuntimeTree, bool)> {
    let mut tree = TwmRuntimeTree {
        next_id: 1,
        root: stored.root,
        nodes: stored.nodes,
        window_map: HashMap::new(),
    };

    if !sanitize_structure(&mut tree) {
        return None;
    }

    restore_runtime_indexes(&mut tree, &stored.floating);

    let verified_live: HashSet<WindowId> = live_windows
        .iter()
        .copied()
        .filter(|hwnd| match stored.window_identities.get(hwnd) {
            Some(expected) => probe_identity(*hwnd).as_ref() == Some(expected),
            None => true,
        })
        .collect();

    retain_windows(&mut tree, &verified_live);
    Some((tree, stored.monocle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use seelen_core::state::twm::{TwmNodeLifetime, TwmStackPolicy};

    fn make_node(id: NodeId, parent: Option<NodeId>, kind: TwmNodeKind) -> TwmRuntimeNode {
        TwmRuntimeNode {
            id,
            parent,
            children: Vec::new(),
            kind,
            lifetime: TwmNodeLifetime::Permanent,
            priority: 0,
            initial_grow_factor: 1.0,
            condition: None,
            max_stack_size: None,
            stack_policy: TwmStackPolicy::Auto,
            grow_factor: 1.0,
            windows: Vec::new(),
            active_window: None,
            rect: None,
        }
    }

    #[test]
    fn sanitize_structure_rejects_missing_root_and_prunes_orphans() {
        let mut empty = TwmRuntimeTree::new();
        assert!(!sanitize_structure(&mut empty));

        let mut tree = TwmRuntimeTree::new();
        let mut root = make_node(1, None, TwmNodeKind::Horizontal);
        root.children = vec![2, 999]; // 999 does not exist
        let mut leaf = make_node(2, Some(99), TwmNodeKind::Leaf); // wrong parent
        leaf.windows = vec![10];
        let orphan = make_node(50, None, TwmNodeKind::Leaf);

        tree.root = 1;
        tree.nodes.insert(1, root);
        tree.nodes.insert(2, leaf);
        tree.nodes.insert(50, orphan);

        assert!(sanitize_structure(&mut tree));
        assert_eq!(tree.nodes[&1].children, vec![2]);
        assert_eq!(tree.nodes[&2].parent, Some(1));
        assert!(!tree.nodes.contains_key(&50));
    }

    #[test]
    fn restore_workspace_rejects_recycled_hwnd_identity_mismatch() {
        let mut root = make_node(1, None, TwmNodeKind::Horizontal);
        root.children = vec![2, 3];
        let mut leaf_a = make_node(2, Some(1), TwmNodeKind::Leaf);
        leaf_a.windows = vec![100];
        leaf_a.active_window = Some(100);
        let mut leaf_b = make_node(3, Some(1), TwmNodeKind::Leaf);
        leaf_b.windows = vec![200];
        leaf_b.active_window = Some(200);

        let stored = TwmStoredWorkspace {
            root: 1,
            nodes: HashMap::from([(1, root), (2, leaf_a), (3, leaf_b)]),
            floating: vec![300],
            monocle: true,
            window_identities: HashMap::from([
                (100, (1000, 111)),
                (200, (2000, 222)),
                (300, (3000, 333)),
            ]),
        };

        let live = HashSet::from([100, 200, 300]);
        let (tree, monocle) = restore_workspace_tree_with_probe(stored, &live, |hwnd| match hwnd {
            100 => Some((1000, 111)), // matches
            200 => Some((9999, 888)), // recycled HWND with different PID/start time
            300 => Some((3000, 333)), // matches floating
            _ => None,
        })
        .unwrap();

        assert!(monocle);
        assert!(tree.is_tiled(&100));
        assert!(!tree.contains(&200));
        assert!(tree.is_floating(&300));
        assert!(tree.next_id > 3);
    }
}
