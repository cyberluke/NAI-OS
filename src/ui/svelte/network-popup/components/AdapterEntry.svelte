<script lang="ts">
  import type { NetworkAdapter } from "@seelen-ui/lib/types";
  import Icon from "libs/ui/svelte/components/Icon/Icon.svelte";
  import { globalState } from "../state.svelte";
  import { t } from "../i18n";

  interface Props {
    adapter: NetworkAdapter;
  }

  let { adapter }: Props = $props();

  const ip = $derived(adapter.ipv4 ?? adapter.ipv6);
  const isApipa = $derived(adapter.ipv4?.startsWith("169.254.") ?? false);
  const hasAccess = $derived(
    adapter.isDefault ? globalState.online : Boolean(adapter.gateway) && !isApipa,
  );

  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | undefined;

  async function copyIp() {
    if (!ip) return;
    try {
      await navigator.clipboard.writeText(ip);
      copied = true;
      clearTimeout(copyTimer);
      copyTimer = setTimeout(() => (copied = false), 1500);
    } catch {
      // clipboard can reject when window is unfocused
    }
  }
</script>

<div class="adapter-entry">
  <div class="adapter-entry-header">
    <Icon iconName={hasAccess ? "TbNetwork" : "TbNetworkOff"} />
    <div class="adapter-entry-info">
      <span class="adapter-entry-name" title={adapter.description}>{adapter.name}</span>
      <span class="adapter-entry-status">
        {hasAccess ? $t("adapter.connected") : $t("adapter.no_internet")}
      </span>
    </div>
    {#if ip}
      <button
        class="adapter-entry-ip"
        data-skin="transparent"
        onclick={copyIp}
        title={$t(copied ? "adapter.copied" : "adapter.copy_ip")}
      >
        <span>{ip}</span>
        <Icon iconName={copied ? "IoCheckmark" : "IoCopyOutline"} />
      </button>
    {/if}
  </div>

  {#if adapter.captivePortal}
    <div class="adapter-entry-actions">
      <button
        class="adapter-entry-sign-in"
        data-skin="solid"
        onclick={() => globalState.openCaptivePortal()}
      >
        {$t("sign_in")}
      </button>
    </div>
  {/if}
</div>

<style>
  .adapter-entry {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 8px 10px;
    border-radius: 6px;
    background: var(--config-background-color-alpha, rgba(255, 255, 255, 0.04));
  }

  .adapter-entry-header {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .adapter-entry-info {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }

  .adapter-entry-name {
    font-size: 13px;
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .adapter-entry-status {
    font-size: 11px;
    opacity: 0.72;
  }

  .adapter-entry-ip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    opacity: 0.85;
    padding: 2px 6px;
  }

  .adapter-entry-actions {
    display: flex;
    justify-content: flex-end;
  }

  .adapter-entry-sign-in {
    font-size: 12px;
    padding: 4px 10px;
  }
</style>
