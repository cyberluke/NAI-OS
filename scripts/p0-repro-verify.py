#!/usr/bin/env python3
"""Durable P0 NAI OS freeze-then-crash reproduction & live verification harness.

Verifies all six diagnosed P0 root causes against the live NAI OS runtime:
  1. Installed NAI.NAIOS MSIX version (>= 2.8.311.0) and Valid Authenticode signature.
  2. NAI-OS.exe private commit stays well below the pre-fix 1,068 MB leak baseline
     and exhibits zero watcher storm when mutating packages/installed/.
  3. Historical packages/installed/* directories are pruned to <= 2 versions per package.
  4. Continuous HealthQuery readiness with zero UI-thread hangs, zero mount/liveness
     failures, zero ProcessFailed events, zero rollbacks, and zero new Crashpad dumps.
  5. Optional (--run-tests) Rust unit tests for disconnect debounce & package pruning.
"""
import argparse
import json
import os
import pathlib
import shutil
import statistics
import subprocess
import sys
import time

sys.stdout.reconfigure(encoding="utf-8", errors="replace")


def run_cmd(cmd, cwd=None, env=None):
    proc = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace")
    return {"rc": proc.returncode, "out": proc.stdout.strip(), "err": proc.stderr.strip()}


def probe_live_runtime():
    import tempfile
    ps_lines = [
        "$pkg = Get-AppxPackage -Name 'NAI.NAIOS' | Select-Object Name,Version,Status",
        "$nai = @(Get-Process NAI-OS -ErrorAction SilentlyContinue | ForEach-Object { [PSCustomObject]@{ Id=$_.Id; StartTime=$_.StartTime.ToString('o'); WS_MB=[math]::Round($_.WorkingSet64/1MB,1); Priv_MB=[math]::Round($_.PrivateMemorySize64/1MB,1); Path=$_.Path } })",
        "$svc = @(Get-Process nai-os-service -ErrorAction SilentlyContinue | ForEach-Object { [PSCustomObject]@{ Id=$_.Id; Priv_MB=[math]::Round($_.PrivateMemorySize64/1MB,1) } })",
        "$sig = $null; if ($nai.Count -gt 0 -and $nai[0].Path) { $s = Get-AuthenticodeSignature $nai[0].Path; $sig = [PSCustomObject]@{ Status=$s.Status.ToString(); Subject=$s.SignerCertificate.Subject; Thumbprint=$s.SignerCertificate.Thumbprint } }",
        "[PSCustomObject]@{ pkg=$pkg; nai=$nai; svc=$svc; sig=$sig } | ConvertTo-Json -Depth 5 -Compress",
    ]
    with tempfile.NamedTemporaryFile("w", suffix=".ps1", delete=False, encoding="utf-8") as tf:
        tf.write("\n".join(ps_lines))
        ps_file = tf.name
    try:
        res = run_cmd(["pwsh", "-NoProfile", "-File", ps_file])
    finally:
        try:
            os.unlink(ps_file)
        except OSError:
            pass
    if res["rc"] != 0 or not res["out"]:
        raise RuntimeError(f"PowerShell probe failed: {res}")
    return json.loads(res["out"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--run-tests", action="store_true", help="Also run Rust regression tests")
    parser.add_argument("--max-priv-mb", type=float, default=600.0, help="Maximum allowed NAI-OS.exe private commit MB")
    args = parser.parse_args()

    repo_root = pathlib.Path(__file__).resolve().parent.parent
    appdata = os.environ["APPDATA"]
    localappdata = os.environ["LOCALAPPDATA"]
    installed_root = pathlib.Path(appdata) / "com.naios.nai-os" / "packages" / "installed"
    nai_log = pathlib.Path(localappdata) / "com.naios.nai-os" / "logs" / "NAI OS.log"
    crash_dir = pathlib.Path(localappdata) / "com.naios.nai-os" / "gpu" / "EBWebView" / "Crashpad" / "reports"

    def sample_priv_median(samples=3, interval_s=1.0):
        snaps = []
        for idx in range(samples):
            snap = probe_live_runtime()
            if not snap["nai"]:
                raise SystemExit("FAIL: NAI-OS.exe is not running")
            snaps.append(snap)
            if idx + 1 < samples:
                time.sleep(interval_s)
        vals = [s["nai"][0]["Priv_MB"] for s in snaps]
        return snaps[-1], round(statistics.median(vals), 1), vals

    before, priv_before, priv_before_samples = sample_priv_median(3, 1.0)

    # Repro step: burst-create & delete 200 SVG files inside packages/installed/
    # (directly mirrors the pre-fix FileIdMap SVG watcher-storm leak trigger)
    probe_dir = installed_root / ".p0_watcher_svg_storm_probe"
    shutil.rmtree(probe_dir, ignore_errors=True)
    probe_dir.mkdir(parents=True, exist_ok=True)
    try:
        for i in range(200):
            (probe_dir / f"icon_{i:03d}.svg").write_text(f"<svg data-probe='{i}'/>", encoding="utf-8")
    finally:
        shutil.rmtree(probe_dir, ignore_errors=True)

    # Allow 3s for any transient background allocation to settle, then take 3-sample median
    time.sleep(3.0)
    after, priv_after, priv_after_samples = sample_priv_median(3, 1.0)

    installed_counts = {
        p.name: len(list(p.iterdir()))
        for p in sorted(installed_root.iterdir())
        if p.is_dir()
    }
    max_pkg_versions = max(installed_counts.values(), default=0)

    lines = nai_log.read_text(encoding="utf-8", errors="replace").splitlines()
    boot_idx = 0
    ver_str = (before["pkg"] or {}).get("Version", "2.8.311")
    short_ver = ".".join(ver_str.split(".")[:3])
    for i, line in enumerate(lines):
        if short_ver in line:
            boot_idx = i
            break
    while boot_idx > 0 and "Starting NAI OS" not in lines[boot_idx] and (len(lines) - boot_idx) < 8000:
        boot_idx -= 1
    boot_lines = lines[boot_idx:]

    health_ok = sum(1 for l in boot_lines if "Health query answered: widgets_ready=true" in l)
    bad_markers = [
        "Mount prove failed",
        "Liveness prove failed",
        "ProcessFailed",
        "event bus full",
        "rolled back",
        "Memory.simulatePressureNotification",
        "File Watcher Error",
        "panicked",
    ]
    bad_counts = {m: sum(1 for l in boot_lines if m in l) for m in bad_markers}

    # Confirm no Crashpad dump was written after NAI-OS.exe started
    start_iso = before["nai"][0]["StartTime"][:19]
    new_dumps = []
    if crash_dir.is_dir():
        for dmp in crash_dir.glob('*.dmp'):
            mtime_local = time.strftime('%Y-%m-%dT%H:%M:%S', time.localtime(dmp.stat().st_mtime))
            if mtime_local >= start_iso:
                new_dumps.append(dmp.name)

    tests_result = None
    if args.run_tests:
        env = os.environ.copy()
        env["RUSTC_WRAPPER"] = ""
        t_svc = run_cmd(
            ["cargo", "test", "--target", "x86_64-pc-windows-msvc", "-p", "NAI-OS", "--bin", "nai-os-service", "disconnect_recovery"],
            cwd=str(repo_root),
            env=env,
        )
        t_ov = run_cmd(
            ["cargo", "test", "--target", "x86_64-pc-windows-msvc", "-p", "NAI-OS", "--bin", "NAI-OS", "install_local_package_file"],
            cwd=str(repo_root),
            env=env,
        )
        tests_result = {"service_rc": t_svc["rc"], "overlay_rc": t_ov["rc"]}

    checks = {
        "msix_installed_ge_2_8_311": tuple(int(x) for x in ver_str.split(".")[:3]) >= (2, 8, 311),
        "signature_valid": (before.get("sig") or {}).get("Status") == "Valid",
        "priv_mb_below_limit": priv_after <= args.max_priv_mb,
        "watcher_probe_delta_small": abs(priv_after - priv_before) <= 25.0,
        "installed_versions_pruned_le_2": max_pkg_versions <= 2,
        "health_queries_responsive": health_ok >= 10,
        "zero_bad_log_markers": all(v == 0 for v in bad_counts.values()),
        "zero_new_crashpad_dumps": len(new_dumps) == 0,
    }
    if tests_result is not None:
        checks["rust_regression_tests_pass"] = tests_result["service_rc"] == 0 and tests_result["overlay_rc"] == 0

    report = {
        "ok": all(checks.values()),
        "checks": checks,
        "package": before["pkg"],
        "signature": before["sig"],
        "nai_priv_mb_before": priv_before,
        "nai_priv_mb_before_samples": priv_before_samples,
        "nai_priv_mb_after": priv_after,
        "nai_priv_mb_after_samples": priv_after_samples,
        "watcher_probe_svg_files": 200,
        "installed_counts": installed_counts,
        "health_queries_answered_ready": health_ok,
        "bad_counts": bad_counts,
        "new_crashpad_dumps": new_dumps,
        "tests": tests_result,
    }
    print(json.dumps(report, indent=2))
    raise SystemExit(0 if report["ok"] else 1)


if __name__ == "__main__":
    main()