<script lang="ts">
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import type { NaiAccountSnapshot, ResourceId } from "@seelen-ui/lib/types";
  import Icon from "libs/ui/svelte/components/Icon/Icon.svelte";
  import { t } from "../i18n";
  import { buildBugReportMailto } from "../domain/reportBug";

  interface Props {
    account: NaiAccountSnapshot;
  }

  let { account }: Props = $props();
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);

  const isAnonymous = $derived(account.authState === "anonymous");
  const isNeedsReauth = $derived(
    account.authState === "expired" || account.authState === "revoked",
  );
  const displayName = $derived(
    account.user?.name?.trim() || account.user?.email || $t("nai_account.guest_name"),
  );
  const initials = $derived.by(() => {
    const src = displayName.trim();
    if (!src) return "N";
    const parts = src.split(/\s+/).filter(Boolean);
    if (parts.length >= 2) {
      return `${parts[0]![0] ?? ""}${parts[1]![0] ?? ""}`.toUpperCase();
    }
    return src.slice(0, 2).toUpperCase();
  });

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

  const walletText = $derived.by(() => {
    if (!account.wallet) return "$0.00";
    return formatCreditsUsd(account.wallet.availableCredits, account.wallet.currency);
  });

  const statusLabel = $derived.by(() => {
    switch (account.authState) {
      case "signed_in":
        return $t("nai_account.status_signed_in");
      case "offline":
        return $t("nai_account.status_offline");
      case "expired":
        return $t("nai_account.status_expired");
      case "revoked":
        return $t("nai_account.status_revoked");
      default:
        return $t("nai_account.status_anonymous");
    }
  });

  async function signIn(mode: "signin" | "signup" | "switch", switchAccount = false) {
    busy = true;
    errorMsg = null;
    try {
      await invoke(SeelenCommand.NaiAccountLogin, { switchAccount, mode });
    } catch (err) {
      errorMsg = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }

  async function signOutCloud() {
    busy = true;
    errorMsg = null;
    try {
      await invoke(SeelenCommand.NaiAccountLogout);
    } catch (err) {
      errorMsg = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }

  async function refreshCloud() {
    busy = true;
    errorMsg = null;
    try {
      await invoke(SeelenCommand.NaiAccountRefresh);
    } catch (err) {
      errorMsg = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }

  async function openPortal(path: string) {
    errorMsg = null;
    try {
      await invoke(SeelenCommand.NaiAccountOpenUrl, { path });
    } catch (err) {
      errorMsg = err instanceof Error ? err.message : String(err);
    }
  }

  async function reportBug() {
    errorMsg = null;
    try {
      await invoke(SeelenCommand.OpenFile, { path: buildBugReportMailto() });
    } catch (err) {
      errorMsg = err instanceof Error ? err.message : String(err);
    }
  }

  function openAccountSettings() {
    void invoke(SeelenCommand.TriggerWidget, {
      payload: {
        id: "@seelen/settings" as ResourceId,
        customArgs: { route: "/extras" },
      },
    });
  }

  function continueLocally() {
    void Widget.getCurrent().hide();
  }
</script>

<div class="nai-account-card" data-auth-state={account.authState}>
  {#if isAnonymous}
    <div class="nai-account-anon-header">
      <div class="nai-account-avatar nai-account-avatar-anon">
        <Icon iconName="TbCloud" />
      </div>
      <div class="nai-account-meta">
        <div class="nai-account-name-row">
          <span class="nai-account-name">{$t("nai_account.local_mode_title")}</span>
          <span class="nai-account-badge nai-account-badge-muted">
            {$t("nai_account.optional_badge")}
          </span>
        </div>
        <p class="nai-account-hint">{$t("nai_account.local_hint")}</p>
      </div>
    </div>

    <div class="nai-account-actions">
      <button
        class="nai-account-btn nai-account-btn-primary"
        disabled={busy}
        onclick={() => signIn("signin", false)}
      >
        <Icon iconName="TbLogin" />
        <span>{$t("nai_account.sign_in")}</span>
      </button>
      <button
        class="nai-account-btn"
        disabled={busy}
        onclick={() => signIn("signup", false)}
      >
        <Icon iconName="TbUserPlus" />
        <span>{$t("nai_account.create_account")}</span>
      </button>
    </div>

    <div class="nai-account-divider" role="separator"></div>

    <div class="nai-account-actions nai-account-actions-footer">
      <button
        class="nai-account-btn nai-account-btn-bug"
        onclick={reportBug}
        title={$t("nai_account.report_bug_hint")}
      >
        <Icon iconName="TbBug" />
        <span>{$t("nai_account.report_bug")}</span>
      </button>
      <button class="nai-account-btn nai-account-btn-subtle" onclick={continueLocally}>
        <span>{$t("nai_account.continue_locally")}</span>
      </button>
    </div>
  {:else}
    <div class="nai-account-header">
      {#if account.user?.avatarUrl}
        <img class="nai-account-avatar" src={account.user.avatarUrl} alt={displayName} />
      {:else}
        <div class="nai-account-avatar nai-account-avatar-initials">{initials}</div>
      {/if}

      <div class="nai-account-meta">
        <div class="nai-account-name-row">
          <span class="nai-account-name">{displayName}</span>
          <span class="nai-account-badge" data-state={account.authState}>
            {statusLabel}
          </span>
        </div>
        {#if account.user?.email}
          <div class="nai-account-email">{account.user.email}</div>
        {/if}
      </div>

      {#if account.supporter?.active}
        <div class="nai-account-supporter-pill">
          <Icon iconName="TbHeart" />
          <span>{account.supporter.tierSlug ?? $t("nai_account.supporter_active")}</span>
        </div>
      {/if}

      {#if account.authState === "offline" || account.authState === "signed_in"}
        <button
          class="nai-account-icon-btn"
          disabled={busy}
          onclick={refreshCloud}
          title={$t("nai_account.refresh")}
          aria-label={$t("nai_account.refresh")}
        >
          <Icon iconName="TbRefresh" />
        </button>
      {/if}
    </div>

    <div class="nai-account-metrics">
      <div class="nai-account-metric">
        <span class="nai-account-metric-label">{$t("nai_account.wallet_balance")}</span>
        <span class="nai-account-metric-value">{walletText}</span>
      </div>
      <div class="nai-account-metric">
        <span class="nai-account-metric-label">{$t("nai_account.compute_sessions")}</span>
        <span class="nai-account-metric-value">
          {account.activeComputeCount}
          {$t("nai_account.active_unit")}
        </span>
      </div>
    </div>

    {#if isNeedsReauth || account.lastError}
      <div class="nai-account-notice" data-state={account.authState}>
        <div class="nai-account-notice-content">
          <Icon iconName="TbAlertCircle" class="nai-account-notice-icon" />
          <span class="nai-account-notice-text">{account.lastError ?? statusLabel}</span>
        </div>
        {#if isNeedsReauth}
          <button
            class="nai-account-btn nai-account-btn-primary nai-account-notice-cta"
            disabled={busy}
            onclick={() => signIn("signin", false)}
          >
            <span>{$t("nai_account.sign_in_again")}</span>
          </button>
        {/if}
      </div>
    {/if}

    <div class="nai-account-actions">
      <button
        class="nai-account-btn nai-account-btn-primary"
        onclick={() => openPortal("/account/#wallet")}
      >
        <Icon iconName="TbWallet" />
        <span>{$t("nai_account.add_funds")}</span>
      </button>
      <button class="nai-account-btn" onclick={openAccountSettings}>
        <Icon iconName="RiSettings3Fill" />
        <span>{$t("nai_account.account_settings")}</span>
      </button>
      <button
        class="nai-account-btn"
        disabled={busy}
        onclick={() => signIn("switch", true)}
      >
        <Icon iconName="TbSwitchHorizontal" />
        <span>{$t("nai_account.switch_account")}</span>
      </button>
      <button
        class="nai-account-btn nai-account-btn-support"
        onclick={() => openPortal("/support/")}
      >
        <Icon iconName="TbHeart" />
        <span>{$t("nai_account.support_project")}</span>
      </button>
    </div>

    <div class="nai-account-divider" role="separator"></div>

    <div class="nai-account-actions nai-account-actions-footer">
      <button
        class="nai-account-btn nai-account-btn-bug"
        onclick={reportBug}
        title={$t("nai_account.report_bug_hint")}
      >
        <Icon iconName="TbBug" />
        <span>{$t("nai_account.report_bug")}</span>
      </button>
      <button
        class="nai-account-btn nai-account-btn-danger"
        disabled={busy}
        onclick={signOutCloud}
        title={$t("nai_account.sign_out_hint")}
      >
        <Icon iconName="TbLogout" />
        <span>{$t("nai_account.sign_out")}</span>
      </button>
    </div>
  {/if}

  {#if errorMsg}
    <div class="nai-account-error">{errorMsg}</div>
  {/if}
</div>
