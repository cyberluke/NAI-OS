import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";
import { dialog } from "@seelen-ui/lib/tauri";
import { Button, Tag, message } from "antd";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { SettingsGroup, SettingsOption, SettingsSubGroup } from "../../components/SettingsBox/index.tsx";
import cs from "./infra.module.css";

interface PackageStatusView {
  id: string;
  title: string;
  description: string;
  bundledVersion: string;
  activeVersion: string | null;
  effectiveVersion: string;
  previousVersion: string | null;
  availableVersion: string | null;
  availableSizeBytes: number | null;
  availableUrl: string | null;
  updateAvailable: boolean;
  canRollback: boolean;
  installedAt: string | null;
  widgets: string[];
  catalogs: string[];
  hotReloadable: boolean;
}

interface PackagesOverview {
  coreVersion: string;
  indexUrl: string;
  lastCheckedAt: string | null;
  lastCheckError: string | null;
  packages: PackageStatusView[];
}

function formatSize(bytes: number | null): string {
  if (!bytes || bytes <= 0) return "";
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function asOverview(raw: unknown): PackagesOverview | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const candidate = raw as Record<string, unknown>;
  if (!Array.isArray(candidate.packages)) return null;
  return candidate as unknown as PackagesOverview;
}

export function ComponentUpdates() {
  const { t } = useTranslation();
  const [overview, setOverview] = useState<PackagesOverview | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    let active = true;
    terminalBus
      .invoke(TerminalCommand.NaiPackagesList)
      .then((res) => {
        const next = asOverview(res);
        if (active && next) setOverview(next);
      })
      .catch(() => {});

    let unlisten: (() => void) | undefined;
    void terminalBus
      .subscribe(TerminalEvent.NaiPackagesChanged, (ev) => {
        const next = asOverview(ev.payload);
        if (active && next) setOverview(next);
      })
      .then((fn) => {
        if (active) {
          unlisten = fn;
        } else {
          fn();
        }
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  async function onCheckUpdates() {
    setChecking(true);
    try {
      const next = asOverview(await terminalBus.invoke(TerminalCommand.NaiPackagesCheck, { indexUrl: null }));
      if (next) setOverview(next);
    } catch (err) {
      message.error(String(err));
    } finally {
      setChecking(false);
    }
  }

  async function onUpdateAll() {
    setBusyId("__all__");
    try {
      const next = asOverview(await terminalBus.invoke(TerminalCommand.NaiPackagesUpdateAll));
      if (next) setOverview(next);
      message.success(t("extras.packages_updated"));
    } catch (err) {
      message.error(String(err));
    } finally {
      setBusyId(null);
    }
  }

  async function onInstallPackage(id: string) {
    setBusyId(id);
    try {
      const next = asOverview(await terminalBus.invoke(TerminalCommand.NaiPackagesInstall, { id }));
      if (next) setOverview(next);
      message.success(t("extras.packages_updated"));
    } catch (err) {
      message.error(String(err));
    } finally {
      setBusyId(null);
    }
  }

  async function onInstallFromFile() {
    try {
      const selected = await dialog.open({
        multiple: false,
        filters: [{ name: "NAI Package", extensions: ["nai-pkg"] }],
      });
      if (!selected || typeof selected !== "string") return;
      setBusyId("__local__");
      const next = asOverview(await terminalBus.invoke(TerminalCommand.NaiPackagesInstallLocal, { path: selected }));
      if (next) setOverview(next);
      message.success(t("extras.packages_updated"));
    } catch (err) {
      message.error(String(err));
    } finally {
      setBusyId(null);
    }
  }

  async function onRollback(id: string) {
    setBusyId(id);
    try {
      const next = asOverview(await terminalBus.invoke(TerminalCommand.NaiPackagesRollback, { id }));
      if (next) setOverview(next);
      message.success(t("extras.packages_reverted"));
    } catch (err) {
      message.error(String(err));
    } finally {
      setBusyId(null);
    }
  }

  if (!overview) return null;

  const updatesCount = overview.packages.filter((p) => p.updateAvailable).length;

  return (
    <SettingsGroup>
      <SettingsSubGroup
        label={
          <SettingsOption
            label={t("extras.packages_title")}
            description={t("extras.packages_description")}
            action={
              <div style={{ display: "flex", gap: "8px", alignItems: "center" }}>
                {updatesCount > 0 && (
                  <Button
                    type="primary"
                    size="small"
                    loading={busyId === "__all__"}
                    disabled={busyId !== null && busyId !== "__all__"}
                    onClick={onUpdateAll}
                  >
                    {t("extras.packages_update_all")} ({updatesCount})
                  </Button>
                )}
                <Button
                  size="small"
                  loading={checking}
                  disabled={busyId !== null}
                  onClick={onCheckUpdates}
                >
                  {t("extras.packages_check")}
                </Button>
                <Button
                  size="small"
                  loading={busyId === "__local__"}
                  disabled={busyId !== null && busyId !== "__local__"}
                  onClick={onInstallFromFile}
                >
                  {t("extras.packages_install_file")}
                </Button>
              </div>
            }
          />
        }
      >
        {overview.packages.map((pkg) => {
          const isBusy = busyId === pkg.id || busyId === "__all__";
          const sizeLabel = formatSize(pkg.availableSizeBytes);
          return (
            <SettingsOption
              key={pkg.id}
              label={
                <span style={{ display: "inline-flex", alignItems: "center", gap: "8px" }}>
                  <span>{pkg.title}</span>
                  <span className={cs.version}>v{pkg.effectiveVersion}</span>
                  {pkg.activeVersion && <Tag color="blue">{t("extras.packages_custom")}</Tag>}
                  {pkg.updateAvailable && pkg.availableVersion && (
                    <Tag color="green">
                      v{pkg.availableVersion}
                      {sizeLabel ? ` · ${sizeLabel}` : ""}
                    </Tag>
                  )}
                </span>
              }
              description={pkg.description}
              action={
                <div style={{ display: "flex", gap: "8px", alignItems: "center" }}>
                  {pkg.updateAvailable && (
                    <Button
                      type="primary"
                      size="small"
                      loading={isBusy}
                      disabled={busyId !== null && !isBusy}
                      onClick={() => onInstallPackage(pkg.id)}
                    >
                      {t("extras.packages_update")}
                    </Button>
                  )}
                  {pkg.canRollback && (
                    <Button
                      size="small"
                      loading={isBusy}
                      disabled={busyId !== null && !isBusy}
                      onClick={() => onRollback(pkg.id)}
                    >
                      {t("extras.packages_revert")}
                    </Button>
                  )}
                  {!pkg.updateAvailable && !pkg.canRollback && (
                    <span className={cs.version}>{t("extras.packages_up_to_date")}</span>
                  )}
                </div>
              }
            />
          );
        })}
      </SettingsSubGroup>
    </SettingsGroup>
  );
}
