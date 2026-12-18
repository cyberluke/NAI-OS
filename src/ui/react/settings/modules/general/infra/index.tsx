import { SupportedLanguages } from "@seelen-ui/lib";
import { terminalBus, TerminalCommand } from "@nai/terminal-bus";
import { Button, Input, InputNumber, Select, Switch } from "antd";
import { useEffect, useState, useTransition } from "react";
import { useTranslation } from "react-i18next";

import { startup } from "../../shared/tauri/infra.ts";
import { autostart } from "../../../state/system.ts";
import {
  getDateFormat,
  getHardwareAcceleration,
  getLanguage,
  getPollingInterval,
  getStartOfWeek,
  getSuspendOnGameMode,
  setDateFormat,
  setHardwareAcceleration,
  setLanguage,
  setPollingInterval,
  setStartOfWeek,
  setSuspendOnGameMode,
} from "../application.ts";

import { SettingsGroup, SettingsOption } from "../../../components/SettingsBox/index.tsx";
import { Colors } from "./Colors.tsx";
import { PerformanceSettings } from "./Performance.tsx";

export function General() {
  const [changingAutostart, startTransition] = useTransition();

  const language = getLanguage();
  const dateFormat = getDateFormat();
  const startOfWeek = getStartOfWeek();
  const hardwareAcceleration = getHardwareAcceleration();
  const pollingInterval = getPollingInterval();
  const suspendOnGameMode = getSuspendOnGameMode();

  const { t } = useTranslation();
  const [prefs, setPrefs] = useState<Record<string, any>>({});
  const [oauth, setOauth] = useState<Record<string, any>>({});
  // Local drafts for secret fields. The backend never returns the real
  // (stored or built-in) values to the UI, so these start empty and are only
  // written to the store on blur. An empty value means "keep the stored / the
  // shared NAI OS value" — it clears any user override rather than wiping the
  // built-in key, and never wipes the stored OAuth client/secret.
  const [youtubeKeyDraft, setYoutubeKeyDraft] = useState("");
  const [youtubeClientIdDraft, setYoutubeClientIdDraft] = useState("");
  const [youtubeClientSecretDraft, setYoutubeClientSecretDraft] = useState("");

  useEffect(() => {
    terminalBus
      .invoke(TerminalCommand.NaiPrefsGet)
      .then((value) => setPrefs(value as Record<string, any>))
      .catch(() => {});
    terminalBus
      .invoke<Record<string, any>>(TerminalCommand.NaiYoutubeOauthStatus)
      .then((value) => setOauth(value))
      .catch(() => {});
  }, []);

  async function patchPrefs(patch: Record<string, unknown>) {
    try {
      const next = await terminalBus.invoke(TerminalCommand.NaiPrefsSet, { patch });
      setPrefs(next as Record<string, any>);
    } catch {
      // Optional extension unavailable in OSS-only mode
    }
  }

  function onAutoStart(value: boolean) {
    startTransition(async () => {
      try {
        if (value) {
          await startup.enable();
        } else {
          await startup.disable();
        }
        autostart.value = await startup.isEnabled();
      } catch (e) {
        console.error(e);
      }
    });
  }

  return (
    <>
      <SettingsGroup>
        <SettingsOption
          label={t("general.startup")}
          action={<Switch onChange={onAutoStart} value={autostart.value} loading={changingAutostart} />}
        />
      </SettingsGroup>

      <SettingsGroup>
        <SettingsOption
          label={t("general.language")}
          action={
            <Select
              showSearch
              filterOption={(_searching, option) => {
                if (!option) {
                  return true;
                }
                const searching = _searching.toLocaleLowerCase();
                let label = option.label.toLocaleLowerCase();
                let enLabel = option.enLabel.toLocaleLowerCase();
                return label.includes(searching) || enLabel.includes(searching);
              }}
              style={{ width: "200px" }}
              value={language}
              options={[...SupportedLanguages]}
              onSelect={(value) => setLanguage(value)}
            />
          }
        />

        <SettingsOption
          label={t("general.date_format")}
          description={
            <a
              href="https://momentjs.com/docs/#/displaying/format/"
              target="_blank"
              style={{ opacity: 0.8 }}
            >
              {t("general.date_format_how_to")}
            </a>
          }
          action={
            <Input
              style={{ width: "200px", maxWidth: "200px" }}
              placeholder="YYYY-MM-DD"
              value={dateFormat}
              onChange={(e) => {
                setDateFormat(e.currentTarget.value);
              }}
            />
          }
        />

        <SettingsOption
          label={t("general.start_of_week")}
          action={
            <Select
              style={{ width: "200px" }}
              value={startOfWeek}
              options={[
                { label: t("general.monday"), value: "Monday" },
                { label: t("general.sunday"), value: "Sunday" },
                { label: t("general.saturday"), value: "Saturday" },
              ]}
              onSelect={(value) => setStartOfWeek(value)}
            />
          }
        />
      </SettingsGroup>

      <Colors />

      <SettingsGroup>
        <SettingsOption
          label={t("general.hardware_acceleration")}
          description={t("general.hardware_acceleration_description")}
          action={<Switch onChange={setHardwareAcceleration} checked={hardwareAcceleration} />}
        />

        <SettingsOption
          label={t("general.suspend_on_game_mode")}
          description={t("general.suspend_on_game_mode_description")}
          action={<Switch onChange={setSuspendOnGameMode} checked={suspendOnGameMode} />}
        />

        <SettingsOption
          label={t("general.polling_interval")}
          description={t("general.polling_interval_description")}
          action={
            <InputNumber
              style={{ width: "100px" }}
              min={1}
              step={1}
              precision={0}
              value={pollingInterval}
              onChange={(value) => value !== null && setPollingInterval(value)}
            />
          }
        />
      </SettingsGroup>

      <PerformanceSettings />

      <SettingsGroup>
        <SettingsOption
          label={t("general.nai_group")}
          description={t("general.telemetry_opt_in_description")}
          action={
            <Switch
              checked={!!prefs.telemetryOptIn}
              onChange={(value) => patchPrefs({ telemetryOptIn: value })}
            />
          }
        />
        <SettingsOption
          label={t("general.youtube_key")}
          description={t("general.youtube_key_description")}
          action={
            <Input
              style={{ width: 260, fontFamily: "monospace" }}
              placeholder={t("general.youtube_key_placeholder")}
              value={youtubeKeyDraft}
              onChange={(e) => setYoutubeKeyDraft(e.currentTarget.value)}
              onBlur={() =>
                void patchPrefs({ youtubeApiKey: youtubeKeyDraft.trim() }).then(() => setYoutubeKeyDraft(""))}
              onPressEnter={() => {
                (document.activeElement as HTMLElement | null)?.blur();
              }}
            />
          }
        />
        <SettingsOption
          label={t("general.youtube_client_id")}
          description={t("general.youtube_client_id_description")}
          action={
            <Input
              style={{ width: 260, fontFamily: "monospace" }}
              placeholder={t("general.youtube_client_id_placeholder")}
              value={youtubeClientIdDraft}
              onChange={(e) => setYoutubeClientIdDraft(e.currentTarget.value)}
              onBlur={() =>
                void patchPrefs({ youtubeClientId: youtubeClientIdDraft.trim() }).then(() =>
                  setYoutubeClientIdDraft("")
                )}
              onPressEnter={() => {
                (document.activeElement as HTMLElement | null)?.blur();
              }}
            />
          }
        />
        <SettingsOption
          label={t("general.youtube_client_secret")}
          description={t("general.youtube_client_secret_description")}
          action={
            <Input.Password
              style={{ width: 260, fontFamily: "monospace" }}
              placeholder={t("general.youtube_client_secret_placeholder")}
              value={youtubeClientSecretDraft}
              onChange={(e) => setYoutubeClientSecretDraft(e.currentTarget.value)}
              onBlur={() =>
                void patchPrefs({ youtubeClientSecret: youtubeClientSecretDraft.trim() }).then(() =>
                  setYoutubeClientSecretDraft("")
                )}
              onPressEnter={() => {
                (document.activeElement as HTMLElement | null)?.blur();
              }}
            />
          }
        />
        <SettingsOption
          label={oauth.signedIn ? t("general.youtube_signed_in") : t("general.youtube_signin")}
          description={oauth.error ? <span style={{ color: "#ff6b6b" }}>{String(oauth.error)}</span> : undefined}
          action={
            <Button
              onClick={async () => {
                try {
                  await terminalBus.invoke(TerminalCommand.NaiYoutubeOauthStart);
                  setOauth(
                    await terminalBus.invoke<Record<string, any>>(TerminalCommand.NaiYoutubeOauthStatus),
                  );
                } catch {
                  // Optional extension unavailable in OSS-only mode
                }
              }}
            >
              {t("general.youtube_signin")}
            </Button>
          }
        />
        <SettingsOption
          label={t("general.launcher_placement")}
          action={
            <Select
              style={{ width: 200 }}
              value={prefs.launcherPlacement ?? "centered"}
              options={[
                { value: "centered", label: t("general.launcher_centered") },
                { value: "cursor", label: t("general.launcher_cursor") },
              ]}
              onSelect={(value) => patchPrefs({ launcherPlacement: value })}
            />
          }
        />
        <SettingsOption
          label={t("general.launcher_density")}
          action={
            <Select
              style={{ width: 200 }}
              value={prefs.launcherDensity ?? "comfortable"}
              options={[
                { value: "compact", label: "compact" },
                { value: "comfortable", label: "comfortable" },
                { value: "roomy", label: "roomy" },
              ]}
              onSelect={(value) => patchPrefs({ launcherDensity: value })}
            />
          }
        />
        <SettingsOption
          label={t("general.launcher_accent")}
          action={
            <Select
              style={{ width: 200 }}
              value={prefs.launcherAccent ?? "lavender"}
              options={[
                { value: "lavender", label: t("general.launcher_accents.lavender") },
                { value: "teal", label: t("general.launcher_accents.teal") },
                { value: "cyan", label: t("general.launcher_accents.cyan") },
                { value: "magenta", label: t("general.launcher_accents.magenta") },
                { value: "emerald", label: t("general.launcher_accents.emerald") },
                { value: "gold", label: t("general.launcher_accents.gold") },
                { value: "mono", label: t("general.launcher_accents.mono") },
              ]}
              onSelect={(value) => patchPrefs({ launcherAccent: value })}
            />
          }
        />
        <SettingsOption
          label={t("general.launcher_background")}
          action={
            <Select
              style={{ width: 220 }}
              value={prefs.launcherBackground ?? "solaris"}
              options={[
                { value: "solaris", label: t("general.launcher_backgrounds.solaris") },
                { value: "solaris-neutral", label: t("general.launcher_backgrounds.solaris_neutral") },
                { value: "solaris-sunset", label: t("general.launcher_backgrounds.solaris_sunset") },
                { value: "classic", label: t("general.launcher_backgrounds.classic") },
              ]}
              onSelect={(value) => patchPrefs({ launcherBackground: value })}
            />
          }
        />
        <SettingsOption
          label={t("general.reduce_motion")}
          action={<Switch checked={!!prefs.reduceMotion} onChange={(value) => patchPrefs({ reduceMotion: value })} />}
        />
        <SettingsOption
          label={t("general.high_contrast")}
          action={<Switch checked={!!prefs.highContrast} onChange={(value) => patchPrefs({ highContrast: value })} />}
        />
        <SettingsOption
          label={t("general.quiet_hours")}
          action={<Switch checked={!!prefs.quietHours} onChange={(value) => patchPrefs({ quietHours: value })} />}
        />
        <SettingsOption
          label={t("general.autoplay_media")}
          action={<Switch checked={!!prefs.autoplayMedia} onChange={(value) => patchPrefs({ autoplayMedia: value })} />}
        />
        <SettingsOption
          label={t("general.pip_corner")}
          description={t("general.pip_corner_hint")}
          action={
            <Select
              style={{ width: 200 }}
              value={prefs.mediaPipCorner ?? "bottom-right"}
              options={[
                { value: "top-left", label: t("general.pip_corners.top_left") },
                { value: "top-right", label: t("general.pip_corners.top_right") },
                { value: "bottom-left", label: t("general.pip_corners.bottom_left") },
                { value: "bottom-right", label: t("general.pip_corners.bottom_right") },
              ]}
              onSelect={(value) => patchPrefs({ mediaPipCorner: value })}
            />
          }
        />
      </SettingsGroup>

      {/* Package managers used by agentic launches (Scoop / Chocolatey). */}
      <SettingsGroup>
        <SettingsOption
          label={t("general.scoop_enabled")}
          description={t("general.scoop_enabled_hint")}
          action={<Switch checked={!!prefs.scoopEnabled} onChange={(value) => patchPrefs({ scoopEnabled: value })} />}
        />
        <SettingsOption
          label={t("general.choco_enabled")}
          description={t("general.choco_enabled_hint")}
          action={<Switch checked={!!prefs.chocoEnabled} onChange={(value) => patchPrefs({ chocoEnabled: value })} />}
        />
      </SettingsGroup>

      {/* Experimental Labs features (NAI prefs). */}
      <SettingsGroup>
        <SettingsOption
          label={t("general.labs")}
          description={t("general.labs_hint")}
          action={
            <Switch
              checked={!!prefs.labs?.commandPalette}
              onChange={(value) => patchPrefs({ labs: { commandPalette: value } })}
            />
          }
        />
        <SettingsOption
          label={t("general.labs_status_chips")}
          action={
            <Switch
              checked={!!prefs.labs?.statusChips}
              onChange={(value) => patchPrefs({ labs: { statusChips: value } })}
            />
          }
        />
        <SettingsOption
          label={t("general.labs_scratchpad")}
          action={
            <Switch
              checked={!!prefs.labs?.scratchpad}
              onChange={(value) => patchPrefs({ labs: { scratchpad: value } })}
            />
          }
        />
        <SettingsOption
          label={t("general.labs_clipboard_shelf")}
          action={
            <Switch
              checked={!!prefs.labs?.clipboardShelf}
              onChange={(value) => patchPrefs({ labs: { clipboardShelf: value } })}
            />
          }
        />
        <SettingsOption
          label={t("general.labs_batch_install")}
          action={
            <Switch
              checked={!!prefs.labs?.batchInstall}
              onChange={(value) => patchPrefs({ labs: { batchInstall: value } })}
            />
          }
        />
        <SettingsOption
          label={t("general.labs_performance_overlay")}
          action={
            <Switch
              checked={!!prefs.labs?.performanceOverlay}
              onChange={(value) => patchPrefs({ labs: { performanceOverlay: value } })}
            />
          }
        />
        <SettingsOption
          label={t("general.labs_pip_from_media")}
          action={
            <Switch
              checked={!!prefs.labs?.pipFromMedia}
              onChange={(value) => patchPrefs({ labs: { pipFromMedia: value } })}
            />
          }
        />
      </SettingsGroup>
    </>
  );
}
