import { mount } from "svelte";
import App from "./app.svelte";
import { Widget } from "@seelen-ui/lib";

import "@seelen-ui/lib/styles/reset.css";

const root = document.getElementById("root")!;

await Widget.self.init({
  autoSizeByContent: root,
  // Keep the tooltip webview warm between hovers: closing it 30s after hide
  // forced cold WebView2 creation on the Tauri UI thread during dock hover,
  // stalling both tooltips and weg-preview behind it under CPU load.
  closeOnHide: false,
});

await Widget.self.window.setIgnoreCursorEvents(true);

mount(App, {
  target: root,
});
