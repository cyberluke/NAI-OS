//! Shared NAI-Lattice fabric host lifecycle.
//!
//! NAI-Lattice is a shared runtime (like the VC++ redistributable): every NAI
//! product bundles a host, but exactly one per-user fabric process runs. This
//! manager owns the product-neutral installation contract — it never depends on
//! optional external release tooling:
//!
//!   `%LOCALAPPDATA%\NAI\Lattice\active.json`
//!   `%LOCALAPPDATA%\NAI\Lattice\runtime\<version>\nai-fabric-host.exe`
//!
//!  1. **Verify** the bundled artifact against the manifest SHA-256 and target.
//!  2. **Install** it atomically into `runtime\<version>` and write `active.json`
//!     (version, SHA-256, source, git, timestamp). `active.json` is the shared
//!     cross-product version pointer.
//!  3. **Run** the active release by spawning `nai-fabric-host.exe` directly
//!     (detached, no console). The host's own per-user singleton arbitrates.
//!  4. **Skip** when the running host is at least as new as the desired version
//!     (newest valid of bundled/active) and speaks a compatible protocol.
//!  5. **Update forward only** (newest wins): install the new release, then
//!     perform our own verified stop + spawn. No optional release watcher is
//!     required. A newer host installed by another product is adopted, never
//!     downgraded.
//!
//! Legacy hosts installed by the legacy external release layout (`releases\<version>`)
//! or the old `v1` staging path are recognized for adoption/migration, but this
//! manager never writes those layouts.
//!
//! Safety properties:
//!   * Cross-product manager lock (`Local\NAI.Lattice.Host.Manager.v1`) around
//!     every install/launch decision; the lock is released between turns so
//!     every product can participate.
//!   * Newest-wins version policy: a newer compatible host is adopted; a newer
//!     valid active release is launched, never replaced by an older bundle.
//!   * Termination only ever targets a process whose image leaf is exactly
//!     `nai-fabric-host.exe`; the monitor is stopped before its worker.
//!   * Panic isolation, exponential backoff and a crash-loop guard (max 5
//!     controlled restarts per 10 minutes) instead of a spawn/kill storm.

use std::{
    cmp::Ordering,
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Once, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            CreateMutexW, OpenProcess, QueryFullProcessImageNameW, ReleaseMutex, TerminateProcess,
            WaitForSingleObject, PROCESS_NAME_WIN32,
        },
    },
};

use crate::utils::constants::SEELEN_COMMON;
use crate::windows_api::string_utils::WindowsString;

const HOST_EXE: &str = "nai-fabric-host.exe";
const HOST_MANIFEST: &str = "host-manifest.json";
const ACTIVE_JSON: &str = "active.json";
const PREVIOUS_JSON: &str = "previous.json";
const ACTIVATION_JOURNAL: &str = "activation.json";
/// Durable, operator-authored ceiling on automatic forward activation. It is
/// written by the rollback transaction (together with the journal) so a product
/// that keeps bundling a newer host cannot silently re-promote it after an
/// intentional rollback. Newest-valid-wins is suspended only while this file
/// exists with `hold = true`.
const ACTIVATION_HOLD: &str = "activation-hold.json";
const ACTIVATION_SCHEMA: u32 = 1;
/// Durable repair-required marker written by the fabric monitor after a
/// crash-loop breaker trips. While it names the desired version, this product
/// must NOT keep restarting the same artifact: that only re-reads the ledger
/// and burns CPU/IO without ever succeeding.
const HOST_FAILURE: &str = "host-failure.json";
const HOST_FAILURE_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Authenticode signer thumbprints allowed to sign the bundled fabric host
/// (NAI Lattice sovereign CA leaf; rotate here when the leaf rotates).
const ALLOWED_HOST_SIGNER_SHA1: &[&str] = &["9C6CBCF11016FD17ABCA7F7816A16E7ECBDE861D"];

/// Immutable Azure Artifact Signing profile EKU for `NAI2 / NAIPublic`
/// (`CN="Borpas, s.r.o.", O="Borpas, s.r.o.", L=Ostrava, S=Moravia-Silesia, C=CZ`).
/// Matches across 72-hour ephemeral leaf certificate rotations when paired with
/// a `Valid` `WinVerifyTrust` chain.
const ALLOWED_AZURE_PROFILE_EKU_OID: &str =
    "1.3.6.1.4.1.311.97.407695125.916501784.65740412.670524888";
const ALLOWED_AZURE_SUBJECT_NEEDLE: &str = "Borpas, s.r.o.";

/// Cross-product manager lock. Every NAI product ships its own host bundle, but
/// exactly one process may install/activate/launch the shared singleton at a
/// time. This name is part of the shared contract, not NAI-OS-specific.
const MANAGER_MUTEX: &str = "Local\\NAI.Lattice.Host.Manager.v1";
const MANAGER_WAIT_MS: u32 = 10_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const HEALTHY_TICK: Duration = Duration::from_secs(20);
const RETRY_TICK: Duration = Duration::from_secs(5);
const LONG_RETRY_TICK: Duration = Duration::from_secs(60);

const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// A downgrade may have to rebuild the derived projection from the committed
/// ledger because the newer runtime's hotstore is not guaranteed readable by
/// the older one. That is expected work, not a failed rollback.
const ROLLBACK_READY_TIMEOUT: Duration = Duration::from_secs(300);
const MONITOR_GRACE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const TERMINATE_WAIT_MS: u32 = 5_000;

/// Spawn the manager once, off the startup path.
pub fn ensure_on_startup() {
    static START: Once = Once::new();
    START.call_once(|| {
        if let Err(err) = std::thread::Builder::new()
            .name("lattice-host-manager".into())
            .spawn(run)
        {
            log::error!("lattice host: could not spawn manager thread: {err}");
        }
    });
}

fn run() {
    log::info!("lattice host: shared-runtime manager started");
    warn_legacy_layout();
    let mut state = SupervisorState::default();
    let mut manager = ManagerLock::new();
    let mut last_message: Option<String> = None;
    let mut failures = 0u32;

    loop {
        let started = Instant::now();
        if !manager.acquire(MANAGER_WAIT_MS) {
            // Another NAI product is installing/activating/launching the shared
            // singleton right now. Skip this turn instead of racing it.
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }

        // A panic inside one turn must not silently kill the shared runtime
        // manager or leave the manager mutex held.
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reconcile(&mut state)));
        manager.release();
        if result.is_ok() {
            mark_activation_complete_if_healthy();
        }
        let result = match result {
            Ok(result) => result,
            Err(_) => {
                Err("LATTICE_HOST_PANIC: supervisor turn panicked; manager continues".to_string())
            }
        };

        let (tick, message, warn) = match result {
            Ok(outcome) => {
                failures = 0;
                let attention = outcome.needs_attention();
                (
                    if attention { RETRY_TICK } else { HEALTHY_TICK },
                    outcome.describe(),
                    attention,
                )
            }
            Err(err) => {
                failures = failures.saturating_add(1);
                let factor = 2u32.saturating_pow(failures.min(5));
                let tick = (RETRY_TICK * factor).min(LONG_RETRY_TICK);
                (tick, format!("degraded: {err}"), true)
            }
        };

        if last_message.as_deref() != Some(message.as_str()) {
            if warn {
                log::warn!("lattice host: {message}");
            } else {
                log::info!("lattice host: {message}");
            }
            last_message = Some(message);
        }

        std::thread::sleep(tick.saturating_sub(started.elapsed()));
    }
}

#[derive(Default)]
struct SupervisorState {
    bundle_cache: HashCache,
    installed_cache: HashCache,
    /// Timestamps of controlled restarts. More than a handful in the sliding
    /// window means the artifact itself is crash-looping; stop fighting it.
    recoveries: Vec<Instant>,
}

impl SupervisorState {
    const RECOVERY_WINDOW: Duration = Duration::from_secs(600);
    const RECOVERY_LIMIT: usize = 5;

    fn note_recovery(&mut self) -> Result<(), String> {
        let now = Instant::now();
        self.recoveries
            .retain(|at| now.duration_since(*at) < Self::RECOVERY_WINDOW);
        self.recoveries.push(now);
        if self.recoveries.len() > Self::RECOVERY_LIMIT {
            return Err(format!(
                "LATTICE_HOST_CRASH_LOOP: {} controlled restarts within {}s; backing off until the window clears",
                self.recoveries.len(),
                Self::RECOVERY_WINDOW.as_secs()
            ));
        }
        Ok(())
    }
}

/// Install or upgrade the shared NAI Lattice host from an externally acquired
/// verified bundle folder (`nai-fabric-host.exe` + `host-manifest.json`).
pub fn install_or_upgrade_from_bundle_dir(dir: &Path) -> Result<(), String> {
    let bundle = bundle_from_dir(dir)?
        .ok_or_else(|| format!("no host-manifest.json found in {}", dir.display()))?;
    let mut manager = ManagerLock::new();
    if !manager.acquire(15_000) {
        return Err("another NAI product is currently updating Lattice; will retry".into());
    }
    let mut state = SupervisorState::default();
    let res = reconcile_bundle(bundle, &mut state);
    manager.release();
    if res.is_ok() {
        mark_activation_complete_if_healthy();
    }
    let outcome = res?;
    if outcome.needs_attention() {
        return Err(outcome.describe());
    }
    Ok(())
}

fn reconcile(state: &mut SupervisorState) -> Result<Outcome, String> {
    let Some(bundle) = resolve_bundle()? else {
        return legacy_reconcile();
    };
    reconcile_bundle(bundle, state)
}

fn reconcile_bundle(bundle: Bundle, state: &mut SupervisorState) -> Result<Outcome, String> {
    verify_bundle(&bundle, &mut state.bundle_cache)?;

    // A durable rollback hold is an operator decision, not a hint. Refuse to
    // decide anything until its exact ceiling release is present and valid; a
    // missing/corrupt rollback target must degrade, never silently re-promote
    // the release the operator rolled back from.
    let hold = read_hold().filter(|hold| hold.hold);
    if let Some(hold) = &hold {
        if let Err(error) = verify_rollback_target(&hold.ceiling, &hold.ceiling_sha256) {
            return Ok(Outcome::Degraded(format!(
                "LATTICE_ROLLBACK_TARGET_INVALID: hold ceiling {} is not usable ({error}); refusing to promote any release above it",
                hold.ceiling
            )));
        }
    }

    // Resolve an interrupted activation/rollback before making a new decision.
    // This runs under the caller's cross-product manager lock.
    if let Some(note) = recover_transaction(state)? {
        log::warn!("lattice host: {note}");
    }
    let hold = read_hold().filter(|hold| hold.hold);

    // Shared-runtime contract: `desired` is the newest valid of this product's
    // bundle and the shared `active.json`. A newer compatible host is adopted,
    // never downgraded, unless an explicit rollback hold clamps the floor.
    let installed = installed_state(&bundle, &mut state.installed_cache);
    let mut desired = desired_version(&bundle, installed.as_ref(), hold.as_ref());

    let snap = snapshot(&bundle);
    if snap.worker_alive {
        if let Some(running) = snap.running.as_deref() {
            if snap.protocol_ok && version_cmp(running, &desired) != Ordering::Less {
                state.recoveries.clear();
                clear_host_failure();
                reap_stale_generations(running);
                return Ok(if version_cmp(running, &desired) == Ordering::Greater {
                    Outcome::Adopted(format!("{running} (newer than desired {desired})"))
                } else {
                    Outcome::Healthy
                });
            }
            if !snap.protocol_ok && version_cmp(running, &desired) != Ordering::Less {
                return Ok(Outcome::Degraded(format!(
                    "LATTICE_HOST_PROTOCOL_MISMATCH: shared host {running} speaks protocol ({}), outside this product's range {}..{}",
                    protocol_summary(snap.protocol.as_ref()),
                    bundle.manifest.protocol_min,
                    bundle.manifest.protocol_max
                )));
            }
            // Older than desired: upgrade below.
        } else {
            // Unversioned legacy staging. It is shared and already serving;
            // adopt it if compatible instead of killing another product's host.
            return Ok(if snap.protocol_ok {
                Outcome::Adopted("unversioned legacy host".into())
            } else {
                Outcome::Degraded(
                    "LATTICE_HOST_PROTOCOL_MISMATCH: unversioned shared host is outside this product's protocol range".into(),
                )
            });
        }
    }

    // Crash-loop breaker: the monitor publishes a durable repair marker when a
    // worker refuses startup repeatedly (e.g. corrupt ledger). Respect it: do
    // not stop/launch the same version again. A newer desired version, a manual
    // repair, or deleting the marker re-enables the normal path.
    if let Some((path, failure)) = host_failure_for(&desired) {
        let detail = if !failure.last_error.trim().is_empty() {
            failure.last_error.trim().to_string()
        } else {
            failure
                .stderr_tail
                .lines()
                .last()
                .unwrap_or("worker refused startup")
                .trim()
                .to_string()
        };
        return Ok(Outcome::Degraded(format!(
            "LATTICE_HOST_REPAIR_REQUIRED: {desired} refused startup {}x in {}s: {detail} (marker {}); repair the runtime, install a newer host, or remove the marker to retry",
            failure.attempts,
            failure.window_secs,
            path.display()
        )));
    }

    // Ensure the desired release exists in our runtime layout.
    let mut installed_now = false;
    let desired_ready = installed
        .as_ref()
        .is_some_and(|release| release.version == desired && release.valid);
    if !desired_ready {
        if desired != bundle.manifest.version {
            return Err(format!(
                "LATTICE_HOST_STATE_INCONSISTENT: desired {desired} is not a valid installed release and is newer than the bundled {}",
                bundle.manifest.version
            ));
        }
        install_bundled(&bundle, &mut state.installed_cache, &PauseHook::none())?;
        installed_now = true;
    }

    // Re-read the shared activation: another product may have won the race.
    let installed = installed_state(&bundle, &mut state.installed_cache);
    desired = desired_version(&bundle, installed.as_ref(), hold.as_ref());

    let snap = snapshot(&bundle);
    if let Some(running) = snap.running.as_deref() {
        let cmp = version_cmp(running, &desired);
        if cmp != Ordering::Less {
            if snap.protocol_ok {
                state.recoveries.clear();
                reap_stale_generations(running);
                return Ok(if cmp == Ordering::Greater {
                    Outcome::Adopted(format!("{running} (newer than desired {desired})"))
                } else if installed_now {
                    Outcome::Installed(desired)
                } else {
                    Outcome::Healthy
                });
            }
            return Ok(Outcome::Degraded(format!(
                "LATTICE_HOST_PROTOCOL_MISMATCH: shared host {running} speaks protocol ({}), outside this product's range {}..{}",
                protocol_summary(snap.protocol.as_ref()),
                bundle.manifest.protocol_min,
                bundle.manifest.protocol_max
            )));
        }
    }

    // Running host is older than desired (or absent): replace it deterministically.
    if snap.worker_alive {
        log::warn!(
            "lattice host: replacing running shared host {:?} with {desired}",
            snap.running
        );
        state.note_recovery()?;
        stop_host_tree()?;
    } else if let Some(monitor) = snap.monitor_pid {
        log::info!(
            "lattice host: monitor pid {monitor} is alive but the worker is absent; waiting up to {}s",
            MONITOR_GRACE.as_secs()
        );
        if wait_for_worker(Some(&desired), MONITOR_GRACE).is_ok() {
            return Ok(if installed_now {
                Outcome::Installed(desired)
            } else {
                Outcome::Launched
            });
        }
        log::warn!(
            "lattice host: monitor pid {monitor} did not restore the worker; performing a controlled restart"
        );
        state.note_recovery()?;
        stop_host_tree()?;
    }

    ensure_launched(&desired)?;
    wait_for_worker(Some(&desired), READY_TIMEOUT)?;
    // The endpoint is the first place a newly launched host publishes its
    // protocol range. Never claim success for a shared host this product
    // cannot actually speak to.
    let after = snapshot(&bundle);
    if !after.protocol_ok {
        return Ok(Outcome::Degraded(format!(
            "LATTICE_HOST_PROTOCOL_MISMATCH: launched host {} speaks protocol ({}), outside this product's range {}..{}",
            after.running.as_deref().unwrap_or(&desired),
            protocol_summary(after.protocol.as_ref()),
            bundle.manifest.protocol_min,
            bundle.manifest.protocol_max
        )));
    }
    if after.protocol_ok {
        if let Some(running) = after.running.as_deref() {
            reap_stale_generations(running);
        }
    }
    Ok(if installed_now {
        Outcome::Installed(desired)
    } else if snap.worker_alive {
        Outcome::Updated(desired)
    } else {
        Outcome::Launched
    })
}

#[derive(Debug)]
enum Outcome {
    Healthy,
    Adopted(String),
    Installed(String),
    Launched,
    Updated(String),
    Degraded(String),
}

impl Outcome {
    /// Only Degraded warrants a warning log / short retry tick. Adopted,
    /// Installed, Launched and Updated are successful transitions.
    fn needs_attention(&self) -> bool {
        matches!(self, Outcome::Degraded(_))
    }

    fn describe(&self) -> String {
        match self {
            Outcome::Healthy => "healthy: shared host installed and running".into(),
            Outcome::Adopted(v) => format!("adopted shared host {v} (no downgrade)"),
            Outcome::Installed(v) => format!("installed release {v} and ensured it is running"),
            Outcome::Launched => "launched the installed host".into(),
            Outcome::Updated(v) => format!("updated the running host to {v}"),
            Outcome::Degraded(reason) => format!("degraded: {reason}"),
        }
    }
}

// ── bundle ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
struct HostManifest {
    version: String,
    #[serde(default = "default_protocol")]
    protocol_min: u32,
    #[serde(default = "default_protocol")]
    protocol_max: u32,
    #[serde(default)]
    target: String,
    sha256: String,
    #[serde(default)]
    built_at_unix_ms: i64,
    #[serde(default)]
    source: String,
    #[serde(default)]
    git: String,
    #[serde(default)]
    signature_status: String,
    #[serde(default)]
    signer_subject: String,
    #[serde(default)]
    signer_thumbprint: String,
    /// Manifest-bound remote embedding policy.
    /// - `enabled` / `disabled` are passed to the child as
    ///   `NAI_LATTICE_REMOTE_APPS=1|0`.
    /// - `runtime-policy` (and the host-side aliases `policy` / `default`)
    ///   means the FINOS capability is compiled in but enabling is decided by
    ///   the host's validated capability policy; the supervisor passes no veto.
    /// A restricted host also fails closed at compile time if the policy
    /// environment is absent.
    #[serde(default)]
    remote_apps: Option<String>,
}

fn default_protocol() -> u32 {
    1
}

/// Remote embedding policy values accepted from the NAI-Lattice producer
/// (`scripts/release/create-host-manifest.ps1`). `runtime-policy` keeps the
/// FINOS capability compiled in and defers enabling to the host's validated
/// capability policy.
const REMOTE_APPS_POLICIES: [&str; 5] =
    ["enabled", "disabled", "runtime-policy", "policy", "default"];

fn remote_apps_policy_is_valid(policy: &str) -> bool {
    REMOTE_APPS_POLICIES.contains(&policy)
}

/// Translate the manifest policy into the legacy `NAI_LATTICE_REMOTE_APPS`
/// veto environment. `None` means: do not override the host's runtime policy.
/// Unknown values fail closed (`0`) even though `verify_bundle` rejects them.
fn remote_apps_env_value(policy: Option<&str>) -> Option<&'static str> {
    match policy {
        Some("enabled") => Some("1"),
        Some("disabled") => Some("0"),
        Some("runtime-policy" | "policy" | "default") => None,
        Some(_) => Some("0"),
        None => None,
    }
}

#[derive(Debug, Clone)]
struct Bundle {
    dir: PathBuf,
    exe: PathBuf,
    manifest: HostManifest,
}

fn resolve_bundle() -> Result<Option<Bundle>, String> {
    if let Some(dir) = qualification_bundle() {
        return bundle_from_dir(dir);
    }
    let mut candidates = vec![SEELEN_COMMON
        .app_resource_dir()
        .join("static")
        .join("lattice")
        .join("host")];
    #[cfg(debug_assertions)]
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("static")
            .join("lattice")
            .join("host"),
    );

    for dir in candidates {
        if let Some(bundle) = bundle_from_dir(&dir)? {
            return Ok(Some(bundle));
        }
    }
    Ok(None)
}

fn bundle_from_dir(dir: &Path) -> Result<Option<Bundle>, String> {
    let manifest_path = dir.join(HOST_MANIFEST);
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
    let manifest: HostManifest = serde_json::from_str(&text)
        .map_err(|e| format!("parse {}: {e}", manifest_path.display()))?;
    let exe = dir.join(HOST_EXE);
    if !exe.is_file() {
        return Err(format!(
            "LATTICE_HOST_BUNDLE_INCOMPLETE: manifest exists but {} is missing",
            exe.display()
        ));
    }
    Ok(Some(Bundle {
        dir: dir.to_path_buf(),
        exe,
        manifest,
    }))
}

fn verify_bundle(bundle: &Bundle, cache: &mut HashCache) -> Result<(), String> {
    let m = &bundle.manifest;
    if !safe_version_label(&m.version) {
        return Err(format!(
            "LATTICE_HOST_BUNDLE_INVALID: manifest version {:?} is not a safe release label",
            m.version
        ));
    }
    if m.sha256.len() != 64 || !m.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(
            "LATTICE_HOST_BUNDLE_INVALID: manifest sha256 is not a 64-char hex digest".into(),
        );
    }
    if m.protocol_min > m.protocol_max {
        return Err(format!(
            "LATTICE_HOST_BUNDLE_INVALID: protocol range {}..{} is inverted",
            m.protocol_min, m.protocol_max
        ));
    }
    if let Some(policy) = &m.remote_apps {
        if !remote_apps_policy_is_valid(policy) {
            return Err(format!(
                "LATTICE_HOST_BUNDLE_INVALID: remote_apps must be enabled|disabled|runtime-policy, got {policy:?}"
            ));
        }
    }
    let expected_target = if cfg!(target_arch = "x86_64") {
        "x86_64-pc-windows-msvc"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64-pc-windows-msvc"
    } else {
        ""
    };
    if !m.target.is_empty()
        && !expected_target.is_empty()
        && !m.target.eq_ignore_ascii_case(expected_target)
    {
        return Err(format!(
            "LATTICE_HOST_ARCH_MISMATCH: bundle target {} does not match this build {}",
            m.target, expected_target
        ));
    }
    let actual = sha256_cached(&bundle.exe, cache)?;
    if !actual.eq_ignore_ascii_case(&m.sha256) {
        return Err(format!(
            "LATTICE_HOST_BUNDLE_CORRUPT: SHA-256 mismatch (manifest {}, actual {}) at {}",
            truncate(&m.sha256, 12),
            truncate(&actual, 12),
            bundle.exe.display()
        ));
    }

    // Producer manifests use "Signed" (Lattice create-host-manifest) while
    // NAI OS-built manifests use the Authenticode status "Valid". Both mean
    // the same thing; the actual signature is verified below, so neither
    // label is trusted on its own.
    let signed_label = m.signature_status.eq_ignore_ascii_case("Valid")
        || m.signature_status.eq_ignore_ascii_case("Signed");
    if signed_label {
        if m.signer_thumbprint.is_empty() {
            return Err(format!(
                "LATTICE_HOST_BUNDLE_INVALID: signature_status={} but signer_thumbprint is empty",
                m.signature_status
            ));
        }
        let thumbprint_allowed = ALLOWED_HOST_SIGNER_SHA1
            .iter()
            .any(|thumb| thumb.eq_ignore_ascii_case(&m.signer_thumbprint));
        let azure_subject_hint = m.signer_subject.contains(ALLOWED_AZURE_SUBJECT_NEEDLE);
        if !thumbprint_allowed && !azure_subject_hint {
            return Err(format!(
                "LATTICE_HOST_SIGNER_UNTRUSTED: {} ({}) is not an allowed NAI Lattice signer",
                m.signer_thumbprint, m.signer_subject
            ));
        }
        verify_authenticode(&bundle.exe)?;
    } else if cfg!(debug_assertions) {
        log::warn!(
            "lattice host: bundle is not Authenticode-Valid ({}); allowed in debug only",
            m.signature_status
        );
    } else {
        return Err(format!(
            "LATTICE_HOST_BUNDLE_UNSIGNED: signature_status={:?} at {}",
            m.signature_status,
            bundle.exe.display()
        ));
    }

    log::debug!(
        "lattice host: verified bundle {} v{} ({}) built_at={} signer={} ({}) at {}",
        m.source,
        m.version,
        m.git,
        m.built_at_unix_ms,
        m.signer_subject,
        m.signer_thumbprint,
        bundle.dir.display()
    );
    Ok(())
}

/// Verify the Windows Authenticode signature and chain of a file, and pin the
/// signing certificate to the NAI Lattice leaf. The trust anchor is the NAI
/// Sovereign Root CA installed by the installer; this is the Windows signature
/// format, not a public CA. WinVerifyTrust alone accepts any trusted publisher,
/// so the certificate thumbprint is checked explicitly here; a manifest's
/// self-declared signer field is not proof of the file's signer.
fn verify_authenticode(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::Security::Cryptography::{
        CERT_SHA1_HASH_PROP_ID, CertGetCertificateContextProperty,
    };
    use windows::Win32::Security::WinTrust::{
        WinVerifyTrust, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
        WINTRUST_DATA_PROVIDER_FLAGS, WINTRUST_DATA_UICONTEXT, WINTRUST_FILE_INFO,
        WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
        WTD_UI_NONE,
    };

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        hFile: HANDLE::default(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: std::ptr::null_mut(),
        pSIPClientData: std::ptr::null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        hWVTStateData: HANDLE::default(),
        pwszURLReference: PWSTR::null(),
        dwProvFlags: WINTRUST_DATA_PROVIDER_FLAGS(0),
        dwUIContext: WINTRUST_DATA_UICONTEXT(0),
        pSignatureSettings: std::ptr::null_mut(),
    };

    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action,
            &mut data as *mut _ as *mut _,
        )
    };

    // The state data must be read before WTD_STATEACTION_CLOSE frees it.
    let result = (|| -> Result<(), String> {
        if status != 0 {
            return Err(format!(
                "LATTICE_HOST_SIGNATURE_INVALID: WinVerifyTrust 0x{status:08X} for {}",
                path.display()
            ));
        }

        let provider = unsafe { WTHelperProvDataFromStateData(data.hWVTStateData) };
        if provider.is_null() {
            return Err(format!(
                "LATTICE_HOST_SIGNATURE_INVALID: no provider data for {}",
                path.display()
            ));
        }
        let signer = unsafe { WTHelperGetProvSignerFromChain(provider, 0, false, 0) };
        if signer.is_null() {
            return Err(format!(
                "LATTICE_HOST_SIGNATURE_INVALID: no signer for {}",
                path.display()
            ));
        }
        let chain = unsafe { (*signer).pasCertChain };
        if chain.is_null() {
            return Err(format!(
                "LATTICE_HOST_SIGNATURE_INVALID: no certificate chain for {}",
                path.display()
            ));
        }
        let cert = unsafe { (*chain).pCert };
        if cert.is_null() {
            return Err(format!(
                "LATTICE_HOST_SIGNATURE_INVALID: no signer certificate for {}",
                path.display()
            ));
        }
        let mut thumbprint = [0u8; 20];
        let mut thumbprint_len = thumbprint.len() as u32;
        unsafe {
            CertGetCertificateContextProperty(
                cert,
                CERT_SHA1_HASH_PROP_ID,
                Some(thumbprint.as_mut_ptr() as *mut core::ffi::c_void),
                &mut thumbprint_len,
            )
        }
        .map_err(|e| format!("LATTICE_HOST_SIGNATURE_INVALID: signer thumbprint: {e}"))?;
        let thumbprint_hex = thumbprint
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<String>();
        let thumbprint_ok = ALLOWED_HOST_SIGNER_SHA1
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&thumbprint_hex));
        let cert_der = unsafe {
            std::slice::from_raw_parts((*cert).pbCertEncoded, (*cert).cbCertEncoded as usize)
        };
        let azure_eku_ok = der_has_eku_oid(cert_der, ALLOWED_AZURE_PROFILE_EKU_OID)
            && der_contains_ascii(cert_der, ALLOWED_AZURE_SUBJECT_NEEDLE);
        if !thumbprint_ok && !azure_eku_ok {
            return Err(format!(
                "LATTICE_HOST_SIGNER_UNTRUSTED: {thumbprint_hex} is not an allowed NAI Lattice signer for {}",
                path.display()
            ));
        }
        Ok(())
    })();

    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action,
            &mut data as *mut _ as *mut _,
        );
    }

    result
}

fn encode_der_oid(oid: &str) -> Option<Vec<u8>> {
    let arcs: Vec<u64> = oid
        .split('.')
        .map(|s| s.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if arcs.len() < 2 {
        return None;
    }
    let mut body = vec![(arcs[0] * 40 + arcs[1]) as u8];
    for &arc in &arcs[2..] {
        let mut chunks = Vec::new();
        let mut v = arc;
        chunks.push((v & 0x7f) as u8);
        v >>= 7;
        while v > 0 {
            chunks.push(((v & 0x7f) as u8) | 0x80);
            v >>= 7;
        }
        for b in chunks.into_iter().rev() {
            body.push(b);
        }
    }
    let mut out = vec![0x06u8, body.len() as u8];
    out.extend_from_slice(&body);
    Some(out)
}

fn der_has_eku_oid(cert_der: &[u8], expected_oid: &str) -> bool {
    const EKU_EXT_OID: [u8; 5] = [0x06, 0x03, 0x55, 0x1D, 0x25]; // id-ce-extKeyUsage (2.5.29.37)
    let Some(target) = encode_der_oid(expected_oid) else {
        return false;
    };
    cert_der
        .windows(EKU_EXT_OID.len())
        .any(|w| w == EKU_EXT_OID)
        && cert_der.windows(target.len()).any(|w| w == target.as_slice())
}

fn der_contains_ascii(cert_der: &[u8], needle: &str) -> bool {
    let bytes = needle.as_bytes();
    !bytes.is_empty() && cert_der.windows(bytes.len()).any(|w| w == bytes)
}

fn safe_version_label(version: &str) -> bool {
    !version.trim().is_empty()
        && version.trim() == version
        && !version.contains(['\\', '/', ':'])
        && !version.contains("..")
}

// ── shared activation state ───────────────────────────────────────────────

/// Shared cross-product activation pointer. `source`/`git`/`installed_at` are
/// audit metadata consumed by other products and tooling, not by this file's
/// decision logic.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActiveRelease {
    version: String,
    sha256: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    git: String,
    #[serde(default)]
    installed_at_unix_ms: i64,
    #[serde(default)]
    remote_apps: Option<String>,
}

/// Transactional activation journal. It is written under the same manager
/// mutex as active.json; previous.json is captured before the active pointer is
/// promoted. A crash at any phase leaves either the old active release or an
/// explicit incomplete journal plus an exact rollback target.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActivationJournal {
    schema: u32,
    phase: String,
    candidate: ActiveRelease,
    previous: Option<ActiveRelease>,
    started_at_unix_ms: i64,
    updated_at_unix_ms: i64,
    /// "activate" (forward promotion) or "rollback" (operator downgrade).
    /// Older journals have no field and are forward activations.
    #[serde(default = "default_activation_kind")]
    kind: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    error: Option<String>,
}

fn default_activation_kind() -> String {
    "activate".into()
}

/// Operator-authored rollback ceiling. It is committed before the active
/// pointer moves and survives every supervisor restart. While `hold` is true,
/// the supervisor never installs a bundled release above `ceiling`; the exact
/// `ceiling_sha256` is verified before the hold is honoured.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActivationHold {
    schema: u32,
    hold: bool,
    ceiling: String,
    ceiling_sha256: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    created_at_unix_ms: i64,
    #[serde(default)]
    created_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EndpointManifest {
    #[serde(default)]
    pid: u32,
    #[serde(default)]
    canonical_pipe: Option<String>,
    #[serde(default)]
    control_http_port: Option<u16>,
    #[serde(default)]
    protocol: Option<EndpointProtocol>,
    #[serde(default)]
    instance_id: Option<String>,
    #[serde(default)]
    published_at_unix_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EndpointProtocol {
    #[serde(default)]
    min: u32,
    #[serde(default)]
    max: u32,
    #[serde(default)]
    selected: u32,
}

fn protocol_summary(protocol: Option<&EndpointProtocol>) -> String {
    protocol
        .map(|p| format!("selected={} min={} max={}", p.selected, p.min, p.max))
        .unwrap_or_else(|| "unknown".into())
}

fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

/// Explicit in-process override used only by the internal activation
/// qualification CLI (`--lattice-activation`). It is never derived from the
/// environment of the running shell, so a normal NAI OS process can never be
/// redirected away from `%LOCALAPPDATA%\NAI\Lattice`. All artifact identities
/// are still verified against the manifest/signature pins.
static QUALIFICATION_ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
static QUALIFICATION_BUNDLE: OnceLock<Option<PathBuf>> = OnceLock::new();

fn qualification_root() -> Option<&'static Path> {
    QUALIFICATION_ROOT
        .get()
        .and_then(|root| root.as_deref())
}

fn qualification_bundle() -> Option<&'static Path> {
    QUALIFICATION_BUNDLE
        .get()
        .and_then(|bundle| bundle.as_deref())
}

fn lattice_root() -> Option<PathBuf> {
    if let Some(root) = qualification_root() {
        return Some(root.to_path_buf());
    }
    local_app_data().map(|p| p.join("NAI").join("Lattice"))
}

fn runtime_root() -> Option<PathBuf> {
    lattice_root().map(|p| p.join("runtime"))
}

fn active_json() -> Option<PathBuf> {
    lattice_root().map(|p| p.join(ACTIVE_JSON))
}

fn previous_json() -> Option<PathBuf> {
    lattice_root().map(|p| p.join(PREVIOUS_JSON))
}

fn activation_journal() -> Option<PathBuf> {
    lattice_root().map(|p| p.join(ACTIVATION_JOURNAL))
}

fn activation_hold() -> Option<PathBuf> {
    lattice_root().map(|p| p.join(ACTIVATION_HOLD))
}

fn endpoint_json() -> Option<PathBuf> {
    lattice_root().map(|p| p.join("v1").join("endpoint.json"))
}

fn host_failure_json() -> Option<PathBuf> {
    lattice_root().map(|p| p.join("v1").join(HOST_FAILURE))
}

#[derive(Debug, Clone, Deserialize)]
struct HostFailure {
    #[serde(default)]
    version: String,
    #[serde(default)]
    at_unix_ms: u64,
    #[serde(default)]
    exit: String,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    window_secs: u64,
    #[serde(default)]
    last_error: String,
    #[serde(default)]
    stderr_tail: String,
}

/// Crash-loop evidence is only valid inside the boot session that produced it.
/// A reboot is new evidence (fresh memory/device state); the marker's 7-day
/// TTL must not keep the host down after a reboot. A repeat crash recreates the
/// marker inside the new boot and the normal attempt budget applies again.
fn marker_is_pre_boot(marker_unix_ms: u64, now_unix_ms: u64, boot_uptime_ms: u64) -> bool {
    // 60 s tolerance for wall-clock adjustment around logon.
    marker_unix_ms.saturating_add(60_000) < now_unix_ms.saturating_sub(boot_uptime_ms)
}

fn boot_uptime_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// Read a fresh repair marker that names `version`. A marker for another
/// version is ignored (the new artifact gets a real attempt).
fn host_failure_for(version: &str) -> Option<(PathBuf, HostFailure)> {
    let path = host_failure_json()?;
    let failure: HostFailure = read_json_file(&path)?;
    if failure.version != version {
        return None;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let uptime = boot_uptime_ms();
    if marker_is_pre_boot(failure.at_unix_ms, now, uptime) {
        log::warn!(
            "lattice host: clearing pre-boot failure marker for {version} (marker at {}, boot at {}); allowing one attempt in this boot",
            failure.at_unix_ms,
            now.saturating_sub(uptime)
        );
        let _ = std::fs::remove_file(&path);
        return None;
    }
    if now.saturating_sub(failure.at_unix_ms) > HOST_FAILURE_MAX_AGE_MS {
        return None;
    }
    Some((path, failure))
}

fn clear_host_failure() {
    if let Some(path) = host_failure_json() {
        let _ = std::fs::remove_file(path);
    }
}

fn legacy_host_exe() -> Option<PathBuf> {
    lattice_root().map(|p| p.join("v1").join(HOST_EXE))
}

fn installed_exe(version: &str) -> Option<PathBuf> {
    runtime_root().map(|p| p.join(version).join(HOST_EXE))
}

fn read_json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn read_active() -> Option<ActiveRelease> {
    active_json().and_then(|p| read_json_file(&p))
}

fn read_endpoint() -> Option<EndpointManifest> {
    endpoint_json().and_then(|p| read_json_file(&p))
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let leaf = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("lattice-json");
    let tmp = path.with_file_name(format!("{leaf}.tmp-{}", std::process::id()));
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("LATTICE_HOST_INSTALL_FAILED: serialize {leaf}: {e}"))?;
    std::fs::write(&tmp, bytes)
        .map_err(|e| format!("LATTICE_HOST_INSTALL_FAILED: write {}: {e}", tmp.display()))?;
    // Another product may be reading these files at this instant. Windows
    // reports a sharing violation instead of replacing; retry briefly rather
    // than reporting a false install failure.
    let mut last_error = None;
    for attempt in 0..5 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(error) => {
                last_error = Some(error);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(format!(
        "LATTICE_HOST_INSTALL_FAILED: activate {}: {}",
        path.display(),
        last_error
            .map(|error| error.to_string())
            .unwrap_or_else(|| "unknown rename error".into())
    ))
}

fn write_active(active: &ActiveRelease) -> Result<(), String> {
    let path = active_json()
        .ok_or_else(|| "LATTICE_HOST_INSTALL_FAILED: LOCALAPPDATA is not set".to_string())?;
    write_json_atomic(&path, active)
}

fn write_previous(active: &ActiveRelease) -> Result<(), String> {
    let path = previous_json()
        .ok_or_else(|| "LATTICE_HOST_INSTALL_FAILED: LOCALAPPDATA is not set".to_string())?;
    write_json_atomic(&path, active)
}

fn write_activation_journal(journal: &ActivationJournal) -> Result<(), String> {
    let path = activation_journal()
        .ok_or_else(|| "LATTICE_HOST_INSTALL_FAILED: LOCALAPPDATA is not set".to_string())?;
    write_json_atomic(&path, journal)
}

fn read_activation_journal() -> Option<ActivationJournal> {
    activation_journal().and_then(|p| read_json_file(&p))
}

fn read_hold() -> Option<ActivationHold> {
    activation_hold().and_then(|p| read_json_file(&p))
}

fn write_hold(hold: &ActivationHold) -> Result<(), String> {
    let path = activation_hold()
        .ok_or_else(|| "LATTICE_HOST_INSTALL_FAILED: LOCALAPPDATA is not set".to_string())?;
    write_json_atomic(&path, hold)
}

fn clear_hold() -> Result<(), String> {
    let Some(path) = activation_hold() else {
        return Err("LATTICE_HOST_INSTALL_FAILED: LOCALAPPDATA is not set".into());
    };
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "LATTICE_HOST_INSTALL_FAILED: remove {}: {error}",
            path.display()
        )),
    }
}

/// A transaction is complete only when the candidate's exact version is the
/// active pointer AND the published endpoint worker is alive from that runtime
/// directory. Interrupted activations keep their journal and previous.json for
/// explicit recovery/rollback.
fn mark_activation_complete_if_healthy() {
    let Some(mut journal) = read_activation_journal() else {
        return;
    };
    let complete_phase = if journal.kind == "rollback" {
        "rollback_complete"
    } else {
        "complete"
    };
    if journal.phase == complete_phase {
        return;
    }
    let Some(active) = read_active() else {
        return;
    };
    if journal.candidate.version != active.version {
        return;
    }
    let Some(endpoint) = read_endpoint() else {
        return;
    };
    if endpoint.pid == 0 || !host_pid_alive(endpoint.pid) {
        return;
    }
    let Some(image) = host_image(endpoint.pid) else {
        return;
    };
    if version_from_image_path(&image).as_deref() != Some(active.version.as_str()) {
        return;
    }
    journal.phase = complete_phase.into();
    journal.updated_at_unix_ms = now_unix_ms();
    journal.error = None;
    if let Err(error) = write_activation_journal(&journal) {
        log::warn!("lattice host: could not mark activation complete: {error}");
    }
}

struct InstalledRelease {
    version: String,
    valid: bool,
}

/// The active release from the shared `active.json`, independent of whether it
/// is this product's bundled version.
fn installed_state(bundle: &Bundle, cache: &mut HashCache) -> Option<InstalledRelease> {
    let active = read_active()?;
    if !safe_version_label(&active.version) {
        return None;
    }
    let exe = installed_exe(&active.version)?;
    // Our own bundle has the strongest expected hash (the manifest). A release
    // another product activated carries its installer's SHA-256 in active.json.
    let expected = if active.version == bundle.manifest.version {
        bundle.manifest.sha256.clone()
    } else {
        active.sha256.clone()
    };
    let valid = !expected.trim().is_empty() && artifact_ok(&exe, &expected, cache);
    Some(InstalledRelease {
        version: active.version,
        valid,
    })
}

/// Newest valid of (bundled, active). A valid newer active release wins;
/// otherwise this product's bundle is the desired floor.
///
/// An active rollback hold clamps the forward floor: a product that keeps
/// bundling a newer host cannot re-promote it past the operator's ceiling.
fn desired_version(
    bundle: &Bundle,
    installed: Option<&InstalledRelease>,
    hold: Option<&ActivationHold>,
) -> String {
    let newest = match installed {
        Some(release)
            if release.valid
                && version_cmp(&release.version, &bundle.manifest.version) != Ordering::Less =>
        {
            // Same-or-newer: keep the installed label (avoids a needless
            // reinstall when `1.2.3` and `v1.2.3` are semantically equal).
            release.version.clone()
        }
        _ => bundle.manifest.version.clone(),
    };
    if let Some(hold) = hold.filter(|hold| hold.hold) {
        if version_cmp(&newest, &hold.ceiling) == Ordering::Greater {
            return hold.ceiling.clone();
        }
    }
    newest
}

/// Semver-ish comparison for host release labels (`0.3.49`).
fn version_cmp(a: &str, b: &str) -> Ordering {
    fn split(version: &str) -> (&str, Option<&str>) {
        let version = version.trim();
        let version = version.strip_prefix('v').unwrap_or(version);
        match version.find(['-', '+']) {
            Some(index) => (&version[..index], Some(&version[index + 1..])),
            None => (version, None),
        }
    }

    let (a_core, a_pre) = split(a);
    let (b_core, b_pre) = split(b);
    let a_parts: Vec<&str> = a_core.split('.').collect();
    let b_parts: Vec<&str> = b_core.split('.').collect();
    for index in 0..a_parts.len().max(b_parts.len()) {
        let a_value = a_parts
            .get(index)
            .and_then(|part| part.parse::<u64>().ok())
            .unwrap_or(0);
        let b_value = b_parts
            .get(index)
            .and_then(|part| part.parse::<u64>().ok())
            .unwrap_or(0);
        match a_value.cmp(&b_value) {
            Ordering::Equal => {}
            ordering => return ordering,
        }
    }
    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a_pre), Some(b_pre)) => a_pre.cmp(b_pre),
    }
}

// ── snapshot ──────────────────────────────────────────────────────────────

struct Snapshot {
    worker_alive: bool,
    running: Option<String>,
    monitor_pid: Option<u32>,
    protocol: Option<EndpointProtocol>,
    protocol_ok: bool,
}

fn snapshot(bundle: &Bundle) -> Snapshot {
    let endpoint = read_endpoint();
    let worker_pid = endpoint
        .as_ref()
        .map(|ep| ep.pid)
        .filter(|pid| *pid != 0 && host_pid_alive(*pid));
    let running = worker_pid
        .and_then(host_image)
        .and_then(|image| version_from_image_path(&image));
    let monitor_pid = find_monitor(worker_pid);
    let protocol = endpoint.as_ref().and_then(|ep| ep.protocol.clone());
    let protocol_ok = protocol
        .as_ref()
        .map(|p| {
            p.selected >= bundle.manifest.protocol_min && p.selected <= bundle.manifest.protocol_max
        })
        .unwrap_or(true);
    Snapshot {
        worker_alive: worker_pid.is_some(),
        running,
        monitor_pid,
        protocol,
        protocol_ok,
    }
}

// ── install / launch / stop ───────────────────────────────────────────────

/// Activate this product's bundled release in the shared runtime root. Only
/// called when the desired version is the bundled one.
fn install_bundled(
    bundle: &Bundle,
    cache: &mut HashCache,
    pause: &PauseHook,
) -> Result<(), String> {
    let version = bundle.manifest.version.as_str();
    let exe = installed_exe(version)
        .ok_or_else(|| "LOCALAPPDATA is not set; cannot resolve the runtime root".to_string())?;
    let active = read_active();

    // A rollback hold is a durable operator decision. Never promote a product
    // bundle above it, even when this product is newer than every other one.
    if let Some(hold) = read_hold().filter(|hold| hold.hold) {
        if version_cmp(version, &hold.ceiling) == Ordering::Greater {
            return Err(format!(
                "LATTICE_HOST_ROLLBACK_HOLD: refusing to promote {version} above held ceiling {} ({})",
                hold.ceiling, hold.reason
            ));
        }
    }

    if active.as_ref().is_some_and(|a| a.version == version)
        && artifact_ok(&exe, &bundle.manifest.sha256, cache)
    {
        return Ok(());
    }

    // Never downgrade a newer valid shared activation. A newer *invalid*
    // activation is broken shared state and may be recovered by our bundle.
    if let Some(active) = &active {
        if version_cmp(&active.version, version) == Ordering::Greater {
            let newer_valid = installed_state(bundle, cache)
                .is_some_and(|release| release.version == active.version && release.valid);
            if newer_valid {
                log::info!(
                    "lattice host: another product activated newer valid release {}; skipping bundled install of {version}",
                    active.version
                );
                return Ok(());
            }
            log::warn!(
                "lattice host: newer release {} failed verification; recovering by activating bundled {version}",
                active.version
            );
        }
    }

    let dir = exe
        .parent()
        .ok_or_else(|| "LATTICE_HOST_INSTALL_FAILED: runtime path has no parent".to_string())?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("LATTICE_HOST_INSTALL_FAILED: create {}: {e}", dir.display()))?;

    let started_at = now_unix_ms();
    let candidate_release = ActiveRelease {
        version: version.to_string(),
        sha256: bundle.manifest.sha256.to_lowercase(),
        source: bundle.manifest.source.clone(),
        git: bundle.manifest.git.clone(),
        installed_at_unix_ms: started_at,
        remote_apps: bundle.manifest.remote_apps.clone(),
    };
    write_activation_journal(&ActivationJournal {
        schema: ACTIVATION_SCHEMA,
        phase: "staging".into(),
        candidate: candidate_release.clone(),
        previous: active.clone(),
        started_at_unix_ms: started_at,
        updated_at_unix_ms: started_at,
        kind: "activate".into(),
        reason: String::new(),
        error: None,
    })?;
    pause.at("staging")?;

    let tmp = exe.with_file_name(format!("{HOST_EXE}.tmp-{}", std::process::id()));
    std::fs::copy(&bundle.exe, &tmp).map_err(|e| {
        format!(
            "LATTICE_HOST_INSTALL_FAILED: copy {} -> {}: {e}",
            bundle.exe.display(),
            tmp.display()
        )
    })?;
    let copied = sha256_file(&tmp)?;
    if !copied.eq_ignore_ascii_case(&bundle.manifest.sha256) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "LATTICE_HOST_INSTALL_FAILED: copied artifact SHA-256 mismatch ({})",
            truncate(&copied, 12)
        ));
    }
    std::fs::rename(&tmp, &exe).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!(
            "LATTICE_HOST_INSTALL_LOCKED: replace {}: {e}",
            exe.display()
        )
    })?;

    // Re-read immediately before activating: another product may have installed
    // a newer valid release while we copied.
    if let Some(now) = read_active() {
        if version_cmp(&now.version, version) == Ordering::Greater {
            let newer_valid = installed_state(bundle, cache)
                .is_some_and(|release| release.version == now.version && release.valid);
            if newer_valid {
                log::info!(
                    "lattice host: another product activated newer valid release {} during install; keeping it",
                    now.version
                );
                return Ok(());
            }
        }
    }

    // Capture the ACTUAL current release before promotion, not a historical
    // previous.json. This is the exact rollback target for the transaction.
    let previous = read_active();
    if let Some(previous) = &previous {
        if version_cmp(&previous.version, version) != Ordering::Equal {
            write_previous(previous)?;
        }
    }

    // Install the manifest alongside the binary so rollback/audit has the exact
    // candidate policy and identity, not only the exe hash.
    let manifest_src = bundle.dir.join(HOST_MANIFEST);
    if manifest_src.is_file() {
        let manifest_dst = dir.join(HOST_MANIFEST);
        let manifest_tmp = manifest_dst.with_file_name(format!(
            "{HOST_MANIFEST}.tmp-{}",
            std::process::id()
        ));
        std::fs::copy(&manifest_src, &manifest_tmp).map_err(|e| {
            format!(
                "LATTICE_HOST_INSTALL_FAILED: copy manifest {} -> {}: {e}",
                manifest_src.display(),
                manifest_tmp.display()
            )
        })?;
        std::fs::rename(&manifest_tmp, &manifest_dst).map_err(|e| {
            let _ = std::fs::remove_file(&manifest_tmp);
            format!(
                "LATTICE_HOST_INSTALL_LOCKED: replace manifest {}: {e}",
                manifest_dst.display()
            )
        })?;
    }

    write_activation_journal(&ActivationJournal {
        schema: ACTIVATION_SCHEMA,
        phase: "rollback_captured".into(),
        candidate: candidate_release.clone(),
        previous: previous.clone(),
        started_at_unix_ms: started_at,
        updated_at_unix_ms: now_unix_ms(),
        kind: "activate".into(),
        reason: String::new(),
        error: None,
    })?;
    pause.at("rollback_captured")?;

    write_active(&candidate_release)?;
    write_activation_journal(&ActivationJournal {
        schema: ACTIVATION_SCHEMA,
        phase: "active_promoted".into(),
        candidate: candidate_release.clone(),
        previous: previous.clone(),
        started_at_unix_ms: started_at,
        updated_at_unix_ms: now_unix_ms(),
        kind: "activate".into(),
        reason: String::new(),
        error: None,
    })?;
    pause.at("active_promoted")?;
    write_activation_journal(&ActivationJournal {
        schema: ACTIVATION_SCHEMA,
        phase: "active_written".into(),
        candidate: candidate_release.clone(),
        previous,
        started_at_unix_ms: started_at,
        updated_at_unix_ms: now_unix_ms(),
        kind: "activate".into(),
        reason: String::new(),
        error: None,
    })?;
    pause.at("active_written")?;

    log::info!(
        "lattice host: installed release {version} -> {} sha256={}",
        exe.display(),
        truncate(&bundle.manifest.sha256, 12)
    );
    Ok(())
}

// ── rollback transaction / recovery ──────────────────────────────────────

/// Qualification-only pause hook. It lets the internal activation CLI freeze a
/// transaction at a named durable phase so a harness can kill the process and
/// prove crash recovery. A normal supervisor turn always uses `none()`.
struct PauseHook {
    phase: Option<String>,
    duration: Duration,
}

impl PauseHook {
    fn none() -> Self {
        Self {
            phase: None,
            duration: Duration::ZERO,
        }
    }

    fn new(phase: Option<String>, seconds: u64) -> Self {
        Self {
            phase,
            duration: Duration::from_secs(seconds),
        }
    }

    fn at(&self, phase: &str) -> Result<(), String> {
        if self.phase.as_deref() == Some(phase) {
            log::warn!(
                "lattice host: qualification pause at phase {phase} for {}s",
                self.duration.as_secs()
            );
            std::thread::sleep(self.duration);
        }
        Ok(())
    }
}

fn installed_manifest(version: &str) -> Option<HostManifest> {
    let exe = installed_exe(version)?;
    let dir = exe.parent()?;
    read_json_file(&dir.join(HOST_MANIFEST))
}

/// Verify the exact rollback runtime before any pointer moves. The identity is
/// the pinned SHA-256 from the activation authorization, never a value read
/// from the candidate's own manifest.
fn verify_rollback_target(version: &str, expected_sha256: &str) -> Result<PathBuf, String> {
    if !safe_version_label(version) {
        return Err(format!("unsafe rollback version label {version:?}"));
    }
    let exe = installed_exe(version)
        .ok_or_else(|| "LOCALAPPDATA is not set".to_string())?;
    if !exe.is_file() {
        return Err(format!("rollback runtime is not installed at {}", exe.display()));
    }
    let mut cache = HashCache::default();
    if !artifact_ok(&exe, expected_sha256, &mut cache) {
        return Err(format!(
            "{} does not match the pinned rollback SHA-256 {expected_sha256}",
            exe.display()
        ));
    }
    if !cfg!(debug_assertions) {
        verify_authenticode(&exe)
            .map_err(|error| format!("rollback runtime signature rejected: {error}"))?;
    }
    Ok(exe)
}

fn wait_for_worker_exact(version: &str, timeout: Duration) -> Result<(), String> {
    let started = Instant::now();
    loop {
        if let Some(endpoint) = read_endpoint() {
            if endpoint.pid != 0 && host_pid_alive(endpoint.pid) {
                let actual = host_image(endpoint.pid)
                    .and_then(|image| version_from_image_path(&image));
                if actual.as_deref() == Some(version) {
                    return Ok(());
                }
            }
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "LATTICE_HOST_READY_TIMEOUT: worker {version} did not publish its endpoint within {}s",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn rollback_journal_phase(phase: &str) -> String {
    format!("rollback_{phase}")
}

/// Derived projection state (hotstore + analytical indexes) is not part of the
/// committed ledger contract. A newer runtime may write a format the older
/// runtime cannot open; a downgrade must quarantine it and rebuild from the
/// ledger instead of failing on an unreadable hotstore. The quarantine is kept
/// for forensics, never deleted.
fn quarantine_derived_projection(from_version: &str, to_version: &str) -> Result<(), String> {
    let Some(root) = lattice_root() else {
        return Ok(());
    };
    let runtime = root.join("v1");
    let sanitize = |value: &str| {
        value
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    let suffix = format!(
        "pre-rollback-{}-to-{}",
        sanitize(from_version),
        sanitize(to_version)
    );
    let entries = [
        ("hot", runtime.join("hot")),
        ("multi-dim-index.json", runtime.join("multi-dim-index.json")),
        ("read-model.json", runtime.join("read-model.json")),
    ];
    for (name, path) in entries {
        if !path.exists() {
            continue;
        }
        let mut target = runtime.join(format!("{name}.{suffix}"));
        if target.exists() {
            target = runtime.join(format!("{name}.{suffix}-{}", now_unix_ms()));
        }
        let mut last = String::new();
        let mut moved = false;
        for _ in 0..20 {
            match std::fs::rename(&path, &target) {
                Ok(()) => {
                    moved = true;
                    break;
                }
                Err(error) => {
                    last = error.to_string();
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        if !moved {
            return Err(format!(
                "LATTICE_ROLLBACK_QUARANTINE_FAILED: rename {} -> {}: {last}",
                path.display(),
                target.display()
            ));
        }
        log::warn!(
            "lattice host: quarantined derived projection {} -> {}",
            path.display(),
            target.display()
        );
    }
    Ok(())
}

/// Transaction-safe operator rollback, reusing the same manager mutex, atomic
/// pointer writes and journal as the forward activation. The hold is written
/// before the active pointer, so a crash at any boundary either leaves the old
/// runtime active or leaves an explicit, resumable rollback journal.
fn rollback_to_version(
    version: &str,
    expected_sha256: &str,
    reason: &str,
    pause: &PauseHook,
) -> Result<(), String> {
    verify_rollback_target(version, expected_sha256)?;
    let active = read_active();
    let current_hold = read_hold().filter(|hold| hold.hold);
    let previous_release = active.clone();
    let from_version = active
        .as_ref()
        .map(|release| release.version.clone())
        .unwrap_or_default();

    // Idempotent when the requested rollback is already in force.
    if let (Some(active), Some(hold)) = (active.as_ref(), current_hold.as_ref()) {
        if active.version == version
            && hold.ceiling == version
            && hold.ceiling_sha256.eq_ignore_ascii_case(expected_sha256)
        {
            let running = read_endpoint()
                .filter(|endpoint| endpoint.pid != 0 && host_pid_alive(endpoint.pid))
                .and_then(|endpoint| host_image(endpoint.pid))
                .and_then(|image| version_from_image_path(&image));
            if running.as_deref() != Some(version) {
                stop_host_tree()?;
                quarantine_derived_projection(&from_version, version)?;
                ensure_launched(version)?;
                wait_for_worker_exact(version, ROLLBACK_READY_TIMEOUT)?;
            }
            mark_activation_complete_if_healthy();
            return Ok(());
        }
    }

    let started_at = now_unix_ms();
    let manifest = installed_manifest(version);
    let candidate = ActiveRelease {
        version: version.to_string(),
        sha256: expected_sha256.to_lowercase(),
        source: manifest
            .as_ref()
            .map(|manifest| manifest.source.clone())
            .unwrap_or_else(|| "NAI-Lattice".into()),
        git: manifest
            .as_ref()
            .map(|manifest| manifest.git.clone())
            .unwrap_or_default(),
        installed_at_unix_ms: started_at,
        remote_apps: manifest.and_then(|manifest| manifest.remote_apps),
    };

    write_activation_journal(&ActivationJournal {
        schema: ACTIVATION_SCHEMA,
        phase: rollback_journal_phase("staging"),
        candidate: candidate.clone(),
        previous: previous_release.clone(),
        started_at_unix_ms: started_at,
        updated_at_unix_ms: started_at,
        kind: "rollback".into(),
        reason: reason.to_string(),
        error: None,
    })?;
    pause.at("rollback_staging")?;

    write_hold(&ActivationHold {
        schema: ACTIVATION_SCHEMA,
        hold: true,
        ceiling: version.to_string(),
        ceiling_sha256: expected_sha256.to_lowercase(),
        reason: reason.to_string(),
        created_at_unix_ms: started_at,
        created_by: "nai-os-lattice-supervisor".into(),
    })?;
    write_activation_journal(&ActivationJournal {
        schema: ACTIVATION_SCHEMA,
        phase: rollback_journal_phase("captured"),
        candidate: candidate.clone(),
        previous: previous_release.clone(),
        started_at_unix_ms: started_at,
        updated_at_unix_ms: now_unix_ms(),
        kind: "rollback".into(),
        reason: reason.to_string(),
        error: None,
    })?;
    pause.at("rollback_captured")?;

    // Stop the affected child (monitor before worker) while the manager lock
    // guarantees exclusive ownership of the shared activation pointer.
    stop_host_tree()?;

    // The newer runtime's hotstore/indexes are not part of the committed
    // ledger contract and may not be readable by the older runtime. Quarantine
    // them and let the rollback target rebuild from the ledger.
    quarantine_derived_projection(&from_version, version)?;

    write_active(&candidate)?;
    write_activation_journal(&ActivationJournal {
        schema: ACTIVATION_SCHEMA,
        phase: rollback_journal_phase("promoted"),
        candidate: candidate.clone(),
        previous: previous_release.clone(),
        started_at_unix_ms: started_at,
        updated_at_unix_ms: now_unix_ms(),
        kind: "rollback".into(),
        reason: reason.to_string(),
        error: None,
    })?;
    pause.at("rollback_promoted")?;
    write_activation_journal(&ActivationJournal {
        schema: ACTIVATION_SCHEMA,
        phase: rollback_journal_phase("active_written"),
        candidate: candidate.clone(),
        previous: previous_release.clone(),
        started_at_unix_ms: started_at,
        updated_at_unix_ms: now_unix_ms(),
        kind: "rollback".into(),
        reason: reason.to_string(),
        error: None,
    })?;
    pause.at("rollback_active_written")?;

    ensure_launched(version)?;
    wait_for_worker_exact(version, ROLLBACK_READY_TIMEOUT)?;
    mark_activation_complete_if_healthy();
    match read_activation_journal() {
        Some(journal) if journal.phase == "rollback_complete" => Ok(()),
        Some(journal) => Err(format!(
            "LATTICE_ROLLBACK_INCOMPLETE: journal stayed at {}",
            journal.phase
        )),
        None => Err("LATTICE_ROLLBACK_INCOMPLETE: journal disappeared".into()),
    }
}

/// Resolve an interrupted activation/rollback. Must be called under the
/// cross-product manager lock, before the normal newest-valid decision.
fn recover_transaction(_state: &mut SupervisorState) -> Result<Option<String>, String> {
    let journal = read_activation_journal();
    let hold = read_hold().filter(|hold| hold.hold);
    let active = read_active();

    let Some(mut journal) = journal else {
        // A hold without a journal is still a durable operator decision: the
        // process may have died after committing the hold. Converge to it.
        if let (Some(hold), Some(active)) = (hold.as_ref(), active.as_ref()) {
            if version_cmp(&active.version, &hold.ceiling) == Ordering::Greater {
                rollback_to_version(
                    &hold.ceiling,
                    &hold.ceiling_sha256,
                    &hold.reason,
                    &PauseHook::none(),
                )?;
                return Ok(Some(format!(
                    "converged operator rollback to {} (journal absent)",
                    hold.ceiling
                )));
            }
        }
        return Ok(None);
    };

    if journal.phase == "complete"
        || journal.phase == "rollback_complete"
        || journal.phase == "rollback_aborted"
    {
        return Ok(None);
    }

    if journal.kind != "rollback" {
        // Forward activation: reconcile owns promotion; only the journal phase
        // is reconciled once the candidate is healthy from its runtime dir.
        mark_activation_complete_if_healthy();
        return Ok(None);
    }

    let target = journal.candidate.clone();
    let from_version = journal
        .previous
        .as_ref()
        .map(|release| release.version.clone())
        .unwrap_or_default();
    let Some(hold) = hold else {
        journal.phase = "rollback_aborted".into();
        journal.error = Some("rollback hold is absent; refusing to downgrade".into());
        journal.updated_at_unix_ms = now_unix_ms();
        write_activation_journal(&journal)?;
        return Ok(Some("rollback aborted: hold absent".into()));
    };
    if hold.ceiling != target.version
        || !hold.ceiling_sha256.eq_ignore_ascii_case(&target.sha256)
    {
        journal.phase = "rollback_aborted".into();
        journal.error = Some("hold does not match journal candidate".into());
        journal.updated_at_unix_ms = now_unix_ms();
        write_activation_journal(&journal)?;
        return Ok(Some("rollback aborted: hold mismatch".into()));
    }

    if let Err(error) = verify_rollback_target(&target.version, &target.sha256) {
        if active
            .as_ref()
            .is_some_and(|active| active.version == target.version)
        {
            // The pointer already moved; never leave it ambiguous, but do not
            // pretend the runtime is usable.
            journal.error = Some(error.clone());
            journal.updated_at_unix_ms = now_unix_ms();
            write_activation_journal(&journal)?;
            return Err(format!("LATTICE_ROLLBACK_TARGET_INVALID: {error}"));
        }
        journal.phase = "rollback_aborted".into();
        journal.error = Some(error);
        journal.updated_at_unix_ms = now_unix_ms();
        write_activation_journal(&journal)?;
        return Ok(Some("rollback aborted: target invalid".into()));
    }

    if active.as_ref().map(|active| active.version.as_str()) != Some(target.version.as_str()) {
        stop_host_tree()?;
        quarantine_derived_projection(&from_version, &target.version)?;
        write_active(&target)?;
        journal.phase = rollback_journal_phase("active_written");
        journal.updated_at_unix_ms = now_unix_ms();
        write_activation_journal(&journal)?;
    }

    // Idempotent when the interrupted transaction already quarantined it.
    quarantine_derived_projection(&from_version, &target.version)?;
    ensure_launched(&target.version)?;
    wait_for_worker_exact(&target.version, ROLLBACK_READY_TIMEOUT)?;
    mark_activation_complete_if_healthy();
    Ok(Some(format!("resumed rollback to {}", target.version)))
}

// ── internal activation qualification interface ──────────────────────────

#[derive(Debug, Deserialize)]
struct QualificationRequest {
    #[serde(default)]
    schema: Option<String>,
    operation: String,
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    bundle: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    pause_after_phase: Option<String>,
    #[serde(default)]
    pause_seconds: Option<u64>,
    #[serde(default)]
    allow_production: Option<bool>,
    #[serde(default)]
    result_path: Option<String>,
}

/// Entry point for `NAI-OS.exe --lattice-activation <request.json>`. It is not
/// a second supervisor: it drives the same verified install/rollback/recovery
/// functions under the same cross-product manager mutex, with an explicit root
/// so qualification can run against copied production storage. The normal shell
/// never sets `QUALIFICATION_ROOT`, so it always uses `%LOCALAPPDATA%`.
pub(crate) fn run_qualification_request(
    request_path: &Path,
) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(request_path)
        .map_err(|error| format!("read {}: {error}", request_path.display()))?;
    let request: QualificationRequest = serde_json::from_str(&text)
        .map_err(|error| format!("parse {}: {error}", request_path.display()))?;

    let root = request
        .root
        .as_deref()
        .ok_or_else(|| "qualification request requires `root`".to_string())?;
    let root_path = PathBuf::from(root);
    if !root_path.is_absolute() {
        return Err("qualification `root` must be an absolute path".into());
    }
    let production_root = local_app_data().map(|p| p.join("NAI").join("Lattice"));
    if production_root.as_deref() == Some(root_path.as_path())
        && request.allow_production != Some(true)
    {
        return Err(
            "LATTICE_QUALIFICATION_PRODUCTION_REFUSED: root is the live production lattice \
             root; pass allowProduction=true to authorize it explicitly"
                .into(),
        );
    }
    if QUALIFICATION_ROOT.set(Some(root_path.clone())).is_err() {
        return Err("qualification root was already resolved in this process".into());
    }
    if let Some(bundle) = request.bundle.as_deref() {
        let bundle_path = PathBuf::from(bundle);
        if !bundle_path.is_absolute() {
            return Err("qualification `bundle` must be an absolute path".into());
        }
        if QUALIFICATION_BUNDLE.set(Some(bundle_path)).is_err() {
            return Err("qualification bundle was already resolved in this process".into());
        }
    }

    let pause = PauseHook::new(
        request.pause_after_phase.clone(),
        request.pause_seconds.unwrap_or(180),
    );
    let mut manager = ManagerLock::new();
    if !manager.acquire(MANAGER_WAIT_MS) {
        return Err("LATTICE_HOST_MANAGER_BUSY: could not acquire the shared manager lock".into());
    }
    let mut state = SupervisorState::default();

    let result: Result<serde_json::Value, String> = match request.operation.as_str() {
        "status" => Ok(serde_json::json!({ "operation": "status" })),
        "activate" => (|| {
            let bundle = resolve_bundle()?
                .ok_or_else(|| "LATTICE_HOST_BUNDLE_INCOMPLETE: no bundle found".to_string())?;
            verify_bundle(&bundle, &mut state.bundle_cache)?;
            if let Some(hold) = read_hold().filter(|hold| hold.hold) {
                if version_cmp(&bundle.manifest.version, &hold.ceiling) == Ordering::Greater {
                    return Err(format!(
                        "LATTICE_HOST_ROLLBACK_HOLD: bundle {} is above held ceiling {}",
                        bundle.manifest.version, hold.ceiling
                    ));
                }
            }
            install_bundled(&bundle, &mut state.installed_cache, &pause)?;
            ensure_launched(&bundle.manifest.version)?;
            wait_for_worker_exact(&bundle.manifest.version, READY_TIMEOUT)?;
            mark_activation_complete_if_healthy();
            Ok(serde_json::json!({ "operation": "activate" }))
        })(),
        "rollback" => (|| {
            let version = request
                .version
                .as_deref()
                .ok_or_else(|| "rollback requires `version`".to_string())?;
            let sha256 = request
                .sha256
                .as_deref()
                .ok_or_else(|| "rollback requires `sha256`".to_string())?;
            let reason = request
                .reason
                .as_deref()
                .unwrap_or("operator rollback");
            rollback_to_version(version, sha256, reason, &pause)?;
            Ok(serde_json::json!({ "operation": "rollback" }))
        })(),
        "recover" => (|| {
            let note = recover_transaction(&mut state)?;
            let outcome = match resolve_bundle()? {
                Some(_) => Some(reconcile(&mut state)?.describe()),
                None => None,
            };
            mark_activation_complete_if_healthy();
            Ok(serde_json::json!({
                "operation": "recover",
                "note": note,
                "outcome": outcome,
            }))
        })(),
        "release-hold" => (|| {
            clear_hold()?;
            let outcome = match resolve_bundle()? {
                Some(_) => Some(reconcile(&mut state)?.describe()),
                None => None,
            };
            mark_activation_complete_if_healthy();
            Ok(serde_json::json!({
                "operation": "release-hold",
                "outcome": outcome,
            }))
        })(),
        other => Err(format!("unsupported qualification operation {other:?}")),
    };

    let mut report = match &result {
        Ok(value) => {
            let mut report = status_report();
            if let (Some(report), Some(value)) = (report.as_object_mut(), value.as_object()) {
                for (key, value) in value {
                    report.insert(key.clone(), value.clone());
                }
            }
            report
        }
        Err(error) => serde_json::json!({
            "schema": "nai.lattice.activation-report.v1",
            "ok": false,
            "operation": request.operation,
            "root": root,
            "error": error,
            "at_unix_ms": now_unix_ms(),
        }),
    };
    if let Some(object) = report.as_object_mut() {
        object.insert("ok".into(), serde_json::Value::Bool(result.is_ok()));
        object.insert("root".into(), serde_json::Value::String(root.to_string()));
        if let Some(schema) = &request.schema {
            object
                .entry("requestSchema".to_string())
                .or_insert_with(|| serde_json::Value::String(schema.clone()));
        }
    }
    manager.release();

    if let Some(path) = request.result_path.as_deref() {
        let path = PathBuf::from(path);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let bytes = serde_json::to_vec_pretty(&report)
            .map_err(|error| format!("serialize report: {error}"))?;
        std::fs::write(&path, bytes)
            .map_err(|error| format!("write {}: {error}", path.display()))?;
    }

    result.map(|_| report)
}

fn status_report() -> serde_json::Value {
    let active = read_active();
    let hold = read_hold();
    let journal = read_activation_journal();
    let endpoint = read_endpoint();
    let running = endpoint
        .as_ref()
        .filter(|endpoint| endpoint.pid != 0 && host_pid_alive(endpoint.pid))
        .and_then(|endpoint| host_image(endpoint.pid))
        .and_then(|image| version_from_image_path(&image));
    let running_pid = endpoint
        .as_ref()
        .filter(|endpoint| endpoint.pid != 0 && host_pid_alive(endpoint.pid))
        .map(|endpoint| endpoint.pid);
    serde_json::json!({
        "schema": "nai.lattice.activation-report.v1",
        "at_unix_ms": now_unix_ms(),
        "active": active,
        "hold": hold,
        "journal": journal,
        "endpoint": endpoint,
        "runningVersion": running,
        "runningPid": running_pid,
    })
}

/// Launch a specific installed release by spawning it directly. The host's own
/// per-user singleton arbitrates if another copy is already running.
fn ensure_launched(version: &str) -> Result<(), String> {
    let exe = installed_exe(version)
        .ok_or_else(|| "LOCALAPPDATA is not set; cannot resolve the installed host".to_string())?;
    if !exe.is_file() {
        return Err(format!(
            "LATTICE_HOST_LAUNCH_FAILED: installed host missing at {}",
            exe.display()
        ));
    }
    if !cfg!(debug_assertions) {
        verify_authenticode(&exe).map_err(|e| format!("LATTICE_HOST_LAUNCH_BLOCKED: {e}"))?;
    }
    let policy = read_active()
        .filter(|active| active.version == version)
        .and_then(|active| active.remote_apps);
    let env: Vec<(&str, &str)> = remote_apps_env_value(policy.as_deref())
        .map(|value| vec![("NAI_LATTICE_REMOTE_APPS", value)])
        .unwrap_or_default();
    let pid = spawn_detached(&exe, &[], &env)?;
    log::info!(
        "lattice host: spawned shared host {} (pid {pid})",
        exe.display()
    );
    Ok(())
}

pub(crate) fn wait_until_ready(timeout: Duration) -> Result<(), String> {
    wait_for_worker(None, timeout)
}

fn wait_for_worker(version: Option<&str>, timeout: Duration) -> Result<(), String> {
    let started = Instant::now();
    loop {
        if let Some(ep) = read_endpoint() {
            if ep.pid != 0 && host_pid_alive(ep.pid) {
                let image = host_image(ep.pid);
                let version_match = match (version, image.as_deref()) {
                    (None, _) => true,
                    // Another product may have won the launch race with a newer
                    // release. Newest-wins: accept anything at least as new as
                    // the release we asked for instead of timing out.
                    (Some(expected), Some(path)) => version_from_image_path(path)
                        .map(|actual| version_cmp(&actual, expected) != Ordering::Less)
                        .unwrap_or(false),
                    (Some(_), None) => false,
                };
                if version_match {
                    log::debug!(
                        "lattice host: worker pid {} ready (pipe={:?}, control_port={:?}, instance={:?}, published_at={})",
                        ep.pid,
                        ep.canonical_pipe,
                        ep.control_http_port,
                        ep.instance_id,
                        ep.published_at_unix_ms
                    );
                    return Ok(());
                }
            }
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "LATTICE_HOST_READY_TIMEOUT: worker did not become ready within {}s",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Reap host trees from older runtime generations once a healthy generation is
/// serving. The shared singleton means only one generation should run; an old
/// monitor/worker left behind by a crash, a manual start, or an upgrade must not
/// keep a second ledger open indefinitely. Only *strictly older* versions under
/// our runtime root are selected, so a newer host that is still starting can
/// never be reaped by an older endpoint. Monitors are stopped before their
/// workers so a Job Object cannot respawn the tree mid-cleanup.
fn reap_stale_generations(active_version: &str) -> usize {
    let Some(root) = runtime_root() else {
        return 0;
    };
    let processes = host_processes();
    if processes.is_empty() {
        return 0;
    }
    let endpoint = read_endpoint()
        .map(|endpoint| endpoint.pid)
        .filter(|pid| *pid != 0 && host_pid_alive(*pid));
    let monitor = endpoint.and_then(|pid| find_monitor(Some(pid)));
    let stale = stale_generation_pids(&processes, &root, active_version, endpoint, monitor);
    let mut reaped = 0;
    for pid in stale {
        if !host_pid_alive(pid) {
            continue;
        }
        match terminate_verified(pid) {
            Ok(()) => {
                reaped += 1;
                log::warn!(
                    "lattice host: reaped stale host generation pid {pid} (active {active_version})"
                );
            }
            Err(error) => log::warn!(
                "lattice host: failed to reap stale host pid {pid} (active {active_version}): {error}"
            ),
        }
    }
    reaped
}

fn stale_generation_pids(
    processes: &[HostProcess],
    root: &Path,
    active_version: &str,
    endpoint_pid: Option<u32>,
    monitor_pid: Option<u32>,
) -> Vec<u32> {
    let host_pids: std::collections::HashSet<u32> = processes.iter().map(|p| p.pid).collect();
    let mut stale: Vec<&HostProcess> = processes
        .iter()
        .filter(|p| Some(p.pid) != endpoint_pid && Some(p.pid) != monitor_pid)
        .filter(|p| image_under_root(&p.image, root))
        .filter(|p| {
            version_from_image_path(&p.image)
                .is_some_and(|version| version_cmp(&version, active_version) == Ordering::Less)
        })
        .collect();
    // false (a monitor whose parent is not itself a host) sorts first.
    stale.sort_by_key(|p| host_pids.contains(&p.parent));
    stale.into_iter().map(|p| p.pid).collect()
}

fn stop_host_tree() -> Result<(), String> {
    let endpoint = read_endpoint();
    let worker = endpoint
        .as_ref()
        .map(|ep| ep.pid)
        .filter(|pid| *pid != 0 && host_pid_alive(*pid));
    let monitor = find_monitor(worker);

    // Stop the monitor first: it would otherwise respawn the worker immediately.
    // The monitor's Job Object may already have killed the worker, so re-check.
    if let Some(monitor) = monitor {
        if host_pid_alive(monitor) {
            log::warn!("lattice host: stopping monitor pid {monitor}");
            terminate_verified(monitor)?;
        }
    }
    if let Some(worker) = worker {
        if host_pid_alive(worker) {
            log::warn!("lattice host: stopping worker pid {worker}");
            terminate_verified(worker)?;
        } else {
            log::info!("lattice host: worker pid {worker} already exited");
        }
    }
    Ok(())
}

// ── legacy / dev fallback ────────────────────────────────────────────────

fn legacy_reconcile() -> Result<Outcome, String> {
    let Some(legacy) = legacy_host_exe() else {
        return Ok(Outcome::Degraded(
            "LOCALAPPDATA is not set and no bundled host manifest exists".into(),
        ));
    };
    if let Some(ep) = read_endpoint() {
        if ep.pid != 0 && host_pid_alive(ep.pid) {
            return Ok(Outcome::Healthy);
        }
    }
    if !legacy.is_file() {
        return Ok(Outcome::Degraded(
            "no bundled host manifest and no legacy host binary; fabric observability is unavailable".into(),
        ));
    }
    // A monitor may be alive while its worker is still starting/crash-looping;
    // do not spawn a second monitor that would fight the per-user singleton.
    if find_monitor(None).is_some() {
        wait_for_worker(None, READY_TIMEOUT)?;
        return Ok(Outcome::Launched);
    }
    log::warn!(
        "lattice host: bundled manifest missing; starting the legacy host at {} (no version management)",
        legacy.display()
    );
    if !cfg!(debug_assertions) {
        verify_authenticode(&legacy)
            .map_err(|e| format!("LATTICE_HOST_LAUNCH_BLOCKED: {e}"))?;
    }
    spawn_detached(&legacy, &[], &[])?;
    wait_for_worker(None, READY_TIMEOUT)?;
    Ok(Outcome::Launched)
}

fn spawn_detached(exe: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<u32, String> {
    use std::os::windows::process::CommandExt as _;

    let mut cmd = Command::new(exe);
    cmd.args(args)
        .envs(env.iter().copied())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map(|child| child.id())
        .map_err(|e| format!("LATTICE_HOST_LAUNCH_FAILED: spawn {}: {e}", exe.display()))
}

// ── Windows process helpers ──────────────────────────────────────────────

fn open_process(
    pid: u32,
    access: windows::Win32::System::Threading::PROCESS_ACCESS_RIGHTS,
) -> Option<HANDLE> {
    unsafe { OpenProcess(access, false, pid) }.ok()
}

fn host_pid_alive(pid: u32) -> bool {
    use windows::Win32::System::Threading::{
        PROCESS_QUERY_LIMITED_INFORMATION as QUERY, PROCESS_SYNCHRONIZE as SYNC,
    };
    let Some(handle) = open_process(pid, QUERY | SYNC) else {
        return false;
    };
    let alive = unsafe { WaitForSingleObject(handle, 0) } == WAIT_TIMEOUT;
    let is_host = query_image(&handle)
        .map(|p| leaf_is_host(&p))
        .unwrap_or(false);
    let _ = unsafe { CloseHandle(handle) };
    alive && is_host
}

fn host_image(pid: u32) -> Option<String> {
    let handle = open_process(
        pid,
        windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION,
    )?;
    let image = query_image(&handle);
    let _ = unsafe { CloseHandle(handle) };
    image
}

fn query_image(handle: &HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 32768];
    let mut size = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            *handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
    }
    .ok()?;
    let end = (size as usize).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]).trim().to_string())
}

fn terminate_verified(pid: u32) -> Result<(), String> {
    use windows::Win32::System::Threading::{
        PROCESS_QUERY_LIMITED_INFORMATION as QUERY, PROCESS_SYNCHRONIZE as SYNC,
        PROCESS_TERMINATE as TERM,
    };
    let Some(handle) = open_process(pid, TERM | QUERY | SYNC) else {
        // The process may have already exited between our liveness probe and
        // this call. Treat a PID that is no longer a running host as success.
        if host_processes().iter().any(|p| p.pid == pid) {
            return Err(format!("LATTICE_HOST_STOP_FAILED: cannot open pid {pid}"));
        }
        return Ok(());
    };

    let image = query_image(&handle);
    if image.as_deref().map(leaf_is_host) != Some(true) {
        let _ = unsafe { CloseHandle(handle) };
        // A process can exit between the liveness probe and this query (the
        // monitor Job Object or an activation swap). A gone process meets the
        // stop goal; only refuse a live, unverified image.
        if !host_pid_alive(pid) {
            return Ok(());
        }
        return Err(format!(
            "LATTICE_HOST_STOP_FAILED: refusing to terminate pid {pid} (image {:?} is not {HOST_EXE})",
            image
        ));
    }

    let terminate = unsafe { TerminateProcess(handle, 1) };
    let wait = unsafe { WaitForSingleObject(handle, TERMINATE_WAIT_MS) };
    let _ = unsafe { CloseHandle(handle) };

    if let Err(error) = terminate {
        // A process can exit between the liveness probe and this call — the
        // monitor's Job Object kills the worker as soon as the monitor dies,
        // and an activation swap does the same. Windows reports
        // ERROR_ACCESS_DENIED for an already-exited process. If it is gone (or
        // the wait signaled), the stop goal is met; never fail the transaction.
        if wait == WAIT_OBJECT_0 || !host_pid_alive(pid) {
            return Ok(());
        }
        return Err(format!(
            "LATTICE_HOST_STOP_FAILED: TerminateProcess({pid}): {error}"
        ));
    }
    if wait != WAIT_OBJECT_0 {
        return Err(format!(
            "LATTICE_HOST_STOP_FAILED: pid {pid} did not reach a terminated state within {}ms (wait={})",
            TERMINATE_WAIT_MS,
            wait.0
        ));
    }
    Ok(())
}

struct HostProcess {
    pid: u32,
    parent: u32,
    image: String,
}

fn host_processes() -> Vec<HostProcess> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        if snapshot.is_invalid() {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                if wide_to_string(&entry.szExeFile).eq_ignore_ascii_case(HOST_EXE) {
                    let pid = entry.th32ProcessID;
                    out.push(HostProcess {
                        pid,
                        parent: entry.th32ParentProcessID,
                        image: host_image(pid).unwrap_or_default(),
                    });
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    out
}

fn image_under_root(image: &str, root: &Path) -> bool {
    let image = image.replace('/', "\\").to_ascii_lowercase();
    let root = root.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    !root.is_empty() && image.starts_with(&root)
}

/// The monitor is the worker's parent. Resolving it from the worker's actual
/// parent keeps a QA/isolated instance from ever targeting the production
/// monitor when two independent host trees run side by side.
fn find_monitor(worker: Option<u32>) -> Option<u32> {
    let processes = host_processes();
    if processes.is_empty() {
        return None;
    }
    if let Some(worker) = worker {
        let parent = processes.iter().find(|p| p.pid == worker)?.parent;
        if parent != 0 && processes.iter().any(|p| p.pid == parent) {
            return Some(parent);
        }
        return None;
    }
    // No worker endpoint: only consider monitors whose image lives under OUR
    // lattice root. A failed isolated launch must never kill the production
    // monitor that happens to be another `nai-fabric-host.exe` process.
    let root = lattice_root();
    let host_pids: std::collections::HashSet<u32> = processes.iter().map(|p| p.pid).collect();
    processes
        .iter()
        .filter(|p| Some(p.pid) != worker)
        .filter(|p| {
            root.as_ref()
                .map(|root| image_under_root(&p.image, root))
                .unwrap_or(true)
        })
        .find(|p| !host_pids.contains(&p.parent))
        .map(|p| p.pid)
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn leaf_is_host(path: &str) -> bool {
    path.rsplit(['\\', '/'])
        .next()
        .map(|leaf| leaf.eq_ignore_ascii_case(HOST_EXE))
        .unwrap_or(false)
}

/// Version from our `runtime\<version>\` layout or the legacy external
/// `releases\<version>\` layout. `None` for unversioned `v1` staging.
fn version_from_image_path(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split(['\\', '/']).collect();
    // Search from the leaf so a user-profile segment literally named `runtime`
    // cannot be mistaken for the lattice layout directory.
    for (index, part) in parts.iter().enumerate().rev() {
        if part.eq_ignore_ascii_case("runtime") || part.eq_ignore_ascii_case("releases") {
            if let Some(version) = parts.get(index + 1) {
                if !version.is_empty() {
                    return Some((*version).to_string());
                }
            }
        }
    }
    None
}

// ── cross-product manager lock ────────────────────────────────────────────

/// Short-lived named mutex shared by every NAI product that ships this host.
/// It guards install/activation/launch decisions so two products cannot race
/// the shared `active.json` (which could downgrade a newer singleton). The lock
/// is released after each reconcile turn, not held for the process lifetime.
struct ManagerLock {
    handle: Option<HANDLE>,
    held: bool,
}

impl ManagerLock {
    fn new() -> Self {
        unsafe {
            let name = WindowsString::from_str(MANAGER_MUTEX);
            match CreateMutexW(None, false, name.as_pcwstr()) {
                Ok(handle) => Self {
                    handle: Some(handle),
                    held: false,
                },
                Err(err) => {
                    log::warn!(
                        "lattice host: cross-product manager mutex unavailable ({err:?}); continuing without coordination"
                    );
                    Self {
                        handle: None,
                        held: false,
                    }
                }
            }
        }
    }

    fn acquire(&mut self, timeout_ms: u32) -> bool {
        let Some(handle) = self.handle else {
            return true;
        };
        let result = unsafe { WaitForSingleObject(handle, timeout_ms) };
        if result == WAIT_OBJECT_0 || result == WAIT_ABANDONED {
            self.held = true;
            true
        } else {
            false
        }
    }

    fn release(&mut self) {
        if self.held {
            if let Some(handle) = self.handle {
                let _ = unsafe { ReleaseMutex(handle) };
            }
            self.held = false;
        }
    }
}

impl Drop for ManagerLock {
    fn drop(&mut self) {
        self.release();
        if let Some(handle) = self.handle {
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

/// The optional legacy release layout (`releases\current.json`) is not our
/// contract and we never write it, but a leftover pointer can make a monitor
/// resolve a different artifact. Surface it once instead of failing opaquely.
fn warn_legacy_layout() {
    let Some(root) = lattice_root() else {
        return;
    };
    let legacy_current = root.join("releases").join("current.json");
    if legacy_current.is_file() {
        log::warn!(
            "lattice host: optional legacy release layout detected at {}; this product's runtime manager owns the shared host and does not write that layout",
            legacy_current.display()
        );
    }
}

// ── hashing ──────────────────────────────────────────────────────────────

#[derive(Default)]
struct HashCache {
    entries: HashMap<PathBuf, (u64, u64, String)>,
}

fn file_stamp(path: &Path) -> Result<(u64, u64), String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("LATTICE_HOST_HASH_FAILED: {}: {e}", path.display()))?;
    // mtime 0 means the filesystem cannot prove freshness; callers must not
    // reuse a cached hash in that case.
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Ok((meta.len(), mtime))
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("LATTICE_HOST_HASH_FAILED: {}: {e}", path.display()))?;
    Ok(slu_utils::checksums::calculate_sha256(&bytes))
}

fn sha256_cached(path: &Path, cache: &mut HashCache) -> Result<String, String> {
    let (len, mtime) = file_stamp(path)?;
    if mtime != 0 {
        if let Some((cached_len, cached_mtime, hash)) = cache.entries.get(path) {
            if *cached_len == len && *cached_mtime == mtime {
                return Ok(hash.clone());
            }
        }
    }
    let hash = sha256_file(path)?;
    cache
        .entries
        .insert(path.to_path_buf(), (len, mtime, hash.clone()));
    Ok(hash)
}

fn artifact_ok(path: &Path, expected_sha256: &str, cache: &mut HashCache) -> bool {
    if !path.is_file() {
        return false;
    }
    let matches = |cache: &mut HashCache| match sha256_cached(path, cache) {
        Ok(actual) => actual.eq_ignore_ascii_case(expected_sha256),
        Err(_) => false,
    };
    if matches(cache) {
        return true;
    }
    // One retry: an AV/indexer can briefly deny a read. A single transient
    // failure must not be mistaken for a corrupt release and trigger a stop.
    std::thread::sleep(Duration::from_millis(250));
    matches(cache)
}

// ── misc ─────────────────────────────────────────────────────────────────

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_boot_failure_marker_is_not_authoritative() {
        let now = 1_000_000_000_000_u64;
        let uptime = 600_000_u64; // ten minutes into this boot
        let boot = now - uptime;
        // Outside the 60s logon clock-skew tolerance -> definitely pre-boot.
        assert!(marker_is_pre_boot(boot - 60_001, now, uptime));
        // Inside the 60s logon clock-skew tolerance -> stays authoritative.
        assert!(!marker_is_pre_boot(boot - 1, now, uptime));
        assert!(marker_is_pre_boot(
            now - 7 * 24 * 60 * 60 * 1000,
            now,
            uptime
        ));
        // A marker written after this boot began keeps its authority.
        assert!(!marker_is_pre_boot(boot + 120_000, now, uptime));
    }

    #[test]
    fn image_version_is_read_from_runtime_and_legacy_layouts() {
        assert_eq!(
            version_from_image_path(
                r"<home>\AppData\Local\NAI\Lattice\runtime\0.3.49\nai-fabric-host.exe"
            )
            .as_deref(),
            Some("0.3.49")
        );
        assert_eq!(
            version_from_image_path(
                "/home/me/.local/NAI/lattice/RELEASES/1.2.3/nai-fabric-host.exe"
            )
            .as_deref(),
            Some("1.2.3")
        );
    }

    #[test]
    fn legacy_path_has_no_release_version() {
        assert_eq!(
            version_from_image_path(
                r"<home>\AppData\Local\NAI\Lattice\v1\nai-fabric-host.exe"
            ),
            None
        );
    }

    #[test]
    fn leaf_matching_is_case_insensitive_and_exact() {
        assert!(leaf_is_host(r"C:\x\NAI-FABRIC-HOST.EXE"));
        assert!(!leaf_is_host(r"C:\x\nai-fabric-host.exe.bak"));
        assert!(!leaf_is_host(r"C:\x\other.exe"));
    }

    #[test]
    fn version_order_is_numeric_not_lexicographic() {
        use std::cmp::Ordering;
        assert_eq!(version_cmp("0.3.49", "0.3.50"), Ordering::Less);
        assert_eq!(version_cmp("0.4.0", "0.3.99"), Ordering::Greater);
        assert_eq!(version_cmp("1.0.0", "0.9.9"), Ordering::Greater);
        assert_eq!(version_cmp("v1.2.3", "1.2.3"), Ordering::Equal);
        assert_eq!(version_cmp("1.0.0-rc1", "1.0.0"), Ordering::Less);
        assert_eq!(version_cmp("0.3.49", "0.3.49"), Ordering::Equal);
    }

    #[test]
    fn version_labels_cannot_escape_the_runtime_root() {
        assert!(safe_version_label("0.3.49"));
        assert!(safe_version_label("v1.2.3"));
        assert!(!safe_version_label(""));
        assert!(!safe_version_label("../../evil"));
        assert!(!safe_version_label("a/b"));
        assert!(!safe_version_label("a\\b"));
        assert!(!safe_version_label(" 0.3.49"));
    }

    #[test]
    fn manifest_requires_a_version_and_hash() {
        let parsed: HostManifest = serde_json::from_str(
            r#"{"version":"1.2.3","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
        )
        .unwrap();
        assert_eq!(parsed.version, "1.2.3");
        assert_eq!(parsed.protocol_min, 1);
        assert_eq!(parsed.protocol_max, 1);
    }

    #[test]
    fn remote_apps_manifest_policy_matches_the_lattice_contract() {
        assert!(remote_apps_policy_is_valid("enabled"));
        assert!(remote_apps_policy_is_valid("disabled"));
        assert!(remote_apps_policy_is_valid("runtime-policy"));
        assert!(remote_apps_policy_is_valid("policy"));
        assert!(remote_apps_policy_is_valid("default"));
        assert!(!remote_apps_policy_is_valid("on"));

        assert_eq!(remote_apps_env_value(Some("enabled")), Some("1"));
        assert_eq!(remote_apps_env_value(Some("disabled")), Some("0"));
        assert_eq!(remote_apps_env_value(Some("runtime-policy")), None);
        assert_eq!(remote_apps_env_value(Some("default")), None);
        assert_eq!(remote_apps_env_value(Some("bogus")), Some("0"));
        assert_eq!(remote_apps_env_value(None), None);
    }

    #[test]
    fn manifest_parses_the_0_1_13_capability_fields() {
        let parsed: HostManifest = serde_json::from_str(
            r#"{"version":"0.1.13","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","remote_apps":"runtime-policy","capability_policy":"nai.lattice.capability-policy.v1","capability_default_profile":"restricted","capability_profiles":["standalone","nai-os"]}"#,
        )
        .unwrap();
        assert_eq!(parsed.remote_apps.as_deref(), Some("runtime-policy"));
        assert!(remote_apps_policy_is_valid(
            parsed.remote_apps.as_deref().unwrap_or_default()
        ));
    }

    #[test]
    fn stale_generation_reaping_targets_only_older_trees() {
        let root = Path::new(r"C:\Users\test\AppData\Local\NAI\Lattice\runtime");
        let host = |pid: u32, parent: u32, version: &str| HostProcess {
            pid,
            parent,
            image: root
                .join(version)
                .join(HOST_EXE)
                .to_string_lossy()
                .into_owned(),
        };
        let processes = vec![
            host(10, 1, "0.1.28"),
            host(11, 10, "0.1.28"),
            host(20, 1, "0.1.30"),
            host(21, 20, "0.1.30"),
            host(30, 1, "0.1.31"),
            host(31, 30, "0.1.31"),
            HostProcess {
                pid: 99,
                parent: 1,
                image: r"C:\Other\Lattice\runtime\0.1.20\nai-fabric-host.exe".into(),
            },
        ];
        assert_eq!(
            stale_generation_pids(&processes, root, "0.1.30", Some(21), Some(20)),
            vec![10, 11]
        );
    }

    #[test]
    fn encodes_azure_profile_eku_oid_and_matches_der() {
        let oid_bytes = encode_der_oid(ALLOWED_AZURE_PROFILE_EKU_OID).unwrap();
        // Build a synthetic blob containing id-ce-extKeyUsage (2.5.29.37), the profile OID, and Subject text
        let mut fake_cert = vec![0x30, 0x20, 0x06, 0x03, 0x55, 0x1D, 0x25];
        fake_cert.extend_from_slice(&oid_bytes);
        fake_cert.extend_from_slice(b"Borpas, s.r.o.");

        assert!(der_has_eku_oid(&fake_cert, ALLOWED_AZURE_PROFILE_EKU_OID));
        assert!(der_contains_ascii(&fake_cert, ALLOWED_AZURE_SUBJECT_NEEDLE));
        assert!(!der_has_eku_oid(&fake_cert, "1.3.6.1.4.1.311.97.999999"));
    }
}


