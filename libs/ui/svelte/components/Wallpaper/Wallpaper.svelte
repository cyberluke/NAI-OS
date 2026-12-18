<script lang="ts">
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { WallpaperKind } from "@seelen-ui/lib/types";

  import ThemedWallpaper from "./components/ThemedWallpaper.svelte";
  import ImageWallpaper from "./components/ImageWallpaper.svelte";
  import VideoWallpaper from "./components/VideoWallpaper.svelte";
  import AmbientLight from "./components/AmbientLight.svelte";
  import type { BaseProps } from "./types";
  import { defaultWallpaperConfig } from "./utils";

  let {
    definition,
    config = defaultWallpaperConfig,
    onLoad,
    out,
    pausedMessage,
    paused,
    static: staticProp,
    muted,
    ambientReducedMotion = false,
    ambientHardwareAccelerated = true,
    ambientPaused = false,
  }: BaseProps = $props();

  const mergedConfig = $derived({ ...defaultWallpaperConfig, ...(config ?? {}) });

  const ambientImageSrc = $derived.by(() => {
    if (!definition) return null;
    if (definition.type === WallpaperKind.Image && definition.filename) {
      return convertFileSrc(`${definition.metadata.path}\\${definition.filename}`);
    }
    if (definition.type === WallpaperKind.Video && definition.thumbnailFilename) {
      return convertFileSrc(`${definition.metadata.path}\\${definition.thumbnailFilename}`);
    }
    return null;
  });

  let loaded = $state(false);

  // svelte-ignore state_referenced_locally
  let prevDefId: string | undefined = definition?.id;
  $effect.pre(() => {
    const id = definition?.id;
    if (id !== prevDefId) {
      prevDefId = id;
      loaded = false;
    }
  });

  function handleLoad() {
    loaded = true;
    onLoad?.();
  }
</script>

<div class="wallpaper-container" class:rendering={loaded} class:will-unrender={out}>
  {#if definition}
    {#if definition.type === WallpaperKind.Image}
      <ImageWallpaper {definition} config={mergedConfig} onLoad={handleLoad} />
    {:else if definition.type === WallpaperKind.Video}
      {#if staticProp && definition.thumbnailFilename}
        <ImageWallpaper
          definition={{ ...definition, filename: definition.thumbnailFilename }}
          config={mergedConfig}
          onLoad={handleLoad}
        />
      {:else}
        <VideoWallpaper {definition} config={mergedConfig} {muted} {paused} onLoad={handleLoad} />
      {/if}
    {:else if definition.type === WallpaperKind.Layered || definition.type === WallpaperKind.MediaPlayer}
      <ThemedWallpaper {definition} config={mergedConfig} onLoad={handleLoad} />
    {/if}
  {:else}
    <ThemedWallpaper onLoad={handleLoad} />
  {/if}

  {#if mergedConfig.withOverlay}
    <div
      class="wallpaper-overlay"
      style={`mix-blend-mode: ${mergedConfig.overlayMixBlendMode}; background-color: ${mergedConfig.overlayColor};`}
    ></div>
  {/if}

  {#if mergedConfig.ambientLight?.enabled}
    <!-- Ambient light enhances actual extracted wallpaper highlights with a
         slow WipEout-style specular pulse across image/video/layered frames. -->
    <AmbientLight
      config={mergedConfig.ambientLight}
      wallpaperConfig={mergedConfig}
      imageSrc={ambientImageSrc}
      paused={paused || ambientPaused}
      reducedMotion={ambientReducedMotion}
      hardwareAccelerated={ambientHardwareAccelerated}
      ready={loaded}
    />
  {/if}

  {#if pausedMessage && paused && loaded && definition?.type === "Video"}
    <div class="paused-message">{pausedMessage}</div>
  {/if}
</div>

<style>
  .wallpaper-container {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    isolation: isolate;
  }

  .wallpaper-overlay {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    z-index: 2;
    pointer-events: none;
  }

  .paused-message {
    position: absolute;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);

    background-color: rgba(0, 0, 0, 0.5);
    color: white;
    padding: 12px 20px;
    font-size: 14px;
    font-weight: 500;
    border-radius: 10px;
    backdrop-filter: blur(10px);
    z-index: 1000;
  }
</style>
