import { lazySignal } from "libs/ui/react/utils/LazySignal";
import { invoke, SeelenCommand, SeelenEvent, subscribe, UIColors } from "@seelen-ui/lib";
import { effect, signal } from "@preact/signals";

/// System-state boot is best-effort: a single transient IPC failure
/// (`SystemGetColors`, `SystemGetMonitors`, `GetAutoStartStatus`) must NOT
/// kill the whole settings app at import time. The top-level `await`s below
/// used to reject the module on any one failure, which left the settings
/// window permanently blank (opening from the toolbar/apps-menu "did nothing").
/// Each init is normalized: `LazySignal.value` THROWS if `init()` never applied,
/// so a failed `init()` must also SET the value (marks it initialized) and make
/// `.value` read a sane default instead of throwing everywhere it is consumed.
export const uiColors = lazySignal(() => invoke(SeelenCommand.SystemGetColors));
subscribe(SeelenEvent.ColorsChanged, uiColors.setByPayload);
// Seed a placeholder IMMEDIATELY so any module that reads `uiColors.value`
// during boot (before the async fetch resolves) never throws "LazySignal was
// not initialized" — which otherwise crashed the whole settings app at import
// and left the window hidden. `seedDefault()` (unlike assigning `.value`
// directly) does NOT suppress the fetch result: the real palette from `init()`
// or a `ColorsChanged` event overwrites the placeholder when it arrives.
uiColors.seedDefault({} as never);
void uiColors.init().catch(() => {
  // A failed init keeps the empty placeholder; the signal is already initialized.
});

effect(() => {
  try {
    if (uiColors.value && Object.keys(uiColors.value as object).length) {
      new UIColors(uiColors.value as never).setAsCssVariables();
    }
  } catch {
    // Never let a single theme-application failure blank the settings app.
  }
});

export const monitors = lazySignal(() => invoke(SeelenCommand.SystemGetMonitors));
subscribe(SeelenEvent.SystemMonitorsChanged, monitors.setByPayload);
// Same immediate-init guard: `state/mod.ts`'s effect reads `monitors.value`
// synchronously; without an early value it throws before settings can render.
// `seedDefault()` is used so the real monitor list from `init()` still lands.
monitors.seedDefault([] as never);
void monitors.init().catch(() => {});

export const autostart = signal(false);
void invoke(SeelenCommand.GetAutoStartStatus)
  .then((v) => {
    autostart.value = !!v;
  })
  .catch(() => {});
export async function setAutoStart(enabled: boolean) {
  await invoke(SeelenCommand.SetAutoStart, { enabled });
  autostart.value = enabled;
}
