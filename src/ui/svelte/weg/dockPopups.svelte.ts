import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
import type { ContextMenu } from "@seelen-ui/lib/types";
import { emitTo } from "@tauri-apps/api/event";
import { wrapContextMenuMeta } from "libs/core/src/state/widget/context_menu.ts";
import { CONTEXT_MENU_WIDGET_ID, contextMenuChainIds, instanceWebviewLabel } from "./state/popupLabels.ts";

// ── Dock popup hard gate ──────────────────────────────────────────────────────
// ONE state machine for every popup the dock opens: the grouped window preview
// (`@seelen/weg-preview`) and the right-click context menus
// (`@seelen/context-menu`). At most one dock popup is open at a time.
//
// A dock popup is dismissed ONLY by an explicit user action:
//   1. a click on a card inside the preview (switches application),
//   2. a click on an item inside the context menu,
//   3. a left click on a dock item (the same item toggles/closes, another item
//      resolves the popup before its own action runs),
//   4. the `Esc` key,
//   5. a native left-button click outside the preview surface,
// or by a lifecycle fact that leaves nothing to show (the owning dock item is
// unmounted, the previewed group has no windows anymore).
//
// Passive signals never dismiss: pointer leave, cursor leaving the dock,
// `GlobalFocusChanged` re-emissions (title/rect changes of the foreground
// window) or focus moving to another window. Those were the sources of the
// "sometimes it vanishes" regression.

/** Event understood by `@seelen/context-menu` (see its `state.svelte.ts`). */
const CLOSE_CONTEXT_MENU_CHAIN_EVENT = "close-context-menu-chain";
/** Hardware poll cadence for the global `Esc` gate while a popup is open. */
const ESCAPE_POLL_MS = 50;

export type DockPopupDismissReason =
  | "escape"
  | "same-item-click"
  | "dock-item-click"
  | "replaced"
  | "owner-unmounted"
  | "dock-hidden"
  | "group-empty"
  | "menu-item-click"
  | "preview-card-click"
  /** the popup preset fail-closed (never shown) for the tracked preview session */
  | "show-aborted"
  /** the single preview webview now shows another dock's session */
  | "superseded"
  /** a left-button press outside the preview's native surface */
  | "outside-click";

type OpenDockPopup =
  | { kind: "preview"; ownerKey: string; sessionId: string }
  | {
    kind: "context-menu";
    ownerKey: string;
    /** root menu identifier (= instance id of the root menu webview) */
    identifier: string;
    sessionId: string;
    /** root identifier first, then every submenu identifier of the chain */
    ids: string[];
  };

let open = $state<OpenDockPopup | null>(null);

/** Registered by `previewWidget.ts`: hides the preview webview and resets its session. */
let previewCloser: ((reason: DockPopupDismissReason) => void) | null = null;

/**
 * Menu instance ids this dock asked to close recently. A close sent to a COLD
 * menu instance (webview still being created) is dropped before the menu's
 * listener exists and the menu shows afterwards, untracked; the show
 * acknowledgement (`popup:show-outcome`) for one of these ids re-issues the
 * close now that the window is actually there. Bounded, newest last.
 */
const recentlyClosedMenuIds: string[] = [];
const RECENTLY_CLOSED_LIMIT = 16;

function debug(event: string, extra?: Record<string, unknown>): void {
  console.debug(`[weg-popups] ${event}`, JSON.stringify({ open, ...(extra ?? {}) }));
}

function menuSessionKey(id: string, sessionId: string): string {
  return `${id}:${sessionId}`;
}

function rememberClosed(ids: string[], sessionId: string): void {
  for (const id of ids) {
    const key = menuSessionKey(id, sessionId);
    const at = recentlyClosedMenuIds.indexOf(key);
    if (at >= 0) recentlyClosedMenuIds.splice(at, 1);
    recentlyClosedMenuIds.push(key);
  }
  while (recentlyClosedMenuIds.length > RECENTLY_CLOSED_LIMIT) {
    recentlyClosedMenuIds.shift();
  }
}

function forgetClosed(id: string, sessionId: string): void {
  const at = recentlyClosedMenuIds.indexOf(menuSessionKey(id, sessionId));
  if (at >= 0) recentlyClosedMenuIds.splice(at, 1);
}

/**
 * Closes every menu webview of a chain (root + submenus). The menu widget only
 * cascades closes UPWARD (child → owner), so each instance is addressed
 * directly; an instance that was never created simply has no listener.
 */
function closeMenuChain(ids: string[], sessionId: string): void {
  rememberClosed(ids, sessionId);
  for (const id of ids) {
    emitTo(instanceWebviewLabel(CONTEXT_MENU_WIDGET_ID, id), CLOSE_CONTEXT_MENU_CHAIN_EVENT, { sessionId }).catch(
      () => {},
    );
  }
}

/** Dismisses whatever dock popup is open. */
function dismiss(reason: DockPopupDismissReason): void {
  const current = open;
  if (!current) return;
  open = null;
  if (current.kind === "context-menu") {
    closeMenuChain(current.ids, current.sessionId);
  } else {
    previewCloser?.(reason);
  }
  debug("dismissed", { reason, kind: current.kind, ownerKey: current.ownerKey });
}

// ── events from the popups themselves (explicit in-popup actions) ───────────

let listenersReady: Promise<void> | null = null;
function ensureListeners(): Promise<void> {
  if (listenersReady) return listenersReady;

  // A menu reports its close up the owner chain (submenu → root → this dock).
  // The payload carries the reporting menu's identifier: only the TRACKED root
  // ends the popup — an echo of a close this dock issued itself for a previous
  // menu (already replaced by the current one) is ignored, otherwise it would
  // strip the gate from the visible new menu. Closing cascades upward only, so
  // a submenu left open by a root item click is closed from here.
  const closedListener = Widget.self.webview
    .listen<{ identifier?: string | null; sessionId?: string | null } | undefined>(
      CLOSE_CONTEXT_MENU_CHAIN_EVENT,
      ({ payload }) => {
        if (open?.kind !== "context-menu") return;
        if (payload?.identifier !== open.identifier || payload.sessionId !== open.sessionId) {
          debug("stale-menu-echo-ignored", { identifier: payload?.identifier ?? null });
          return;
        }
        const submenus = open.ids.slice(1);
        const sessionId = open.sessionId;
        open = null;
        if (submenus.length > 0) {
          closeMenuChain(submenus, sessionId);
        }
        debug("dismissed", { reason: "menu-item-click" satisfies DockPopupDismissReason });
      },
    );

  // Show acknowledgement of a context menu instance. A menu this dock already
  // asked to close but that only became visible now (the close raced its cold
  // creation) is closed again; a tracked menu simply confirms itself.
  const outcomeListener = Widget.self.webview
    .listen<{ widget?: string; outcome?: string; instanceId?: string | null; popupSessionId?: string | null }>(
      "popup:show-outcome",
      ({ payload }) => {
        if (payload?.widget !== CONTEXT_MENU_WIDGET_ID) return;
        const id = payload.instanceId;
        const sessionId = payload.popupSessionId;
        if (!id || !sessionId) return;
        if (open?.kind === "context-menu" && open.sessionId === sessionId && open.ids.includes(id)) {
          if (payload.outcome?.startsWith("abort-")) {
            dismiss("show-aborted");
            return;
          }
          if (payload.outcome !== "shown") return;
          forgetClosed(id, sessionId);
          return; // ack for the tracked chain
        }
        if (payload.outcome === "shown" && recentlyClosedMenuIds.includes(menuSessionKey(id, sessionId))) {
          forgetClosed(id, sessionId);
          closeMenuChain([id], sessionId);
          debug("late-show-closed", { identifier: id });
        }
      },
    );
  listenersReady = Promise.allSettled([closedListener, outcomeListener]).then((results) => {
    const failed = results.find((result) => result.status === "rejected");
    if (failed?.status === "rejected") {
      for (const result of results) if (result.status === "fulfilled") result.value();
      listenersReady = null;
      throw failed.reason;
    }
  });
  return listenersReady;
}

// ── global Esc gate (hardware poll, the popups are WS_EX_NOACTIVATE) ────────
// Neither the dock nor its popups ever hold keyboard focus, so a DOM `keydown`
// never reaches them. While a popup is open the hardware key state is polled,
// same approach as the task switcher's Alt tracking.

$effect.root(() => {
  $effect(() => {
    if (!open) return;

    const opening = open;
    let cancelled = false;
    const poll = async (): Promise<void> => {
      // if Esc is already held when the popup opens, wait for a fresh press
      let wasDown = await invoke(SeelenCommand.GetKeyState, { key: "Escape" }).catch(() => false);
      while (!cancelled) {
        await new Promise((resolve) => setTimeout(resolve, ESCAPE_POLL_MS));
        if (cancelled) return;
        const isDown = await invoke(SeelenCommand.GetKeyState, { key: "Escape" }).catch(() => false);
        if (cancelled || open !== opening) return;
        if (isDown && !wasDown) {
          dismiss("escape");
          return;
        }
        wasDown = isDown;
      }
    };
    poll();

    return () => {
      cancelled = true;
    };
  });
});

// ── public API ───────────────────────────────────────────────────────────────

type LeftClickVerdict = "consumed" | "proceed";

class DockPopups {
  /** Whether any dock popup is open (reactive); the dock stays visible meanwhile. */
  get isOpen(): boolean {
    return open !== null;
  }

  /** Whether a context menu is open (reactive); hover previews are suppressed meanwhile. */
  get isContextMenuOpen(): boolean {
    return open?.kind === "context-menu";
  }

  isPreviewOpenFor(ownerKey: string): boolean {
    return open?.kind === "preview" && open.ownerKey === ownerKey;
  }

  /** Registers the preview closer (called once by `previewWidget.ts`). */
  setPreviewCloser(closer: (reason: DockPopupDismissReason) => void): void {
    previewCloser = closer;
  }

  /**
   * Records a freshly opened/switched preview session. Any open context menu
   * is replaced (one dock popup at a time).
   */
  notePreviewOpened(ownerKey: string, sessionId: string): void {
    void ensureListeners().catch(console.error);
    if (open?.kind === "context-menu") {
      closeMenuChain(open.ids, open.sessionId);
      debug("dismissed", { reason: "replaced" satisfies DockPopupDismissReason, kind: "context-menu" });
    }
    open = { kind: "preview", ownerKey, sessionId };
    debug("opened");
  }

  /**
   * The preview session `sessionId` ended on the preview side: a card click hid
   * the webview, or its show was aborted by the popup preset / superseded by
   * another dock's session (see `previewWidget.ts`). Stale ids are ignored.
   */
  notePreviewClosed(sessionId: string, reason: DockPopupDismissReason = "preview-card-click"): void {
    if (open?.kind !== "preview" || open.sessionId !== sessionId) return;
    open = null;
    debug("dismissed", { reason });
  }

  /** Opens (or re-targets) a hard-gated context menu owned by `ownerKey`. */
  openContextMenu(ownerKey: string, menu: ContextMenu): void {
    const current = open;
    const ids = contextMenuChainIds(menu);
    const sessionId = crypto.randomUUID();
    if (current?.kind === "preview") {
      // right click resolves an open preview, like the native taskbar jump list
      open = null;
      previewCloser?.("replaced");
    } else if (current?.kind === "context-menu") {
      closeMenuChain(current.ids, current.sessionId);
    }
    // Same identifier (e.g. every app item shares one menu instance): the
    // widget is simply re-triggered with the new content at the new anchor.
    open = {
      kind: "context-menu",
      ownerKey,
      identifier: menu.identifier,
      sessionId,
      ids,
    };
    debug("opened");
    void ensureListeners().then(async () => {
      if (open?.kind !== "context-menu" || open.sessionId !== sessionId) return;
      await invoke(SeelenCommand.TriggerContextMenu, {
        menu: { ...menu, meta: wrapContextMenuMeta(menu.meta, sessionId), hideOnFocusLoss: false },
        forwardTo: null,
      });
    }).catch((error) => {
      if (open?.kind === "context-menu" && open.sessionId === sessionId) dismiss("show-aborted");
      console.error("[weg-popups] failed to open context menu", error);
    });
  }

  /**
   * Explicit left click on a dock item. Resolves an open context menu: a click
   * on the owning item only closes it (`consumed`), a click on another item
   * closes it and lets the item's own action run (`proceed`). An open preview
   * is left to the caller: the same item toggles it, another grouped item
   * switches it, any other action closes it via `closePreview`.
   */
  resolveLeftClick(ownerKey: string): LeftClickVerdict {
    const current = open;
    if (current?.kind !== "context-menu") return "proceed";
    const same = current.ownerKey === ownerKey;
    dismiss(same ? "same-item-click" : "dock-item-click");
    return same ? "consumed" : "proceed";
  }

  /** Closes the preview if it is open (explicit dock action or lifecycle fact). */
  closePreview(reason: DockPopupDismissReason): void {
    // The gate is authoritative: a preview session is always mirrored here by
    // `notePreviewOpened` / `notePreviewClosed`. Re-invoking the closer while
    // nothing is tracked made every dock click that resolves a popup emit a
    // fresh "preview-hidden" into the preview webview — observed as four hides
    // (and repeated dock-state saves) for a single click.
    if (open?.kind !== "preview") return;
    dismiss(reason);
  }

  /** The owning dock item is unmounted: nothing is left to anchor the popup to. */
  releaseOwner(ownerKey: string): void {
    if (open?.ownerKey !== ownerKey) return;
    dismiss("owner-unmounted");
  }

  /**
   * The dock webview itself goes away (fullscreen app, widget disabled): its
   * popups have no visible anchor anymore. Lifecycle fact, not a passive
   * pointer/focus signal.
   */
  dismissAll(reason: DockPopupDismissReason): void {
    dismiss(reason);
  }
}

export const dockPopups = new DockPopups();
