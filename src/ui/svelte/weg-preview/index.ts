import { mount } from "svelte";
import App from "./App.svelte";
import { Widget } from "@seelen-ui/lib";

import "@seelen-ui/lib/styles/reset.css";

const root = document.getElementById("root")!;

await Widget.self.init({
  autoSizeByContent: root,
  // Hard gate: the dock (`@seelen/weg`, see dockPopups.svelte.ts) owns the
  // preview lifecycle and dismisses it only on explicit actions (card click,
  // click on the owning dock item, Esc). `GlobalFocusChanged` re-emissions
  // (title/rect changes of the foreground window) or focus moving elsewhere
  // must never hide the preview, so the preset's focus-loss auto-hide is off.
  hideOnFocusLoss: false,
  closeOnHide: false,
  // Strict measurement root: only the `[data-popup-measure-root]` container with a
  // matching session id is authoritative. No `#root`/`body` fallback — a missing
  // or stale root rejects the measurement so the session aborts hidden.
  strictMeasureRoot: true,
});

mount(App, {
  target: root,
});
