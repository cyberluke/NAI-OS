import { getRootContainer } from "libs/ui/react/utils/index.ts";
import { createRoot } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { HashRouter } from "react-router";
import { Widget } from "@seelen-ui/lib";
import { LogicalSize } from "@seelen-ui/lib/tauri";

import { App } from "./app.tsx";

import i18n from "./i18n/index.ts";

import "./styles/variables.css";
import "@seelen-ui/lib/styles/reset.css";
import "./styles/global.css";
import "./styles/RichText.css";

const { window } = Widget.self;

// Hard backstop against freezing on the splashscreen: hide it on a timer
// regardless of whether/when the React commit completes. If a render error
// aborts the mount, the window will show whatever painted / the ErrorBoundary
// fallback instead of being stuck on the NAIO logo forever.
setTimeout(() => {
  const splash = document.getElementById("splashscreen");
  splash?.classList.add("vanish");
  setTimeout(() => splash?.classList.add("hidden"), 300);
}, 400);

await Promise.all([
  window.setDecorations(false),
  window.setSizeConstraints({ minWidth: 600, minHeight: 400 }),
  window.setSize(new LogicalSize(800, 500)),
]);
await window.center();

// The settings widget is `lazy: true` — initialize, register the trigger
// listener, and signal ready({ show: false }) BEFORE revealing the window so
// decorations(false), size, and centering always settle before any show().
await Widget.self.init({ useThemes: false });

Widget.self.onTrigger((payload) => {
  // A lazy/hidden window must be revealed with show(), not assumed visible.
  void window.show();
  void window.unminimize();
  void window.setFocus();
  void window.setAlwaysOnTop(true);
  void window.setAlwaysOnTop(false);
  const route = payload.customArgs?.["route"] as string | undefined;
  if (route) {
    globalThis.location.hash = route;
  }
});

await Widget.self.ready({ show: false }).catch(() => {});
await window.show();
void Widget.self.show();

const container = getRootContainer();
createRoot(container).render(
  <I18nextProvider i18n={i18n}>
    <HashRouter>
      <App />
    </HashRouter>
  </I18nextProvider>,
);
