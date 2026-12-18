import { assert, assertEquals } from "@std/assert";
import type { UserAppWindow } from "@seelen-ui/lib/types";
import type { AppOrFileWegItem } from "../types.ts";
import {
  DEFAULT_STRENGTH_BANDS,
  logicalLocalId,
  offMonitorWindowsForItem,
  predictedCrossMonitorWindow,
  predictedWindowForTarget,
  predictionTargetsItem,
  stripPredictionPrefix,
  windowBelongsToItem,
} from "./predictionMatch.ts";

// ===== test data helpers =====

function win(partial: Partial<UserAppWindow> & { hwnd: number; title: string }): UserAppWindow {
  return {
    hwnd: partial.hwnd,
    monitor: (partial.monitor ?? "x") as any,
    title: partial.title,
    appName: partial.appName ?? "",
    isZoomed: false,
    isIconic: false,
    isFullscreen: false,
    umid: partial.umid ?? null,
    process: { id: 0, path: partial.process?.path ?? null },
    preventPinning: false,
    relaunch: null,
    rect: null,
    lastForegroundAt: partial.lastForegroundAt ?? 0,
    attention: "None" as any,
    isPip: partial.isPip ?? false,
    tabName: partial.tabName ?? "",
    logicalId: partial.logicalId ?? "",
    appKey: partial.appKey ?? "",
  };
}

function vscodeWindow(hwnd: number, title: string, lastForegroundAt = 0): UserAppWindow {
  return win({
    hwnd,
    title,
    umid: "Microsoft.VisualStudioCodeInsiders",
    process: { id: hwnd, path: "C:\\Apps\\Microsoft VS Code Insiders\\Code - Insiders.exe" },
    lastForegroundAt,
  });
}

function item(partial: Partial<AppOrFileWegItem>): AppOrFileWegItem {
  return {
    type: "AppOrFile",
    id: partial.id ?? "item-1",
    displayName: partial.displayName ?? "Visual Studio Code - Insiders",
    umid: partial.umid === undefined ? "Microsoft.VisualStudioCodeInsiders" : partial.umid,
    path: partial.path === undefined ? "C:\\Apps\\Microsoft VS Code Insiders\\Code - Insiders.exe" : partial.path,
    pinned: false,
    preventPinning: false,
    relaunch: partial.relaunch === undefined ? null : partial.relaunch,
    appKey: partial.appKey ?? null,
  };
}

// ===== logicalLocalId (mirrors backend logical_local_id) =====

Deno.test("logicalLocalId: parses the VS Code project name (mirrors backend)", () => {
  assertEquals(logicalLocalId("TaskQoS - d:\\repos\\taskqos - Visual Studio Code"), "TaskQoS");
  assertEquals(logicalLocalId("XeOm - Visual Studio Code - Insiders"), "XeOm");
  assertEquals(logicalLocalId("notes.txt - Notepad"), "notes.txt");
});

Deno.test("logicalLocalId: VS Code active-editor prefix does not fragment the workspace", () => {
  // Live formats: `.onedev-buildspec.yml — Seelen-UI — InsiderV4` (editor
  // first) and `Seelen-UI — InsiderV4` (no editor) must yield the same stable
  // workspace; a file switch is not a prediction transition.
  assertEquals(logicalLocalId(".onedev-buildspec.yml — Seelen-UI — InsiderV4", true), "Seelen-UI");
  assertEquals(logicalLocalId("Seelen-UI — InsiderV4", true), "Seelen-UI");
  assertEquals(
    logicalLocalId(
      "settings.json - BrowserOS - InsiderV4 - Visual Studio Code - Insiders",
      true,
    ),
    "BrowserOS",
  );
});

Deno.test("logicalLocalId: em-dash titles anchor to the stable project segment", () => {
  // Custom `window.title` format "{rootName} — {activeEditorShort}": the
  // active editor changes on every file switch and must NOT fragment the
  // window identity — the parsed id is the root/project name.
  assertEquals(
    logicalLocalId("Seelen-UI — 1793091128190-image.png"),
    "Seelen-UI",
  );
  assertEquals(
    logicalLocalId("automix — VIVERRA_AS_Spec.md"),
    "automix",
  );
  // Mixed separators normalize the same way.
  assertEquals(
    logicalLocalId("my-project — README.md - Visual Studio Code"),
    "my-project",
  );
});

Deno.test("logicalLocalId: SSH remote root is not treated as a path", () => {
  // "SSH:" contains a colon but is NOT a path — the remote root name must
  // stay the identity, not the active editor file.
  assertEquals(
    logicalLocalId("nai-os [SSH: 192.0.2.19] — HYBRID-AZURE-CLOUDFLARE-DEPLOYMENT.md"),
    "nai-os [SSH: 192.0.2.19]",
  );
  // Switching the active editor keeps the SAME identity (no fragment).
  assertEquals(
    logicalLocalId("nai-os [SSH: 192.0.2.19] — other-file.rs"),
    "nai-os [SSH: 192.0.2.19]",
  );
});

Deno.test("logicalLocalId: concatenated title (empty titleSeparator) anchors to root name", () => {
  // Custom VS Code window.title with an EMPTY separator renders
  // `${dirty}${rootName}${rootPath}${activeEditorShort}${profileName}` with
  // no separators at all — the identity must be the root name (leading text
  // up to the first path marker), never the full title.
  assertEquals(
    logicalLocalId("Seelen-UID:\\work\\Seelen-UI\\HYBRID-AZURE-CLOUDFLARE-DEPLOYMENT.mdProfile"),
    "Seelen-UI",
  );
  // Switching the active editor keeps the SAME identity.
  assertEquals(
    logicalLocalId("Seelen-UID:\\work\\Seelen-UI\\other-file.tsProfile"),
    "Seelen-UI",
  );
  // SSH remote root: the SSH colon is never followed by a separator — the
  // cut lands on the DRIVE marker, keeping the remote root name intact.
  assertEquals(
    logicalLocalId("nai-os [SSH: 192.0.2.19]D:\\work\\Seelen-UI\\video_intro.mdProfile"),
    "nai-os [SSH: 192.0.2.19]",
  );
  // ${dirty} marker is stripped.
  assertEquals(
    logicalLocalId("●Zoo-CodeD:\\work\\Zoo-Code\\src\\main.rsProfile"),
    "Zoo-Code",
  );
  // Workspace-only title without any path marker keeps the title.
  assertEquals(logicalLocalId("Zoo-Code"), "Zoo-Code");
});

Deno.test("logicalLocalId: single-segment and empty titles fall back to the raw title", () => {
  assertEquals(logicalLocalId("Just A Window"), "Just A Window");
  assertEquals(logicalLocalId("  "), "");
});

// ===== predictionTargetsItem =====

Deno.test("predictionTargetsItem: matches by umid, case-insensitive", () => {
  const it = item({ umid: "MyApp", path: "C:\\myapp.exe" });
  const windows = [
    win({ hwnd: 1, title: "t", umid: "MyApp", process: { id: 1, path: "C:\\myapp.exe" } }),
  ];
  assert(predictionTargetsItem("nai.app.myapp", it, windows));
  assert(predictionTargetsItem("MYAPP", it, windows)); // raw id, no prefix
  assert(!predictionTargetsItem("nai.app.otherapp", item({ umid: "MyApp" }), []));
});

Deno.test("predictionTargetsItem: channel keys light the right icon (VS Code / Edge / Terminal)", () => {
  const insiders = item({
    umid: "Microsoft.VisualStudioCodeInsiders",
    path: "C:\\Apps\\Microsoft VS Code Insiders\\Code - Insiders.exe",
  });
  assert(predictionTargetsItem("nai.app.vscode-insiders", insiders, []));
  assert(!predictionTargetsItem("nai.app.code", insiders, []));

  const stable = item({
    umid: "Microsoft.VisualStudioCode",
    path: "C:\\Apps\\Microsoft VS Code\\Code.exe",
  });
  assert(predictionTargetsItem("nai.app.code", stable, []));

  const edge = item({
    umid: "Microsoft.Edge",
    path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  });
  assert(predictionTargetsItem("nai.app.edge-stable", edge, []));
  assert(!predictionTargetsItem("nai.app.edge-beta", edge, []));

  const terminal = item({ umid: "Microsoft.WindowsTerminal", path: "C:\\wt.exe" });
  assert(predictionTargetsItem("nai.app.wt", terminal, []));
});

Deno.test("predictionTargetsItem: window-level suffix still lights the app icon", () => {
  const it = item({});
  assert(predictionTargetsItem("nai.app.vscode-insiders:TaskQoS", it, []));
  assert(
    predictionTargetsItem("nai.app.vscode-insiders:TaskQoS", it, [
      vscodeWindow(1, "TaskQoS - Visual Studio Code - Insiders"),
    ]),
  );
});

Deno.test("predictionTargetsItem: executable path / stem fallback", () => {
  const it = item({ umid: null, path: "C:\\Program Files\\Git\\git-bash.exe" });
  assert(predictionTargetsItem("nai.app.git-bash", it, []));
  assert(!predictionTargetsItem("nai.app.git", it, []));
});

Deno.test("predictionTargetsItem: display-name kebab fallback", () => {
  const it = item({ umid: null, path: "", displayName: "Microsoft Edge" });
  assert(predictionTargetsItem("nai.app.microsoft-edge", it, []));
});

// ===== predictedWindowForTarget =====

Deno.test("predictedWindowForTarget: matches by PARSED project id, not raw substring", () => {
  const windows = [
    vscodeWindow(10, "TaskQoS - d:\\repos\\taskqos - Visual Studio Code - Insiders", 100),
    vscodeWindow(20, "Seelen-UI - d:\\work\\Seelen-UI - Visual Studio Code - Insiders", 200),
  ];
  // target suffix is the backend's parsed local id ("TaskQoS"), which is NOT
  // a substring of the second window's title — only the parsed match wins.
  const hit = predictedWindowForTarget("nai.app.vscode-insiders:TaskQoS", windows);
  assertEquals(hit?.hwnd, 10);
});

Deno.test("predictedWindowForTarget: same-project windows resolve to the most recent", () => {
  const windows = [
    vscodeWindow(10, "RepoA - Visual Studio Code - Insiders", 100),
    vscodeWindow(20, "RepoA - Visual Studio Code - Insiders", 500), // most recent
  ];
  const hit = predictedWindowForTarget("nai.app.vscode-insiders:RepoA", windows);
  assertEquals(hit?.hwnd, 20);
});

// ===== VS Code `${activeEditorShort}`-first titles (report regression) =====

Deno.test("logicalLocalId: isVsCode skips a leading editor filename", () => {
  // User template `${activeEditorShort} - ${rootName} - ${profileName} - VS Code - Insiders`
  assertEquals(
    logicalLocalId("settings.json - BrowserOS - InsiderV4 - Visual Studio Code - Insiders", true),
    "BrowserOS",
  );
  // A file switch never fragments the workspace identity.
  assertEquals(
    logicalLocalId("main.rs - BrowserOS - InsiderV4 - Visual Studio Code - Insiders", true),
    "BrowserOS",
  );
  // Stable VS Code channel too.
  assertEquals(
    logicalLocalId("state.svelte.ts - Seelen-UI - Visual Studio Code", true),
    "Seelen-UI",
  );
});

Deno.test("logicalLocalId: the default (non-vscode) parser keeps filenames first", () => {
  // Notepad: the file really is the working unit; the isVsCode flag must be off.
  assertEquals(logicalLocalId("notes.txt - Notepad"), "notes.txt");
  // Existing generic behavior is unchanged when the flag is omitted.
  assertEquals(logicalLocalId("TaskQoS - d:\\repos\\taskqos - Visual Studio Code"), "TaskQoS");
});

Deno.test("logicalLocalId: isVsCode keeps a file-only title as the identity", () => {
  // No workspace to fall back to — the file name stays the identity.
  assertEquals(logicalLocalId("README.md - Visual Studio Code - Insiders", true), "README.md");
});

Deno.test("predictedWindowForTarget: six workspaces with editor-first titles stay distinct", () => {
  // The report's six-simultaneous-windows scenario, one per workspace.
  const ws = ["BrowserOS", "Seelen-UI", "NaiLattice", "TaskQoS", "ZooCode", "Automix"];
  const windows = ws.map((name, i) =>
    vscodeWindow(100 + i, `settings.json - ${name} - InsiderV4 - Visual Studio Code - Insiders`, i)
  );
  for (const name of ws) {
    const hit = predictedWindowForTarget(`nai.app.vscode-insiders:${name}`, windows);
    assertEquals(hit?.hwnd, 100 + ws.indexOf(name), `expected ${name}`);
  }
});

Deno.test("predictedWindowForTarget: a file switch inside one workspace does not break matching", () => {
  const windows = [
    vscodeWindow(10, "settings.json - BrowserOS - InsiderV4 - Visual Studio Code - Insiders"),
    vscodeWindow(20, "main.rs - Seelen-UI - InsiderV4 - Visual Studio Code - Insiders"),
    vscodeWindow(30, "index.ts - TaskQoS - InsiderV4 - Visual Studio Code - Insiders"),
  ];
  // Each target's parsed workspace must reverse-map to its exact window, and
  // switching a window's active editor keeps the SAME target match.
  let hit = predictedWindowForTarget("nai.app.vscode-insiders:BrowserOS", windows);
  assertEquals(hit?.hwnd, 10);
  hit = predictedWindowForTarget("nai.app.vscode-insiders:Seelen-UI", windows);
  assertEquals(hit?.hwnd, 20);
  hit = predictedWindowForTarget("nai.app.vscode-insiders:TaskQoS", windows);
  assertEquals(hit?.hwnd, 30);
});

Deno.test("predictionTargetsItem: containment fallback for unparsable titles", () => {
  // the window's app key must equal the target's app prefix ("thing")
  const windows = [
    win({ hwnd: 7, title: "my-project [read-only]", umid: "Thing", process: { id: 7, path: "thing.exe" } }),
  ];
  const hit = predictedWindowForTarget("nai.app.thing:my-project", windows);
  assertEquals(hit?.hwnd, 7);
});

Deno.test("predictedWindowForTarget: scoped to the item's own windows", () => {
  // A token from another app's title must never match.
  const otherApp = win({ hwnd: 99, title: "TaskQoS - totally different app", umid: "Other.App" });
  const hit = predictedWindowForTarget("nai.app.vscode-insiders:TaskQoS", [otherApp]);
  assertEquals(hit, null);
});

Deno.test("predictedWindowForTarget: app-level ids and unknown projects return null", () => {
  assertEquals(predictedWindowForTarget("nai.app.vscode-insiders", [vscodeWindow(1, "x")]), null);
  assertEquals(
    predictedWindowForTarget("nai.app.vscode-insiders:NoSuchProject", [vscodeWindow(1, "Other")]),
    null,
  );
  assertEquals(predictedWindowForTarget(null, [vscodeWindow(1, "x")]), null);
});

// ===== helpers =====

Deno.test("stripPredictionPrefix: strips or passes through", () => {
  assertEquals(stripPredictionPrefix("nai.app.vscode-insiders:a"), "vscode-insiders:a");
  assertEquals(stripPredictionPrefix("vscode-insiders:a"), "vscode-insiders:a");
});

Deno.test("DEFAULT_STRENGTH_BANDS: sane ordering (breath < halo < strong <= pulse)", () => {
  assert(DEFAULT_STRENGTH_BANDS.breath < DEFAULT_STRENGTH_BANDS.halo);
  assert(DEFAULT_STRENGTH_BANDS.halo < DEFAULT_STRENGTH_BANDS.strong);
  assert(DEFAULT_STRENGTH_BANDS.strong <= DEFAULT_STRENGTH_BANDS.pulse);
});

// ===== cross-monitor prediction helpers =====

Deno.test("offMonitorWindowsForItem: filters to matching off-monitor windows, non-PiP & MRU first", () => {
  const edgeItem = item({
    displayName: "Microsoft Edge",
    umid: "Microsoft.Edge",
    path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  });
  const otherItem = item({
    displayName: "Notepad",
    umid: "Microsoft.WindowsNotepad",
    path: "C:\\Windows\\System32\\notepad.exe",
  });
  const allWindows: UserAppWindow[] = [
    win({
      hwnd: 1,
      monitor: "mon-2" as any,
      title: "Local tab - Microsoft Edge",
      umid: "Microsoft.Edge",
      process: { id: 1, path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe" },
      lastForegroundAt: 900,
    }),
    win({
      hwnd: 2,
      monitor: "mon-1" as any,
      title: "Picture-in-Picture",
      umid: "Microsoft.Edge",
      process: { id: 2, path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe" },
      lastForegroundAt: 800,
      isPip: true,
    }),
    win({
      hwnd: 3,
      monitor: "mon-1" as any,
      title: "Docs - Microsoft Edge",
      umid: "Microsoft.Edge",
      process: { id: 3, path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe" },
      lastForegroundAt: 500,
    }),
    win({
      hwnd: 4,
      monitor: "mon-3" as any,
      title: "Mail - Microsoft Edge",
      umid: "Microsoft.Edge",
      process: { id: 4, path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe" },
      lastForegroundAt: 700,
    }),
    win({
      hwnd: 5,
      monitor: "mon-1" as any,
      title: "notes.txt - Notepad",
      umid: "Microsoft.WindowsNotepad",
      process: { id: 5, path: "C:\\Windows\\System32\\notepad.exe" },
      lastForegroundAt: 950,
    }),
  ];

  const edgeOff = offMonitorWindowsForItem(edgeItem, allWindows, "mon-2");
  assertEquals(edgeOff.map((w) => w.hwnd), [4, 3, 2]);

  const notepadOff = offMonitorWindowsForItem(otherItem, allWindows, "mon-2");
  assertEquals(notepadOff.map((w) => w.hwnd), [5]);
  assertEquals(offMonitorWindowsForItem(edgeItem, allWindows, null), []);
});

Deno.test("windowBelongsToItem: isolates PWA windows from host browser item", () => {
  const browser = item({
    displayName: "Microsoft Edge",
    umid: "Microsoft.Edge",
    path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
    appKey: null,
  });
  const pwa = win({
    hwnd: 10,
    monitor: "mon-1" as any,
    title: "ChatGPT",
    umid: "Microsoft.Edge.App.chatgpt",
    process: { id: 10, path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe" },
    appKey: "nai.pwa.chatgpt",
  });
  assert(!windowBelongsToItem(pwa, browser));
  assert(
    windowBelongsToItem(
      pwa,
      item({
        displayName: "ChatGPT",
        umid: "Microsoft.Edge.App.chatgpt",
        path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
        appKey: "nai.pwa.chatgpt",
      }),
    ),
  );
});

Deno.test("predictedCrossMonitorWindow: app-level target returns off-monitor window only when none is on currentMonitorId", () => {
  const edgeItem = item({
    displayName: "Microsoft Edge",
    umid: "Microsoft.Edge",
    path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  });
  const winMon1 = win({
    hwnd: 11,
    monitor: "mon-1" as any,
    title: "Docs - Microsoft Edge",
    umid: "Microsoft.Edge",
    process: { id: 11, path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe" },
    lastForegroundAt: 300,
  });
  const winMon2 = win({
    hwnd: 12,
    monitor: "mon-2" as any,
    title: "Inbox - Microsoft Edge",
    umid: "Microsoft.Edge",
    process: { id: 12, path: "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe" },
    lastForegroundAt: 200,
  });

  // Only on Monitor 1 -> Monitor 2 Dock pulls winMon1
  assertEquals(
    predictedCrossMonitorWindow("nai.app.edge-stable", edgeItem, [winMon1], "mon-2")?.hwnd,
    11,
  );
  // Already on Monitor 1 -> Monitor 1 Dock does NOT mark cross-monitor
  assertEquals(
    predictedCrossMonitorWindow("nai.app.edge-stable", edgeItem, [winMon1], "mon-1"),
    null,
  );
  // Window exists on both Monitor 1 and Monitor 2 -> Monitor 2 already has a window
  assertEquals(
    predictedCrossMonitorWindow("nai.app.edge-stable", edgeItem, [winMon1, winMon2], "mon-2"),
    null,
  );
  // Different target app -> null
  assertEquals(
    predictedCrossMonitorWindow("nai.app.notepad", edgeItem, [winMon1], "mon-2"),
    null,
  );
});

Deno.test("predictedCrossMonitorWindow: window-level target checks the specific predicted window monitor", () => {
  const codeItem = item({});
  const seelenMon1: UserAppWindow = {
    ...vscodeWindow(101, "Seelen-UI - Visual Studio Code - Insiders", 400),
    monitor: "mon-1" as any,
  };
  const otherMon2: UserAppWindow = {
    ...vscodeWindow(102, "TaskQoS - Visual Studio Code - Insiders", 500),
    monitor: "mon-2" as any,
  };

  // Even though TaskQoS is on Monitor 2, the predicted window (Seelen-UI) is on Monitor 1
  assertEquals(
    predictedCrossMonitorWindow(
      "nai.app.vscode-insiders:Seelen-UI",
      codeItem,
      [seelenMon1, otherMon2],
      "mon-2",
    )?.hwnd,
    101,
  );
  // On Monitor 1 Dock, Seelen-UI is already local -> null
  assertEquals(
    predictedCrossMonitorWindow(
      "nai.app.vscode-insiders:Seelen-UI",
      codeItem,
      [seelenMon1, otherMon2],
      "mon-1",
    ),
    null,
  );
});
