import type { AmbientLightPreset, AmbientLightSettings, WallpaperInstanceSettings } from "@seelen-ui/lib/types";
import { buildHighlightMapUrl, computeHighlightStrength } from "libs/ui/shared/ambientHighlight.ts";
import { useEffect, useState } from "preact/hooks";

const PRESET_WARM: Record<AmbientLightPreset, boolean> = {
  off: false,
  subtle: false,
  goldenSilk: true,
  custom: true,
};

interface Props {
  config?: AmbientLightSettings | null;
  wallpaperConfig?: Partial<WallpaperInstanceSettings> | null;
  imageSrc?: string | null;
  paused?: boolean;
  ready?: boolean;
}

/**
 * React preview counterpart to the desktop Svelte AmbientLight highlight-pulse
 * engine. Extracts the wallpaper's real highlights and runs a slow futuristic
 * WipEout-style specular pulse across them (zero circular blobs).
 */
export function AmbientLight({
  config = null,
  wallpaperConfig = null,
  imageSrc = null,
  paused = false,
  ready = false,
}: Props) {
  const [highlightUrl, setHighlightUrl] = useState("");
  const [breath, setBreath] = useState(0);
  const [sweepPct, setSweepPct] = useState(0);

  const preset = config?.preset ?? "off";
  const enabled = Boolean(config && config.enabled === true && preset !== "off" && ready && !paused);
  const warm = PRESET_WARM[preset] ?? false;
  const strength = computeHighlightStrength(config?.intensity);
  const passDurationMs = Math.max(3000, config?.timing?.passDurationMs ?? 25_000);
  const sweepAngleDeg =
    preset === "custom" && config?.hotspot1
      ? Math.round(75 + Math.min(1, Math.max(0, config.hotspot1.x)) * 80)
      : 118;

  useEffect(() => {
    let cancelled = false;
    if (!config || !config.enabled || preset === "off" || !ready) {
      return;
    }
    void buildHighlightMapUrl(imageSrc, warm).then((url) => {
      if (!cancelled) {
        setHighlightUrl(url);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [imageSrc, warm, config?.enabled, preset, ready]);

  useEffect(() => {
    if (!enabled || !highlightUrl) {
      setBreath(0);
      return;
    }
    const previewCycleMs = Math.min(passDurationMs, 7500);
    const startMs = performance.now();
    let raf = 0;

    const tick = (now: number) => {
      const elapsed = now - startMs;
      const u = (elapsed % previewCycleMs) / previewCycleMs;
      setBreath(0.5 - 0.5 * Math.cos(u * Math.PI * 2));
      // Continuous ping-pong sweep (0 -> 100 -> 0 without teleporting)
      const sweepPhase = (elapsed / previewCycleMs) * Math.PI;
      setSweepPct((0.5 - 0.5 * Math.cos(sweepPhase)) * 100);
      raf = requestAnimationFrame(tick);
    };

    raf = requestAnimationFrame(tick);
    return () => {
      if (raf) cancelAnimationFrame(raf);
    };
  }, [enabled, highlightUrl, passDurationMs]);

  if (!enabled || !highlightUrl) return null;

  const baseOpacity = (0.04 + 0.34 * breath) * strength;
  const sweepOpacity = (0.05 + 0.44 * breath) * strength;
  const sx = wallpaperConfig?.flipHorizontal ? -1 : 1;
  const sy = wallpaperConfig?.flipVertical ? -1 : 1;
  const imgStyle = {
    position: "absolute" as const,
    inset: 0,
    width: "100%",
    height: "100%",
    objectFit: wallpaperConfig?.objectFit ?? "cover",
    objectPosition: wallpaperConfig?.objectPosition ?? "center",
    transform: `scale(${sx}, ${sy})`,
    pointerEvents: "none" as const,
  };

  const maskGradient = `linear-gradient(${sweepAngleDeg}deg, transparent 10%, rgba(255,255,255,0.28) 32%, rgba(255,255,255,0.94) 50%, rgba(255,255,255,0.28) 68%, transparent 90%)`;
  const maskPos = `${sweepPct.toFixed(2)}% ${(100 - sweepPct).toFixed(2)}%`;

  return (
    <div
      aria-hidden="true"
      style={{
        position: "absolute",
        inset: 0,
        overflow: "hidden",
        pointerEvents: "none",
        zIndex: 4,
      }}
    >
      <img
        src={highlightUrl}
        alt=""
        style={{
          ...imgStyle,
          mixBlendMode: "screen",
          opacity: baseOpacity,
        }}
      />
      <div
        style={{
          position: "absolute",
          inset: 0,
          pointerEvents: "none",
          mixBlendMode: "screen",
          opacity: sweepOpacity,
          WebkitMaskImage: maskGradient,
          maskImage: maskGradient,
          WebkitMaskSize: "260% 260%",
          maskSize: "260% 260%",
          WebkitMaskPosition: maskPos,
          maskPosition: maskPos,
        }}
      >
        <img src={highlightUrl} alt="" style={imgStyle} />
      </div>
    </div>
  );
}
