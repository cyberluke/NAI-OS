use std::{
    cmp::Ordering,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
};

use seelen_core::state::UpdateChannel;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use slu_ipc::{IPC, ServiceIpc, messages::SvcAction};
use tauri_plugin_updater::{Update, UpdaterExt};
use windows::{
    Foundation::Uri,
    Management::Deployment::{DeploymentOptions, PackageManager},
    core::HSTRING,
};

use crate::{
    app::get_app_handle, error::Result, state::application::FULL_STATE, utils::has_fixed_runtime,
};

use super::is_running_as_appx;

const MSIX_RELEASE_MANIFEST_URL: &str =
    "https://github.com/cyberluke/NAI-OS/releases/latest/download/latest-msix.json";
const MSIX_NIGHTLY_MANIFEST_URL: &str =
    "https://github.com/cyberluke/NAI-OS/releases/download/nightly/latest-msix.json";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MsixReleaseManifest {
    pub schema: String,
    pub version: String,
    pub package_family_name: String,
    pub file_name: String,
    pub url: String,
    pub sha256: String,
}

pub enum PendingUpdate {
    Nsis(Update),
    Msix(MsixReleaseManifest),
}

pub async fn check_for_updates() -> Result<Option<PendingUpdate>> {
    if tauri::is_dev() || has_fixed_runtime() {
        return Ok(None);
    }

    let state = FULL_STATE.load();
    let channel = state.settings.updater.channel;

    if is_running_as_appx() {
        return check_for_msix_updates(channel).await;
    }

    let mut update = None;

    if channel == UpdateChannel::Nightly {
        let updater: tauri_plugin_updater::Updater = get_app_handle()
            .updater_builder()
            .endpoints(vec![
                "https://github.com/cyberluke/NAI-OS/releases/download/nightly/latest.json"
                    .try_into()
                    .expect("Failed to parse url"),
            ])?
            .build()?;
        update = updater.check().await?;
    }

    // Release Channel
    if update.is_none() {
        let updater: tauri_plugin_updater::Updater = get_app_handle()
            .updater_builder()
            .endpoints(vec![
                "https://github.com/cyberluke/NAI-OS/releases/latest/download/latest.json"
                    .try_into()
                    .expect("Failed to parse url"),
            ])?
            .build()?;
        update = updater.check().await?;
    }

    Ok(update.map(PendingUpdate::Nsis))
}

async fn check_for_msix_updates(channel: UpdateChannel) -> Result<Option<PendingUpdate>> {
    let client = reqwest::Client::builder()
        .user_agent(format!("NAI-OS/{}", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(15))
        .build()?;

    let mut urls = Vec::new();
    if let Ok(override_url) = std::env::var("NAI_MSIX_MANIFEST_URL")
        && !override_url.trim().is_empty()
    {
        urls.push(override_url);
    } else {
        if channel == UpdateChannel::Nightly {
            urls.push(MSIX_NIGHTLY_MANIFEST_URL.to_string());
        }
        urls.push(MSIX_RELEASE_MANIFEST_URL.to_string());
    }

    let current = env!("CARGO_PKG_VERSION");
    for url in urls {
        let Ok(parsed) = reqwest::Url::parse(&url) else {
            continue;
        };
        if !is_allowed_update_host(&parsed) {
            log::warn!("updater: ignoring non-allowlisted MSIX manifest URL {url}");
            continue;
        }
        let Ok(resp) = client.get(parsed).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(manifest) = resp.json::<MsixReleaseManifest>().await else {
            continue;
        };
        if validate_msix_manifest(&manifest).is_err() {
            continue;
        }
        if compare_versions(&manifest.version, current) == Ordering::Greater {
            return Ok(Some(PendingUpdate::Msix(manifest)));
        }
    }

    Ok(None)
}

fn is_allowed_update_host(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    host == "github.com"
        || host.ends_with(".github.com")
        || host.ends_with(".githubusercontent.com")
        || host.ends_with(".r2.dev")
        || host == "nai-haus.com" || host == "www.nai-haus.com"
        || host.ends_with(".nai-haus.com")
}

fn validate_msix_manifest(manifest: &MsixReleaseManifest) -> std::result::Result<(), String> {
    if manifest.schema != "nai.os.msix.release.v1" {
        return Err(format!("unsupported MSIX manifest schema '{}'", manifest.schema));
    }
    if manifest.package_family_name != "NAI.NAIOS_0kmxdvg8axcr2"
        && manifest.package_family_name != "NAI.NAIOS_w1kma8hx1t516"
    {
        return Err("unexpected MSIX package family name".into());
    }
    if manifest.sha256.len() != 64 || !manifest.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid MSIX SHA-256 digest".into());
    }
    if manifest.file_name.is_empty()
        || manifest.file_name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || !manifest.file_name.ends_with(".msix")
    {
        return Err("invalid MSIX file name".into());
    }
    let url = reqwest::Url::parse(&manifest.url).map_err(|e| format!("invalid MSIX url: {e}"))?;
    if !is_allowed_update_host(&url) {
        return Err(format!(
            "non-allowlisted MSIX url host: {}",
            url.host_str().unwrap_or_default()
        ));
    }
    Ok(())
}

fn parse_version_parts(raw: &str) -> Vec<u64> {
    raw.split(['.', '-', '+'])
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

fn compare_versions(a: &str, b: &str) -> Ordering {
    let pa = parse_version_parts(a);
    let pb = parse_version_parts(b);
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let va = pa.get(i).copied().unwrap_or(0);
        let vb = pb.get(i).copied().unwrap_or(0);
        match va.cmp(&vb) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }
    Ordering::Equal
}

fn file_uri(path: &Path) -> Result<Uri> {
    let raw = path.to_string_lossy();
    let plain = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .unwrap_or_else(|| raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string());
    let forward = plain.replace('\\', "/");
    let text = if forward.starts_with("//") {
        format!("file:{forward}")
    } else {
        format!("file:///{forward}")
    };
    Ok(Uri::CreateUri(&HSTRING::from(text))?)
}

async fn stop_service_and_restore_taskbar() {
    let _ = crate::widgets::weg::taskbar_guard::detach_taskbar_guard();
    crate::widgets::unregister_all_app_bars();
    if let Err(err) = ServiceIpc::send(SvcAction::EnsureNativeShell).await {
        log::warn!("Failed to ensure native desktop shell before update: {err}");
    }
    if let Err(err) = ServiceIpc::send(SvcAction::RestoreNativeTaskbar).await {
        log::warn!("Failed to restore native taskbar via service before update: {err}");
    }
    if let Err(err) = ServiceIpc::send(SvcAction::Stop).await {
        log::warn!("Failed to send stop to service before update: {err}");
    } else {
        let mut waited_ms = 0u32;
        while ServiceIpc::can_stablish_connection() && waited_ms < 2000 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            waited_ms += 100;
        }
    }
}

pub async fn download_msix_update_staged(manifest: &MsixReleaseManifest) -> Result<PathBuf> {
    validate_msix_manifest(manifest).map_err(crate::error::AppError::from)?;
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("LOCALAPPDATA is unset")?;
    let updates_dir = local_app_data.join("NAI").join("OS").join("updates");
    tokio::fs::create_dir_all(&updates_dir).await?;
    let target_msix = updates_dir.join(&manifest.file_name);

    let client = reqwest::Client::builder()
        .user_agent(format!("NAI-OS/{}", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(300))
        .build()?;
    let resp = client.get(&manifest.url).send().await?;
    if !resp.status().is_success() {
        return Err(format!("MSIX download failed with HTTP {}", resp.status()).into());
    }
    let bytes = resp.bytes().await?;
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !digest.eq_ignore_ascii_case(&manifest.sha256) {
        return Err("MSIX update SHA-256 mismatch".into());
    }
    tokio::fs::write(&target_msix, &bytes).await?;

    let verify_target = target_msix.clone();
    let sig_ok = tokio::task::spawn_blocking(move || -> bool {
        let escaped_path = verify_target.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$ErrorActionPreference='Stop'; $s=Get-AuthenticodeSignature -LiteralPath '{escaped_path}'; \
             if ($s.Status -ne 'Valid') {{ exit 2 }}; \
             $oid='1.3.6.1.4.1.311.97.407695125.916501784.65740412.670524888'; \
             $eku=$s.SignerCertificate.Extensions | Where-Object {{ $_ -is [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension] }}; \
             $hasAzure=$eku -and (@($eku.EnhancedKeyUsages | ForEach-Object {{ $_.Value }}) -contains $oid); \
             if (-not $hasAzure -and -not ($s.SignerCertificate.Subject -match 'CN=NAI OS')) {{ exit 2 }}"
        );
        crate::utils::process::run_managed_worker(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", &script],
            std::time::Duration::from_secs(30),
        )
        .ok()
        .flatten()
        .is_some_and(|out| out.status.success())
    })
    .await
    .unwrap_or(false);
    if !sig_ok {
        let _ = tokio::fs::remove_file(&target_msix).await;
        return Err("MSIX update failed Authenticode verification".into());
    }

    Ok(target_msix)
}

pub async fn apply_staged_msix_update(
    manifest: &MsixReleaseManifest,
    target_msix: &Path,
    auto_relaunch: bool,
) -> Result<()> {
    if auto_relaunch {
        let cur_pid = std::process::id();
        let aumid = format!("{}!App", manifest.package_family_name);
        // Detached watcher: waits for current NAI-OS PID to terminate during in-place
        // AddPackageAsync, then relaunches the upgraded shell automatically.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        let _ = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "for ($i=0; $i -lt 180; $i++) { if (-not (Get-Process -Id ([int]$env:NAI_OLD_PID) -ErrorAction SilentlyContinue)) { break }; Start-Sleep -Milliseconds 500 }; $svc = Join-Path $env:LOCALAPPDATA 'Microsoft\\WindowsApps\\nai-os-service.exe'; if (Test-Path -LiteralPath $svc) { & $svc ensure-shell | Out-Null }; Start-Sleep -Milliseconds 500; $t = Get-ScheduledTask -TaskPath '\\NAI OS\\' -TaskName 'NAI OS Service' -ErrorAction SilentlyContinue; if ($t) { Start-ScheduledTask -TaskPath '\\NAI OS\\' -TaskName 'NAI OS Service' -ErrorAction SilentlyContinue } elseif (Test-Path -LiteralPath $svc) { Start-Process -FilePath $svc -ArgumentList '--startup' -WindowStyle Hidden }; Start-Process 'explorer.exe' -ArgumentList ('shell:AppsFolder\\' + $env:NAI_RELAUNCH_AUMID)",
            ])
            .env("NAI_OLD_PID", cur_pid.to_string())
            .env("NAI_RELAUNCH_AUMID", &aumid)
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .spawn();
    }

    stop_service_and_restore_taskbar().await;

    let install_path = target_msix.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let manager = PackageManager::new()?;
        let op = manager.AddPackageAsync(
            &file_uri(&install_path)?,
            None,
            DeploymentOptions::ForceApplicationShutdown,
        )?;
        let result = op.join()?;
        let error_text = result.ErrorText()?.to_string();
        if !error_text.is_empty() || result.ExtendedErrorCode()?.is_err() {
            return Err(format!(
                "MSIX in-place upgrade failed: {error_text} ({:?})",
                result.ExtendedErrorCode()?
            )
            .into());
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("MSIX install task failed: {e}"))??;

    Ok(())
}

async fn install_msix_update(manifest: MsixReleaseManifest) -> Result<()> {
    let staged_path = download_msix_update_staged(&manifest).await?;
    apply_staged_msix_update(&manifest, &staged_path, true).await
}

pub async fn trace_update_intallation(update: PendingUpdate) -> Result<()> {
    match update {
        PendingUpdate::Msix(manifest) => install_msix_update(manifest).await,
        PendingUpdate::Nsis(update) => {
            log::trace!("Update: downloading");
            let bytes = update
                .download(
                    |_chunk_length, _content_length| {},
                    || log::trace!("Update: download finished"),
                )
                .await?;

            stop_service_and_restore_taskbar().await;

            update.install(bytes)?;
            log::trace!("Update: intallation finished");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_handles_three_and_four_part_versions() {
        assert_eq!(compare_versions("2.8.236", "2.8.235"), Ordering::Greater);
        assert_eq!(compare_versions("2.8.236.0", "2.8.236"), Ordering::Equal);
        assert_eq!(compare_versions("2.8.235", "2.8.236"), Ordering::Less);
    }

    #[test]
    fn manifest_validation_rejects_untrusted_host_or_bad_sha() {
        let good = MsixReleaseManifest {
            schema: "nai.os.msix.release.v1".into(),
            version: "2.8.247".into(),
            package_family_name: "NAI.NAIOS_0kmxdvg8axcr2".into(),
            file_name: "NAI.OS_2.8.247.0_x64.msix".into(),
            url: "https://github.com/cyberluke/NAI-OS/releases/latest/download/NAI.OS_2.8.247.0_x64.msix".into(),
            sha256: "a".repeat(64),
        };
        assert!(validate_msix_manifest(&good).is_ok());

        let mut http_url = good.clone();
        http_url.url = "http://github.com/cyberluke/NAI-OS/releases/latest/download/NAI.OS.msix".into();
        assert!(validate_msix_manifest(&http_url).is_err());

        let mut bad_host = good.clone();
        bad_host.url = "https://evil.example.com/NAI.OS.msix".into();
        assert!(validate_msix_manifest(&bad_host).is_err());

        let mut bad_sha = good;
        bad_sha.sha256 = "not-hex".into();
        assert!(validate_msix_manifest(&bad_sha).is_err());
    }
}
