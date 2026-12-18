import { invoke, SeelenCommand } from "@seelen-ui/lib";
import { terminalBus, TerminalCommand } from "@nai/terminal-bus";
import { process } from "@seelen-ui/lib/tauri";
import { Icon } from "libs/ui/react/components/Icon/index.tsx";
import { Button, Select, Switch, Tooltip } from "antd";
import { useTranslation } from "react-i18next";

import { EnvConfig } from "../shared/config/infra.ts";
import { restartNaiOs } from "../shared/restart.ts";
import cs from "./infra.module.css";

import {
  $backupStatus,
  getBackupSyncEnabled,
  getDrpc,
  getStreamingMode,
  getUpdaterSettings,
  patchUpdaterSettings,
  setBackupSyncEnabled,
  setDrpc,
  setStreamingMode,
} from "./application.ts";

import { SettingsGroup, SettingsOption, SettingsSubGroup } from "../../components/SettingsBox/index.tsx";
import { UpdateChannel } from "@seelen-ui/lib/types";
import { ComponentUpdates } from "./ComponentUpdates.tsx";
import { SessionView } from "./session/infra.tsx";
import { naiAccount, session } from "../../state/session.ts";

const [isDevMode, isMsixBuild, isFixed] = await Promise.all([
  invoke(SeelenCommand.IsDevMode),
  invoke(SeelenCommand.IsAppxPackage),
  invoke(SeelenCommand.HasFixedRuntime),
]);

export function Information() {
  const drpc = getDrpc();
  const streamingMode = getStreamingMode();
  const updaterSettings = getUpdaterSettings();
  const backupSyncEnabled = getBackupSyncEnabled();
  const backupStatus = $backupStatus.value;

  const { t } = useTranslation();

  function onToggleDrpc(value: boolean) {
    setDrpc(value);
  }

  function onToggleStreamingMode(value: boolean) {
    setStreamingMode(value);
  }

  function onChangeUpdateChannel(channel: UpdateChannel) {
    patchUpdaterSettings({ channel });
  }

  function onToggleBackupSync(value: boolean) {
    setBackupSyncEnabled(value);
  }

  async function exportNaiBackup() {
    try {
      const payload = await terminalBus.invoke(TerminalCommand.NaiBackupExport);
      await invoke(SeelenCommand.WriteFile, {
        filename: "nai-backup.json",
        content: JSON.stringify(payload, null, 2),
      });
    } catch (err) {
      console.warn("NAI backup export unavailable:", err);
    }
  }

  async function importNaiBackup() {
    try {
      const content = await invoke(SeelenCommand.ReadFile, { filename: "nai-backup.json" });
      await terminalBus.invoke(TerminalCommand.NaiBackupImport, { payload: JSON.parse(content) });
    } catch (err) {
      console.warn("NAI backup import unavailable:", err);
    }
  }

  const lastSyncLabel = backupStatus.lastSync
    ? new Date(backupStatus.lastSync).toLocaleString()
    : t("extras.backup_never_synced");

  return (
    <div className={cs.info}>
      <div className={cs.sessionContainer}>
        <SessionView />
      </div>

      <SettingsGroup>
        <SettingsSubGroup label="NAI OS">
          <SettingsOption
            label={t("extras.version")}
            description={isFixed ? t("extras.version_fixed") : false}
            action={
              <span className={cs.version}>
                v{EnvConfig.version} {isDevMode && "(dev)"} {isMsixBuild && "(msix)"} {isFixed && "(fixed)"}
              </span>
            }
          />

          {!isFixed && !isMsixBuild && (
            <SettingsOption
              label={t("update.channel")}
              action={
                <Select
                  value={updaterSettings.channel}
                  onChange={onChangeUpdateChannel}
                  options={Object.values(UpdateChannel).map((c) => ({
                    value: c,
                    label: c,
                  }))}
                />
              }
            />
          )}
        </SettingsSubGroup>
      </SettingsGroup>

      <ComponentUpdates />

      <SettingsGroup>
        <SettingsSubGroup
          label={
            <SettingsOption
              label={t("extras.backup_group")}
              action={
                session.value || naiAccount.value.authState === "signed_in"
                  ? <span className={cs.version}>{lastSyncLabel}</span>
                  : null
              }
            />
          }
        >
          {(session.value || naiAccount.value.authState === "signed_in") && (
            <SettingsOption
              label={t("extras.backup_sync")}
              description={t("extras.backup_sync_description")}
              action={<Switch value={backupSyncEnabled} onChange={onToggleBackupSync} />}
            />
          )}
          <SettingsOption
            label={t("extras.backup_export")}
            action={<Button onClick={exportNaiBackup}>{t("apps_configurations.export")}</Button>}
          />
          <SettingsOption
            label={t("extras.backup_import")}
            action={<Button onClick={importNaiBackup}>{t("apps_configurations.import")}</Button>}
          />
        </SettingsSubGroup>
      </SettingsGroup>

      <SettingsGroup>
        <SettingsOption
          label={t("extras.discord_rpc")}
          description={t("extras.discord_rpc_description")}
          action={<Switch value={drpc} onChange={onToggleDrpc} />}
        />

        <SettingsOption
          label={t("extras.streaming_mode")}
          description={t("extras.streaming_mode_description")}
          action={<Switch value={streamingMode} onChange={onToggleStreamingMode} />}
        />
      </SettingsGroup>

      <SettingsGroup>
        <SettingsOption>
          <b style={{ display: "flex", alignItems: "center", gap: "4px" }}>
            {t("extras.clear_icons")}
            <Tooltip title={t("extras.clear_icons_tooltip")}>
              <Icon iconName="LuCircleHelp" />
            </Tooltip>
          </b>
          <Button
            type="dashed"
            danger
            onClick={() => invoke(SeelenCommand.StateDeleteCachedIcons)}
            style={{ width: "50px" }}
          >
            <Icon iconName="IoReload" size={12} />
          </Button>
        </SettingsOption>
      </SettingsGroup>

      <SettingsGroup>
        <SettingsOption>
          <b>{t("extras.relaunch")}</b>
          <Button type="dashed" onClick={() => restartNaiOs()} style={{ width: "50px" }}>
            <Icon iconName="IoReload" size={12} />
          </Button>
        </SettingsOption>
        <SettingsOption>
          <b>{t("extras.exit")}</b>
          <Button type="dashed" danger onClick={() => process.exit(0)} style={{ width: "50px" }}>
            <Icon iconName="IoClose" />
          </Button>
        </SettingsOption>
      </SettingsGroup>
    </div>
  );
}
