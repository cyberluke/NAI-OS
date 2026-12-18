<script lang="ts">
  /// N-Pilot model-loading equalizer.
  ///
  /// One vertical bar per LUSI model lane (shared NPU slot) — chat (Qwen),
  /// embeddings, rerank (both Qwen NPU), STT (Whisper NPU), vision
  /// (Florence-2). While the LUSI Engine is booting or a model is warming on
  /// first use, the corresponding lane reports running/waiting, so a bar
  /// "lights" and animates up/down like a 1/3-octave equalizer. The bars use
  /// the full available width (the composer's configurable field width) and
  /// scale down to fit ~230px comfortably.
  import type { NpilotLaneStatus } from "../state/npilot.svelte.ts";

  let {
    lanes,
    width,
  }: {
    lanes: NpilotLaneStatus[];
    /// CSS width the equalizer fills (the configurable N-Pilot field width).
    width: number;
  } = $props();

  /// Deliver at most the 5 real model lanes, in a stable visual order.
  const ORDER = ["chat", "embeddings", "rerank", "stt", "vision"] as const;
  const visible = $derived(
    ORDER.map((id) => lanes.find((l) => l.id === id))
      .filter((l): l is NpilotLaneStatus => Boolean(l))
      .slice(0, 5),
  );
  /// Normalized bar width: the handful of bars always fit even at 230px.
  const barCount = $derived(Math.max(visible.length, 1));
  const barWidth = $derived(Math.max(4, (width - 8 - (barCount - 1) * 3) / barCount));
</script>

<div
  class="lusi-equalizer"
  style="width:{width}px; --bar-w:{barWidth}px;"
  data-active={visible.some((l) => l.state === "running")}
  data-loading={visible.length > 0}
  aria-label="LUSI Engine models loading"
>
  {#each visible as lane}
    {@const active = lane.state === "running"}
    {@const waiting = lane.state === "waiting"}
    <span
      class="lusi-lane-slot"
      class:is-running={active}
      class:is-waiting={waiting}
      data-lane={lane.id}
      title={lane.id +
        (lane.device ? ` [${lane.device}]` : "") +
        (waiting ? " (queued)" : active ? " (loading)" : "")}
    >
      {#if lane.device}
        <span class="lusi-device-pill" data-device={lane.device}>{lane.device}</span>
      {/if}
      <span class="lusi-bar" class:is-running={active} class:is-waiting={waiting}></span>
    </span>
  {/each}
</div>

<style>
  .lusi-equalizer {
    display: flex;
    align-items: flex-end;
    gap: 3px;
    height: 22px;
    overflow: hidden;
  }
  .lusi-lane-slot {
    flex: 0 0 var(--bar-w);
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: flex-end;
    gap: 2px;
    height: 100%;
  }
  .lusi-device-pill {
    font-size: 7px;
    line-height: 1;
    font-weight: 700;
    letter-spacing: 0.03em;
    padding: 1px 3px;
    border-radius: 3px;
    color: var(--slu-text-primary, #eef2ff);
    background: color-mix(in oklab, var(--slu-accent-color, oklch(0.72 0.12 280)) 24%, transparent);
    border: 1px solid color-mix(in oklab, var(--slu-accent-color, oklch(0.72 0.12 280)) 40%, transparent);
    white-space: nowrap;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    opacity: 0.72;
  }
  .lusi-lane-slot.is-running .lusi-device-pill {
    opacity: 1;
  }
  .lusi-bar {
    width: 100%;
    height: 2px;
    border-radius: 2px;
    background-color: var(--slu-accent-color, oklch(0.72 0.12 280));
    opacity: 0.18;
    transform-origin: bottom;
    transition: height 180ms ease, opacity 180ms ease;
  }
  .lusi-bar.is-running {
    opacity: 0.95;
    animation: lusi-bounce 620ms ease-in-out infinite;
  }
  .lusi-bar.is-waiting {
    opacity: 0.45;
    animation: lusi-bounce 620ms ease-in-out infinite alternate;
  }
  /* Staggered phase so multiple loading models look like an equalizer, not a
     synced blink. */
  .lusi-lane-slot:nth-child(1) .lusi-bar { animation-delay: 0ms; }
  .lusi-lane-slot:nth-child(2) .lusi-bar { animation-delay: 90ms; }
  .lusi-lane-slot:nth-child(3) .lusi-bar { animation-delay: 180ms; }
  .lusi-lane-slot:nth-child(4) .lusi-bar { animation-delay: 270ms; }
  .lusi-lane-slot:nth-child(5) .lusi-bar { animation-delay: 360ms; }

  @keyframes lusi-bounce {
    0%, 100% { height: 4px; }
    50% { height: 14px; }
  }
</style>
