import { invoke, SeelenCommand, SeelenEvent, subscribe, Widget } from "@seelen-ui/lib";
import { ZOrder } from "@seelen-ui/lib/types";
import { untrack } from "svelte";

/**
 * Tooltip presenter state — phase machine (State pattern).
 *
 *   Idle → Showing → Hiding → (Sparkling | Idle) → Idle
 *
 * - `Showing`:   the bubble pops in (or the prediction glow fades in).
 * - `Hiding`:    the bubble shrinks away (or the glow fades out).
 * - `Sparkling`: the pd-style pulse-ring + shimmer exit burst plays after the
 *                text bubble is gone. Glow mode never sparkles — it fades.
 * - `Idle`:      the window hides until the next session.
 *
 * Modes: `text` (hover tooltip bubble) and `glow` (predictive-dock halo,
 * rendered OUTSIDE the dock webview — the tooltip window is a separate
 * transparent, click-through surface, so the halo is not clipped by the
 * dock's bounds).
 *
 * Sessions: the trigger side sends a `session` id per hover. Requests for the
 * SAME session only reposition the visible tooltip (cursor-follow) without
 * replaying animations; a NEW session plays the full choreography.
 */
export type TooltipPhase = "idle" | "showing" | "hiding" | "sparkling";
export type TooltipMode = "text" | "glow";

const BUBBLE_OUT_MS = 160;
const SPARKLE_MS = 520;
const GLOW_OUT_MS = 180;

let phase = $state<TooltipPhase>("idle");
let mode = $state<TooltipMode>("text");
let text = $state<string | null>(null);
let session = $state<string | null>(null);
let glow = $state<{ band: string; strength: number; itemSize: number } | null>(null);

let outTimer: ReturnType<typeof setTimeout> | null = null;
let sparkleTimer: ReturnType<typeof setTimeout> | null = null;
let showGeneration = 0;
let pendingSession: string | null | undefined;
let positionQueue = Promise.resolve();

function clearTimers(): void {
  if (outTimer !== null) {
    clearTimeout(outTimer);
    outTimer = null;
  }
  if (sparkleTimer !== null) {
    clearTimeout(sparkleTimer);
    sparkleTimer = null;
  }
}

/** Play the bubble-out + sparkle choreography, then hide the window. */
function beginHide(): void {
  showGeneration++;
  pendingSession = undefined;
  if (
    phase === "idle" || (phase === "hiding" && outTimer !== null) || (phase === "sparkling" && sparkleTimer !== null)
  ) {
    return;
  }
  clearTimers();
  phase = "hiding";
  outTimer = setTimeout(() => {
    outTimer = null;
    if (mode === "glow") {
      // The glow has no sparkle burst — a clean fade is enough.
      phase = "idle";
      glow = null;
      text = null;
      session = null;
      return;
    }
    phase = "sparkling";
    sparkleTimer = setTimeout(() => {
      sparkleTimer = null;
      phase = "idle";
      text = null;
      session = null;
    }, SPARKLE_MS);
  }, mode === "glow" ? GLOW_OUT_MS : BUBBLE_OUT_MS);
}

Widget.self.onTrigger(async ({ desiredPosition, alignX, alignY, customArgs }) => {
  const args = (customArgs ?? {}) as Record<string, unknown>;
  const show = Boolean(args.show);
  const incomingSession = typeof args.session === "string" ? args.session : null;
  const incomingMode: TooltipMode = args.mode === "glow" ? "glow" : "text";

  if (show) {
    const generation = ++showGeneration;
    pendingSession = incomingSession;
    clearTimers();
    if (desiredPosition) {
      // Following axes are cursor-resolved by the backend; apply the
      // requested cursor offset here so the tooltip floats next to the mouse.
      // Glow mode pins BOTH axes (item center) — no cursor offset.
      const x = desiredPosition.x + (args.followX ? Number(args.offsetX ?? 0) : 0);
      const y = desiredPosition.y + (args.followY ? Number(args.offsetY ?? 0) : 0);
      try {
        // Native positioning is serialized too: an old async position call
        // must not move the newer tooltip back over the previous tile.
        positionQueue = positionQueue.catch(() => {}).then(async () => {
          if (generation === showGeneration) await Widget.self.adjustAndSetPosition(x, y, alignX, alignY);
        });
        await positionQueue;
      } catch (error) {
        if (generation === showGeneration) beginHide();
        console.warn("Tooltip positioning failed", error);
        return;
      }
      if (generation !== showGeneration) return;
      void invoke(SeelenCommand.SetSelfZOrder, { zOrder: ZOrder.Top });
    }
    if (generation !== showGeneration) return;
    pendingSession = undefined;

    // Same session while visible = live refresh (cursor-follow + live text
    // like slider values): update content, keep the current bubble. Glow mode
    // refreshes band/strength; the app re-mounts the surface on band change
    // (`{#key}`) so the pulse/shimmers replay. Re-shows when the widget was
    // force-hidden (focus safety net) while the trigger side still considers
    // it shown.
    if (incomingSession !== null && incomingSession === session && phase === "showing") {
      if (incomingMode === "glow") {
        glow = {
          band: String(args.band ?? "breath"),
          strength: Number(args.strength ?? 0),
          itemSize: Number(args.itemSize ?? 48),
        };
        return;
      }
      text = String(args.text ?? "") || null;
      return;
    }

    // New session (or recovered from a force-hide): fresh bubble.
    clearTimers();
    session = incomingSession;
    if (incomingMode === "glow") {
      mode = "glow";
      glow = {
        band: String(args.band ?? "breath"),
        strength: Number(args.strength ?? 0),
        itemSize: Number(args.itemSize ?? 48),
      };
      text = null;
      phase = glow ? "showing" : "idle";
      return;
    }
    mode = "text";
    glow = null;
    text = String(args.text ?? "") || null;
    phase = text ? "showing" : "idle";
    return;
  }

  // Hide request — ignore stale sessions (a newer tooltip owns the stage).
  const owner = pendingSession !== undefined ? pendingSession : session;
  if (incomingSession !== null && owner !== null && incomingSession !== owner) {
    return;
  }
  beginHide();
});

// Window visibility follows the phase: keep the window alive during the whole
// bubble-out + sparkle choreography, hide only when the show is fully over.
// Module-scope effects must run inside `$effect.root` (a bare module-level
// `$effect` throws `effect_orphan` and would fail the widget at load time).
const visible = $derived(phase !== "idle");
let visibilityGeneration = 0;
let visibilityQueue = Promise.resolve();
$effect.root(() => {
  $effect(() => {
    const shouldShow = visible;
    const generation = ++visibilityGeneration;
    visibilityQueue = visibilityQueue.catch(() => {}).then(async () => {
      if (generation !== visibilityGeneration) return;
      if (shouldShow) await Widget.self.show();
      else await Widget.self.hide();
    }).catch((error) => console.warn("Tooltip visibility update failed", error));
  });
});

// Safety net: the triggering webview can lose the pointer without emitting a
// hide (e.g. missed `pointerleave`, element removed). Any focus change means
// the user moved on — dismiss the tooltip with its animation.
// GLOW MODE IS EXEMPT: focus changes are exactly what drives the prediction
// (the model reacts to the user switching windows), so the ambient glow must
// survive them — only the explicit hide from the dock controller ends it.
let focusedAppHwnd = $state<number | null>(null);
subscribe(SeelenEvent.GlobalFocusChanged, ({ payload: focused }) => {
  focusedAppHwnd = focused.hwnd;
});

$effect.root(() => {
  let initialized = false;
  $effect(() => {
    focusedAppHwnd;
    if (!initialized) {
      initialized = true;
      return;
    }
    if (mode === "glow") return;
    // Do not subscribe this focus-only effect to phase via beginHide().
    untrack(beginHide);
  });
});

class State {
  get phase(): TooltipPhase {
    return phase;
  }

  get mode(): TooltipMode {
    return mode;
  }

  get text(): string | null {
    return text;
  }

  get glow(): { band: string; strength: number; itemSize: number } | null {
    return glow;
  }

  get showing(): boolean {
    return phase !== "idle";
  }
}

export const state = new State();
