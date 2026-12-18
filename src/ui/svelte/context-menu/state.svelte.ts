import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
import type { ContextMenu } from "@seelen-ui/lib/types";
import { emitTo } from "@tauri-apps/api/event";
import { contextMenuSessionId } from "libs/core/src/state/widget/context_menu.ts";

const CLOSE_CONTEXT_MENU_CHAIN_EVENT = "close-context-menu-chain";
/** Hardware poll cadence of the Esc fallback while a non-auto-hiding menu is open. */
const ESCAPE_POLL_MS = 50;

let data = $state<ContextMenu | null>(null);
let owner = $state<string | null>(null);
let forwardTo = $state<string | null>(null);

/**
 * Per-trigger dismissal policy. `true` = the popup preset auto-hides this menu
 * on a real foreground change (default). `false` = the opener owns the lifecycle
 * (e.g. the dock's hard-gated menus) and this webview only keeps a self-owned
 * Esc fallback so a menu can never be left without any exit.
 */
let autoHides = true;
let escapePollGeneration = 0;

Widget.self.onTrigger(({ customArgs }) => {
  data = (customArgs?.menu as any) || null;
  owner = (customArgs?.owner as any) || null;
  forwardTo = (customArgs?.forwardTo as any) || null;
  autoHides = customArgs?.hideOnFocusLoss !== false;
  if (autoHides) {
    stopEscapeFallback();
  } else {
    startEscapeFallback();
  }
});

/**
 * Closes this menu and reports the close up the owner chain (submenu → parent
 * menu → opener). The payload carries this menu's identifier so the opener can
 * correlate the report with the menu it is tracking and ignore stale echoes
 * (e.g. the close it issued itself while already showing another menu).
 */
export function closeContextMenuChain(): void {
  stopEscapeFallback();
  Widget.self.hide();
  if (owner) {
    emitTo(owner, CLOSE_CONTEXT_MENU_CHAIN_EVENT, {
      identifier: data?.identifier ?? null,
      sessionId: contextMenuSessionId(data?.meta),
    }).catch(() => {});
  }
}
Widget.self.webview.listen<{ sessionId?: string | null } | undefined>(CLOSE_CONTEXT_MENU_CHAIN_EVENT, ({ payload }) => {
  if (payload?.sessionId && payload.sessionId !== contextMenuSessionId(data?.meta)) return;
  closeContextMenuChain();
});

// ── Esc fallback (only while auto-hide is opted out) ─────────────────────────
// The menu is WS_EX_NOACTIVATE, so a DOM `keydown` never reaches it; the
// hardware key state is polled instead. The opener may run its own Esc gate as
// well; both resolve to the same idempotent `closeContextMenuChain()`.

function stopEscapeFallback(): void {
  escapePollGeneration += 1;
}

function startEscapeFallback(): void {
  const generation = ++escapePollGeneration;
  const sessionId = contextMenuSessionId(data?.meta);
  (async () => {
    // if Esc is already held when the menu opens, wait for a fresh press
    let wasDown = await invoke(SeelenCommand.GetKeyState, { key: "Escape" }).catch(() => false);
    while (generation === escapePollGeneration) {
      await new Promise((resolve) => setTimeout(resolve, ESCAPE_POLL_MS));
      if (generation !== escapePollGeneration) return;
      const isDown = await invoke(SeelenCommand.GetKeyState, { key: "Escape" }).catch(() => false);
      if (generation !== escapePollGeneration || sessionId !== contextMenuSessionId(data?.meta)) return;
      if (isDown && !wasDown) {
        closeContextMenuChain();
        return;
      }
      wasDown = isDown;
    }
  })();
}

class State {
  get data() {
    return data;
  }

  get owner() {
    return owner;
  }

  get forwardTo() {
    return forwardTo;
  }
}

export const state = new State();
