import { getRootContainer } from "libs/ui/react/utils/index.ts";
import { mount } from "svelte";
import App from "./app.svelte";
import { Widget } from "@seelen-ui/lib";

import "@seelen-ui/lib/styles/reset.css";

const widget = Widget.getCurrent();

// Native devicePixelRatio on purpose: this popup is authored in LOGICAL pixels
// (rem sizes, 360px panel) and its window covers exactly one physical monitor,
// so the webview must render at the monitor's own DPI.
//
// `normalizeDevicePixelRatio` is what broke it ("modal box does not respect DPI
// and is very small"): the compensation loop reads `devicePixelRatio` right
// after (async) `setZoom`, over-corrects, and the popup is SHOWN while the zoom
// is still at a fraction of 1 — measured live: `dpr = 0.5, current zoom =
// 0.0625`, i.e. the panel rendered at ~6% size in the monitor's top-left corner
// instead of centered.
await widget.init({ hideOnFocusLoss: true });

// The old loop persisted its fractional zoom for this origin in WebView2, so
// reset it explicitly; otherwise the first frame after this fix would still be
// scaled by the leftover value.
await widget.webview.setZoom(1).catch(() => {});

mount(App, {
  target: getRootContainer(),
});
