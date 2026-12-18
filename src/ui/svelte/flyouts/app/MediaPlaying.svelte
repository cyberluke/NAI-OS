<script lang="ts">
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import { Icon, SpecificIcon } from "libs/ui/svelte/components/Icon";
  import { nanosecondsToPlayingTime } from "libs/ui/utils";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import type { MediaPlayer } from "@seelen-ui/lib/types";

  interface Props {
    playing: MediaPlayer;
  }

  let { playing }: Props = $props();
</script>

<div class="player">
  <div class="player-thumbnail-container" data-playing={playing.playing}>
    {#if playing.thumbnail}
      <img class="player-thumbnail" src={convertFileSrc(playing.thumbnail)} alt="" />
    {:else}
      <SpecificIcon name="defaultPlayerThumbnail" />
    {/if}
  </div>

  <div class="player-info">
    <div class="player-title">{playing.title}</div>
    <div class="player-author">{playing.author}</div>
    <div class="player-timeline">
      <span>{nanosecondsToPlayingTime(playing.timeline.position as any)}</span>
      <span>/</span>
      <span>{nanosecondsToPlayingTime(playing.timeline.end as any)}</span>
    </div>
  </div>

  <div class="player-controls">
    <button
      data-skin="transparent"
      onclick={() => invoke(SeelenCommand.MediaPrev, { id: playing.umid })}
    >
      <Icon iconName="IoPlaySkipBack" />
    </button>
    <button
      data-skin="transparent"
      onclick={() => invoke(SeelenCommand.MediaTogglePlayPause, { id: playing.umid })}
    >
      <Icon iconName={playing.playing ? "IoPause" : "IoPlay"} />
    </button>
    <button
      data-skin="transparent"
      onclick={() => invoke(SeelenCommand.MediaNext, { id: playing.umid })}
    >
      <Icon iconName="IoPlaySkipForward" />
    </button>
  </div>

  <progress
    class="player-progress"
    value={playing.timeline.position as any}
    max={playing.timeline.end as any}
  >
    <span>{nanosecondsToPlayingTime(playing.timeline.position as any)}</span>
    <span>/</span>
    <span>{nanosecondsToPlayingTime(playing.timeline.end as any)}</span>
  </progress>
</div>

<style>
  @keyframes flyout-vinyl-spin {
    from {
      transform: rotate3d(0, 0, 1, 0deg);
    }
    to {
      transform: rotate3d(0, 0, 1, 360deg);
    }
  }

  .player-thumbnail-container {
    flex-shrink: 0;
    animation: flyout-vinyl-spin 8s linear infinite;
    animation-play-state: paused;
  }

  :global(.flyout[data-showing="true"]) .player-thumbnail-container[data-playing="true"] {
    will-change: transform;
    animation-play-state: running;
  }

  .player-thumbnail {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }

  @media (prefers-reduced-motion: reduce) {
    .player-thumbnail-container,
    :global(.flyout[data-showing="true"]) .player-thumbnail-container[data-playing="true"] {
      animation: none;
      will-change: auto;
    }
  }
</style>
