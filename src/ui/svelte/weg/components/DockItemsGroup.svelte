<script lang="ts">
  import type { UserAppWindow } from "@seelen-ui/lib/types";
  import type { SwItem } from "../types.ts";
  import DraggableItem from "./DraggableItem.svelte";
  import WegItemSwitch from "./WegItemSwitch.svelte";
  import NpilotPill from "./NpilotPill.svelte";
  // Predictive Dock — temporary predicted-window item (2026-10-27): rendered
  // next to the grouped icon that owns the predicted window.
  import PredictedWindowItem from "./items/PredictedWindowItem.svelte";

  interface Props {
    id: string;
    items: SwItem[];
    itemIndexById: Map<string, number>;
    allWindows?: UserAppWindow[];
    /** Render the Ask N-Pilot field right after the first icon (the launcher/
     * start button) of this group, before the first app icon. */
    composerAfterFirst?: boolean;
    /** A specific predicted window to surface next to its grouped icon. */
    predictedWindow?: UserAppWindow | null;
  }

  let { id, items, itemIndexById, allWindows, composerAfterFirst = false, predictedWindow = null }: Props =
    $props();

  // Only step after `items[0]` when the leading slot is a launcher/plugin icon
  // in the left group (e.g. `@default/weg-start-menu`). On the right group,
  // place the pill BEFORE any trash-bin plugin so it sits before Trash, not after.
  const trashIndex = $derived(
    id === "right" ? items.findIndex((it) => it.id.toLowerCase().includes("trash")) : -1,
  );
  const pillAfterFirstItem = $derived(
    composerAfterFirst && id === "left" && items[0]?.type === "Plugin",
  );
  const pillBeforeTrash = $derived(composerAfterFirst && id === "right" && trashIndex >= 0);
  const pillBeforeItems = $derived(
    composerAfterFirst && !pillAfterFirstItem && !pillBeforeTrash,
  );
</script>

<div class="weg-items-{id}">
  {#if pillBeforeItems}
    <NpilotPill />
  {/if}
  {#each items as item, i (item.id)}
    {#if pillBeforeTrash && i === trashIndex}
      <NpilotPill />
    {/if}
    {#if pillAfterFirstItem && i === 0}
      <DraggableItem {item} index={itemIndexById.get(item.id) ?? 0}>
        <WegItemSwitch {item} {allWindows} />
      </DraggableItem>
      <NpilotPill />
    {:else}
      <DraggableItem {item} index={itemIndexById.get(item.id) ?? 0}>
        <WegItemSwitch {item} {allWindows} />
      </DraggableItem>
    {/if}
    {#if predictedWindow && i === 0}
      <!-- SD-override: insert the temp predicted-window item right after the
           first icon (the group's own icon) so it sits next to its group. -->
      <PredictedWindowItem window={predictedWindow} />
    {/if}
  {/each}
  {#if predictedWindow && items.length === 0}
    <PredictedWindowItem window={predictedWindow} />
  {/if}
</div>