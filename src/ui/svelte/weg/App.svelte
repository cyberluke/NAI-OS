<script lang="ts">
  import { Widget } from "@seelen-ui/lib";
  import { onMount } from "svelte";
  import { debounce } from "lodash";
  import Dock from "./components/Dock.svelte";
  import { windowsState, focused, widgetStatuses } from "./state/windows.svelte.ts";
  import { settingsState, syncWidgetPosition } from "./state/settings.svelte.ts";
  import { dockPopups } from "./dockPopups.svelte.ts";

  const startMenuExes = ["SearchHost.exe", "StartMenuExperienceHost.exe"];

  const topWindowIsFullscreen = $derived(windowsState.topInteractableWindow?.isFullscreen);

  const focusedIsAppsMenu = $derived(
    startMenuExes.some((program) => (focused.value?.exe || "").endsWith(program)) ||
      widgetStatuses.value.some(
        (w) => w.widgetId === "@seelen/apps-menu" && w.webviewWindowId === focused.value?.hwnd,
      ),
  );

  // Keep the anchor alive for the entire explicit popup session. A fullscreen
  // foreground update during pointer traversal is not a dismissal action.
  const showWidget = $derived(dockPopups.isOpen || !topWindowIsFullscreen || focusedIsAppsMenu);
  let prevShowWidget: boolean | undefined = undefined;
  const setWidgetVisibility = debounce(async (value: boolean) => {
    const wasHidden = prevShowWidget === false;
    prevShowWidget = value;
    if (value) {
      await Widget.self.show();
      if (wasHidden) {
        await syncWidgetPosition();
      }
    } else {
      // the dock disappears natively: its popups lose their anchor (lifecycle
      // fact, not a pointer/focus dismissal)
      dockPopups.dismissAll("dock-hidden");
      await Widget.self.hide();
    }
  }, 100);

  $effect(() => {
    if (settingsState.isReady) {
      setWidgetVisibility(showWidget);
    }
  });

  onMount(() => {
    Widget.self.ready({ show: false }).then(() => {
      settingsState.isReady = true;
    });
  });
</script>

<Dock startMenuOpen={focusedIsAppsMenu} />
