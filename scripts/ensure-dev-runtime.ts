// Runtime freshness gate for every `tauri` command (dev and build).
//
// `tauri dev` only runs the main binary (`cargo run` with `default-run`), so
// without this hook the rest of the runtime goes stale:
//
//   - `nai-os-service.exe`  — separate [[bin]], rebuilt only by a full
//     `cargo build`; the app launches it from next to its own exe
//   - `sluhk.dll`           — separate workspace crate (tray hook), loaded
//     from the exe directory
//   - `NAI-OS.exe` itself   — locked by the previous dev instance, which makes
//     cargo unable to relink it
//
// This script therefore: (1) stops the running service and the previous dev
// app instance (both lock their exe files), then (2) runs a full `cargo build`
// so every runtime artifact matches the current codebase before tauri starts.
//
// The service is restarted automatically by NAI-OS.exe on boot
// (`ServicePipe::start_service`), and the dev app is respawned by `tauri dev`.

import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "..");

const isRelease = process.argv.slice(2).includes("build");

function run(command: string, args: string[], opts: { stdio?: "inherit" | "ignore" } = {}) {
  const result = spawnSync(command, args, {
    cwd: repoRoot,
    stdio: opts.stdio ?? "inherit",
    windowsHide: true,
  });
  return result.status ?? 1;
}

/** Wait for killed processes to release their exe file handles. */
function settle() {
  if (process.platform === "win32") {
    run("powershell", ["-NoProfile", "-Command", "Start-Sleep -Milliseconds 800"], {
      stdio: "ignore",
    });
  }
}

if (process.platform === "win32") {
  // 1. The running service locks `nai-os-service.exe` (debug and release
  //    output). It must be stopped so cargo can relink it; the app restarts
  //    it on boot.
  run("taskkill", ["/F", "/IM", "nai-os-service.exe"], { stdio: "ignore" });

  // 2. The previous dev instance locks `target\debug\NAI-OS.exe`. Only stop
  //    instances running from this checkout's build output — never an
  //    installed copy.
  run(
    "powershell",
    [
      "-NoProfile",
      "-Command",
      "Get-Process NAI-OS -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*target\\debug*' } | Stop-Process -Force",
    ],
    { stdio: "ignore" },
  );
}

settle();

// 3. Rebuild the full runtime (all workspace members: main app, service,
//    tray hook DLL, CLI, fixtures). Incremental — only changed crates
//    recompile, so the cost is small when nothing changed.
const args = ["build"];
if (isRelease) {
  args.push("--release");
}
const status = run("cargo", args);
process.exit(status);
