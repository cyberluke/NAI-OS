import { getRootContainer } from "libs/ui/react/utils/index.ts";
import { mount } from "svelte";
import App from "./App.svelte";
import { SeelenCommand, Widget } from "@seelen-ui/lib";
import { invoke } from "@tauri-apps/api/core";
import { claimDragHover, clearDragHover, dropOnDragTarget, resolveDragHoverTarget } from "./state/dragHover.ts";

import "./styles/variables.css";
import "@seelen-ui/lib/styles/reset.css";
import "./styles/global.css";

await Widget.getCurrent().init();

mount(App, {
  target: getRootContainer(),
});

Widget.self.window.onDragDropEvent(async (e) => {
  // Tauri delivers `Event<DragDropEvent>`: the discriminated union lives on
  // `payload` (the event envelope itself has no `type` field).
  const { payload } = e;
  if (payload.type === "drop") {
    clearDragHover();
    const dpr = globalThis.devicePixelRatio || 1;
    const el = resolveDragHoverTarget(payload.position.x / dpr, payload.position.y / dpr);
    // Dropping on an app icon means "open with this app" (and focus it), not
    // "pin the file". Pinning stays for empty dock drops.
    if (el && (await dropOnDragTarget(el, payload.paths))) {
      return;
    }
    for (const path of payload.paths) {
      await invoke(SeelenCommand.WegPinItem, { path, umid: null });
    }
    return;
  }
  if (payload.type === "leave") {
    clearDragHover();
    return;
  }
  if (payload.type !== "enter" && payload.type !== "over") return;

  // External OS drag (files, ...) over the dock: hovering an app item
  // switches to that app so the drag can be finished inside its window,
  // even when the preview trigger setting is "Click". The native drag
  // position is physical px relative to the window; convert to CSS px for
  // DOM hit-testing (the webview fills the window client area).
  const dpr = globalThis.devicePixelRatio || 1;
  const el = resolveDragHoverTarget(payload.position.x / dpr, payload.position.y / dpr);
  if (el) {
    claimDragHover(el);
  } else {
    clearDragHover();
  }
});
