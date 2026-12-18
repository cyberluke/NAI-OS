# P0 NAI OS Freeze-Then-Crash — Root-Cause Diagnosis & Verification

## Incident Summary
- **Affected version:** `NAI.NAIOS 2.8.310.0` (prior live runtime `NAI-OS.exe` PID `60328`).
- **Observed incidents (2026-12-18):** `00:48:56` and `01:43:24` single-shot service kill/recovery bursts (`SLU Service.log` L8320–L8327, L8344–L8349), plus `02:29:37–02:29:47` `SetUpgradeHold` service restart & hidden-taskbar recovery (`SLU Service.log` L8359–L8376).
- **Symptom chain:** `NAI-OS.exe` private commit grew to `970.4 MB` -> `1,068.7 MB` (`~+85 MB/min`), the UI thread permanently stopped answering `HealthQuery` IPC probes (e.g., `16:11:39` answered, `16:11:42` received and never answered), `nai-os-service` killed the shell and restored the native taskbar on a single transient pipe probe failure, orphaned `msedgewebview2.exe` processes remained alive, and mount-watchdog timeouts rolled back split packages (`desktop-shell`, `dock`, `@seelen/lusi-widgets`).

## Forensic Evidence
1. **VAD / Heap Fingerprint (`VirtualQueryEx` on PID `60328`):**
   - Total private commit: `970.4 MB` (growing to `1,068.7 MB`).
   - `1,144 x 256 KB` + `562 x 264 KB` = **`430.9 MB`** of private heap blocks filled with UTF-8 path strings pointing into `%APPDATA%\com.naios.nai-os\packages\installed\shared-assets\{2.8.288..2.8.300}\dist\icons\*.svg` (`0` PNGs; `icon` x `134,039`, `C:\` x `133,343` matches).
   - On-disk census: `303` historical version directories under `%APPDATA%\com.naios.nai-os\packages\installed\*` (~`1.1M` stale SVG files).
2. **Crashpad Dumps (`%LOCALAPPDATA%\com.naios.nai-os\gpu\EBWebView\Crashpad\reports\`):**
   - `4f047277-a656-41d8-b911-1d239c14477a.dmp` (2026-12-17T15:11:38Z): exception `0xe0000008` in `KERNELBASE+0xc574a` (WebView2 renderer OOM/fatal exit).
   - `53cffddd-...dmp` (2026-12-02), `568c11ab-...dmp` (2026-12-13): exception `0x80000003` in `msedge.dll`; `9c7036fa-...dmp` (2026-12-14, 6.7 MB): prior pre-fix WebView2 dump.
3. **Service & App Logs (`%LOCALAPPDATA%\com.naios.nai-os\logs\{NAI OS.log, SLU Service.log}`):**
   - `SLU Service.log` L8320-L8324 (`00:48:56`): single-shot `AppIpc::can_stablish_connection` failure (`ERROR_PIPE_BUSY`) triggered immediate kill + taskbar restore.
   - `NAI OS.log`: `HealthQuery` received after renderer crash never answered because the Tauri UI thread was blocked inside synchronous CDP `wait_for_async_operation`.

## Six Interlocking Root Causes & Fixes (`2.8.310` -> `2.8.311`)

| # | File | Root Cause | Root-Cause Fix |
|---|---|---|---|
| 1 | `src/background/state/application/mod.rs` | `USER_RESOURCES_WATCHER` used `notify_debouncer_full::new_debouncer` (`FileIdMap`) recursively watching all of `SEELEN_COMMON.app_data_dir()`, indexing ~1.1M stale package SVGs into `430.9 MB` of permanent RAM. | Switched to `new_debouncer_opt` with `NoCache` and restricted recursive watches strictly to the 5 user resource directories (`icons`, `themes`, `plugins`, `widgets`, `wallpapers`). |
| 2 | `src/background/modules/packages/overlay.rs` | Historical extracted versions under `packages/installed/<id>/<version>` were never pruned. | Added `prune_stale_installed_versions_for_package` (keeps `active` + `previous`, guarded by `sanitize_rel_path`), `prune_all_stale_installed_versions`, startup `PRUNE_ONCE` background thread `nai-packages-prune`, post-install pruning, and unit test coverage (`install_local_package_file_extracts_nai_pkg_and_records_previous_version`). |
| 3 | `src/background/widgets/webview.rs` | `simulate_memory_pressure` ran every 30s on the UI thread calling `CallDevToolsProtocolMethodCompletedHandler::wait_for_async_operation` (nested `CoWaitForMultipleHandles`), deadlocking the UI thread permanently when a WebView2 renderer died; no `ProcessFailed` handler existed. | Changed `simulate_memory_pressure` to fire-and-forget `CallDevToolsProtocolMethodCompletedHandler::create`; added `install_process_failed_handler` subscribing to `add_ProcessFailed` to log and trigger native pod recreation on renderer/browser/GPU process exit. |
| 4 | `src/background/widgets/loader.rs` | `perform_restart` called `reload()` on dead WebView2 controllers (no-op), causing 5/5 mount-watchdog timeouts and package rollbacks; pod starts/restarts executed while holding `scc::HashMap` bucket locks. | Added `collect_restart_targets`, `finish_restart_target`, `recreate_pod`, `recreate_after_process_failed`; escalated `soft_restart` errors to `recreate_pod`; wired `install_process_failed_handler` on window build; added watchdog `attempt == 2` native recreation before rollback. |
| 5 | `src/background/widgets/manager.rs`, `src/background/windows_api/event_window.rs` | `restart_widgets` and session-resume `for_each` invoked native WebView2 operations while holding `deployments`/`pods` map guards. | Extracted lock-free `restart_widgets` and `restart_all_running_pods` (collect targets under guards, drop guards, then execute native operations). |
| 6 | `src/service/app_management.rs` | `start_app_monitoring` triggered immediate kill/taskbar-restore on a single `ERROR_PIPE_BUSY`; `kill_all_seelen_ui_processes` left orphaned NAI OS `msedgewebview2.exe` processes running. | Added `CONSECUTIVE_DISCONNECT_THRESHOLD = 3` debounce when `has_live_nai_os_host()` is true (still immediate recovery when host exited), graceful `1500 ms` WebView2 teardown + orphan NAI OS WebView2 cleanup, and 2 unit tests (`disconnect_recovery_debounces_transient_pipe_busy_when_host_is_alive`, `disconnect_recovery_triggers_immediately_when_host_exited`). |

## Reproduction & Verification Harness
Run the durable verification harness from the `oss/` root:
```bash
python scripts/p0-repro-verify.py --run-tests
pwsh -NoProfile -File scripts/audit-public-release.ps1
```

## Verified Live Results (`NAI.NAIOS 2.8.311.0`, Azure Artifact Signed)
- **Installed package:** `NAI.NAIOS 2.8.311.0` (`Status: Valid`, `CN="Borpas, s.r.o."`, thumbprint `8087ACD655FB64BE61FB796F6CD4C56D1B168CB8`).
- **Memory reduction:** `NAI-OS.exe` private commit dropped from **`1,068.7 MB`** (`~+85 MB/min` growth in `v2.8.310`) to **`264.4–282.8 MB`** (`v2.8.311`, **`-73%` to `-75%`**, `~+0.35 MB/min` across 43+ minutes uptime).
- **Stale package pruning:** `packages: pruned 295 stale historical installed package version(s)` (`303` -> `8` version directories retained; `active` + `previous` preserved).
- **Freeze/crash elimination:** `1,412+` consecutive `HealthQuery` probes answered `widgets_ready=true`, **`0` post-fix `Mount prove failed`** after `v2.8.311` boot at `03:04:29` (the single `L972` `02:31:41` line occurred 33 minutes earlier in `v2.8.310` before `L8776` `03:04:22 Exiting NAI OS`), `0` `Liveness prove failed`, `0` `ProcessFailed`, `0` `event bus full`, `0` rollbacks, `0` `Memory.simulatePressureNotification` failures, `0` `File Watcher Error`, `0` new Crashpad dumps.
- **Unit tests:** `nai-os-service` `disconnect_recovery_*` (`2/2 PASS`), `NAI-OS` `overlay::tests::install_local_package_file_*` (`1/1 PASS`).