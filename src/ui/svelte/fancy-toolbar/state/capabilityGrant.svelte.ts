import { terminalBus, TerminalEvent } from "@nai/terminal-bus";

/**
 * P0-18 Delta 3 — in-OS "capability granted" notification surfaced in the
 * Fancy toolbar. The back-end emits a `nai.capability-granted/v1` enhancer
 * event after a successful provision ("Installed FreeCAD · capabilities
 * cad.part.create, sketch.edit · granted to N-Pilot · health OK"). This state
 * captures the most recent grant and the toolbar renders it as a transient
 * toast — so the user is told WHAT was provisioned and WHO can use it, without
 * a manual handoff.md copy.
 */
export interface CapabilityGrant {
  appId: string;
  name: string;
  capabilities: string[];
  grantedTo: string;
  health: string;
  at: string;
}

let grant = $state<CapabilityGrant | null>(null);
let atMs = $state(0);

class CapabilityGrantState {
  get current() {
    return grant;
  }
  get show() {
    return grant !== null;
  }
  /** Seconds left of the toast (auto-dismiss). */
  get ageMs() {
    return atMs ? Date.now() - atMs : 0;
  }
  dismiss() {
    grant = null;
    atMs = 0;
  }
}

export const capabilityGrant = new CapabilityGrantState();

// Back-end: agentization::emit_capability_grant → NaiAgenticEnhancerChanged
// with a `nai.capability-granted/v1` payload. Show it as a toast, auto-dismiss.
void terminalBus
  .subscribe(TerminalEvent.NaiAgenticEnhancerChanged, (event) => {
    const payload = event.payload as Record<string, unknown> | null;
    if (!payload || payload.schema !== "nai.capability-granted/v1") return;
    grant = {
      appId: String(payload.appId ?? ""),
      name: String(payload.name ?? ""),
      capabilities: Array.isArray(payload.capabilities)
        ? (payload.capabilities as string[])
        : [],
      grantedTo: String(payload.grantedTo ?? ""),
      health: String(payload.health ?? "Healthy"),
      at: String(payload.at ?? ""),
    };
    atMs = Date.now();
    // Auto-dismiss after 8s (the toast must not persist forever in the shell).
    setTimeout(() => {
      // Only clear if this is still the current grant (a newer one extends it).
      if (grant?.at === payload.at) grant = null;
    }, 8000);
  })
  .catch(() => {});