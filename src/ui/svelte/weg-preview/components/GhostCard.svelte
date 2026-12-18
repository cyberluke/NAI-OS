<script lang="ts">
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import type { MonitorId } from "@seelen-ui/lib/types";
  import { MissingIcon } from "libs/ui/svelte/components/Icon/index.ts";
  import { previewState, type GhostCard as Ghost } from "../state.svelte.ts";
  import PinButton from "./PinButton.svelte";

  interface Props {
    ghost: Ghost;
    radius: number;
    showTitles: boolean;
    titleLines: string;
    /** layout-model card box (see CardItem) */
    cardWidth: number;
    cardHeight: number;
  }

  let { ghost, radius, showTitles, titleLines, cardWidth, cardHeight }: Props = $props();

  const pin = $derived(previewState.pinForKey(ghost.pinKey));
  let pressedSessionId: string | null = null;

  // Ghost = persisted activity window that is NOT running: the card is faded
  // and acts as a launch button (best-effort relaunch from captured info).
  function launch(event?: MouseEvent): void {
    const sessionId = event?.detail === 0 ? previewState.session : pressedSessionId;
    pressedSessionId = null;
    if (!sessionId || sessionId !== previewState.session) return;
    const relaunch = ghost.relaunch;
    if (!relaunch?.command) return;
    if (previewState.sourceMonitorId) {
      invoke(SeelenCommand.WegRunOnMonitor, {
        program: relaunch.command,
        args: (relaunch.args ?? null) as never,
        workingDir: (relaunch.workingDir ?? null) as never,
        elevated: false,
        monitorId: previewState.sourceMonitorId as MonitorId,
      }).catch(() => {});
    } else {
      invoke(SeelenCommand.Run, {
        program: relaunch.command,
        args: (relaunch.args ?? null) as never,
        workingDir: (relaunch.workingDir ?? null) as never,
        elevated: false,
      }).catch(() => {});
    }
    // explicit in-preview click: hide and report the closed session to the
    // dock so its hard-gated popup state machine returns to Closed
    void previewState.dismiss(sessionId, "preview-card-click").catch(console.error);
  }
</script>

<div
  role="button"
  tabindex="0"
  class="weg-item-preview weg-item-preview-ghost"
  style="border-radius: {radius}px; width: {cardWidth}px; height: {cardHeight}px;"
  data-title-lines={titleLines}
  data-title={ghost.title}
  onclick={launch}
  onpointerdown={(event) => { if (event.button === 0) pressedSessionId = previewState.session; }}
  onpointercancel={() => { pressedSessionId = null; }}
  onkeypress={() => {}}
>
  {#if showTitles}
    <div class="weg-item-preview-topbar">
      <div class="weg-item-preview-title" title={ghost.title}>
        {ghost.title}
      </div>
    </div>
  {/if}
  <div
    class="weg-item-preview-image-container"
    style="border-radius: {radius}px;"
  >
    <MissingIcon class="weg-item-no-preview" />
    <PinButton pinKey={ghost.pinKey ?? undefined} pinTitle={ghost.title} {pin} onBleed={launch} />
  </div>
</div>

<style>
  .weg-item-preview-ghost {
    position: relative;
  }
</style>
