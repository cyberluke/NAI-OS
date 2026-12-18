<script lang="ts">
  import type { ClassValue } from "svelte/elements";
  import type { IconState } from "./common.svelte.ts";

  interface Props {
    state: IconState;
    class?: ClassValue;
    lazy?: boolean;
    [key: string]: any;
  }

  // The prop is called `state` for the callers; bind it under another name so the
  // `$state` rune stays usable in this scope.
  let { state: icon, class: className, lazy, ...rest }: Props = $props();

  // Source that failed to decode/load. An icon pack can reference a file that is
  // missing, unreadable or not a valid image (e.g. a freedesktop text stub named
  // `*.svg`); without this guard the webview renders its own broken-image glyph.
  // Tracking the failing src (instead of a boolean) resets the fallback as soon as
  // the resolved icon changes (icon pack switch, theme change, cache refresh).
  let failedSrc: string | null = $state(null);
  let failed = $derived(icon.src !== null && failedSrc === icon.src);

  function onImgError() {
    if (icon.src && failedSrc !== icon.src) {
      console.warn("[slu-icon] failed to load icon source:", icon.src);
      failedSrc = icon.src;
    }
  }
</script>

<figure
  {...rest}
  class={["slu-icon-outer", className]}
  data-shape={icon.isAproximatelySquare ? "square" : "unknown"}
  data-failed={failed ? "true" : undefined}
>
  {#if failed}
    <svg class="slu-icon-fallback" viewBox="0 0 24 24" aria-hidden="true">
      <path
        d="M6 2h8l6 6v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zm7 1.5V9h5.5L13 3.5z"
        fill="currentColor"
        opacity="0.55"
      />
    </svg>
  {:else}
    <img
      src={icon.src || ""}
      alt=""
      loading={lazy ? "lazy" : "eager"}
      draggable="false"
      onerror={onImgError}
    />
  {/if}
  {#if icon.mask && !failed}
    <div class="slu-icon-mask" style="mask-image: url('{icon.mask}')"></div>
  {/if}
</figure>

<style>
  .slu-icon-outer {
    position: relative;

    img,
    .slu-icon-fallback {
      width: 100%;
      height: 100%;
      object-fit: contain;
    }

    .slu-icon-fallback {
      display: block;
      color: var(--color-gray-500, currentColor);
    }
  }

  .slu-icon-mask {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    mask-repeat: no-repeat;
    mask-size: contain;
    mask-position: center;
    mask-mode: luminance;
    background-color: var(--system-accent-color);
    mix-blend-mode: multiply;
  }
</style>