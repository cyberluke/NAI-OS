<script lang="ts">
  import { invoke, SeelenCommand } from "@seelen-ui/lib";
  const rawInvoke = invoke as unknown as (
    command: string,
    args?: Record<string, unknown>,
  ) => Promise<unknown>;
  import { WegMiddleClickAction, WindowAttention, type UserAppWindow } from "@seelen-ui/lib/types";
  import { FileIcon } from "libs/ui/svelte/components/Icon/index.ts";
  import { t } from "../../i18n/index.ts";
  import type { AppOrFileWegItem } from "../../types.ts";
  import { onDestroy } from "svelte";
  import { settingsState } from "../../state/settings.svelte.ts";
  import { windowsState, focused, getWindowsForItem } from "../../state/windows.svelte.ts";
  import { notifications, currentMonitorId } from "../../state/getters.svelte.ts";
  import { dockIsDragging } from "../../state/hidden.svelte.ts";
  import {
    claimDragHover,
    clearDragHover,
    registerDragHoverTarget,
  } from "../../state/dragHover.ts";
  import { previewSettings } from "../../state/preview.svelte.ts";
  // Predictive Dock (PD-Frontend, 2026-10-26): prediction halo + shimmer
  import {
    offMonitorWindowsForItem,
    predictedCrossMonitorWindow,
    predictionState,
    predictionTargetsItem,
    predictedWindowForTarget,
  } from "../../state/prediction.svelte.ts";
  import { getUserApplicationContextMenu, launchItem } from "../../appMenu.ts";
  import { openPreviewWidget, refreshPreviewWidget, trackedPreviewSessionFor } from "../../previewWidget.ts";
  import { dockPopups } from "../../dockPopups.svelte.ts";
  import { pickNextWindowToFocus, shouldCycleWindowsOnClick } from "../../windowCycle.ts";
  import { CssHandled } from "libs/ui/svelte/utils/animations.ts";
  // Activation feedback (PD-Frontend, 2026-10-30): visual clue from click
  // until the target window is really foreground + minimize-toggle grace.
  import { activationState, requestActivation } from "../../state/activation.svelte.ts";
  import { dockMotionState } from "../../state/magnification.svelte.ts";

  interface Props {
    item: AppOrFileWegItem;
    isOverlay?: boolean;
    windows: UserAppWindow[];
    allWindows?: UserAppWindow[];
  }

  let { item, isOverlay = false, windows, allWindows }: Props = $props();

  const settings = $derived(settingsState.value as any);
  const resolvedAllWindows = $derived(allWindows ?? windows);
  const itemAllWindows = $derived(
    allWindows ? getWindowsForItem(item, allWindows) : windows,
  );
  const offMonitorWindows = $derived(
    offMonitorWindowsForItem(item, resolvedAllWindows, currentMonitorId),
  );
  const notificationsCount = $derived(
    notifications.value.filter((n: any) => n.appUmid === item.umid).length,
  );
  const itemLabel = $derived(
    settings?.showWindowTitle && windows.length ? windows[0]!.title : null,
  );
  // Installed-PWA artwork comes from the manifest as a remote URL. The icon
  // pack manager only resolves installed files/pack entries, so render the
  // URL directly (the launcher does the same for its PWA cards). Local/pack
  // icons keep the FileIcon path.
  const pwaIconUrl = $derived(
    item.appKey && /^(https?:|data:)/i.test(item.relaunch?.icon ?? "") ? item.relaunch!.icon! : null,
  );
  // Normalize executable target so icon packs (e.g. @seelen/candy-icons) always
  // resolve by .exe filename even when relaunch.icon points at a Chromium
  // profile badge ("Google Profile.ico,0") or relaunch.command includes quotes/args.
  const targetExe = $derived.by(() => {
    const cleanPath = item.path?.trim();
    if (cleanPath && cleanPath.toLowerCase().endsWith(".exe")) {
      return cleanPath;
    }
    const rawCmd = item.relaunch?.command?.trim();
    if (rawCmd) {
      const quoted = rawCmd.match(/^"([^"]+)"/);
      if (quoted?.[1]) return quoted[1];
      const exeMatch = rawCmd.match(/^(.+?\.exe)(?:\s|$)/i);
      if (exeMatch?.[1]) return exeMatch[1];
      return rawCmd;
    }
    return cleanPath;
  });
  const isFocused = $derived(windows.some((w) => w.hwnd === focused.value?.hwnd));
  const isFlashing = $derived(windows.some((w) => w.attention === WindowAttention.Flashing));
  const needsAttention = $derived(
    isFlashing || windows.some((w) => w.attention === WindowAttention.Highlighted),
  );

  // PiP overlay windows are never the group-click target: with one PiP and one
  // main window in a group, clicking the group must immediately open the MAIN
  // window. The user decides nothing — PiP is auto-top, so it stays visible on
  // top regardless of which window gets focus. (Set on the backend model via
  // `UserAppWindow.is_pip`; empty-tolerant so this stays safe while bindings
  // are regenerating.)
  const clickableWindows = $derived(windows.filter((w) => !w.isPip));

  // ===== Activation feedback (PD-Frontend, 2026-10-30) =====
  // A click on a sleeping app can take seconds to wake it — show a spinner
  // from the click until the target window really takes foreground.
  const isActivating = $derived(
    activationState.activatingHwnd !== null &&
      (windows.some((w) => w.hwnd === activationState.activatingHwnd) ||
        offMonitorWindows.some((w) => w.hwnd === activationState.activatingHwnd)),
  );

  // Launched apps have no window yet: keep the clue until a window of this
  // item takes foreground (or a safety timeout).
  const LAUNCH_BOUNCE_DURATION_MS = 2280; // 3 spring hops * 760ms
  let launching = $state(false);
  let launchingTimer: ReturnType<typeof setTimeout> | null = null;
  let bouncing = $state(false);
  let bounceTimer: ReturnType<typeof setTimeout> | null = null;
  let bounceRestartRaf: number | null = null;

  function stopBouncing() {
    bouncing = false;
    if (bounceTimer) {
      clearTimeout(bounceTimer);
      bounceTimer = null;
    }
    if (bounceRestartRaf !== null) {
      cancelAnimationFrame(bounceRestartRaf);
      bounceRestartRaf = null;
    }
  }

  function startLaunching() {
    launching = true;
    if (launchingTimer) clearTimeout(launchingTimer);
    launchingTimer = setTimeout(() => {
      launching = false;
      launchingTimer = null;
    }, 10000);

    if (!isOverlay && !dockMotionState.isMotionDisabled && !dockIsDragging.value) {
      const wasBouncing = bouncing;
      stopBouncing();
      const armBounce = () => {
        if (windows.length > 0 || dockMotionState.isMotionDisabled || dockIsDragging.value) return;
        bouncing = true;
        bounceTimer = setTimeout(() => {
          bouncing = false;
          bounceTimer = null;
        }, LAUNCH_BOUNCE_DURATION_MS);
      };
      if (wasBouncing) {
        bounceRestartRaf = requestAnimationFrame(() => {
          bounceRestartRaf = null;
          armBounce();
        });
      } else {
        armBounce();
      }
    }
  }

  $effect(() => {
    if (bouncing && (windows.length > 0 || dockMotionState.isMotionDisabled || dockIsDragging.value)) {
      stopBouncing();
    }
  });

  $effect(() => {
    if (!launching) return;
    const fw = focused.value?.hwnd;
    if (fw != null && windows.some((w) => w.hwnd === fw)) {
      launching = false;
      if (launchingTimer) {
        clearTimeout(launchingTimer);
        launchingTimer = null;
      }
      stopBouncing();
    }
  });

  // ===== Predictive Dock (PD-Frontend, 2026-10-26) =====
  // The backend highlights at most one app after hysteresis, emitting stable
  // ids like `nai.app.<key>`; this item renders the prediction halo only when
  // that highlighted app maps onto this item's own application identity and
  // the strength cleared the minimum visible band (see
  // state/prediction.svelte.ts + theme weg.scss `// ===== Predictive Dock`).
  const predictiveDock = $derived((settings as any)?.predictiveDock);

  // When the predicted target is a specific window inside THIS grouped icon,
  // the dock surfaces it as a separate chip (PredictedWindowItem) that carries
  // its own halo — suppress the redundant app-icon halo then so only ONE
  // surface highlights (review #6; mirrors Dock.svelte's chip condition:
  // windowLevel on + grouped icon + resolves to a concrete window).
  const windowChipCarriesHalo = $derived(
    predictiveDock?.windowLevel === true &&
      predictiveDock?.surfacePredictedWindow !== false &&
      itemAllWindows.length >= 2 &&
      predictionState.strengthBand !== null &&
      predictedWindowForTarget(predictionState.highlightedAppId, itemAllWindows) !== null,
  );

  const isPredictedTarget = $derived(
    predictionState.isWarmedUp &&
      predictiveDock?.enabled !== false &&
      predictiveDock?.shadowOnly !== true &&
      predictionState.strengthBand !== null &&
      !windowChipCarriesHalo &&
      predictionTargetsItem(predictionState.highlightedAppId, item, itemAllWindows),
  );

  const predictedTarget = $derived(
    predictionState.state?.predictions.find(
      (p) => p.targetAppId === predictionState.highlightedAppId,
    ) ?? null,
  );

  const crossMonitorWindow = $derived(
    isPredictedTarget
      ? predictedCrossMonitorWindow(
          predictionState.highlightedAppId,
          item,
          resolvedAllWindows,
          currentMonitorId,
        )
      : null,
  );

  const isCrossMonitor = $derived(
    isPredictedTarget &&
      (crossMonitorWindow !== null ||
        (windows.length === 0 &&
          offMonitorWindows.length === 0 &&
          predictedTarget?.currentMonitorId != null &&
          predictedTarget.currentMonitorId !== currentMonitorId)),
  );

  const moveHereHint = $derived(isCrossMonitor ? $t("weg.prediction.move_here") : null);
  const itemTooltip = $derived(
    moveHereHint ? `${item.displayName} · ${moveHereHint}` : item.displayName,
  );

  // Rising-edge shimmer: when the highlight first reaches the user-configured
  // STRONG (or pulse) band for THIS item, sweep the halo once (700ms), then
  // settle into the breathing animation. The band thresholds are settings
  // (predictiveDock.strengthBandStrong/Pulse), so e.g. "38% confidence →
  // max animation" is achieved by lowering strengthBandStrong to 0.38.
  let shimmer = $state(false);
  let wasAtPulse = false;
  let shimmerTimer: ReturnType<typeof setTimeout> | null = null;

  $effect(() => {
    const b = predictionState.strengthBand;
    const atPulse = isPredictedTarget && (b === "strong" || b === "pulse");
    if (atPulse && !wasAtPulse) {
      shimmer = true;
      if (shimmerTimer) clearTimeout(shimmerTimer);
      shimmerTimer = setTimeout(() => {
        shimmer = false;
        shimmerTimer = null;
      }, 700);
    }
    wasAtPulse = atPulse;
  });

  onDestroy(() => {
    if (shimmerTimer) clearTimeout(shimmerTimer);
  });

  let itemEl: HTMLDivElement | null = $state(null);

  let openTimer: ReturnType<typeof setTimeout> | null = null;
  let pressedPreviewSession: string | null | undefined;

  // Identity of this dock item instance for the popup hard gate: the preview
  // and the context menu opened from here are owned by this key, so "a left
  // click on the same icon" is resolved per rendered item (works with split
  // windows too, where several items share one `item.id`).
  const ownerKey = crypto.randomUUID();

  $effect(() => {
    const el = itemEl;
    if (!el) return;
    return registerDragHoverTarget(el, switchToAppForDrop, dropOnAppForDrag);
  });

  // Lifecycle facts of an open preview owned by this item (never passive
  // pointer/focus signals): the group lost its last window → nothing left to
  // show, close it; the window set changed → keep the open preview in sync.
  $effect(() => {
    if (!dockPopups.isPreviewOpenFor(ownerKey)) return;
    const el = itemEl;
    if (windows.length === 0) {
      dockPopups.closePreview("group-empty");
    } else if (el) {
      refreshPreviewWidget(ownerKey, el, windows);
    }
  });

  // The item is unmounted (window left this monitor, item unpinned, ...): a
  // popup anchored to it has no owner anymore.
  onDestroy(() => {
    cancelOpenTimer();
    dockPopups.releaseOwner(ownerKey);
    if (launchingTimer) {
      clearTimeout(launchingTimer);
      launchingTimer = null;
    }
    stopBouncing();
  });

  function cancelOpenTimer() {
    if (openTimer !== null) {
      clearTimeout(openTimer);
      openTimer = null;
    }
  }

  /**
   * Drag&drop hover: switch to the app so the dragged files can be dropped
   * into its window. Groups switch to their last used window. Uses pure focus
   * (never toggles/minimizes) so the drag source is never minimized mid-drag.
   */
  function switchToAppForDrop() {
    const candidates = clickableWindows.length > 0 ? clickableWindows : windows;
    if (candidates.length === 0) return;
    const target =
      candidates.length === 1
        ? candidates[0]
        : candidates.reduce((best, w) =>
            w.lastForegroundAt > best.lastForegroundAt ? w : best,
          );
    // reduce() without an initial value types as `T | undefined` even for a
    // non-empty array — bail out defensively before touching `hwnd`.
    if (!target) return;
    invoke(SeelenCommand.WegToggleWindowState, {
      hwnd: target.hwnd,
      wasFocused: false,
      monitorId: currentMonitorId,
    }).catch(() => {});
    requestActivation(target.hwnd);
  }

  /**
   * Files dropped directly on the app icon: focus the app (or launch it) and
   * hand the paths to it, instead of pinning them. Returning false falls back
   * to the pin behavior for non-app items.
   */
  function dropOnAppForDrag(paths: string[]): boolean {
    if (paths.length === 0) return false;
    const relaunch = item.relaunch;
    const appPath = relaunch?.command || item.path;
    if (!appPath) return false;
    switchToAppForDrop();
    const rawArgs = relaunch?.args;
    const args = Array.isArray(rawArgs) ? rawArgs : rawArgs ? [rawArgs] : null;
    void rawInvoke("weg_open_files_with_app", {
      appPath,
      args,
      workingDir: relaunch?.workingDir ?? null,
      paths,
    }).catch((error) => console.warn("dock drop open failed", error));
    return true;
  }

  /**
   * Hover intent on a grouped item: opens (or switches to) this group's
   * preview. Hover never closes anything — leaving the icon, the dock or the
   * preview is not a dismissal (hard gate, see dockPopups.svelte.ts).
   */
  function openPreviewFromHover() {
    cancelOpenTimer();
    const el = itemEl;
    if (!el || windows.length < 2) return;
    // while a context menu is open the dock behaves like the native taskbar
    // with an open jump list: no hover previews until the menu is resolved
    if (dockPopups.isContextMenuOpen) return;
    openPreviewWidget(ownerKey, el, windows, Date.now(), { toggle: false });
  }

  /** Explicit left click on a grouped item: toggles the preview or runs the configured group action. */
  function clickGroupedItem(toggleSessionId: string | null | undefined) {
    cancelOpenTimer();
    const el = itemEl;
    if (!el) return;
    const action = previewSettings().groupedClickAction;
    switch (action) {
      case "ActivateLastUsed": {
        dockPopups.closePreview("dock-item-click");
        // Skip PiP overlays: the group-click target is the MAIN window, never
        // the floating PiP (it is auto-top and stays visible on its own).
        const pool = clickableWindows.length > 0 ? clickableWindows : windows;
        const lastUsed = [...pool].sort(
          (a, b) => b.lastForegroundAt - a.lastForegroundAt,
        )[0];
        if (lastUsed) {
          invoke(SeelenCommand.WegToggleWindowState, {
            hwnd: lastUsed.hwnd,
            wasFocused: windowsState.delayedFocused?.hwnd === lastUsed.hwnd,
            monitorId: currentMonitorId,
          }).catch(() => {});
          requestActivation(lastUsed.hwnd);
        }
        return;
      }
      case "MinimizeRestoreGroup": {
        dockPopups.closePreview("dock-item-click");
        // Same PiP-exclusion here: minimize/restore the main window, keep the
        // auto-top PiP untouched.
        const pool = clickableWindows.length > 0 ? clickableWindows : windows;
        const win = pool[0];
        if (win) {
          invoke(SeelenCommand.WegToggleWindowState, {
            hwnd: win.hwnd,
            wasFocused: windowsState.delayedFocused?.hwnd === win.hwnd,
            monitorId: currentMonitorId,
          }).catch(() => {});
          requestActivation(win.hwnd);
        }
        return;
      }
      default:
        // same icon → toggle (state machine change); another grouped icon → switch
        openPreviewWidget(ownerKey, el, windows, Date.now(), { toggle: true, toggleSessionId });
    }
  }

  function onPointerEnter(e: PointerEvent) {
    // Left button pressed = a drag is in progress: hover switches to the app
    // so the dragged files can be dropped into it, even when the preview
    // trigger is set to "Click". This makes drag&drop between maximized
    // windows possible.
    if ((e.buttons & 1) === 1 && !dockIsDragging.value) {
      claimDragHover(itemEl!);
      return;
    }
    const { trigger, hoverOpenDelay } = previewSettings();
    if (trigger === "Click") return;
    // Hover is meaningful only for grouped apps (>1 windows). Single-window
    // and ungrouped items behave like classic taskbar buttons and only react
    // to click. Grouped-only hover keeps the pointer model cheap and matches
    // the native notification-area preview behaviour.
    if (windows.length < 2) return;
    if (hoverOpenDelay <= 0) {
      openPreviewFromHover();
    } else {
      cancelOpenTimer();
      openTimer = setTimeout(() => {
        openTimer = null;
        openPreviewFromHover();
      }, hoverOpenDelay);
    }
  }

  function onPointerLeave() {
    clearDragHover(itemEl!);
    // A pending delayed hover-open must not fire after the pointer left; an
    // already open preview is NOT touched: pointer leave is never a dismissal.
    cancelOpenTimer();
  }

  function onPointerDown(e: PointerEvent) {
    if (e.button !== 0) return;
    // A hover timer must not open the popup between pointerdown and click,
    // turning a click intended to open it into an immediate toggle-close.
    cancelOpenTimer();
    pressedPreviewSession = trackedPreviewSessionFor(ownerKey);
  }

  const RAPID_CYCLE_MS = 600;
  let lastCycled: { hwnd: number; at: number } | null = null;

  function onClick(e: MouseEvent) {
    const toggleSessionId = e.detail === 0 ? undefined : pressedPreviewSession;
    pressedPreviewSession = undefined;
    // An explicit left click resolves an open context menu first: on the same
    // icon it only closes the menu, on another icon the click proceeds.
    if (dockPopups.resolveLeftClick(ownerKey) === "consumed") return;
    if (windows.length > 1) {
      void rawInvoke("nai_npilot_window_action", { action: "hide" }).catch(() => {});
      if (
        shouldCycleWindowsOnClick(
          e.ctrlKey,
          settingsState.isPreviewWidgetEnabled,
          previewSettings().groupedClickAction,
        )
      ) {
        cancelOpenTimer();
        const pool = clickableWindows.length > 0 ? clickableWindows : windows;
        const now = performance.now();
        const rapidHwnd =
          lastCycled && now - lastCycled.at < RAPID_CYCLE_MS ? lastCycled.hwnd : null;
        const next = pickNextWindowToFocus(
          pool,
          windowsState.delayedFocused?.hwnd,
          rapidHwnd,
        );
        if (next) {
          lastCycled = { hwnd: next.hwnd, at: now };
          dockPopups.closePreview("dock-item-click");
          invoke(SeelenCommand.WegToggleWindowState, {
            hwnd: next.hwnd,
            wasFocused: false,
            monitorId: currentMonitorId,
          }).catch(() => {});
          requestActivation(next.hwnd);
        }
        return;
      }
      lastCycled = null;
      clickGroupedItem(toggleSessionId);
      return;
    }
    lastCycled = null;
    // a left click on a dock item is an explicit action that resolves an open
    // preview (another group's, or this item's own one if its group shrank to
    // a single window while the preview was open)
    dockPopups.closePreview("dock-item-click");
    const target = windows[0];
    if (!target) {
      // In OnMonitor mode, a pinned item whose window is running on another
      // monitor has windows.length === 0 here. When it is the predicted target,
      // pull the live off-monitor window to currentMonitorId instead of
      // launching a duplicate instance.
      const offMonitorTarget = isPredictedTarget
        ? (crossMonitorWindow ?? offMonitorWindows[0])
        : undefined;
      if (offMonitorTarget) {
        invoke(SeelenCommand.WegToggleWindowState, {
          hwnd: offMonitorTarget.hwnd,
          wasFocused: false,
          monitorId: currentMonitorId,
        }).catch(() => {});
        requestActivation(offMonitorTarget.hwnd);
        return;
      }
      launchItem(item, false);
      startLaunching();
      return;
    }
    const wasFocused = windowsState.delayedFocused?.hwnd === target.hwnd;
    // Native taskbar toggle: a click on a foreground app must minimize it and
    // a click on a minimized/background app restores+focuses it. The grid decides
    // purely from the pre-click focus state (delayedFocused), so the SECOND click
    // on a restored app always minimizes — no grace window suppresses the toggle.
    // (An earlier "grace guard" re-armed on every click via requestActivation and
    // permanently swallowed the 2nd-click minimize; that is why "click again to
    // minimize" appeared broken for Total Commander / cmd.)
    invoke(SeelenCommand.WegToggleWindowState, {
      hwnd: target.hwnd,
      wasFocused,
      monitorId: currentMonitorId,
    }).catch(() => {});
    requestActivation(target.hwnd);
  }

  function onAuxClick(e: MouseEvent) {
    if (e.button !== 1) return;
    if (settings?.middleClickAction === WegMiddleClickAction.OpenNewInstance) {
      launchItem(item, false);
      if (windows.length === 0) {
        startLaunching();
      }
    } else {
      const win = windows[0];
      if (win) invoke(SeelenCommand.WegCloseApp, { hwnd: win.hwnd }).catch(() => {});
    }
  }

  function onContextMenu(e: MouseEvent) {
    e.stopPropagation();
    cancelOpenTimer();
    const alignX = settingsState.popupAlignX;
    const alignY = settingsState.popupAlignY;
    // hard-gated: closes only on an item click, a left click on this icon or Esc
    dockPopups.openContextMenu(ownerKey, {
      ...getUserApplicationContextMenu($t, item, windows),
      alignX,
      alignY,
    });
  }
</script>

<div
  bind:this={itemEl}
  role="menu"
  tabindex="0"
  class="weg-item-overlay"
  data-weg-item
  data-weg-magnify={isOverlay ? undefined : ""}
  data-tooltip={itemTooltip}
  data-tooltip-align-x={settingsState.popupAlignX}
  data-tooltip-align-y={settingsState.popupAlignY}
  onclick={onClick}
  onpointerdown={onPointerDown}
  onpointercancel={() => { pressedPreviewSession = undefined; }}
  onauxclick={onAuxClick}
  oncontextmenu={onContextMenu}
  onkeypress={() => {}}
  onpointerenter={onPointerEnter}
  onpointerleave={onPointerLeave}
>
  <div class="weg-item-launch-stage" class:weg-item-launching={bouncing}>
    <div
      role="menuitem"
      aria-label={itemTooltip}
      tabindex="0"
      class="weg-item"
      class:weg-item-attention={needsAttention}
      class:weg-item-flashing={isFlashing}
    >
    {#if isPredictedTarget}
      <!-- Predictive Dock halo (PD-Frontend, 2026-10-26): renders behind the icon, clipped to item radius +6px; visuals in theme weg.scss -->
      <div
        class="weg-item-prediction-halo"
        class:weg-item-prediction-shimmer={shimmer}
        data-band={predictionState.strengthBand}
        data-cross-monitor={isCrossMonitor ? "true" : undefined}
        transition:CssHandled={{ duration: 240 }}
        aria-hidden="true"
      ></div>
      <!-- Predictive Dock accent bar: bright, animated marker at the tile's
           bottom edge so the prediction is unmistakable even inside the dock
           (the halo glow is clipped by the dock window bounds). -->
      <div
        class="weg-item-prediction-bar"
        data-band={predictionState.strengthBand}
        data-cross-monitor={isCrossMonitor ? "true" : undefined}
        aria-hidden="true"
      ></div>
    {/if}
    {#if isActivating || launching}
      <!-- Activation feedback: the app was clicked and is being woken —
           visible from click until the target window takes foreground. -->
      <div class="weg-item-activating" aria-hidden="true"></div>
    {/if}
    {#if pwaIconUrl}
      <img class="weg-item-icon" src={pwaIconUrl} alt="" draggable="false" data-shape="square" />
    {:else}
      <FileIcon class="weg-item-icon" path={item.relaunch?.icon || item.path} target={targetExe} umid={item.umid} />
    {/if}
    {#if itemLabel}
      <div class="weg-item-title">{itemLabel}</div>
    {/if}
    </div>
  </div>

  {#if isCrossMonitor}
    <div
      class="weg-item-prediction-cross-monitor"
      data-cross-monitor="true"
      aria-hidden="true"
    >
      <svg viewBox="0 0 12 12" width="10" height="10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
        <path d="M2 6h8" />
        <path d="M7 3l3 3-3 3" />
      </svg>
    </div>
  {/if}

  {#if notificationsCount > 0}
    <div class="weg-item-notification-badge" transition:CssHandled>
      {notificationsCount}
    </div>
  {/if}

  {#if settings?.showInstanceCounter && windows.length > 1}
    <div class="weg-item-instance-counter-badge" transition:CssHandled>
      {windows.length}
    </div>
  {/if}

  {#if !settings?.showWindowTitle}
    <div
      class="weg-item-open-sign"
      class:weg-item-open-sign-active={windows.length > 0}
      class:weg-item-open-sign-focused={isFocused}
      class:weg-item-open-sign-attention={needsAttention}
    ></div>
  {/if}
</div>
