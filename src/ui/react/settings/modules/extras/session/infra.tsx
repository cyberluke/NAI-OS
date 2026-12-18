import { invoke, SeelenCommand } from "@seelen-ui/lib";
import type { NaiAccountSnapshot, WidgetId } from "@seelen-ui/lib/types";
import { Avatar, Button, Tag, Tooltip } from "antd";
import { Icon } from "libs/ui/react/components/Icon/index.tsx";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import {
  naiAccount,
  naiDeviceStatus,
  refreshNaiDeviceStatus,
} from "../../../state/session.ts";
import cs from "./infra.module.css";

function formatUsdFromCredits(credits: number | undefined | null, currency = "USD"): string {
  const usd = (credits ?? 0) / 1_000_000;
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

function statusTagColor(state: NaiAccountSnapshot["authState"]): string {
  switch (state) {
    case "signed_in":
      return "green";
    case "offline":
      return "gold";
    case "expired":
    case "revoked":
      return "red";
    default:
      return "default";
  }
}

export function SessionView() {
  const { t } = useTranslation();
  const account = naiAccount.value;
  const device = naiDeviceStatus.value;

  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const isAnonymous = account.authState === "anonymous";
  const needsReauth = account.authState === "expired" || account.authState === "revoked";
  const displayName =
    account.user?.name?.trim() || account.user?.email || t("session.local_workstation");
  const avatarLetter = displayName[0]?.toUpperCase() ?? "N";
  const currency = account.wallet?.currency ?? "USD";

  const statusLabel = (() => {
    switch (account.authState) {
      case "signed_in":
        return t("session.status_signed_in");
      case "offline":
        return t("session.status_offline");
      case "expired":
        return t("session.status_expired");
      case "revoked":
        return t("session.status_revoked");
      default:
        return t("session.status_anonymous");
    }
  })();

  async function handleLogin(mode: "signin" | "signup" | "switch", switchAccount = false) {
    setBusyAction(mode);
    setErrorMsg(null);
    try {
      await invoke(SeelenCommand.NaiAccountLogin, { switchAccount, mode });
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyAction(null);
    }
  }

  async function handleRefresh() {
    setBusyAction("refresh");
    setErrorMsg(null);
    try {
      await Promise.all([
        invoke(SeelenCommand.NaiAccountRefresh),
        refreshNaiDeviceStatus(),
      ]);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyAction(null);
    }
  }

  async function handleLogout() {
    setBusyAction("logout");
    setErrorMsg(null);
    try {
      await invoke(SeelenCommand.NaiAccountLogout);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyAction(null);
    }
  }

  async function handleOpenPortal(path: string) {
    setErrorMsg(null);
    try {
      await invoke(SeelenCommand.NaiAccountOpenUrl, { path });
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  }

  function handleOpenLusiEnterprise() {
    void invoke(SeelenCommand.TriggerWidget, {
      payload: {
        id: "@seelen/lusi-widgets" as WidgetId,
        customArgs: { action: "open", tab: "enterprise" },
      },
    }).catch((err) => {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    });
  }

  const deviceSummaryText = (() => {
    if (!device || !device.installed) {
      return t("session.device_local_only");
    }
    if (device.hardwareBackedTpm) {
      return t("session.device_tpm_backed");
    }
    return `${t("session.device_registered")} (${device.status ?? "active"})`;
  })();

  return (
    <div className={cs.accountShell}>
      <div className={cs.profileCard}>
        <div className={cs.profileHeader}>
          <Avatar
            className={cs.avatar}
            size={60}
            src={account.user?.avatarUrl || undefined}
          >
            {!account.user?.avatarUrl && (isAnonymous ? <Icon iconName="TbCloud" /> : avatarLetter)}
          </Avatar>

          <div className={cs.profileInfo}>
            <div className={cs.titleRow}>
              <span className={cs.displayName}>{displayName}</span>
              <Tag color={statusTagColor(account.authState)} className={cs.statusTag}>
                {statusLabel}
              </Tag>
              {!isAnonymous && account.user && (
                <Tag color={account.user.emailVerified ? "blue" : "orange"} className={cs.statusTag}>
                  {account.user.emailVerified
                    ? t("session.verified")
                    : t("session.unverified")}
                </Tag>
              )}
              {account.supporter?.active && (
                <Tag color="magenta" className={cs.statusTag}>
                  {account.supporter.tierSlug ?? t("session.supporter_active")}
                </Tag>
              )}
            </div>

            {isAnonymous ? (
              <span className={cs.email}>{t("session.anonymous_description")}</span>
            ) : (
              <>
                {account.user?.email && <span className={cs.email}>{account.user.email}</span>}
                {account.lastSyncedAt && (
                  <span className={cs.syncTime}>
                    {t("session.last_synced")}: {new Date(account.lastSyncedAt).toLocaleString()}
                  </span>
                )}
              </>
            )}
          </div>
        </div>

        {(errorMsg || account.lastError) && (
          <p className={cs.error}>{errorMsg ?? account.lastError}</p>
        )}

        <div className={cs.actionRow}>
          {isAnonymous ? (
            <>
              <Tooltip placement="bottom" title={t("session.sign_in_hint")}>
                <Button
                  type="primary"
                  loading={busyAction === "signin"}
                  onClick={() => handleLogin("signin", false)}
                >
                  {t("session.sign_in")}
                </Button>
              </Tooltip>
              <Button
                loading={busyAction === "signup"}
                onClick={() => handleLogin("signup", false)}
              >
                {t("session.create_account")}
              </Button>
            </>
          ) : (
            <>
              {needsReauth && (
                <Button
                  type="primary"
                  loading={busyAction === "signin"}
                  onClick={() => handleLogin("signin", false)}
                >
                  {t("session.sign_in")}
                </Button>
              )}
              <Button
                loading={busyAction === "switch"}
                onClick={() => handleLogin("switch", true)}
              >
                {t("session.switch_account")}
              </Button>
              <Button
                loading={busyAction === "refresh"}
                onClick={handleRefresh}
              >
                {t("session.refresh")}
              </Button>
              <Button
                type="text"
                danger
                loading={busyAction === "logout"}
                onClick={handleLogout}
              >
                {t("session.logout")}
              </Button>
            </>
          )}
        </div>
      </div>

      <div className={cs.cardsGrid}>
        <div className={cs.subCard}>
          <div className={cs.subCardHeader}>
            <span className={cs.subCardTitle}>{t("session.wallet_title")}</span>
            {account.wallet?.status && (
              <Tag className={cs.statusTag}>{account.wallet.status}</Tag>
            )}
          </div>
          <div className={cs.walletMetrics}>
            <div className={cs.metricItem}>
              <span className={cs.metricLabel}>{t("session.wallet_available")}</span>
              <span className={cs.metricValue}>
                {account.wallet
                  ? formatUsdFromCredits(account.wallet.availableCredits, currency)
                  : "—"}
              </span>
            </div>
            <div className={cs.metricItem}>
              <span className={cs.metricLabel}>{t("session.wallet_reserved")}</span>
              <span className={cs.metricValue}>
                {account.wallet
                  ? formatUsdFromCredits(account.wallet.reservedCredits, currency)
                  : "—"}
              </span>
            </div>
            <div className={cs.metricItem}>
              <span className={cs.metricLabel}>{t("session.wallet_pending")}</span>
              <span className={cs.metricValue}>
                {account.wallet
                  ? formatUsdFromCredits(account.wallet.pendingPaymentCredits, currency)
                  : "—"}
              </span>
            </div>
          </div>
          <div className={cs.subCardActions}>
            <Button type="primary" size="small" onClick={() => handleOpenPortal("/account/#wallet")}>
              {t("session.add_funds")}
            </Button>
            <Button size="small" onClick={() => handleOpenPortal("/account/")}>
              {t("session.manage_billing")}
            </Button>
          </div>
        </div>

        <div className={cs.subCard}>
          <div className={cs.subCardHeader}>
            <span className={cs.subCardTitle}>{t("session.supporter_title")}</span>
            <Tag color={account.supporter?.active ? "magenta" : "default"} className={cs.statusTag}>
              {account.supporter?.active ? t("session.supporter_active") : t("session.supporter_inactive")}
            </Tag>
          </div>
          <p className={cs.subCardBody}>
            {account.supporter?.active
              ? `${account.supporter.tierSlug ?? t("session.supporter_active")}${
                account.supporter.currentPeriodEnd
                  ? ` · ${new Date(account.supporter.currentPeriodEnd).toLocaleDateString()}`
                  : ""
              }`
              : t("session.supporter_description")}
          </p>
          <div className={cs.subCardActions}>
            <Button size="small" onClick={() => handleOpenPortal("/support/")}>
              {t("session.support_project")}
            </Button>
          </div>
        </div>

        <div className={cs.subCard}>
          <div className={cs.subCardHeader}>
            <span className={cs.subCardTitle}>{t("session.compute_title")}</span>
            <Tag color={account.activeComputeCount > 0 ? "processing" : "default"} className={cs.statusTag}>
              {account.activeComputeCount} {t("session.compute_active_label")}
            </Tag>
          </div>
          <p className={cs.subCardBody}>
            {account.activeComputeCount > 0
              ? t("session.compute_active_hint", { count: account.activeComputeCount })
              : t("session.compute_idle_hint")}
          </p>
          <div className={cs.subCardActions}>
            <Button size="small" type="primary" ghost onClick={handleOpenLusiEnterprise}>
              {t("session.open_lusi_enterprise")}
            </Button>
          </div>
        </div>

        <div className={cs.subCard}>
          <div className={cs.subCardHeader}>
            <span className={cs.subCardTitle}>{t("session.security_title")}</span>
          </div>
          <p className={cs.subCardBody}>{deviceSummaryText}</p>
          {!isAnonymous && account.user && (
            <p className={cs.subCardMeta}>
              {t("session.passkeys_label")}: {account.user.passkeyCount}
            </p>
          )}
          <div className={cs.subCardActions}>
            <Button size="small" onClick={() => handleOpenPortal("/account/#security")}>
              {t("session.connected_sessions")}
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
