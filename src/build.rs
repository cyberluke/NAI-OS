use std::{
    collections::HashMap,
    fs::create_dir,
    path::{Path, PathBuf},
    time::SystemTime,
};

use slu_utils::{checksums::CheckSums, signature::sign_minisign};

fn main() {
    let _ = create_dir("gen");

    // `tauri_build::build()` emits its own `rerun-if-*` directives, which turns
    // off Cargo's default "rerun when anything in the package changes". Every
    // env var this script reads must therefore be declared explicitly, or a
    // warm `target/` replays the cached `rustc-cfg`/signing decisions while the
    // frontend build (`scripts/build/nai-features.ts`) re-evaluates the same env
    // and the two halves silently fall out of lockstep.
    for env_name in [
        "NAI_LOCAL_BUILD",
        "NAI_BUNDLE_DEMUCS",
        "NAI_BUNDLE_FILES",
        "TAURI_SIGNING_PRIVATE_KEY",
        "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
    ] {
        println!("cargo:rerun-if-env-changed={env_name}");
    }
    // Emit a cfg matching the local-build decision so the runtime integrity
    // check can skip verification in exact lockstep with how build.rs decided
    // to (not) sign SHA256SUMS. Without this, a release binary built with the
    // local unsigned path still tries to verify a placeholder signature and
    // logs a spurious "Integrity check failed: Missing signature" on every boot.
    // Declare the custom cfg so release builds (where it is legitimately not
    // emitted) do not warn "unexpected cfg condition name" on every compile.
    println!("cargo::rustc-check-cfg=cfg(nai_local_build)");
    if cfg!(debug_assertions) || std::env::var_os("NAI_LOCAL_BUILD").is_some() {
        println!("cargo:rustc-cfg=nai_local_build");
    }

    // ---- NAI build feature flags (single source of truth = env) -----------
    // Each gated feature defaults OFF. When the corresponding env var is set
    // to a truthy value the build emits the matching `cargo:rustc-cfg` symbol,
    // so the backend truly excludes the feature's code from the binary. The
    // same env vars are consumed by `scripts/build` (esbuild `define`) so the
    // frontend hides/tree-shakes the matching surfaces in lockstep.
    emit_nai_features();
    emit_files_certificate();

    // ---- semantic (schema) validation gate, independent of checksums ----
    // Parses every bundled widget / plugin resource with the very same
    // `seelen_core` types the runtime uses. A resource that cannot
    // deserialize into its runtime type fails the production build.
    let semantic = validate_resources_semantically();
    for line in &semantic {
        println!("cargo:warning={line}");
    }
    if semantic.iter().any(|l| l.starts_with("SEMANTIC-FAIL")) {
        panic!("semantic resource validation failed");
    }
    println!("cargo:warning=SEMANTIC-OK widgets+plugins parsed with runtime types");

    let target_dir = target_dir();
    let target_root = target_root();

    // The bundled `static/` tree is ~6.5 GB (demucs Python runtime, bundled
    // Files MSIX, LUSI); `CheckSums::add` reads the full content of every file
    // to SHA256 it. Re-reading 6.5 GB from a mechanical disk on EVERY build
    // dominates incremental build time. A metadata cache keyed on (size, mtime)
    // lets unchanged files reuse their stored hash without touching disk
    // contents, while any real content change is still detected and re-hashed.
    // The cache lives at the workspace `target/` root (shared across debug and
    // release) so a profile switch never re-reads the unchanged 6.5 GB tree.
    // Sideload packages (bundled Files) are code-signed and pinned by the
    // checksummed `files-app/manifest.json`; keep them out of SHA256SUMS in
    // lockstep with `utils/integrity/checksums.rs::is_sideload_package`.
    let bundle_demucs = env_on("NAI_BUNDLE_DEMUCS");
    let bundle_files = env_on("NAI_BUNDLE_FILES");
    let mut cache = ChecksumCache::load(&target_root.join("SHA256SUMS.cache.json"));
    let mut checksums = CheckSums::new();
    println!("cargo:rerun-if-changed=static");
    read_folder_recursive(PathBuf::from("static"), &mut |path| {
        if is_sideload_package(&path) {
            return;
        }
        if !bundle_demucs && is_under_static_subdir(&path, "demucs") {
            return;
        }
        if !bundle_files && is_under_static_subdir(&path, "files-app") {
            return;
        }
        let rel = std::path::Path::new(&path)
            .strip_prefix("static")
            .unwrap_or_else(|_| std::path::Path::new(&path));
        let hash = cache.add(&path, rel);
        checksums.add_hash(hash, path.clone());
    });

    let sums_path = target_dir.join("SHA256SUMS");
    checksums.write(&sums_path).unwrap();
    cache.prune(&["static".into()]);
    cache.save(&target_root.join("SHA256SUMS.cache.json"));

    if !cfg!(debug_assertions) && std::env::var_os("NAI_LOCAL_BUILD").is_none() {
        sign_sha256sums(&sums_path);
    } else {
        std::fs::write(
            sums_path.with_extension("sig"),
            "NOT SIGNED NEEDED FOR DEBUG",
        )
        .unwrap();
    }

    emit_provenance_env(&sums_path);
    write_provenance_file(&target_dir);

    // ---- release provenance gate (fails packaging on the old regression) ----
    if !cfg!(debug_assertions) && !cfg!(feature = "custom-protocol") {
        panic!(
            "FATAL: production runtime is using Tauri development asset mode. Expected custom-protocol."
        );
    }

    tauri_build::build();
}

/// The elevated service may trust only this build's bundled PUBLIC certificate.
/// Never let an IPC caller supply the certificate authority or its trust pin.
fn emit_files_certificate() {
    let root = Path::new("static/files-app");
    let manifest = root.join("manifest.json");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let bytes = (|| -> Option<Vec<u8>> {
        let metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).ok()?).ok()?;
        let name = Path::new(metadata["certificate"].as_str()?);
        if !matches!(
            name.extension().and_then(|ext| ext.to_str()),
            Some("cer" | "der")
        ) {
            return None;
        }
        if name.is_absolute()
            || !name
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        let path = root.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let canonical = path.canonicalize().ok()?;
        if !canonical.starts_with(root.canonicalize().ok()?)
            || std::fs::metadata(&canonical).ok()?.len() > 65536
        {
            return None;
        }
        std::fs::read(canonical)
            .ok()
            .filter(|bytes| !bytes.is_empty())
    })()
    .unwrap_or_default();
    let destination = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"))
        .join("files-certificate.der");
    std::fs::write(destination, &bytes).expect("write embedded Files certificate");
    let digest = if bytes.is_empty() {
        String::new()
    } else {
        slu_utils::checksums::calculate_sha256(&bytes)
    };
    println!("cargo:rustc-env=NAI_FILES_CERT_SHA256={digest}");
}

/// NAI build feature flags. Map env var -> rustc-cfg symbol. Env vars are the
/// single source of truth shared with the frontend build (`scripts/build`),
/// so a gated feature is excluded from the native code and hidden from / dead-
/// code-eliminated out of the UI bundles together.
fn emit_nai_features() {
    fn env_on(name: &str) -> bool {
        matches!(
            std::env::var(name).as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("on") | Ok("ON") | Ok("yes") | Ok("YES")
        )
    }
    // (flag_name, cfg_symbol)
    let flags: &[(&str, &str)] = &[
        ("NAI_FEATURE_CAST_EXPERIMENTAL", "nai_feature_cast_experimental"),
        ("NAI_FEATURE_V271", "nai_feature_v271"),
        ("NAI_FEATURE_INFRA", "nai_feature_infra"),
        ("NAI_FEATURE_ACTIVITIES", "nai_feature_activities"),
        // Telemetry is OFF by default. Set NAI_FEATURE_TELEMETRY=1 to compile the
        // `NaiUsage` sender in; even then it only sends when the user has opted in
        // via the privacy toggle (NaiPrefs.telemetry_opt_in).
        ("NAI_FEATURE_TELEMETRY", "nai_feature_telemetry"),
    ];
    for (env_name, cfg_name) in flags {
        // a flag toggled between builds must re-run this script, not replay
        // the cached cfg output (see the rerun-if-env-changed note in `main`)
        println!("cargo:rerun-if-env-changed={env_name}");
        println!("cargo::rustc-check-cfg=cfg({cfg_name})");
        let enabled = env_on(env_name);
        if enabled {
            println!("cargo::rustc-cfg={cfg_name}");
        }
        println!("cargo:warning=NAI build feature {cfg_name}={enabled}");
    }
}

/// Machine-readable provenance next to the artifacts, for the packaging gate.
/// Values are computed directly (same sources as `emit_provenance_env`) so the
/// file matches the `option_env!` constants baked into the binaries.
fn write_provenance_file(target_dir: &Path) {
    let git_sha = git_output(&["rev-parse", "HEAD"])
        .map(|raw| raw.trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    let build_timestamp = git_output(&["log", "-1", "--format=%cI"]).unwrap_or_default();
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".into());
    let ws_digest = workspace_digest();
    let build_id = read_build_id_file()
        .or_else(|| {
            (git_sha != "unknown").then(|| match &ws_digest {
                Some(d) => format!("{}-dirty.{}-{}", git_sha, d, build_timestamp.trim()),
                None => format!("{}-{}", git_sha, build_timestamp.trim()),
            })
        })
        .unwrap_or_else(|| "unknown".into());
    let static_hash = std::fs::read(target_dir.join("SHA256SUMS"))
        .ok()
        .map(|raw| slu_utils::checksums::calculate_sha256(&raw))
        .unwrap_or_else(|| "unknown".into());

    let features: Vec<String> = {
        let mut f: Vec<String> = if cfg!(feature = "custom-protocol") {
            vec!["custom-protocol".into()]
        } else {
            vec![]
        };
        fn env_on(name: &str) -> bool {
            matches!(
                std::env::var(name).as_deref(),
                Ok("1") | Ok("true") | Ok("TRUE") | Ok("on") | Ok("ON") | Ok("yes") | Ok("YES")
            )
        }
        for name in [
            ("cast-experimental", "NAI_FEATURE_CAST_EXPERIMENTAL"),
            ("v271", "NAI_FEATURE_V271"),
            ("infra", "NAI_FEATURE_INFRA"),
            ("activities", "NAI_FEATURE_ACTIVITIES"),
            ("telemetry", "NAI_FEATURE_TELEMETRY"),
        ] {
            if env_on(name.1) {
                f.push(format!("nai-{}", name.0));
            }
        }
        f
    };
    let files_bundled = env_on("NAI_BUNDLE_FILES");
    let demucs_bundled = env_on("NAI_BUNDLE_DEMUCS");
    let files_bundle: serde_json::Value = if files_bundled {
        std::fs::read("static/files-app/manifest.json")
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(serde_json::Value::Null)
    } else {
        serde_json::Value::Null
    };
    let provenance = serde_json::json!({
        "appVersion": std::env::var("CARGO_PKG_VERSION").unwrap_or_default(),
        "filesBundled": files_bundled,
        "demucsBundled": demucs_bundled,
        "filesVersion": files_bundle["version"],
        "filesPackageSha256": files_bundle["packageSha256"],
        "buildId": build_id,
        "artifactId": build_id,
        "gitSha": git_sha,
        "workspaceDirty": ws_digest.is_some(),
        "workspaceDigest": ws_digest.as_deref().unwrap_or("clean"),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "tauriMode": if cfg!(feature = "custom-protocol") { "custom-protocol" } else { "development" },
        "features": features,
        "frontendBundleHash": dist_bundle_hash().unwrap_or_else(|| "unknown".into()),
        "staticResourceHash": static_hash,
        "buildTimestamp": build_timestamp.trim(),
        "target": target,
    });
    std::fs::write(
        target_dir.join("provenance.json"),
        serde_json::to_vec_pretty(&provenance).unwrap(),
    )
    .unwrap();
}

/// Build-time provenance baked into the binary (`slu runtime provenance`).
fn emit_provenance_env(sums_path: &Path) {
    let git_sha = git_output(&["rev-parse", "HEAD"])
        .map(|raw| raw.trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    let dirty = git_output(&["status", "--porcelain"])
        .map(|s| if s.trim().is_empty() { "0" } else { "1" })
        .unwrap_or("1");
    let build_timestamp = git_output(&["log", "-1", "--format=%cI"]).unwrap_or_default();
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".into());

    let resource_hash = std::fs::read(sums_path)
        .ok()
        .map(|raw| slu_utils::checksums::calculate_sha256(&raw));
    // dist bundle hash: hash of the concatenated generated index files, when present
    let frontend_hash = dist_bundle_hash();

    // Canonical build identity, shared with the frontend via `_build-id.json`.
    // The wrapper build script writes it first; when building with bare cargo
    // we recompute the same deterministic value here (sha + commit timestamp).
    let ws_digest = workspace_digest();
    let build_id = read_build_id_file()
        .or_else(|| {
            (git_sha != "unknown").then(|| {
                // Dirty builds embed the workspace digest so two source-distinct
                // builds from the same commit never share an identity.
                match &ws_digest {
                    Some(d) => format!("{}-dirty.{}-{}", git_sha, d, build_timestamp.trim()),
                    None => format!("{}-{}", git_sha, build_timestamp.trim()),
                }
            })
        })
        .unwrap_or_else(|| "unknown".into());

    println!("cargo:rustc-env=SUL_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=SUL_GIT_DIRTY={dirty}");
    println!("cargo:rustc-env=SUL_BUILD_TIME={build_timestamp}");
    println!("cargo:rustc-env=SUL_TARGET={target}");
    println!("cargo:rustc-env=SUL_BUILD_ID={build_id}");
    println!(
        "cargo:rustc-env=SUL_WORKSPACE_DIGEST={}",
        ws_digest.as_deref().unwrap_or("clean")
    );
    println!(
        "cargo:rustc-env=SUL_CUSTOM_PROTOCOL={}",
        if cfg!(feature = "custom-protocol") {
            "enabled"
        } else {
            "disabled"
        }
    );
    println!(
        "cargo:rustc-env=SUL_STATIC_HASH={}",
        resource_hash.unwrap_or_else(|| "unknown".into())
    );
    println!(
        "cargo:rustc-env=SUL_FRONTEND_HASH={}",
        frontend_hash.unwrap_or_else(|| "unknown".into())
    );
}

fn read_build_id_file() -> Option<String> {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").ok()?);
    for candidate in [
        manifest.join("static").join("_build-id.json"),
        manifest.join("..").join("dist").join("_build-id.json"),
        manifest.join("..").join("_build-id.json"),
    ] {
        let Ok(raw) = std::fs::read(&candidate) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&raw) else {
            continue;
        };
        if let Some(id) = value.get("buildId").and_then(|v| v.as_str()) {
            return Some(id.to_string());
        }
    }
    None
}

fn dist_bundle_hash() -> Option<String> {
    // `dist` is produced by `npm run build:ui`; fold its file hashes.
    // Resolve relative to the package dir (`src`), not the shell CWD.
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").ok()?);
    for dist in [
        manifest.join("static").join("dist"),
        manifest.join("..").join("dist"),
    ] {
        if !dist.exists() {
            continue;
        }
        let target_root = target_root();
        // The dist tree (70k files) is re-read every build; memoize per-file
        // hashes keyed on (size, mtime) just like the static sweep so an
        // unchanged frontend bundle is folded from metadata, not re-read.
        let mut cache = ChecksumCache::load(&target_root.join("SHA256SUMS-dist.cache.json"));
        let mut sums = CheckSums::new();
        read_folder_recursive(dist.clone(), &mut |path| {
            let rel = std::path::Path::new(&path)
                .strip_prefix(&dist)
                .unwrap_or_else(|_| std::path::Path::new(&path));
            sums.add_hash(cache.add(&path, rel), path.clone());
        });
        cache.save(&target_root.join("SHA256SUMS-dist.cache.json"));
        let text = sums.to_plain_text();
        return Some(slu_utils::checksums::calculate_sha256(text.as_bytes()));
    }
    None
}

fn git_output(args: &[&str]) -> Option<String> {
    std::process::Command::new("git")
        .args(args)
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
}

/// Content digest of the dirty working tree, so two source-distinct builds from
/// the same commit never present as the same runtime artifact. Covers the actual
/// modified content (`git diff --binary HEAD`) plus untracked build inputs
/// (`git ls-files --others --exclude-standard`). Volatile output dirs (target,
/// dist, node_modules, logs) are excluded by git's own tracking/exclude rules.
/// Returns None for a clean tree.
fn workspace_digest() -> Option<String> {
    let dirty = git_output(&["status", "--porcelain"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if !dirty {
        return None;
    }
    let diff = git_output(&["diff", "--binary", "HEAD"]).unwrap_or_default();
    let untracked = git_output(&["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
    // hash the diff content plus the sorted untracked path list; the diff encodes
    // the modified file contents, the path list encodes which new files exist.
    let mut input = diff;
    input.push_str(&untracked);
    let digest = slu_utils::checksums::calculate_sha256(input.as_bytes());
    // short digest keeps the buildId readable while remaining collision-safe
    Some(digest.chars().take(16).collect())
}

fn target_dir() -> PathBuf {
    // OUT_DIR is nested under the profile root as
    //   <target>/[<triple>/]<release|debug>/build/<crate>[/<hash>]/out
    // The nesting depth changed when Cargo started hashing per-crate build
    // dirs, so hard-coding a fixed number of parents is brittle (see
    // rust-lang/cargo#5457 and the nightly-1.101 toolchain bump). Walk up
    // until we reach the profile directory named `release` or `debug`, which
    // is where the binaries and provenance artifacts live.
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let mut dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    while let Some(parent) = dir.parent() {
        if parent
            .file_name()
            .is_some_and(|n| n == std::ffi::OsStr::new(profile))
        {
            return parent.to_path_buf();
        }
        dir = parent.to_path_buf();
    }
    // Fallback: the last parent with no profile match (should not happen).
    dir
}

/// The workspace `target/` root (the parent of the active profile dir). The
/// SHA cache lives here so a debug -> release switch reuses the hash of the
/// unchanged 6.5 GB static tree instead of re-reading it per profile.
fn target_root() -> PathBuf {
    target_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(target_dir)
}

fn env_on(name: &str) -> bool {
    matches!(
        std::env::var(name).as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("on") | Ok("ON") | Ok("yes") | Ok("YES")
    )
}

fn is_under_static_subdir(path: &Path, subdir: &str) -> bool {
    let mut components = path.components();
    matches!(
        (components.next(), components.next()),
        (
            Some(std::path::Component::Normal(first)),
            Some(std::path::Component::Normal(second))
        ) if first == std::ffi::OsStr::new("static") && second == std::ffi::OsStr::new(subdir)
    )
}

fn is_sideload_package(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("msix") || e.eq_ignore_ascii_case("msixbundle"))
}

fn read_folder_recursive<F>(path: PathBuf, cb: &mut F)
where
    F: FnMut(PathBuf),
{
    // The static tree is live: caches (`.venv`, `__pycache__`, the LUSI box)
    // and UI staging dirs can be created/removed by another process while this
    // build script walks it. A directory that vanished between `is_dir()` and
    // `read_dir()` is simply no longer present at packaging time — skip it
    // instead of panicking the whole release (the old unwrap did exactly that
    // after a concurrent cleanup).
    let Ok(entries) = std::fs::read_dir(&path) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            read_folder_recursive(path, cb);
        } else {
            cb(path);
        }
    }
}

fn sign_sha256sums(path: &Path) {
    let key_base64 =
        std::env::var("TAURI_SIGNING_PRIVATE_KEY").expect("TAURI_SIGNING_PRIVATE_KEY missing");
    // Windows clears variables set to "", so treat missing as empty password.
    let password = std::env::var("TAURI_SIGNING_PRIVATE_KEY_PASSWORD").unwrap_or_default();

    let data = std::fs::read(path).expect("Failed to read SHA256SUMS file");
    let signature = sign_minisign(&data, &key_base64, password).expect("Failed to write signature");

    let sig_path = path.with_extension("sig");
    std::fs::write(&sig_path, signature).expect("Failed to write signature");
}

// ============================ semantic validation ============================

/// Parse every bundled widget/plugin resource with the runtime types
/// (`seelen_core::state::{Widget, Plugin}` via `SluResource::load_ext`,
/// which performs sanitize + validate). Returns one report line per file.
fn validate_resources_semantically() -> Vec<String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime for semantic validation");
    rt.block_on(async move {
        use seelen_core::{
            resource::SluResource,
            state::{Plugin, Widget},
        };

        let mut reports = Vec::new();
        let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let static_dir = manifest.join("static");

        // widgets: static/widgets/<id>/metadata.yml
        for entry in walk(std::fs::read_dir(static_dir.join("widgets")).ok()) {
            let report = match Widget::load_ext(&entry, true).await {
                Ok(w) => format!("SEMANTIC-OK widget {} ({})", w.id, entry.display()),
                Err(err) => format!(
                    "SEMANTIC-FAIL widget entry {} failed: {}",
                    entry.display(),
                    err
                ),
            };
            reports.push(report);
        }

        // plugins: static/plugins/<id>/metadata.yml plus flat *.yml files
        let plugins_dir = static_dir.join("plugins");
        for entry in walk(std::fs::read_dir(&plugins_dir).ok()) {
            if entry.is_dir() {
                let meta = entry.join("metadata.yml");
                let report = match Plugin::load_ext(&meta, true).await {
                    Ok(p) => format!("SEMANTIC-OK plugin {} ({})", p.id, meta.display()),
                    Err(err) => {
                        format!("SEMANTIC-FAIL plugin {} failed: {}", meta.display(), err)
                    }
                };
                reports.push(report);
            } else if matches!(
                entry.extension().and_then(|e| e.to_str()),
                Some("yml") | Some("yaml")
            ) {
                let report = match Plugin::load_ext(&entry, true).await {
                    Ok(p) => format!("SEMANTIC-OK plugin {} ({})", p.id, entry.display()),
                    Err(err) => {
                        format!("SEMANTIC-FAIL plugin {} failed: {}", entry.display(), err)
                    }
                };
                reports.push(report);
            }
        }

        fn walk(dir: Option<std::fs::ReadDir>) -> Vec<PathBuf> {
            dir.map(|entries| entries.flatten().map(|e| e.path()).collect())
                .unwrap_or_default()
        }

        reports
    })
}

// ============================ checksum metadata cache ============================
//
// SHA256-hashing 6.5 GB of bundled `static/` resources (and the ~70k-file dist
// tree) on every build is dominated by disk I/O, not hashing. Warm builds
// (nothing changed under `static/` / `dist/`) can skip re-reading every file by
// trusting a cache entry whose recorded metadata (length + last-write timestamp)
// still matches the file on disk. Any real content change flips the metadata and
// forces a re-hash, so the runtime integrity gate stays exact — a mismatch can
// only occur if a file is rewritten WITHOUT changing its length or timestamp,
// which is outside the normal build/CI surface (and the next non-cached build
// would catch it). The cache lives next to the profile's SHA256SUMS artifacts,
// isolated per profile so cargo's own rebuild rules keep it honest.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ChecksumCache(HashMap<String, CacheEntry>);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct CacheEntry {
    size: u64,
    mtime: u64,
    hash: String,
}

impl ChecksumCache {
    fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Return the cached/current SHA256 for `path`. A cache entry whose
    /// (size, mtime) matches the file on disk is trusted; otherwise the file
    /// is read and hashed and the entry refreshed. `rel` is the normalized
    /// stable cache key (forward slashes, e.g. `widgets/foo/bar.png`).
    fn add(&mut self, path: &Path, rel: &Path) -> String {
        let key = rel.to_string_lossy().replace("\\", "/");
        let (size, mtime) = match stat(path) {
            Some(v) => v,
            None => return String::new(),
        };
        if let Some(entry) = self.0.get(&key) {
            if entry.size == size && entry.mtime == mtime {
                return entry.hash.clone();
            }
        }
        let hash = std::fs::read(path)
            .map(|bytes| slu_utils::checksums::calculate_sha256(&bytes))
            .unwrap_or_default();
        self.0.insert(
            key,
            CacheEntry {
                size,
                mtime,
                hash: hash.clone(),
            },
        );
        hash
    }

    /// Drop cache entries whose files no longer exist. `roots` are the absolute
    /// prefixes of the sweep roots so a changed sweep root can't leave stale
    /// entries behind.
    fn prune(&mut self, roots: &[String]) {
        let roots = roots
            .iter()
            .map(|r| {
                std::fs::canonicalize(r)
                    .map(|c| c.to_string_lossy().replace("\\", "/"))
                    .unwrap_or_else(|_| r.clone())
            })
            .collect::<Vec<_>>();
        self.0.retain(|key, _| {
            roots.iter().any(|root| {
                let full = format!("{root}/{}", key.trim_start_matches('/'));
                std::fs::metadata(&full).is_ok()
            })
        });
    }

    fn save(&self, path: &Path) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            let _ = std::fs::write(path, bytes);
        }
    }
}

/// Resolve (length, mtime_nanos) of a file. The timestamp is taken from the
/// filesystem and is monotonic enough to detect a normal content change.
fn stat(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    Some((meta.len(), mtime))
}
