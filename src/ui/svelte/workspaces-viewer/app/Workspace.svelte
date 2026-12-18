<script lang="ts">
  import type { DesktopWorkspace } from "@seelen-ui/lib/types";
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import { Icon } from "libs/ui/svelte/components/Icon";
  import { Wallpaper } from "libs/ui/svelte/components/Wallpaper";
  import { state as store } from "../state.svelte";
  import { createDroppable } from "@dnd-kit/svelte";

  interface Props {
    row: number;
    column: number;
    workspace: DesktopWorkspace;
    active: boolean;
    viewing: boolean;
    enterDelayMs?: number;
    onHover: () => void;
  }

  let { workspace, row, column, active, viewing, enterDelayMs = 0, onHover }: Props = $props();

  const wallpaper = $derived(store.findWallpaper(workspace.wallpaper));

  let workspaceName = $state("");

  $effect(() => {
    workspaceName = workspace.name || "";
  });

  const droppable = createDroppable({
    get id() {
      return workspace.id;
    },
  });

  async function switchWorkspace() {
    if (active) return;
    await Widget.self.hide();
    await invoke(SeelenCommand.SwitchWorkspace, {
      workspaceId: workspace.id,
    });
  }

  async function destroyWorkspace(e: MouseEvent) {
    e.stopPropagation();
    await invoke(SeelenCommand.DestroyWorkspace, {
      workspaceId: workspace.id,
    });
  }

  async function handleNameChange() {
    const newName = workspaceName.trim();
    if (newName === (workspace.name || "")) return;
    try {
      await invoke(SeelenCommand.RenameWorkspace, {
        workspaceId: workspace.id,
        name: newName || null,
      });
    } catch (error) {
      console.error("Failed to rename workspace:", error);
      workspaceName = workspace.name || "";
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
    if (e.key === "Enter") {
      handleNameChange();
    } else if (e.key === "Escape") {
      workspaceName = workspace.name || "";
    }
  }
</script>

<div
  {@attach droppable.attach}
  class="workspace"
  class:workspace-active={active}
  class:workspace-viewing={viewing}
  class:workspace-drop-target={droppable.isDropTarget}
  style:--enter-delay={`${enterDelayMs}ms`}
  role="button"
  tabindex="0"
  onmouseenter={onHover}
  onclick={(e) => {
    e.stopPropagation();
    switchWorkspace();
  }}
  onkeydown={(e) => {
    if (e.key === "Enter" || e.key === " ") {
      switchWorkspace();
    }
  }}
>
  <div class="workspace-header">
    <input
      type="text"
      bind:value={workspaceName}
      data-skin="transparent"
      class="workspace-name-input"
      placeholder={`Workspace ${row}.${column}`}
      onblur={handleNameChange}
      onkeydown={handleKeyDown}
      onclick={(e) => e.stopPropagation()}
    />
    <button data-skin="transparent" onclick={destroyWorkspace}>
      <Icon iconName="TbX" />
    </button>
  </div>

  <div class="workspace-preview">
    <Wallpaper definition={wallpaper} static muted />
  </div>
</div>

<style>
  .workspace-preview {
    position: relative;
  }

  :global(.workspaces-viewer .monitor .workspaces) .workspace {
    --workspace-rest-transform: scale3d(1, 1, 1);
    transform: var(--workspace-rest-transform);
    transform-origin: center center;
    transition:
      transform 180ms cubic-bezier(0.22, 1, 0.36, 1),
      opacity 180ms ease-out;
  }

  :global(.workspaces-viewer .monitor .workspaces) .workspace.workspace-viewing {
    --workspace-rest-transform: scale3d(1.05, 1.05, 1);
  }

  :global(.workspaces-viewer .monitor .workspaces) .workspace:hover {
    --workspace-rest-transform: scale3d(1.04, 1.04, 1);
    will-change: transform;
  }

  :global(.workspaces-viewer .monitor .workspaces) .workspace.workspace-viewing:hover {
    --workspace-rest-transform: scale3d(1.06, 1.06, 1);
  }

  :global(.workspaces-viewer .monitor .workspaces) .workspace.workspace-drop-target {
    --workspace-rest-transform: scale3d(1.06, 1.06, 1);
    will-change: transform;
  }

  :global(.workspaces-viewer .monitor .workspaces) .workspace:active,
  :global(.workspaces-viewer .monitor .workspaces) .workspace.workspace-viewing:active {
    --workspace-rest-transform: scale3d(0.985, 0.985, 1);
  }

  :global(.workspaces-viewer:not(.is-open) .monitor .workspaces) .workspace {
    opacity: 0;
    transform: scale3d(0.92, 0.92, 1);
    animation: none;
    transition: none;
  }

  :global(.workspaces-viewer.is-open .monitor .workspaces) .workspace {
    animation: workspace-enter 220ms cubic-bezier(0.22, 1, 0.36, 1) var(--enter-delay, 0ms)
      backwards;
  }

  @keyframes workspace-enter {
    0% {
      opacity: 0;
      transform: scale3d(0.92, 0.92, 1);
    }
    100% {
      opacity: 1;
      transform: var(--workspace-rest-transform, scale3d(1, 1, 1));
    }
  }

  @media (prefers-reduced-motion: reduce) {
    :global(.workspaces-viewer .monitor .workspaces) .workspace {
      transition: none;
    }

    :global(.workspaces-viewer.is-open .monitor .workspaces) .workspace {
      animation: none;
    }
  }
</style>