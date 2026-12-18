<script lang="ts">
  import { convertFileSrc } from "@tauri-apps/api/core";
  import type { DefinedWallProps } from "../types";
  import { getWallpaperStyles } from "../utils";

  let { definition, config, onLoad }: DefinedWallProps = $props();

  let imgEl = $state<HTMLImageElement | null>(null);
  const imageSrc = $derived(convertFileSrc(definition.metadata.path + "\\" + definition.filename!));

  $effect(() => {
    void imageSrc;
    if (imgEl && imgEl.complete && imgEl.naturalWidth > 0) {
      onLoad?.();
    }
  });

  function handleError(e: Event) {
    const target = e.target as HTMLImageElement;
    console.error("Image failed to load:", {
      src: imageSrc,
      naturalWidth: target.naturalWidth,
      naturalHeight: target.naturalHeight,
    });
  }
</script>

<img
  bind:this={imgEl}
  id={definition.id}
  class="wallpaper"
  style={getWallpaperStyles(config)}
  src={imageSrc}
  crossOrigin="anonymous"
  onload={onLoad}
  onerror={handleError}
  decoding="async"
  loading="eager"
  alt=""
/>

<style>
  .wallpaper {
    position: relative;
    width: 100%;
    height: 100%;
  }
</style>
