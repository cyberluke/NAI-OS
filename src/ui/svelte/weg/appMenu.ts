import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
import type { ContextMenu, ContextMenuItem, UserAppWindow, WidgetId } from "@seelen-ui/lib/types";
import { terminalBus, TerminalCommand } from "@nai/terminal-bus";
import type { AppOrFileWegItem } from "./types.ts";
import { dockStateActions } from "./state/items.svelte.ts";
import { fullSettings } from "./state/settings.svelte.ts";
import { naiRegistry } from "./state/naiRegistry.svelte.ts";
import { iconPackManager } from "libs/ui/svelte/components/Icon/index.ts";
import { prefersDarkColorScheme } from "libs/ui/svelte/runes/DarkMode.svelte.ts";

const identifier = crypto.randomUUID();
const onAppMenuClick = "weg::app_menu_click";

let pendingAppItem: AppOrFileWegItem | null = null;
let pendingAppWindows: UserAppWindow[] = [];

Widget.self.webview.listen(onAppMenuClick, ({ payload }) => {
  const { key } = payload as { key: string };
  const item = pendingAppItem;
  const windows = pendingAppWindows;
  if (!item) return;

  if (key === "unpin") {
    if (windows.length) {
      dockStateActions.unpinApp(item.id);
    } else {
      dockStateActions.remove(item.id);
    }
  } else if (key === "pin") {
    dockStateActions.pinApp(item.id);
  } else if (key === "run") {
    launchItem(item, false);
  } else if (key === "open_location") {
    invoke(SeelenCommand.SelectFileOnExplorer, { path: item.path });
  } else if (key === "run_as") {
    launchItem(item, true);
  } else if (key === "copy_hwnd") {
    navigator.clipboard.writeText(JSON.stringify(windows.map((w) => w.hwnd.toString(16))));
  } else if (key === "close") {
    windows.forEach((w) => invoke(SeelenCommand.WegCloseApp, { hwnd: w.hwnd }));
  } else if (key === "kill") {
    windows.forEach((w) => invoke(SeelenCommand.WegKillApp, { hwnd: w.hwnd }));
  } else if (key === "edit_app_icon") {
    const entry = iconPackManager.value.getIconEntry({ path: item.path, umid: item.umid });
    invoke(SeelenCommand.TriggerWidget, {
      payload: {
        id: "@seelen/icon-editor" as WidgetId,
        customArgs: { entry },
      },
    });
  }
});

export function getUserApplicationContextMenu(
  t: (key: string) => string,
  item: AppOrFileWegItem,
  windows: UserAppWindow[],
): ContextMenu {
  pendingAppItem = item;
  pendingAppWindows = windows;

  const items: ContextMenuItem[] = [];

  if (!item.preventPinning) {
    if (item.pinned) {
      items.push({
        type: "Item",
        key: "unpin",
        icon: "RiUnpinLine",
        label: t("app_menu.unpin"),
        callbackEvent: onAppMenuClick,
      });
    } else {
      items.push({
        type: "Item",
        key: "pin",
        icon: "RiPushpinLine",
        label: t("app_menu.pin"),
        callbackEvent: onAppMenuClick,
      });
    }
    items.push({ type: "Separator" });
  }

  // A PWA is an installed app, not the browser executable that hosts it:
  // show its own artwork and keep the desktop-only actions (file location,
  // run as admin, icon editing by exe path) off a process it does not own.
  const isPwa = !!item.appKey;
  const pwaApp = isPwa ? naiRegistry.byId(item.appKey) : null;
  const foundIcon = iconPackManager.value.getIcon({ path: item.path, umid: item.umid });
  const iconSrc = pwaApp
    ? naiRegistry.iconOf(pwaApp)
    : (prefersDarkColorScheme.value ? foundIcon?.dark : foundIcon?.light) || foundIcon?.base;

  items.push({
    type: "Item",
    key: "run",
    icon: iconSrc ?? "IoOpenOutline",
    label: item.displayName,
    callbackEvent: onAppMenuClick,
  });

  if (!isPwa) {
    items.push(
      {
        type: "Item",
        key: "open_location",
        icon: "MdOutlineMyLocation",
        label: t("app_menu.open_file_location"),
        callbackEvent: onAppMenuClick,
      },
      {
        type: "Item",
        key: "run_as",
        icon: "MdOutlineAdminPanelSettings",
        label: t("app_menu.run_as"),
        callbackEvent: onAppMenuClick,
      },
      {
        type: "Item",
        key: "edit_app_icon",
        icon: "RiEditBoxLine",
        label: t("app_menu.edit_app_icon"),
        callbackEvent: onAppMenuClick,
      },
    );
  }

  if (windows.length) {
    items.push({ type: "Separator" });

    if (fullSettings.value.devTools) {
      items.push({
        type: "Item",
        key: "copy_hwnd",
        icon: "AiOutlineCopy",
        label: t("app_menu.copy_handles"),
        callbackEvent: onAppMenuClick,
      });
    }

    items.push({
      type: "Item",
      key: "kill",
      icon: "MdOutlineDangerous",
      label: windows.length > 1 ? t("app_menu.kill_multiple") : t("app_menu.kill"),
      callbackEvent: onAppMenuClick,
      danger: true,
    });

    items.push({
      type: "Item",
      key: "close",
      icon: "BiWindowClose",
      label: windows.length > 1 ? t("app_menu.close_multiple") : t("app_menu.close"),
      callbackEvent: onAppMenuClick,
      danger: true,
    });
  }

  return { identifier, items };
}

export async function launchItem(item: AppOrFileWegItem, elevated: boolean) {
  // Provider-owned apps (installed PWAs) must launch through the provider's
  // install record. Executing the stored browser command would open a normal
  // browser window instead of the PWA; elevation is meaningless for the CDP
  // path, so it is ignored here.
  if (item.appKey) {
    try {
      return await terminalBus.invoke(TerminalCommand.NaiLaunch, { id: item.appKey });
    } catch {
      // Provider offline or the key is the AUMID fallback: the Start Menu
      // shortcut can still be activated by its exact AUMID. This opens the
      // PWA, whereas the stored relaunch command may be the host browser.
      if (item.umid) {
        return invoke(SeelenCommand.WegRunOnMonitor, {
          monitorId: Widget.getCurrent().decoded.monitorId!,
          program: `shell:AppsFolder\\${item.umid}`,
          args: null,
          workingDir: null,
          elevated: false,
        });
      }
    }
  }
  if (item.relaunch) {
    return invoke(SeelenCommand.WegRunOnMonitor, {
      monitorId: Widget.getCurrent().decoded.monitorId!,
      program: item.relaunch.command,
      args: item.relaunch.args,
      workingDir: item.relaunch.workingDir,
      elevated,
    });
  }

  const hasRealExe = Boolean(
    item.path && !/^shell:AppsFolder\\/i.test(item.path) && /\.(exe|bat|cmd|msc|lnk)$/i.test(item.path),
  );
  return invoke(SeelenCommand.WegRunOnMonitor, {
    monitorId: Widget.getCurrent().decoded.monitorId!,
    program: (elevated && hasRealExe) || !item.umid ? item.path : `shell:AppsFolder\\${item.umid}`,
    args: null,
    workingDir: null,
    elevated,
  });
}
