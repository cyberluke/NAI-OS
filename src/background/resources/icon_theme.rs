//! Desktop-wide icon theme export.
//!
//! NAI OS icon packs are resolved inside the webviews (`IconPackManager` in
//! `libs/core`), which leaves native apps — first of all the bundled Files file
//! manager — rendering Windows shell icons. KDE applies one icon theme to the
//! whole desktop, including the file manager; this module brings the same
//! behaviour to NAI OS by materialising the *active, non-system* icon packs into
//! a flat, pre-rasterised theme that any native consumer can read:
//!
//! ```text
//! %LOCALAPPDATA%\com.seelen.seelen-ui\icon-theme\
//!   theme.json          # lookup tables (folder, folders by path, extensions, apps, missing)
//!   png\<size>\<id>.png # 16 24 32 48 64 96 128 256 px, square, transparent, "contain" fit
//! ```
//!
//! The resolution mirrors `IconPackManager.getIconEntry` so Files shows exactly
//! the icon NAI OS shows: the last entry of `activeIconPacks` has the highest
//! priority, `unique` entries match executables by file name, `shared` entries
//! match extensions and `custom` keys (`@seelen/weg::folder`,
//! `@seelen/weg::folder-downloads`, ...) map to the generic / known folders.
//!
//! With only the system pack active the theme is written as `enabled: false` so
//! consumers fall back to the stock shell icons (the default look is unchanged).

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, UNIX_EPOCH},
};

use seelen_core::state::{Icon, IconPack, IconPackEntry};
use serde::{Deserialize, Serialize};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_Public, FOLDERID_Templates, FOLDERID_Videos,
};

use crate::{
    error::{Result, ResultLogExt},
    resources::RESOURCES,
    state::application::FULL_STATE,
    utils::constants::SEELEN_COMMON,
    windows_api::WindowsApi,
};

pub const THEME_DIR_NAME: &str = "icon-theme";
pub const THEME_FILE_NAME: &str = "theme.json";
const PNG_DIR: &str = "png";
const THEME_VERSION: u32 = 2;
const SIZES: [u32; 8] = [16, 24, 32, 48, 64, 96, 128, 256];
const SYSTEM_PACK_ID: &str = "@system/icon-pack";

/// Custom icon-pack keys for known user folders, in the order they are matched
/// against the real known-folder paths of the current user.
const KNOWN_FOLDER_KEYS: &[(&str, windows::core::GUID)] = &[
    ("@seelen/weg::folder-home", FOLDERID_Profile),
    ("@seelen/weg::folder-desktop", FOLDERID_Desktop),
    ("@seelen/weg::folder-downloads", FOLDERID_Downloads),
    ("@seelen/weg::folder-documents", FOLDERID_Documents),
    ("@seelen/weg::folder-music", FOLDERID_Music),
    ("@seelen/weg::folder-pictures", FOLDERID_Pictures),
    ("@seelen/weg::folder-videos", FOLDERID_Videos),
    ("@seelen/weg::folder-templates", FOLDERID_Templates),
    ("@seelen/weg::folder-publicshare", FOLDERID_Public),
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
struct SourceInfo {
    path: String,
    mtime_ms: u64,
}

/// On-disk schema of `theme.json`. Keys are lower-cased on the producer side so
/// consumers can do plain dictionary lookups.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IconTheme {
    pub version: u32,
    pub generated_at: String,
    pub enabled: bool,
    /// Non-system packs that contributed, highest priority first.
    pub packs: Vec<String>,
    pub sizes: Vec<u32>,
    pub png_dir: String,
    /// Icon id for every ordinary folder.
    pub folder: Option<String>,
    /// Lower-cased absolute path of a known folder -> icon id.
    pub folders: BTreeMap<String, String>,
    /// Lower-cased folder *name* -> semantic icon id (`github`, `development`,
    /// `cloud`, `mail`, ...). Matched before the generic color variants so a
    /// folder called "GitHub" always gets the GitHub glyph.
    pub folder_names: BTreeMap<String, String>,
    /// Icon ids for generic-folder color variants, in pack priority order.
    /// Consumers pick deterministically: `variants[hash(path) % len]`.
    pub folder_variants: Vec<String>,
    /// Lower-cased extension without the dot -> icon id.
    pub extensions: BTreeMap<String, String>,
    /// Lower-cased executable file name (`firefox.exe`) -> icon id.
    pub apps: BTreeMap<String, String>,
    /// Icon id used when nothing else matches.
    pub missing: Option<String>,
    /// Icon id -> source file, used for incremental re-rasterisation.
    sources: BTreeMap<String, SourceInfo>,
}

/// Fingerprint of the inputs of the last export; a re-export is skipped while it
/// is unchanged (the system pack changes on every icon extraction and must not
/// trigger rasterisation).
static LAST_SIGNATURE: Mutex<Option<String>> = Mutex::new(None);

/// Exports are serialised: the startup export and the debounced one triggered
/// by the initial icon-pack emission would otherwise rasterise the same icons
/// twice in parallel.
static EXPORT_LOCK: Mutex<()> = Mutex::new(());

static EXPORT_DEBOUNCED: LazyLock<slu_utils::Debounce<()>> = LazyLock::new(|| {
    slu_utils::debounce(
        |()| {
            if let Err(e) = export() {
                log::error!("Icon theme export failed: {e}");
            }
        },
        Duration::from_millis(1500),
    )
});

/// Schedules a (debounced) export. Cheap to call from every icon pack / settings
/// change notification.
pub fn request_export() {
    EXPORT_DEBOUNCED.call(());
}

pub fn theme_dir() -> PathBuf {
    SEELEN_COMMON.app_cache_dir().join(THEME_DIR_NAME)
}

pub fn theme_file() -> PathBuf {
    theme_dir().join(THEME_FILE_NAME)
}

/// Active icon packs excluding the system pack, highest priority first
/// (the frontend searches `activeIconPacks` reversed).
fn active_non_system_packs() -> Vec<std::sync::Arc<IconPack>> {
    let state = FULL_STATE.load();
    let mut packs = Vec::new();
    for id in state.settings.active_icon_packs.iter().rev() {
        if id.as_str() == SYSTEM_PACK_ID {
            continue;
        }
        if let Some(pack) = RESOURCES.icon_packs.read_sync(id, |_, v| v.clone()) {
            packs.push(pack);
        }
    }
    packs
}

fn signature(packs: &[std::sync::Arc<IconPack>]) -> String {
    let mut sig = String::new();
    for pack in packs {
        sig.push_str(pack.id.as_str());
        sig.push('|');
        sig.push_str(
            &pack
                .metadata
                .internal
                .written_at
                .timestamp_millis()
                .to_string(),
        );
        sig.push('|');
        sig.push_str(&pack.entries.len().to_string());
        sig.push(';');
    }
    sig
}

fn icon_source(pack: &IconPack, icon: &Icon) -> Option<PathBuf> {
    let rel = icon
        .base
        .as_deref()
        .or(icon.dark.as_deref())
        .or(icon.light.as_deref())?;
    let dir = pack.metadata.directory().ok()?;
    let path = dir.join(rel.replace('/', "\\"));
    path.is_file().then_some(path)
}

fn icon_id(path: &Path) -> String {
    // `DefaultHasher::new()` uses fixed keys, so ids are stable across runs and
    // builds and the PNG cache survives restarts.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.to_string_lossy().to_lowercase().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn file_mtime_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn find_custom<'a>(
    packs: &'a [std::sync::Arc<IconPack>],
    key: &str,
) -> Option<(&'a IconPack, &'a Icon)> {
    for pack in packs {
        for entry in &pack.entries {
            if let IconPackEntry::Custom(c) = entry
                && c.key == key
            {
                return Some((pack, &c.icon));
            }
        }
    }
    None
}

/// Resolves the active packs into a theme without touching the disk.
fn resolve(packs: &[std::sync::Arc<IconPack>]) -> IconTheme {
    let mut theme = IconTheme {
        version: THEME_VERSION,
        generated_at: seelen_core::chrono::Utc::now().to_rfc3339(),
        enabled: !packs.is_empty(),
        packs: packs.iter().map(|p| p.id.to_string()).collect(),
        sizes: SIZES.to_vec(),
        png_dir: PNG_DIR.to_string(),
        ..Default::default()
    };

    let register = |pack: &IconPack, icon: &Icon, theme: &mut IconTheme| -> Option<String> {
        let src = icon_source(pack, icon)?;
        let id = icon_id(&src);
        theme
            .sources
            .entry(id.clone())
            .or_insert_with(|| SourceInfo {
                mtime_ms: file_mtime_ms(&src),
                path: src.to_string_lossy().to_string(),
            });
        Some(id)
    };

    // generic folder + missing
    if let Some((pack, icon)) = find_custom(packs, "@seelen/weg::folder") {
        theme.folder = register(pack, icon, &mut theme);
    }
    for pack in packs {
        if let Some(missing) = &pack.missing
            && let Some(id) = register(pack, missing, &mut theme)
        {
            theme.missing = Some(id);
            break;
        }
    }

    // known folders -> absolute paths of the current user
    for (key, folder_id) in KNOWN_FOLDER_KEYS {
        let Some((pack, icon)) = find_custom(packs, key) else {
            continue;
        };
        let Ok(path) = WindowsApi::known_folder(*folder_id) else {
            continue;
        };
        if let Some(id) = register(pack, icon, &mut theme) {
            theme.folders.insert(
                path.to_string_lossy().trim_end_matches('\\').to_lowercase(),
                id,
            );
        }
    }

    // semantic folders by *name* (`@seelen/weg::folder-github` -> "github"),
    // highest-priority pack wins per name; the known-folder keys above are also
    // exposed here so non-standard locations named "Downloads" still get the
    // Downloads glyph instead of a random color variant.
    collect_folder_semantics(packs, &mut theme, &register);

    // shared (file extensions): first pack in priority order wins per extension
    let mut extensions: BTreeSet<String> = BTreeSet::new();
    for pack in packs {
        for entry in &pack.entries {
            if let IconPackEntry::Shared(s) = entry {
                extensions.insert(s.extension.trim_start_matches('.').to_lowercase());
            }
        }
    }
    for ext in extensions {
        'packs: for pack in packs {
            for entry in &pack.entries {
                if let IconPackEntry::Shared(s) = entry
                    && s.extension
                        .trim_start_matches('.')
                        .eq_ignore_ascii_case(&ext)
                    && let Some(id) = register(pack, &s.icon, &mut theme)
                {
                    theme.extensions.insert(ext.clone(), id);
                    break 'packs;
                }
            }
        }
    }

    // unique entries keyed by a bare executable file name (`firefox.exe`)
    for pack in packs {
        for entry in &pack.entries {
            let IconPackEntry::Unique(u) = entry else {
                continue;
            };
            let (Some(path), Some(icon)) = (&u.path, &u.icon) else {
                continue;
            };
            let name = path.to_string_lossy().to_lowercase();
            if name.contains('\\') || name.contains('/') || !name.ends_with(".exe") {
                continue;
            }
            if theme.apps.contains_key(&name) {
                continue; // a higher priority pack already provided it
            }
            if let Some(id) = register(pack, icon, &mut theme) {
                theme.apps.insert(name, id);
            }
        }
    }

    theme
}

/// Collects `@seelen/weg::folder-*` custom keys into `folder_names` (semantic
/// glyphs keyed by the lower-cased folder name) and `folder_variants`
/// (`@seelen/weg::folder-variant-<color>` ids for deterministic color
/// variation of generic folders), in pack priority order.
fn collect_folder_semantics(
    packs: &[std::sync::Arc<IconPack>],
    theme: &mut IconTheme,
    register: &impl Fn(&IconPack, &Icon, &mut IconTheme) -> Option<String>,
) {
    for pack in packs {
        for entry in &pack.entries {
            let IconPackEntry::Custom(c) = entry else {
                continue;
            };
            let Some(name) = c.key.strip_prefix("@seelen/weg::folder-") else {
                continue;
            };
            if name.starts_with("variant-") {
                continue;
            }
            if theme.folder_names.contains_key(name) {
                continue;
            }
            if let Some(id) = register(pack, &c.icon, theme) {
                theme.folder_names.insert(name.to_string(), id);
            }
        }
    }

    for pack in packs {
        for entry in &pack.entries {
            let IconPackEntry::Custom(c) = entry else {
                continue;
            };
            if !c.key.starts_with("@seelen/weg::folder-variant-") {
                continue;
            }
            if let Some(id) = register(pack, &c.icon, theme)
                && !theme.folder_variants.contains(&id)
            {
                theme.folder_variants.push(id);
            }
        }
    }
}

fn load_previous(file: &Path) -> Option<IconTheme> {
    let data = std::fs::read(file).ok()?;
    serde_json::from_slice(&data).ok()
}

fn png_path(root: &Path, size: u32, id: &str) -> PathBuf {
    root.join(PNG_DIR)
        .join(size.to_string())
        .join(format!("{id}.png"))
}

fn is_rasterised(root: &Path, id: &str) -> bool {
    SIZES.iter().all(|s| png_path(root, *s, id).is_file())
}

fn rasterise_svg(data: &[u8], src: &Path, root: &Path, id: &str) -> Result<()> {
    let options = resvg::usvg::Options {
        resources_dir: src.parent().map(Path::to_path_buf),
        ..resvg::usvg::Options::default()
    };
    let tree = resvg::usvg::Tree::from_data(data, &options)
        .map_err(|e| format!("{}: {e}", src.display()))?;
    let size = tree.size();
    let (w, h) = (size.width().max(1.0), size.height().max(1.0));

    for px in SIZES {
        let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px).ok_or("pixmap alloc failed")?;
        let scale = (px as f32 / w).min(px as f32 / h);
        let tx = (px as f32 - w * scale) / 2.0;
        let ty = (px as f32 - h * scale) / 2.0;
        let transform =
            resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        let out = png_path(root, px, id);
        std::fs::create_dir_all(out.parent().unwrap())?;
        let png = pixmap
            .encode_png()
            .map_err(|e| format!("{}: png encode failed: {e}", src.display()))?;
        std::fs::write(out, png)?;
    }
    Ok(())
}

fn rasterise_bitmap(data: &[u8], src: &Path, root: &Path, id: &str) -> Result<()> {
    let image = image::load_from_memory(data)
        .map_err(|e| format!("{}: {e}", src.display()))?
        .to_rgba8();
    for px in SIZES {
        let resized =
            image::imageops::resize(&image, px, px, image::imageops::FilterType::Lanczos3);
        // Keep the aspect ratio by fitting the longest side; the source icons are
        // square in practice so this stays a plain resize for them.
        let (sw, sh) = (image.width() as f32, image.height() as f32);
        let out_img = if (sw - sh).abs() < 0.5 {
            resized
        } else {
            let scale = (px as f32 / sw).min(px as f32 / sh);
            let (nw, nh) = (
                ((sw * scale).round() as u32).max(1),
                ((sh * scale).round() as u32).max(1),
            );
            let fitted =
                image::imageops::resize(&image, nw, nh, image::imageops::FilterType::Lanczos3);
            let mut canvas = image::RgbaImage::new(px, px);
            image::imageops::overlay(
                &mut canvas,
                &fitted,
                ((px - nw) / 2) as i64,
                ((px - nh) / 2) as i64,
            );
            canvas
        };
        let out = png_path(root, px, id);
        std::fs::create_dir_all(out.parent().unwrap())?;
        out_img
            .save_with_format(&out, image::ImageFormat::Png)
            .map_err(|e| format!("{}: {e}", out.display()))?;
    }
    Ok(())
}

fn rasterise(src: &Path, root: &Path, id: &str) -> Result<()> {
    let data = std::fs::read(src)?;
    let is_svg = src
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        rasterise_svg(&data, src, root, id)
    } else {
        rasterise_bitmap(&data, src, root, id)
    }
}

fn prune(root: &Path, keep: &HashSet<String>) {
    for size in SIZES {
        let dir = root.join(PNG_DIR).join(size.to_string());
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if !keep.contains(&stem) {
                std::fs::remove_file(path).log_error();
            }
        }
    }
}

fn write_theme(file: &Path, theme: &IconTheme) -> Result<()> {
    std::fs::create_dir_all(file.parent().unwrap())?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(theme)?)?;
    std::fs::rename(&tmp, file)?;
    Ok(())
}

/// Resolves the active packs and (re)writes the theme on disk. Rasterisation is
/// incremental: an icon is re-rendered only when its source changed or a size is
/// missing. Safe to call from any thread; serialised by the debounce worker.
pub fn export() -> Result<()> {
    let _serialised = EXPORT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let packs = active_non_system_packs();
    let sig = signature(&packs);
    {
        let mut last = LAST_SIGNATURE.lock().unwrap();
        if last.as_deref() == Some(sig.as_str()) && theme_file().is_file() {
            return Ok(());
        }
        *last = Some(sig);
    }

    let root = theme_dir();
    let file = theme_file();
    let started = std::time::Instant::now();
    let previous = load_previous(&file);
    let mut theme = resolve(&packs);

    if !theme.enabled {
        // Default look: only the system pack is active, consumers use shell icons.
        prune(&root, &HashSet::new());
        theme.sources.clear();
        write_theme(&file, &theme)?;
        log::info!("Icon theme export: disabled (no non-system icon pack active)");
        return Ok(());
    }

    let pending: Vec<(String, SourceInfo)> = theme
        .sources
        .iter()
        .filter(|(id, source)| {
            let unchanged = previous
                .as_ref()
                .and_then(|p| p.sources.get(*id))
                .is_some_and(|prev| prev.mtime_ms == source.mtime_ms && prev.path == source.path);
            !(unchanged && is_rasterised(&root, id))
        })
        .map(|(id, source)| (id.clone(), source.clone()))
        .collect();

    // Rasterisation is CPU bound and independent per icon: spread it over the cores.
    use rayon::prelude::*;
    let outcomes: Vec<(String, Result<()>)> = pending
        .par_iter()
        .map(|(id, source)| (id.clone(), rasterise(Path::new(&source.path), &root, id)))
        .collect();

    let mut rendered = 0usize;
    let mut failed: Vec<String> = Vec::new();
    for (id, outcome) in outcomes {
        match outcome {
            Ok(()) => rendered += 1,
            Err(e) => {
                log::warn!(
                    "Icon theme: failed to rasterise {}: {e}",
                    theme.sources[&id].path
                );
                failed.push(id);
            }
        }
    }

    // Drop references to icons that could not be rendered so consumers never
    // point at a missing PNG.
    for id in &failed {
        theme.sources.remove(id);
        if theme.folder.as_deref() == Some(id) {
            theme.folder = None;
        }
        if theme.missing.as_deref() == Some(id) {
            theme.missing = None;
        }
        theme.folders.retain(|_, v| v != id);
        theme.extensions.retain(|_, v| v != id);
        theme.apps.retain(|_, v| v != id);
    }

    let keep: HashSet<String> = theme.sources.keys().cloned().collect();
    prune(&root, &keep);
    write_theme(&file, &theme)?;

    log::info!(
        "Icon theme export: {} pack(s), {} icons ({} rendered), {} extensions, {} apps, {} known folders in {:?} -> {}",
        theme.packs.len(),
        theme.sources.len(),
        rendered,
        theme.extensions.len(),
        theme.apps.len(),
        theme.folders.len(),
        started.elapsed(),
        file.display()
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn repo_static() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("static")
    }

    #[tokio::test]
    async fn collects_folder_semantics_and_color_variants_from_bundled_packs() {
        use seelen_core::resource::SluResource;

        let root = repo_static().join("iconpacks");
        // highest priority first (mirrors active_non_system_packs ordering)
        let mut packs = Vec::new();
        for name in ["sweet-rainbow", "candy-icons"] {
            let mut pack = IconPack::load(&root.join(name)).await.unwrap();
            pack.sanitize();
            packs.push(std::sync::Arc::new(pack));
        }

        let mut theme = IconTheme::default();
        let register = |pack: &IconPack, icon: &Icon, theme: &mut IconTheme| {
            let src = icon_source(pack, icon)?;
            let id = icon_id(&src);
            theme
                .sources
                .entry(id.clone())
                .or_insert_with(|| SourceInfo {
                    mtime_ms: file_mtime_ms(&src),
                    path: src.to_string_lossy().to_string(),
                });
            Some(id)
        };
        collect_folder_semantics(&packs, &mut theme, &register);

        // semantic folder names resolve to real registered icons
        for name in [
            "home",
            "downloads",
            "documents",
            "github",
            "development",
            "cloud",
            "mail",
            "locked",
            "favorites",
        ] {
            let id = theme
                .folder_names
                .get(name)
                .unwrap_or_else(|| panic!("missing semantic folder {name}"));
            assert!(
                theme.sources.contains_key(id),
                "semantic {name} not registered (id={id})"
            );
        }

        // deterministic color variants: sweet-rainbow ships the full palette
        assert_eq!(
            theme.folder_variants.len(),
            11,
            "expected 11 color variants"
        );
        let unique: std::collections::HashSet<_> = theme.folder_variants.iter().collect();
        assert_eq!(
            unique.len(),
            theme.folder_variants.len(),
            "variant ids must be unique"
        );

        // variant keys must never leak into the semantic name map
        assert!(
            theme
                .folder_names
                .keys()
                .all(|k| !k.starts_with("variant-"))
        );
    }

    #[test]
    fn rasterises_bundled_svg_into_every_size() {
        let src = repo_static().join("iconpacks/candy-icons/apps/firefox.svg");
        assert!(src.is_file(), "missing fixture {}", src.display());
        let root = std::env::temp_dir().join(format!("nai-icon-theme-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let id = icon_id(&src);
        rasterise(&src, &root, &id).expect("svg rasterisation");

        for size in SIZES {
            let png = png_path(&root, size, &id);
            assert!(png.is_file(), "missing {}", png.display());
            let img = image::open(&png).expect("png decodes");
            assert_eq!((img.width(), img.height()), (size, size));
            // the icon must actually paint something (not a transparent square)
            let opaque = img.to_rgba8().pixels().filter(|p| p[3] > 0).count();
            assert!(
                opaque > (size * size / 10) as usize,
                "{}px render is (almost) empty",
                size
            );
        }
        assert!(is_rasterised(&root, &id));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn rasterises_png_fallback_icon() {
        let src = repo_static().join("iconpacks/candy-icons/system/missing.png");
        assert!(src.is_file(), "missing fixture {}", src.display());
        let root =
            std::env::temp_dir().join(format!("nai-icon-theme-test-png-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let id = icon_id(&src);
        rasterise(&src, &root, &id).expect("bitmap resize");
        let img = image::open(png_path(&root, 48, &id)).unwrap();
        assert_eq!((img.width(), img.height()), (48, 48));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn icon_ids_are_stable_and_case_insensitive() {
        let a = icon_id(Path::new(r"C:\Icons\Firefox.svg"));
        let b = icon_id(Path::new(r"c:\icons\firefox.svg"));
        assert_eq!(a, b);
        assert_eq!(a.len(), 16);
    }
}
