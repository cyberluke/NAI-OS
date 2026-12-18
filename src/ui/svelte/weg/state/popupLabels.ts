import type { ContextMenu, ContextMenuItem } from "@seelen-ui/lib/types";

/** Widget id of the shared context menu popup (a `Multiple` instance widget). */
export const CONTEXT_MENU_WIDGET_ID = "@seelen/context-menu";

/**
 * Raw webview label of a `Multiple` instance widget, mirroring the backend
 * `WidgetWebviewLabel::new` (src/background/widgets/webview.rs): base64url
 * (URL-safe alphabet, no padding) of `<widget-id>?instanceId=<uuid>`.
 *
 * The backend parses `identifier` into a `uuid::Uuid` and re-renders it with
 * `to_string()` (lowercase, hyphenated), so the instance id is canonicalized the
 * same way here before encoding; UUIDs then contain only unreserved characters,
 * which `encodeURIComponent` and the backend's `urlencoding::encode` leave
 * untouched.
 *
 * The dock uses it to address an open context menu instance directly
 * (`emitTo(label, "close-context-menu-chain")`) when a hard-gated menu must be
 * closed by an explicit dock action (same-item click, Esc). The exact encoding
 * is pinned by a shared fixed vector in `popupLabels.test.ts` and in the Rust
 * `widget_webview_label_matches_frontend_mirror` test next to
 * `WidgetWebviewLabel::new`; change both together.
 */
export function instanceWebviewLabel(widgetId: string, instanceId: string): string {
  const canonical = instanceId.trim().toLowerCase();
  const decoded = `${widgetId}?instanceId=${encodeURIComponent(canonical)}`;
  return btoa(decoded).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/**
 * Root menu identifier first, then the identifier of every submenu of the chain
 * (open or not), without duplicates. Each identifier is the instance id of one
 * `@seelen/context-menu` webview; closing cascades up (child → owner) inside the
 * menu widget, so a chain is closed by addressing each instance directly.
 */
export function contextMenuChainIds(menu: ContextMenu): string[] {
  const ids = new Set<string>([menu.identifier]);
  const walk = (items: ContextMenuItem[]): void => {
    for (const item of items) {
      if (item.type === "Submenu") {
        ids.add(item.identifier);
        walk(item.items);
      }
    }
  };
  walk(menu.items);
  return [...ids];
}
