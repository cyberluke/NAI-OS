import { mount } from "svelte";
import { Widget } from "@seelen-ui/lib";

import "@seelen-ui/lib/styles/reset.css";

const root = document.getElementById("root")!;

// Mark the overlay live *before* importing App. App pulls in media /
// notifications / brightness / settings via top-level await; on reload
// those IPC calls share the same queue as every other widget and can
// take longer than the mount watchdog's first 5s probe. Ready must not
// wait on that, or the watchdog reloads Flyouts mid-boot and the race
// repeats until the "stopped responding" dialog.
await Widget.self.init({
  autoSizeByContent: root,
});
// Overlay is shown by ready() (not lazy). Ignore pointer hits until
// App mounts and placement.svelte takes over — otherwise the empty
// surface steals clicks during the post-reload import of App.
await Widget.self.window.setIgnoreCursorEvents(true).catch(() => {});
await Widget.self.ready();

const { default: App } = await import("./app.svelte");
mount(App, {
  target: root,
});
