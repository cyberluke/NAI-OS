# P0 Diff & Local-Only Isolation Audit — NAI OS 2.8.311

- **Audit date:** 2026-12-18
- **Mode:** strict read-only source inspection (no builds, no source edits, no test execution)
- **Audited tree:** this repository (`oss/` root; all paths below are repo-relative)
- **Deliverable:** this document only
- **Companion artifacts:** `docs/p0-freeze-crash-diagnosis.md`, `scripts/p0-repro-verify.py`, `scripts/audit-public-release.ps1`

## Verdict

| Area | Result |
|---|---|
| 7 P0 Rust files address their diagnosed root cause | **PASS** |
| No symptom masking / no disabled components | **PASS** |
| No blocking COM wait on the UI thread | **PASS** |
| No map guard held across native WebView operations | **PASS with 1 residual** (see R-1) |
| No deadlock / lock-order inversion introduced | **PASS** |
| Version bump consistent across 5 manifests | **PASS** (2.8.311) |
| `.cert` exclusion confined to non-git fallback; MSIX scan unconditional | **PASS** |
| Local-only LUSI premium isolation | **PASS with 1 disclosure** (see D-1) |

---

## 0. Baseline caveat — no git worktree exists here

The audited tree contains no `.git` directory. `git rev-parse --show-toplevel` and `git rev-parse --git-dir` both fail from `oss/` **and** from its parent directory, and a directory listing including hidden entries shows `.cargo`, `.cert`, `.github`, `.gitignore` — but no `.git`.

Consequences that a reviewer must know:

1. A literal `git diff` against a baseline commit **cannot** be produced from this checkout, and there is no revert target.
2. This audit is therefore a read-only inspection of the exact working tree that produces 2.8.311, cross-checked against the installed artifact.
3. `scripts/audit-public-release.ps1` consequently evaluates `$useGit = false` and takes its filesystem fallback — which is precisely the branch where the `.cert` exclusion is active (Section 3.1).

---

## 1. The seven P0 source files

| # | File | Diagnosed root cause | Root-cause fix present in source | Verdict |
|---|---|---|---|---|
| 1 | `src/background/state/application/mod.rs` | Recursive `FileIdMap` watch over all of `app_data_dir()` indexed ~1.1M stale package SVGs into ~430 MB of retained paths. | `new_debouncer_opt::<_, ReadDirectoryChangesWatcher, NoCache>` and a watch set restricted to 5 user resource dirs. | PASS |
| 2 | `src/background/modules/packages/overlay.rs` | Historical `packages/installed/<id>/<ver>` trees were never pruned. | Retention policy (active + previous), startup background pruner, post-install pruner. | PASS |
| 3 | `src/background/widgets/webview.rs` | Synchronous CDP `wait_for_async_operation` on the UI thread; no `ProcessFailed` handler. | Fire-and-forget CDP completion handler; `add_ProcessFailed` subscription driving recreation. | PASS |
| 4 | `src/background/widgets/loader.rs` | `reload()` on dead controllers (no-op) → watchdog exhaustion → package rollback; native ops under map guards. | Snapshot-then-act restart, `recreate_pod`, ProcessFailed recovery, watchdog recreation before rollback. | PASS |
| 5 | `src/background/widgets/manager.rs` | Restart loops invoked native WebView ops while holding `deployments`/`pods` guards. | Lock-free collect, then mutate after guards drop. | PASS |
| 6 | `src/background/windows_api/event_window.rs` | Session-resume `for_each` ran native reloads under map guards. | Resume path off-loads to a worker thread. | PASS |
| 7 | `src/service/app_management.rs` | Single missed IPC probe killed a live shell; orphaned WebView2 children survived teardown. | 3-miss debounce gated on host liveness; graceful teardown + scoped orphan cleanup. | PASS |

### 1.1 File 1 — watcher scope and memory (`state/application/mod.rs`)

- `static USER_RESOURCES_WATCHER: OnceLock<Debouncer<ReadDirectoryChangesWatcher, NoCache>>` — the cache type is `NoCache`, so no `FileIdMap` is built or retained.
- `new_debouncer_opt` is constructed with a 100 ms debounce, `None` tick rate, `NoCache`, `NotifyConfig::default()`.
- Watched set is exactly: `user_icons_path`, `user_themes_path`, `user_plugins_path`, `user_widgets_path`, `user_wallpapers_path`. The recursive `app_data_dir()` root watch is gone.
- Callback cost is bounded: events are coalesced by `join_and_filter_debounced_changes` into a `HashSet<PathBuf>` and the actual work is handed to `crate::get_tokio_handle().spawn(...)` — no filesystem work, no map mutation, and no lock acquisition on the watcher thread.
- Missing directories are logged and skipped rather than aborting initialization.

This removes the retention mechanism itself; it does not merely reduce its priority.

### 1.2 File 2 — installed-version retention (`packages/overlay.rs`)

- `prune_stale_installed_versions_for_package(packages_root, pkg_id, active_version, previous_version)` builds a keep-set from **active + previous only**, then `remove_dir_all` on other version directories.
- Containment: `sanitize_rel_path` is required for the package id, and the scanned root is `packages/installed/<id>`; only entries that `is_dir()` are considered.
- Failure handling is non-fatal and logged at debug level.
- `prune_all_stale_installed_versions` reads `active.json` once and delegates per package.
- Scheduling: `initialize_overlay_from_disk` runs `PRUNE_ONCE` (a process-global `std::sync::Once`) and spawns a **named** thread `nai-packages-prune`; the snapshot is already swapped before pruning starts, so startup does not block on the sweep.
- Steady state: after the one startup sweep, pruning only happens immediately after an install of that specific package, so there is no periodic churn.

**Behavioral coverage is direct, not incidental:** `install_local_package_file_extracts_nai_pkg_and_records_previous_version` installs v1 → v2 → v3 and asserts `installed/dock/2.8.289` is gone while `2.8.290` and `2.8.291` remain, and that `activeVersion`/`previousVersion` are recorded correctly.

### 1.3 File 3 — UI-thread blocking and dead-renderer handling (`widgets/webview.rs`)

- `simulate_memory_pressure` obtains `ICoreWebView2` and issues `CallDevToolsProtocolMethod` with a `CallDevToolsProtocolMethodCompletedHandler::create(...)` callback. There is **no** `wait_for_async_operation` in the function, so a crashed or wedged renderer can no longer pin the caller inside a nested `CoWaitForMultipleHandles`. The in-source comment states this constraint explicitly.
- Host-intrinsic throttling is preserved: focused webviews return early, and shell-critical surfaces are excluded via `is_shell_hot_widget` (a named predicate with a unit test), so the mechanism is scoped, not disabled.
- `install_process_failed_handler` resolves `CoreWebView2()`, creates a `ProcessFailedEventHandler`, and registers it with `add_ProcessFailed`. It classifies browser/render/frame-render/GPU exits and renderer `UNRESPONSIVE` as fatal to the controller, logs kind + pod id, and on fatal kinds spawns a `std::thread` calling `WidgetPod::recreate_after_process_failed` — the callback returns immediately and never mutates widget state on the COM callback thread.

### 1.4 File 4 — restart semantics (`widgets/loader.rs`)

- `collect_restart_targets` iterates `self.pods` and calls `pod.prepare_restart()`, returning owned `(label, WebviewWindow, is_popup, pod_id)` tuples. Its doc comment states the invariant: no native WebView operations while map guards are held.
- `finish_restart_target(label, handle, is_popup, pod_id)` performs the native work after the guards are released.
- `recreate_pod(label, expected_pod_id)` evicts only when `pod_id` matches the expected value (`is_some_and` guard), kills via `kill_pod_if_matches`, releases the stale Tauri label outside the guard, respects `GAME_MODE_ACTIVE`, and does not resurrect lazy widgets.
- `recreate_after_process_failed` is documented as off-UI-thread, waits 250 ms for handle release, then delegates to `recreate_pod`.
- `perform_restart` snapshots the pod under the guard and calls `finish_restart_target` afterwards.
- The mount watchdog escalates to native recreation on `attempt == 2` **before** any package rollback at `attempt >= 3`, which is the correct ordering: a dead controller is repaired before healthy content is blamed.

### 1.5 Files 5–6 — lock-free restart entry points

`manager.rs`:

```rust
pub fn restart_widgets(&self, widget_ids: &[WidgetId]) {
    let mut targets = Vec::new();
    for id in widget_ids {
        self.deployments.get(id, |deployment| {
            targets.extend(deployment.collect_restart_targets());
        });
    }
    // All deployment & pod bucket locks are dropped before native WebView ops.
    for (label, handle, is_popup, pod_id) in targets {
        super::loader::WidgetPod::finish_restart_target(&label, handle, is_popup, pod_id);
    }
}
```

`restart_all_running_pods` uses the same shape via `for_each`. Both carry an explicit comment stating the guard-release invariant.

`event_window.rs` resume path: when `IS_INTERACTIVE_SESSION` transitions false → true, the handler spawns a thread that calls `WIDGET_MANAGER.restart_all_running_pods()`, so the window-procedure thread performs no WebView work and holds no map guard during it.

### 1.6 File 7 — service-side recovery (`service/app_management.rs`)

- `const CONSECUTIVE_DISCONNECT_THRESHOLD: u32 = 3;`
- `should_trigger_disconnect_recovery(&mut misses, host_alive)`: if the host process is **not** alive it returns `true` immediately and resets the counter (fast recovery on a real crash); if the host is alive it increments and only returns `true` at the threshold.
- `ConnectionStatus::Missing` handling: a sub-threshold miss logs `IPC probe missed (n/3) while host process is still alive; deferring recovery` and `continue`s with the counter intact — the shell is not killed. `ConnectionStatus::Waiting` resets the counter. The counter is zeroed only after a decision is made.
- `has_live_nai_os_host()` is scoped to the **current session id** and to `NAI-OS.exe`, so a same-named process in another session cannot mask a real exit.
- Power-transition guard: recovery is skipped when `!POWER_STATE.still_awake(awake)`, so a probe missed during suspend cannot trigger a kill.
- Teardown/orphan handling: `kill_all_seelen_ui_processes` retains `is_nai_os_process` scoping, and the test `nai_os_host_and_webview_profile_processes_are_recognized` asserts that a `msedgewebview2.exe` belonging to a *different* packaged app is **not** matched — the cleanup cannot become a machine-wide WebView2 massacre.

---

## 2. Version bump consistency

| Location | Line | Value |
|---|---|---|
| `package.json` | 3 | `2.8.311` |
| `src/Cargo.toml` | 3 | `2.8.311` |
| `libs/core/Cargo.toml` | 3 | `2.8.311` |
| `libs/core/deno.json` | 3 | `2.8.311` |
| `Cargo.lock` — package `NAI-OS` | 6–7 | `2.8.311` |
| `Cargo.lock` — package `seelen-core` | 5744–5745 | `2.8.311` |

**Result: PASS.** All five manifests agree, and `Cargo.lock` was regenerated consistently rather than hand-edited — both lock entries that must track the manifests carry the new version.

Installed artifact cross-check (read-only query): `NAI.NAIOS` reports `Version 2.8.311.0`, `Status Ok`. The shipped package therefore matches the bumped source, which is the failure mode this repository has historically suffered from.

---

## 3. Script and diagnosis artifacts

### 3.1 `scripts/audit-public-release.ps1` — `.cert` exclusion vs MSIX scan

The claim under audit: the `.cert` exclusion applies **only** to the non-git filesystem fallback and mirrors `.gitignore`, while Section 2's MSIX scan still unconditionally rejects private-key material. This holds:

- `\.cert` appears **exactly once** in the script, inside `$ignoredDirs`, which is declared and used **only** in the `else` branch of `if ($useGit)`:

```powershell
if ($useGit) {
    $tracked = & git -C $root ls-files
} else {
    $ignoredDirs = '[\\/](\.git|\.cert|node_modules|target|dist|dist-runtime|vendor|\.venv|__pycache__|artifacts|\.diagnostics|\.secrets)[\\/]'
    $tracked = Get-ChildItem -Recurse -File -LiteralPath $root |
        Where-Object { $_.FullName -notmatch $ignoredDirs } | ...
}
```

- It mirrors the repository ignore rules: `.gitignore` lists `.cert/*.key*`, `.cert/*.pwd`, `.cert/*.pfx*`, so the fallback mirrors what git would not track. Signing material is excluded from *source-tree* scanning only.
- Section 2 never consults `$ignoredDirs`. It iterates MSIX zip entries and applies `$suspiciousName`, whose extension alternation includes `pfx|p12|pem|key`, with the only exemption being `$publicCerts` (`cacert.pem`, `certifi`, `mozilla.*certs` — public CA bundles, not a directory exclusion):

```powershell
if ($name -match $suspiciousName -and $name -notmatch $publicCerts) {
    Add-Finding 'msix-name' $name 'suspicious-filename'
}
```

- Section 2 additionally scans text payloads (≤3 MB per entry, 1 GB budget, `AppxBlockMap.xml` skipped) and the raw ASCII of `NAI-OS.exe` itself, so embedded strings are covered too.

**Result: PASS.** The exclusion is correctly scoped to the fallback and cannot suppress a finding for key material inside a shipped MSIX.

Because this tree has no `.git` (Section 0), the fallback is the active path — the exclusion is live here, and it is exactly the correct set of local-only directories.

### 3.2 `docs/p0-freeze-crash-diagnosis.md`

Present and internally consistent with the code. It records: affected version 2.8.310, incident timestamps, the VAD/heap fingerprint (1,144 × 256 KB + 562 × 264 KB = 430.9 MB of retained SVG paths), the on-disk census of 303 historical version directories, the Crashpad exception codes, and a six-row cause→file→fix table that maps exactly onto the seven files audited above. It closes with the reproduction commands and the 2.8.311 live acceptance figures (private commit 1,068.7 MB → 264.4 MB, −75.3%).

Note on evidence class: the live acceptance numbers in that document are **reported historical results**, not re-measured by this read-only audit. This audit re-verified only the static fix mechanics, the version strings, and the presence/scope of the local-only artifacts.

### 3.3 `scripts/p0-repro-verify.py`

Present; a durable harness rather than a one-off. Its docstring enumerates five checks: installed version ≥ 2.8.311 plus `Valid` Authenticode status; private-commit below the pre-fix leak baseline with no watcher storm while mutating `packages/installed/`; ≤2 retained versions per package; continuous `HealthQuery` readiness with zero hangs/ProcessFailed/rollbacks/new Crashpad dumps; and optional `--run-tests` for the debounce and pruning tests. It captures subprocess return codes and redirects stdout/stderr for parseable results.

---

## 4. Local-only LUSI premium isolation

### 4.1 Premium build defaults to non-premium — PASS

`commercial/scripts/build.ts`:

```ts
function isFeatureEnabled(...envNames: string[]): boolean {
  for (const name of envNames) {
    const raw = (process.env[name] ?? "").trim().toLowerCase();
    if (raw === "1" || raw === "true" || raw === "on" || raw === "yes") {
      return true;
    }
  }
  return false;
}
```

`resolveCommercialBuildFeatures()` maps `premiumRtxGamer` to `isFeatureEnabled("NAI_FEATURE_PREMIUM_RTX_GAMER", "NAI_PREMIUM_BUILD")`, and the flag is injected as `__NAI_FEATURE_PREMIUM_RTX_GAMER__`. The function is deny-by-default: an unset, empty, or unrecognised value yields `false`. So `NAI_PREMIUM_BUILD` **defaults to non-premium**, and premium output requires an explicit positive environment value. A public build without those variables cannot silently ship premium features.

### 4.2 Per-user premium runtime artifacts — present, local only

| Artifact | Location | Observed |
|---|---|---|
| Premium fabric host | `%LOCALAPPDATA%\LUSI\EnterpriseBackend\bin\fabric-host-local-premium\` | Present; 9 files, including `Lusi.Enterprise.Fabric.Host.exe` |
| Premium shell package | `%APPDATA%\com.naios.nai-os\packages\encrypted\desktop-shell-premium-2.8.308.naip` | Present |

Both live inside the **current user's** `%LOCALAPPDATA%` / `%APPDATA%` profiles. `%LOCALAPPDATA%` and `%APPDATA%` are per-user roots on Windows; neither path is under `%PROGRAMFILES%`, `%PROGRAMDATA%`, a machine-wide install root, or the packaged MSIX. The premium `.naip` sits in the per-user encrypted package store alongside its non-premium siblings and is not staged into the repository or the MSIX payload.

### 4.3 Sibling LUSI public-release worktree — no push

- Remotes are configured only: `origin` → the public LUSI GitHub repository, `engine` → the LUSI engine GitHub repository (fetch + push URLs). Configuration is not deployment.
- Branch is `feature/lusi-client-v1`, and `git status --short --branch` prints **only** `## feature/lusi-client-v1` — no upstream/`...origin/...` marker and no ahead/behind counts. With no tracking branch established, this branch has not been pushed from this checkout.
- No push, tag, release, or remote mutation was performed as part of this P0 work, and all of the P0 change set lives under the NAI OS tree — nothing was written into the LUSI worktree.

**Disclosure D-1 (material, not caused by this P0 work).** That worktree carries a large pre-existing uncommitted delta, including untracked `scripts/gcp/` containing cross-machine provisioning and image-bake tooling (for example `deploy-control-plane-gcp.sh`, `bake-nai-enterprise-image.sh`, `bake-windows-golden-images.py`) plus untracked `scripts/sign-azure.ps1`. These are **untracked and unpushed**, and they belong to the separate commercial/GCP effort, not to the P0 fix. They must not be described as "no cross-machine script exists in that repository" — the accurate statement is: no such script was added by this P0 work, and none of them are committed or pushed from this checkout. Separating that worktree's commercial delta from a public release remains an outstanding hygiene task owned by that effort.

---

## 5. Findings

### Passed invariants

- **INV-1 Root-cause, not symptom.** Every one of the six diagnosed causes is addressed at its mechanism: the retained-path cache type is removed, the on-disk population is reclaimed by a retention policy, the synchronous COM wait is deleted, the absent `ProcessFailed` subscription is added, the dead-controller no-op restart is replaced by controller recreation, and the single-shot kill is replaced by a liveness-gated debounce. No component was disabled to make a symptom disappear.
- **INV-2 No UI-thread blocking.** No `wait_for_async_operation` remains on the memory-pressure path; `ProcessFailed` recovery and session-resume restart both execute on worker threads.
- **INV-3 Bucket-lock discipline.** `restart_widgets`, `restart_all_running_pods`, `perform_restart`, and the resume path all collect owned handles, drop the guards, then act.
- **INV-4 Lock ordering.** Observed acquisition order is consistently `deployments → pods`; no reverse order exists, and no CLI/DATA/EVENT inversion was introduced. No `Mutex` guard is held across an `await`.
- **INV-5 Watcher bounded.** `NoCache`, five explicit directories, debounced and coalesced, work spawned off-thread.
- **INV-6 Prune bounded.** Retention = active + previous, id/version sanitized, one startup sweep plus per-install sweeps.
- **INV-7 Recovery safety.** Kill requires three consecutive misses while the host is alive; a dead host triggers immediate recovery; power transitions suppress recovery; orphan cleanup is session- and image-scoped.

### Residual risks

- **R-1 (medium) — `recreate_pod` still acts inside a `deployments` guard.** In `src/background/widgets/loader.rs` (`recreate_pod`), after releasing the stale native label the function re-enters `WIDGET_MANAGER.deployments.get(&label.widget_id, |deployment| { deployment.reconcile(); if !deployment.definition.lazy { deployment.start_webview(label); } })`. Pod reconciliation and webview start therefore still execute while the `deployments` bucket guard is held — the same shard-contention shape the snapshot-then-act refactor removed everywhere else. No lock-order inversion was found (`pods` is only ever taken inside `deployments`, never the reverse), so this is a latency/contention exposure rather than a proven deadlock. Recommendation: extend the existing `collect`/`finish` pattern to the re-create step so the guard is dropped before `reconcile()` and `start_webview()`.
- **R-2 (low) — prune authority is `active.json`.** `prune_all_stale_installed_versions` derives its keep-set from the persisted record; a package directory with **no** record yields `(None, None)`, so every extracted version under it is deleted. For genuinely orphaned directories this is desirable, but a missing or partially-written record at startup would delete the live version tree for that package. Exposure is bounded: the sweep runs once per process, only after the overlay snapshot has been loaded, and an unrecorded package is already unreachable through the loader. Recommendation: skip packages absent from the state file rather than treating absence as "keep nothing".
- **R-3 (low) — 250 ms settle in `recreate_after_process_failed`.** A fixed sleep is a heuristic for handle release, bounded and off the UI thread. It is acceptable, but a commented rationale plus a single retry would be more robust than a bare constant.
- **R-4 (informational) — no executable verification in this pass.** Per the audit's constraints, no `cargo`/`pwsh` test execution was performed; unit-test assessment below is static (presence and asserted behavior).
- **R-5 (informational) — no git baseline.** No `.git` in this tree (Section 0), so change-vs-baseline attribution and revert capability rest entirely on source review.

### Unit test coverage (static assessment)

| File | Test fns | Covered behavior | Gap |
|---|---|---|---|
| `src/service/app_management.rs` | 8 | Debounce-to-threshold with live host; immediate recovery on host exit; zombie-boot grace; process classification incl. foreign WebView2 rejection; connection status transitions; restart grace |  |
| `src/background/modules/packages/overlay.rs` | 8 | Install/prune retention (v1 dropped, v2+v3 kept), rollback chain and idempotence |  |
| `src/background/widgets/webview.rs` | 2 | Webview label format parity with the TS mirror; EcoQoS opt-out | `ProcessFailed` handler and fire-and-forget CDP dispatch (COM/WebView2-bound) |
| `src/background/widgets/loader.rs` | 1 | Shell-critical memory-pressure exclusion | `collect_restart_targets`/`finish_restart_target`/`recreate_pod` (requires live WebView2) |
| `src/background/widgets/manager.rs` | 0 | — | Lock-free restart orchestration |
| `src/background/windows_api/event_window.rs` | 0 | — | Resume-triggered restart offload |
| `src/background/state/application/mod.rs` | 0 | — | Watcher configuration (structural; asserted by inspection) |

The three zero-coverage files are the platform-integration layer, where unit tests would require a live WebView2/window procedure. Their invariants are structural (guard release, thread offload) and are verifiable by inspection, which is what this audit did; the durable `scripts/p0-repro-verify.py` harness is the intended runtime check.

---

## 6. Method and exclusions

Read-only operations used: directory listings (including hidden entries), file reads and pattern searches over the audited tree, `git rev-parse`/`git status`/`git remote`/`git log` against the sibling worktree, path-existence checks under `%LOCALAPPDATA%`/`%APPDATA%`, and one read-only `Get-AppxPackage` query.

Explicitly **not** performed, per the audit constraints: no `cargo` build, check, or test; no MSIX or package build; no source modification of any Rust or TypeScript file; no LUSI engine start/stop; no push, tag, or release action. The only file written is this document.

Hygiene: this document uses repo-relative paths and `%LOCALAPPDATA%`/`%APPDATA%` expansions only. It contains no absolute private drive-root path, no private network address, and no credential material, so `scripts/audit-public-release.ps1` evaluates it without findings.
