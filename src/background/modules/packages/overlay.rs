//! Asset overlay + state loader for split `.nai-pkg` and encrypted `.naip` packages.
//!
//! Reads `%APPDATA%\com.naios.nai-os\packages\active.json`. Encrypted `.naip`
//! archives (`packages/encrypted/<id>-<ver>.naip` or `encryptedFile`) are
//! verified and decrypted 100% in RAM via `EncryptedOverlayVault` without
//! extracting plaintext bundles or catalogs to disk. Unencrypted `.nai-pkg`
//! directories under `packages/installed/<id>/<ver>` remain supported as fallback.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    sync::{Arc, LazyLock},
};

use arc_swap::ArcSwap;
use seelen_core::resource::WidgetId;
use serde::{Deserialize, Serialize};
use tauri::{
    Assets, Wry,
    utils::assets::{AssetKey, AssetsIter, CspHash},
};
use zeroize::Zeroizing;

use super::{
    catalog::COMPONENT_PACKAGES,
    encrypted_naip::{
        DecryptedOverlayPayload, DeviceHardwareStatus, EncryptedOverlayVault, HardwareSealAnchor,
        NaipResult, WindowsPlatformSealAnchor,
    },
};
use crate::utils::{atomic_write_file, constants::SEELEN_COMMON};

#[derive(Debug, Default)]
pub struct OverlaySnapshot {
    /// Decrypted `dist/*` entries from active `.naip` archives kept purely in RAM
    /// (checked FIRST in `OverlayAssets::get` and `OverlayAssets::csp_hashes`).
    pub in_memory_dist_files: HashMap<String, Arc<[u8]>>,
    /// Decrypted `catalogs/*.json` entries from active `.naip` archives kept purely in RAM
    /// (checked FIRST in `resolve_catalog_override`).
    pub in_memory_catalogs: HashMap<String, Arc<str>>,
    /// Decrypted declarative `static/*` files (`metadata.yml`, `i18n/*.yml`, `.scss`) in RAM.
    pub in_memory_static_files: BTreeMap<String, Arc<[u8]>>,
    /// Ordered virtual folder keys (e.g. `static/widgets/apps-menu`) grouped by resource kind dir.
    pub in_memory_static_entries: HashMap<String, Vec<String>>,
    /// Normalized asset key relative to `dist/` (e.g. `svelte/apps-menu/index.js`)
    /// mapped to the verified on-disk file inside an active package directory.
    pub dist_files: HashMap<String, PathBuf>,
    /// Catalog id (`ai-apps`, `agentic-apps`) mapped to verified JSON file on disk.
    pub catalogs: HashMap<String, PathBuf>,
    /// Resource kind (`widgets`, `plugins`, `themes`, `iconpacks`, `fonts`, `sounds`)
    /// mapped to ordered active package subdirectories to overlay onto `RESOURCES`.
    pub static_resource_entries: HashMap<String, Vec<PathBuf>>,
    /// Runtime directories (e.g. `npilot-agent`) mapped to verified package directory.
    #[allow(dead_code)]
    pub runtimes: HashMap<String, PathBuf>,
    /// Allowed installed roots used as a defense-in-depth containment check when reading.
    pub installed_roots: Vec<PathBuf>,
}

static OVERLAY_SNAPSHOT: LazyLock<ArcSwap<OverlaySnapshot>> =
    LazyLock::new(|| ArcSwap::from_pointee(OverlaySnapshot::default()));

pub fn swap_overlay_snapshot(snapshot: OverlaySnapshot) {
    OVERLAY_SNAPSHOT.store(Arc::new(snapshot));
}

pub fn current_snapshot() -> Arc<OverlaySnapshot> {
    OVERLAY_SNAPSHOT.load_full()
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivePackagesState {
    #[serde(default)]
    packages: BTreeMap<String, InstalledPackageRecord>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledPackageRecord {
    active_version: Option<String>,
    #[serde(default, alias = "encrypted_file", skip_serializing_if = "Option::is_none")]
    encrypted_file: Option<String>,
    #[serde(default, alias = "previous_version", skip_serializing_if = "Option::is_none")]
    previous_version: Option<String>,
    #[serde(default, alias = "previous_encrypted_file", skip_serializing_if = "Option::is_none")]
    previous_encrypted_file: Option<String>,
    #[serde(default, alias = "last_rollback_reason", skip_serializing_if = "Option::is_none")]
    last_rollback_reason: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackageManifest {
    id: String,
    version: String,
    #[serde(default)]
    files: BTreeMap<String, serde_json::Value>,
}

fn sanitize_rel_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains(':') {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        match Path::new(part).components().next() {
            Some(Component::Normal(_)) => out.push(part),
            _ => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn resolve_encrypted_naip_candidate(
    packages_root: &Path,
    clean_id: &Path,
    clean_ver: &Path,
    encrypted_file: Option<&str>,
) -> Option<PathBuf> {
    if let Some(raw_enc) = encrypted_file {
        let trimmed = raw_enc.trim();
        if !trimmed.is_empty() {
            if let Some(clean_rel) = sanitize_rel_path(trimmed) {
                let direct = packages_root.join(&clean_rel);
                if direct.is_file() {
                    return Some(direct);
                }
                let under_encrypted = packages_root.join("encrypted").join(&clean_rel);
                if under_encrypted.is_file() {
                    return Some(under_encrypted);
                }
            } else {
                let abs = Path::new(trimmed);
                if abs.is_absolute() && abs.starts_with(packages_root) && abs.is_file() {
                    return Some(abs.to_path_buf());
                }
            }
        }
    }

    let default_naip = packages_root.join("encrypted").join(format!(
        "{}-{}.naip",
        clean_id.to_string_lossy(),
        clean_ver.to_string_lossy()
    ));
    if default_naip.is_file() {
        Some(default_naip)
    } else {
        None
    }
}

fn required_entrypoints_for_package(pkg_id: &str) -> &'static [&'static str] {
    match pkg_id {
        "dock" => &["svelte/weg/index.html", "svelte/weg/index.js"],
        "fancy-toolbar" => &[
            "svelte/fancy-toolbar/index.html",
            "svelte/fancy-toolbar/index.js",
        ],
        "apps-launcher" => &["svelte/apps-menu/index.html", "svelte/apps-menu/index.js"],
        "npilot" => &[
            "svelte/npilot-flyout/index.html",
            "svelte/npilot-flyout/index.js",
        ],
        "settings-ui" => &["react/settings/index.html"],
        _ => &[],
    }
}

fn validate_loaded_package<'a>(
    pkg_id: &str,
    dist_keys: impl IntoIterator<Item = &'a str>,
) -> std::result::Result<(), String> {
    let required = required_entrypoints_for_package(pkg_id);
    if required.is_empty() {
        return Ok(());
    }
    let available: HashSet<&str> = dist_keys
        .into_iter()
        .map(|k| k.trim_start_matches(['/', '\\']))
        .map(|k| k.strip_prefix("dist/").unwrap_or(k))
        .collect();
    for req in required {
        if !available.contains(req) {
            return Err(format!(
                "package '{pkg_id}' missing required entrypoint 'dist/{req}'"
            ));
        }
    }
    Ok(())
}

enum LoadedPackageCandidate {
    InMemory(DecryptedOverlayPayload),
    Disk {
        pkg_dir: PathBuf,
        dist_files: HashMap<String, PathBuf>,
        catalogs: HashMap<String, PathBuf>,
        static_resource_entries: HashMap<String, Vec<PathBuf>>,
        runtimes: HashMap<String, PathBuf>,
    },
}

fn try_load_package_candidate<A: HardwareSealAnchor>(
    packages_root: &Path,
    pkg_id: &str,
    version: &str,
    encrypted_file: Option<&str>,
    vault: &EncryptedOverlayVault<A>,
    cached_hw: &mut Option<DeviceHardwareStatus>,
    dek_cache: &mut HashMap<String, NaipResult<Zeroizing<[u8; 32]>>>,
) -> std::result::Result<LoadedPackageCandidate, String> {
    let clean_id =
        sanitize_rel_path(pkg_id).ok_or_else(|| format!("invalid package id '{pkg_id}'"))?;
    let clean_ver = sanitize_rel_path(version)
        .ok_or_else(|| format!("invalid version '{version}' for '{pkg_id}'"))?;

    if let Some(naip_path) =
        resolve_encrypted_naip_candidate(packages_root, &clean_id, &clean_ver, encrypted_file)
    {
        let payload = vault
            .load_encrypted_naip_file(&naip_path, pkg_id, version, cached_hw, dek_cache)
            .map_err(|err| {
                format!(
                    "encrypted package {pkg_id}@{version} ({}) failed: {err}",
                    naip_path.display()
                )
            })?;
        validate_loaded_package(pkg_id, payload.dist_files.keys().map(String::as_str))?;
        return Ok(LoadedPackageCandidate::InMemory(payload));
    }

    let pkg_dir = packages_root.join("installed").join(clean_id).join(clean_ver);
    let manifest_path = pkg_dir.join("manifest.json");
    let raw = fs::read_to_string(&manifest_path).map_err(|err| {
        format!(
            "missing package manifest {}: {err}",
            manifest_path.display()
        )
    })?;
    let manifest = serde_json::from_str::<PackageManifest>(&raw).map_err(|err| {
        format!(
            "corrupt package manifest {}: {err}",
            manifest_path.display()
        )
    })?;
    if manifest.id != pkg_id || manifest.version != version {
        return Err(format!(
            "manifest identity mismatch in {} (got {}@{}, expected {pkg_id}@{version})",
            manifest_path.display(),
            manifest.id,
            manifest.version
        ));
    }

    let mut dist_files = HashMap::new();
    let mut catalogs = HashMap::new();
    let mut static_resource_entries: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut runtimes = HashMap::new();
    let mut seen_static: HashMap<String, HashSet<PathBuf>> = HashMap::new();

    for rel in manifest.files.keys() {
        let Some(clean_rel) = sanitize_rel_path(rel) else {
            continue;
        };
        let rel_str = clean_rel.to_string_lossy().replace('\\', "/");
        let full_path = pkg_dir.join(&clean_rel);
        if !full_path.is_file() {
            continue;
        }

        if let Some(dist_key) = rel_str.strip_prefix("dist/") {
            if dist_key.starts_with("runtime/npilot-agent/") {
                let rt_dir = pkg_dir.join("dist").join("runtime").join("npilot-agent");
                if rt_dir.is_dir() {
                    runtimes.insert("npilot-agent".to_string(), rt_dir);
                }
            } else {
                dist_files.insert(dist_key.to_string(), full_path);
            }
        } else if let Some(catalog_file) = rel_str.strip_prefix("catalogs/") {
            if let Some(catalog_id) = catalog_file.strip_suffix(".json")
                && !catalog_id.is_empty()
                && !catalog_id.contains('/')
            {
                catalogs.insert(catalog_id.to_string(), full_path);
            }
        } else if let Some(after_static) = rel_str.strip_prefix("static/") {
            let mut parts = after_static.splitn(3, '/');
            if let (Some(kind_dir), Some(entry_name)) = (parts.next(), parts.next())
                && matches!(
                    kind_dir,
                    "widgets" | "plugins" | "themes" | "iconpacks" | "fonts" | "sounds"
                )
            {
                let entry_dir = pkg_dir.join("static").join(kind_dir).join(entry_name);
                if entry_dir.exists() {
                    let set = seen_static.entry(kind_dir.to_string()).or_default();
                    if set.insert(entry_dir.clone()) {
                        static_resource_entries
                            .entry(kind_dir.to_string())
                            .or_default()
                            .push(entry_dir);
                    }
                }
            }
        }
    }

    validate_loaded_package(pkg_id, dist_files.keys().map(String::as_str))?;

    Ok(LoadedPackageCandidate::Disk {
        pkg_dir,
        dist_files,
        catalogs,
        static_resource_entries,
        runtimes,
    })
}

fn apply_loaded_package(
    loaded: LoadedPackageCandidate,
    snapshot: &mut OverlaySnapshot,
    installed_roots: &mut Vec<PathBuf>,
    seen_static_disk: &mut HashMap<String, HashSet<PathBuf>>,
    seen_static_mem: &mut HashMap<String, HashSet<String>>,
) {
    match loaded {
        LoadedPackageCandidate::InMemory(payload) => {
            for (k, v) in payload.dist_files {
                snapshot.in_memory_dist_files.insert(k, v);
            }
            for (k, v) in payload.catalogs {
                snapshot.in_memory_catalogs.insert(k, v);
            }
            for (k, v) in payload.static_files {
                snapshot.in_memory_static_files.insert(k, v);
            }
            for (kind_dir, entries) in payload.static_entries {
                let seen = seen_static_mem.entry(kind_dir.clone()).or_default();
                let list = snapshot
                    .in_memory_static_entries
                    .entry(kind_dir)
                    .or_default();
                for folder_key in entries {
                    if seen.insert(folder_key.clone()) {
                        list.push(folder_key);
                    }
                }
            }
        }
        LoadedPackageCandidate::Disk {
            pkg_dir,
            dist_files,
            catalogs,
            static_resource_entries,
            runtimes,
        } => {
            installed_roots.push(pkg_dir);
            for (k, v) in dist_files {
                snapshot.dist_files.insert(k, v);
            }
            for (k, v) in catalogs {
                snapshot.catalogs.insert(k, v);
            }
            for (kind_dir, entries) in static_resource_entries {
                let set = seen_static_disk.entry(kind_dir.clone()).or_default();
                let list = snapshot
                    .static_resource_entries
                    .entry(kind_dir)
                    .or_default();
                for entry_dir in entries {
                    if set.insert(entry_dir.clone()) {
                        list.push(entry_dir);
                    }
                }
            }
            for (k, v) in runtimes {
                snapshot.runtimes.insert(k, v);
            }
        }
    }
}

fn write_active_state_atomic(packages_root: &Path, state: &ActivePackagesState) -> bool {
    let state_path = packages_root.join("active.json");
    match serde_json::to_vec_pretty(state) {
        Ok(mut bytes) => {
            bytes.push(b'\n');
            if let Err(err) = atomic_write_file(&state_path, &bytes) {
                log::warn!(
                    "packages: failed to persist rollback state to {}: {err}",
                    state_path.display()
                );
                false
            } else {
                true
            }
        }
        Err(err) => {
            log::warn!("packages: failed to serialize active.json: {err}");
            false
        }
    }
}

pub fn load_overlay_snapshot_with_vault<A: HardwareSealAnchor>(
    packages_root: &Path,
    vault: &EncryptedOverlayVault<A>,
) -> Option<OverlaySnapshot> {
    let state_path = packages_root.join("active.json");
    let mut state: ActivePackagesState = match fs::read_to_string(&state_path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            log::warn!("packages: failed to read {}: {err}", state_path.display());
            return None;
        }
    };

    let mut snapshot = OverlaySnapshot::default();
    let mut installed_roots = Vec::new();
    let mut seen_static_disk: HashMap<String, HashSet<PathBuf>> = HashMap::new();
    let mut seen_static_mem: HashMap<String, HashSet<String>> = HashMap::new();
    let mut cached_hw: Option<DeviceHardwareStatus> = None;
    let mut dek_cache: HashMap<String, NaipResult<Zeroizing<[u8; 32]>>> = HashMap::new();

    let mut ordered_ids: Vec<String> = Vec::new();
    let mut seen_packages: HashSet<String> = HashSet::new();
    for def in COMPONENT_PACKAGES {
        if state.packages.contains_key(def.id) && seen_packages.insert(def.id.to_string()) {
            ordered_ids.push(def.id.to_string());
        }
    }
    for pkg_id in state.packages.keys() {
        if seen_packages.insert(pkg_id.clone()) {
            ordered_ids.push(pkg_id.clone());
        }
    }

    let mut state_dirty = false;
    for pkg_id in ordered_ids {
        let Some(record) = state.packages.get(&pkg_id).cloned() else {
            continue;
        };
        let Some(version) = record.active_version.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };

        match try_load_package_candidate(
            packages_root,
            &pkg_id,
            version,
            record.encrypted_file.as_deref(),
            vault,
            &mut cached_hw,
            &mut dek_cache,
        ) {
            Ok(loaded) => {
                apply_loaded_package(
                    loaded,
                    &mut snapshot,
                    &mut installed_roots,
                    &mut seen_static_disk,
                    &mut seen_static_mem,
                );
            }
            Err(primary_err) => {
                log::warn!(
                    "packages: active package {pkg_id}@{version} failed ({primary_err}); attempting automatic rollback"
                );
                state_dirty = true;
                let prev_ver = record
                    .previous_version
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != version)
                    .map(str::to_string);
                let prev_enc = record.previous_encrypted_file.clone();

                let mut rolled_back_to_prev = false;
                if let Some(prev) = prev_ver.as_deref() {
                    match try_load_package_candidate(
                        packages_root,
                        &pkg_id,
                        prev,
                        prev_enc.as_deref(),
                        vault,
                        &mut cached_hw,
                        &mut dek_cache,
                    ) {
                        Ok(prev_loaded) => {
                            apply_loaded_package(
                                prev_loaded,
                                &mut snapshot,
                                &mut installed_roots,
                                &mut seen_static_disk,
                                &mut seen_static_mem,
                            );
                            if let Some(mut_rec) = state.packages.get_mut(&pkg_id) {
                                mut_rec.active_version = Some(prev.to_string());
                                mut_rec.encrypted_file = prev_enc;
                                mut_rec.previous_version = None;
                                mut_rec.previous_encrypted_file = None;
                                mut_rec.last_rollback_reason = Some(primary_err.clone());
                            }
                            rolled_back_to_prev = true;
                            log::info!(
                                "packages: automatically rolled back {pkg_id} from {version} to previous healthy version {prev}"
                            );
                        }
                        Err(prev_err) => {
                            log::warn!(
                                "packages: previous version {pkg_id}@{prev} also failed ({prev_err}); falling back to embedded assets"
                            );
                        }
                    }
                }

                if !rolled_back_to_prev && let Some(mut_rec) = state.packages.get_mut(&pkg_id) {
                    mut_rec.active_version = None;
                    mut_rec.encrypted_file = None;
                    mut_rec.previous_version = None;
                    mut_rec.previous_encrypted_file = None;
                    mut_rec.last_rollback_reason = Some(primary_err);
                }
            }
        }
    }

    if state_dirty {
        write_active_state_atomic(packages_root, &state);
    }

    snapshot.installed_roots = installed_roots;
    Some(snapshot)
}

fn owning_packages_for_widget(widget_id: &WidgetId) -> Vec<&'static str> {
    let target = widget_id.as_str();
    let mut primary = Vec::new();
    let mut shared = Vec::new();
    for def in COMPONENT_PACKAGES {
        if def.widgets.contains(&target) {
            if matches!(def.id, "shared-assets" | "store-catalog") {
                shared.push(def.id);
            } else {
                primary.push(def.id);
            }
        }
    }
    primary.extend(shared);
    primary
}

pub fn rollback_package_for_widget_with_vault<A: HardwareSealAnchor>(
    packages_root: &Path,
    widget_id: &WidgetId,
    reason: &str,
    vault: &EncryptedOverlayVault<A>,
) -> bool {
    let state_path = packages_root.join("active.json");
    let raw = match fs::read_to_string(&state_path) {
        Ok(raw) => raw,
        Err(_) => return false,
    };
    let mut state: ActivePackagesState = match serde_json::from_str(&raw) {
        Ok(state) => state,
        Err(_) => return false,
    };

    let owners = owning_packages_for_widget(widget_id);
    if owners.is_empty() {
        return false;
    }

    let mut cached_hw: Option<DeviceHardwareStatus> = None;
    let mut dek_cache: HashMap<String, NaipResult<Zeroizing<[u8; 32]>>> = HashMap::new();

    for pkg_id in owners {
        let Some(record) = state.packages.get(pkg_id).cloned() else {
            continue;
        };
        let Some(active_ver) = record
            .active_version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let prev_ver = record
            .previous_version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != active_ver)
            .map(str::to_string);
        let prev_enc = record.previous_encrypted_file.clone();

        let validated_prev = prev_ver.and_then(|prev| {
            match try_load_package_candidate(
                packages_root,
                pkg_id,
                &prev,
                prev_enc.as_deref(),
                vault,
                &mut cached_hw,
                &mut dek_cache,
            ) {
                Ok(_) => Some((prev, prev_enc)),
                Err(err) => {
                    log::warn!(
                        "packages: health-gated rollback for {pkg_id} could not validate previousVersion {prev} ({err}); clearing to embedded assets"
                    );
                    None
                }
            }
        });

        if let Some(mut_rec) = state.packages.get_mut(pkg_id) {
            if let Some((prev, enc)) = validated_prev {
                log::warn!(
                    "packages: rolling back {pkg_id} ({widget_id}) from {active_ver} to {prev} due to: {reason}"
                );
                mut_rec.active_version = Some(prev);
                mut_rec.encrypted_file = enc;
            } else {
                log::warn!(
                    "packages: rolling back {pkg_id} ({widget_id}) from {active_ver} to embedded MSIX assets due to: {reason}"
                );
                mut_rec.active_version = None;
                mut_rec.encrypted_file = None;
            }
            mut_rec.previous_version = None;
            mut_rec.previous_encrypted_file = None;
            mut_rec.last_rollback_reason = Some(reason.to_string());
        }

        return write_active_state_atomic(packages_root, &state);
    }

    false
}

pub fn rollback_package_for_widget_at(
    packages_root: &Path,
    widget_id: &WidgetId,
    reason: &str,
) -> bool {
    let vault = EncryptedOverlayVault::<WindowsPlatformSealAnchor>::local_default();
    rollback_package_for_widget_with_vault(packages_root, widget_id, reason, &vault)
}

pub fn rollback_package_for_widget(widget_id: &WidgetId, reason: &str) -> bool {
    let packages_root = SEELEN_COMMON.app_data_dir().join("packages");
    rollback_package_for_widget_at(&packages_root, widget_id, reason)
}

fn load_overlay_snapshot_from_dir(packages_root: &Path) -> Option<OverlaySnapshot> {
    let vault = EncryptedOverlayVault::<WindowsPlatformSealAnchor>::local_default();
    load_overlay_snapshot_with_vault(packages_root, &vault)
}

/// Remove historical extracted package directories under
/// `packages/installed/<pkg_id>/` older than the active and previous rollback
/// versions. Without pruning, every hot-deploy leaves ~30k+ stale files on disk.
fn prune_stale_installed_versions_for_package(
    packages_root: &Path,
    pkg_id: &str,
    active_version: Option<&str>,
    previous_version: Option<&str>,
) -> usize {
    let Some(clean_id) = sanitize_rel_path(pkg_id) else {
        return 0;
    };
    let pkg_installed_root = packages_root.join("installed").join(clean_id);
    let Ok(entries) = fs::read_dir(&pkg_installed_root) else {
        return 0;
    };

    let mut keep: HashSet<String> = HashSet::new();
    for ver in [active_version, previous_version].into_iter().flatten() {
        let trimmed = ver.trim();
        if !trimmed.is_empty() {
            keep.insert(trimmed.to_string());
        }
    }

    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if keep.contains(&name) {
            continue;
        }
        match fs::remove_dir_all(&path) {
            Ok(()) => {
                removed += 1;
            }
            Err(err) => {
                log::debug!(
                    "packages: could not prune stale installed version {}: {err}",
                    path.display()
                );
            }
        }
    }
    removed
}

fn prune_all_stale_installed_versions(packages_root: &Path) -> usize {
    let state = read_active_packages_state(packages_root);
    let installed_root = packages_root.join("installed");
    let Ok(entries) = fs::read_dir(&installed_root) else {
        return 0;
    };

    let mut total_removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let pkg_id = entry.file_name().to_string_lossy().to_string();
        let (active, previous) = state
            .packages
            .get(&pkg_id)
            .map(|rec| {
                (
                    rec.active_version.as_deref(),
                    rec.previous_version.as_deref(),
                )
            })
            .unwrap_or((None, None));
        total_removed +=
            prune_stale_installed_versions_for_package(packages_root, &pkg_id, active, previous);
    }
    if total_removed > 0 {
        log::info!(
            "packages: pruned {total_removed} stale historical installed package version(s)"
        );
    }
    total_removed
}

pub fn initialize_overlay_from_disk() {
    let packages_root = SEELEN_COMMON.app_data_dir().join("packages");
    if let Some(snapshot) = load_overlay_snapshot_from_dir(&packages_root) {
        swap_overlay_snapshot(snapshot);
    }
    static PRUNE_ONCE: std::sync::Once = std::sync::Once::new();
    PRUNE_ONCE.call_once(|| {
        let root = packages_root.clone();
        let _ = std::thread::Builder::new()
            .name("nai-packages-prune".to_string())
            .spawn(move || {
                let _ = prune_all_stale_installed_versions(&root);
            });
    });
}

pub fn resolve_catalog_override(catalog_id: &str) -> Option<String> {
    let snap = current_snapshot();
    if let Some(mem_json) = snap.in_memory_catalogs.get(catalog_id) {
        return Some(mem_json.as_ref().to_owned());
    }
    let path = snap.catalogs.get(catalog_id)?;
    if !is_contained_in_roots(path, &snap.installed_roots) {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

pub fn resolve_static_override_dirs(kind_dir: &str) -> Vec<PathBuf> {
    let snap = current_snapshot();
    snap.static_resource_entries
        .get(kind_dir)
        .cloned()
        .unwrap_or_default()
}

#[allow(dead_code)]
pub fn resolve_runtime_override(name: &str) -> Option<PathBuf> {
    let snap = current_snapshot();
    let path = snap.runtimes.get(name)?;
    if is_contained_in_roots(path, &snap.installed_roots) && path.exists() {
        Some(path.clone())
    } else {
        None
    }
}

pub fn is_package_override_path(path: &Path) -> bool {
    if path.to_string_lossy().starts_with("memory://naip/") {
        return true;
    }
    let snap = current_snapshot();
    is_contained_in_roots(path, &snap.installed_roots)
}

fn is_contained_in_roots(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

fn normalize_asset_key(key: &AssetKey) -> String {
    key.as_ref()
        .trim_start_matches(['/', '\\'])
        .replace('\\', "/")
}

/// Tauri `Assets` wrapper that serves verified active component package overlays
/// (first in-memory decrypted `.naip` entries, then disk `.nai-pkg` files)
/// on top of the embedded `EmbeddedAssets` inside `http://tauri.localhost/...`.
pub struct OverlayAssets {
    inner: Box<dyn Assets<Wry>>,
}

impl OverlayAssets {
    pub fn new(inner: Box<dyn Assets<Wry>>) -> Self {
        Self { inner }
    }
}

impl Assets<Wry> for OverlayAssets {
    fn get(&self, key: &AssetKey) -> Option<Cow<'_, [u8]>> {
        let normalized = normalize_asset_key(key);
        let snap = current_snapshot();
        if let Some(mem_bytes) = snap.in_memory_dist_files.get(&normalized) {
            return Some(Cow::Owned(mem_bytes.as_ref().to_vec()));
        }
        if let Some(file_path) = snap.dist_files.get(&normalized)
            && is_contained_in_roots(file_path, &snap.installed_roots)
            && let Ok(bytes) = std::fs::read(file_path)
        {
            return Some(Cow::Owned(bytes));
        }
        self.inner.get(key)
    }

    fn iter(&self) -> Box<AssetsIter<'_>> {
        self.inner.iter()
    }

    fn csp_hashes(&self, html_path: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
        let normalized = normalize_asset_key(html_path);
        let snap = current_snapshot();
        if snap.in_memory_dist_files.contains_key(&normalized)
            || snap.dist_files.contains_key(&normalized)
        {
            return Box::new(std::iter::empty());
        }
        self.inner.csp_hashes(html_path)
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackageConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    index_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    postponed_until_unix_sec: Option<i64>,
    #[serde(default)]
    postpone_until_restart: bool,
}

fn packages_root_dir() -> PathBuf {
    SEELEN_COMMON.app_data_dir().join("packages")
}

fn read_active_packages_state(packages_root: &Path) -> ActivePackagesState {
    let state_path = packages_root.join("active.json");
    match fs::read_to_string(&state_path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => ActivePackagesState::default(),
    }
}

fn read_package_config(packages_root: &Path) -> PackageConfig {
    let path = packages_root.join("config.json");
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => PackageConfig::default(),
    }
}

fn write_package_config(packages_root: &Path, cfg: &PackageConfig) -> crate::error::Result<()> {
    let path = packages_root.join("config.json");
    let mut bytes = serde_json::to_vec_pretty(cfg)?;
    bytes.push(b'\n');
    atomic_write_file(&path, &bytes)?;
    Ok(())
}

fn parse_naip_filename(file_name: &str) -> Option<(String, String)> {
    let stem = file_name.strip_suffix(".naip")?;
    for def in COMPONENT_PACKAGES {
        let prefix = format!("{}-", def.id);
        if let Some(ver) = stem.strip_prefix(&prefix)
            && !ver.is_empty()
        {
            return Some((def.id.to_string(), ver.to_string()));
        }
    }
    None
}

fn extract_nai_pkg_archive(
    archive_path: &Path,
    packages_root: &Path,
) -> std::result::Result<(String, String), String> {
    let raw_bytes = fs::read(archive_path)
        .map_err(|err| format!("failed to read {}: {err}", archive_path.display()))?;
    let cursor = std::io::Cursor::new(&raw_bytes);
    let mut zip = zip::ZipArchive::new(cursor)
        .map_err(|err| format!("invalid .nai-pkg zip {}: {err}", archive_path.display()))?;

    let manifest_raw = {
        let mut entry = zip
            .by_name("manifest.json")
            .map_err(|err| format!("missing manifest.json in {}: {err}", archive_path.display()))?;
        let mut s = String::new();
        std::io::Read::read_to_string(&mut entry, &mut s)
            .map_err(|err| format!("unreadable manifest.json: {err}"))?;
        s
    };
    let manifest: PackageManifest = serde_json::from_str(&manifest_raw)
        .map_err(|err| format!("invalid manifest.json: {err}"))?;

    let clean_id = sanitize_rel_path(&manifest.id)
        .ok_or_else(|| format!("unsafe package id '{}'", manifest.id))?;
    let clean_ver = sanitize_rel_path(&manifest.version)
        .ok_or_else(|| format!("unsafe package version '{}'", manifest.version))?;
    let _def = super::catalog::find_package_def(&manifest.id)
        .ok_or_else(|| format!("unknown component package '{}'", manifest.id))?;

    let dest_dir = packages_root.join("installed").join(clean_id).join(clean_ver);
    let staging_dir = packages_root
        .join("staging")
        .join(format!("{}-{}", manifest.id, manifest.version));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)
        .map_err(|err| format!("failed to create staging dir: {err}"))?;

    for idx in 0..zip.len() {
        let mut entry = zip
            .by_index(idx)
            .map_err(|err| format!("zip entry error: {err}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(clean_rel) = sanitize_rel_path(entry.name()) else {
            return Err(format!("unsafe zip entry path '{}'", entry.name()));
        };
        let out_path = staging_dir.join(&clean_rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create dir {}: {err}", parent.display()))?;
        }
        let mut buf = Vec::with_capacity(entry.size().min(64 * 1024 * 1024) as usize);
        std::io::Read::read_to_end(&mut entry, &mut buf)
            .map_err(|err| format!("failed reading {}: {err}", entry.name()))?;
        fs::write(&out_path, &buf)
            .map_err(|err| format!("failed writing {}: {err}", out_path.display()))?;
    }

    if dest_dir.exists() {
        fs::remove_dir_all(&dest_dir)
            .map_err(|err| format!("failed replacing {}: {err}", dest_dir.display()))?;
    }
    if let Some(parent) = dest_dir.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed creating {}: {err}", parent.display()))?;
    }
    fs::rename(&staging_dir, &dest_dir)
        .map_err(|err| format!("failed activating {}: {err}", dest_dir.display()))?;

    Ok((manifest.id, manifest.version))
}

fn install_local_package_file_at(
    packages_root: &Path,
    source_path: &Path,
) -> std::result::Result<(String, String), String> {
    let mut state = read_active_packages_state(packages_root);
    if !state.extra.contains_key("schema") {
        state
            .extra
            .insert("schema".to_string(), serde_json::json!("nai.packages.active.v1"));
    }

    let is_naip = source_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("naip"));

    let (pkg_id, ver, encrypted_file) = if is_naip {
        let name = source_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| "invalid .naip filename".to_string())?;
        let (pkg_id, ver) = parse_naip_filename(name)
            .ok_or_else(|| format!("unrecognized .naip package filename '{name}'"))?;
        let enc_dir = packages_root.join("encrypted");
        fs::create_dir_all(&enc_dir)
            .map_err(|err| format!("failed creating encrypted dir: {err}"))?;
        let dest_naip = enc_dir.join(name);
        if source_path != dest_naip {
            fs::copy(source_path, &dest_naip)
                .map_err(|err| format!("failed copying {}: {err}", source_path.display()))?;
        }
        (pkg_id, ver, Some(format!("encrypted/{name}")))
    } else {
        let (pkg_id, ver) = extract_nai_pkg_archive(source_path, packages_root)?;
        (pkg_id, ver, None)
    };

    let existing = state.packages.get(&pkg_id).cloned().unwrap_or_default();
    let mut next = InstalledPackageRecord {
        active_version: Some(ver.clone()),
        encrypted_file,
        previous_version: existing.previous_version.clone(),
        previous_encrypted_file: existing.previous_encrypted_file.clone(),
        last_rollback_reason: None,
        extra: existing.extra,
    };
    if let Some(prev_active) = existing
        .active_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ver)
    {
        next.previous_version = Some(prev_active.to_string());
        next.previous_encrypted_file = existing.encrypted_file;
    }
    let keep_active = next.active_version.clone();
    let keep_previous = next.previous_version.clone();
    state.packages.insert(pkg_id.clone(), next);
    if !write_active_state_atomic(packages_root, &state) {
        return Err("failed persisting active.json".to_string());
    }
    let _ = prune_stale_installed_versions_for_package(
        packages_root,
        &pkg_id,
        keep_active.as_deref(),
        keep_previous.as_deref(),
    );
    Ok((pkg_id, ver))
}

fn widgets_for_package_ids(pkg_ids: &[String]) -> Vec<WidgetId> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for pkg_id in pkg_ids {
        if let Some(def) = super::catalog::find_package_def(pkg_id) {
            for w in def.widgets {
                if seen.insert(*w) {
                    out.push(WidgetId::from(*w));
                }
            }
        }
    }
    out
}

async fn reload_overlay_and_widgets(pkg_ids: &[String], reload_resources: bool) {
    initialize_overlay_from_disk();
    if reload_resources {
        crate::resources::RESOURCES.reload().await;
    }
    let widget_ids = widgets_for_package_ids(pkg_ids);
    if !widget_ids.is_empty() {
        crate::widgets::manager::WIDGET_MANAGER.restart_widgets(&widget_ids);
    }
}

pub async fn handle_package_cli(
    cli: slu_ipc::commands::PackageCli,
) -> crate::error::Result<Option<String>> {
    use slu_ipc::commands::PackageCommand;
    let packages_root = packages_root_dir();

    match cli.command {
        PackageCommand::List | PackageCommand::Status => {
            let state = read_active_packages_state(&packages_root);
            let cfg = read_package_config(&packages_root);
            let items: Vec<_> = COMPONENT_PACKAGES
                .iter()
                .map(|def| {
                    let rec = state.packages.get(def.id);
                    serde_json::json!({
                        "id": def.id,
                        "title": def.title,
                        "activeVersion": rec.and_then(|r| r.active_version.as_deref()),
                        "previousVersion": rec.and_then(|r| r.previous_version.as_deref()),
                        "encrypted": rec.and_then(|r| r.encrypted_file.as_deref()).is_some(),
                        "hotReloadable": def.hot_reloadable,
                    })
                })
                .collect();
            let payload = serde_json::json!({
                "coreVersion": env!("CARGO_PKG_VERSION"),
                "indexUrl": cfg.index_url,
                "postponedUntilUnixSec": cfg.postponed_until_unix_sec,
                "postponeUntilRestart": cfg.postpone_until_restart,
                "packages": items,
            });
            Ok(Some(payload.to_string()))
        }
        PackageCommand::SetIndexUrl { url } => {
            let mut cfg = read_package_config(&packages_root);
            cfg.index_url = url.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            write_package_config(&packages_root, &cfg)?;
            Ok(Some(serde_json::json!({ "indexUrl": cfg.index_url }).to_string()))
        }
        PackageCommand::Postpone { minutes } => {
            let mut cfg = read_package_config(&packages_root);
            match minutes {
                Some(m) if m > 0 => {
                    let until = super::encrypted_naip::current_unix_sec() + (m as i64) * 60;
                    cfg.postponed_until_unix_sec = Some(until);
                    cfg.postpone_until_restart = false;
                }
                _ => {
                    cfg.postponed_until_unix_sec = None;
                    cfg.postpone_until_restart = true;
                }
            }
            write_package_config(&packages_root, &cfg)?;
            Ok(Some(serde_json::json!({ "ok": true }).to_string()))
        }
        PackageCommand::Resume => {
            let mut cfg = read_package_config(&packages_root);
            cfg.postponed_until_unix_sec = None;
            cfg.postpone_until_restart = false;
            write_package_config(&packages_root, &cfg)?;
            Ok(Some(serde_json::json!({ "ok": true }).to_string()))
        }
        PackageCommand::Install { target } | PackageCommand::InstallComponent { id: target } => {
            let trimmed = target.trim();
            let normalized_path = trimmed
                .strip_prefix("file:///")
                .map(|s| s.replace('/', "\\"))
                .unwrap_or_else(|| trimmed.to_string());
            let candidate = PathBuf::from(&normalized_path);
            if !candidate.is_file() {
                return Err(format!(
                    "Package artifact '{}' not found on disk; pass a valid .nai-pkg or .naip path",
                    trimmed
                )
                .into());
            }
            let (pkg_id, ver) = install_local_package_file_at(&packages_root, &candidate)
                .map_err(crate::error::AppError::from)?;
            let reload_res = super::catalog::find_package_def(&pkg_id)
                .is_some_and(|d| d.has_static_resources);
            reload_overlay_and_widgets(std::slice::from_ref(&pkg_id), reload_res).await;
            log::info!("packages: hot-installed {pkg_id}@{ver} without restarting NAI OS");
            Ok(Some(
                serde_json::json!({
                    "id": pkg_id,
                    "version": ver,
                    "hotReloaded": true,
                })
                .to_string(),
            ))
        }
        PackageCommand::Sync | PackageCommand::UpdateAll => {
            let state = read_active_packages_state(&packages_root);
            let active_ids: Vec<String> = state
                .packages
                .iter()
                .filter(|(_, rec)| rec.active_version.as_deref().is_some_and(|s| !s.trim().is_empty()))
                .map(|(id, _)| id.clone())
                .collect();
            let reload_res = active_ids.iter().any(|id| {
                super::catalog::find_package_def(id).is_some_and(|d| d.has_static_resources)
            });
            reload_overlay_and_widgets(&active_ids, reload_res).await;
            log::info!(
                "packages: synchronized {} active component package(s) in RAM without exiting",
                active_ids.len()
            );
            Ok(Some(
                serde_json::json!({
                    "syncedPackages": active_ids,
                    "hotReloaded": true,
                })
                .to_string(),
            ))
        }
        PackageCommand::Rollback { id } => {
            let clean_id = id.trim().to_string();
            let def = super::catalog::find_package_def(&clean_id)
                .ok_or_else(|| format!("Unknown component package '{clean_id}'"))?;
            let Some(first_widget) = def.widgets.first() else {
                return Err(format!("Package '{clean_id}' has no owning widgets to roll back").into());
            };
            let changed = rollback_package_for_widget(
                &WidgetId::from(*first_widget),
                "explicit operator rollback",
            );
            if changed {
                reload_overlay_and_widgets(
                    std::slice::from_ref(&clean_id),
                    def.has_static_resources,
                )
                .await;
            }
            Ok(Some(
                serde_json::json!({
                    "id": clean_id,
                    "rolledBack": changed,
                })
                .to_string(),
            ))
        }
        PackageCommand::Check { index_url } => {
            let cfg = read_package_config(&packages_root);
            let state = read_active_packages_state(&packages_root);
            let source = index_url.or(cfg.index_url);
            if let Some(src) = source.as_deref()
                && Path::new(src).is_file()
            {
                let raw = fs::read_to_string(src)?;
                return Ok(Some(raw));
            }
            Ok(Some(
                serde_json::json!({
                    "indexUrl": source,
                    "activeCount": state.packages.len(),
                })
                .to_string(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::packages::encrypted_naip::{
        current_unix_sec,
        test_support::{build_test_nai_pkg_zip, pack_test_naip, write_sealed_lease_file},
    };
    use parking_lot::Mutex;
    use seelen_core::{resource::SluResource, state::Widget};
    use std::time::{SystemTime, UNIX_EPOCH};

    static OVERLAY_TEST_MUTEX: Mutex<()> = Mutex::new(());

    struct EmptyEmbeddedAssets;
    impl Assets<Wry> for EmptyEmbeddedAssets {
        fn get(&self, _key: &AssetKey) -> Option<Cow<'_, [u8]>> {
            None
        }
        fn iter(&self) -> Box<AssetsIter<'_>> {
            Box::new(std::iter::empty())
        }
        fn csp_hashes(&self, _html_path: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
            Box::new(std::iter::empty())
        }
    }

    fn unique_temp_root(tag: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("nai-overlay-{tag}-{}-{nonce}", std::process::id()))
    }

    #[test]
    fn normalize_key_strips_leading_slashes() {
        let key = AssetKey::from("/svelte/apps-menu/index.js");
        assert_eq!(normalize_asset_key(&key), "svelte/apps-menu/index.js");
    }

    #[test]
    fn extra_extension_package_in_active_json_loads_into_dist_files_and_catalogs() {
        let root = unique_temp_root("disk-ext");
        let pkg_id = "external-store-extension";
        let version = "1.2.3";
        let pkg_dir = root.join("installed").join(pkg_id).join(version);
        let dist_file = pkg_dir
            .join("dist")
            .join("svelte")
            .join("ext-store")
            .join("index.js");
        let ai_catalog = pkg_dir.join("catalogs").join("ai-apps.json");
        let agentic_catalog = pkg_dir.join("catalogs").join("agentic-apps.json");

        fs::create_dir_all(dist_file.parent().unwrap()).expect("create dist dir");
        fs::create_dir_all(ai_catalog.parent().unwrap()).expect("create catalogs dir");
        fs::write(&dist_file, b"export const loaded = true;").expect("write dist file");
        fs::write(&ai_catalog, br#"{"apps":[]}"#).expect("write ai catalog");
        fs::write(&agentic_catalog, br#"{"apps":[]}"#).expect("write agentic catalog");

        let bad_pkg_id = "mismatched-extension";
        let bad_pkg_dir = root.join("installed").join(bad_pkg_id).join("0.1.0");
        fs::create_dir_all(bad_pkg_dir.join("dist")).expect("create bad pkg dir");
        fs::write(bad_pkg_dir.join("dist").join("ignored.js"), b"ignored").expect("write ignored");
        fs::write(
            bad_pkg_dir.join("manifest.json"),
            serde_json::json!({
                "id": "wrong-id",
                "version": "0.1.0",
                "files": { "dist/ignored.js": {} }
            })
            .to_string(),
        )
        .expect("write mismatched manifest");

        fs::write(
            pkg_dir.join("manifest.json"),
            serde_json::json!({
                "id": pkg_id,
                "version": version,
                "files": {
                    "dist/svelte/ext-store/index.js": { "sha256": "abc" },
                    "catalogs/ai-apps.json": { "sha256": "def" },
                    "catalogs/agentic-apps.json": { "sha256": "ghi" },
                    "../outside.js": { "sha256": "bad" }
                }
            })
            .to_string(),
        )
        .expect("write extension manifest");

        fs::write(
            root.join("active.json"),
            serde_json::json!({
                "packages": {
                    pkg_id: { "activeVersion": version },
                    bad_pkg_id: { "activeVersion": "0.1.0" }
                }
            })
            .to_string(),
        )
        .expect("write active.json");

        let snapshot = load_overlay_snapshot_from_dir(&root).expect("load snapshot");
        assert!(snapshot.installed_roots.contains(&pkg_dir));
        assert!(!snapshot.installed_roots.contains(&bad_pkg_dir));

        let loaded_dist = snapshot
            .dist_files
            .get("svelte/ext-store/index.js")
            .expect("extra extension dist file loaded");
        assert_eq!(loaded_dist, &dist_file);
        assert!(is_contained_in_roots(loaded_dist, &snapshot.installed_roots));

        let loaded_ai_cat = snapshot
            .catalogs
            .get("ai-apps")
            .expect("extra extension ai-apps catalog loaded");
        assert_eq!(loaded_ai_cat, &ai_catalog);
        assert!(is_contained_in_roots(loaded_ai_cat, &snapshot.installed_roots));

        let loaded_agentic_cat = snapshot
            .catalogs
            .get("agentic-apps")
            .expect("extra extension agentic-apps catalog loaded");
        assert_eq!(loaded_agentic_cat, &agentic_catalog);
        assert!(!snapshot.dist_files.contains_key("ignored.js"));

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn real_naip_with_live_win11_tpm_seal_loads_in_ram_with_zero_installed_files() {
        let _guard = OVERLAY_TEST_MUTEX.lock();
        let root = unique_temp_root("naip-live-tpm");
        let packages_dir = root.join("packages");
        let encrypted_dir = packages_dir.join("encrypted");
        let license_dir = root.join("licenses");
        fs::create_dir_all(&encrypted_dir).expect("create encrypted dir");
        fs::create_dir_all(&license_dir).expect("create license dir");

        let anchor = WindowsPlatformSealAnchor;
        let live_hw = anchor
            .probe_device()
            .expect("probe live Win11 hardware anchor");
        assert_eq!(live_hw.device_hw_digest.len(), 64);
        assert_eq!(live_hw.tpm_spki_sha256.len(), 64);

        let shell_dek = [0x42u8; 32];
        let store_dek = [0x79u8; 32];
        let publisher_seed = [0x11u8; 32];
        let exp_sec = current_unix_sec() + 3600;

        write_sealed_lease_file(
            &anchor,
            &live_hw,
            &license_dir.join("nai.os.shell.seal"),
            "nai.os.shell",
            "seat-alpha",
            &shell_dek,
            exp_sec,
        );
        write_sealed_lease_file(
            &anchor,
            &live_hw,
            &license_dir.join("nai.os.store.seal"),
            "nai.os.store",
            "seat-alpha",
            &store_dek,
            exp_sec,
        );

        let js_payload = b"export const inMemoryOverlay = 'active-from-ram';";
        let html_payload = b"<!doctype html><html><body>in-ram</body></html>";
        let wasm_payload = b"\0asm\x01\x00\x00\x00";
        let widget_meta = br#"id: "@seelen/apps-menu"
metadata:
  displayName: !extend i18n/display_name.yml
  description: "In-RAM encrypted launcher"
instances: Single
loader: Internal
preset: Overlay
"#;
        let widget_i18n = b"en: In-RAM Apps Menu\n";

        let launcher_zip = build_test_nai_pkg_zip(
            "apps-launcher",
            "2.8.282",
            &[
                ("dist/svelte/apps-menu/index.js", js_payload),
                ("dist/svelte/apps-menu/index.html", html_payload),
                ("dist/svelte/apps-menu/kernel.wasm", wasm_payload),
                ("static/widgets/apps-menu/metadata.yml", widget_meta),
                (
                    "static/widgets/apps-menu/i18n/display_name.yml",
                    widget_i18n,
                ),
            ],
        );
        let launcher_naip = pack_test_naip(
            "apps-launcher",
            "nai.os.shell",
            "2.8.282",
            "seat-alpha",
            &launcher_zip,
            &shell_dek,
            &publisher_seed,
        );
        fs::write(
            encrypted_dir.join("apps-launcher-2.8.282.naip"),
            &launcher_naip,
        )
        .expect("write apps-launcher.naip");

        let ai_catalog_json = br#"{"schema":"ai-apps.v1","apps":[{"id":"demo-ai"}]}"#;
        let agentic_catalog_json = br#"{"schema":"agentic-apps.v1","apps":[{"id":"demo-mcp"}]}"#;
        let store_zip = build_test_nai_pkg_zip(
            "store-catalog",
            "2.8.282",
            &[
                ("catalogs/ai-apps.json", ai_catalog_json),
                ("catalogs/agentic-apps.json", agentic_catalog_json),
            ],
        );
        let store_naip = pack_test_naip(
            "store-catalog",
            "nai.os.store",
            "2.8.282",
            "seat-alpha",
            &store_zip,
            &store_dek,
            &publisher_seed,
        );
        fs::write(
            encrypted_dir.join("custom-store-archive.naip"),
            &store_naip,
        )
        .expect("write custom-store-archive.naip");

        fs::write(
            packages_dir.join("active.json"),
            serde_json::json!({
                "packages": {
                    "apps-launcher": { "activeVersion": "2.8.282" },
                    "store-catalog": {
                        "activeVersion": "2.8.282",
                        "encryptedFile": "encrypted/custom-store-archive.naip"
                    }
                }
            })
            .to_string(),
        )
        .expect("write active.json");

        let vault = EncryptedOverlayVault::with_license_dir(&license_dir);
        let snapshot =
            load_overlay_snapshot_with_vault(&packages_dir, &vault).expect("load naip snapshot");

        // Zero extracted files on disk under packages/installed!
        assert!(!packages_dir.join("installed").exists());
        assert!(snapshot.dist_files.is_empty());
        assert!(snapshot.catalogs.is_empty());
        assert!(snapshot.installed_roots.is_empty());

        // Verify in-RAM static widget metadata parses cleanly with !extend resolution!
        let parsed_widget = Widget::load_from_memory_folder(
            "static/widgets/apps-menu",
            &snapshot.in_memory_static_files,
        )
        .expect("parse widget from in-memory static files");
        assert_eq!(parsed_widget.id.as_str(), "@seelen/apps-menu");
        assert_eq!(parsed_widget.metadata.display_name.get("en"), "In-RAM Apps Menu");
        assert!(is_package_override_path(&parsed_widget.metadata.internal.path));

        // Swap snapshot and verify OverlayAssets & resolve_catalog_override serve purely from RAM!
        swap_overlay_snapshot(snapshot);
        let assets = OverlayAssets::new(Box::new(EmptyEmbeddedAssets));

        let got_js = assets
            .get(&AssetKey::from("/svelte/apps-menu/index.js"))
            .expect("get in-memory js");
        assert_eq!(got_js.as_ref(), js_payload);

        let got_wasm = assets
            .get(&AssetKey::from("svelte/apps-menu/kernel.wasm"))
            .expect("get in-memory wasm");
        assert_eq!(got_wasm.as_ref(), wasm_payload);

        let html_key = AssetKey::from("/svelte/apps-menu/index.html");
        assert_eq!(assets.csp_hashes(&html_key).count(), 0);

        assert_eq!(
            resolve_catalog_override("ai-apps").as_deref(),
            Some(std::str::from_utf8(ai_catalog_json).unwrap())
        );
        assert_eq!(
            resolve_catalog_override("agentic-apps").as_deref(),
            Some(std::str::from_utf8(agentic_catalog_json).unwrap())
        );

        swap_overlay_snapshot(OverlaySnapshot::default());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn wrong_machine_tampered_seal_and_tampered_naip_fail_closed_to_none() {
        let _guard = OVERLAY_TEST_MUTEX.lock();
        let root = unique_temp_root("naip-fail-closed");
        let packages_dir = root.join("packages");
        let encrypted_dir = packages_dir.join("encrypted");
        let license_dir = root.join("licenses");
        fs::create_dir_all(&encrypted_dir).expect("create encrypted dir");
        fs::create_dir_all(&license_dir).expect("create license dir");

        let anchor = WindowsPlatformSealAnchor;
        let live_hw = anchor.probe_device().expect("probe live hardware");
        let dek = [0x9Cu8; 32];
        let seed = [0x22u8; 32];

        let zip_bytes = build_test_nai_pkg_zip(
            "apps-launcher",
            "2.8.282",
            &[("dist/svelte/apps-menu/index.js", b"secret-bundle")],
        );
        let valid_naip = pack_test_naip(
            "apps-launcher",
            "nai.os.shell",
            "2.8.282",
            "seat-beta",
            &zip_bytes,
            &dek,
            &seed,
        );
        let naip_path = encrypted_dir.join("apps-launcher-2.8.282.naip");
        fs::write(&naip_path, &valid_naip).expect("write valid naip");
        fs::write(
            packages_dir.join("active.json"),
            serde_json::json!({
                "packages": { "apps-launcher": { "activeVersion": "2.8.282" } }
            })
            .to_string(),
        )
        .expect("write active.json");

        let asset_key = AssetKey::from("/svelte/apps-menu/index.js");
        let assets = OverlayAssets::new(Box::new(EmptyEmbeddedAssets));

        // 1. Missing .seal -> fails closed, returns None
        let vault = EncryptedOverlayVault::with_license_dir(&license_dir);
        let snap_missing = load_overlay_snapshot_with_vault(&packages_dir, &vault).unwrap();
        assert!(snap_missing.in_memory_dist_files.is_empty());
        swap_overlay_snapshot(snap_missing);
        assert!(assets.get(&asset_key).is_none());

        // 2. Wrong-machine .seal (simulated PC #2 TPM SPKI + composite HW digest) -> fails closed
        let mut wrong_pc_hw = live_hw.clone();
        wrong_pc_hw.device_hw_digest = "a5".repeat(32);
        wrong_pc_hw.tpm_spki_sha256 = "5a".repeat(32);
        write_sealed_lease_file(
            &anchor,
            &wrong_pc_hw,
            &license_dir.join("nai.os.shell.seal"),
            "nai.os.shell",
            "seat-beta",
            &dek,
            current_unix_sec() + 3600,
        );
        let snap_wrong_pc = load_overlay_snapshot_with_vault(&packages_dir, &vault).unwrap();
        assert!(snap_wrong_pc.in_memory_dist_files.is_empty());
        swap_overlay_snapshot(snap_wrong_pc);
        assert!(assets.get(&asset_key).is_none());

        // 3. Expired .seal -> fails closed
        write_sealed_lease_file(
            &anchor,
            &live_hw,
            &license_dir.join("nai.os.shell.seal"),
            "nai.os.shell",
            "seat-beta",
            &dek,
            current_unix_sec() - 60,
        );
        let snap_expired = load_overlay_snapshot_with_vault(&packages_dir, &vault).unwrap();
        assert!(snap_expired.in_memory_dist_files.is_empty());
        swap_overlay_snapshot(snap_expired);
        assert!(assets.get(&asset_key).is_none());

        // 4. Tampered .seal GCM tag -> fails closed
        write_sealed_lease_file(
            &anchor,
            &live_hw,
            &license_dir.join("nai.os.shell.seal"),
            "nai.os.shell",
            "seat-beta",
            &dek,
            current_unix_sec() + 3600,
        );
        let seal_file = license_dir.join("nai.os.shell.seal");
        let mut seal_json: serde_json::Value =
            serde_json::from_slice(&fs::read(&seal_file).unwrap()).unwrap();
        seal_json["tagHex"] = serde_json::Value::String("00".repeat(16));
        fs::write(&seal_file, serde_json::to_vec(&seal_json).unwrap()).unwrap();
        let snap_tampered_seal = load_overlay_snapshot_with_vault(&packages_dir, &vault).unwrap();
        assert!(snap_tampered_seal.in_memory_dist_files.is_empty());
        swap_overlay_snapshot(snap_tampered_seal);
        assert!(assets.get(&asset_key).is_none());

        // 5. Valid .seal + tampered .naip ciphertext -> fails closed
        write_sealed_lease_file(
            &anchor,
            &live_hw,
            &seal_file,
            "nai.os.shell",
            "seat-beta",
            &dek,
            current_unix_sec() + 3600,
        );
        let mut tampered_naip = valid_naip.clone();
        let last = tampered_naip.len() - 1;
        tampered_naip[last] ^= 0xFF;
        fs::write(&naip_path, &tampered_naip).unwrap();
        let snap_tampered_ct = load_overlay_snapshot_with_vault(&packages_dir, &vault).unwrap();
        assert!(snap_tampered_ct.in_memory_dist_files.is_empty());
        swap_overlay_snapshot(snap_tampered_ct);
        assert!(assets.get(&asset_key).is_none());

        assert!(!packages_dir.join("installed").exists());
        swap_overlay_snapshot(OverlaySnapshot::default());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn corrupt_or_wrong_seal_naip_rolls_back_to_previous_version_in_ram() {
        let _guard = OVERLAY_TEST_MUTEX.lock();
        let root = unique_temp_root("naip-rollback-prev");
        let packages_dir = root.join("packages");
        let encrypted_dir = packages_dir.join("encrypted");
        let license_dir = root.join("licenses");
        fs::create_dir_all(&encrypted_dir).expect("create encrypted dir");
        fs::create_dir_all(&license_dir).expect("create license dir");

        let anchor = WindowsPlatformSealAnchor;
        let live_hw = anchor.probe_device().expect("probe live hardware");
        let shell_dek = [0x33u8; 32];
        let wrong_dek = [0x77u8; 32];
        let seed = [0x44u8; 32];

        write_sealed_lease_file(
            &anchor,
            &live_hw,
            &license_dir.join("nai.os.shell.seal"),
            "nai.os.shell",
            "seat-rollback",
            &shell_dek,
            current_unix_sec() + 3600,
        );

        let prev_html = b"<!doctype html><html><body>dock-2.8.283</body></html>";
        let prev_js = b"export const dockVersion = '2.8.283';";
        let prev_zip = build_test_nai_pkg_zip(
            "dock",
            "2.8.283",
            &[
                ("dist/svelte/weg/index.html", prev_html),
                ("dist/svelte/weg/index.js", prev_js),
            ],
        );
        let prev_naip = pack_test_naip(
            "dock",
            "nai.os.shell",
            "2.8.283",
            "seat-rollback",
            &prev_zip,
            &shell_dek,
            &seed,
        );
        fs::write(encrypted_dir.join("dock-2.8.283.naip"), &prev_naip)
            .expect("write healthy previous naip");

        let broken_zip = build_test_nai_pkg_zip(
            "dock",
            "2.8.284",
            &[
                ("dist/svelte/weg/index.html", b"broken"),
                ("dist/svelte/weg/index.js", b"broken"),
            ],
        );
        let broken_naip = pack_test_naip(
            "dock",
            "nai.os.shell",
            "2.8.284",
            "seat-rollback",
            &broken_zip,
            &wrong_dek,
            &seed,
        );
        fs::write(encrypted_dir.join("dock-2.8.284.naip"), &broken_naip)
            .expect("write wrong-dek active naip");

        fs::write(
            packages_dir.join("active.json"),
            serde_json::json!({
                "schema": "nai.packages.active.v1",
                "packages": {
                    "dock": {
                        "activeVersion": "2.8.284",
                        "encryptedFile": "encrypted/dock-2.8.284.naip",
                        "previousVersion": "2.8.283",
                        "previousEncryptedFile": "encrypted/dock-2.8.283.naip",
                        "customNote": "preserve-roundtrip"
                    }
                }
            })
            .to_string(),
        )
        .expect("write active.json");

        let vault = EncryptedOverlayVault::with_license_dir(&license_dir);
        let snapshot =
            load_overlay_snapshot_with_vault(&packages_dir, &vault).expect("load snapshot");

        assert_eq!(
            snapshot
                .in_memory_dist_files
                .get("svelte/weg/index.html")
                .map(|b| b.as_ref()),
            Some(prev_html.as_slice())
        );
        assert_eq!(
            snapshot
                .in_memory_dist_files
                .get("svelte/weg/index.js")
                .map(|b| b.as_ref()),
            Some(prev_js.as_slice())
        );

        swap_overlay_snapshot(snapshot);
        let assets = OverlayAssets::new(Box::new(EmptyEmbeddedAssets));
        assert_eq!(
            assets
                .get(&AssetKey::from("/svelte/weg/index.html"))
                .expect("serve healthy previous html from RAM")
                .as_ref(),
            prev_html
        );
        assert_eq!(
            assets
                .get(&AssetKey::from("/svelte/weg/index.js"))
                .expect("serve healthy previous js from RAM")
                .as_ref(),
            prev_js
        );

        let updated: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(packages_dir.join("active.json")).unwrap())
                .unwrap();
        assert_eq!(updated["schema"], "nai.packages.active.v1");
        assert_eq!(updated["packages"]["dock"]["activeVersion"], "2.8.283");
        assert_eq!(
            updated["packages"]["dock"]["encryptedFile"],
            "encrypted/dock-2.8.283.naip"
        );
        assert!(updated["packages"]["dock"]["previousVersion"].is_null());
        assert_eq!(
            updated["packages"]["dock"]["customNote"],
            "preserve-roundtrip"
        );
        assert!(
            updated["packages"]["dock"]["lastRollbackReason"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );

        swap_overlay_snapshot(OverlaySnapshot::default());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn broken_dock_package_missing_entrypoint_rolls_back_in_active_json() {
        let _guard = OVERLAY_TEST_MUTEX.lock();
        let root = unique_temp_root("dock-missing-entrypoint");
        let packages_dir = root.join("packages");
        let bad_dir = packages_dir.join("installed").join("dock").join("2.8.284");
        fs::create_dir_all(bad_dir.join("dist").join("svelte").join("weg"))
            .expect("create bad dock dir");
        fs::write(
            bad_dir.join("dist").join("svelte").join("weg").join("index.js"),
            b"export const broken = true;",
        )
        .expect("write partial js");
        fs::write(
            bad_dir.join("manifest.json"),
            serde_json::json!({
                "id": "dock",
                "version": "2.8.284",
                "files": {
                    "dist/svelte/weg/index.js": { "sha256": "abc" }
                }
            })
            .to_string(),
        )
        .expect("write bad dock manifest");

        fs::write(
            packages_dir.join("active.json"),
            serde_json::json!({
                "packages": {
                    "dock": {
                        "activeVersion": "2.8.284",
                        "preserved": 42
                    }
                }
            })
            .to_string(),
        )
        .expect("write active.json");

        let snapshot = load_overlay_snapshot_from_dir(&packages_dir).expect("load snapshot");
        assert!(!snapshot.dist_files.contains_key("svelte/weg/index.js"));
        assert!(!snapshot.installed_roots.contains(&bad_dir));

        let updated: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(packages_dir.join("active.json")).unwrap())
                .unwrap();
        assert!(updated["packages"]["dock"]["activeVersion"].is_null());
        assert_eq!(updated["packages"]["dock"]["preserved"], 42);
        assert!(
            updated["packages"]["dock"]["lastRollbackReason"]
                .as_str()
                .is_some_and(|s| s.contains("dist/svelte/weg/index.html"))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rollback_package_for_widget_at_rolls_back_dock_in_active_json() {
        let _guard = OVERLAY_TEST_MUTEX.lock();
        let root = unique_temp_root("dock-watchdog-rollback");
        let packages_dir = root.join("packages");
        let prev_dir = packages_dir.join("installed").join("dock").join("2.8.283");
        let prev_weg_dir = prev_dir.join("dist").join("svelte").join("weg");
        fs::create_dir_all(&prev_weg_dir).expect("create prev dock dir");
        fs::write(prev_weg_dir.join("index.html"), b"<html>healthy</html>").unwrap();
        fs::write(prev_weg_dir.join("index.js"), b"export const ok = true;").unwrap();
        fs::write(
            prev_dir.join("manifest.json"),
            serde_json::json!({
                "id": "dock",
                "version": "2.8.283",
                "files": {
                    "dist/svelte/weg/index.html": { "sha256": "h1" },
                    "dist/svelte/weg/index.js": { "sha256": "j1" }
                }
            })
            .to_string(),
        )
        .unwrap();

        fs::write(
            packages_dir.join("active.json"),
            serde_json::json!({
                "packages": {
                    "dock": {
                        "activeVersion": "2.8.284",
                        "previousVersion": "2.8.283",
                        "customField": "keep"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let changed = rollback_package_for_widget_at(
            &packages_dir,
            &WidgetId::known_weg(),
            "mount watchdog timeout",
        );
        assert!(changed);

        let after_first: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(packages_dir.join("active.json")).unwrap())
                .unwrap();
        assert_eq!(after_first["packages"]["dock"]["activeVersion"], "2.8.283");
        assert_eq!(after_first["packages"]["dock"]["customField"], "keep");
        assert_eq!(
            after_first["packages"]["dock"]["lastRollbackReason"],
            "mount watchdog timeout"
        );

        let changed_again = rollback_package_for_widget_at(
            &packages_dir,
            &WidgetId::known_weg(),
            "mount watchdog timeout",
        );
        assert!(changed_again);

        let after_second: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(packages_dir.join("active.json")).unwrap())
                .unwrap();
        assert!(after_second["packages"]["dock"]["activeVersion"].is_null());

        let no_op = rollback_package_for_widget_at(
            &packages_dir,
            &WidgetId::known_weg(),
            "mount watchdog timeout",
        );
        assert!(!no_op);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn install_local_package_file_extracts_nai_pkg_and_records_previous_version() {
        let root = std::env::temp_dir().join(format!(
            "nai-pkg-install-test-{}",
            current_unix_sec()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let pkg_v1 = root.join("dock-2.8.289.nai-pkg");
        let zip_v1 = build_test_nai_pkg_zip(
            "dock",
            "2.8.289",
            &[
                ("dist/svelte/weg/index.html", b"<!doctype html>"),
                ("dist/svelte/weg/index.js", b"console.log('v1');"),
            ],
        );
        fs::write(&pkg_v1, &zip_v1).unwrap();

        let (id1, v1) = install_local_package_file_at(&root, &pkg_v1).expect("install v1");
        assert_eq!(id1, "dock");
        assert_eq!(v1, "2.8.289");

        let pkg_v2 = root.join("dock-2.8.290.nai-pkg");
        let zip_v2 = build_test_nai_pkg_zip(
            "dock",
            "2.8.290",
            &[
                ("dist/svelte/weg/index.html", b"<!doctype html>"),
                ("dist/svelte/weg/index.js", b"console.log('v2');"),
            ],
        );
        fs::write(&pkg_v2, &zip_v2).unwrap();

        let (id2, v2) = install_local_package_file_at(&root, &pkg_v2).expect("install v2");
        assert_eq!(id2, "dock");
        assert_eq!(v2, "2.8.290");

        let snap = load_overlay_snapshot_from_dir(&root).expect("load updated snapshot");
        let js = fs::read_to_string(snap.dist_files.get("svelte/weg/index.js").unwrap()).unwrap();
        assert_eq!(js, "console.log('v2');");

        let active: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join("active.json")).unwrap()).unwrap();
        assert_eq!(active["packages"]["dock"]["activeVersion"], "2.8.290");
        assert_eq!(active["packages"]["dock"]["previousVersion"], "2.8.289");

        // Installing v3 keeps active (v3) and previous (v2) while pruning v1.
        let pkg_v3 = root.join("dock-2.8.291.nai-pkg");
        let zip_v3 = build_test_nai_pkg_zip(
            "dock",
            "2.8.291",
            &[
                ("dist/svelte/weg/index.html", b"<!doctype html>"),
                ("dist/svelte/weg/index.js", b"console.log('v3');"),
            ],
        );
        fs::write(&pkg_v3, &zip_v3).unwrap();
        let (id3, v3) = install_local_package_file_at(&root, &pkg_v3).expect("install v3");
        assert_eq!(id3, "dock");
        assert_eq!(v3, "2.8.291");
        assert!(!root.join("installed/dock/2.8.289").exists());
        assert!(root.join("installed/dock/2.8.290").is_dir());
        assert!(root.join("installed/dock/2.8.291").is_dir());

        let _ = fs::remove_dir_all(&root);
    }
}
