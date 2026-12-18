import { invoke, PluginList, SeelenCommand, SeelenEvent, Settings, subscribe, Widget } from "@seelen-ui/lib";
import type { UserAppWindowColors } from "@seelen-ui/lib/types";
import { lazyRune } from "libs/ui/svelte/utils";
import { npilot } from "./npilot.svelte.ts";

export const currentMonitorId = Widget.getCurrent().decoded.monitorId!;

export const virtualDesktops = lazyRune(() => invoke(SeelenCommand.StateGetVirtualDesktops));
subscribe(SeelenEvent.VirtualDesktopsChanged, virtualDesktops.setByPayload);

export const monitors = lazyRune(() => invoke(SeelenCommand.SystemGetMonitors));
subscribe(SeelenEvent.SystemMonitorsChanged, monitors.setByPayload);

export const players = lazyRune(() => invoke(SeelenCommand.GetMediaSessions));
subscribe(SeelenEvent.MediaSessions, players.setByPayload);

export const notifications = lazyRune(() => invoke(SeelenCommand.GetNotifications));
subscribe(SeelenEvent.Notifications, notifications.setByPayload);

export const mousePos = lazyRune(async () => {
  const [x, y] = await invoke(SeelenCommand.GetMousePosition);
  return { x, y };
});
subscribe(SeelenEvent.GlobalMouseMove, ({ payload: [x, y] }) => {
  mousePos.value = { x, y };
});

export const settings = lazyRune(() => Settings.getAsync());
Settings.onChange((s) => (settings.value = s));

export const selfWinId = lazyRune(() => invoke(SeelenCommand.GetSelfWindowId));

export const interactables = lazyRune(() => invoke(SeelenCommand.GetUserAppWindows));
subscribe(SeelenEvent.UserAppWindowsChanged, interactables.setByPayload);

export const previews = lazyRune(() => invoke(SeelenCommand.GetUserAppWindowsPreviews));
// Backend broadcasts per-window capture deltas; merge into the local cache.
// Deltas arriving before `init()` are buffered (reading `.value` early throws)
// and merged over the fetched map after it.
const previewsDuringInit: Record<number, any> = {};
subscribe(SeelenEvent.UserAppWindowsPreviewsChanged, ({ payload }) => {
  if (previews.isInitialized()) {
    previews.value = { ...previews.value, ...payload };
  } else {
    Object.assign(previewsDuringInit, payload);
  }
});

export const windowsColors = lazyRune<Record<number, UserAppWindowColors>>(
  () => invoke(SeelenCommand.GetUserAppWindowsColors),
);
const windowsColorsDuringInit: Record<number, any> = {};
subscribe(SeelenEvent.UserAppWindowsColorsChanged, ({ payload }) => {
  if (windowsColors.isInitialized()) {
    windowsColors.value = { ...windowsColors.value, ...payload };
  } else {
    Object.assign(windowsColorsDuringInit, payload);
  }
});

export const focused = lazyRune(() => invoke(SeelenCommand.GetFocusedApp));

export const widgetStatuses = lazyRune(() => invoke(SeelenCommand.DebugGetWidgetsStatuses));
subscribe(SeelenEvent.WidgetDebugInfoChanged, widgetStatuses.setByPayload);

export const wegItems = lazyRune(() => invoke(SeelenCommand.StateGetWegItems));

export const plugins = lazyRune(async () => (await PluginList.getAsync()).forCurrentWidget());
PluginList.onChange((list) => {
  plugins.value = list.forCurrentWidget();
});

void npilot.init();

await Promise.all([
  virtualDesktops.init(),
  monitors.init(),
  players.init(),
  notifications.init(),
  mousePos.init(),
  settings.init(),
  selfWinId.init(),
  focused.init(),
  widgetStatuses.init(),
  wegItems.init(),
  plugins.init(),
]);

// The apps-manager-backed runes are the slow ones: window enumeration on
// first access and per-window thumbnail captures can take tens of seconds on
// loaded sessions. The dock must paint immediately; windows/previews/colors
// fill in as the backend answers. Consumers null-guard these values.
void Promise.all([interactables.init(), previews.init(), windowsColors.init()]).then(() => {
  // merge deltas that raced the initial fetches (see *DuringInit buffers above)
  if (Object.keys(previewsDuringInit).length > 0) {
    previews.value = { ...previews.value, ...previewsDuringInit };
  }
  if (Object.keys(windowsColorsDuringInit).length > 0) {
    windowsColors.value = { ...windowsColors.value, ...windowsColorsDuringInit };
  }
});
