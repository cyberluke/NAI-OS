#!/usr/bin/env node
/**
 * Real-browser qualification of a signed local Lattice extension.
 *
 * Launches headless Microsoft Edge with the DevTools protocol, opens the
 * dashboard served by an isolated 0.1.11 host, opens the LUSI ENGINE extension
 * through the real module catalog, and records:
 *
 *   - the extension iframe URL and rendered text,
 *   - real /lattice/api requests issued from the extension frame,
 *   - a full-page screenshot,
 *   - reconnect after the worker is killed and respawned by its monitor,
 *   - no duplicate catalog registration after the restart,
 *   - no cross-origin iframe (remote embedding stays disabled).
 *
 * It never touches production: point it at an isolated QA host.
 *
 * Usage:
 *   node scripts/qualify-lattice-extension-ui.mjs \
 *     --url http://127.0.0.1:8914/lattice/ \
 *     --out target/lattice-qualification/<run>/ui \
 *     --worker-pid 1234
 */
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";

function arg(name, fallback = undefined) {
  const index = process.argv.indexOf(`--${name}`);
  if (index === -1) return fallback;
  const value = process.argv[index + 1];
  if (value === undefined || value.startsWith("--")) return true;
  return value;
}

const dashboardUrl = arg("url", "http://127.0.0.1:8914/lattice/");
const outDir = path.resolve(arg("out", "target/lattice-qualification/ui"));
const edgePath = arg(
  "edge",
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
);
const workerPid = Number(arg("worker-pid", "0")) || 0;
const debugPort = Number(arg("debug-port", "9333")) || 9333;
const extensionId = arg("extension-id", "nai.lusi.engine");
const extensionVersion = arg("extension-version", "1.1.3");
const timeoutMs = Number(arg("timeout-ms", "180000")) || 180000;

fs.mkdirSync(outDir, { recursive: true });
const profileDir = path.join(outDir, "edge-profile");
fs.rmSync(profileDir, { recursive: true, force: true });

const evidence = {
  schema: "nai.lattice.extension-ui-qualification.v1",
  startedAt: new Date().toISOString(),
  dashboardUrl,
  extensionId,
  extensionVersion,
  checks: [],
  failures: 0,
};

function check(name, ok, detail) {
  evidence.checks.push({ name, ok: Boolean(ok), detail });
  console.log(`${ok ? "PASS" : "FAIL"} ${name}`);
  if (!ok) {
    evidence.failures += 1;
    console.error(JSON.stringify(detail, null, 2));
  }
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function waitForHttp(url, timeout) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url);
      if (response.ok) return await response.json();
    } catch {
      /* retry */
    }
    await sleep(250);
  }
  throw new Error(`timed out waiting for ${url}`);
}

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.events = [];
    ws.addEventListener("message", (event) => {
      const message = JSON.parse(event.data);
      if (message.id !== undefined) {
        const entry = this.pending.get(message.id);
        if (entry) {
          this.pending.delete(message.id);
          if (message.error) entry.reject(new Error(JSON.stringify(message.error)));
          else entry.resolve(message.result);
        }
        return;
      }
      this.events.push(message);
    });
  }

  send(method, params = {}, sessionId = undefined) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      const message = { id, method, params };
      if (sessionId) message.sessionId = sessionId;
      this.ws.send(JSON.stringify(message));
    });
  }

  async evaluate(expression, contextId = undefined, sessionId = undefined) {
    const result = await this.send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
      ...(contextId === undefined ? {} : { contextId }),
    }, sessionId);
    if (result.exceptionDetails) {
      throw new Error(result.exceptionDetails.text ?? "evaluate failed");
    }
    return result.result?.value;
  }
}

async function openWebSocket(url) {
  return await new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    ws.addEventListener("open", () => resolve(ws));
    ws.addEventListener("error", (event) => reject(new Error(String(event.message ?? event))));
  });
}

async function readFrameText(cdp, frameId, expression = "document.body.innerText") {
  const world = await cdp.send("Page.createIsolatedWorld", {
    frameId,
    worldName: `nai-qualification-${Date.now()}`,
  });
  return await cdp.evaluate(expression, world.executionContextId);
}

async function main() {
  const edge = spawn(
    edgePath,
    [
      "--headless=new",
      "--disable-gpu",
      "--no-first-run",
      "--no-default-browser-check",
      "--disable-extensions",
      "--hide-scrollbars",
      `--user-data-dir=${profileDir}`,
      `--remote-debugging-port=${debugPort}`,
      "--window-size=1920,1200",
      "about:blank",
    ],
    { stdio: "ignore" },
  );
  evidence.edgePid = edge.pid;

  try {
    const version = await waitForHttp(`http://127.0.0.1:${debugPort}/json/version`, 30000);
    evidence.browser = version.Browser;
    const pages = await waitForHttp(`http://127.0.0.1:${debugPort}/json/list`, 30000);
    const page = pages.find((candidate) => candidate.type === "page");
    if (!page) throw new Error("no page target in Edge");
    const ws = await openWebSocket(page.webSocketDebuggerUrl);
    const cdp = new Cdp(ws);

    const networkRequests = [];
    cdp.events.length = 0;
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    await cdp.send("Network.enable");
    cdp.ws.addEventListener("message", (event) => {
      const message = JSON.parse(event.data);
      if (message.method === "Network.requestWillBeSent") {
        networkRequests.push(message.params);
      }
    });

    await cdp.send("Page.navigate", { url: dashboardUrl });
    await sleep(2500);

    const title = await cdp.evaluate("document.title");
    check("dashboard-loaded", /NAI Lattice/.test(String(title ?? "")), { title });
    const bodyText = await cdp.evaluate("document.body.innerText");
    check("dashboard-rendered", /NAI LATTICE|LATTICE/i.test(bodyText ?? ""), {
      sample: String(bodyText ?? "").slice(0, 300),
    });

    const dashboardShot = path.join(outDir, "dashboard.png");
    const shot = await cdp.send("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(dashboardShot, Buffer.from(shot.data, "base64"));
    evidence.dashboardScreenshot = dashboardShot;

    // Open the real module catalog.
    const catalogOpened = await cdp.evaluate(`(() => {
      const button = document.querySelector('button[aria-label="Open the module catalog"]');
      if (button === null) return false;
      button.click();
      return true;
    })()`);
    check("catalog-button", catalogOpened === true, { catalogOpened });
    await sleep(1500);

    const catalogText = await cdp.evaluate("document.body.innerText");
    check("catalog-lusi-present", /LUSI ENGINE|LUSI Engine/i.test(catalogText ?? ""), {
      sample: String(catalogText ?? "").slice(0, 1200),
    });

    const openResult = await cdp.evaluate(`(() => {
      const rows = Array.from(document.querySelectorAll('.catalog-row'));
      const row = rows.find((candidate) => /LUSI Engine/i.test(candidate.innerText || ''));
      if (!row) return { ok: false, reason: 'row-not-found' };
      const buttons = Array.from(row.querySelectorAll('button'));
      const labels = ['OPEN', 'ADD TO WORKSPACE'];
      const open = buttons.find((button) => labels.includes((button.textContent || '').trim().toUpperCase()));
      if (!open) return { ok: false, reason: 'open-not-found', buttons: buttons.map((b) => b.textContent.trim()) };
      open.click();
      return { ok: true, action: (open.textContent || '').trim() };
    })()`);
    check("catalog-open-extension", openResult?.ok === true, openResult);
    await sleep(4000);

    evidence.afterOpenText = await cdp.evaluate("document.body.innerText");
    const afterShot = await cdp.send("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(outDir, "after-open.png"), Buffer.from(afterShot.data, "base64"));
    evidence.iframesAfterOpen = await cdp.evaluate(
      "Array.from(document.querySelectorAll('iframe')).map((frame) => ({ src: frame.src, title: frame.title }))",
    );
    if (!evidence.iframesAfterOpen.some((frame) => String(frame.src).includes("/lattice/extensions/"))) {
      const tabClick = await cdp.evaluate(`(() => {
        const candidates = Array.from(document.querySelectorAll('[role=tab], .dv-tab, button, .workspace-tab'));
        const tab = candidates.find((node) => /LUSI ENGINE/i.test(node.textContent || ''));
        if (!tab) return { ok: false, sample: document.body.innerText.slice(0, 1500) };
        tab.click();
        return { ok: true, text: (tab.textContent || '').trim() };
      })()`);
      evidence.workspaceTabClick = tabClick;
      await sleep(4000);
    }
    const iframes = await cdp.evaluate(
      "Array.from(document.querySelectorAll('iframe')).map((frame) => ({ src: frame.src, title: frame.title }))",
    );
    evidence.iframesAfterOpen = iframes;
    const extensionIframe = (iframes ?? []).find((frame) =>
      String(frame.src).includes(`/lattice/extensions/${extensionId}/${extensionVersion}/`),
    );
    check("extension-iframe-mounted", extensionIframe !== undefined, { iframes });

    let extensionText = "";
    if (extensionIframe) {
      const targets = await cdp.send("Target.getTargets");
      const extTarget = (targets.targetInfos ?? []).find((target) =>
        String(target.url).includes(`/lattice/extensions/${extensionId}/${extensionVersion}/`),
      );
      evidence.extensionTarget = extTarget
        ? { type: extTarget.type, url: extTarget.url, targetId: extTarget.targetId }
        : null;

      let extSession = null;
      if (extTarget) {
        const attached = await cdp.send("Target.attachToTarget", {
          targetId: extTarget.targetId,
          flatten: true,
        });
        extSession = attached.sessionId;
        await cdp.send("Runtime.enable", {}, extSession);
        await cdp.send("Network.enable", {}, extSession);
        // The extension usually finished its initial API/SSE fetch before we
        // attached; reload it once so the OOPIF session sees the real requests.
        try {
          await cdp.evaluate("location.reload()", undefined, extSession);
        } catch {
          /* reload is best-effort */
        }
        await sleep(3000);
      }
      const readText = async () =>
        extSession ? await cdp.evaluate("document.body.innerText", undefined, extSession) : "";

      const deadline = Date.now() + 60000;
      while (Date.now() < deadline) {
        try {
          extensionText = await readText();
        } catch {
          extensionText = "";
        }
        if (/LUSI ENGINE/i.test(extensionText) && !/connecting/i.test(extensionText)) break;
        await sleep(1000);
      }
      evidence.extensionText = extensionText;
      check("extension-rendered", /LUSI ENGINE/i.test(extensionText), {
        sample: String(extensionText ?? "").slice(0, 900),
      });
      check("extension-connected", /feed\s+live|feed connected|LIVE/i.test(extensionText), {
        sample: String(extensionText ?? "").slice(0, 900),
      });

      const kpiText = extSession
        ? await cdp.evaluate(
            `Array.from(document.querySelectorAll('.kpi strong')).map((node) => node.textContent).join(' | ')`,
            undefined,
            extSession,
          )
        : "";
      evidence.kpiText = kpiText;
      check("extension-telemetry-values", typeof kpiText === "string" && kpiText.trim().length > 0, {
        kpiText,
      });

      const extensionRequests = cdp.events
        .filter((event) => event.method === "Network.requestWillBeSent" && event.sessionId === extSession)
        .map((event) => event.params?.request?.url)
        .filter(Boolean);
      evidence.extensionRequests = extensionRequests;
      check("extension-real-api-traffic", extensionRequests.length > 0, {
        count: extensionRequests.length,
        urls: extensionRequests.slice(0, 20),
      });

      const extensionShot = await cdp.send("Page.captureScreenshot", { format: "png" });
      const extensionScreenshot = path.join(outDir, "extension.png");
      fs.writeFileSync(extensionScreenshot, Buffer.from(extensionShot.data, "base64"));
      evidence.extensionScreenshot = extensionScreenshot;

      const foreignFrames = (iframes ?? []).filter(
        (frame) => /^https?:/i.test(frame.src) && !String(frame.src).startsWith(new URL(dashboardUrl).origin),
      );
      check("no-cross-origin-frame", foreignFrames.length === 0, { foreignFrames });

      if (workerPid > 0) {
        try {
          process.kill(workerPid, "SIGKILL");
        } catch (error) {
          evidence.workerKillError = String(error);
        }
        const restartDeadline = Date.now() + 120000;
        let reconnected = false;
        while (Date.now() < restartDeadline) {
          await sleep(2000);
          try {
            extensionText = await readText();
            if (/feed\s+live|feed connected|LIVE/i.test(extensionText) && !/feed\s+offline|disconnected/i.test(extensionText)) {
              reconnected = true;
              break;
            }
          } catch {
            /* frame may be replacing its document */
          }
        }
        evidence.extensionTextAfterRestart = extensionText;
        check("extension-reconnects-after-worker-restart", reconnected, {
          sample: String(extensionText ?? "").slice(0, 900),
        });

        let catalog = null;
        for (let attempt = 0; attempt < 30 && catalog === null; attempt += 1) {
          try {
            catalog = await fetch(new URL("/lattice/api/extensions", dashboardUrl)).then((response) =>
              response.json(),
            );
          } catch {
            await sleep(2000);
          }
        }
        if (catalog === null) {
          check("catalog-no-duplicate-registration", false, { error: "catalog fetch failed after restart" });
        } else {
          const lusi = (catalog.modules ?? []).filter(
            (module) => module.id === extensionId && module.version === extensionVersion,
          );
          check("catalog-no-duplicate-registration", lusi.length === 1, {
            count: lusi.length,
            ids: (catalog.modules ?? []).map((module) => `${module.id}@${module.version}`),
          });
        }
      }
    }
    const remoteEmbedding = await cdp.evaluate(`(() => {
      const frames = Array.from(document.querySelectorAll('iframe'));
      return frames.map((frame) => frame.getAttribute('src'));
    })()`);
    evidence.iframeSources = remoteEmbedding;
    check(
      "no-remote-iframe-source",
      Array.isArray(remoteEmbedding) &&
        remoteEmbedding.every((source) => source === null || source.startsWith("/lattice/")),
      { iframeSources: remoteEmbedding },
    );

    ws.close();
  } finally {
    evidence.finishedAt = new Date().toISOString();
    const evidencePath = path.join(outDir, "ui-evidence.json");
    fs.writeFileSync(evidencePath, JSON.stringify(evidence, null, 2));
    console.log(`ui-evidence -> ${evidencePath}`);
    try {
      edge.kill("SIGKILL");
    } catch {
      /* already gone */
    }
  }

  process.exitCode = evidence.failures === 0 ? 0 : 2;
}

main().catch((error) => {
  evidence.failures += 1;
  evidence.fatal = String(error?.stack ?? error);
  const evidencePath = path.join(outDir, "ui-evidence.json");
  fs.writeFileSync(evidencePath, JSON.stringify(evidence, null, 2));
  console.error(error);
  process.exitCode = 1;
});




