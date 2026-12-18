<script module lang="ts">
  const fetchedSvgs = new Map<string, string | null>();
  const inflightSvgs = new Map<string, Promise<string | null>>();

  async function loadNamedSvg(name: string): Promise<string | null> {
    if (!name || !/^[A-Za-z0-9_-]+$/.test(name)) return null;
    if (fetchedSvgs.has(name)) return fetchedSvgs.get(name) ?? null;
    const pending = inflightSvgs.get(name);
    if (pending) return await pending;
    const req = (async () => {
      try {
        const response = await fetch(`/icons/${name}.svg`);
        if (!response.ok) {
          fetchedSvgs.set(name, null);
          return null;
        }
        const text = await response.text();
        if (!text.includes("<svg")) {
          fetchedSvgs.set(name, null);
          return null;
        }
        fetchedSvgs.set(name, text);
        return text;
      } catch {
        fetchedSvgs.set(name, null);
        return null;
      } finally {
        inflightSvgs.delete(name);
      }
    })();
    inflightSvgs.set(name, req);
    return await req;
  }
</script>

<script lang="ts">
  import type { ClassValue } from "svelte/elements";
  import { iconPackState, type ResolvedIconState } from "./svelte.svelte.ts";

  interface Props {
    iconName?: string;
    name?: string;
    path?: string | null;
    umid?: string | null;
    target?: string | null;
    class?: ClassValue;
    lazy?: boolean;
    [key: string]: unknown;
  }

  let {
    iconName,
    name,
    path = null,
    umid = null,
    target = null,
    class: className,
    lazy = false,
    ...rest
  }: Props = $props();

  const resolvedName = $derived(iconName || name || "");
  const hasFileLookup = $derived(Boolean(path || umid || target));

  let failedSrc = $state<string | null>(null);
  let extractionRequestedFor = $state<string | null>(null);
  let namedSvgMarkup = $state<string | null>(null);

  const resolvedPackIcon = $derived.by<ResolvedIconState | null>(() => {
    void iconPackState.version;
    if (hasFileLookup) {
      return (
        iconPackState.resolveIcon({ path, umid, target }) ??
        iconPackState.getMissingIcon("@system/icon-pack") ??
        iconPackState.getMissingIcon()
      );
    }
    if (resolvedName) {
      return iconPackState.getCustomIcon(resolvedName);
    }
    return null;
  });

  const activeSrc = $derived(
    resolvedPackIcon?.src && resolvedPackIcon.src !== failedSrc
      ? resolvedPackIcon.src
      : null,
  );

  $effect(() => {
    if (hasFileLookup || activeSrc || !resolvedName) {
      namedSvgMarkup = null;
      return;
    }
    const cached = fetchedSvgs.get(resolvedName);
    if (cached !== undefined) {
      namedSvgMarkup = cached;
      return;
    }
    let cancelled = false;
    void loadNamedSvg(resolvedName).then((svg) => {
      if (!cancelled) namedSvgMarkup = svg;
    });
    return () => {
      cancelled = true;
    };
  });

  $effect(() => {
    void iconPackState.version;
    if (!hasFileLookup || !iconPackState.isInitialized) return;
    const hit = iconPackState.resolveIcon({ path, umid, target });
    if (hit?.src) return;
    const key = `${path ?? ""}|${umid ?? ""}|${target ?? ""}`;
    if (extractionRequestedFor === key) return;
    extractionRequestedFor = key;
    void iconPackState.requestIconExtraction({ path, umid });
  });

  function handleImageError(): void {
    if (resolvedPackIcon?.src) {
      failedSrc = resolvedPackIcon.src;
    }
  }
</script>

{#if activeSrc}
  <figure
    {...rest}
    class={["nai-icon-frame", className]}
    data-icon-name={resolvedName || undefined}
    data-path={path ?? undefined}
    data-umid={umid ?? undefined}
    data-source={resolvedPackIcon?.source ?? "none"}
    data-shape={resolvedPackIcon?.isSquare ? "square" : "unknown"}
  >
    <img
      src={activeSrc}
      alt=""
      loading={lazy ? "lazy" : "eager"}
      draggable="false"
      onerror={handleImageError}
    />
    {#if resolvedPackIcon?.mask}
      <span
        class="nai-icon-mask"
        style={`mask-image: url('${resolvedPackIcon.mask}')`}
        aria-hidden="true"
      ></span>
    {/if}
  </figure>
{:else if namedSvgMarkup}
  <span
    {...rest}
    class={["nai-icon", className]}
    data-icon-name={resolvedName || undefined}
    aria-hidden="true"
  >
    {@html namedSvgMarkup}
  </span>
{:else}
  <span
    {...rest}
    class={["nai-icon", className]}
    data-icon-name={resolvedName || undefined}
    data-path={path ?? undefined}
    data-umid={umid ?? undefined}
    aria-hidden="true"
  >
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
      {#if resolvedName === "PiPlayBold"}
        <polygon points="7,5 19,12 7,19" fill="currentColor" stroke="none" />
      {:else if resolvedName === "PiPauseBold"}
        <rect x="6.5" y="5" width="4" height="14" rx="1" fill="currentColor" stroke="none" />
        <rect x="13.5" y="5" width="4" height="14" rx="1" fill="currentColor" stroke="none" />
      {:else if resolvedName === "PiXCircleBold"}
        <circle cx="12" cy="12" r="9" />
        <path d="M9.5 9.5l5 5M14.5 9.5l-5 5" />
      {:else if resolvedName === "PiYoutubeLogo"}
        <rect x="3" y="6" width="18" height="12" rx="3.5" />
        <polygon points="10.2,9.2 15.6,12 10.2,14.8" fill="currentColor" stroke="none" />
      {:else if resolvedName === "TbFolder"}
        <path d="M3.5 6.5a2 2 0 0 1 2-2h4.2l1.8 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z" />
      {:else}
        <rect x="4.5" y="4.5" width="15" height="15" rx="3.5" />
        <circle cx="12" cy="12" r="2.2" fill="currentColor" stroke="none" />
      {/if}
    </svg>
  </span>
{/if}

<style>
  :where(.nai-icon, .nai-icon-frame) {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 1em;
    height: 1em;
    margin: 0;
    flex-shrink: 0;
    vertical-align: middle;
  }

  .nai-icon > svg,
  .nai-icon-frame > img {
    width: 100%;
    height: 100%;
    display: block;
    object-fit: contain;
  }

  .nai-icon-mask {
    position: absolute;
    inset: 0;
    mask-repeat: no-repeat;
    mask-size: contain;
    mask-position: center;
    mask-mode: luminance;
    background-color: var(--system-accent-color, currentColor);
    mix-blend-mode: multiply;
  }
</style>
