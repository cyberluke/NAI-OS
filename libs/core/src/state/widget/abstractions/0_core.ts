import { getCurrentWebview, type Webview } from "@tauri-apps/api/webview";
import { getCurrentWindow, type Window } from "@tauri-apps/api/window";
import { invoke, SeelenCommand } from "../../../../mod.ts";

export abstract class Widget_0 {
  private _windowId: number = 0;

  /** current webview where the widget is running */
  readonly webview: Webview = getCurrentWebview();
  /** current window where the widget is running */
  readonly window: Window = getCurrentWindow();

  /** Returns the current window id of the widget */
  get windowId(): number {
    return this._windowId;
  }

  protected async prepare(): Promise<void> {
    // Resolve the native window id in the BACKGROUND. Boot must NEVER wait on
    // the HWND:
    //  - the loader's mount-prove budget is ~5s, while the handle can take
    //    longer to be published (WebView2 controller settling);
    //  - a previous version retried this synchronously (plus a Rust-side wait),
    //    which could exceed the budget and made widgets fail mount-prove FOREVER
    //    ("frontend never reached Ready", observed on system-tray/settings);
    //  - a hard failure here aborted boot entirely → black desktop (P0).
    // `windowId` is only used by self-focus helpers (RequestFocus etc.), and 0
    // is a safe "unknown" value, so it can land later.
    void invoke(SeelenCommand.GetSelfWindowId)
      .then((id) => {
        if (id) this._windowId = id;
      })
      .catch(() => {
        /* keep 0 — focus helpers no-op */
      });
  }
}
