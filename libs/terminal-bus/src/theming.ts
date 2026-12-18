import type { TerminalTransport } from "./transport.ts";
import type { SettingsRecord } from "./types.ts";

interface ThemeVariableDef {
  name: string;
  syntax: string;
  initialValue: string | number | boolean;
  initialValueUnit?: string;
}

type ThemeConfigItem =
  | ThemeVariableDef
  | { group: { items: ThemeConfigItem[] } };

interface ThemePayload {
  id: string;
  sharedStyles?: string;
  styles?: Record<string, string>;
  settings?: ThemeConfigItem[];
}

interface ColorChannels {
  r?: number;
  g?: number;
  b?: number;
  a?: number;
}

type UiColorsPayload = Record<string, ColorChannels>;

const DISABLED_ANIMATIONS_CSS = `
  animation-duration: 0.001ms !important;
  animation-iteration-count: 1 !important;
  animation-delay: 0s !important;
  transition-duration: 0.001ms !important;
  transition-delay: 0s !important;
  scroll-behavior: auto !important;
`;

function withDescendants(root: string): string {
  return `${root}, ${root} *, ${root} *::before, ${root} *::after`;
}

const PERF_CSS = `
${withDescendants("html:not([data-widget-ready])")} {
  ${DISABLED_ANIMATIONS_CSS}
}

${withDescendants('html[data-performance-mode="Extreme"]')} {
  ${DISABLED_ANIMATIONS_CSS}
}

@media (prefers-reduced-motion: reduce) {
  ${DISABLED_ANIMATIONS_CSS}
}
`;

function isValidCssVariableName(name: string): boolean {
  return /^--[\w\d-]+$/.test(name);
}

function iterateThemeVariables(
  items: ThemeConfigItem[] | undefined,
  cb: (def: ThemeVariableDef) => void,
): void {
  if (!Array.isArray(items)) return;
  for (const item of items) {
    if ("group" in item && item.group && Array.isArray(item.group.items)) {
      iterateThemeVariables(item.group.items, cb);
    } else if ("name" in item) {
      cb(item);
    }
  }
}

function upsertStyleSheet(
  id: string,
  content: string,
  sourceAttr?: string,
): void {
  const doc = (globalThis as { document?: Document }).document;
  if (!doc?.head) return;
  let el = doc.getElementById(id) as HTMLStyleElement | null;
  if (!el) {
    el = doc.createElement("style");
    el.id = id;
    if (sourceAttr) el.setAttribute("data-source", sourceAttr);
    doc.head.appendChild(el);
  }
  el.textContent = content;
}

function applyThemesToDocument(
  themes: ThemePayload[],
  settings: SettingsRecord,
  widgetId: string,
): void {
  const doc = (globalThis as { document?: Document }).document;
  if (!doc?.head) return;

  const activeIds = Array.isArray(settings.activeThemes)
    ? (settings.activeThemes as string[])
    : ["@default/theme"];
  const byTheme = (settings.byTheme && typeof settings.byTheme === "object")
    ? (settings.byTheme as Record<string, Record<string, string>>)
    : {};

  const enabled = themes
    .filter((t) => activeIds.includes(t.id))
    .sort((a, b) => activeIds.indexOf(a.id) - activeIds.indexOf(b.id));

  for (const el of Array.from(doc.querySelectorAll('style[data-source="theme"]'))) {
    el.remove();
  }

  for (const theme of enabled) {
    let css = "";
    iterateThemeVariables(theme.settings, (def) => {
      if (!isValidCssVariableName(def.name)) return;
      const syntax = def.syntax === "<boolean>" ? "<number>" : def.syntax;
      const initialValue = def.syntax === "<boolean>"
        ? (def.initialValue ? "1" : "0")
        : `${def.initialValue}${def.initialValueUnit ?? ""}`;
      css += `
@property ${def.name} {
  syntax: "${syntax}";
  inherits: true;
  initial-value: ${initialValue};
}
`;
    });

    const layerName = "theme-" +
      theme.id
        .toLowerCase()
        .replaceAll("@", "")
        .replaceAll(/[^a-zA-Z0-9\-_]/g, "_");

    css += `@layer ${layerName}-shared {\n${theme.sharedStyles ?? ""}\n}\n`;

    const varValues = byTheme[theme.id] ?? {};
    const varsContent = Object.entries(varValues)
      .filter(([name]) => isValidCssVariableName(name))
      .map(([name, val]) => `${name}: ${val || ""};`)
      .join("\n");
    const widgetCss = theme.styles?.[widgetId] ?? "";
    css += `@layer ${layerName} {\n:root {${varsContent}}\n${widgetCss}\n}\n`;

    upsertStyleSheet(theme.id, css, "theme");
  }
}

function toHexColor(c: ColorChannels | undefined): string {
  const r = Math.max(0, Math.min(255, Math.round(c?.r ?? 0)));
  const g = Math.max(0, Math.min(255, Math.round(c?.g ?? 0)));
  const b = Math.max(0, Math.min(255, Math.round(c?.b ?? 0)));
  const a = Math.max(0, Math.min(255, Math.round(c?.a ?? 255)));
  const hex = (n: number) => n.toString(16).padStart(2, "0");
  return `#${hex(r)}${hex(g)}${hex(b)}${a === 255 ? "" : hex(a)}`;
}

function applyUiColors(colors: UiColorsPayload | undefined): void {
  if (!colors || typeof colors !== "object") return;
  const oldVars: string[] = [];
  const newVars: string[] = [];
  for (const [key, ch] of Object.entries(colors)) {
    const r = Math.round(ch?.r ?? 0);
    const g = Math.round(ch?.g ?? 0);
    const b = Math.round(ch?.b ?? 0);
    const hex = toHexColor(ch);
    const name = key.replace("_", "-");
    oldVars.push(`--config-${name}-color: ${hex};`);
    oldVars.push(`--config-${name}-color-rgb: ${r}, ${g}, ${b};`);
    if (name.startsWith("accent")) {
      newVars.push(`--system-${name}-color: ${hex};`);
    }
  }
  upsertStyleSheet("@deprecated/system-colors", `:root {\n${oldVars.join("\n")}\n}`);
  upsertStyleSheet("@runtime/system-colors", `:root {\n${newVars.join("\n")}\n}`);
}

function updateDateVariables(): void {
  const now = new Date();
  const locale = (globalThis as { navigator?: { language?: string } }).navigator?.language || "en";
  const dayName = new Intl.DateTimeFormat(locale, { weekday: "long" }).format(now);
  const monthName = new Intl.DateTimeFormat(locale, { month: "long" }).format(now);
  const lines = [
    `--date-hour: ${now.getHours()};`,
    `--date-minute: ${now.getMinutes()};`,
    `--date-day-name: ${dayName};`,
    `--date-month-name: ${monthName};`,
    `--date-day: ${now.getDate()};`,
    `--date-month: ${now.getMonth() + 1};`,
    `--date-year: ${now.getFullYear()};`,
  ];
  upsertStyleSheet("@runtime/date-variables", `:root {\n${lines.join("\n")}\n}`);
}

export async function startTerminalTheming(
  transport: TerminalTransport,
  widgetId: string,
  options: { useThemes?: boolean; disableCssAnimations?: boolean } = {},
): Promise<void> {
  const doc = (globalThis as { document?: Document }).document;
  if (!doc?.head) return;

  if (options.useThemes ?? true) {
    upsertStyleSheet("@static/performance", PERF_CSS);
    updateDateVariables();
    setInterval(updateDateVariables, 60_000);

    let settings: SettingsRecord = await transport
      .invoke<SettingsRecord>("state_get_settings")
      .catch(() => ({}));
    let themes: ThemePayload[] = await transport
      .invoke<ThemePayload[]>("state_get_themes")
      .catch(() => []);

    await transport.subscribe<ThemePayload[]>("themes", ({ payload }) => {
      if (Array.isArray(payload)) {
        themes = payload;
        applyThemesToDocument(themes, settings, widgetId);
      }
    }).catch(() => {});

    await transport.subscribe<SettingsRecord>("settings-changed", ({ payload }) => {
      if (payload && typeof payload === "object") {
        settings = payload;
        applyThemesToDocument(themes, settings, widgetId);
      }
    }).catch(() => {});

    const colors = await transport
      .invoke<UiColorsPayload>("get_system_colors")
      .catch(() => undefined);
    applyUiColors(colors);
    await transport.subscribe<UiColorsPayload>("colors-changed", ({ payload }) => {
      applyUiColors(payload);
    }).catch(() => {});

    applyThemesToDocument(themes, settings, widgetId);
  }

  if (options.disableCssAnimations ?? true) {
    const mode = await transport
      .invoke<string>("state_get_performance_mode")
      .catch(() => "Disabled");
    if (doc.documentElement) {
      doc.documentElement.dataset.performanceMode = mode || "Disabled";
    }
    await transport.subscribe<string>("state::performance-mode-changed", ({ payload }) => {
      if (doc.documentElement && typeof payload === "string") {
        doc.documentElement.dataset.performanceMode = payload;
      }
    }).catch(() => {});
  }
}
