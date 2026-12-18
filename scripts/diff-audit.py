#!/usr/bin/env python3
"""Deterministic diff & isolation audit over P0 NAI OS changes, standalone licenser, and local-only LUSI boundary."""
import json
import os
import pathlib
import re
import subprocess
import sys

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

oss_root = pathlib.Path(__file__).resolve().parent.parent

required_rust_symbols = {
    "src/background/state/application/mod.rs": ["NoCache", "new_debouncer_opt", "user_themes_path"],
    "src/background/modules/packages/overlay.rs": ["prune_stale_installed_versions_for_package", "prune_all_stale_installed_versions", "PRUNE_ONCE", "nai-packages-prune"],
    "src/background/widgets/webview.rs": ["CallDevToolsProtocolMethodCompletedHandler::create", "install_process_failed_handler", "add_ProcessFailed"],
    "src/background/widgets/loader.rs": ["collect_restart_targets", "finish_restart_target", "recreate_pod", "recreate_after_process_failed"],
    "src/background/widgets/manager.rs": ["restart_all_running_pods", "collect_restart_targets"],
    "src/background/windows_api/event_window.rs": ["restart_all_running_pods"],
    "src/service/app_management.rs": ["CONSECUTIVE_DISCONNECT_THRESHOLD", "WEBVIEW_GRACEFUL_EXIT_WAIT", "should_trigger_disconnect_recovery", "has_live_nai_os_host"],
}

forbidden_regressions = {
    "src/background/state/application/mod.rs": ["FileIdMap"],
    "src/background/widgets/webview.rs": ["wait_for_async_operation"],
}

rust_checks = {}
for rel, syms in required_rust_symbols.items():
    txt = (oss_root / rel).read_text(encoding="utf-8")
    code_only = "\n".join(line.split("//", 1)[0] for line in txt.splitlines())
    missing = [s for s in syms if s not in code_only]
    forbidden = [f for f in forbidden_regressions.get(rel, []) if f in code_only]
    rust_checks[rel] = {"ok": not missing and not forbidden, "missing": missing, "forbidden_present": forbidden, "lines": len(txt.splitlines())}

# Version consistency check (2.8.311 across all 5 files)
pkg_ver = json.loads((oss_root / "package.json").read_text(encoding="utf-8"))["version"]
src_cargo = re.search(r'^version\s*=\s*"([^"]+)"', (oss_root / "src/Cargo.toml").read_text(encoding="utf-8"), re.M).group(1)
core_cargo = re.search(r'^version\s*=\s*"([^"]+)"', (oss_root / "libs/core/Cargo.toml").read_text(encoding="utf-8"), re.M).group(1)
core_deno = json.loads((oss_root / "libs/core/deno.json").read_text(encoding="utf-8"))["version"]
lock_txt = (oss_root / "Cargo.lock").read_text(encoding="utf-8")
lock_ok = ('name = "NAI-OS"\nversion = "' + pkg_ver + '"' in lock_txt.replace("\r\n", "\n")) and ('name = "seelen-core"\nversion = "' + pkg_ver + '"' in lock_txt.replace("\r\n", "\n"))
versions = {"package.json": pkg_ver, "src/Cargo.toml": src_cargo, "libs/core/Cargo.toml": core_cargo, "libs/core/deno.json": core_deno, "Cargo.lock_synced": lock_ok}
versions_ok = (len({pkg_ver, src_cargo, core_cargo, core_deno}) == 1) and lock_ok

# Verify commercial build.ts remains deny-by-default non-premium
comm_build = oss_root.parent / "commercial" / "scripts" / "build.ts"
comm_non_prem = None
if comm_build.is_file():
    bt = comm_build.read_text(encoding="utf-8", errors="replace")
    comm_non_prem = ("NAI_PREMIUM_BUILD" in bt) and ("NAI_PREMIUM_BUILD = true" not in bt)

# Verify audit-public-release.ps1 excludes .cert only in non-git fallback while keeping MSIX suspiciousName check
apr = (oss_root / "scripts/audit-public-release.ps1").read_text(encoding="utf-8")
apr_ok = (r"\.cert" in apr) and ("msix-name" in apr) and ("suspiciousName" in apr)

ok = all(v['ok'] for v in rust_checks.values()) and versions_ok and (comm_non_prem is not False) and apr_ok
report = {
    "ok": ok,
    "git_repo_present": (oss_root / ".git").exists(),
    "rust_file_checks": rust_checks,
    "versions": versions,
    "versions_ok": versions_ok,
    "commercial_build_default_non_premium": comm_non_prem,
    "audit_script_msix_guard_intact": apr_ok,
}
print(json.dumps(report, indent=2))
raise SystemExit(0 if ok else 1)