<script lang="ts">
  import { convertFileSrc } from "@tauri-apps/api/core";
  import type { IconName } from "libs/ui/icons";
  import { Icon, FileIcon } from "libs/ui/svelte/components/Icon";
  import { evalActionSanboxed } from "./actionEvaluator.ts";
  import { ObjectComponentKind, parseComponentProps } from "./evaluatedComponents.ts";
  import { settingsState } from "./state/settings.svelte.ts";
  import { styleToString } from "./utils.ts";
  import EvaluatedComponents from "./EvaluatedComponents.svelte";
  import Sandbox from "@nyariv/sandboxjs";

  interface Props {
    content: unknown;
  }

  let { content }: Props = $props();

  const parsed = $derived(
    content !== null && typeof content === "object" ? parseComponentProps(content) : null,
  );

  const onClickSource = $derived(
    parsed?.kind === ObjectComponentKind.Button ? parsed.props.onClick : undefined,
  );
  const onDoubleClickSource = $derived(
    parsed?.kind === ObjectComponentKind.Button ? parsed.props.onDoubleClick : undefined,
  );

  const sandbox = new Sandbox();
  const onClickExec = $derived.by(() => {
    if (!onClickSource) return null;
    try {
      return sandbox.compileAsync(onClickSource);
    } catch (e) {
      console.error("Error compiling button onClick:", e);
      return null;
    }
  });
  const onDoubleClickExec = $derived.by(() => {
    if (!onDoubleClickSource) return null;
    try {
      return sandbox.compileAsync(onDoubleClickSource);
    } catch (e) {
      console.error("Error compiling button onDoubleClick:", e);
      return null;
    }
  });

  function imageSrc(props: { path?: string | null; url?: string | null }): string {
    return props.path ? convertFileSrc(props.path) : props.url || "";
  }

  // Toolbar global.css sets `.svg-icon { height: var(--config-item-size) }`, so
  // override inline height when a plugin passes an explicit icon `size`.
  function iconSizeStyle(size: number | string | null | undefined): string | undefined {
    if (size == null || size === "") return undefined;
    return `height: ${typeof size === "number" ? `${size}px` : size};`;
  }
</script>

{#if typeof content === "string"}
  <span>{content}</span>
{:else if typeof content === "number" || typeof content === "boolean" || typeof content === "bigint"}
  <span>{String(content)}</span>
{:else if Array.isArray(content)}
  {#each content as item, idx (idx)}
    <EvaluatedComponents content={item} />
  {/each}
{:else if parsed}
  {#if parsed.kind === ObjectComponentKind.Icon}
    <Icon iconName={parsed.props.name as IconName} style={iconSizeStyle(parsed.props.size)} />
  {:else if parsed.kind === ObjectComponentKind.AppIcon}
    {#if !parsed.props.path && !parsed.props.umid}
      <Icon iconName="MdDesktopWindows" />
    {:else}
      <FileIcon path={parsed.props.path} umid={parsed.props.umid} />
    {/if}
  {:else if parsed.kind === ObjectComponentKind.Image}
    {#if parsed.props.isMask}
      <span class="ft-image-mask" style:--image-url={`url("${imageSrc(parsed.props)}")`}></span>
    {:else}
      <img
        class={parsed.props.url?.includes("/candy/") ? "ft-candy-icon" : undefined}
        src={imageSrc(parsed.props)}
        alt=""
        draggable="false"
      />
    {/if}
  {:else if parsed.kind === ObjectComponentKind.Button}
    <button
      data-skin="transparent"
      data-tooltip={parsed.props.tooltip}
      data-tooltip-align-x="Center"
      data-tooltip-align-y={settingsState.tooltipAlignY}
      style={styleToString(parsed.props.style)}
      onclick={(e) => {
        if (onDoubleClickExec && e.detail === 2) {
          e.stopPropagation();
          return;
        }
        if (onClickExec) {
          e.stopPropagation();
          evalActionSanboxed(onClickExec as any, {});
        }
      }}
      ondblclick={(e) => {
        if (onDoubleClickExec) {
          e.stopPropagation();
          evalActionSanboxed(onDoubleClickExec as any, {});
        }
      }}
    >
      <EvaluatedComponents content={parsed.props.content} />
    </button>
  {:else if parsed.kind === ObjectComponentKind.Group}
    <div style={styleToString(parsed.props.style)}>
      <EvaluatedComponents content={parsed.props.content} />
    </div>
  {/if}
{/if}

<style>
  .ft-image-mask {
    display: block;
    width: var(--config-item-size);
    height: var(--config-item-size);
    background-color: var(--slu-std-fg-color, currentColor);
    mask: var(--image-url) center / contain no-repeat;
  }
</style>
