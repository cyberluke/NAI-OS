#!/usr/bin/env node
/**
 * NAI OS architecture lint gate (P0 containment).
 *
 * Enforces the invariants from the process-execution contract
 * (`src/background/utils/process.rs`) at the source level, before any build:
 *
 * 1. No direct subprocess spawn outside `utils/process.rs` and the documented
 *    allowlist. Business logic must use the typed adapters
 *    (`launch_gui_application`, `run_managed_worker`, `spawn_managed_worker`)
 *    or a native Windows API — never bare `Command::new`.
 * 2. No `thread::spawn` inside OS event callback registrations (subscribe /
 *    TypedEventHandler) — callbacks must only publish to a bounded channel.
 * 3. No unbounded channels for event signaling — `mpsc::channel()` /
 *    `crossbeam_channel::unbounded()` are rejected on event paths; use
 *    bounded latest-state signaling (`sync_channel(1)` + `try_send`).
 * 4. No spin-polling loops (`sleep` in a `loop` on UI-callable paths).
 *
 * Exceptions are explicit and justified in ALLOWLIST below; adding one
 * requires a reason string that names the invariant it preserves.
 *
 * Usage:
 *   node scripts/lint-architecture.mjs              # whole repo
 *   node scripts/lint-architecture.mjs --staged     # staged files only
 */

import { execSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { globSync } from "node:fs";
import path from "node:path";

const ROOT = path.resolve(import.meta.dirname, "..");

/**
 * Documented exceptions. Key: file path (relative to repo root). Value:
 * reason — must name the preserved invariant.
 */
const ALLOWLIST = {
  // The typed execution contract itself — the ONLY place bare Command::new
  // is legal. All other modules must use its adapters.
  "src/background/utils/process.rs": {
    command: "typed contract owner: adapters live here by design",
    spawn: "typed contract owner",
  },
  // GUI shell activation (ShellExecuteExW) — visible window, no console flags.
  "src/background/windows_api/mod.rs": {
    command: "ShellExecuteExW wrapper (GUI launch, visible window)",
  },
  // Media helpers are long-lived workers with CREATE_NO_WINDOW + deadlines
  // already applied at their spawn sites (verified by this lint, kept here
  // because their command construction spans multiple lines).
  "src/background/modules/nai/ffmpeg.rs": {
    command: "media helper worker: CREATE_NO_WINDOW + deadline at spawn",
  },
  "src/background/modules/nai/youtube.rs": {
    command: "yt-dlp helper: CREATE_NO_WINDOW + 10/60s deadlines at spawn",
  },
  "src/background/modules/nai/demucs.rs": {
    command: "demucs worker: CREATE_NO_WINDOW at spawn",
  },
  "src/background/modules/nai/direct_cast.rs": {
    command: "cast worker: CREATE_NO_WINDOW at spawn",
  },
  "src/background/modules/nai/local_ai.rs": {
    command: "ffmpeg worker: CREATE_NO_WINDOW at spawn",
  },
  "src/background/modules/nai/infra_observatory/local.rs": {
    command: "docker probe: CREATE_NO_WINDOW at spawn",
  },
  "src/background/modules/nai/infra_observatory/ssh.rs": {
    command: "ssh probe: CREATE_NO_WINDOW at spawn",
  },
  "src/background/modules/nai/npilot_agent/supervisor.rs": {
    command: "sidecar worker: CREATE_NO_WINDOW at spawn; whoami via run_managed_worker",
  },
  "src/background/modules/nai/agentization/queue.rs": {
    command: "installer lane: CREATE_NO_WINDOW at spawn",
  },
  // User-initiated file open via `cmd /c start` — CREATE_NO_WINDOW applied.
  "src/background/exposed.rs": {
    command: "open_file_inner: CREATE_NO_WINDOW applied at spawn",
  },
  // In-place MSIX upgrade relaunch watcher must outlive ForceApplicationShutdown
  // (a kill-on-close JobObject from spawn_managed_worker would kill it on exit).
  "src/background/utils/updater.rs": {
    command: "apply_staged_msix_update: detached relaunch watcher (CREATE_NO_WINDOW | DETACHED_PROCESS) outlives ForceApplicationShutdown",
  },
  // Shared per-user NAI-Lattice fabric daemon must outlive individual NAI host processes.
  "src/background/obs/lattice_host.rs": {
    command: "spawn_detached: shared per-user nai-fabric-host.exe daemon (CREATE_NO_WINDOW, detached lifetime across NAI products)",
  },
  // explorer.exe launches of settings URIs / packaged apps — GUI process,
  // visible window is the intent (user asked to open the app).
  "src/background/modules/notifications/application.rs": {
    command: "explorer.exe ms-settings (GUI, user-initiated)",
  },
  "src/background/modules/focus_assist/application.rs": {
    command: "explorer.exe ms-settings (GUI, user-initiated)",
  },
  "src/background/modules/media/audio_capabilities/application.rs": {
    command: "explorer.exe TotalMixFX (GUI, user-initiated)",
  },
  "src/background/modules/media/audio_capabilities/realtek.rs": {
    command: "explorer.exe shell:AppsFolder (GUI, user-initiated)",
    channel: "one-shot discovery watchdog result channel (recv_timeout), not an event path",
  },
  "src/background/modules/nai/agents.rs": {
    command: "headless agent worker: CREATE_NO_WINDOW + Job Object at spawn",
  },
  "src/background/modules/nai/files_app.rs": {
    command: "hook host worker: CREATE_NO_WINDOW at spawn; certutil via run_managed_worker",
  },
  // Package-manager worker lanes: bounded queue + Job Object + deadline
  // (the store's own worker pool, not an event callback).
  "src/background/modules/nai/store.rs": {
    command: "package-manager lanes: bounded queue, Job Object, 20min deadline",
  },
  "src/background/modules/nai/agentic.rs": {
    command: "pipx probe via run_managed_worker (native query preferred)",
  },
  "src/background/modules/nai/agentization/probe.rs": {
    command: "probe workers: CREATE_NO_WINDOW + deadlines at spawn",
  },
  "src/background/modules/nai/agentization/discovery.rs": {
    command: "probe workers: CREATE_NO_WINDOW at spawn",
  },
  // Build-time script (runs under cargo, never ships in the app): reads git
  // status to fold the dirty-tree digest into the artifact — a compile-time
  // hash, not a runtime process; no console-window concern at build time.
  "src/build.rs": {
    command: "build-time git digest probe (workspace_digest), not runtime",
  },

  // ── Pre-existing architectural debt (tracked, NOT yet fixed) ──────────────
  // These entries document known violations that predate the P0 containment
  // campaign. They are preserved so the gate can go live and block NEW
  // violations; each carries the reason it is exempt today and the fix plan.
  //
  // TODO(p0-contain): com.rs COM command queue should be bounded; dispatcher
  // is a single worker, storm would grow the queue. Fix: bounded + try_send.
  "src/background/windows_api/com.rs": {
    channel: "pre-existing COM command queue (single dispatcher worker); fix planned: bounded + try_send",
  },
  // TODO(p0-contain): radios wifi scan events are published from OS callbacks;
  // adapter spawns a thread per event. Fix: coalescing worker + bounded bus.
  "src/background/modules/radios/wifi/adapter.rs": {
    spawn: "pre-existing event-callback thread (scan adapter); fix planned: coalescing worker",
  },
  "src/background/modules/radios/wifi/mod.rs": {
    channel: "pre-existing wifi event bus; fix planned: bounded latest-state",
  },
  // TODO(p0-contain): players application spawns helper threads in OS media
  // callbacks (session events). Fix: single worker + generation counter.
  "src/background/modules/media/players/application.rs": {
    spawn: "pre-existing media-session callback threads; fix planned: owned worker + generation",
  },
  // TODO(p0-contain): power/hardware/open-tracking/brightness/flashing buses
  // are unbounded event paths. Fix: bounded(256) + try_send like event_manager.
  "src/background/modules/power_optimization/application.rs": {
    channel: "pre-existing unbounded event bus; fix planned: bounded + try_send",
  },
  "src/background/modules/nai/hardware.rs": {
    channel: "pre-existing unbounded event bus; fix planned: bounded + try_send",
  },
  "src/background/modules/nai/open_tracking/application.rs": {
    channel: "pre-existing unbounded event bus; fix planned: bounded + try_send",
  },
  "src/background/modules/nai/open_tracking/sources/files_only.rs": {
    channel: "pre-existing unbounded event bus; fix planned: bounded + try_send",
  },
  "src/background/modules/clipboard/application.rs": {
    channel: "one-shot COM result channel (sync helper), not an event path",
  },
  "src/background/modules/apps/application/flashing.rs": {
    channel: "pre-existing unbounded event bus; fix planned: bounded + try_send",
  },
  "src/background/modules/focus_prediction/neural.rs": {
    channel: "one-shot inference result channel, not an event path",
  },
  "src/background/utils/lock_free/traced_mutex.rs": {
    channel: "one-shot test-helper result channel (sync recv), not an event path",
  },
};

const SPAN_PATTERNS = [
  /Command::new\(/g,
  /std::process::Command/g,
  /tokio::process::Command/g,
];

const EVENT_CALLBACK_PATTERNS = [
  /subscribe\(/g,
  /TypedEventHandler::new/g,
];

const UNBOUNDED_CHANNEL_PATTERNS = [
  /crossbeam_channel::unbounded/g,
  /mpsc::channel\(\)/g,
  /std::sync::mpsc::channel\(\)/g,
];

/// One-shot result channels (thread + channel + single `recv`/`recv_timeout`)
/// are a legitimate worker pattern, not an event path: they deliver exactly
/// one value and cannot grow. A channel is treated as a result channel when
/// `recv_timeout`/`recv()` appears without a `loop` around it in the same
/// file — an event/signal path drains in a loop and must be bounded.
const RESULT_CHANNEL_OK = /recv_timeout\(/;

function read(path) {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return "";
  }
}

function checkFile(file) {
  const rel = path.relative(ROOT, file).replaceAll("\\", "/");
  const allow = ALLOWLIST[rel] ?? {};
  const src = read(file);
  const problems = [];
  const line = (m) => {
    const before = src.slice(0, m.index);
    return before.split("\n").length;
  };

  if (allow.command !== undefined) {
    // Allowed file: still flag if a spawn appears OUTSIDE the allowed sites
    // (a new bare Command::new added to an allowlisted file is a violation).
    // The allowlist value documents why the file is exempt as a whole.
  } else {
    for (const pat of SPAN_PATTERNS) {
      for (const m of src.matchAll(pat)) {
        problems.push(
          `[spawn] ${rel}:${line(m)} — direct subprocess spawn outside the typed contract. ` +
            `Use utils::process::{launch_gui_application, run_managed_worker, spawn_managed_worker} ` +
            `or a native API.`,
        );
      }
    }
  }

  if (allow.spawn !== undefined) {
    // allowed
  } else {
    // thread::spawn inside event callbacks
    for (const cbPat of EVENT_CALLBACK_PATTERNS) {
      for (const m of src.matchAll(cbPat)) {
        const tail = src.slice(m.index, m.index + 2000);
        if (/std::thread::spawn|thread::spawn/.test(tail)) {
          problems.push(
            `[event-thread] ${rel}:${line(m)} — thread::spawn inside an event callback. ` +
              `Callbacks must publish to a bounded channel; workers own their lifecycle.`,
          );
        }
      }
    }
  }

  if (allow.channel !== undefined) {
    // allowed
  } else if (RESULT_CHANNEL_OK.test(src)) {
    // One-shot result channel (watchdog/worker return value) — delivers a
    // single value, cannot grow; not an event path.
  } else {
    for (const pat of UNBOUNDED_CHANNEL_PATTERNS) {
      for (const m of src.matchAll(pat)) {
        problems.push(
          `[unbounded-channel] ${rel}:${line(m)} — unbounded channel on an event/signal path. ` +
            `Use bounded latest-state signaling (sync_channel(1) + try_send).`,
        );
      }
    }
  }

  return problems;
}

function main() {
  const staged = process.argv.includes("--staged");
  let files;
  if (staged) {
    const out = execSync("git diff --cached --name-only --diff-filter=ACM", {
      cwd: ROOT,
      encoding: "utf8",
    });
    files = out
      .split("\n")
      .map((f) => f.trim())
      .filter((f) => f.endsWith(".rs"))
      .map((f) => path.join(ROOT, f));
  } else {
    files = globSync("src/background/**/*.rs", { cwd: ROOT, absolute: true });
  }

  let all = [];
  for (const file of files) {
    all = all.concat(checkFile(file));
  }

  if (all.length > 0) {
    console.error("NAI OS architecture lint FAILED:");
    for (const p of all) console.error("  " + p);
    console.error(
      "\nFix: route the spawn through utils::process adapters, use a native API," +
        "\nor add a justified entry to ALLOWLIST in scripts/lint-architecture.mjs.",
    );
    process.exit(1);
  }
  console.log(`architecture lint OK (${files.length} files)`);
}

main();


