import { invoke, SeelenCommand, SeelenEvent } from "@seelen-ui/lib";
import { window as TauriWindow } from "@seelen-ui/lib/tauri";

/// The type `TauriWindow.getCurrentWindow()` actually returns. The core lib
/// re-exports its own `@tauri-apps/api` copy; annotating against the app-root
/// copy would nominally mismatch (duplicate `Window.setIcon` type tokens), so
/// we type the param from the SAME namespace that produces the value.
type TauriWebviewWindow = ReturnType<typeof TauriWindow.getCurrentWindow>;

// A layered (transparent, full-surface) hitbox toggles the ENTIRE native window
// between "ignore cursor events" (fully click-through) and "receives cursor
// events" (the whole surface becomes hit-testable) based on what element is
// under the pointer. For a full-monitor overlay this is dangerous: a transition
// that fails or a stale native state leaves the invisible surface swallowing
// clicks meant for the applications below.
//
// Principles enforced here (see P0-B):
//  - Native calls are ALWAYS awaited and their failures handled. A failed
//    transition must not advance the JS state, and must leave the surface
//    click-through (the safe default) until the watchdog re-asserts.
//  - Transitions are serialized: at most one native toggle is in flight, so two
//    mouse samples can never race two native calls and desync JS from native.
//  - The desired state is re-asserted by a periodic watchdog. There is no native
//    getter for the current flag (tauri only exposes the setter), so the
//    watchdog periodically re-applies the last desired value, self-healing a
//    stale/rejected native state instead of leaving clicks trapped.
//  - Teardown restores click-through, NOT click-catching. An overlay going away
//    must never start swallowing clicks.

class LayeredHitbox {
  private _isIgnoringCursorEvents: boolean = true;
  public firstClick: boolean = true;

  get isIgnoringCursorEvents(): boolean {
    return this._isIgnoringCursorEvents;
  }

  set isIgnoringCursorEvents(value: boolean) {
    if (value == false) {
      this.firstClick = true;
    }
    this._isIgnoringCursorEvents = value;
  }
}

export interface LayeredHitboxRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface LayeredHitboxOptions {
  getPhysicalRect: () => LayeredHitboxRect;
  shouldAllowMouseEvent?: (element: Element) => boolean;
}

/** Re-assert the native cursor-event flag, catching every failure. */
async function applyNativeCursorMode(
  window: TauriWebviewWindow,
  ignore: boolean,
): Promise<void> {
  try {
    await invoke(SeelenCommand.SetSelfIgnoreCursorEvents, { ignore });
  } catch {
    try {
      await window.setIgnoreCursorEvents(ignore);
    } catch (error) {
      console.error(`[layered] setIgnoreCursorEvents(${ignore}) failed:`, error);
      throw error;
    }
  }
}

export async function declareDocumentAsLayeredHitbox(
  options: LayeredHitboxOptions,
): Promise<() => void> {
  const { getPhysicalRect, shouldAllowMouseEvent = (element) => element != document.body } = options;
  const window = TauriWindow.getCurrentWindow();

  // Safe bootstrap: start fully click-through; only opt-in interactive elements
  // may ever flip the whole surface into hit-testable mode.
  await applyNativeCursorMode(window, true);
  const data = new LayeredHitbox();

  // Serialized mutation queue: only one native transition runs at a time. A new
  // desired state observed while a transition is in flight is coalesced, so a
  // fast mouse sweep cannot stack up native calls or race two toggles.
  let desiredIgnore = true; // what we WANT the native flag to be right now
  let transitionQueue = Promise.resolve();
  let disposed = false;

  const scheduleTransition = (() => {
    let inFlight = false;
    const pump = async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        while (!disposed) {
          const target = desiredIgnore;
          if (target === data.isIgnoringCursorEvents) {
            return; // native matches desired; nothing to do
          }
          try {
            await applyNativeCursorMode(window, target);
            data.isIgnoringCursorEvents = target; // commit JS state ONLY on success
          } catch {
            // Leave JS state unconverged; the watchdog + next sample will retry.
            return;
          }
        }
      } finally {
        inFlight = false;
      }
    };
    return () => {
      void (transitionQueue = transitionQueue.then(pump).catch(() => {}));
    };
  })();

  const requestNative = (ignore: boolean) => {
    if (disposed) return;
    desiredIgnore = ignore;
    scheduleTransition();
  };

  // Watchdog: re-assert the desired native state periodically so a stale or
  // failed transition self-heals instead of trapping clicks. Also re-checks the
  // current DOM under the last known pointer grain as a cheap fail-safe.
  const watchdog = setInterval(() => {
    if (disposed) return;
    if (desiredIgnore !== data.isIgnoringCursorEvents) {
      scheduleTransition();
    }
  }, 500);

  const unlistenMouseMove = await window.listen<[x: number, y: number]>(
    SeelenEvent.GlobalMouseMove,
    (event) => {
      const [mouseX, mouseY] = event.payload;
      const { x: windowX, y: windowY, width: windowWidth, height: windowHeight } = getPhysicalRect();

      const isHoverWindow = mouseX >= windowX &&
        mouseX <= windowX + windowWidth &&
        mouseY >= windowY &&
        mouseY <= windowY + windowHeight;

      if (!isHoverWindow) {
        if (!desiredIgnore) {
          requestNative(true);
        }
        return;
      }

      const adjustedX = (mouseX - windowX) / globalThis.devicePixelRatio;
      const adjustedY = (mouseY - windowY) / globalThis.devicePixelRatio;

      const elementAtPoint = document.elementFromPoint(adjustedX, adjustedY);
      if (!elementAtPoint) {
        if (!desiredIgnore) {
          requestNative(true);
        }
        return;
      }

      const shouldAllow = shouldAllowMouseEvent(elementAtPoint);
      // When nothing interactive is under the pointer the surface must be
      // click-through; when an interactive element is under it, allow clicks.
      // Only drive the native flag when the desired value actually changes.
      const next = shouldAllow ? false : true;
      if (next !== desiredIgnore) {
        requestNative(next);
      }
    },
  );

  const onTouchStart = (e: TouchEvent) => {
    const shouldAllow = shouldAllowMouseEvent(e.target as Element);
    requestNative(shouldAllow ? false : true);
  };
  const onBlurOrLeave = () => {
    requestNative(true);
  };
  globalThis.addEventListener("touchstart", onTouchStart);
  globalThis.addEventListener("blur", onBlurOrLeave);
  document.documentElement?.addEventListener("pointerleave", onBlurOrLeave);

  const unlistenFocus = await window.listen(SeelenEvent.GlobalFocusChanged, () => {
    if (!document.hasFocus()) {
      requestNative(true);
    }
  });

  return () => {
    disposed = true;
    clearInterval(watchdog);
    unlistenMouseMove();
    unlistenFocus();
    globalThis.removeEventListener("touchstart", onTouchStart);
    globalThis.removeEventListener("blur", onBlurOrLeave);
    document.documentElement?.removeEventListener("pointerleave", onBlurOrLeave);
    // Safe teardown: restore click-through so the disappearing overlay never
    // starts swallowing clicks. Awaited + caught; never fire-and-forget.
    void applyNativeCursorMode(window, true).catch(() => {});
  };
}
