<script lang="ts">
  import type { ClassValue } from "svelte/elements";
  import { IconPackManager } from "@seelen-ui/lib";
  import { iconPackManager, type IconState } from "./common.svelte.ts";
  import MissingIcon from "./MissingIcon.svelte";
  import SluIconRenderer from "./SluIconRenderer.svelte";
  import { prefersDarkColorScheme } from "../../runes/DarkMode.svelte.ts";

  interface Props {
    path?: string | null;
    umid?: string | null;
    target?: string | null;
    class?: ClassValue;
    lazy?: boolean;
    [key: string]: any;
  }

  let { path, umid, target, class: className, lazy, ...imgProps }: Props = $props();

  let mounted = { value: false };

  let previousSrc = $state<string | null>(null);
  let icon: IconState = $derived.by(() => {
    // Depend on _version to trigger reactivity when icon pack changes
    iconPackManager._version;
    const icon = iconPackManager.value.getIcon({ path, umid, target });
    if (icon) {
      return {
        src: (prefersDarkColorScheme.value ? icon.dark : icon.light) || icon.base,
        mask: icon.mask,
        isAproximatelySquare: icon.isAproximatelySquare,
      };
    }

    return { src: null, mask: null, isAproximatelySquare: false };
  });

  // Which icon pack owns the displayed artwork? Native Windows icons are
  // extracted into the system pack (`@system/icon-pack`); curated pack
  // artwork ("candy") lives in any other icon pack. This is the exact
  // candy-vs-native discriminator (the shape heuristic misreads rounded
  // native logos as candy).
  let iconSource = $derived.by(() => {
    // Depend on _version to trigger reactivity when icon pack changes
    iconPackManager._version;
    const resolved = iconPackManager.value.getIconEntryWithPack({ path, umid, target });
    if (resolved?.entry.icon) {
      return resolved.pack.id === "@system/icon-pack" ? "system" : "pack";
    }
    return "none";
  });

  // Watch for src becoming null (trigger icon extraction)
  $effect(() => {
    if (!mounted.value) {
      if (!icon.src) IconPackManager.requestIconExtraction({ path, umid });
      mounted.value = true;
    }

    // Trigger icon extraction when src goes from non-null to null
    if (previousSrc !== null && icon.src === null) {
      IconPackManager.requestIconExtraction({ path, umid });
    }
    previousSrc = icon.src;
  });
</script>

{#if icon.src}
  <SluIconRenderer
    {...imgProps}
    state={icon}
    class={className}
    {lazy}
    data-path={path ?? undefined}
    data-umid={umid ?? undefined}
    data-source={iconSource}
  />
{:else}
  <MissingIcon {...imgProps} class={className} />
{/if}
