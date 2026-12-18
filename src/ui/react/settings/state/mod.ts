import { invoke, SeelenCommand, SeelenEvent, subscribe } from "@seelen-ui/lib";
import type { Settings } from "@seelen-ui/lib/types";
import { batch, computed, effect, signal } from "@preact/signals";
import { Modal } from "antd";
import { monitors } from "./system";
import { cloneDeep } from "lodash";
import i18n from "../i18n";

const DEFAULT_SETTINGS_FALLBACK = {
  language: "en",
  byApp: [],
  byWidget: {},
  monitorsV3: {},
  wallpaperCollections: [],
} as unknown as Settings;
export const DEFAULT_SETTINGS: Settings = await invoke(SeelenCommand.StateGetDefaultSettings)
  .catch(() => DEFAULT_SETTINGS_FALLBACK);
// A settings read failure (e.g. a stale dev config shape or a transient backend
// error) must NOT blank the whole settings window. Fall back to a minimal shape
// so the app still mounts and can surface/repair the setting. The top-level
// await used to reject the module on any failure — the "settings doesn't open"
// crash.
export const settings = signal<Settings>(
  await invoke(SeelenCommand.StateGetSettings, { path: null }).catch(() => DEFAULT_SETTINGS_FALLBACK),
);
const initialSettings = signal(JSON.stringify(settings.value));
subscribe(SeelenEvent.StateSettingsChanged, ({ payload }) => {
  settings.value = payload;
  initialSettings.value = JSON.stringify(payload);
});

export const language = computed(() => settings.value.language ?? "en");

export const hasChanges = computed(() => initialSettings.value !== JSON.stringify(settings.value));
export const needRestart = signal(false);

const bundledAppConfigs = await invoke(SeelenCommand.StateGetSettingsByApp).catch(() => []);
export const appsConfig = computed(() => [...bundledAppConfigs, ...(settings.value.byApp ?? [])]);

export async function saveSettings() {
  const s = settings.value ?? {};

  const referenced = new Set<string>();
  const wallConfig = s.byWidget?.["@seelen/wallpaper-manager"];
  if (wallConfig?.defaultCollection) referenced.add(wallConfig.defaultCollection);
  Object.values(s.monitorsV3 ?? {}).forEach((m) => {
    if (m.wallpaperCollection) referenced.add(m.wallpaperCollection);
    Object.values(m.byWorkspace ?? {}).forEach((ws) => {
      if (ws.wallpaperCollection) referenced.add(ws.wallpaperCollection);
    });
  });

  const cleaned = {
    ...s,
    wallpaperCollections: (s.wallpaperCollections ?? []).filter((c) => !c.hidden || referenced.has(c.id)),
  };

  try {
    initialSettings.value = JSON.stringify(cleaned);
    settings.value = cleaned;
    await invoke(SeelenCommand.StateWriteSettings, {
      settings: cleaned,
    });
  } catch (error) {
    Modal.error({
      title: "Error on Save",
      content: String(error),
      centered: true,
    });
  }
}

const defaultMonitorConfig = await invoke(SeelenCommand.StateGetDefaultMonitorSettings).catch(() => ({} as never));
effect(() => {
  const sanitized = settings.peek() ?? {};
  if (!sanitized.monitorsV3) sanitized.monitorsV3 = {};
  for (const monitor of monitors.value ?? []) {
    if (!sanitized.monitorsV3[monitor.id]) {
      sanitized.monitorsV3[monitor.id] = cloneDeep(defaultMonitorConfig);
    }
  }
  batch(() => {
    settings.value = sanitized;
    initialSettings.value = JSON.stringify(sanitized);
  });
});

effect(() => {
  i18n.changeLanguage(language.value);
});

export function restoreToLastSaved() {
  settings.value = JSON.parse(initialSettings.value);
}
