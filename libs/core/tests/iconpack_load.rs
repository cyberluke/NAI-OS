//! Guards the bundled icon packs under `src/static/iconpacks`.
//!
//! Every pack is loaded through the real `IconPack::load` + `sanitize` path and
//! then every referenced asset is checked on disk. Freedesktop icon themes store
//! many icons as one-line text stubs that only name another file (`folder-home.svg`
//! containing `user-home.svg`); such a stub served as `image/svg+xml` makes the
//! webview render a broken image, so the asset check rejects anything that is not
//! real SVG markup (or a real raster file).

use std::path::{Path, PathBuf};

use seelen_core::resource::SluResource;
use seelen_core::state::{Icon, IconPack, IconPackEntry};

fn iconpacks_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../src/static/iconpacks")
        .canonicalize()
        .unwrap()
}

#[test]
fn candy_covers_windows_classics_before_sanitization() {
    let root = iconpacks_root().join("candy-icons");
    let metadata_file = ["metadata.json", "metadata.yml"]
        .iter()
        .map(|name| root.join(name))
        .find(|p| p.is_file())
        .expect("candy pack must ship metadata.json or metadata.yml");
    let raw: serde_json::Value = if metadata_file.extension().is_some_and(|e| e == "json") {
        serde_json::from_str(&std::fs::read_to_string(metadata_file).unwrap()).unwrap()
    } else {
        serde_yaml::from_str(&std::fs::read_to_string(metadata_file).unwrap()).unwrap()
    };
    let entries = raw["entries"].as_array().unwrap();
    for (field, identity, artwork) in [
        ("path", "mspaint.exe", "apps/pinta.svg"),
        ("path", "calc.exe", "apps/accessories-calculator.svg"),
        ("path", "notepad++.exe", "apps/notepad.svg"),
        ("path", "SystemSettings.exe", "apps/preferences-system.svg"),
        ("path", "explorer.exe", "apps/system-file-manager.svg"),
        ("path", "vlc.exe", "apps/vlc.svg"),
        (
            "umid",
            "FilesDev_w1kma8hx1t516!App",
            "apps/system-file-manager.svg",
        ),
        (
            "umid",
            "NAI.Files_w1kma8hx1t516!App",
            "apps/system-file-manager.svg",
        ),
        (
            "umid",
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe!TerminalApp",
            "apps/gnome-terminal.svg",
        ),
        (
            "umid",
            "Microsoft.WindowsStore_8wekyb3d8bbwe!App",
            "apps/software-store.svg",
        ),
    ] {
        let entry = entries
            .iter()
            .find(|entry| {
                entry[field].as_str().is_some_and(|value| {
                    value.eq_ignore_ascii_case(identity) // keys are normalized lowercase
                })
            })
            .unwrap_or_else(|| panic!("Missing Candy identity: {identity}"));
        assert_eq!(
            entry["icon"]["base"], artwork,
            "wrong Candy artwork for {identity}"
        );
        let mut errors = Vec::new();
        check_asset(&root, artwork, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
    }
}

/// Asset validity: the file exists and, for `.svg`, really is SVG markup.
fn check_asset(pack_dir: &Path, rel: &str, errors: &mut Vec<String>) {
    let file = pack_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    if !file.is_file() {
        errors.push(format!("missing asset {}", file.display()));
        return;
    }
    let is_svg = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        let head: String = std::fs::read_to_string(&file)
            .unwrap_or_default()
            .chars()
            .take(512)
            .collect();
        let trimmed = head.trim_start_matches('\u{feff}').trim_start();
        let looks_like_svg = (trimmed.starts_with("<?xml")
            || trimmed.starts_with("<svg")
            || trimmed.starts_with("<!--"))
            && head.contains("<svg");
        if !looks_like_svg {
            errors.push(format!(
                "not SVG markup (freedesktop text stub?) {}: {:?}",
                file.display(),
                head.lines().next().unwrap_or_default()
            ));
        }
    } else if std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0) < 64 {
        errors.push(format!(
            "suspiciously small raster asset {}",
            file.display()
        ));
    }
}

fn check_icon(pack_dir: &Path, icon: &Icon, errors: &mut Vec<String>) {
    for rel in [&icon.base, &icon.light, &icon.dark, &icon.mask]
        .into_iter()
        .flatten()
    {
        check_asset(pack_dir, rel, errors);
    }
}

#[tokio::test]
async fn bundled_iconpacks_load_and_assets_are_real() {
    let root = iconpacks_root();

    let mut packs_checked = 0usize;
    let mut total_entries = 0usize;
    let mut errors = Vec::new();

    let mut dir = tokio::fs::read_dir(&root).await.unwrap();
    while let Some(entry) = dir.next_entry().await.unwrap() {
        let path = entry.path();
        if !entry.file_type().await.unwrap().is_dir() {
            // Loose files at this level are loaded as resources by the app and
            // fail with "Invalid file extension"; keep the directory clean.
            errors.push(format!(
                "unexpected loose file in iconpacks root: {}",
                path.display()
            ));
            continue;
        }
        if !path.join("metadata.yml").exists() && !path.join("metadata.json").exists() {
            errors.push(format!("pack without metadata: {}", path.display()));
            continue;
        }

        let mut pack = IconPack::load(&path).await.expect("pack must load");
        let before = pack.entries.len();
        pack.sanitize();
        let after = pack.entries.len();
        assert_eq!(
            before,
            after,
            "sanitize() dropped entries in {}",
            path.display()
        );

        match &pack.missing {
            Some(icon) if icon.is_valid() => check_icon(&path, icon, &mut errors),
            _ => errors.push(format!(
                "missing fallback icon invalid in {}",
                path.display()
            )),
        }

        for entry in &pack.entries {
            match entry {
                IconPackEntry::Unique(u) => {
                    if let Some(icon) = &u.icon {
                        check_icon(&path, icon, &mut errors);
                    }
                    // A generic `*.exe` match would hijack the per-app icon extraction of
                    // the system pack (every app without a dedicated entry would render as
                    // the same generic executable glyph), so unique entries must be specific.
                    if let Some(p) = &u.path {
                        assert!(
                            !p.as_os_str().is_empty(),
                            "empty unique path in {}",
                            path.display()
                        );
                    }
                }
                IconPackEntry::Shared(s) => {
                    assert_ne!(
                        s.extension.to_lowercase(),
                        "exe",
                        "{}: a shared `exe` entry hijacks per-app icon extraction",
                        path.display()
                    );
                    check_icon(&path, &s.icon, &mut errors);
                }
                IconPackEntry::Custom(c) => check_icon(&path, &c.icon, &mut errors),
            }
        }

        total_entries += after;
        packs_checked += 1;
    }

    assert!(
        errors.is_empty(),
        "icon pack asset problems:\n{}",
        errors.join("\n")
    );
    assert!(
        packs_checked >= 13,
        "expected at least 13 packs, found {packs_checked}"
    );
    assert!(
        total_entries >= 300,
        "expected many entries, found {total_entries}"
    );
    eprintln!("validated {packs_checked} icon packs with {total_entries} entries");
}

/// The freedesktop symlink aliases must survive the Windows import as a
/// machine-readable manifest whose targets all exist in the pack.
#[test]
fn bundled_alias_manifests_resolve_to_real_assets() {
    let root = iconpacks_root();
    for pack in ["candy-icons", "sweet-rainbow"] {
        let dir = root.join(pack);
        let manifest = dir.join("aliases.json");
        assert!(manifest.is_file(), "{pack} must ship aliases.json");
        let aliases: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
        let list = aliases.as_array().expect("aliases.json must be a list");
        assert!(list.len() > 50, "{pack} alias count suspiciously low");
        let mut errors = Vec::new();
        for entry in list {
            let asset = entry["asset"].as_str().expect("alias entry needs asset");
            let file = dir.join(asset.replace('/', std::path::MAIN_SEPARATOR_STR));
            if !file.is_file() {
                errors.push(format!("{pack}: alias target missing {asset}"));
            }
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
        eprintln!("{pack}: {} aliases resolve to real assets", list.len());
    }
}

/// Generic folders need deterministic color variation: the sweet-rainbow pack
/// must expose a set of `@seelen/weg::folder-variant-*` custom keys.
#[test]
fn sweet_rainbow_exposes_folder_color_variants() {
    let root = iconpacks_root().join("sweet-rainbow");
    let metadata_file = ["metadata.json", "metadata.yml"]
        .iter()
        .map(|name| root.join(name))
        .find(|p| p.is_file())
        .expect("sweet-rainbow must ship metadata");
    let raw: serde_json::Value = if metadata_file.extension().is_some_and(|e| e == "json") {
        serde_json::from_str(&std::fs::read_to_string(metadata_file).unwrap()).unwrap()
    } else {
        serde_yaml::from_str(&std::fs::read_to_string(metadata_file).unwrap()).unwrap()
    };
    let variants: Vec<&str> = raw["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| {
            let key = e["key"].as_str()?;
            key.strip_prefix("@seelen/weg::folder-variant-")
        })
        .collect();
    assert!(
        variants.len() >= 8,
        "expected at least 8 folder color variants, found {}: {variants:?}",
        variants.len()
    );
    for variant in &variants {
        let base = raw["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"].as_str() == Some(&format!("@seelen/weg::folder-variant-{variant}")))
            .and_then(|e| e["icon"]["base"].as_str())
            .unwrap_or_else(|| panic!("variant {variant} has no base asset"));
        assert!(
            root.join(base.replace('/', std::path::MAIN_SEPARATOR_STR))
                .is_file(),
            "variant {variant} asset missing: {base}"
        );
    }
    eprintln!("sweet-rainbow: {variants:?} folder color variants");
}
