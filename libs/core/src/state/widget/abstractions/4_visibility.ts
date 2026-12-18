import { debounce } from "../../../utils/async.ts";
import { Widget_3 } from "./3_autosize.ts";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { WidgetPreset } from "@seelen-ui/types";

/** Max time given to widgets to play their hide animation before the window is really hidden */
const HIDE_ANIMATION_MAX_MS = 200;

const debouncedClose = debounce(async () => {
  const window = getCurrentWindow();
  // safety net, never close a window that the user is looking at
  if (!(await window.isVisible())) {
    await window.close();
  }
}, 30_000);

export abstract class Widget_4 extends Widget_3 {
  protected _destroyOnHide = false;
  /**
   * Widget preset — dependency inversion: the capability chain declares what
   * it needs instead of reaching into concrete-class fields (`def` lives on
   * the concrete `Widget`). The concrete class implements this accessor.
   */
  protected abstract get preset(): WidgetPreset;
  /**
   * Incremented on every show/hide call, so any in-flight call can detect it was superseded
   * by a newer one after each `await` and bail out.
   */
  private _visibilityToken = 0;
  private _visibilityCommit: Promise<void> = Promise.resolve();
  /** Widgets can register a cleanup that runs whenever the native window is hidden. */
  private _onHideHandlers = new Set<() => void>();

  private commitVisibility(action: () => Promise<void>): Promise<void> {
    // Native show/hide IPC can finish after a newer request starts. Serialize
    // those commits so an old hide cannot land after the next show.
    const commit = this._visibilityCommit.then(action);
    this._visibilityCommit = commit.catch(() => {});
    return commit;
  }

  public async show(): Promise<void> {
    const token = ++this._visibilityToken;
    debouncedClose.cancel();
    await this.commitVisibility(async () => {
      if (token !== this._visibilityToken) return;
      await this.window.show();
      if (token !== this._visibilityToken) return;
      // Keep no-activate popups above maximized/topmost application windows.
      if (this.preset === WidgetPreset.Popup) {
        await this.window.setAlwaysOnTop(true);
        if (token !== this._visibilityToken) return;
      }
      delete globalThis.document.documentElement.dataset.widgetHidden;
    });
  }

  public async hide(): Promise<void> {
    const token = ++this._visibilityToken;
    globalThis.document.documentElement.dataset.widgetHidden = "";

    await this.waitHideAnimations();
    if (token !== this._visibilityToken) {
      return;
    }
    await this.commitVisibility(async () => {
      if (token !== this._visibilityToken) return;
      await this.window.hide();
      // A newer show cancels both the hide animation and delayed destruction.
      if (this._destroyOnHide && token === this._visibilityToken) {
        debouncedClose();
      }
      // Run hide-cleanup handlers after the window is actually hidden — this is
      // the ONLY funnel every native hide goes through (hideOnFocusLoss, pill
      // re-click, and explicit hide()), so widgets that own hardware (mic,
      // screen capture) can release it here without guessing the hide reason
      // (review P0). Handlers are best-effort: they must never throw into the
      // native hide path.
      if (token === this._visibilityToken) {
        for (const handler of this._onHideHandlers) {
          try {
            handler();
          } catch {
            // cleanup errors must not break the hide
          }
        }
      }
    });
  }

  /**
   * Register a callback to run after the native window is hidden (any hide
   * path). Returns an unsubscriber.
   */
  public onHide(cb: () => void): () => void {
    this._onHideHandlers.add(cb);
    return () => {
      this._onHideHandlers.delete(cb);
    };
  }

  /**
   * Resolves once the finite animations/transitions triggered by the visibility change end.
   * Canceled animations (e.g. a transition reversed by a new show) also resolve it.
   */
  private async waitHideAnimations(): Promise<void> {
    // `getAnimations` forces a style recalc, so it already includes the ones just triggered
    const animations = globalThis.document
      .getAnimations()
      .filter((animation) => animation.effect?.getComputedTiming().iterations !== Infinity);
    if (animations.length === 0) {
      return;
    }

    let timeout: ReturnType<typeof setTimeout>;
    await Promise.race([
      Promise.allSettled(animations.map((animation) => animation.finished)),
      new Promise((resolve) => (timeout = setTimeout(resolve, HIDE_ANIMATION_MAX_MS))),
    ]);
    clearTimeout(timeout!);
  }
}
