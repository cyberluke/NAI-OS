<script lang="ts">
  import Window from "./Window.svelte";
  import Workspace from "./Workspace.svelte";
  import { state as store } from "../state.svelte";
  import type { PhysicalMonitor } from "@seelen-ui/lib/types";
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import { Icon } from "libs/ui/svelte/components/Icon";
  import { Wallpaper } from "libs/ui/svelte/components/Wallpaper";
  import { DragDropProvider, DragOverlay } from "@dnd-kit/svelte";
  import { onDestroy } from "svelte";
  import { createDragDropManager } from "libs/ui/dnd";

  const { monitor }: { monitor: PhysicalMonitor } = $props();

  // Workaround for https://github.com/clauderic/dnd-kit/issues/2112
  const manager = createDragDropManager();
  onDestroy(() => manager.destroy());

  const width = $derived((monitor.rect.right - monitor.rect.left) / monitor.scaleFactor);
  const height = $derived((monitor.rect.bottom - monitor.rect.top) / monitor.scaleFactor);

  const vdMonitor = $derived(store.workspaces.monitors[monitor.id]);
  const activeWorkspaceId = $derived(vdMonitor?.active_workspace);
  const columns = $derived(vdMonitor?.workspaces[0]?.length || 1);
  const totalWorkspaces = $derived(
    vdMonitor?.workspaces.reduce((acc, row) => acc + row.length, 0) ?? 0,
  );

  let viewingWorkspaceId: string | undefined = $state(undefined);

  $effect(() => {
    viewingWorkspaceId = activeWorkspaceId;
  });

  const viewingWorkspace = $derived(
    vdMonitor?.workspaces.flat().find((w) => w.id === viewingWorkspaceId),
  );

  const activeWallpaper = $derived(store.findWallpaper(viewingWorkspace?.wallpaper));

  function createWorkspace(e: MouseEvent) {
    e.stopPropagation();
    invoke(SeelenCommand.CreateWorkspace, { monitorId: monitor.id });
  }
  
  function createWorkspaceRow(e: MouseEvent) {
    e.stopPropagation();
    invoke(SeelenCommand.CreateWorkspaceRow, { monitorId: monitor.id });
  }
</script>

<DragDropProvider
  {manager}
  onDragEnd={(event) => {
    const { source, target } = event.operation;
    if (!source || !target) return;
    const hwnd = source.id as number;
    const workspaceId = target.id as string;
    if (viewingWorkspaceId === workspaceId) return;
    invoke(SeelenCommand.MoveWindowToWorkspace, { hwnd, workspaceId });
  }}
>
  <div
    class="monitor"
    style:position="fixed"
    style:left={monitor.rect.left + "px"}
    style:top={monitor.rect.top + "px"}
    style:width={width + "px"}
    style:height={height + "px"}
    style:transform={`scale(${monitor.scaleFactor})`}
    style:transform-origin="left top"
  >
    <div class="active-wallpaper">
      <Wallpaper definition={activeWallpaper} static muted />
    </div>

    {#if vdMonitor}
      <div
        class="workspaces"
        role="grid"
        style:--column-count={`${vdMonitor.workspaces[0]?.length || 1}`}
        style:--row-count={`${vdMonitor.workspaces.length}`}
      >
        {#each vdMonitor.workspaces as row, rowIndex}
          {#each row as workspace, columnIndex (workspace.id)}
            {@const cardIndex = rowIndex * columns + columnIndex}
            <Workspace
              active={vdMonitor.active_workspace === workspace.id}
              viewing={viewingWorkspaceId === workspace.id}
              {workspace}
              row={rowIndex + 1}
              column={columnIndex + 1}
              enterDelayMs={Math.min(cardIndex * 24, 144)}
              onHover={() => {
                viewingWorkspaceId = workspace.id;
              }}
            />
          {/each}
        {/each}

        <button
          class="add-workspace-column"
          style:--enter-delay={`${Math.min(totalWorkspaces * 24, 144)}ms`}
          onclick={createWorkspace}
        >
          <Icon iconName="IoAdd" />
        </button>

        <button
          class="add-workspace-row"
          style:--enter-delay={`${Math.min(totalWorkspaces * 24, 144)}ms`}
          onclick={createWorkspaceRow}
        >
          <Icon iconName="IoAdd" />
        </button>
      </div>
    {/if}

    {#if viewingWorkspace}
      <div class="windows">
        {#each viewingWorkspace.windows as hwnd, windowIndex (hwnd)}
          <Window {hwnd} enterDelayMs={Math.min(windowIndex * 20, 100)} />
        {/each}
      </div>
    {/if}

    <DragOverlay dropAnimation={null}>
      {#snippet children(source)}
        <Window hwnd={source.id as number} overlay />
      {/snippet}
    </DragOverlay>
  </div>
</DragDropProvider>

<style>
  :global(.workspaces-viewer .monitor .workspaces) .add-workspace-column,
  :global(.workspaces-viewer .monitor .workspaces) .add-workspace-row {
    transform: scale3d(1, 1, 1);
    transform-origin: center center;
    transition:
      transform 180ms cubic-bezier(0.22, 1, 0.36, 1),
      opacity 180ms ease-out;
  }

  :global(.workspaces-viewer .monitor .workspaces) .add-workspace-column:hover,
  :global(.workspaces-viewer .monitor .workspaces) .add-workspace-row:hover {
    transform: scale3d(1.03, 1.03, 1);
  }

  :global(.workspaces-viewer .monitor .workspaces) .add-workspace-column:active,
  :global(.workspaces-viewer .monitor .workspaces) .add-workspace-row:active {
    transform: scale3d(0.97, 0.97, 1);
  }

  :global(.workspaces-viewer:not(.is-open) .monitor .workspaces) .add-workspace-column,
  :global(.workspaces-viewer:not(.is-open) .monitor .workspaces) .add-workspace-row {
    opacity: 0;
    transform: scale3d(0.92, 0.92, 1);
    animation: none;
    transition: none;
  }

  :global(.workspaces-viewer.is-open .monitor .workspaces) .add-workspace-column,
  :global(.workspaces-viewer.is-open .monitor .workspaces) .add-workspace-row {
    animation: add-workspace-enter 220ms cubic-bezier(0.22, 1, 0.36, 1) var(--enter-delay, 0ms)
      backwards;
  }

  @keyframes add-workspace-enter {
    0% {
      opacity: 0;
      transform: scale3d(0.92, 0.92, 1);
    }
    100% {
      opacity: 1;
      transform: scale3d(1, 1, 1);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    :global(.workspaces-viewer .monitor .workspaces) .add-workspace-column,
    :global(.workspaces-viewer .monitor .workspaces) .add-workspace-row {
      transition: none;
    }

    :global(.workspaces-viewer.is-open .monitor .workspaces) .add-workspace-column,
    :global(.workspaces-viewer.is-open .monitor .workspaces) .add-workspace-row {
      animation: none;
    }
  }
</style>
