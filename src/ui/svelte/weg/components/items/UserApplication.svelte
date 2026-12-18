<script lang="ts">
  import { WegTemporalItemsVisibility, type UserAppWindow } from "@seelen-ui/lib/types";
  import type { AppOrFileWegItem } from "../../types.ts";
  import { settingsState } from "../../state/settings.svelte.ts";
  import { currentMonitorId } from "../../state/getters.svelte.ts";
  import { interactables, getWindowsForItem } from "../../state/windows.svelte.ts";
  import { isHorizontalDockSide } from "../../state/geometry.ts";
  import UserApplicationItem from "./UserApplicationItem.svelte";

  interface Props {
    item: AppOrFileWegItem;
    isOverlay?: boolean;
    allWindows?: UserAppWindow[];
  }

  let { item, isOverlay = false, allWindows }: Props = $props();

  const settings = $derived(settingsState.value as any);
  const resolvedAllWindows = $derived(allWindows ?? interactables.value ?? []);
  const visibleWindowPool = $derived(
    settings?.temporalItemsVisibility === WegTemporalItemsVisibility.OnMonitor
      ? resolvedAllWindows.filter((w) => w.monitor === currentMonitorId)
      : resolvedAllWindows,
  );
  const windows = $derived(getWindowsForItem(item, visibleWindowPool));
  const showAsSeparatedItems = $derived(settings?.splitWindows);
  // Orientation is the single layout source: left/right docks flow the split
  // items along the vertical primary axis, top/bottom along the horizontal one.
  const horizontal = $derived(isHorizontalDockSide(settingsState.position));
</script>

{#if showAsSeparatedItems && windows.length > 1}
  <div
    class="weg-split-items"
    style="display: flex; flex-direction: {horizontal ? "row" : "column"}; align-items: center; gap: {settings?.spaceBetweenItems ?? 0}px;"
  >
    {#each windows as win (win.hwnd)}
      <UserApplicationItem {item} {isOverlay} windows={[win]} allWindows={resolvedAllWindows} />
    {/each}
  </div>
{:else}
  <UserApplicationItem {item} {isOverlay} {windows} allWindows={resolvedAllWindows} />
{/if}
