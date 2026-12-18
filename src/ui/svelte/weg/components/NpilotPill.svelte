<script lang="ts">
  import { invoke, SeelenCommand, Widget } from "@seelen-ui/lib";
  import { Alignment, type WidgetId } from "@seelen-ui/lib/types";
  import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";
  import { onMount } from "svelte";
  import { t } from "../i18n/index.ts";
  import { settingsState } from "../state/settings.svelte.ts";
  import { systemState } from "../state/system.svelte.ts";
  import { npilot as npilotStore, publishFocus } from "../state/npilot.svelte.ts";

  /// The dock N-Pilot composer is the REAL text input for the taskbar (spec
  /// §1.1 / P0.1). It is the keyboard owner while it holds the N-Pilot focus
  /// lease; results render in the dedicated flyout (`@seelen/npilot-flyout`) as
  /// a non-activating companion. On an explicit handoff (Ask -> chat) the draft
  /// is copied to the flyout via `customArgs`, which becomes the new keyboard
  /// owner. Vertical compact mode keeps a trigger (click opens the flyout editor).

  const FLYOUT_ID = "@seelen/npilot-flyout" as WidgetId;

  const prefs = $derived(npilotStore.prefs);
  const dockHorizontal = $derived(
    settingsState.position === "Top" || settingsState.position === "Bottom",
  );

  /// Live capture activity mirrored from the flyout over the backend bridge.
  let micLive = $state<null | "recording" | "transcribing">(null);
  let visionLive = $state<null | { kind: "window" | "screen"; title: string }>(null);

  let pillEl = $state<HTMLDivElement | null>(null);
  let inputEl = $state<HTMLInputElement | null>(null);

  /// The dock's current draft.
  let draft = $state("");
  let composing = $state(false);
  /// The current focus-lease generation for serializing acquisitions.
  let focusGeneration = $state(0);
  let activeLeaseId = $state<string | null>(null);
  let dockFocusActive = $state(false);
  /// A monotonic UI-command id (commandId) per uncommitted query — used for
  /// exactly-once submit dispatch (NP-004). Deduped per session in the flyout.
  let commandSeq = 0;
  /// True once the user navigated results from the Dock editor; Enter then
  /// activates the selected row instead of submitting a plain question.
  let navigated = $state(false);
  /// Single-flight guard for the native focus lease. A click produces
  /// pointerdown + focus; two concurrent acquisitions superseded each other and
  /// could leave the losing path un-focused.
  let focusAcquiring = false;
  let lastFocusAcquireAtMs = 0;
  let wantComposerFocus = false;

  /// NP-018: monotonic draft revision. Bumped on every draft CHANGE so an ACK
  /// can tell "the exact committed text" apart from "newer text typed since the
  /// commit". Identifies a frozen commit via (commandId, draftRevision).
  let draftRevision = 0;
  /// NP-018 pending-commit ledger: commandId -> frozen {draftRevision, text} the
  /// Dock sent and is awaiting an Accepted ACK for. On matching Accepted, clear
  /// only the committed revision (preserving newer typing); on Rejected /
  /// timeout / lost flyout, restore it and offer a visible retry.
  let pendingCommits = new Map<string, { draftRevision: number; text: string }>();
  /// NP-018: visible retry affordance when a commit was Rejected or timed out
  /// (the flyout never accepted it). Shown near the composer so the prompt is
  /// never silently lost.
  let commitError = $state<string | null>(null);

  /// Whether the user is currently typing in the dock (a fresh uncommitted draft).
  const typing = $derived(draft.length > 0);

  /// Compute the pill anchor and trigger the flyout with a typed intent.
  /// `intent` is the explicit dispatch: toggle/open/update-query/voice/vision/
  /// focus-composer/submit-query/navigate/activate-selected/close (spec §1.4,
  /// P0.5). The draft travels in `customArgs` so a handoff never loses an unsent
  /// prompt. Returns the send.
  async function triggerFlyout(
    intent:
      | "toggle"
      | "open"
      | "update-query"
      | "voice"
      | "vision"
      | "focus-composer"
      | "submit-query"
      | "navigate"
      | "activate-selected"
      | "close"
      | "proactive-open",
    query?: string,
    extra?: { commandId?: string; draftRevision?: number; direction?: "up" | "down" },
  ) {
    if (!pillEl) return;
    // NP-002 §5.1: anchor to the N-Pilot EDITOR input rect, not the whole pill,
    // so the flyout centers on the actual composer field (the pill can be wider
    // than the input box).
    const editorEl = inputEl ?? pillEl;
    const elRect = editorEl.getBoundingClientRect();
    const viewRect = settingsState.widgetRect.hitboxRect;
    const webviewRect = settingsState.widgetRect.webviewRect;
    const toPhysical = (n: number) => Math.round(n * globalThis.devicePixelRatio);
    const position = settingsState.position;

    // NP-011/012 (spec §4.1): build ONE canonical geometry snapshot in PHYSICAL
    // screen pixels so the flyout coordinator can align to the editor, exclude
    // the Dock and clamp to the monitor without mixing coordinate spaces.
    const editorRectPx = {
      left: webviewRect.left + toPhysical(elRect.left),
      top: webviewRect.top + toPhysical(elRect.top),
      right: webviewRect.left + toPhysical(elRect.left + elRect.width),
      bottom: webviewRect.top + toPhysical(elRect.top + elRect.height),
    };
    const dockExclusionRectPx = {
      left: viewRect.left,
      top: viewRect.top,
      right: viewRect.right,
      bottom: viewRect.bottom,
    };
    const monitor = systemState.currentMonitor;
    const monitorRectPx = {
      left: monitor.rect.left,
      top: monitor.rect.top,
      right: monitor.rect.right,
      bottom: monitor.rect.bottom,
    };

    let x: number;
    let y: number;
    let alignX: Alignment | null;
    let alignY: Alignment | null;
    let dockEdge: "bottom" | "top" | "left" | "right";
    const gapPx = toPhysical(8);
    switch (position) {
      case "Top":
        x = viewRect.left + toPhysical(elRect.left + elRect.width / 2);
        y = viewRect.bottom + gapPx;
        alignX = Alignment.Center;
        alignY = Alignment.Start;
        dockEdge = "top";
        break;
      case "Left":
        x = viewRect.right + gapPx;
        y = viewRect.top + toPhysical(elRect.top + elRect.height / 2);
        alignX = Alignment.Start;
        alignY = Alignment.Center;
        dockEdge = "left";
        break;
      case "Right":
        x = viewRect.left - gapPx;
        y = viewRect.top + toPhysical(elRect.top + elRect.height / 2);
        alignX = Alignment.End;
        alignY = Alignment.Center;
        dockEdge = "right";
        break;
      default: // Bottom
        x = viewRect.left + toPhysical(elRect.left + elRect.width / 2);
        y = viewRect.top - gapPx;
        alignX = Alignment.Center;
        alignY = Alignment.End;
        dockEdge = "bottom";
        break;
    }

    const customArgs: Record<string, unknown> = {
      intent,
      generation: focusGeneration,
      anchorGeometry: {
        editorRectPx,
        dockExclusionRectPx,
        monitorRectPx,
        dockEdge,
        dpi: monitor.scaleFactor,
        generation: focusGeneration,
      },
    };
    if (query !== undefined) customArgs.query = query;
    if (extra?.commandId) customArgs.commandId = extra.commandId;
    if (extra?.draftRevision !== undefined) customArgs.draftRevision = extra.draftRevision;
    if (extra?.direction) {
      customArgs.direction = extra.direction;
      customArgs.queryGeneration = focusGeneration;
    }
    try {
      await invoke(SeelenCommand.TriggerWidget, {
        payload: {
          id: FLYOUT_ID,
          desiredPosition: { x, y },
          alignX,
          alignY,
          customArgs,
        },
      });
    } catch {
      thisInputFocus();
    }
  }

  /// Focus the dock input (DOM) AND acquire the caller-bound native focus lease
  /// plus `Widget.self.focusEditor()` so the editor actually receives keystrokes
  /// (Weg starts as WS_EX_NOACTIVATE).
  async function acquireDockFocus(): Promise<boolean> {
    // Never call `acquireDockFocusLease` / `Widget.self.focusEditor()` on
    // `@seelen/weg` (the 1920x1040 fullscreen Dock/Taskbar overlay): clearing
    // WS_EX_NOACTIVATE on that fullscreen transparent HWND strips
    // WS_EX_TRANSPARENT and blocks mouse clicks and scroll wheel events for
    // every window underneath. Hand focus directly to the compact N-Pilot flyout.
    wantComposerFocus = false;
    dockFocusActive = false;
    await triggerFlyout("focus-composer", draft);
    return false;
  }

  function thisInputFocus() {
    const el = inputEl;
    if (!el || !dockHorizontal || !wantComposerFocus) return;
    const apply = () => {
      if (!wantComposerFocus || !inputEl) return;
      if (document.activeElement !== inputEl) {
        inputEl.focus({ preventScroll: true });
      }
      try {
        const len = inputEl.value.length;
        inputEl.setSelectionRange(len, len);
      } catch {
        // ignore selection range errors
      }
    };
    apply();
    requestAnimationFrame(() => {
      apply();
      requestAnimationFrame(apply);
    });
  }

  /// Release the dock lease when the pilot is no longer the edit owner
  /// (on handoff to flyout, on blur, on unmount).
  async function releaseDockFocus() {
    inputEl?.blur();
    if (!activeLeaseId && !dockFocusActive && !focusAcquiring) return;
    focusGeneration += 1;
    const leaseId = activeLeaseId;
    activeLeaseId = null;
    dockFocusActive = false;
    publishFocus({
      owner: "none",
      mode: "hidden",
      generation: focusGeneration,
      confirmed: false,
      reason: null,
    });
    await npilotStore.releaseDockFocusLease(leaseId);
  }

  function resolvePointerTarget(rawTarget: EventTarget | null): Element | null {
    const node = rawTarget as (Node & { closest?: Element["closest"] }) | null;
    if (!node) return null;
    if (typeof node.closest === "function") return node as Element;
    return node.parentElement ?? null;
  }

  async function onComposerPointer(event?: PointerEvent) {
    const target = resolvePointerTarget(event?.target ?? null);
    if (target?.closest("button, .npilot-clear, .npilot-commit-retry")) return;
    if (target && !target.closest(".npilot-pill-input, .npilot-input")) return;
    if (!dockHorizontal) {
      wantComposerFocus = false;
      await releaseDockFocus();
      await triggerFlyout("focus-composer", draft);
      return;
    }
    if (target && target !== inputEl) {
      event?.preventDefault();
    }
    wantComposerFocus = true;
    await Promise.allSettled([acquireDockFocus(), triggerFlyout("update-query", draft)]);
  }

  function onInputFocus() {
    if (!dockHorizontal) {
      inputEl?.blur();
      return;
    }
    if (!wantComposerFocus) {
      inputEl?.blur();
      return;
    }
    if (!dockFocusActive && !focusAcquiring) {
      void acquireDockFocus();
      void triggerFlyout("update-query", draft);
    } else {
      thisInputFocus();
    }
  }

  async function onInput() {
    const next = inputEl?.value ?? "";
    draft = next;
    draftRevision += 1;
    navigated = false;
    if (dockHorizontal && !dockFocusActive && !focusAcquiring) {
      wantComposerFocus = true;
      void acquireDockFocus();
    }
    void triggerFlyout("update-query", draft);
  }

  function onCompositionStart() {
    composing = true;
  }
  function onCompositionEnd() {
    composing = false;
  }

  async function onKeydown(event: KeyboardEvent) {
    if (composing || event.repeat) return;
    if (event.key === "Escape") {
      event.preventDefault();
      wantComposerFocus = false;
      inputEl?.blur();
      void releaseDockFocus();
      void triggerFlyout("close");
      return;
    }
    if (event.key !== "Enter" && dockHorizontal && !dockFocusActive && !focusAcquiring) {
      wantComposerFocus = true;
      void acquireDockFocus();
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      navigated = true;
      void triggerFlyout("navigate", draft, { direction: "down" });
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      navigated = true;
      void triggerFlyout("navigate", draft, { direction: "up" });
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      const text = draft.trim();
      wantComposerFocus = false;
      if (!text) {
        await releaseDockFocus();
        void triggerFlyout("focus-composer", "");
        return;
      }
      const commandId = `dock-${Date.now()}-${++commandSeq}`;
      pendingCommits.set(commandId, { draftRevision, text });
      await releaseDockFocus();
      if (navigated) {
        void triggerFlyout("activate-selected", text, { commandId, draftRevision });
        navigated = false;
      } else {
        void triggerFlyout("submit-query", text, { commandId, draftRevision });
      }
      return;
    }
  }

  function clearDraft() {
    draft = "";
    draftRevision += 1;
    if (inputEl) inputEl.value = "";
    wantComposerFocus = true;
    thisInputFocus();
    void triggerFlyout("update-query", "");
  }

  async function runAction(action: "voice" | "vision") {
    wantComposerFocus = false;
    inputEl?.blur();
    await releaseDockFocus();
    void triggerFlyout(action, draft);
  }

  async function refreshActivity() {
    try {
      const a = (await terminalBus.invoke(TerminalCommand.NaiNpilotActivity)) as {
        mic: string;
        vision: { kind: "window" | "screen"; title: string } | null;
      };
      micLive = a.mic === "recording" || a.mic === "transcribing" ? a.mic : null;
      visionLive = a.vision ?? null;
    } catch {
      // bridge not ready yet — leave indicators off
    }
  }

  onMount(() => {
    const applyActivityPayload = (rawPayload: unknown) => {
      const a = (rawPayload ?? {}) as {
        mic?: string;
        vision?: { kind: "window" | "screen"; title: string } | null;
      };
      micLive =
        a.mic === "recording" || a.mic === "transcribing"
          ? (a.mic as "recording" | "transcribing")
          : null;
      visionLive = a.vision ?? null;
    };
    // Subscribe BEFORE initial fetch and listen on both canonical and daemon event names.
    const unsub = terminalBus
      .subscribe(TerminalEvent.NaiNpilotActivityChanged, (event) => {
        applyActivityPayload(event.payload);
      })
      .catch(() => () => {});
    const unsubAlias = terminalBus
      .subscribe("nai::npilot-activity-changed" as never, (event: { payload: unknown }) => {
        applyActivityPayload(event.payload);
      })
      .catch(() => () => {});
    void refreshActivity();
    const unsubProactive = terminalBus
      .subscribe(TerminalEvent.NaiNpilotProactiveOpening, (event) => {
        const opening = event.payload as {
          openingId?: string;
          expiresAtMs?: number;
          body?: string;
        };
        if (
          !opening?.openingId ||
          !opening?.body ||
          (opening.expiresAtMs ?? 0) <= Date.now()
        ) {
          return;
        }
        void triggerFlyout("proactive-open");
      })
      .catch(() => () => {});
    const unsubCommit = terminalBus
      .subscribe(TerminalEvent.NaiNpilotCommitAck, (event) => {
        const ack = (event.payload ?? {}) as {
          commandId?: string;
          draftRevision?: number;
          kind?: string;
        };
        const cid = ack.commandId;
        if (!cid) return;
        const frozen = pendingCommits.get(cid);
        if (!frozen) return;
        pendingCommits.delete(cid);
        if (ack.kind === "accepted") {
          commitError = null;
          if (draftRevision === frozen.draftRevision && draft === frozen.text) {
            draft = "";
            draftRevision += 1;
            if (inputEl) inputEl.value = "";
          }
        } else if (ack.kind === "rejected") {
          commitError = "That request was not sent. Retry?";
          if (!draft) {
            draft = frozen.text;
            if (inputEl) inputEl.value = frozen.text;
          }
        }
      })
      .catch(() => () => {});
    const commitTimers = new Map<string, ReturnType<typeof setTimeout>>();
    for (const [cid, frozen] of pendingCommits) {
      commitTimers.set(
        cid,
        setTimeout(() => {
          if (!pendingCommits.has(cid)) return;
          pendingCommits.delete(cid);
          commitError = "No response from the assistant. Retry?";
          if (!draft) {
            draft = frozen.text;
            if (inputEl) inputEl.value = frozen.text;
          }
        }, 6000),
      );
    }
    const onDocFocus = () => {
      if (!dockHorizontal || !wantComposerFocus) {
        if (inputEl && document.activeElement === inputEl) {
          inputEl.blur();
        }
        return;
      }
      thisInputFocus();
    };
    const onDocBlur = () => {
      if (focusAcquiring || Date.now() - lastFocusAcquireAtMs < 350) return;
      inputEl?.blur();
      wantComposerFocus = false;
      void releaseDockFocus();
    };
    const onDocPointerDown = (event: PointerEvent) => {
      const target = resolvePointerTarget(event.target);
      if ((pillEl && target && pillEl.contains(target)) || target?.closest(".npilot-pill-composer")) {
        return;
      }
      wantComposerFocus = false;
      inputEl?.blur();
      void releaseDockFocus();
    };
    window.addEventListener("focus", onDocFocus);
    window.addEventListener("blur", onDocBlur);
    document.addEventListener("pointerdown", onDocPointerDown, true);
    return () => {
      window.removeEventListener("focus", onDocFocus);
      window.removeEventListener("blur", onDocBlur);
      document.removeEventListener("pointerdown", onDocPointerDown, true);
      wantComposerFocus = false;
      inputEl?.blur();
      void releaseDockFocus();
      void unsub.then((u) => u());
      void unsubAlias.then((u) => u());
      void unsubCommit.then((u) => u());
      void unsubProactive.then((u) => u());
      commitTimers.forEach((timer) => clearTimeout(timer));
    };
  });

  function retryCommit() {
    const text = draft.trim();
    if (!text || !commitError) return;
    commitError = null;
    const commandId = `dock-${Date.now()}-${++commandSeq}`;
    pendingCommits.set(commandId, { draftRevision, text });
    void triggerFlyout("submit-query", text, { commandId, draftRevision });
  }

  const containerStyle = $derived(dockHorizontal ? `width: ${npilotStore.width}px;` : "");
</script>

<div
  class="npilot-pill-composer"
  bind:this={pillEl}
  style={containerStyle}
  data-open-horizontal={dockHorizontal}
  role="group"
  aria-label={$t("npilot.label")}
>
  {#if dockHorizontal}
    <div
      class="npilot-pill npilot-pill-input"
      role="presentation"
      data-empty={!typing}
      onpointerdown={(e) => {
        void onComposerPointer(e);
      }}
    >
      <span class="npilot-mark" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="14" height="14" fill="currentColor">
          <path
            d="M12 2l1.9 5.7L19.6 9.6l-5.7 1.9L12 17.2l-1.9-5.7L4.4 9.6l5.7-1.9L12 2zM19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8L19 15z"
          />
        </svg>
      </span>
      <input
        bind:this={inputEl}
        class="npilot-input"
        type="text"
        placeholder={npilotStore.placeholder}
        value={draft}
        aria-label={$t("npilot.placeholder_label")}
        onfocus={onInputFocus}
        oninput={onInput}
        onkeydown={onKeydown}
        oncompositionstart={onCompositionStart}
        oncompositionend={onCompositionEnd}
      />
      {#if typing}
        <button class="npilot-clear" onclick={clearDraft} aria-label={$t("npilot.clear")} tabindex="-1">×</button>
      {/if}
      {#if commitError}
        <span class="npilot-commit-error">
          <span class="npilot-commit-error-text">{commitError}</span>
          <button class="npilot-commit-retry" onclick={retryCommit} tabindex="-1">↻ Retry</button>
        </span>
      {/if}
    </div>
  {:else}
    <button
      class="npilot-pill npilot-pill-compact"
      onclick={() => {
        wantComposerFocus = false;
        inputEl?.blur();
        void releaseDockFocus().finally(() => {
          void triggerFlyout("focus-composer", draft);
        });
      }}
      aria-label={$t("npilot.placeholder_label")}
    >
      <span class="npilot-mark" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor">
          <path
            d="M12 2l1.9 5.7L19.6 9.6l-5.7 1.9L12 17.2l-1.9-5.7L4.4 9.6l5.7-1.9L12 2zM19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8L19 15z"
          />
        </svg>
      </span>
    </button>
  {/if}

  <div class="npilot-pill-actions">
    {#if prefs?.visionEnabled}
      <button
        class="npilot-action"
        title={$t("npilot.vision_title")}
        onclick={(e) => {
          e.stopPropagation();
          void runAction("vision");
        }}
        aria-label={$t("npilot.vision_title")}
      >
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8">
          <path d="M5 8.7h1.7M17.3 8.7H19" stroke-linecap="round" />
          <circle cx="6.25" cy="12" r="3.3" />
          <circle cx="17.75" cy="12" r="3.3" />
        </svg>
      </button>
    {/if}
    {#if prefs?.voiceEnabled}
      <button
        class="npilot-action"
        class:active={micLive !== null}
        title={$t("npilot.voice_title")}
        onclick={(e) => {
          e.stopPropagation();
          void runAction("voice");
        }}
        aria-label={$t("npilot.voice_title")}
      >
        <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.8">
          <rect x="9" y="3" width="6" height="11" rx="3" />
          <path d="M5.5 11.5a6.5 6.5 0 0013 0M12 18v3" stroke-linecap="round" />
        </svg>
      </button>
    {/if}
    {#if micLive}
      <span class="npilot-live-indicator" role="status" aria-live="polite" title={micLive === "transcribing" ? $t("npilot.voice_status_transcribing") : $t("npilot.voice_status_listening")}>
        <span class="npilot-live-dot" aria-hidden="true"></span>
        {micLive === "transcribing" ? $t("npilot.voice_status_transcribing") : $t("npilot.voice_status_listening")}
      </span>
    {/if}
    {#if visionLive}
      <span class="npilot-live-indicator npilot-vision-live" role="status" aria-live="polite">
        <span class="npilot-live-dot" aria-hidden="true"></span>
        {visionLive.kind === "screen" ? $t("npilot.vision_hud_screen") : $t("npilot.vision_hud_app", { title: visionLive.title })}
      </span>
    {/if}
  </div>
</div>

<style>
  .npilot-pill-composer {
    display: flex;
    align-items: center;
    gap: 6px;
    min-height: var(--config-item-size);
    flex-shrink: 0;
  }

  /* Vertical dock: the pill collapses to a compact icon cluster. */
  .npilot-pill-composer[data-open-horizontal="false"] {
    width: var(--config-item-size);
    flex-direction: column;
    height: calc(var(--config-item-size) * 0.82);
    gap: 3px;
    padding: 4px 0;
  }

  .npilot-pill {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    height: var(--config-item-size);
    padding: 0 10px;
    border-radius: var(--item-border-radius, 3px);
    background-color: color-mix(in srgb, var(--nai-shell-anthracite, #252a32) 88%, transparent);
    background-image: linear-gradient(
      180deg,
      rgba(255, 255, 255, 0.055) 0%,
      rgba(0, 0, 0, 0.12) 100%
    );
    box-shadow:
      inset 0 0 0 1px var(--nai-shell-metal-soft, rgba(212, 190, 138, 0.16)),
      inset 0 1px 0 var(--nai-shell-inner-highlight, rgba(255, 255, 255, 0.09));
    cursor: text;
    transition: box-shadow 150ms ease, background-color 150ms ease;
  }
  /* Focus ring belongs to the ACTUAL editor input, not an ancestor button */
  .npilot-pill:focus-within {
    box-shadow:
      inset 0 0 0 1px var(--nai-shell-metal-strong, rgba(212, 190, 138, 0.4)),
      inset 0 1px 0 rgba(255, 255, 255, 0.14),
      0 0 0 2px color-mix(in srgb, var(--nai-shell-yellow, #ebc201) 18%, transparent);
    background-color: color-mix(
      in srgb,
      var(--nai-shell-anthracite-raised, #2e3540) 92%,
      transparent
    );
  }
  .npilot-input {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    background: transparent;
    color: var(--nai-shell-ink, #e8edf5);
    font-family: var(--nai-font-ui, "Segoe UI", sans-serif);
    font-size: var(--nai-text-body, 14px);
    font-weight: var(--nai-weight-regular, 500);
    caret-color: var(--nai-shell-yellow, #ebc201);
  }
  .npilot-input::placeholder {
    color: var(--nai-shell-ink-muted, #9aa5b6);
    opacity: 1;
  }
  .npilot-clear {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    border: none;
    border-radius: 3px;
    background: color-mix(in srgb, var(--nai-shell-graphite, #11151c) 70%, transparent);
    color: var(--nai-shell-ink-muted, #9aa5b6);
    font-size: 14px;
    line-height: 1;
    cursor: pointer;
    flex-shrink: 0;
  }
  .npilot-clear:hover {
    color: var(--nai-shell-ink, #e8edf5);
  }
  /* NP-018: transient commit failure / retry affordance. Never steals the caret. */
  .npilot-commit-error {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin-left: 6px;
    font-size: 11px;
    color: oklch(0.7 0.12 30);
    white-space: nowrap;
    pointer-events: auto;
  }
  .npilot-commit-error-text {
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .npilot-commit-retry {
    border: 1px solid oklch(0.7 0.12 30 / 0.5);
    background: transparent;
    color: inherit;
    border-radius: 4px;
    padding: 1px 6px;
    font-size: 11px;
    cursor: pointer;
  }
  .npilot-commit-retry:hover {
    background: oklch(0.7 0.12 30 / 0.12);
  }
  .npilot-pill-compact {
    justify-content: center;
    cursor: pointer;
    padding: 0;
  }
  .npilot-mark {
    display: inline-flex;
    color: var(--nai-shell-turquoise, #50d1ba);
    flex-shrink: 0;
  }

  .npilot-pill-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }
  .npilot-pill-composer[data-open-horizontal="false"] .npilot-pill-actions {
    flex-wrap: wrap;
    justify-content: center;
  }

  .npilot-action {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    border: none;
    border-radius: 2px;
    background: transparent;
    color: var(--nai-shell-ink-muted, #9aa5b6);
    cursor: pointer;
    flex-shrink: 0;
    transition: color 150ms ease, background-color 150ms ease;
  }
  .npilot-action:hover {
    background-color: color-mix(
      in srgb,
      var(--nai-shell-anthracite-raised, #2e3540) 82%,
      transparent
    );
    color: var(--nai-shell-ink, #e8edf5);
  }
  .npilot-action.active {
    color: oklch(0.62 0.22 25);
  }

  .npilot-live-indicator {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 7px;
    border-radius: 10px;
    background: oklch(0.5 0.16 25 / 0.16);
    color: oklch(0.72 0.18 25);
    font-size: 10px;
    font-weight: 600;
    white-space: nowrap;
    flex-shrink: 0;
  }
  .npilot-live-indicator.npilot-vision-live {
    background: oklch(0.5 0.12 280 / 0.16);
    color: oklch(0.72 0.14 280);
  }
  .npilot-live-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: oklch(0.65 0.22 25);
    animation: npilot-pulse 1.2s ease-in-out infinite;
  }
  .npilot-vision-live .npilot-live-dot {
    background: oklch(0.68 0.14 280);
  }
  @keyframes npilot-pulse {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.35;
    }
  }
</style>
