<script lang="ts">
  import { Icon } from "libs/ui/svelte/components/Icon/index.ts";
  import { previewState, type PinInfo } from "../state.svelte.ts";

  interface Props {
    hwnd?: number;
    pinKey?: string;
    pinTitle?: string;
    pin: PinInfo | null;
    /** Called when the pin's left button should bleed into the card action
     *  (focus the window) — the pin is a sticker ON the thumbnail, so LMB
     *  must act exactly like a click on the thumbnail underneath. */
    onBleed?: (event: MouseEvent) => void;
  }

  let { hwnd, pinKey, pinTitle, pin, onBleed }: Props = $props();

  // Sticker-button lifecycle:
  //   left-click   -> bleed into the thumbnail action (focus the window)
  //   right-click  -> set/replace the pin (clipboard image first, then a file
  //                   dialog defaulting to Downloads)
  //   middle-click -> remove the pin
  function onLeftClick(event: MouseEvent): void {
    event.stopPropagation();
    event.preventDefault();
    onBleed?.(event);
  }

  async function onSet(event: MouseEvent): Promise<void> {
    event.stopPropagation();
    event.preventDefault();
    try {
      if (hwnd != null) {
        await previewState.setPinForHwnd(hwnd);
      } else if (pinKey) {
        await previewState.setPinForKey(pinKey, pinTitle);
      }
    } catch {
      // cancelled dialog / no clipboard image: keep the current pin
    }
  }

  async function onRemove(event: MouseEvent): Promise<void> {
    event.stopPropagation();
    event.preventDefault();
    try {
      if (hwnd != null) {
        await previewState.removePinForHwnd(hwnd);
      } else if (pinKey) {
        await previewState.removePinForKey(pinKey);
      }
    } catch {
      // ignore
    }
  }

  function onAux(event: MouseEvent): void {
    if (event.button === 1) {
      void onRemove(event);
    }
  }

  // Wide-aspect pin art gets a wider sticker (see weg-preview.scss) — detect
  // it from the baked image's intrinsic ratio once it loads.
  let wide = $state(false);
  function onImgLoad(event: Event): void {
    const img = event.currentTarget as HTMLImageElement;
    wide = img.naturalWidth > img.naturalHeight * 1.25;
  }
</script>

{#if pin}
  <button
    class="weg-preview-pin"
    data-wide={wide}
    title={`${pin.title} — left-click to focus, right-click to replace, middle-click to remove`}
    aria-label={`Image Pin: ${pin.title}`}
    onclick={onLeftClick}
    oncontextmenu={onSet}
    onauxclick={onAux}
  >
    <img src="data:image/webp;base64,{pin.image}" alt={pin.title} draggable="false" onload={onImgLoad} />
  </button>
{:else}
  <button
    class="weg-preview-pin weg-preview-pin-add"
    title="Add Image Pin — right-click (clipboard image first, otherwise file picker)"
    aria-label="Add Image Pin"
    onclick={onLeftClick}
    oncontextmenu={onSet}
  >
    <Icon iconName="VscAdd" />
  </button>
{/if}

<style>
  .weg-preview-pin {
    opacity: 0.82;
    transform: scale3d(1, 1, 1);
    transition:
      transform var(--weg-motion-duration, 150ms) cubic-bezier(0.22, 1, 0.36, 1),
      opacity var(--weg-motion-duration, 150ms) cubic-bezier(0.22, 1, 0.36, 1);
  }

  :global(.weg-item-preview:hover) .weg-preview-pin,
  :global(.weg-item-preview:focus-within) .weg-preview-pin {
    opacity: 0.94;
    transform: scale3d(1.02, 1.02, 1);
  }

  .weg-preview-pin:hover,
  .weg-preview-pin:focus-visible {
    opacity: 1;
    transform: scale3d(1.06, 1.06, 1);
    will-change: transform, opacity;
  }

  .weg-preview-pin:active {
    transform: scale3d(0.94, 0.94, 1);
    transition-duration: 80ms;
  }

  .weg-preview-pin.weg-preview-pin-add {
    opacity: 0;
    transform: scale3d(0.84, 0.84, 1);
  }

  :global(.weg-item-preview:hover) .weg-preview-pin.weg-preview-pin-add,
  :global(.weg-item-preview:focus-within) .weg-preview-pin.weg-preview-pin-add {
    opacity: 0.72;
    transform: scale3d(1, 1, 1);
  }

  .weg-preview-pin.weg-preview-pin-add:hover,
  .weg-preview-pin.weg-preview-pin-add:focus-visible {
    opacity: 1;
    transform: scale3d(1.08, 1.08, 1);
    will-change: transform, opacity;
  }

  .weg-preview-pin.weg-preview-pin-add:active {
    transform: scale3d(0.92, 0.92, 1);
    transition-duration: 80ms;
  }

  @media (prefers-reduced-motion: reduce) {
    .weg-preview-pin,
    .weg-preview-pin.weg-preview-pin-add {
      transition: none !important;
      transform: none !important;
      will-change: auto !important;
    }

    :global(.weg-item-preview:hover) .weg-preview-pin,
    :global(.weg-item-preview:focus-within) .weg-preview-pin {
      transform: none !important;
    }

    :global(.weg-item-preview:hover) .weg-preview-pin.weg-preview-pin-add,
    :global(.weg-item-preview:focus-within) .weg-preview-pin.weg-preview-pin-add {
      opacity: 0.72;
      transform: none !important;
    }

    .weg-preview-pin:hover,
    .weg-preview-pin:focus-visible,
    .weg-preview-pin.weg-preview-pin-add:hover,
    .weg-preview-pin.weg-preview-pin-add:focus-visible {
      opacity: 1;
      transform: none !important;
    }
  }
</style>
