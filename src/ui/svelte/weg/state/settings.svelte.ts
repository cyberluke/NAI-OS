import { invoke, RuntimeStyleSheet, SeelenCommand, SeelenEvent, subscribe, Widget } from "@seelen-ui/lib";
import { Alignment, HideMode, type SeelenWegSettings, SeelenWegSide, type WidgetId } from "@seelen-ui/lib/types";
import { isTouchPrimary } from "libs/ui/svelte/utils";
import { computeWegRects, isHorizontalDockSide } from "./geometry.ts";
import { locale } from "../i18n/index.ts";
import { declareDocumentAsLayeredHitbox } from "libs/ui/react/utils/layered.ts";
import { systemState } from "./system.svelte.ts";
import { settings as _settings } from "./getters.svelte.ts";
import { dateState } from "libs/ui/svelte/runes/date.svelte.ts";
import { rootEffectAsync } from "libs/ui/svelte/utils/RootEffect.svelte.ts";

export const PREVIEW_WIDGET_ID = "@seelen/weg-preview" as WidgetId;
const WEG_WIDGET_ID = "@seelen/weg" as WidgetId;
const isWegWidget = Widget.getCurrent().id === WEG_WIDGET_ID;

let isWidgetReady = $state(false);
// Use the per-monitor aware accessor when running inside `@seelen/weg`, so
// `monitorsV3[id].byWidget["@seelen/weg"]` overrides (hideMode, position, size...)
// are honoured. `@seelen/weg-preview` also imports this module for `previewSettings`
// and `isHorizontalDock`, so fall back to `byWidget["@seelen/weg"]` there.
const settings = $derived(
  isWegWidget
    ? (_settings.value.getCurrentWidgetConfig() as unknown as SeelenWegSettings)
    : _settings.value.byWidget["@seelen/weg"],
);

const _isPreviewWidgetEnabled = $derived.by(() => {
  const globalEnabled = _settings.value.byWidget[PREVIEW_WIDGET_ID]?.enabled !== false;
  const monitorEnabled = _settings.value.monitorsV3[systemState.currentMonitor.id]
    ?.byWidget[PREVIEW_WIDGET_ID]?.enabled !== false;
  return globalEnabled && monitorEnabled;
});

const rectInput = $derived.by(() => {
  const tbRootConfig = _settings.value.byWidget["@seelen/fancy-toolbar"];
  const tbMonitorConfig = (_settings.value.monitorsV3[systemState.currentMonitor.id] as any)
    ?.byWidget?.["@seelen/fancy-toolbar"];
  const tbConfig = {
    ...tbRootConfig,
    ...(tbMonitorConfig || {}),
    enabled: tbRootConfig?.enabled ?? true,
  };
  return {
    monitor: systemState.currentMonitor.rect,
    scaleFactor: systemState.currentMonitor.scaleFactor,
    isTouch: isTouchPrimary.value,
    toolbar: {
      enabled: tbConfig.enabled,
      enabledOnMonitor: tbMonitorConfig?.enabled ?? true,
      position: tbConfig.position,
      itemSize: tbConfig.itemSize,
      padding: tbConfig.padding,
      margin: tbConfig.margin,
      // Reserve the strip only when the toolbar actually registers a Shell
      // AppBar (hideMode Never or touch) — otherwise the OS work area is full
      // and the dock must not gate maximized windows under a phantom strip.
      hideMode: tbConfig.hideMode ?? "Never",
    },
    dock: {
      position: settings.position,
      size: settings.size,
      padding: settings.padding,
      margin: settings.margin,
    },
  };
});

const widgetRect = $derived(computeWegRects(rectInput));

$effect.root(() => {
  $effect(() => {
    locale.set(_settings.value.language);
    dateState.setLang(_settings.value.language);
    dateState.setFormat(_settings.value.dateFormat);
  });
});

export const fullSettings = {
  get value() {
    return _settings.value;
  },
};

class SettingsState {
  popupAlignX = $derived.by(() => {
    switch (settings.position) {
      case SeelenWegSide.Left:
        return Alignment.Start;
      case SeelenWegSide.Right:
        return Alignment.End;
      default:
        return Alignment.Center;
    }
  });

  popupAlignY = $derived.by(() => {
    switch (settings.position) {
      case SeelenWegSide.Bottom:
        return Alignment.End;
      case SeelenWegSide.Top:
        return Alignment.Start;
      default:
        return Alignment.Center;
    }
  });

  get isReady() {
    return isWidgetReady;
  }

  set isReady(v: boolean) {
    isWidgetReady = v;
  }

  get all() {
    return _settings.value;
  }

  get allByWidget() {
    return _settings.value.byWidget;
  }

  get value() {
    return settings;
  }

  get position(): SeelenWegSide {
    return settings.position;
  }

  get hideMode(): HideMode {
    return settings.hideMode;
  }

  get delayToHide(): number {
    return settings.delayToHide;
  }

  get delayToShow(): number {
    return settings.delayToShow;
  }

  get widgetRect() {
    return widgetRect;
  }

  get isPreviewWidgetEnabled(): boolean {
    return _isPreviewWidgetEnabled;
  }
}

export const settingsState = new SettingsState();

export function isHorizontalDock(): boolean {
  return isHorizontalDockSide(settings.position);
}

let positionUpdateGen = 0;

export async function syncWidgetPosition() {
  await updateWidgetPosition();
}

async function updateWidgetPosition() {
  const gen = ++positionUpdateGen;
  const { hitboxRect, webviewRect } = widgetRect;
  const isTouch = isTouchPrimary.value;
  const hideMode = settings.hideMode;
  const position = settings.position;
  const isReady = settingsState.isReady;

  // Pause attachPosition across monitor/layout transitions so OS move/resize
  // notifications during primary-monitor switches do not snap back to stale
  // pre-switch coordinates, then re-attach synchronously with the fresh rect.
  Widget.self.unattachPosition();
  await Widget.self.setPosition(webviewRect);
  if (gen !== positionUpdateGen) {
    return;
  }

  Widget.self.attachPosition();
  await Widget.self.setPosition(webviewRect);
  if (gen !== positionUpdateGen || !isReady) {
    return;
  }

  if (hideMode === HideMode.Never || isTouch) {
    // The backend owns the work area: it proves the Shell actually excluded
    // the bar strip, nudges a bar the Shell ignored/re-dropped, and keeps it
    // verified for the session. Poking SPI_SETWORKAREA here used to race the
    // registration and reset the live reservation to this pre-registration
    // baseline, which is exactly how maximized windows ended up under the dock.
    await invoke(SeelenCommand.RegisterAppBar, {
      rect: hitboxRect,
      edge: position as any,
    });
  } else {
    await invoke(SeelenCommand.UnregisterAppBar);
  }
}

subscribe(SeelenEvent.SystemMonitorsChanged, () => {
  Widget.self.unattachPosition();
});

Widget.self.attachPosition();
Widget.self.preReadyTasks.push(rootEffectAsync(updateWidgetPosition));

$effect.root(() => {
  $effect(() => {
    const { size, padding, margin, spaceBetweenItems } = settings;
    const sheet = new RuntimeStyleSheet("@config/weg");
    const pillLength = Math.max(10, (Number(size) || 40) * 0.55);
    const dotScale = Math.min(0.45, Math.max(0.14, 3.5 / pillLength));
    const attnScale = Math.min(0.65, Math.max(0.28, 7 / pillLength));
    sheet.addVariable("--config-margin", `${margin}px`);
    sheet.addVariable("--config-padding", `${padding}px`);
    sheet.addVariable("--config-item-size", `${size}px`);
    sheet.addVariable("--config-space-between-items", `${spaceBetweenItems}px`);
    sheet.addVariable("--weg-open-sign-dot-scale", dotScale.toFixed(4));
    sheet.addVariable("--weg-open-sign-attn-scale", attnScale.toFixed(4));
    // The Dock and native WM consume the SAME persisted motion settings.
    // CSS is presentation-only: window activation never waits for this.
    const motion = _settings.value.byWidget["@seelen/window-manager"]?.animations;
    const duration = motion?.enabled ? Math.min(1500, Math.max(16, Number(motion.durationMs) || 100)) : 0;
    const easing: Record<string, string> = {
      Linear: "linear",
      EaseOutCubic: "cubic-bezier(0.22, 1, 0.36, 1)",
      EaseOutBack: "cubic-bezier(0.34, 1.56, 0.64, 1)",
      EaseOutElastic: "cubic-bezier(0.16, 1.6, 0.4, 1)",
      EaseOutBounce: "cubic-bezier(0.2, 1.35, 0.3, 1)",
    };
    sheet.addVariable("--nai-motion-duration", `${duration}ms`);
    sheet.addVariable("--nai-motion-easing", easing[motion?.easeFunction ?? ""] ?? "ease-out");
    sheet.addVariable("--nai-motion-enabled", motion?.enabled ? "1" : "0");
    sheet.applyToDocument();
  });

  $effect(() => {
    if (isTouchPrimary.value) return;

    let unlisten: (() => void) | null = null;
    declareDocumentAsLayeredHitbox({
      getPhysicalRect: () => {
        const r = widgetRect.webviewRect;
        return {
          x: r.left,
          y: r.top,
          width: r.right - r.left,
          height: r.bottom - r.top,
        };
      },
    }).then((unlistenFn) => {
      unlisten = unlistenFn;
    });

    return () => {
      unlisten?.();
    };
  });
});
