<script lang="ts">
  import { Widget } from "@seelen-ui/lib";
  import { DragDropProvider } from "@dnd-kit/svelte";
  import { onDestroy } from "svelte";
  import { createDragDropManager } from "libs/ui/dnd";
  import { moveTrayItem, trayItems } from "./state.svelte.ts";
  import TrayItem from "./TrayItem.svelte";

  $effect(() => {
    Widget.getCurrent().ready();
  });

  // Workaround for https://github.com/clauderic/dnd-kit/issues/2112
  const manager = createDragDropManager();
  onDestroy(() => manager.destroy());
</script>

<div class={["slu-std-popover", "system-tray"]}>
  <DragDropProvider
    {manager}
    onDragOver={(event) => {
      const { source, target } = event.operation;
      if (source && target && source.id !== target.id) {
        moveTrayItem(source.id as string, target.id as string);
      }
    }}
  >
    {#each trayItems() as { key, icon }, idx (key)}
      <TrayItem item={icon} sortId={key} {idx} />
    {/each}
  </DragDropProvider>
</div>