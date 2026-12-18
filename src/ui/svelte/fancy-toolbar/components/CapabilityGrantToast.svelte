<script lang="ts">
  import { capabilityGrant } from "../state/capabilityGrant.svelte.ts";
  import { settingsState } from "../state/settings.svelte.ts";

  function openEnhancer(appId: string) {
    // Reuse the existing NAI agentic enhancer command to open the app's panel.
    import("@nai/terminal-bus").then(({ terminalBus, TerminalCommand }) => {
      terminalBus.invoke(TerminalCommand.NaiAgenticEnhancerOpen, { appId }).catch(() => {});
    });
  }

  // The toolbar window is only as tall as the bar itself: the old multi-line
  // toast (header + wrapped capability chips + "granted to" + Manage) was
  // clipped mid-row. Keep one compact pill inside the bar and move the full
  // detail into the shell tooltip (own window, `white-space: pre-line`).
  const tooltip = $derived.by(() => {
    const grant = capabilityGrant.current;
    if (!grant) return "";
    const name = grant.name || grant.appId;
    const caps = grant.capabilities.length
      ? grant.capabilities.join("\n")
      : "no capabilities declared";
    return `${name} — ${grant.health}\n${caps}\ngranted to ${grant.grantedTo}`;
  });
</script>

{#if capabilityGrant.show && capabilityGrant.current}
  {@const grant = capabilityGrant.current}
  <div
    class="cap-grant"
    class:cap-grant-ok={grant.health === "Healthy"}
    data-context-owner
    role="status"
    data-tooltip={tooltip}
    data-tooltip-align-x="Right"
    data-tooltip-align-y={settingsState.tooltipAlignY}
  >
    <button
      type="button"
      class="cg-main"
      aria-label={`Manage ${grant.name || grant.appId}`}
      onclick={() => openEnhancer(grant.appId)}
    >
      <span class="cg-badge" aria-hidden="true">✓</span>
      <span class="cg-app">{grant.name || grant.appId}</span>
      <span class="cg-count" aria-label={`${grant.capabilities.length} capabilities`}>
        {grant.capabilities.length}
      </span>
    </button>
    <span class="cg-health" class:cg-health-ok={grant.health === "Healthy"} aria-hidden="true"></span>
    <button
      type="button"
      class="cg-dismiss"
      title="Dismiss"
      aria-label="Dismiss"
      onclick={() => capabilityGrant.dismiss()}
    >
      ✕
    </button>
  </div>
{/if}

<style>
  .cap-grant {
    flex: 0 1 auto;
    align-self: center;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    max-width: 220px;
    height: calc(var(--config-item-size, 30px) - 6px);
    min-height: 20px;
    padding: 0 3px 0 6px;
    border: 1px solid var(--seelen-border-color, rgba(255, 255, 255, 0.14));
    border-radius: 6px;
    background: var(--seelen-background-color, rgba(20, 22, 26, 0.94));
    color: var(--seelen-foreground-color, #e6e9ef);
    box-shadow: 0 3px 10px rgba(0, 0, 0, 0.28);
    font-size: 10px;
    line-height: 1;
    pointer-events: auto;
    animation: cg-in 0.18s ease;
  }

  .cg-main {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    flex: 1;
    margin: 0;
    padding: 0;
    border: 0;
    background: transparent;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }
  .cg-main:focus-visible,
  .cg-dismiss:focus-visible {
    outline: 1px solid var(--seelen-accent-color, #4cc2ff);
    outline-offset: 1px;
    border-radius: 3px;
  }

  .cg-badge {
    flex: none;
    width: 13px;
    height: 13px;
    border-radius: 50%;
    background: var(--seelen-accent-color, #4cc2ff);
    color: #0a0c10;
    font-size: 9px;
    font-weight: 700;
    line-height: 13px;
    text-align: center;
  }
  .cap-grant.cap-grant-ok .cg-badge {
    background: #3ddc84;
  }

  .cg-app {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: 600;
  }

  .cg-count {
    flex: none;
    font-size: 9px;
    padding: 1px 4px;
    border-radius: 3px;
    background: color-mix(in srgb, var(--seelen-accent-color, #4cc2ff) 13%, transparent);
    color: var(--seelen-accent-color, #4cc2ff);
  }

  .cg-health {
    flex: none;
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: #f0b429;
  }
  .cg-health.cg-health-ok {
    background: #3ddc84;
  }

  .cg-dismiss {
    flex: none;
    width: 16px;
    height: 16px;
    display: grid;
    place-items: center;
    margin: 0;
    padding: 0;
    border: 0;
    border-radius: 3px;
    background: transparent;
    color: inherit;
    font-size: 9px;
    opacity: 0.6;
    cursor: pointer;
  }
  .cg-dismiss:hover {
    opacity: 1;
    background: rgba(255, 255, 255, 0.08);
  }

  @keyframes cg-in {
    from {
      opacity: 0;
      transform: translateX(6px);
    }
    to {
      opacity: 1;
      transform: none;
    }
  }
</style>
