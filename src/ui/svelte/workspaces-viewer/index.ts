import { mount } from "svelte";
import App from "./app.svelte";
import { state } from "./state.svelte";
import { Widget } from "@seelen-ui/lib";

import "@seelen-ui/lib/styles/reset.css";

const widget = Widget.getCurrent();
await widget.init({ normalizeDevicePixelRatio: true });

widget.onTrigger(async () => {
  if (await widget.window.isVisible()) {
    widget.hide();
  } else {
    await widget.show();
    state.markOpen();
    await widget.focus();
  }
});

const root = document.getElementById("root")!;
mount(App, {
  target: root,
});
