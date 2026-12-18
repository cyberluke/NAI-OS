<script lang="ts">
  import { untrack } from "svelte";
  import { options } from "./options";
  import { state as globalState } from "./state.svelte";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import Icon from "libs/ui/svelte/components/Icon/Icon.svelte";
  import { Widget } from "@seelen-ui/lib";
  import { t } from "./i18n";
  import { MissingIcon } from "libs/ui/svelte/components/Icon";

  $effect(() => {
    untrack(() => {
      void Widget.getCurrent().ready();
    });
  });

  let installUpdates = $state(true);
  const willInstallUpdates = $derived(globalState.hasPendingOsUpdates && installUpdates);

  function onCancel() {
    Widget.self.hide();
  }
</script>

<svelte:window
  onclick={onCancel}
  onkeydown={(e) => {
    if (e.key === "Escape") {
      onCancel();
    }
  }}
/>

{#if globalState.primaryMonitor}
  <div
    class="power-menu-monitor"
    class:is-open={globalState.isOpen}
    style:position="fixed"
    style:inset="0"
  >
    <div class="power-menu-scrim" aria-hidden="true"></div>

    <div
      class="power-popup"
      role="dialog"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={() => {}}
    >
      <div class="power-menu-header">
        <div class="power-menu-user">
          {#if globalState.user.profilePicturePath}
            <img
              class="power-menu-user-profile"
              src={convertFileSrc(globalState.user.profilePicturePath)}
              alt=""
            />
          {:else}
            <MissingIcon class="power-menu-user-profile" />
          {/if}
          <div class="power-menu-user-info">
            <div class="power-menu-bye-bye">{$t("goodbye", { 0: globalState.user.name })}</div>
            <div class="power-menu-user-email">{globalState.user.email}</div>
          </div>
        </div>
      </div>

      {#if globalState.hasPendingOsUpdates}
        <label class="power-menu-updates">
          <span class="power-menu-updates-message">{$t("pending_updates")}</span>
          <input type="checkbox" data-skin="switch" bind:checked={installUpdates} />
        </label>
      {/if}

      <div class="power-menu-separator"></div>

      <ul class="power-menu-list">
        {#each options as option, index (option.key)}
          {@const showUpdate = willInstallUpdates && !!option.updateKey}
          <li style:--item-index={index}>
            <button
              onclick={() => {
                option.onClick(willInstallUpdates);
                onCancel();
              }}
              class="power-menu-item"
            >
              <div class="power-menu-item-icon-wrapper">
                <Icon iconName={option.icon as any} />
                {#if showUpdate}
                  <span class="power-menu-item-update-badge"></span>
                {/if}
              </div>
              <span class="power-menu-item-label">{$t(showUpdate ? option.updateKey! : option.key)}</span>
            </button>
          </li>
        {/each}
      </ul>
    </div>
  </div>
{/if}

<style>
  /* Theme injects body { background-color: rgba(0, 0, 0, 0.4); } after index.css.
     Keep body transparent so .power-menu-scrim owns the GPU-composited opacity fade. */
  :global(html body) {
    background-color: transparent;
  }

  /* Snap :root back to opacity: 1 when opening so it does not double-multiply
     the scrim/popup entrance curves; keep shared hide transition on close. */
  :global(html:root:not([data-widget-hidden])) {
    transition: none;
  }

  .power-menu-monitor {
    isolation: isolate;
  }

  .power-menu-scrim {
    position: fixed;
    inset: 0;
    z-index: 0;
    background-color: rgba(0, 0, 0, 0.4);
    opacity: 0;
    pointer-events: none;
  }

  .power-menu-monitor.is-open .power-menu-scrim {
    animation: power-scrim-fade 180ms cubic-bezier(0.22, 1, 0.36, 1) both;
    will-change: opacity;
  }

  .power-menu-monitor > .power-popup {
    position: relative;
    z-index: 1;
    opacity: 0;
    transform: scale3d(0.9, 0.9, 1);
    transform-origin: center center;
  }

  .power-menu-monitor.is-open > .power-popup {
    animation: power-popup-bloom 200ms cubic-bezier(0.22, 1, 0.36, 1) both;
    will-change: transform, opacity;
  }

  /* Staggered entrance lives on <li> so button.power-menu-item keeps full
     control over hover/active transforms without animation-fill-mode conflict. */
  .power-menu-monitor > .power-popup .power-menu-list > li {
    opacity: 0;
    transform: translate3d(0, 8px, 0) scale3d(0.95, 0.95, 1);
  }

  .power-menu-monitor.is-open > .power-popup .power-menu-list > li {
    animation: power-item-enter 180ms cubic-bezier(0.22, 1, 0.36, 1) both;
    animation-delay: calc(40ms + var(--item-index, 0) * 25ms);
    will-change: transform, opacity;
  }

  /* Higher specificity than power-menu.scss so hover/press never animates box-shadow. */
  .power-menu-monitor > .power-popup .power-menu-list > li > button.power-menu-item {
    transform: scale3d(1, 1, 1);
    transition:
      transform 140ms cubic-bezier(0.22, 1, 0.36, 1),
      opacity 140ms ease;
    will-change: transform;
  }

  .power-menu-monitor > .power-popup .power-menu-list > li > button.power-menu-item:hover,
  .power-menu-monitor > .power-popup .power-menu-list > li > button.power-menu-item:focus-visible {
    transform: scale3d(1.03, 1.03, 1);
  }

  .power-menu-monitor > .power-popup .power-menu-list > li > button.power-menu-item:active {
    transform: scale3d(0.96, 0.96, 1);
    transition-duration: 75ms;
  }

  @keyframes power-scrim-fade {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }

  @keyframes power-popup-bloom {
    from {
      opacity: 0;
      transform: scale3d(0.9, 0.9, 1);
    }
    to {
      opacity: 1;
      transform: scale3d(1, 1, 1);
    }
  }

  @keyframes power-item-enter {
    from {
      opacity: 0;
      transform: translate3d(0, 8px, 0) scale3d(0.95, 0.95, 1);
    }
    to {
      opacity: 1;
      transform: translate3d(0, 0, 0) scale3d(1, 1, 1);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    :global(html:root[data-widget-hidden]) {
      transition: none;
    }

    .power-menu-monitor.is-open .power-menu-scrim {
      animation: none;
      opacity: 1;
      will-change: auto;
    }

    .power-menu-monitor.is-open > .power-popup {
      animation: none;
      opacity: 1;
      transform: scale3d(1, 1, 1);
      will-change: auto;
    }

    .power-menu-monitor.is-open > .power-popup .power-menu-list > li {
      animation: none;
      animation-delay: 0ms;
      opacity: 1;
      transform: none;
      will-change: auto;
    }

    .power-menu-monitor > .power-popup .power-menu-list > li > button.power-menu-item {
      transition: none;
      will-change: auto;
    }

    .power-menu-monitor > .power-popup .power-menu-list > li > button.power-menu-item:hover,
    .power-menu-monitor > .power-popup .power-menu-list > li > button.power-menu-item:focus-visible,
    .power-menu-monitor > .power-popup .power-menu-list > li > button.power-menu-item:active {
      transform: scale3d(1, 1, 1);
    }
  }
</style>
