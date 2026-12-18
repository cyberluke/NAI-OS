import type { Wallpaper, WallpaperInstanceSettings } from "@seelen-ui/lib/types";

export interface BaseProps {
  definition?: Wallpaper;
  config?: WallpaperInstanceSettings;
  onLoad?: () => void;
  out?: boolean;

  muted?: boolean;
  paused?: boolean;
  pausedMessage?: string;
  /** Use the thumbnail of the wallpaper instead of the video */
  static?: boolean;

  /** NAI Ambient Light guards (spec §3). Defaults keep behavior unchanged when
   *  the host does not wire them. */
  ambientReducedMotion?: boolean;
  ambientHardwareAccelerated?: boolean;
  /** Dedicated ambient pause (independent of the video `paused`): hard/soft
   *  stops must silence lighting even when a still image has no video pause. */
  ambientPaused?: boolean;
}

export interface DefinedWallProps extends BaseProps {
  definition: Wallpaper;
  config: WallpaperInstanceSettings;
}
