<!--
  NAI Ambient Light — WipEout Photo-Mode Highlight Pulse.

  Extracts the actual luminous highlights & specular edges of the active
  wallpaper (`buildHighlightMapUrl`) and animates a slow futuristic champagne-
  gold (or subtle silver) pulse & diagonal light-wave sweep across those exact
  wallpaper highlights. Zero circular blobs, zero dark-shadow tinting.
-->
<script lang="ts">
  import type { AmbientLightPreset, AmbientLightSettings, WallpaperInstanceSettings } from "@seelen-ui/lib/types";
  import { buildHighlightMapUrl, computeHighlightStrength } from "libs/ui/shared/ambientHighlight.ts";

  interface Props {
    config?: AmbientLightSettings | null;
    wallpaperConfig?: Partial<WallpaperInstanceSettings> | null;
    imageSrc?: string | null;
    paused?: boolean;
    reducedMotion?: boolean;
    hardwareAccelerated?: boolean;
    ready?: boolean;
  }

  let {
    config = null,
    wallpaperConfig = null,
    imageSrc = null,
    paused = false,
    reducedMotion = false,
    hardwareAccelerated = true,
    ready = false,
  }: Props = $props();

  const PRESET_WARM: Record<AmbientLightPreset, boolean> = {
    off: false,
    subtle: false,
    goldenSilk: true,
    custom: true,
  };

  let highlightUrl = $state("");
  let sweepPosPct = $state(0);
  let breathValue = $state(0);

  const active = $derived(
    Boolean(
      config &&
        config.enabled === true &&
        config.preset !== "off" &&
        ready &&
        !paused &&
        !reducedMotion &&
        hardwareAccelerated,
    ),
  );

  const warm = $derived(PRESET_WARM[config?.preset ?? "off"] ?? false);
  const strength = $derived(computeHighlightStrength(config?.intensity));
  const passDurationMs = $derived(Math.max(3000, config?.timing?.passDurationMs ?? 25_000));
  const restDurationMs = $derived(Math.max(1000, config?.timing?.restDurationMs ?? 120_000));
  const sweepAngleDeg = $derived.by(() => {
    if (config?.preset === "custom" && config.hotspot1) {
      return Math.round(75 + Math.min(1, Math.max(0, config.hotspot1.x)) * 80);
    }
    return 118;
  });

  const geometryStyle = $derived.by(() => {
    const fit = wallpaperConfig?.objectFit ?? "cover";
    const pos = wallpaperConfig?.objectPosition ?? "center";
    const sx = wallpaperConfig?.flipHorizontal ? -1 : 1;
    const sy = wallpaperConfig?.flipVertical ? -1 : 1;
    return `object-fit: ${fit}; object-position: ${pos}; transform: scale(${sx}, ${sy});`;
  });

  // Extract highlight map asynchronously whenever imageSrc or warm preset changes.
  // Bounded cache in ambientHighlight.ts makes slider/preset tweaks instant.
  $effect(() => {
    const src = imageSrc;
    const isWarm = warm;
    let cancelled = false;
    if (!config || !config.enabled || config.preset === "off" || !ready) {
      return;
    }
    void buildHighlightMapUrl(src, isWarm).then((url) => {
      if (!cancelled) {
        highlightUrl = url;
      }
    });
    return () => {
      cancelled = true;
    };
  });

  // Continuous, seamless aeronaut in-and-out pulse driven by a harmonic cosine
  // oscillator (`0 -> 1 -> 0` with zero wrap seam or sudden flash). The traveling
  // specular wave ping-pongs cleanly back and forth along the wallpaper ridges.
  $effect(() => {
    if (!active || !highlightUrl) {
      breathValue = 0;
      return;
    }
    const passMs = passDurationMs;
    const restHoldMs = Math.min(restDurationMs * 0.2, 12_000);
    const cycleMs = passMs + restHoldMs;
    const startMs = performance.now();
    let raf = 0;

    const tick = (now: number) => {
      const totalElapsed = now - startMs;
      const inCycle = totalElapsed % cycleMs;
      // Continuous ping-pong sweep phase (0 -> 100 -> 0 smoothly across 2 cycles, zero reset jump)
      const sweepPhase = (totalElapsed / cycleMs) * Math.PI;
      sweepPosPct = (0.5 - 0.5 * Math.cos(sweepPhase)) * 100;

      if (inCycle <= passMs) {
        const u = inCycle / passMs;
        // Raised-cosine in-and-out breathing: starts at 0, peaks gently at 1, returns smoothly to 0
        breathValue = 0.5 - 0.5 * Math.cos(u * Math.PI * 2);
      } else {
        // Gentle idle aerospace breathing floor between full sweeps
        const restU = (inCycle - passMs) / Math.max(1, restHoldMs);
        breathValue = 0.04 * (0.5 - 0.5 * Math.cos(restU * Math.PI * 2));
      }
      raf = requestAnimationFrame(tick);
    };

    raf = requestAnimationFrame(tick);
    return () => {
      if (raf) cancelAnimationFrame(raf);
    };
  });

  const baseOpacity = $derived(active && highlightUrl ? (0.04 + 0.34 * breathValue) * strength : 0);
  const sweepOpacity = $derived(active && highlightUrl ? (0.05 + 0.44 * breathValue) * strength : 0);
  const sweepMaskStyle = $derived(
    `--sweep-angle: ${sweepAngleDeg}deg; --sweep-pos: ${sweepPosPct.toFixed(2)}% ${(100 - sweepPosPct).toFixed(2)}%; opacity: ${sweepOpacity.toFixed(4)};`,
  );
</script>

<div class="ambient-layer" aria-hidden="true">
  {#if highlightUrl}
    <img
      class="ambient-highlight-img ambient-highlight-breath"
      src={highlightUrl}
      style={`${geometryStyle} opacity: ${baseOpacity.toFixed(4)};`}
      alt=""
      decoding="async"
    />
    <div class="ambient-highlight-sweep" style={sweepMaskStyle}>
      <img
        class="ambient-highlight-img"
        src={highlightUrl}
        style={geometryStyle}
        alt=""
        decoding="async"
      />
    </div>
  {/if}
</div>

<style>
  .ambient-layer {
    position: absolute;
    inset: 0;
    overflow: hidden;
    pointer-events: none;
    z-index: 4;
  }

  .ambient-highlight-img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
    user-select: none;
  }

  .ambient-highlight-breath {
    mix-blend-mode: screen;
    will-change: opacity;
  }

  .ambient-highlight-sweep {
    position: absolute;
    inset: 0;
    pointer-events: none;
    mix-blend-mode: screen;
    will-change: opacity, mask-position, -webkit-mask-position;
    -webkit-mask-image: linear-gradient(
      var(--sweep-angle, 112deg),
      transparent 10%,
      rgba(255, 255, 255, 0.28) 32%,
      rgba(255, 255, 255, 0.94) 50%,
      rgba(255, 255, 255, 0.28) 68%,
      transparent 90%
    );
    mask-image: linear-gradient(
      var(--sweep-angle, 112deg),
      transparent 10%,
      rgba(255, 255, 255, 0.28) 32%,
      rgba(255, 255, 255, 0.94) 50%,
      rgba(255, 255, 255, 0.28) 68%,
      transparent 90%
    );
    -webkit-mask-size: 260% 260%;
    mask-size: 260% 260%;
    -webkit-mask-position: var(--sweep-pos, 0% 100%);
    mask-position: var(--sweep-pos, 0% 100%);
  }
</style>
