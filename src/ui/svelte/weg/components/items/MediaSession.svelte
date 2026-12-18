<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { FileIcon, Icon } from "libs/ui/svelte/components/Icon/index.ts";
  import { globalTicker } from "../../../../../../libs/ui/shared/marqueeTicker.ts";
  import { terminalBus, TerminalCommand, TerminalEvent } from "@nai/terminal-bus";
  import { convertFileSrc, invoke as tauriInvoke } from "@tauri-apps/api/core";
  import { t } from "../../i18n/index.ts";
  import type { MediaWegItem } from "../../types.ts";
  import { settingsState } from "../../state/settings.svelte.ts";
  import { getMenuForItem } from "../../generalMenu.ts";
  import { players } from "../../state/getters.svelte.ts";
  import { dockPopups } from "../../dockPopups.svelte.ts";

  interface Props {
    item: MediaWegItem;
  }

  interface NaiMediaSession {
    sessionId: string | null;
    mediaId: string;
    kind: string;
    source: string;
    title: string | null;
    thumbnail: string | null;
    playing: boolean;
    positionMs: number;
    durationMs: number;
    owner: string;
    artist?: string | null;
    album?: string | null;
    studioMode?: string | null;
    bpm?: number | null;
    camelotKey?: string | null;
    collectorCount?: number | null;
  }

  let { item }: Props = $props();

  let thePlayer = $state<NaiMediaSession | null>(null);
  const smtcSession = $derived(players.value.find((s) => s.default));
  const isThePlayerActive = $derived(
    Boolean(
      thePlayer &&
        (thePlayer.sessionId === "the-player" ||
          thePlayer.mediaId === "the-player" ||
          thePlayer.owner === "the-player"),
    ),
  );
  const hasActiveSession = $derived(Boolean(isThePlayerActive || smtcSession));
  const hasControllableSession = $derived(
    Boolean(isThePlayerActive || (smtcSession && smtcSession.umid)),
  );

  const isPlaying = $derived(
    isThePlayerActive ? Boolean(thePlayer?.playing) : Boolean(smtcSession?.playing),
  );

  const displayTitle = $derived.by(() => {
    if (isThePlayerActive) {
      return thePlayer?.title || "NAI Files — The Player!";
    }
    if (smtcSession?.title) {
      return smtcSession.title;
    }
    return $t("media.not_playing");
  });

  const displaySubtitle = $derived.by(() => {
    if (isThePlayerActive) {
      const parts = [thePlayer?.artist, thePlayer?.album].filter(Boolean);
      return parts.join(" · ");
    }
    return smtcSession?.author ?? "";
  });

  const rawThumb = $derived(
    isThePlayerActive
      ? (thePlayer?.thumbnail || null)
      : (smtcSession?.thumbnail || null),
  );
  const thumbnailSrc = $derived(rawThumb ? convertFileSrc(rawThumb) : null);

  const currentDurationSec = $derived.by(() => {
    if (isThePlayerActive && thePlayer?.durationMs) {
      return Math.floor(thePlayer.durationMs / 1000);
    }
    return 0;
  });

  let currentPositionSec = $state(0);
  $effect(() => {
    if (isThePlayerActive && thePlayer?.positionMs != null) {
      currentPositionSec = Math.floor(thePlayer.positionMs / 1000);
    }
  });

  // Position tick interpolation while playing
  $effect(() => {
    if (!isPlaying) return;
    const interval = window.setInterval(() => {
      if (currentDurationSec > 0 && currentPositionSec < currentDurationSec) {
        currentPositionSec += 1;
      }
    }, 1000);
    return () => clearInterval(interval);
  });

  const progressPercent = $derived.by(() => {
    if (currentDurationSec <= 0) return 0;
    return Math.min(100, Math.max(0, (currentPositionSec / currentDurationSec) * 100));
  });

  // Format time mm:ss
  function formatTime(sec: number): string {
    if (isNaN(sec) || sec < 0) return "0:00";
    const m = Math.floor(sec / 60);
    const s = Math.floor(sec % 60);
    return `${m}:${s < 10 ? "0" : ""}${s}`;
  }

  // Hover state with grace period & viewport-anchored floating card position
  let containerEl: HTMLElement | null = $state(null);
  let cardPositionStyle = $state("");
  let isHovered = $state(false);
  let isSearchFocused = $state(false);
  let hoverLeaveTimeout: number | null = null;

  function updateCardPosition() {
    if (!containerEl) return;
    const rect = containerEl.getBoundingClientRect();
    const edge = String(settingsState.position || "Bottom");
    const cardW = 410;
    const clampLeft = Math.max(8, Math.min(window.innerWidth - cardW - 8, rect.right - cardW));
    if (edge === "Top") {
      const top = Math.min(window.innerHeight - 16, Math.round(rect.bottom + 6));
      cardPositionStyle = `left: ${Math.round(clampLeft)}px; top: ${top}px;`;
    } else if (edge === "Left") {
      const left = Math.min(window.innerWidth - cardW - 8, Math.round(rect.right + 6));
      const bottom = Math.max(8, Math.round(window.innerHeight - rect.bottom));
      cardPositionStyle = `left: ${left}px; bottom: ${bottom}px;`;
    } else if (edge === "Right") {
      const right = Math.max(8, Math.round(window.innerWidth - rect.left + 6));
      const bottom = Math.max(8, Math.round(window.innerHeight - rect.bottom));
      cardPositionStyle = `right: ${right}px; bottom: ${bottom}px;`;
    } else {
      const bottom = Math.max(8, Math.round(window.innerHeight - rect.top + 6));
      cardPositionStyle = `left: ${Math.round(clampLeft)}px; bottom: ${bottom}px;`;
    }
  }

  $effect(() => {
    if (!isHovered && !isSearchFocused) return;
    updateCardPosition();
    const onRelayout = () => updateCardPosition();
    window.addEventListener("resize", onRelayout);
    window.addEventListener("scroll", onRelayout, true);
    return () => {
      window.removeEventListener("resize", onRelayout);
      window.removeEventListener("scroll", onRelayout, true);
    };
  });

  function onPointerEnter() {
    if (hoverLeaveTimeout) {
      clearTimeout(hoverLeaveTimeout);
      hoverLeaveTimeout = null;
    }
    updateCardPosition();
    isHovered = true;
  }

  function onPointerLeave() {
    if (hoverLeaveTimeout) clearTimeout(hoverLeaveTimeout);
    hoverLeaveTimeout = window.setTimeout(() => {
      if (!isSearchFocused) {
        isHovered = false;
      }
    }, 320);
  }

  // Native Focus Lease for Search Input so physical keystrokes flow into Dock
  let activeLeaseId: string | null = null;
  let focusGeneration = 0;

  async function acquireDockFocus() {
    focusGeneration += 1;
    const gen = focusGeneration;
    try {
      const outcome = await terminalBus.invoke<{
        leaseId?: string;
        styleChanged?: boolean;
        foregroundConfirmed?: boolean;
        errorCode?: string | null;
      }>(TerminalCommand.NaiNpilotAcquireFocusLease, {
        purpose: "dock-compose",
        generation: gen,
      });
      if (gen !== focusGeneration) return;
      activeLeaseId = outcome?.leaseId ?? null;
    } catch (err) {
      console.error("Failed to acquire focus lease for dock input", err);
    }
  }

  async function releaseDockFocus() {
    const leaseId = activeLeaseId;
    activeLeaseId = null;
    if (leaseId) {
      try {
        await terminalBus.invoke(TerminalCommand.NaiNpilotReleaseFocusLease, { leaseId });
      } catch (err) {
        console.error("Failed to release focus lease", err);
      }
    }
  }

  // Quick search sync with The Player!
  let searchQuery = $state("");
  let searchDebounceTimer: number | null = null;

  function onSearchInput() {
    if (searchDebounceTimer) clearTimeout(searchDebounceTimer);
    searchDebounceTimer = window.setTimeout(() => {
      sendPlayerCommand("search:" + searchQuery);
    }, 140);
  }

  function onSearchKeyDown(e: KeyboardEvent) {
    if (e.key === "Enter") {
      e.preventDefault();
      sendPlayerCommand("search:" + searchQuery);
      sendPlayerCommand("open");
    } else if (e.key === "Escape") {
      searchQuery = "";
      sendPlayerCommand("search:");
      isHovered = false;
      void releaseDockFocus();
    }
  }

  function onClearSearch() {
    searchQuery = "";
    sendPlayerCommand("search:");
  }

  // Seek bar click handler
  function onSeekClick(e: MouseEvent) {
    const target = e.currentTarget as HTMLElement;
    const rect = target.getBoundingClientRect();
    const ratio = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
    const targetSec = Math.floor(ratio * currentDurationSec);
    currentPositionSec = targetSec;
    sendPlayerCommand("seek:" + targetSec);
  }

  function onScrubKeyDown(e: KeyboardEvent) {
    if (e.key === "ArrowLeft") {
      const targetSec = Math.max(0, currentPositionSec - 5);
      currentPositionSec = targetSec;
      sendPlayerCommand("seek:" + targetSec);
    } else if (e.key === "ArrowRight") {
      const targetSec = Math.min(currentDurationSec, currentPositionSec + 5);
      currentPositionSec = targetSec;
      sendPlayerCommand("seek:" + targetSec);
    }
  }

  // Realistic HawkEye VFD Level Meter ballistics (-42dB .. +3dB)
  let lRmsPct = $state(0.04);
  let lPeakPct = $state(0.06);
  let lHoldPct = $state(0.06);

  let rRmsPct = $state(0.04);
  let rPeakPct = $state(0.06);
  let rHoldPct = $state(0.06);

  $effect(() => {
    if (!isPlaying) {
      lRmsPct = 0.02;
      lPeakPct = 0.02;
      lHoldPct = 0.02;
      rRmsPct = 0.02;
      rPeakPct = 0.02;
      rHoldPct = 0.02;
      return;
    }
    const interval = window.setInterval(() => {
      const baseL = 0.45 + Math.random() * 0.45;
      const baseR = 0.45 + Math.random() * 0.45;

      const nLRms = baseL * 0.82;
      const nLPeak = Math.min(1, baseL * 1.05);
      lRmsPct = nLRms;
      lPeakPct = nLPeak;
      if (nLPeak >= lHoldPct) lHoldPct = nLPeak;
      else lHoldPct = Math.max(nLPeak, lHoldPct - 0.025);

      const nRRms = baseR * 0.82;
      const nRPeak = Math.min(1, baseR * 1.05);
      rRmsPct = nRRms;
      rPeakPct = nRPeak;
      if (nRPeak >= rHoldPct) rHoldPct = nRPeak;
      else rHoldPct = Math.max(nRPeak, rHoldPct - 0.025);
    }, 60);
    return () => clearInterval(interval);
  });

  function registerTitleTicker(node: HTMLElement) {
    const contentEl = node.querySelector<HTMLElement>(".media-session-ticker-content");
    if (!contentEl) return;
    const handle = globalTicker.register(node, contentEl);
    const pause = () => handle.setPaused(true);
    const resume = () => handle.setPaused(false);
    node.addEventListener("pointerenter", pause);
    node.addEventListener("pointerleave", resume);
    node.addEventListener("focusin", pause);
    node.addEventListener("focusout", resume);
    return () => {
      node.removeEventListener("pointerenter", pause);
      node.removeEventListener("pointerleave", resume);
      node.removeEventListener("focusin", pause);
      node.removeEventListener("focusout", resume);
      handle.unregister();
    };
  }

  function normalizeIncomingSession(raw: Record<string, unknown> | null | undefined): NaiMediaSession | null {
    if (!raw || typeof raw !== "object") return null;
    if (raw.active === false && !raw.sessionId) return null;
    if (raw.active === true && !raw.sessionId) {
      return {
        sessionId: "the-player",
        mediaId: String(raw.mediaId ?? "the-player"),
        kind: String(raw.kind ?? "audio"),
        source: String(raw.source ?? "the-player"),
        title: (raw.title as string | null) ?? null,
        thumbnail: (raw.thumbnail as string | null) ?? null,
        playing: Boolean(raw.playing),
        positionMs: Number(raw.positionMs ?? 0),
        durationMs: Number(raw.durationMs ?? 0),
        owner: String(raw.owner ?? raw.source ?? "the-player"),
        artist: (raw.artist as string | null) ?? null,
        album: (raw.album as string | null) ?? null,
        studioMode: (raw.studioMode as string | null) ?? null,
        bpm: typeof raw.bpm === "number" ? raw.bpm : null,
        camelotKey: (raw.camelotKey as string | null) ?? null,
        collectorCount: typeof raw.collectorCount === "number" ? raw.collectorCount : null,
      };
    }
    return raw as unknown as NaiMediaSession;
  }

  onMount(() => {
    const fetchHttpPlayerState = () =>
      fetch("http://127.0.0.1:37074/api/nai/player/state")
        .then((r) => (r.ok ? r.json() : null))
        .then((httpState) => {
          const httpNorm = normalizeIncomingSession(httpState as Record<string, unknown>);
          if (httpNorm?.sessionId) {
            thePlayer = httpNorm;
          }
        })
        .catch(() => {});

    void terminalBus
      .invoke(TerminalCommand.NaiMediaSessionQuery)
      .then((res) => {
        const norm = normalizeIncomingSession(res as Record<string, unknown>);
        if (norm?.sessionId) {
          thePlayer = norm;
          return;
        }
        return fetchHttpPlayerState();
      })
      .catch(() => fetchHttpPlayerState());

    const retryTimer = window.setTimeout(() => {
      if (!thePlayer?.sessionId) {
        void fetchHttpPlayerState();
      }
    }, 1500);

    let unlisten: (() => void) | undefined;
    let disposed = false;
    void terminalBus
      .subscribe<Record<string, unknown>>(TerminalEvent.NaiMediaSessionChanged, (ev) => {
        const norm = normalizeIncomingSession(ev?.payload);
        if (norm) {
          thePlayer = norm;
        } else if (ev?.payload && typeof ev.payload === "object") {
          thePlayer = null;
        }
      })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {});

    return () => {
      disposed = true;
      clearTimeout(retryTimer);
      unlisten?.();
    };
  });

  const ownerKey = crypto.randomUUID();
  onDestroy(() => {
    dockPopups.releaseOwner(ownerKey);
    if (hoverLeaveTimeout) clearTimeout(hoverLeaveTimeout);
    if (searchDebounceTimer) clearTimeout(searchDebounceTimer);
    void releaseDockFocus();
  });

  function onContextMenu(e: MouseEvent) {
    e.stopPropagation();
    const alignX = settingsState.popupAlignX;
    const alignY = settingsState.popupAlignY;
    dockPopups.openContextMenu(ownerKey, { ...getMenuForItem($t, item), alignX, alignY });
  }

  function resolveDockClick(): boolean {
    if (dockPopups.resolveLeftClick(ownerKey) === "consumed") return false;
    dockPopups.closePreview("dock-item-click");
    return true;
  }

  function sendPlayerCommand(action: string) {
    if (!resolveDockClick()) return;
    void terminalBus.invoke(TerminalCommand.NaiThePlayerCommand, { action }).catch(() => {});
  }

  function onClickThumbnail() {
    if (!resolveDockClick()) return;
    sendPlayerCommand("open");
  }

  function onClickTransport(
    smtcCmd: string,
    playerAction: "prev" | "playpause" | "stop" | "next",
  ) {
    if (!resolveDockClick()) return;
    if (isThePlayerActive) {
      void terminalBus
        .invoke(TerminalCommand.NaiThePlayerCommand, { action: playerAction })
        .catch(() => {});
      return;
    }
    if (smtcSession) {
      if (playerAction === "stop" && !smtcSession.playing) return;
      tauriInvoke(smtcCmd, { id: smtcSession.umid }).catch(console.error);
      return;
    }
    // Idle fallback: launch The Player! in NAI Files when play is pressed
    if (playerAction === "playpause") {
      void terminalBus
        .invoke(TerminalCommand.NaiThePlayerCommand, { action: "open" })
        .catch(() => {});
    }
  }

  const tooltip = $derived.by(() => {
    if (isThePlayerActive) {
      const sub = displaySubtitle ? ` — ${displaySubtitle}` : "";
      return `${displayTitle}${sub}`;
    }
    if (smtcSession) {
      const sub = smtcSession.author ? ` — ${smtcSession.author}` : "";
      return `${smtcSession.title || $t("media.label")}${sub}`;
    }
    return $t("media.label");
  });
</script>

<div
  role="group"
  bind:this={containerEl}
  class="weg-item weg-item-large media-session-container"
  class:media-playing={isPlaying}
  class:media-active={hasActiveSession}
  class:media-hovered={isHovered}
  aria-label={tooltip}
  oncontextmenu={onContextMenu}
  onpointerenter={onPointerEnter}
  onpointerleave={onPointerLeave}
>
  <!-- COMPACT DOCK BAR ITEM -->
  <div class="media-session">
    {#if thumbnailSrc}
      <div class="media-session-blurred-thumbnail-container" aria-hidden="true">
        <img class="media-session-blurred-thumbnail" src={thumbnailSrc} loading="lazy" alt="" />
      </div>
    {/if}

    <button
      type="button"
      class="media-session-thumbnail-container"
      onclick={onClickThumbnail}
      aria-label={isThePlayerActive ? "The Player! (NAI Files)" : (hasActiveSession ? "Media" : "Open NAI Files — The Player!")}
    >
      {#if thumbnailSrc}
        <img class="media-session-thumbnail" src={thumbnailSrc} loading="lazy" alt="" />
      {:else}
        <div class="media-session-default-art">
          <Icon iconName="TbMusic" />
        </div>
      {/if}
      {#if isThePlayerActive}
        <span class="media-session-app-badge">
          <FileIcon class="media-session-app-icon" umid="NAI.Files_w1kma8hx1t516!App" />
        </span>
      {:else if smtcSession}
        <span class="media-session-app-badge">
          <FileIcon class="media-session-app-icon" umid={smtcSession.umid} />
        </span>
      {/if}
    </button>

    <div class="media-session-info">
      <!-- FULL WIDTH TITLE: ZERO BPM PILL CLUTTER -->
      <div class="media-session-header-row">
        <div class="media-session-ticker-viewport" {@attach registerTitleTicker}>
          <span
            class="media-session-ticker-content media-session-title"
            class:media-session-title-default={!hasActiveSession}
          >
            {displayTitle}{displaySubtitle ? ` · ${displaySubtitle}` : ""}
          </span>
        </div>
      </div>

      <!-- COMPACT TRANSPORT: ONLY PLAY & STOP ARE AMBER 1:1! -->
      <div class="media-session-vfd-bezel">
        <button
          type="button"
          class="vfd-key-mini vfd-sec"
          onclick={() => onClickTransport("media_prev", "prev")}
          disabled={!hasControllableSession}
          aria-label="Previous Track"
        >
          <span class="vfd-glyph">|◀</span>
        </button>

        <span class="vfd-seam"></span>

        <!-- AMBER PLAY/PAUSE -->
        <button
          type="button"
          class="vfd-key-mini vfd-amber-btn"
          class:lit={isPlaying}
          onclick={() => onClickTransport("media_toggle_play_pause", "playpause")}
          aria-label={isPlaying ? "Pause" : "Play"}
        >
          <span class="vfd-glyph">{isPlaying ? "❚❚" : "▶"}</span>
          <span class="vfd-phosphor-bar" class:lit={isPlaying}></span>
        </button>

        <span class="vfd-seam"></span>

        <!-- AMBER STOP -->
        <button
          type="button"
          class="vfd-key-mini vfd-amber-btn"
          class:lit={!isPlaying && hasActiveSession}
          onclick={() => onClickTransport("media_stop", "stop")}
          disabled={!hasControllableSession}
          aria-label="Stop"
        >
          <span class="vfd-glyph">■</span>
          <span class="vfd-phosphor-bar" class:lit={!isPlaying && hasActiveSession}></span>
        </button>

        <span class="vfd-seam"></span>

        <button
          type="button"
          class="vfd-key-mini vfd-sec"
          onclick={() => onClickTransport("media_next", "next")}
          disabled={!hasControllableSession}
          aria-label="Next Track"
        >
          <span class="vfd-glyph">▶|</span>
        </button>
      </div>
    </div>
  </div>

  <!-- SLIDE-UP EXPANDED PROFESSIONAL HI-FI AUDIO CARD ON HOVER -->
  {#if isHovered || isSearchFocused}
    <div
      class="media-expanded-card"
      data-dock-edge={String(settingsState.position || "Bottom")}
      style={cardPositionStyle}
      role="region"
      aria-label="The Player! Audio Controls"
    >
    <!-- TOP ROW: 2X BIGGER ROTATING GROOVED VINYL DISC & METADATA -->
    <div class="expanded-top-row">
      <!-- 2X BIGGER (116px) ROTATING VINYL RECORD -->
      <button
        type="button"
        class="vinyl-turntable-container"
        onclick={onClickThumbnail}
        aria-label="Bring The Player! to front"
      >
        <div class="vinyl-platter" class:spinning={isPlaying}>
          <div class="vinyl-groove g1"></div>
          <div class="vinyl-groove g2"></div>
          <div class="vinyl-groove g3"></div>
          <div class="vinyl-groove g4"></div>
          {#if thumbnailSrc}
            <img class="vinyl-label-art" src={thumbnailSrc} alt="" />
          {:else}
            <div class="vinyl-label-art default">
              <Icon iconName="TbMusic" />
            </div>
          {/if}
          <div class="vinyl-spindle"></div>
        </div>
      </button>

      <div class="expanded-track-meta">
        <div class="expanded-title-line" {@attach registerTitleTicker}>
          <span class="expanded-title media-session-ticker-content">{displayTitle}</span>
        </div>
        {#if displaySubtitle}
          <div class="expanded-subtitle">{displaySubtitle}</div>
        {/if}
        {#if isThePlayerActive && thePlayer?.camelotKey}
          <div class="expanded-tags-row">
            <span class="hifi-key-tag">KEY {thePlayer.camelotKey}</span>
            {#if thePlayer.bpm}
              <span class="hifi-bpm-tag">{Math.round(thePlayer.bpm)} BPM</span>
            {/if}
          </div>
        {/if}
      </div>
    </div>

    <!-- HORIZONTAL HAWKEYE VFD LEVEL METER (REUSED 1:1 FROM THE PLAYER) -->
    <div class="hawkeye-vfd-meter" aria-hidden="true">
      <div class="hawkeye-channel-row">
        <span class="hawkeye-ch-label">L</span>
        <div class="hawkeye-track-rail">
          <!-- RMS BAR (THICK) -->
          <div
            class="hawkeye-bar hawkeye-rms-bar"
            style="width: {lRmsPct * 100}%;"
          ></div>
          <!-- PEAK BAR (THIN) -->
          <div
            class="hawkeye-bar hawkeye-peak-bar"
            style="width: {lPeakPct * 100}%;"
          ></div>
          <!-- PEAK HOLD CAP -->
          <div
            class="hawkeye-peak-cap"
            class:zone-aqua={lHoldPct < 0.8}
            class:zone-amber={lHoldPct >= 0.8 && lHoldPct < 0.9}
            class:zone-red={lHoldPct >= 0.9}
            style="left: calc({lHoldPct * 100}% - 1.5px);"
          ></div>
          <!-- VFD SCANLINE OVERLAY -->
          <div class="hawkeye-scanlines"></div>
        </div>
      </div>

      <div class="hawkeye-channel-row">
        <span class="hawkeye-ch-label">R</span>
        <div class="hawkeye-track-rail">
          <!-- RMS BAR (THICK) -->
          <div
            class="hawkeye-bar hawkeye-rms-bar"
            style="width: {rRmsPct * 100}%;"
          ></div>
          <!-- PEAK BAR (THIN) -->
          <div
            class="hawkeye-bar hawkeye-peak-bar"
            style="width: {rPeakPct * 100}%;"
          ></div>
          <!-- PEAK HOLD CAP -->
          <div
            class="hawkeye-peak-cap"
            class:zone-aqua={rHoldPct < 0.8}
            class:zone-amber={rHoldPct >= 0.8 && rHoldPct < 0.9}
            class:zone-red={rHoldPct >= 0.9}
            style="left: calc({rHoldPct * 100}% - 1.5px);"
          ></div>
          <!-- VFD SCANLINE OVERLAY -->
          <div class="hawkeye-scanlines"></div>
        </div>
      </div>

      <!-- DB SCALE LABELS (-42 .. +3) -->
      <div class="hawkeye-scale-labels">
        <span>-42</span>
        <span>-30</span>
        <span>-18</span>
        <span>-12</span>
        <span>-6</span>
        <span>0</span>
        <span class="rail-red">+3</span>
      </div>
    </div>

    <!-- SCRUB & TIME PROGRESS BAR -->
    <div class="expanded-scrub-row">
      <span class="time-label">{formatTime(currentPositionSec)}</span>
      <div
        class="scrub-bar-track"
        onclick={onSeekClick}
        onkeydown={onScrubKeyDown}
        role="slider"
        tabindex="0"
        aria-label="Playback scrub slider"
        aria-valuenow={currentPositionSec}
        aria-valuemin="0"
        aria-valuemax={currentDurationSec}
      >
        <div class="scrub-bar-fill" style="width: {progressPercent}%"></div>
        <div class="scrub-bar-thumb" style="left: {progressPercent}%"></div>
      </div>
      <span class="time-label">{formatTime(currentDurationSec)}</span>
    </div>

    <!-- HARDWARE VFD TRANSPORT BEZEL: ONLY PLAY & STOP ARE AMBER 1:1! -->
    <div class="expanded-vfd-transport-bezel">
      <!-- SECONDARY PREV BUTTON (DARK SLATE #171B28) -->
      <button
        type="button"
        class="vfd-sec-btn"
        onclick={() => onClickTransport("media_prev", "prev")}
        aria-label="Previous Track"
      >
        <span class="vfd-glyph">|◀</span>
        <span class="vfd-text">PREV</span>
      </button>

      <!-- CENTER AMBER VFD BEZEL (PLAY & STOP 1:1 FROM THE PLAYER) -->
      <div class="vfd-amber-center-bezel">
        <!-- HARDWARE VFD PLAY / PAUSE (AMBER ACRYLIC) -->
        <button
          type="button"
          class="vfd-amber-btn vfd-play-key"
          class:lit={isPlaying}
          onclick={() => onClickTransport("media_toggle_play_pause", "playpause")}
          aria-label={isPlaying ? "Pause Playback" : "Start Playback"}
        >
          <div class="vfd-inner-bevel"></div>
          <div class="vfd-amber-content">
            <span class="vfd-amber-glyph">{isPlaying ? "❚❚" : "▶"}</span>
            <span class="vfd-amber-label">{isPlaying ? "PAUSE" : "PLAY"}</span>
          </div>
          <div class="vfd-amber-phosphor-bar" class:lit={isPlaying}></div>
          <div class="vfd-acrylic-overlay"></div>
        </button>

        <!-- 2px PHYSICAL DARK ANODIZED SEAM -->
        <div class="vfd-anodized-seam"></div>

        <!-- HARDWARE VFD STOP (AMBER ACRYLIC) -->
        <button
          type="button"
          class="vfd-amber-btn vfd-stop-key"
          class:lit={!isPlaying && hasActiveSession}
          onclick={() => onClickTransport("media_stop", "stop")}
          aria-label="Stop Playback"
        >
          <div class="vfd-inner-bevel"></div>
          <div class="vfd-amber-content">
            <span class="vfd-amber-glyph stop-sq">■</span>
            <span class="vfd-amber-label">STOP</span>
          </div>
          <div class="vfd-amber-phosphor-bar" class:lit={!isPlaying && hasActiveSession}></div>
          <div class="vfd-acrylic-overlay"></div>
        </button>
      </div>

      <!-- SECONDARY NEXT BUTTON (DARK SLATE #171B28) -->
      <button
        type="button"
        class="vfd-sec-btn"
        onclick={() => onClickTransport("media_next", "next")}
        aria-label="Next Track"
      >
        <span class="vfd-glyph">▶|</span>
        <span class="vfd-text">NEXT</span>
      </button>

      <!-- STUDIO MODE SWITCHERS (COLLECTOR, SHOWCASE, STAGE, HISTORY, FX) -->
      <div class="studio-views-bezel">
        <button
          type="button"
          class="studio-btn"
          class:active={thePlayer?.studioMode === "Collector"}
          onclick={() => sendPlayerCommand("collector")}
          title="Open Library in The Player!"
        >
          LIBRARY
        </button>
        <button
          type="button"
          class="studio-btn"
          class:active={thePlayer?.studioMode === "Showcase" || thePlayer?.studioMode === "Stage"}
          onclick={() => sendPlayerCommand("stage")}
          title="Open Visualizer Stage"
        >
          STAGE
        </button>
        <button
          type="button"
          class="studio-btn"
          class:active={thePlayer?.studioMode === "History"}
          onclick={() => sendPlayerCommand("history")}
          title="Open Listening History"
        >
          HISTORY
        </button>
        <button
          type="button"
          class="studio-btn"
          class:active={thePlayer?.studioMode === "Performance"}
          onclick={() => sendPlayerCommand("performance")}
          title="Open Performance Deck & FX Rack"
        >
          FX
        </button>
      </div>
    </div>

    <!-- QUICK SEARCH IN LIVE SYNC WITH THE PLAYER! INSTANCE -->
    <div class="expanded-search-container">
      <div class="hifi-search-box">
        <span class="search-icon">🔍</span>
        <input
          type="text"
          class="hifi-search-input"
          placeholder="Search library in The Player!..."
          bind:value={searchQuery}
          oninput={onSearchInput}
          onkeydown={onSearchKeyDown}
          onfocus={async () => {
            isSearchFocused = true;
            isHovered = true;
            await acquireDockFocus();
          }}
          onblur={async () => {
            isSearchFocused = false;
            await releaseDockFocus();
          }}
        />
        {#if searchQuery}
          <button type="button" class="search-clear-btn" onclick={onClearSearch} aria-label="Clear search">
            ✕
          </button>
        {/if}
      </div>
    </div>
  </div>
  {/if}
</div>

<style>
  :global(.weg-item.media-session-container) {
    width: 185px !important;
    flex-shrink: 0 !important;
    overflow: visible !important;
  }

  :global(.vertical .weg-item.media-session-container) {
    height: 185px !important;
    flex-shrink: 0 !important;
    overflow: visible !important;
  }

  .media-session-container {
    position: relative;
    flex-shrink: 0;
    width: 185px;
    background: rgba(14, 16, 23, 0.92);
    border: 1px solid #242e3e;
    backdrop-filter: blur(16px);
    box-shadow:
      inset 0 1px 0 rgba(255, 255, 255, 0.08),
      0 4px 16px rgba(0, 0, 0, 0.35);
    border-radius: var(--item-border-radius, 10px);
    transition: border-color 200ms ease, box-shadow 200ms ease;
  }

  .media-session-container.media-active {
    border-color: #38bdf8;
  }

  .media-session-container.media-playing {
    border-color: #38bdf8;
    box-shadow:
      inset 0 1px 0 rgba(255, 255, 255, 0.12),
      0 0 14px rgba(56, 189, 248, 0.2);
  }

  .media-session {
    display: flex;
    position: relative;
    width: 100%;
    height: 100%;
    overflow: hidden;
    border-radius: var(--item-border-radius, 10px);

    :global(.vertical) & {
      flex-direction: column;
    }
  }

  .media-session-blurred-thumbnail-container {
    position: absolute;
    overflow: hidden;
    inset: 0;
    opacity: 0.25;
    pointer-events: none;
    border-radius: var(--item-border-radius, 10px);

    .media-session-blurred-thumbnail {
      width: 100%;
      height: 100%;
      object-fit: cover;
      filter: blur(14px) saturate(140%);
    }
  }

  .media-session-thumbnail-container {
    position: relative;
    width: var(--config-item-size);
    height: var(--config-item-size);
    flex-shrink: 0;
    margin-right: 4px;
    border: 0;
    padding: 0;
    background: transparent;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    justify-content: center;

    .media-session-thumbnail {
      width: 100%;
      height: 100%;
      object-fit: cover;
      background: #0e1017;
      border-radius: 6px;
    }

    .media-session-default-art {
      width: 100%;
      height: 100%;
      box-sizing: border-box;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      border-radius: 6px;
      background: rgba(255, 255, 255, 0.05);
      color: #94a3b8;
      font-size: 16px;
    }

    .media-session-app-badge {
      position: absolute;
      right: -2px;
      bottom: -2px;
      width: 14px;
      height: 14px;
      border-radius: 4px;
      background: rgba(14, 16, 23, 0.9);
      border: 1px solid rgba(255, 255, 255, 0.15);
      display: inline-flex;
      align-items: center;
      justify-content: center;
      z-index: 2;
      box-shadow: 0 1px 3px rgba(0, 0, 0, 0.6);
      pointer-events: none;

      :global(.media-session-app-icon) {
        width: 10px;
        height: 10px;
        object-fit: contain;
      }
    }
  }

  .media-session-info {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    position: relative;
    overflow: hidden;
    padding: 2px 6px;
    min-width: 0;
    gap: 2px;

    .media-session-header-row {
      display: flex;
      align-items: center;
      justify-content: flex-start;
      width: 100%;
      max-width: 100%;
      min-width: 0;
    }

    .media-session-ticker-viewport {
      flex: 1;
      min-width: 0;
      max-width: 100%;
      overflow: hidden;
      display: flex;
      align-items: center;
      justify-content: flex-start;
    }

    .media-session-ticker-content {
      display: inline-block;
      white-space: nowrap;
      width: max-content;
      will-change: transform;
    }

    .media-session-title {
      letter-spacing: 0.2px;
      line-height: 1.2em;
      font-size: 0.73rem;
      font-weight: 600;
      color: #f8fafc;
      text-shadow: 0 1px 3px rgba(0, 0, 0, 0.75);

      &.media-session-title-default {
        opacity: 0.75;
        font-weight: 500;
        color: var(--foreground-muted, #94a3b8);
      }

      :global(.vertical) & {
        display: none;
      }
    }
  }

  /* COMPACT TRANSPORT BEZEL: ONLY PLAY & STOP ARE AMBER! */
  .media-session-vfd-bezel {
    display: inline-flex;
    align-items: center;
    background: #05070b;
    border: 1px solid #242e3e;
    border-radius: 3px;
    padding: 1px;
    box-shadow: inset 0 1px 2px rgba(0, 0, 0, 0.8);

    .vfd-seam {
      width: 1px;
      height: 12px;
      background: #020305;
      margin: 0 1px;
    }

    .vfd-key-mini {
      position: relative;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      border: 1px solid transparent;
      padding: 1px 6px;
      height: 16px;
      cursor: pointer;
      font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
      font-weight: 700;
      font-size: 9px;
      transition: all 120ms ease;

      .vfd-glyph {
        line-height: 1;
      }

      &.vfd-sec {
        background: #171b28;
        color: #e2e8f0;

        &:hover:not(:disabled) {
          background: #1e2436;
          color: #ffffff;
        }

        &:disabled {
          opacity: 0.35;
          cursor: default;
        }
      }

      &.vfd-amber-btn {
        background: #0c0905;
        border-color: #3b2914;
        color: #8a6229;

        &:hover:not(:disabled) {
          background: rgba(245, 158, 11, 0.15);
          color: #fde68a;
          border-color: #fbbf24;
        }

        &.lit {
          color: #fde68a;
          text-shadow: 0 0 8px rgba(255, 182, 39, 0.8);
        }

        .vfd-phosphor-bar {
          position: absolute;
          bottom: 0px;
          left: 2px;
          right: 2px;
          height: 1.5px;
          background: #ffb627;
          opacity: 0;

          &.lit {
            opacity: 1;
            box-shadow: 0 0 6px #ffb627;
          }
        }
      }
    }
  }

  /* SLIDE-UP EXPANDED PROFESSIONAL HI-FI CARD */
  .media-expanded-card {
    position: fixed;
    width: 410px;
    z-index: 1000;
    border-radius: 12px;
    padding: 14px 16px;
    backdrop-filter: blur(32px) saturate(180%);
    background: linear-gradient(180deg, #0e1017 0%, #05070b 100%);
    border: 1px solid #242e3e;
    box-shadow:
      0 20px 50px rgba(0, 0, 0, 0.85),
      inset 0 1px 0 rgba(255, 255, 255, 0.1);
    display: flex;
    flex-direction: column;
    gap: 12px;
    cursor: default;
    animation: media-slide-up 240ms cubic-bezier(0.16, 1, 0.3, 1) forwards;

    &::after {
      content: "";
      position: absolute;
      left: 0;
      right: 0;
      height: 14px;
      bottom: -12px;
      background: transparent;
      pointer-events: auto;
    }

    &[data-dock-edge="Top"]::after {
      bottom: auto;
      top: -12px;
    }
  }

  @keyframes media-slide-up {
    from {
      opacity: 0;
      transform: translateY(14px) scale(0.97);
    }
    to {
      opacity: 1;
      transform: translateY(0) scale(1);
    }
  }

  .expanded-top-row {
    display: flex;
    align-items: center;
    gap: 16px;
    width: 100%;
  }

  /* 2X BIGGER ROTATING VINYL TURNTABLE (116px) */
  .vinyl-turntable-container {
    position: relative;
    width: 116px;
    height: 116px;
    flex-shrink: 0;
    cursor: pointer;
    background: transparent;
    border: 0;
    padding: 0;

    .vinyl-platter {
      width: 100%;
      height: 100%;
      border-radius: 50%;
      background: radial-gradient(circle, #22252e 0%, #11141c 65%, #05070b 100%);
      border: 1px solid #282f40;
      box-shadow: 0 6px 18px rgba(0, 0, 0, 0.7);
      position: relative;
      display: flex;
      align-items: center;
      justify-content: center;

      &.spinning {
        animation: spin-vinyl 8s linear infinite;
      }

      .vinyl-groove {
        position: absolute;
        border-radius: 50%;
        border: 1px solid rgba(255, 255, 255, 0.06);
        pointer-events: none;

        &.g1 { width: 100px; height: 100px; }
        &.g2 { width: 84px; height: 84px; }
        &.g3 { width: 68px; height: 68px; }
        &.g4 { width: 54px; height: 54px; }
      }

      .vinyl-label-art {
        width: 46px;
        height: 46px;
        border-radius: 50%;
        object-fit: cover;
        z-index: 1;
        border: 1.5px solid rgba(255, 255, 255, 0.25);

        &.default {
          background: #171b28;
          color: #94a3b8;
          display: flex;
          align-items: center;
          justify-content: center;
          font-size: 18px;
        }
      }

      .vinyl-spindle {
        position: absolute;
        width: 6px;
        height: 6px;
        border-radius: 50%;
        background: #94a3b8;
        border: 1px solid #05070b;
        z-index: 2;
      }
    }
  }

  @keyframes spin-vinyl {
    from { transform: rotate(0deg); }
    to { transform: rotate(360deg); }
  }

  .expanded-track-meta {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;

    .expanded-title-line {
      width: 100%;
      overflow: hidden;
    }

    .expanded-title {
      font-size: 1.05rem;
      font-weight: 700;
      color: #f8fafc;
      text-shadow: 0 1px 4px rgba(0, 0, 0, 0.9);
      letter-spacing: 0.1px;
    }

    .expanded-subtitle {
      font-size: 0.82rem;
      color: #94a3b8;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }

    .expanded-tags-row {
      display: flex;
      align-items: center;
      gap: 6px;
      margin-top: 4px;

      .hifi-key-tag {
        font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
        font-size: 9px;
        font-weight: 700;
        letter-spacing: 0.06em;
        padding: 2px 6px;
        border-radius: 3px;
        background: #152236;
        border: 1px solid #1e4b4e;
        color: #5eead4;
      }

      .hifi-bpm-tag {
        font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
        font-size: 9px;
        font-weight: 700;
        padding: 2px 6px;
        border-radius: 3px;
        background: #171b28;
        border: 1px solid #282f42;
        color: #e2e8f0;
      }
    }
  }

  /* HORIZONTAL HAWKEYE VFD LEVEL METER (1:1 FROM THE PLAYER) */
  .hawkeye-vfd-meter {
    background: #05080f;
    border: 1px solid #1e2638;
    border-radius: 4px;
    padding: 6px 10px;
    display: flex;
    flex-direction: column;
    gap: 5px;
    box-shadow: inset 0 2px 5px rgba(0, 0, 0, 0.9);

    .hawkeye-channel-row {
      display: flex;
      align-items: center;
      gap: 8px;

      .hawkeye-ch-label {
        font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
        font-size: 9px;
        font-weight: 700;
        color: #94a3b8;
        width: 10px;
      }

      .hawkeye-track-rail {
        flex: 1;
        height: 10px;
        background: #020408;
        border-radius: 1px;
        position: relative;
        overflow: hidden;

        /* RESTING UNLIT BASELINE GRADIENT (-42dB to +3dB) */
        background: linear-gradient(
          90deg,
          #073e44 0%,
          #073e44 80%,
          #5c4106 80%,
          #5c4106 90%,
          #4a070a 90%,
          #4a070a 100%
        );

        .hawkeye-bar {
          position: absolute;
          left: 0;
          height: 100%;
          border-radius: 1px;
          background: linear-gradient(
            90deg,
            #16f4dc 0%,
            #16f4dc 80%,
            #ffb81c 80%,
            #ffb81c 90%,
            #ff2838 90%,
            #ff2838 100%
          );
        }

        .hawkeye-rms-bar {
          top: 0;
          height: 6px;
          opacity: 0.85;
          box-shadow: 0 0 6px rgba(22, 244, 220, 0.5);
        }

        .hawkeye-peak-bar {
          top: 7px;
          height: 3px;
          opacity: 0.95;
        }

        .hawkeye-peak-cap {
          position: absolute;
          top: 0;
          bottom: 0;
          width: 2px;
          z-index: 2;

          &.zone-aqua {
            background: #b8fff8;
            box-shadow: 0 0 6px #16f4dc;
          }
          &.zone-amber {
            background: #ffe494;
            box-shadow: 0 0 6px #ffb81c;
          }
          &.zone-red {
            background: #ff9ca4;
            box-shadow: 0 0 8px #ff2838;
          }
        }

        .hawkeye-scanlines {
          position: absolute;
          inset: 0;
          background: repeating-linear-gradient(
            90deg,
            transparent 0px,
            transparent 3px,
            #05080f 3px,
            #05080f 4px
          );
          pointer-events: none;
          z-index: 3;
        }
      }
    }

    .hawkeye-scale-labels {
      display: flex;
      justify-content: space-between;
      padding-left: 18px;
      font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
      font-size: 8px;
      font-weight: 600;
      color: #94a3b8;

      .rail-red {
        color: #ff2838;
        font-weight: 700;
      }
    }
  }

  /* TIME & SCRUB BAR */
  .expanded-scrub-row {
    display: flex;
    align-items: center;
    gap: 8px;

    .time-label {
      font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
      font-size: 9.5px;
      font-weight: 600;
      color: #94a3b8;
      width: 28px;
    }

    .scrub-bar-track {
      flex: 1;
      height: 6px;
      background: #171b28;
      border: 1px solid #242e3e;
      border-radius: 3px;
      position: relative;
      cursor: pointer;

      .scrub-bar-fill {
        height: 100%;
        background: #38bdf8;
        border-radius: 2px;
        box-shadow: 0 0 6px rgba(56, 189, 248, 0.6);
      }

      .scrub-bar-thumb {
        position: absolute;
        top: 50%;
        width: 10px;
        height: 10px;
        border-radius: 50%;
        background: #e2e8f0;
        border: 1px solid #38bdf8;
        box-shadow: 0 0 6px #38bdf8;
        transform: translate(-50%, -50%);
        pointer-events: none;
      }
    }
  }

  /* FULL-SIZE VFD TRANSPORT: ONLY PLAY & STOP ARE AMBER 1:1! */
  .expanded-vfd-transport-bezel {
    display: flex;
    align-items: center;
    background: #05070b;
    border: 1px solid #242e3e;
    border-radius: 4px;
    padding: 3px;
    box-shadow: inset 0 2px 4px rgba(0, 0, 0, 0.9);
    gap: 3px;

    /* SECONDARY KEYS (DARK SLATE #171B28) */
    .vfd-sec-btn {
      height: 34px;
      padding: 0 10px;
      background: #171b28;
      border: 1px solid #242e3e;
      border-radius: 3px;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      gap: 5px;
      cursor: pointer;
      font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
      font-weight: 700;
      font-size: 10px;
      color: #e2e8f0;
      transition: all 120ms ease;

      &:hover {
        background: #1e2436;
        color: #ffffff;
        border-color: #38bdf8;
      }

      &:active {
        transform: translateY(0.5px);
      }
    }

    /* CENTER AMBER HARDWARE VFD BEZEL (PLAY & STOP) */
    .vfd-amber-center-bezel {
      display: inline-flex;
      align-items: center;
      background: #05070b;
      border: 1px solid #242e3e;
      padding: 2px;

      .vfd-anodized-seam {
        width: 2px;
        height: 34px;
        background: #020305;
      }

      .vfd-amber-btn {
        position: relative;
        height: 34px;
        background: #0c0905;
        border: 1px solid #3b2914;
        cursor: pointer;
        padding: 0 14px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        overflow: hidden;
        transition: all 120ms ease;

        &.vfd-play-key {
          width: 90px;
        }

        &.vfd-stop-key {
          width: 80px;
        }

        .vfd-inner-bevel {
          position: absolute;
          top: 0;
          left: 0;
          right: 0;
          height: 3px;
          background: linear-gradient(180deg, rgba(0, 0, 0, 0.7) 0%, transparent 100%);
          pointer-events: none;
        }

        .vfd-acrylic-overlay {
          position: absolute;
          inset: 0;
          background: linear-gradient(
            180deg,
            rgba(255, 255, 255, 0.2) 0%,
            rgba(255, 255, 255, 0.05) 44%,
            transparent 48%
          );
          pointer-events: none;
        }

        .vfd-amber-content {
          display: inline-flex;
          align-items: center;
          gap: 6px;
          z-index: 1;

          .vfd-amber-glyph {
            font-size: 10px;
            color: #8a6229;
            transition: color 120ms ease;

            &.stop-sq {
              font-size: 9px;
            }
          }

          .vfd-amber-label {
            font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
            font-size: 11px;
            font-weight: 700;
            letter-spacing: 0.08em;
            color: #8a6229;
            transition: color 120ms ease;
          }
        }

        .vfd-amber-phosphor-bar {
          position: absolute;
          bottom: 2px;
          left: 10px;
          right: 10px;
          height: 2px;
          background: #ffb627;
          opacity: 0;
          transition: opacity 120ms ease;
        }

        &:hover {
          background: rgba(245, 158, 11, 0.16);
          border-color: #fbbf24;

          .vfd-amber-glyph,
          .vfd-amber-label {
            color: #fde68a;
          }
        }

        &.lit {
          .vfd-amber-glyph,
          .vfd-amber-label {
            color: #fde68a;
            text-shadow: 0 0 10px rgba(255, 182, 39, 0.85);
          }

          .vfd-amber-phosphor-bar {
            opacity: 1;
            box-shadow: 0 0 8px #ffb627;
          }
        }
      }
    }

    /* STUDIO VIEWS (COLLECTOR, STAGE, FX) */
    .studio-views-bezel {
      display: flex;
      align-items: center;
      gap: 3px;
      margin-left: auto;

      .studio-btn {
        font-family: Bahnschrift, "Segoe UI", system-ui, sans-serif;
        font-size: 8.5px;
        font-weight: 700;
        letter-spacing: 0.06em;
        background: #152236;
        border: 1px solid #1e2638;
        color: #94a3b8;
        padding: 5px 7px;
        border-radius: 2px;
        cursor: pointer;
        transition: all 120ms ease;

        &:hover {
          color: #f8fafc;
          border-color: #38bdf8;
          background: rgba(56, 189, 248, 0.15);
        }

        &.active {
          color: #38bdf8;
          border-color: #38bdf8;
          background: rgba(56, 189, 248, 0.22);
          box-shadow: 0 0 6px rgba(56, 189, 248, 0.4);
        }
      }
    }
  }

  /* QUICK SEARCH IN LIVE SYNC WITH THE PLAYER! */
  .expanded-search-container {
    width: 100%;

    .hifi-search-box {
      display: flex;
      align-items: center;
      gap: 6px;
      background: #0b0e14;
      border: 1px solid #1e2638;
      border-radius: 4px;
      padding: 5px 8px;
      box-shadow: inset 0 1px 3px rgba(0, 0, 0, 0.8);
      transition: border-color 160ms ease, box-shadow 160ms ease;

      &:focus-within {
        border-color: #38bdf8;
        box-shadow: inset 0 1px 3px rgba(0, 0, 0, 0.8), 0 0 10px rgba(56, 189, 248, 0.25);
      }

      .search-icon {
        font-size: 11px;
        opacity: 0.7;
      }

      .hifi-search-input {
        flex: 1;
        background: transparent;
        border: none;
        outline: none;
        color: #f8fafc;
        font-size: 11px;
        font-family: "Segoe UI", system-ui, sans-serif;

        &::placeholder {
          color: rgba(148, 163, 184, 0.6);
        }
      }

      .search-clear-btn {
        background: transparent;
        border: none;
        color: #94a3b8;
        font-size: 10px;
        cursor: pointer;
        padding: 0 2px;

        &:hover {
          color: #f8fafc;
        }
      }
    }
  }
</style>
