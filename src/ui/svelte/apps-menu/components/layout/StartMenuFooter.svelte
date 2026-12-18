<script lang="ts">
  import { t } from "../../i18n";
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  import type { WidgetId } from "@seelen-ui/lib/types";
  import { globalState } from "../../state/mod.svelte";
  import { StartDisplayMode } from "../../constants";
  import { Icon } from "libs/ui/svelte/components/Icon";
  import { convertFileSrc } from "@tauri-apps/api/core";

  const cloudAccount = $derived(globalState.naiAccount);

  function formatCreditsUsd(credits: number, currency: string): string {
    const usd = credits / 1_000_000;
    try {
      return new Intl.NumberFormat(undefined, {
        style: "currency",
        currency: currency || "USD",
        minimumFractionDigits: 2,
        maximumFractionDigits: 2,
      }).format(usd);
    } catch {
      return `$${usd.toFixed(2)}`;
    }
  }

  const cloudPillLabel = $derived.by(() => {
    switch (cloudAccount.authState) {
      case "signed_in":
        return cloudAccount.wallet
          ? formatCreditsUsd(cloudAccount.wallet.availableCredits, cloudAccount.wallet.currency)
          : $t("nai_cloud.signed_in");
      case "offline":
        return $t("nai_cloud.offline");
      case "expired":
      case "revoked":
        return $t("nai_cloud.reauth");
      default:
        return $t("nai_cloud.local");
    }
  });

  const cloudPillTitle = $derived.by(() => {
    if (cloudAccount.authState === "anonymous") {
      return $t("nai_cloud.tooltip_local");
    }
    const identity = cloudAccount.user?.name || cloudAccount.user?.email || $t("nai_cloud.signed_in");
    return `${identity} (${cloudPillLabel})`;
  });

  function openUserMenu() {
    invoke(SeelenCommand.TriggerWidget, {
      payload: { id: "@seelen/user-menu" as WidgetId },
    });
  }

  function openCloudAccount() {
    if (cloudAccount.authState === "anonymous") {
      openUserMenu();
      return;
    }
    invoke(SeelenCommand.TriggerWidget, {
      payload: {
        id: "@seelen/settings" as WidgetId,
        customArgs: { route: "/extras" },
      },
    });
  }

  function openAppSettings() {
    invoke(SeelenCommand.TriggerWidget, {
      payload: { id: "@seelen/settings" as WidgetId },
    });
  }

  function openPowerMenu() {
    invoke(SeelenCommand.TriggerWidget, {
      payload: { id: "@seelen/power-menu" as WidgetId },
    });
  }
</script>

<div class="apps-menu-footer">
  <div class="apps-menu-footer-left">
    <button data-skin="transparent" class="user-profile" onclick={openUserMenu}>
      {#if globalState.user.profilePicturePath}
        <img
          class="user-profile-picture"
          src={convertFileSrc(globalState.user.profilePicturePath)}
          alt={globalState.user.name}
        />
      {:else}
        <Icon class="user-profile-picture" iconName="PiFolderUser" />
      {/if}

      <span>{globalState.user.name}</span>
    </button>

    <button
      data-skin="transparent"
      class="nai-cloud-pill"
      data-auth-state={cloudAccount.authState}
      onclick={openCloudAccount}
      title={cloudPillTitle}
    >
      <span class="nai-cloud-dot"></span>
      <span>{cloudPillLabel}</span>
    </button>
  </div>

  <div class="apps-menu-footer-right">
    <button data-skin="transparent" onclick={openAppSettings} title={$t("app_settings")}>
      <Icon iconName="RiSettings4Fill" />
    </button>

    <button data-skin="transparent" onclick={openPowerMenu} title={$t("power_menu")}>
      <Icon iconName="IoPower" />
    </button>

    <button
      data-skin="transparent"
      onclick={() => {
        globalState.displayMode =
          globalState.displayMode === StartDisplayMode.Normal
            ? StartDisplayMode.Fullscreen
            : StartDisplayMode.Normal;
      }}
    >
      <Icon
        iconName={globalState.displayMode === StartDisplayMode.Fullscreen
          ? "IoContract"
          : "IoExpand"}
      />
    </button>
  </div>
</div>
