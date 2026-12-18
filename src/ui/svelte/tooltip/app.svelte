<script lang="ts">
  import { Widget } from "@seelen-ui/lib";
  import { state } from "./state.svelte";

  $effect(() => {
    Widget.getCurrent().ready();
  });
</script>

<div
  class={["slu-std-popover", "tooltip"]}
  class:tooltip-showing={state.phase === "showing"}
  class:tooltip-hiding={state.phase !== "showing"}
  class:tooltip-sparkling={state.phase === "sparkling"}
  class:tooltip-glow-mode={state.mode === "glow"}
>
  {#if state.mode === "glow" && state.glow}
    <!-- Predictive Dock glow surface: rendered in the tooltip's OWN webview
         window, which is separate from the dock webview — so the halo is NOT
         clipped by the dock bounds and can breathe far outside the bar.
         The surface is a centered square (item × 2.6); the dock triggers this
         widget with the item center + Center/Center alignment, so the item
         center == window center == halo center. -->
    {#key state.glow.band}
      <div
        class="pd-glow"
        data-band={state.glow.band}
        style="--pd-glow-item: {state.glow.itemSize}px"
        aria-hidden="true"
      >
        <div class="pd-glow-shimmer"></div>
        <!-- data-band lives on the HALO (the band-specific visuals below are
             `.pd-glow-halo[data-band=...]`) — the parent .pd-glow also keeps
             it for the shimmer/bar intensity rules -->
        <div class="pd-glow-halo" data-band={state.glow.band}></div>
        <div class="pd-glow-bar"></div>
      </div>
    {/key}
  {:else}
    <div class="tooltip-bubble">
      <span class="tooltip-text">{state.text ?? ""}</span>
    </div>

    {#if state.phase === "sparkling"}
      <!-- pd-style exit burst (replaces the old ✦ sparkles): an accent pulse
           ring + a diagonal shimmer sweep — the same visual language as the
           predictive dock halo. -->
      <span class="tooltip-burst-ring" aria-hidden="true"></span>
      <span class="tooltip-burst-sweep" aria-hidden="true"></span>
    {/if}
  {/if}
</div>

<style>
  /* ── Tooltip surface ───────────────────────────────────────────────────
     Refined dark glass: translucent deep surface + backdrop blur, a hairline
     accent-tinted border, medium-weight type. No loud gradients, no wobble. */

  .tooltip.slu-std-popover {
    position: relative;
    width: max-content;
    max-width: 380px;
    margin: 0;
    padding: 14px;
    overflow: visible;
    background-color: transparent;
    box-shadow: none;
    font-size: inherit;
  }

  /* Glow mode carries its own exact-size surface — no popover padding that
     would shift the item center away from the window center. */
  .tooltip.slu-std-popover.tooltip-glow-mode {
    padding: 0;
    max-width: none;
  }

  .tooltip-bubble {
    font-family: "Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI", system-ui, sans-serif;
    font-size: 0.8rem;
    font-weight: 500;
    letter-spacing: 0.015em;
    line-height: 1.4;
    color: oklch(0.96 0.005 265);
    background: oklch(0.145 0.018 265 / 0.92);
    backdrop-filter: blur(18px) saturate(1.3);
    border: 1px solid oklch(from var(--system-accent-color, #4cc2ff) l c h / 0.28);
    border-radius: 8px;
    padding: 7px 13px;
    white-space: pre-line;
    overflow-wrap: anywhere;
    box-shadow:
      0 2px 8px oklch(0 0 0 / 0.35),
      0 10px 28px oklch(0 0 0 / 0.4),
      inset 0 1px 0 oklch(1 0 0 / 0.06);
  }

  .tooltip-text {
    text-shadow: 0 1px 2px oklch(0 0 0 / 0.35);
  }

  /* ── Bubble in: subtle rise + scale (no wobble, no tilt) ─────────────── */

  @keyframes tooltip-bubble-in {
    0% {
      transform: translateY(5px) scale(0.94);
      opacity: 0;
    }
    100% {
      transform: translateY(0) scale(1);
      opacity: 1;
    }
  }

  .tooltip-showing .tooltip-bubble {
    animation: tooltip-bubble-in 190ms cubic-bezier(0.2, 0, 0, 1) both;
    transform-origin: center bottom;
  }

  /* ── Bubble out: quick fade + scale ──────────────────────────────────── */

  @keyframes tooltip-bubble-out {
    0% {
      transform: translateY(0) scale(1);
      opacity: 1;
    }
    100% {
      transform: translateY(2px) scale(0.97);
      opacity: 0;
    }
  }

  .tooltip-hiding .tooltip-bubble {
    animation: tooltip-bubble-out 140ms ease-in both;
    transform-origin: center bottom;
  }

  /* ── pd-style exit burst: accent pulse ring + shimmer sweep ──────────── */

  .tooltip-burst-ring {
    position: absolute;
    left: 50%;
    top: 50%;
    width: 64px;
    height: 64px;
    border-radius: 50%;
    border: 2px solid oklch(from var(--system-accent-color, #4cc2ff) l c h / 0.9);
    box-shadow:
      0 0 14px oklch(from var(--system-accent-color, #4cc2ff) l c h / 0.8),
      inset 0 0 10px oklch(from var(--system-accent-color, #4cc2ff) l c h / 0.5);
    pointer-events: none;
    animation: tooltip-burst-ring 520ms cubic-bezier(0.16, 1, 0.3, 1) both;
  }

  @keyframes tooltip-burst-ring {
    0% {
      transform: translate(-50%, -50%) scale(0.25);
      opacity: 0.95;
    }
    100% {
      transform: translate(-50%, -50%) scale(2.4);
      opacity: 0;
    }
  }

  .tooltip-burst-sweep {
    position: absolute;
    inset: 0;
    border-radius: 8px;
    overflow: hidden;
    pointer-events: none;
    background: linear-gradient(
      105deg,
      transparent 20%,
      oklch(from var(--system-accent-color, #4cc2ff) l c h / 0.35) 50%,
      transparent 80%
    );
    animation: tooltip-burst-sweep 520ms cubic-bezier(0.16, 1, 0.3, 1) both;
  }

  @keyframes tooltip-burst-sweep {
    0% {
      transform: translateX(-130%) skewX(-14deg);
      opacity: 0;
    }
    30% {
      opacity: 1;
    }
    100% {
      transform: translateX(130%) skewX(-14deg);
      opacity: 0;
    }
  }

  /* ══ Predictive Dock glow (rendered outside the dock webview) ══════════
     Mirrors the in-dock halo language (theme weg.scss `// ===== Predictive
     Dock`) but UNCLIPPED: this window is its own transparent webview, so the
     ring, blur and bar can extend far beyond the dock bounds. Strength bands
     (data-band): breath ≥0.25 · halo ≥0.5 · strong ≥0.75 · pulse 1.0. */

  .pd-glow {
    --pd-accent: var(--system-accent-color, #4cc2ff);
    position: relative;
    width: calc(var(--pd-glow-item) * 2.6);
    height: calc(var(--pd-glow-item) * 2.6);
    pointer-events: none;
    opacity: 0;
    transform: scale(0.9);
    animation: pd-glow-in 220ms cubic-bezier(0.2, 0, 0, 1) forwards;
  }

  @keyframes pd-glow-in {
    from {
      opacity: 0;
      transform: scale(0.9);
    }
    to {
      opacity: 1;
      transform: scale(1);
    }
  }

  .tooltip-hiding .pd-glow {
    animation: pd-glow-out 180ms ease-in forwards;
  }

  @keyframes pd-glow-out {
    from {
      opacity: 1;
      transform: scale(1);
    }
    to {
      opacity: 0;
      transform: scale(0.92);
    }
  }

  /* the halo ring: centered on the item, ~1.9× item box, generous blur */
  .pd-glow-halo {
    position: absolute;
    left: 50%;
    top: 50%;
    width: calc(var(--pd-glow-item) * 1.9);
    height: calc(var(--pd-glow-item) * 1.9);
    transform: translate(-50%, -50%);
    border-radius: 30%;
    z-index: 0;

    &::before,
    &::after {
      content: "";
      position: absolute;
      inset: 0;
      border-radius: inherit;
    }

    &::before {
      background:
        radial-gradient(
          circle at 50% 50%,
          transparent 52%,
          oklch(from var(--pd-accent) l c h / 0) 66%,
          oklch(from var(--pd-accent) l c h / 0) 76%,
          transparent 88%
        ),
        radial-gradient(circle at 50% 50%, oklch(from var(--pd-accent) l c h / 0) 0%, transparent 66%);
      box-shadow: inset 0 0 14px oklch(from var(--pd-accent) l c h / 0);
      filter: blur(0px);
    }

    /* one-time shimmer sweep while the pulse lands */
    &::after {
      background: linear-gradient(
        105deg,
        transparent 30%,
        oklch(from var(--pd-accent) l c h / 0.4) 50%,
        transparent 70%
      );
      opacity: 0;
      transform: translateX(-130%) skewX(-12deg);
    }

    &[data-band="breath"] {
      &::before {
        background: radial-gradient(
          circle at 50% 50%,
          oklch(from var(--pd-accent) l c h / 0.16) 0%,
          transparent 66%
        );
        box-shadow: inset 0 0 16px oklch(from var(--pd-accent) l c h / 0.16);
      }

      animation: pd-breathe 3.2s ease-in-out infinite;
    }

    &[data-band="halo"] {
      &::before {
        background: radial-gradient(
          circle at 50% 50%,
          transparent 52%,
          oklch(from var(--pd-accent) l c h / 0.34) 66%,
          oklch(from var(--pd-accent) l c h / 0.58) 76%,
          transparent 88%
        );
        box-shadow: inset 0 0 12px oklch(from var(--pd-accent) l c h / 0.34);
        filter: blur(10px);
      }

      animation: pd-breathe 2.8s ease-in-out infinite;
    }

    &[data-band="strong"] {
      &::before {
        background: radial-gradient(
          circle at 50% 50%,
          transparent 52%,
          oklch(from var(--pd-accent) l c h / 0.42) 66%,
          oklch(from var(--pd-accent) l c h / 0.7) 76%,
          transparent 88%
        );
        box-shadow: inset 0 0 14px oklch(from var(--pd-accent) l c h / 0.4);
        filter: blur(10px);
      }

      animation: pd-breathe 2.4s ease-in-out infinite;
    }

    &[data-band="pulse"] {
      &::before {
        background: radial-gradient(
          circle at 50% 50%,
          transparent 52%,
          oklch(from var(--pd-accent) l c h / 0.55) 66%,
          oklch(from var(--pd-accent) l c h / 0.9) 76%,
          transparent 88%
        );
        box-shadow: inset 0 0 16px oklch(from var(--pd-accent) l c h / 0.55);
        filter: blur(10px);
      }

      animation:
        pd-pulse-rise 600ms cubic-bezier(0.2, 0, 0, 1) both,
        pd-breathe 2.4s ease-in-out 600ms infinite;
    }
  }

  /* shimmer sweep runs while the pulse lands, then settles into breathing */
  .pd-glow[data-band="strong"] .pd-glow-halo::after,
  .pd-glow[data-band="pulse"] .pd-glow-halo::after {
    animation: pd-shimmer-sweep 600ms cubic-bezier(0.2, 0, 0, 1) forwards;
  }

  /* accent bar at the item's bottom edge (the item center == window center;
     the bar sits at center + item/2, i.e. the bottom edge of the item box) */
  .pd-glow-bar {
    position: absolute;
    left: 50%;
    bottom: calc(50% - var(--pd-glow-item) / 2);
    transform: translateX(-50%);
    width: calc(var(--pd-glow-item) * 0.9);
    height: 3px;
    border-radius: 2px;
    z-index: 1;
    background: linear-gradient(
      90deg,
      transparent,
      oklch(from var(--pd-accent) l c h / 0.95) 50%,
      transparent
    );
    box-shadow:
      0 0 10px oklch(from var(--pd-accent) l c h / 0.85),
      0 0 20px oklch(from var(--pd-accent) l c h / 0.4);
    animation:
      pd-bar-pop 320ms cubic-bezier(0.2, 0, 0, 1) both,
      pd-bar-glow 2.4s ease-in-out 320ms infinite;
  }

  .pd-glow[data-band="breath"] .pd-glow-bar {
    opacity: 0.55;
  }

  .pd-glow[data-band="pulse"] .pd-glow-bar {
    height: 4px;
  }

  @keyframes pd-breathe {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.82;
    }
  }

  @keyframes pd-pulse-rise {
    0% {
      transform: translate(-50%, -50%) scale(1);
    }
    70% {
      transform: translate(-50%, -50%) scale(1.06);
    }
    100% {
      transform: translate(-50%, -50%) scale(1);
    }
  }

  @keyframes pd-shimmer-sweep {
    0% {
      transform: translateX(-130%) skewX(-12deg);
      opacity: 0;
    }
    15% {
      opacity: 1;
    }
    100% {
      transform: translateX(130%) skewX(-12deg);
      opacity: 0;
    }
  }

  @keyframes pd-bar-pop {
    0% {
      transform: translateX(-50%) scaleX(0);
      opacity: 0;
    }
    60% {
      transform: translateX(-50%) scaleX(1.08);
      opacity: 1;
    }
    100% {
      transform: translateX(-50%) scaleX(1);
    }
  }

  @keyframes pd-bar-glow {
    0%,
    100% {
      opacity: 0.75;
    }
    50% {
      opacity: 1;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .tooltip-bubble,
    .pd-glow,
    .pd-glow-halo,
    .pd-glow-bar,
    .tooltip-burst-ring,
    .tooltip-burst-sweep {
      animation: none !important;
      transition-duration: 1ms !important;
    }

    .pd-glow {
      opacity: 1;
      transform: none;
    }
  }
</style>