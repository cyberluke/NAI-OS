use std::{
    collections::BTreeMap,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Serialize, de::DeserializeOwned};

use crate::{
    error::Result,
    resource::{
        ResourceKind, SluResourceFile, deserialize_extended_yaml,
        deserialize_extended_yaml_from_memory, deserialize_extended_yaml_no_vars,
        normalize_memory_resource_key,
    },
    utils::search_resource_entrypoint,
};

use super::ResourceMetadata;

#[allow(async_fn_in_trait)]
pub trait SluResource: Sized + Serialize + DeserializeOwned {
    const KIND: ResourceKind;

    fn metadata(&self) -> &ResourceMetadata;
    fn metadata_mut(&mut self) -> &mut ResourceMetadata;

    async fn load_from_file(path: &Path, resolve_self_vars: bool) -> Result<Self> {
        let ext = path
            .extension()
            .ok_or("Invalid file extension")?
            .to_ascii_lowercase();

        let resource: Self = match ext.to_string_lossy().as_ref() {
            "yml" | "yaml" => {
                if resolve_self_vars {
                    deserialize_extended_yaml(path).await?
                } else {
                    deserialize_extended_yaml_no_vars(path).await?
                }
            }
            "json" | "jsonc" => {
                let bytes = tokio::fs::read(path).await?;
                serde_json::from_slice(&bytes)?
            }
            "slu" => {
                let file = SluResourceFile::load(path).await?;
                if Self::KIND != file.resource.kind {
                    return Err(format!(
                        "Resource file is not of expected kind: {:?} instead is {:?}",
                        Self::KIND,
                        file.resource.kind
                    )
                    .into());
                }

                let mut parsed: Self = file.try_parse_into()?;
                parsed.metadata_mut().internal.remote = Some(Box::new(file.resource.clone()));
                parsed
            }
            _ => return Err("Invalid file extension".into()),
        };

        Ok(resource)
    }

    async fn load_from_folder(path: &Path, resolve_self_vars: bool) -> Result<Self> {
        let file = search_resource_entrypoint(path)
            .await
            .ok_or("No metadata file found")?;
        Self::load_from_file(&file, resolve_self_vars).await
    }

    async fn load_ext(path: &Path, resolve_self_vars: bool) -> Result<Self> {
        let fs_meta = tokio::fs::metadata(path).await?;
        let mut resource = if fs_meta.is_dir() {
            Self::load_from_folder(path, resolve_self_vars).await?
        } else {
            Self::load_from_file(path, resolve_self_vars).await?
        };

        let meta = resource.metadata_mut();
        // The path is handed to the webviews, which join it with the resource's
        // relative asset paths (`system/missing.png`, forward slashes) and load the
        // result through the asset protocol. A verbatim path (`\\?\D:\...`, what
        // `resource_dir()`/`canonicalize()` yield on Windows) disables Win32 path
        // normalisation, so `/` is no longer a separator there, the file "does not
        // exist" for the fs scope and the icon fails to load (403). Store a plain
        // path instead — bundled packs are the only ones affected.
        meta.internal.path = strip_verbatim_prefix(path);
        meta.internal.filename = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        meta.internal.written_at = fs_meta.modified()?.into();

        resource.sanitize();
        resource.validate()?;
        Ok(resource)
    }

    async fn load(path: &Path) -> Result<Self> {
        Self::load_ext(path, true).await
    }

    fn load_from_memory_folder(
        folder_key: &str,
        files: &BTreeMap<String, Arc<[u8]>>,
    ) -> Result<Self> {
        let folder = normalize_memory_resource_key(folder_key)
            .ok_or_else(|| crate::error::SeelenLibError::from("Invalid virtual folder path"))?;
        let candidates = [
            format!("{folder}/metadata.yml"),
            format!("{folder}/metadata.slu"),
            format!("{folder}/metadata.yaml"),
            format!("{folder}/metadata.json"),
        ];
        let entry_key = candidates
            .iter()
            .find(|k| files.contains_key(k.as_str()))
            .ok_or_else(|| format!("No metadata file found in virtual folder {folder}"))?;

        let ext = entry_key
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let mut resource: Self = match ext.as_str() {
            "yml" | "yaml" => deserialize_extended_yaml_from_memory(entry_key, files, true)?,
            "json" | "jsonc" => {
                let bytes = files
                    .get(entry_key.as_str())
                    .ok_or_else(|| format!("Missing virtual file {entry_key}"))?;
                serde_json::from_slice(bytes.as_ref())?
            }
            "slu" => {
                let bytes = files
                    .get(entry_key.as_str())
                    .ok_or_else(|| format!("Missing virtual file {entry_key}"))?;
                let mut file = SluResourceFile::decode(Cursor::new(bytes.as_ref()))?;
                file.resource.sanitize();
                file.resource.verify()?;
                if Self::KIND != file.resource.kind {
                    return Err(format!(
                        "Resource file is not of expected kind: {:?} instead is {:?}",
                        Self::KIND,
                        file.resource.kind
                    )
                    .into());
                }
                let mut parsed: Self = file.try_parse_into()?;
                parsed.metadata_mut().internal.remote = Some(Box::new(file.resource));
                parsed
            }
            _ => return Err("Invalid virtual resource file extension".into()),
        };

        let meta = resource.metadata_mut();
        meta.internal.path = PathBuf::from(format!("memory://naip/{folder}"));
        meta.internal.filename = folder
            .rsplit_once('/')
            .map(|(_, name)| name.to_owned())
            .unwrap_or_else(|| folder.clone());
        meta.internal.bundled = true;

        resource.sanitize();
        resource.validate()?;
        Ok(resource)
    }

    /// Sanitize the resource data
    fn sanitize(&mut self) {}

    /// Validates the resource after sanitization
    fn validate(&self) -> Result<()> {
        Ok(())
    }

    /// Saves the resource in same path as it was loaded
    async fn save(&self) -> Result<()> {
        let mut save_path = self.metadata().internal.path.to_path_buf();
        if save_path.is_dir() {
            tokio::fs::create_dir_all(&save_path).await?;
            save_path = search_resource_entrypoint(&save_path)
                .await
                .unwrap_or_else(|| save_path.join("metadata.yml"));
        }

        let extension = save_path
            .extension()
            .ok_or("Invalid path extension")?
            .to_string_lossy()
            .to_lowercase();

        match extension.as_str() {
            "slu" => {
                let mut slu_file = SluResourceFile::load(&save_path).await?;
                slu_file.data = serde_json::to_value(self)?.into();
                slu_file.store(&save_path).await?;
            }
            "yml" | "yaml" => {
                let content = serde_yaml::to_string(self)?;
                tokio::fs::write(save_path, content).await?;
            }
            "json" | "jsonc" => {
                let content = serde_json::to_string_pretty(self)?;
                tokio::fs::write(save_path, content).await?;
            }
            _ => {
                return Err("Unsupported path extension".into());
            }
        }
        Ok(())
    }

    async fn delete(&self) -> Result<()> {
        let path = self.metadata().internal.path.to_path_buf();
        if path.is_dir() {
            tokio::fs::remove_dir_all(path).await?;
        } else {
            tokio::fs::remove_file(path).await?;
        }
        Ok(())
    }
}

/// `\\?\D:\x` -> `D:\x`, `\\?\UNC\server\share` -> `\\server\share`; other paths
/// are returned unchanged. See the note in `load_ext`.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

#[cfg(test)]
mod verbatim_tests {
    use super::*;

    #[test]
    fn strips_windows_verbatim_prefixes() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\D:\NAI\static")),
            PathBuf::from(r"D:\NAI\static")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\srv\share\x")),
            PathBuf::from(r"\\srv\share\x")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"C:\plain")),
            PathBuf::from(r"C:\plain")
        );
    }
}
