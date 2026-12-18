/**
 * Store lanes and CTA decisions shared by every NAI store surface — the Svelte
 * launcher AI Apps tab and the React settings store.
 *
 * A lane (not the raw `distributionType`) decides which actions are honest:
 *
 *  - `Installable` — a real install/update/uninstall lifecycle exists.
 *  - `Link`        — a product page; the only action is Open. No install state.
 *  - `Capability`  — a NAI OS service/model host; Open plus a real Test probe.
 *
 * The backend is authoritative: a status payload carries `lane` + `installable`
 * (`store::lane_of`). This module exists because the first paint happens before
 * status lands — without it, a `web`/`model`/`mcp` entry flashed an Install
 * button that could never succeed, and every click ended as "Failed" after the
 * backend had merely opened a URL. Keep this mapping in sync with
 * `src/background/modules/nai/store.rs::lane_of`.
 */

export type StoreLane = "Installable" | "Link" | "Capability";

export type StorePrimaryAction = "install" | "launch" | "open";

export type StoreBusyAction = "install" | "update" | "uninstall" | "launch" | "open";

/**
 * Map a catalog entry to its lane. An explicit `storeLane` wins — that is how a
 * first-party product with no automated install lane (repo-only build,
 * capability) opts out of the lifecycle without lying about its
 * `distributionType`. Mirrors `store::lane_of`.
 */
export function laneOf(
  distributionType: string | null | undefined,
  storeLane?: string | null,
): StoreLane {
  switch (storeLane) {
    case "Installable":
    case "Link":
    case "Capability":
      return storeLane;
    default:
      break;
  }
  switch ((distributionType ?? "").toLowerCase()) {
    case "web":
      return "Link";
    case "model":
    case "mcp":
      return "Capability";
    default:
      return "Installable";
  }
}

/**
 * Resolve the lane of one entry: the backend answer wins when present, then the
 * entry's explicit `storeLane`, then the distribution type as the pre-status
 * fallback.
 */
export function resolveLane(
  backendLane: string | null | undefined,
  distributionType: string | null | undefined,
  storeLane?: string | null,
): StoreLane {
  switch (backendLane) {
    case "Installable":
    case "Link":
    case "Capability":
      return backendLane;
    default:
      return laneOf(distributionType, storeLane);
  }
}

/** Whether the lane has a package lifecycle at all (install/update/uninstall). */
export function hasPackageLifecycle(lane: StoreLane): boolean {
  return lane === "Installable";
}

/** Whether the lifecycle state chip is meaningful for this lane. */
export function showsStateChip(lane: StoreLane): boolean {
  // A web link has no lifecycle; its chip would only invent one.
  return lane !== "Link";
}

/** The primary CTA of a card: Launch once installed, otherwise Install/Open. */
export function primaryAction(lane: StoreLane, state: string): StorePrimaryAction {
  if (lane !== "Installable") {
    return "open";
  }
  return state === "Installed" || state === "UpdateAvailable" ? "launch" : "install";
}

/** The transient state label while an action is in flight. */
export function busyState(action: StoreBusyAction): string {
  switch (action) {
    case "install":
      return "Installing";
    case "update":
      return "Updating";
    case "uninstall":
      return "Uninstalling";
    case "launch":
      return "Launching";
    case "open":
      return "Opening";
  }
}

/** i18n key for a primary/secondary CTA label. */
export function ctaLabelKey(action: StorePrimaryAction | "update" | "uninstall"): string {
  switch (action) {
    case "install":
      return "store.install";
    case "launch":
      return "store.launch";
    case "open":
      return "store.open";
    case "update":
      return "store.update";
    case "uninstall":
      return "store.uninstall";
  }
}
