import { assertEquals } from "@std/assert";
import type { ContextMenu } from "@seelen-ui/lib/types";
import { CONTEXT_MENU_WIDGET_ID, contextMenuChainIds, instanceWebviewLabel } from "./popupLabels.ts";

// Shared fixed vector with the Rust side (`widget_webview_label_matches_frontend_mirror`
// in src/background/widgets/webview.rs). It pins the exact output of
// `WidgetWebviewLabel::new("@seelen/context-menu", None, Some(uuid))`:
// base64url, URL-safe alphabet, no padding, of `<id>?instanceId=<uuid>`.
// If the backend label format changes, BOTH tests must be updated together.
const FIXED_UUID = "6f1c2d3e-4a5b-4c6d-8e9f-0a1b2c3d4e5f";
const FIXED_LABEL = "QHNlZWxlbi9jb250ZXh0LW1lbnU_aW5zdGFuY2VJZD02ZjFjMmQzZS00YTViLTRjNmQtOGU5Zi0wYTFiMmMzZDRlNWY";

Deno.test("instanceWebviewLabel: equals the backend WidgetWebviewLabel for the shared fixed vector", () => {
  const label = instanceWebviewLabel(CONTEXT_MENU_WIDGET_ID, FIXED_UUID);
  assertEquals(label, FIXED_LABEL);
  // URL-safe alphabet, unpadded: never `+`, `/` or `=` (the decoded text contains `?`,
  // which encodes to `_` in the URL-safe alphabet — the vector covers that)
  assertEquals(/[+/=]/.test(label), false);
  // round trip back to the decoded label the backend parses in `try_from_raw`
  const padded = label.replaceAll("-", "+").replaceAll("_", "/") + "=".repeat((4 - (label.length % 4)) % 4);
  assertEquals(atob(padded), `@seelen/context-menu?instanceId=${FIXED_UUID}`);
});

Deno.test("instanceWebviewLabel: canonicalizes the uuid like the backend (lowercase, trimmed)", () => {
  assertEquals(instanceWebviewLabel(CONTEXT_MENU_WIDGET_ID, FIXED_UUID.toUpperCase()), FIXED_LABEL);
  assertEquals(instanceWebviewLabel(CONTEXT_MENU_WIDGET_ID, ` ${FIXED_UUID} `), FIXED_LABEL);
});

Deno.test("instanceWebviewLabel: distinct instances yield distinct labels", () => {
  const a = instanceWebviewLabel(CONTEXT_MENU_WIDGET_ID, "11111111-1111-4111-8111-111111111111");
  const b = instanceWebviewLabel(CONTEXT_MENU_WIDGET_ID, "22222222-2222-4222-8222-222222222222");
  assertEquals(a === b, false);
});

Deno.test("contextMenuChainIds: root first, then every nested submenu, no duplicates", () => {
  const menu: ContextMenu = {
    identifier: "aaaaaaaa-0000-4000-8000-000000000000",
    items: [
      { type: "Separator" },
      {
        type: "Submenu",
        identifier: "bbbbbbbb-0000-4000-8000-000000000000",
        label: "Plugins",
        items: [
          {
            type: "Submenu",
            identifier: "cccccccc-0000-4000-8000-000000000000",
            label: "Nested",
            items: [],
          },
        ],
      },
      // the same submenu id listed twice must still produce one entry
      {
        type: "Submenu",
        identifier: "bbbbbbbb-0000-4000-8000-000000000000",
        label: "Plugins again",
        items: [],
      },
    ],
  };
  assertEquals(contextMenuChainIds(menu), [
    "aaaaaaaa-0000-4000-8000-000000000000",
    "bbbbbbbb-0000-4000-8000-000000000000",
    "cccccccc-0000-4000-8000-000000000000",
  ]);
});

Deno.test("contextMenuChainIds: a menu without submenus is just its root identifier", () => {
  const menu: ContextMenu = {
    identifier: "dddddddd-0000-4000-8000-000000000000",
    items: [{ type: "Item", key: "run", label: "Run", callbackEvent: "x" }],
  };
  assertEquals(contextMenuChainIds(menu), ["dddddddd-0000-4000-8000-000000000000"]);
});
