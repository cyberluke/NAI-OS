use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use windows::Win32::UI::Shell::FOLDERID_LocalAppData;

use super::{atomic_write_file, constants::SEELEN_COMMON};
use crate::{error::Result, windows_api::WindowsApi};

// The shipped default desktop wallpaper is embedded in NAI-OS.exe as well as
// included in the installer resources. A portable/debug launch must not depend
// on Downloads or an installer hook.
const DEFAULT_WALLPAPER: &str = "nai_os_wallpaper_3.png";
const DEFAULT_WALLPAPER_BYTES: &[u8] =
    include_bytes!("../../static/installer/nai_os_wallpaper_3.png");
/// SHA-256 of `DEFAULT_WALLPAPER_BYTES`. The uninstall cleanup task runs
/// outside the package (after MSIX removal) and cannot hash the embedded bytes,
/// so it receives this exact pin in its generated script. Keep it in sync with
/// the asset — `pinned_sha256_matches_bundled_default` fails otherwise.
const DEFAULT_WALLPAPER_SHA256: &str =
    "7eb7e7f375de512b90a84e332b61e05f0a2aa8e0c357cd0ce275d07307662401";

/// Ownership record understood by both this module and
/// `src/service/wallpaper_cleanup.rs` (which generates the out-of-package
/// uninstall reset script). Keep the filename/schema in sync with it.
const WALLPAPER_STATE_DIR: &str = r"NAI\OS\state";
const WALLPAPER_STATE_FILE: &str = "wallpaper.json";

/// Every desktop wallpaper shipped under `static/installer/`. All of them are
/// surfaced as selectable NAI OS WALLPAPER resources, so the picker offers the
/// complete bundled set instead of only the active default. The default is the
/// Champagne Balanced warm Solaris wallpaper (`nai_os_wallpaper_3.png`), with
/// Neutral Premium (`_4`) and Sunset Solaris (`_5`) siblings alongside `_1`/`_2`.
const BUNDLED_WALLPAPERS: &[&str] = &[
    "nai_os_wallpaper_1.png",
    "nai_os_wallpaper_2.png",
    DEFAULT_WALLPAPER,
    "nai_os_wallpaper_4.png",
    "nai_os_wallpaper_5.png",
];

/// Durable ownership of the Windows desktop wallpaper.
///
/// The desktop wallpaper deliberately survives NAI OS updates and is only
/// replaced on a fresh install (or when the current file no longer exists).
/// `settings.json` cannot answer "did the user choose this wallpaper?" after an
/// MSIX reinstall, because AppData is preserved, so ownership is recorded here
/// instead. `previousPath` lets the uninstall cleanup hand the desktop back.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct WallpaperOwnership {
    schema: u32,
    /// True while the current desktop wallpaper is the one NAI applied.
    managed: bool,
    /// The user has chosen a wallpaper (or cleared it to a solid colour) while
    /// NAI OS was installed. Once set, an unset wallpaper is not re-seeded on
    /// every boot; only a fresh install or the post-uninstall reapply flag may
    /// take ownership again.
    user_override: bool,
    /// Set by the uninstall cleanup right before it resets the wallpaper. The
    /// next application start applies the NAI default again (reinstall), but
    /// only while the desktop still shows the wallpaper the cleanup selected.
    reapply_on_install: bool,
    applied_path: Option<String>,
    applied_sha256: Option<String>,
    /// User wallpaper found immediately before NAI first took ownership.
    previous_path: Option<String>,
    /// Wallpaper the uninstall cleanup selected (neutral or previous).
    reset_to_path: Option<String>,
    updated_at_unix: u64,
}

impl Default for WallpaperOwnership {
    fn default() -> Self {
        Self {
            schema: 1,
            managed: false,
            user_override: false,
            reapply_on_install: false,
            applied_path: None,
            applied_sha256: None,
            previous_path: None,
            reset_to_path: None,
            updated_at_unix: 0,
        }
    }
}

fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| WindowsApi::known_folder(FOLDERID_LocalAppData).ok())
}

fn state_path() -> Option<PathBuf> {
    local_app_data().map(|dir| dir.join(WALLPAPER_STATE_DIR).join(WALLPAPER_STATE_FILE))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

/// Windows paths are case-insensitive and can arrive with a `\\?\` prefix from
/// native APIs. Normalise just enough to compare ownership safely.
fn normalize_path(path: &str) -> String {
    let path = path.trim().trim_matches('"');
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    path.trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

fn path_eq(a: &Path, b: &Path) -> bool {
    normalize_path(&a.to_string_lossy()) == normalize_path(&b.to_string_lossy())
}

fn is_wallpaper_unset(path: &Path) -> bool {
    path.as_os_str().is_empty()
        || !path.is_file()
        || std::fs::metadata(path)
            .map(|meta| meta.len() == 0)
            .unwrap_or(true)
}

fn has_default_bytes(path: &Path) -> bool {
    std::fs::read(path).ok().as_deref() == Some(DEFAULT_WALLPAPER_BYTES)
}

/// The current desktop wallpaper is ours when the file is byte-identical to the
/// bundled default. Path equality is only a self-heal signal for a missing
/// file: a user can point the shell at the same path with different content,
/// and that must not be treated as ownership.
fn is_nai_wallpaper(record: &WallpaperOwnership, default_path: &Path, current: &Path) -> bool {
    if current.is_file() {
        return has_default_bytes(current);
    }
    path_eq(current, default_path)
        || record
            .applied_path
            .as_deref()
            .is_some_and(|applied| path_eq(current, Path::new(applied)))
}

/// Stock Windows wallpapers are the neutral fallback target after uninstall.
/// They are also the only non-Nai wallpaper the reinstall flow is allowed to
/// reclaim (`reapplyOnInstall`), so a wallpaper the user picked after
/// uninstalling is preserved.
fn is_stock_windows_wallpaper(path: &Path) -> bool {
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let root = normalize_path(&system_root.join("Web").join("Wallpaper").to_string_lossy());
    let target = normalize_path(&path.to_string_lossy());
    target == root
        || target
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with('\\') || rest.starts_with('/'))
}

fn load_state() -> WallpaperOwnership {
    let Some(path) = state_path() else {
        return WallpaperOwnership::default();
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return WallpaperOwnership::default();
    };
    // Windows PowerShell writes UTF-8 with a BOM; serde_json rejects it.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    match serde_json::from_slice(bytes) {
        Ok(record) => record,
        Err(err) => {
            log::warn!(
                "Ignoring unreadable wallpaper ownership state {}: {err}",
                path.display()
            );
            WallpaperOwnership::default()
        }
    }
}

fn save_state(record: &WallpaperOwnership) -> Result<()> {
    let path = state_path().ok_or("Could not resolve %LOCALAPPDATA% for wallpaper state")?;
    let bytes = serde_json::to_vec_pretty(record)?;
    atomic_write_file(&path, &bytes)
}

/// Recursively collect seeded copies (exact bundled bytes) under the watched
/// wallpapers folder. The resource scanner imports a raw file into a hashed
/// resource directory; checking only the raw path re-seeds the wallpaper on
/// every boot/update, which is why the picker accumulated identical copies.
fn collect_seeded(
    root: &std::path::Path,
    filename: &str,
    expected: &[u8],
) -> Vec<(std::path::PathBuf, std::time::SystemTime)> {
    fn walk(
        dir: &std::path::Path,
        filename: &str,
        expected: &[u8],
        out: &mut Vec<(std::path::PathBuf, std::time::SystemTime)>,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(md) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if md.file_type().is_symlink() {
                continue;
            }
            if md.is_dir() {
                walk(&path, filename, expected, out);
                continue;
            }
            if path.file_name().and_then(|n| n.to_str()) != Some(filename) {
                continue;
            }
            if std::fs::read(&path).ok().as_deref() == Some(expected) {
                let mtime = md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                out.push((path, mtime));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, filename, expected, &mut out);
    out
}

/// Keep the oldest seeded copy (the one most likely referenced by existing
/// settings) and remove exact duplicate resource directories/files. Returns
/// whether at least one seeded copy exists, so startup needs only one scan.
fn dedupe_seeded(root: &std::path::Path, filename: &str, expected: &[u8]) -> bool {
    let mut copies = collect_seeded(root, filename, expected);
    if copies.is_empty() {
        return false;
    }
    if copies.len() == 1 {
        return true;
    }
    copies.sort_by_key(|(_, mtime)| *mtime);
    for (path, _) in copies.into_iter().skip(1) {
        let parent = path.parent();
        let is_resource_dir =
            parent.is_some_and(|dir| dir != root && dir.join("metadata.yml").is_file());
        let result = if is_resource_dir {
            parent.map(std::fs::remove_dir_all).unwrap_or(Ok(()))
        } else {
            std::fs::remove_file(&path)
        };
        match result {
            Ok(()) => log::info!("Removed duplicate seeded wallpaper: {}", path.display()),
            Err(err) => log::warn!(
                "Failed to remove duplicate seeded wallpaper {}: {err}",
                path.display()
            ),
        }
    }
    true
}

/// Seed one bundled wallpaper as a real, selectable NAI OS WALLPAPER resource.
/// The resource scanner imports the raw file into a hashed resource directory,
/// so existence must be checked recursively — otherwise every boot/update seeds
/// another identical copy into the picker.
fn seed_wallpaper_resource(name: &str) -> Result<()> {
    let bytes = if name == DEFAULT_WALLPAPER {
        DEFAULT_WALLPAPER_BYTES.to_vec()
    } else {
        // Siblings ship in the package's static tree; a dev/portable run may not
        // have it, and a missing optional wallpaper must never fail startup.
        let bundled = SEELEN_COMMON
            .app_resource_dir()
            .join("static/installer")
            .join(name);
        match std::fs::read(&bundled) {
            Ok(bytes) => bytes,
            Err(err) => {
                log::debug!("Bundled wallpaper {name} unavailable: {err}");
                return Ok(());
            }
        }
    };

    let root = SEELEN_COMMON.user_wallpapers_path();
    if dedupe_seeded(root, name, &bytes) {
        return Ok(());
    }

    let target = root.join(name);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    atomic_write_file(&target, &bytes)?;
    log::info!(
        "Seeded bundled wallpaper as NAI wallpaper resource: {}",
        target.display()
    );
    Ok(())
}

/// Copy the bundled default into stable app data (the package directory can be
/// removed by an MSIX update, and `SPI_SETDESKWALLPAPER` must keep a valid file
/// across the transition).
fn ensure_default_file(default_path: &Path) -> Result<()> {
    if std::fs::read(default_path).ok().as_deref() != Some(DEFAULT_WALLPAPER_BYTES) {
        atomic_write_file(default_path, DEFAULT_WALLPAPER_BYTES)?;
    }
    Ok(())
}

fn mark_user_override(record: &mut WallpaperOwnership, current: Option<&Path>) {
    if record.user_override && !record.managed && !record.reapply_on_install {
        return;
    }
    record.managed = false;
    record.user_override = true;
    record.reapply_on_install = false;
    record.updated_at_unix = unix_now();
    log::info!(
        "Desktop wallpaper changed by the user; NAI OS no longer owns it: {:?}",
        current
    );
    if let Err(err) = save_state(record) {
        log::warn!("Could not persist wallpaper ownership state: {err}");
    }
}

fn mark_applied(record: &mut WallpaperOwnership, default_path: &Path) {
    record.schema = 1;
    record.managed = true;
    record.user_override = false;
    record.reapply_on_install = false;
    record.applied_path = Some(default_path.to_string_lossy().into_owned());
    record.applied_sha256 = Some(DEFAULT_WALLPAPER_SHA256.to_owned());
    record.updated_at_unix = unix_now();
    if let Err(err) = save_state(record) {
        log::warn!("Could not persist wallpaper ownership state: {err}");
    }
}

/// Apply the bundled wallpaper only when the product legitimately owns the
/// desktop default:
///
/// - fresh install: `settings.json` did not exist before this process started;
/// - the current file is byte-identical to the packaged default (self-heal);
/// - the current wallpaper is unset/missing;
/// - a previous uninstall reset the wallpaper and the desktop still shows what
///   that reset selected (reinstall / first launch after uninstall).
///
/// Any other wallpaper is the user's and is never overwritten on boot.
fn apply_os_wallpaper(default_path: &Path) -> Result<()> {
    let fresh_install = !SEELEN_COMMON.settings_path().exists();
    let mut record = load_state();
    let current_result = WindowsApi::get_wallpaper();
    let current_read_failed = current_result.is_err();
    let current = current_result
        .ok()
        .filter(|path| !path.as_os_str().is_empty());

    // Never guess: a failed read must not be mistaken for "unset", or a
    // transient shell/API failure would overwrite a user-chosen wallpaper.
    // A fresh install still seeds its product default.
    if current_read_failed && !fresh_install {
        log::warn!("Could not read the current desktop wallpaper; leaving it untouched");
        return Ok(());
    }

    let current_is_ours = current
        .as_deref()
        .is_some_and(|path| is_nai_wallpaper(&record, default_path, path));
    let current_is_unset = current.as_deref().is_none_or(is_wallpaper_unset);
    let current_is_stock = current.as_deref().is_some_and(is_stock_windows_wallpaper);
    let current_matches_reset = record.reapply_on_install
        && current.as_deref().is_some_and(|path| {
            record
                .reset_to_path
                .as_deref()
                .is_some_and(|reset| path_eq(path, Path::new(reset)))
        });

    let should_apply = if fresh_install || current_is_ours {
        true
    } else if record.reapply_on_install {
        current_matches_reset || current_is_stock || current_is_unset
    } else if current_is_unset {
        // Seed a genuinely unset desktop once. After a user override (including
        // clearing to a solid colour), later boots leave it alone.
        !record.user_override && !record.managed
    } else {
        false
    };

    if !should_apply {
        mark_user_override(&mut record, current.as_deref());
        return Ok(());
    }

    // Already pointing at the stable default file: do not churn the desktop
    // with another SPI_SETDESKWALLPAPER. The shell reads this wallpaper during
    // boot and a redundant refresh can rebuild the WorkerW layer that hosts the
    // NAI wallpaper webview.
    if current
        .as_deref()
        .is_some_and(|path| path_eq(path, default_path) && has_default_bytes(path))
    {
        mark_applied(&mut record, default_path);
        return Ok(());
    }

    // Capture the wallpaper this install is replacing so uninstall can hand the
    // desktop back instead of forcing a stock Microsoft image.
    if let Some(previous) = current
        .as_deref()
        .filter(|path| path.is_file() && !is_nai_wallpaper(&record, default_path, path))
    {
        record.previous_path = Some(previous.to_string_lossy().into_owned());
    }

    WindowsApi::set_wallpaper(default_path.to_path_buf())?;
    log::info!(
        "Applied NAI OS desktop wallpaper (fresh_install={fresh_install}, self_heal={current_is_ours}, unset={current_is_unset}, reapply={current_matches_reset})"
    );
    mark_applied(&mut record, default_path);
    Ok(())
}

pub fn initialize() -> Result<()> {
    let default_path = SEELEN_COMMON
        .app_data_dir()
        .join("defaults")
        .join(DEFAULT_WALLPAPER);
    ensure_default_file(&default_path)?;

    for name in BUNDLED_WALLPAPERS.iter().copied() {
        seed_wallpaper_resource(name)?;
    }

    // Seed the OS desktop wallpaper before `AppSettings::read_settings()` runs,
    // so a truly fresh install is still detectable (`settings.json` absent) and
    // `complete_initialization()` can bind the imported
    // `nai_os_wallpaper_3.png` resource into `wallpaper_collections` with
    // `by_widget.wall.enabled = true`.
    apply_os_wallpaper(&default_path)?;

    log::debug!(
        "Embedded default wallpaper available: {}",
        default_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::{DEFAULT_WALLPAPER_BYTES, DEFAULT_WALLPAPER_SHA256, normalize_path, path_eq};
    use std::path::Path;

    #[test]
    fn pinned_sha256_matches_bundled_default() {
        let digest = Sha256::digest(DEFAULT_WALLPAPER_BYTES);
        let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hash, DEFAULT_WALLPAPER_SHA256);
    }

    #[test]
    fn normalize_handles_long_path_prefix_and_case() {
        assert_eq!(
            normalize_path(r"\\?\C:\Users\Me\AppData\Roaming\NAI\wallpaper.png"),
            normalize_path(r"c:\users\me\appdata\roaming\nai\wallpaper.png")
        );
    }

    #[test]
    fn path_eq_ignores_windows_case_and_prefix() {
        assert!(path_eq(
            Path::new(r"C:\Users\Me\Picture.png"),
            Path::new(r"\\?\c:\users\me\picture.png")
        ));
    }
}
