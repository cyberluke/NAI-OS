use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use crate::utils::{atomic_write_file, constants::SEELEN_COMMON};

fn tray_versions_path() -> PathBuf {
    SEELEN_COMMON.app_data_dir().join("tray_versions.json")
}

/// Loads persisted `NIM_SETVERSION` protocol versions keyed by `TrayLogicalIdentity` key.
pub fn load_known_versions() -> HashMap<String, u32> {
    load_known_versions_from(&tray_versions_path())
}

pub(crate) fn load_known_versions_from(path: &Path) -> HashMap<String, u32> {
    let Ok(bytes) = std::fs::read(path) else {
        return HashMap::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Persists `NIM_SETVERSION` protocol versions atomically so restarts keep v3/v4 semantics
/// for apps that ignore `TaskbarCreated` and are rediscovered via `NIM_MODIFY`.
pub fn save_known_versions(versions: &HashMap<String, u32>) -> crate::Result<()> {
    save_known_versions_to(&tray_versions_path(), versions)
}

pub(crate) fn save_known_versions_to(
    path: &Path,
    versions: &HashMap<String, u32>,
) -> crate::Result<()> {
    let json = serde_json::to_vec_pretty(versions)?;
    atomic_write_file(path, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_known_versions_and_ignores_missing() -> crate::Result<()> {
        let dir = std::env::temp_dir().join(format!("nai-tray-ver-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("tray_versions.json");

        assert!(load_known_versions_from(&path).is_empty());

        let mut versions = HashMap::new();
        versions.insert("guid:00000000-0000-0000-0000-000000000001".to_string(), 4);
        versions.insert("exe:c:/app.exe|uid:1".to_string(), 3);
        save_known_versions_to(&path, &versions)?;

        let loaded = load_known_versions_from(&path);
        assert_eq!(loaded, versions);

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
