<script lang="ts">
  import { onDestroy } from "svelte";
  import { HARDCODED_SEPARATOR_LEFT, HARDCODED_SEPARATOR_RIGHT } from "../../state/items.svelte.ts";
  import { settingsState } from "../../state/settings.svelte.ts";
  import { getMenuForItem } from "../../generalMenu.ts";
  import { dockPopups } from "../../dockPopups.svelte.ts";
  import { t } from "../../i18n/index.ts";
  import type { SeparatorWegItem } from "../../types.ts";

  interface Props {
    item: SeparatorWegItem;
  }

  let { item }: Props = $props();

  const isSeparator1 = $derived(item.id === HARDCODED_SEPARATOR_LEFT.id);
  const isSeparator2 = $derived(item.id === HARDCODED_SEPARATOR_RIGHT.id);

  // owner identity of this item for the dock popup hard gate
  const ownerKey = crypto.randomUUID();
  onDestroy(() => dockPopups.releaseOwner(ownerKey));

  function onContextMenu(e: MouseEvent) {
    if (isSeparator1 || isSeparator2) return;
    e.stopPropagation();
    const alignX = settingsState.popupAlignX;
    const alignY = settingsState.popupAlignY;
    dockPopups.openContextMenu(ownerKey, { ...getMenuForItem($t, item), alignX, alignY });
  }
</script>

<div
  role="menuitem"
  tabindex="0"
  class="weg-separator"
  class:visible={!isSeparator1 && !isSeparator2}
  oncontextmenu={onContextMenu}
  onkeypress={() => {}}
></div>

<style>
  .weg-separator {
    opacity: 0;
    position: relative;

    &.visible {
      opacity: 1;
    }
  }

  :global(.vertical) {
    .weg-separator {
      width: var(--config-item-size);

      &.visible::after {
        content: "";
        position: absolute;
        left: 0;
        right: 0;
        top: calc(var(--config-space-between-items) / -2);
        bottom: calc(var(--config-space-between-items) / -2);
      }
    }
  }

  :global(.horizontal) {
    .weg-separator {
      height: var(--config-item-size);

      &.visible::after {
        content: "";
        position: absolute;
        top: 0;
        bottom: 0;
        left: calc(var(--config-space-between-items) / -2);
        right: calc(var(--config-space-between-items) / -2);
      }
    }
  }
</style>
