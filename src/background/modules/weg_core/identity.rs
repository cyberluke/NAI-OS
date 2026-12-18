use seelen_core::system_state::UserAppWindow;

use super::application::WegPersistedState;

/// Stable logical identity of a managed window.
#[derive(Debug, Clone)]
pub struct LogicalWindowIdentity {
    /// normalized application key (provider table key, umid or exe basename, lowercase)
    pub application: String,
    /// logical local id inside the application group
    pub local_id: String,
    /// normalized title used for display
    pub display_title: String,
    /// user alias when defined
    pub alias: Option<String>,
}

impl LogicalWindowIdentity {
    pub fn logical_identity(&self) -> String {
        format!("{}:{}", self.application, self.local_id)
    }
}

/// Title segments that carry no project meaning and are skipped by parsers.
/// Shared with NAI Image Pins (pin key resolution).
pub(crate) const SKIP_SEGMENTS: &[&str] = &[
    "visual studio code",
    "visual studio code - insiders",
    "microsoft visual studio code",
    "microsoft visual studio code - insiders",
    "insiders",
    "microsoft edge",
    "microsoft edge beta",
    "microsoft edge dev",
    "microsoft edge canary",
    "microsoft edge for business",
    "windows terminal",
    "terminal",
    "nushell",
    "command prompt",
    "powershell",
    "pwsh",
];

/// Which identity strategy a window belongs to. One provider per application
/// family instead of one generic parser pretending to fit every app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityProvider {
    VsCode,
    Terminal,
    /// the Edge family (stable/beta/dev/canary share the slot strategy)
    Edge,
    /// installed PWAs (browser app windows resolved through the NAI PWA table)
    Pwa,
    Generic,
}

/// The lowercase executable stem of a window (without `.exe`), if known.
fn exe_stem(win: &UserAppWindow) -> Option<String> {
    win.process
        .path
        .as_ref()
        .and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().to_lowercase())
}

/// Normalized umid for matching ("Microsoft Edge" -> "microsoft.edge").
fn normalized_umid(win: &UserAppWindow) -> Option<String> {
    win.umid
        .as_ref()
        .map(|u| u.to_lowercase().replace(' ', "."))
}

/// Classify a window and, when it belongs to an installed PWA, resolve its
/// provider app key with exactly ONE PWA-table probe. Callers that need both
/// values must use this instead of `provider_for` + `application_key`, which
/// would lock and clone the table twice per window (see the hot-path note in
/// `identity_for`).
pub fn provider_and_pwa_key(win: &UserAppWindow) -> (IdentityProvider, Option<String>) {
    let stem = exe_stem(win).unwrap_or_default();
    let umid = normalized_umid(win).unwrap_or_default();

    if stem.starts_with("msedge") || stem == "edge" || umid.starts_with("microsoft.edge") {
        return (IdentityProvider::Edge, None);
    }
    if matches!(stem.as_str(), "code" | "code - insiders")
        || umid.starts_with("microsoft.visualstudiocode")
    {
        return (IdentityProvider::VsCode, None);
    }
    if stem == "wt" || umid.starts_with("microsoft.windowsterminal") {
        return (IdentityProvider::Terminal, None);
    }
    (IdentityProvider::Generic, None)
}

/// Classify a window into exactly one identity provider.
pub fn provider_for(win: &UserAppWindow) -> IdentityProvider {
    provider_and_pwa_key(win).0
}

/// Shared VS Code channel identity for runtime windows and pinned dock items.
/// Keep in sync with the frontend `vscodeGroupKey`.
pub fn vscode_group_key(umid: Option<&str>, path: &str) -> Option<&'static str> {
    let path = path.trim().trim_matches('"').to_lowercase();
    let executable = path.rsplit(['\\', '/']).next().unwrap_or_default();
    let umid = umid.unwrap_or_default().to_lowercase();
    if !matches!(executable, "code.exe" | "code - insiders.exe")
        && !umid.starts_with("microsoft.visualstudiocode")
    {
        return None;
    }
    Some(
        if executable == "code - insiders.exe"
            || umid.contains("insiders")
            || path.contains("insiders")
        {
            "vscode-insiders"
        } else {
            "code"
        },
    )
}

/// Resolve the deterministic application key for an already-classified window.
fn application_key_with(
    win: &UserAppWindow,
    provider: IdentityProvider,
    pwa_key: Option<&str>,
) -> String {
    let stem = exe_stem(win).unwrap_or_default();
    let umid = normalized_umid(win).unwrap_or_default();
    let raw_path = win
        .process
        .path
        .as_ref()
        .map(|p| p.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    match provider {
        IdentityProvider::Pwa => pwa_key.unwrap_or("browseros").to_string(),
        IdentityProvider::VsCode => vscode_group_key(win.umid.as_deref(), &raw_path)
            .unwrap_or("code")
            .to_string(),
        IdentityProvider::Terminal => {
            if umid.ends_with(".canary") || raw_path.contains("canary") {
                "wt-canary".to_string()
            } else {
                "wt".to_string()
            }
        }
        IdentityProvider::Edge => edge_channel_key(&stem, &umid, &raw_path),
        IdentityProvider::Generic => {
            if !umid.is_empty() {
                umid
            } else if !stem.is_empty() {
                stem
            } else {
                win.app_name.to_lowercase()
            }
        }
    }
}

/// Resolve the deterministic application key (and, for Edge, the channel).
fn application_key(win: &UserAppWindow) -> String {
    let (provider, pwa_key) = provider_and_pwa_key(win);
    application_key_with(win, provider, pwa_key.as_deref())
}

/// Map the real Edge product metadata (exe name / umid / install path) to the
/// channel-specific application key. No `insiders` condition is used for the
/// browser channels.
fn edge_channel_key(stem: &str, umid: &str, raw_path: &str) -> String {
    if stem == "msedge_beta"
        || stem.ends_with("_beta")
        || umid.ends_with(".beta")
        || raw_path.contains("edge beta")
    {
        "edge-beta".to_string()
    } else if stem == "msedge_dev"
        || stem.ends_with("_dev")
        || umid.ends_with(".dev")
        || raw_path.contains("edge dev")
    {
        "edge-dev".to_string()
    } else if stem == "msedge_canary"
        || stem.ends_with("_canary")
        || umid.ends_with(".canary")
        || raw_path.contains("edge canary")
    {
        "edge-canary".to_string()
    } else {
        "edge-stable".to_string()
    }
}

/// Editor-file-ish segment detector used to keep a VS Code window's identity
/// anchored to its workspace when the user's `window.title` template puts
/// `${activeEditorShort}` BEFORE `${rootName}` (e.g.
/// `${activeEditorShort}${separator}${rootName}${separator}${profileName}`).
///
/// A real workspace/root name has no filename extension; the active-editor
/// segment does (`settings.json`, `main.rs`, `README.md`). A segment is treated
/// as an editor file here when it has no path separators and carries a
/// `name.ext` shape (dot not in the leading position, short alphanumeric
/// extension). Project/folder names without dots are never misclassified.
fn looks_like_editor_file(seg: &str) -> bool {
    if seg.is_empty() || seg.contains('\\') || seg.contains('/') {
        return false;
    }
    let Some(dot) = seg.rfind('.') else {
        return false;
    };
    if dot == 0 || dot == seg.len() - 1 {
        return false;
    }
    let ext = &seg[dot + 1..];
    if ext.len() > 10 {
        return false;
    }
    ext.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Generic title parser shared by the VsCode / Terminal / Generic providers.
/// For these applications the first meaningful title segment is a stable
/// project / document name.
///
/// The title is split on BOTH the ASCII separator (" - ", used by VS Code's
/// default title) AND the em-dash separator (" — ", used by custom
/// `window.title` formats like "{rootName} — {activeEditorShort}"). Splitting
/// on both keeps the identity anchored to the STABLE segment (the project /
/// root name) instead of the active editor — otherwise every file switch
/// would fragment the window into a new prediction target. Keep the frontend
/// mirror (`predictionMatch.ts` → `logicalLocalId`) in sync.
///
/// For VS Code (`is_vscode`) the parser is additionally workspace-anchored:
/// when the user's `window.title` template places `${activeEditorShort}` FIRST
/// (so the first segment is the active file, not the workspace), an
/// editor-file-like leading segment is skipped so the identity lands on the
/// stable root name. This only applies to the VS Code family — Notepad-style
/// filenames stay the identity for Generic/Terminal windows.
///
/// The caller resolves `is_vscode` ONCE (via `provider_and_pwa_key`) rather
/// than this function re-deriving it: it is called for every window on every
/// entries snapshot, and the provider probe locks/clones the PWA table, which
/// must not run twice per window in the hot path (it would slow the backend
/// snapshot and stall grouped-previews that depend on fresh entries).
pub fn logical_local_id(win: &UserAppWindow, is_vscode: bool) -> String {
    let title = win.title.trim();
    if title.is_empty() {
        return format!("win-{:x}", win.hwnd);
    }
    if is_vscode {
        // The only generic solution: read the user's actual `window.title`
        // template (cached, mtime-guarded) and extract ${rootName}. The
        // heuristic below is the fallback when no template is available.
        let path = win
            .process
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default();
        let channel = vscode_group_key(win.umid.as_deref(), &path).unwrap_or("code");
        if let Some(workspace) = super::vscode_title::workspace(title, channel) {
            return workspace;
        }
    }
    // 1) Separated formats (" - " / " — "): the first meaningful segment is
    //    the stable project / root name (for VS Code, the active-editor-file
    //    leading segment is skipped when present).
    if let Some(project) = project_from_separated(title, is_vscode) {
        return project;
    }
    // 2) CONCATENATED VS Code format (`window.titleSeparator = ""`):
    //    `${dirty}${rootName}${rootPath}${activeEditorShort}${profileName}`
    //    renders with NO separators at all, e.g.
    //    `●Seelen-UID:\work\Seelen-UI\file.mdProfile`. Without a
    //    separator there is nothing to split on, so the FULL title became the
    //    identity and every file switch fragmented the window into a new
    //    prediction target. The root name is the leading text up to the
    //    first PATH marker (`D:\`, `\\`, or a bare slash) after stripping
    //    VS Code's ${dirty} marker.
    if let Some(project) = project_from_concatenated(title) {
        return project;
    }
    title.to_string()
}

/// Stable, churn-resistant work-site tokens for browser windows.
///
/// A browser window's OS title is the ACTIVE PAGE title — highly ephemeral
/// (YouTube videos, GitHub issue titles, …). Feeding every page title into the
/// focus-prediction Markov model would fragment the model into thousands of
/// throwaway nodes and defeat the pairing the model is meant to learn. So,
/// when browser-tab identity is enabled, browsers are canonicalized to a
/// BOUNDED vocabulary:
///
///   * a small allowlist of stable work sites map to fixed tokens (so the
///     "ChatGPT tab" is a real, persistent node the model can pair with its
///     VS Code project), and
///   * every non-allowlisted page collapses to a single shared `web-other`
///     bucket (bounded cardinality — never one node per page).
///
/// This keeps Markov vocabulary logarithmic in the number of real work sites
/// the user pairs with a project, not linear in the number of pages they look
/// at, and matches the acceptance rule "avoid learning ephemeral full-page
/// titles as permanent Markov nodes".
const BROWSER_WORK_SITE_TOKENS: &[(&str, &str)] = &[
    ("chatgpt", "chatgpt"),
    ("chat gpt", "chatgpt"),
    ("openai", "chatgpt"),
    ("github", "github"),
    ("claude", "claude"),
    ("gemini", "gemini"),
    ("perplexity", "perplexity"),
    ("stack overflow", "stackoverflow"),
    ("stackoverflow", "stackoverflow"),
    ("notion", "notion"),
    ("linear", "linear"),
    ("slack", "slack"),
    ("gmail", "gmail"),
    ("google docs", "gdocs"),
    ("google drive", "gdrive"),
    ("figma", "figma"),
    ("jira", "jira"),
];

/// Bounded canonical key for a browser page. Returns `None` when the title is
/// not a recognizable work site — the caller should collapse those into the
/// shared `web-other` bucket (never a per-page node).
pub fn browser_semantic_key(win: &UserAppWindow) -> Option<String> {
    // Normalize: trim, strip common browser-app suffixes so "ChatGPT - NAI
    // Browser" == "ChatGPT". Lowercase + collapse internal whitespace so
    // casing / double spaces never split one site into two nodes.
    let mut canonical = win
        .title
        .trim()
        .to_lowercase()
        .split([':', ';', '(', '[', '|'])
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    canonical = canonical
        .split(' ')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if canonical.is_empty() {
        return None;
    }
    // Drop trailing browser/product markers ("google chrome", "na browser",
    // "microsoft edge", "firefox", "mozilla firefox", "-", empty).
    let browser_suffixes: &[&str] = &[
        "google chrome",
        "chrome",
        "microsoft edge",
        "edge",
        "mozilla firefox",
        "firefox",
        "nai navigator",
        "na browser",
        "browseros",
        "brave",
        "opera",
        "-",
    ];
    // Strip trailing browser suffix tokens (" - NAI Browser", "— Google Chrome",
    // "| Mozilla Firefox"), so the content title survives as the identity.
    let mut tokens: Vec<String> = canonical.split(' ').map(|s| s.to_string()).collect();
    while !tokens.is_empty() {
        let last = tokens.last().map(|s| s.as_str()).unwrap_or("");
        if browser_suffixes.contains(&last) {
            tokens.pop();
        } else {
            break;
        }
    }
    canonical = tokens.join(" ");
    if canonical.is_empty() {
        return None;
    }
    // Resolve against the work-site allowlist (bounded vocabulary).
    for (needle, token) in BROWSER_WORK_SITE_TOKENS {
        if canonical == *needle || canonical.starts_with(needle) {
            return Some(token.to_string());
        }
    }
    // Not a known work site — caller collapses to the shared `web-other`
    // bucket so cardinality stays bounded.
    None
}

/// First meaningful " - " / " — " title segment (project / root name).
///
/// For VS Code (`is_vscode`) a leading editor-file-like segment (the active
/// file from a `${activeEditorShort}`-first template) is skipped so the stable
/// workspace name becomes the identity. The filename is only skipped when
/// there is a later usable segment — if the whole title reduces to one file
/// name, that file name IS the working unit and stays the identity.
fn project_from_separated(title: &str, is_vscode: bool) -> Option<String> {
    // Normalize the custom em-dash separator (" — ", used by `{activeEditorShort}
    // — {rootName}` title formats) to the ASCII separator, then split on the
    // single separator. (A direct `.split([" - ", " — "])` array-Pattern is not
    // yet stable on the pinned toolchain.)
    let normalized = title.replace(" — ", " - ");
    let segments: Vec<&str> = normalized
        .split(" - ")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let mut skipped_file = None;
    for seg in segments.iter() {
        let lower = seg.to_lowercase();
        if SKIP_SEGMENTS.contains(&lower.as_str()) {
            continue;
        }
        // skip bare drive/column markers ("C:", "1:") and real paths
        // (contain a separator). A colon WITHOUT a separator is NOT a
        // path — e.g. "nai-os [SSH: 192.0.2.19]" — and must stay a
        // valid identity (remote root names).
        let is_path =
            (seg.len() == 2 && seg.ends_with(':')) || seg.contains('\\') || seg.contains('/');
        if seg.chars().all(|c| c.is_ascii_digit()) || is_path {
            continue;
        }
        // VS Code only: the leading segment may be the active editor filename
        // (a `${activeEditorShort}`-first template), not the workspace. Skip it
        // once so the identity lands on the stable root name. The skipped file
        // becomes the identity only if no other usable segment exists.
        if is_vscode && skipped_file.is_none() && looks_like_editor_file(seg) {
            skipped_file = Some(seg.to_string());
            continue;
        }
        return Some(seg.to_string());
    }
    skipped_file
}

/// Leading project / root name of a separator-less VS Code title (the
/// `window.titleSeparator = ""` format), or None when no path marker delimits
/// it (nothing to cut → the caller falls back to the raw title).
fn project_from_concatenated(title: &str) -> Option<String> {
    // Strip VS Code's ${dirty} marker ("●", optionally followed by space).
    let t = title.trim_start().trim_start_matches('●').trim();
    if t.is_empty() {
        return None;
    }
    // First path marker: a drive ("C:\" / "C:/"), a UNC ("\\") or a bare
    // slash. The root name ends right before it. Cutting BEFORE the drive
    // letter keeps "Seelen-UI" out of "Seelen-UID:\_..." and, for remote
    // roots, keeps "nai-os [SSH: 192.0.2.19]" intact (the SSH colon is
    // never followed by a separator).
    let bytes = t.as_bytes();
    let mut cut: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b':' if i >= 1 && i + 1 < bytes.len() && matches!(bytes[i + 1], b'\\' | b'/') => {
                cut = Some(i - 1);
                break;
            }
            b'\\' | b'/' => {
                cut = Some(i);
                break;
            }
            _ => {}
        }
    }
    let prefix = cut.and_then(|i| t.get(..i)).map(|s| s.trim()).unwrap_or(t);
    if prefix.is_empty() || prefix == t {
        return None;
    }
    if SKIP_SEGMENTS.contains(&prefix.to_lowercase().as_str()) {
        return None;
    }
    Some(prefix.to_string())
}

// ============================ resolution ============================

/// Resolve the deterministic application key for one window (public wrapper).
pub fn application_key_for(win: &UserAppWindow) -> String {
    application_key(win)
}

/// Resolve the stable identity for one managed window.
///
/// Browsers (Edge) use the persisted slot table as `local_id`, because the
/// active tab title is display/content state, not identity. Every other
/// provider uses the application-aware title parser.
pub fn identity_for(win: &UserAppWindow, persisted: &WegPersistedState) -> LogicalWindowIdentity {
    // One PWA-table probe per identity resolution (the persisted snapshot
    // resolves every window; never lock/clone the table twice here).
    let (provider, pwa_key) = provider_and_pwa_key(win);
    let application = application_key_with(win, provider, pwa_key.as_deref());
    let is_vscode = provider == IdentityProvider::VsCode;
    let local_id = match provider {
        // PWA app windows use the same stable slot table as Edge: the active
        // page title is content state, not identity.
        IdentityProvider::Pwa | IdentityProvider::Edge => edge_slot(win, &application, persisted),
        _ => logical_local_id(win, is_vscode),
    };
    let full = format!("{application}:{local_id}");
    let alias = persisted.aliases.get(&full).cloned();
    let display_title = alias.clone().unwrap_or_else(|| match provider {
        // Slot ids are positional labels, not content: the display keeps the
        // active content title (the app-normalized title segment).
        IdentityProvider::Pwa | IdentityProvider::Edge => {
            let content = logical_local_id(win, is_vscode);
            if content.is_empty() {
                win.title.clone()
            } else {
                content
            }
        }
        _ => {
            if local_id.is_empty() {
                win.title.clone()
            } else {
                local_id.clone()
            }
        }
    });

    LogicalWindowIdentity {
        application,
        local_id,
        display_title,
        alias,
    }
}

/// Geometry/monitor fingerprint used for deterministic slot reclamation after
/// an application restart.
pub fn slot_fingerprint(win: &UserAppWindow) -> String {
    match &win.rect {
        Some(rect) => format!(
            "{}:{}x{}",
            win.monitor,
            rect.right - rect.left,
            rect.bottom - rect.top
        ),
        None => format!("{}:no-rect", win.monitor),
    }
}

/// Reclaim or assign the persistent window slot for one browser window.
///
/// Matching first by the saved geometry/monitor fingerprint keeps the same
/// logical slot across restarts; new windows take the smallest unused slot
/// number, in creation order.
pub fn edge_slot(win: &UserAppWindow, app_key: &str, persisted: &WegPersistedState) -> String {
    let fingerprint = slot_fingerprint(win);
    let table = persisted.slots.get(app_key);
    if let Some(record) = table.and_then(|records| {
        records
            .iter()
            .find(|r| r.fingerprint == fingerprint)
            .or_else(|| {
                records
                    .iter()
                    .find(|r| r.fingerprint.starts_with(win.monitor.as_str()))
            })
    }) {
        return record.name.clone();
    }

    let mut used: Vec<u32> = table
        .map(|records| {
            records
                .iter()
                .filter_map(|r| r.name.strip_prefix("window-")?.parse::<u32>().ok())
                .collect()
        })
        .unwrap_or_default();
    used.sort_unstable();
    let mut next = 1u32;
    for n in &used {
        if *n == next {
            next += 1;
        }
    }
    format!("window-{next}")
}

// Slot persistence lives in `application::save_slots` (called from
// `window_entries`); this module only reads the persisted table.

#[cfg(test)]
mod tests {
    use super::*;
    use seelen_core::system_state::{ProcessInformation, Relaunch};
    use std::path::PathBuf;

    fn sample(umid: Option<&str>, path: Option<&str>, title: &str) -> UserAppWindow {
        UserAppWindow {
            hwnd: 1,
            monitor: seelen_core::system_state::MonitorId::from("x"),
            title: title.to_string(),
            app_name: String::new(),
            is_zoomed: false,
            is_iconic: false,
            is_fullscreen: false,
            umid: umid.map(|u| u.to_string()),
            process: ProcessInformation {
                id: 0,
                path: path.map(PathBuf::from),
            },
            prevent_pinning: false,
            relaunch: Some(Relaunch {
                command: String::new(),
                args: None,
                working_dir: None,
                icon: None,
            }),
            rect: None,
            last_foreground_at: 0,
            attention: seelen_core::system_state::WindowAttention::None,
            is_pip: false,
            tab_name: String::new(),
            logical_id: String::new(),
            app_key: String::new(),
        }
    }

    #[test]
    fn vscode_workspace_identity_is_project_name() {
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code.exe"),
            "TaskQoS - d:\\repos\\taskqos - Visual Studio Code",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "code");
        assert_eq!(ident.local_id, "TaskQoS");
        assert_eq!(ident.logical_identity(), "code:TaskQoS");
    }

    #[test]
    fn insiders_uses_distinct_key() {
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "XeOm - Visual Studio Code - Insiders",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "vscode-insiders");
        assert_eq!(ident.local_id, "XeOm");
    }

    #[test]
    fn em_dash_title_anchors_to_stable_root_name() {
        // Custom `window.title` format "{rootName} — {activeEditorShort}":
        // the active editor changes on every file switch and must NOT
        // fragment the window identity — the parsed id is the root/project.
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "Seelen-UI — 1793091128190-image.png",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "vscode-insiders");
        assert_eq!(ident.local_id, "Seelen-UI");
        assert_eq!(ident.logical_identity(), "vscode-insiders:Seelen-UI");
    }

    #[test]
    fn em_dash_title_mixed_separators_normalize() {
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "my-project — README.md - Visual Studio Code - Insiders",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.local_id, "my-project");
    }

    #[test]
    fn ssh_remote_root_name_is_not_treated_as_path() {
        // "SSH:" contains a colon but is NOT a path — the remote root name
        // must stay the identity, not the active editor file.
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "nai-os [SSH: 192.0.2.19] — HYBRID-AZURE-CLOUDFLARE-DEPLOYMENT.md",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "vscode-insiders");
        assert_eq!(ident.local_id, "nai-os [SSH: 192.0.2.19]");
        // Switching the active editor keeps the SAME identity (no fragment).
        let win2 = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "nai-os [SSH: 192.0.2.19] — other-file.rs",
        );
        let ident2 = identity_for(&win2, &persisted);
        assert_eq!(ident2.local_id, ident.local_id);
    }

    #[test]
    fn concatenated_title_anchors_to_root_name_before_drive_path() {
        // Custom `window.title` with an EMPTY `window.titleSeparator`:
        // `${dirty}${rootName}${rootPath}${activeEditorShort}${profileName}`
        // renders with no separators at all. The identity must be the root
        // name (leading text up to the first path marker), never the full
        // title — otherwise every file switch fragments the window.
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "Seelen-UID:\\work\\Seelen-UI\\HYBRID-AZURE-CLOUDFLARE-DEPLOYMENT.mdProfile",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "vscode-insiders");
        assert_eq!(ident.local_id, "Seelen-UI");
        // Switching the active editor keeps the SAME identity.
        let win2 = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "Seelen-UID:\\work\\Seelen-UI\\other-file.tsProfile",
        );
        let ident2 = identity_for(&win2, &persisted);
        assert_eq!(ident2.local_id, "Seelen-UI");
    }

    #[test]
    fn concatenated_ssh_root_name_survives_the_drive_cut() {
        // The SSH colon ("SSH:") is never followed by a separator — the cut
        // lands on the DRIVE marker, keeping the remote root name intact.
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "nai-os [SSH: 192.0.2.19]D:\\work\\Seelen-UI\\video_intro.mdProfile",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.local_id, "nai-os [SSH: 192.0.2.19]");
    }

    #[test]
    fn concatenated_dirty_marker_is_stripped() {
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "●Zoo-CodeD:\\work\\Zoo-Code\\src\\main.rsProfile",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.local_id, "Zoo-Code");
    }

    #[test]
    fn concatenated_title_without_path_marker_keeps_title() {
        // Workspace-only window: no rootPath/editor appended.
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "Zoo-Code",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.local_id, "Zoo-Code");
    }

    #[test]
    fn generic_fallback_uses_title() {
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Windows\\notepad.exe"),
            "notes.txt - Notepad",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "notepad");
        assert_eq!(ident.local_id, "notes.txt");
    }

    #[test]
    fn edge_slot_identity_is_independent_from_tab_title() {
        let persisted = WegPersistedState::default();
        let win = sample(
            Some("Microsoft Edge"),
            Some("C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe"),
            "LinkedIn - Microsoft Edge",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "edge-stable");
        assert_eq!(ident.local_id, "window-1");
        assert_eq!(ident.display_title, "LinkedIn");
    }

    #[test]
    fn edge_beta_channel_key() {
        let persisted = WegPersistedState::default();
        let win = sample(
            Some("Microsoft Edge Beta"),
            Some("C:\\Program Files (x86)\\Microsoft\\Edge Beta\\Application\\msedge_beta.exe"),
            "GitHub - Microsoft Edge Beta",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "edge-beta");
    }

    #[test]
    fn active_editor_first_anchors_to_workspace() {
        // User `window.title` template places `${activeEditorShort}` FIRST, e.g.
        // `${activeEditorShort}${separator}${rootName}${separator}${profileName}`.
        // The leading editor filename must be skipped so the identity stays on the
        // stable workspace name (the report's `settings.json - BrowserOS - …` case).
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "settings.json - BrowserOS - InsiderV4 - Visual Studio Code - Insiders",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "vscode-insiders");
        assert_eq!(ident.local_id, "BrowserOS");
        assert_eq!(ident.logical_identity(), "vscode-insiders:BrowserOS");
    }

    #[test]
    fn active_editor_first_does_not_fragment_identity() {
        // Switching the active editor keeps the SAME workspace identity: the
        // leading editor file is skipped on every switch.
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "main.rs - BrowserOS - InsiderV4 - Visual Studio Code - Insiders",
        );
        let win2 = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "settings.json - BrowserOS - InsiderV4 - Visual Studio Code - Insiders",
        );
        let ident = identity_for(&win, &persisted);
        let ident2 = identity_for(&win2, &persisted);
        assert_eq!(ident.local_id, "BrowserOS");
        assert_eq!(ident2.local_id, ident.local_id);
    }

    #[test]
    fn onedev_file_prefix_does_not_change_workspace_identity() {
        // The live example: `.onedev-buildspec.yml — Seelen-UI — InsiderV4`
        // (active editor first) and `Seelen-UI — InsiderV4` (no editor) must
        // resolve to the SAME workspace identity. A file open/switch must
        // never create a new prediction target.
        let persisted = WegPersistedState::default();
        let with_file = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code Insiders\\Code - Insiders.exe"),
            ".onedev-buildspec.yml — Seelen-UI — InsiderV4",
        );
        let without_file = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code Insiders\\Code - Insiders.exe"),
            "Seelen-UI — InsiderV4",
        );
        let a = identity_for(&with_file, &persisted);
        let b = identity_for(&without_file, &persisted);
        assert_eq!(a.application, "vscode-insiders");
        assert_eq!(a.local_id, "Seelen-UI");
        assert_eq!(b.local_id, "Seelen-UI");
        assert_eq!(a.logical_identity(), b.logical_identity());
    }

    #[test]
    fn stable_vscode_editor_first_anchors_to_workspace() {
        // Same rule for stable "Visual Studio Code" (non-Insiders) channel.
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code.exe"),
            "state.svelte.ts - Seelen-UI - Visual Studio Code",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.application, "code");
        assert_eq!(ident.local_id, "Seelen-UI");
    }

    #[test]
    fn vscode_file_only_title_keeps_file_as_identity() {
        // When the whole title reduces to one file segment (no workspace to
        // fall back to), the file name stays the identity — never an empty id.
        let persisted = WegPersistedState::default();
        let win = sample(
            None,
            Some("C:\\Apps\\Microsoft VS Code\\Code - Insiders.exe"),
            "README.md - Visual Studio Code - Insiders",
        );
        let ident = identity_for(&win, &persisted);
        assert_eq!(ident.local_id, "README.md");
    }

    #[test]
    fn notepad_filename_is_unchanged_by_vscode_rule() {
        // The editor-file skip is VS Code-only: a Notepad filename remains the
        // identity (referenced by the existing generic_fallback test contract).
        assert!(!looks_like_editor_file("TaskQoS"));
        assert!(looks_like_editor_file("settings.json"));
        assert!(looks_like_editor_file("main.rs"));
        assert!(looks_like_editor_file("state.svelte.ts"));
        assert!(!looks_like_editor_file("my-project"));
        assert!(!looks_like_editor_file("C:"));
    }
}
