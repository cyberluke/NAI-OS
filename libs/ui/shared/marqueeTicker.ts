/**
 * Shared global marquee ticker phase model + compositor for Seelen / NAI OS
 * surfaces (Fancy Toolbar, Dock Media Player, Predictor, etc.).
 */

export type TickerPhase = "static" | "hold" | "travel" | "end";

export interface TickerPhaseInput {
  elapsedMs: number;
  contentWidth: number;
  viewportWidth: number;
  velocityPxPerSecond: number;
  initialHoldMs?: number;
  endHoldMs?: number;
  gapPx?: number;
}

export interface TickerPhaseResult {
  phase: TickerPhase;
  offsetPx: number;
  travelPx: number;
  cycleMs: number;
}

export const TICKER_INITIAL_HOLD_MS = 2_400;
export const TICKER_END_HOLD_MS = 1_600;
export const TICKER_GAP_PX = 48;
export const TICKER_BASE_VELOCITY = 72;

export type TickerSpeed = "slow" | "normal" | "fast";

const SPEED_FACTOR: Record<TickerSpeed, number> = {
  slow: 0.6,
  normal: 1,
  fast: 1.6,
};

export function tickerVelocity(speed: TickerSpeed): number {
  return TICKER_BASE_VELOCITY * (SPEED_FACTOR[speed] ?? 1);
}

export function computeTickerPhase(input: TickerPhaseInput): TickerPhaseResult {
  const initialHold = Math.max(0, input.initialHoldMs ?? TICKER_INITIAL_HOLD_MS);
  const endHold = Math.max(0, input.endHoldMs ?? TICKER_END_HOLD_MS);
  const content = Math.max(0, input.contentWidth);
  const viewport = Math.max(0, input.viewportWidth);
  if (content <= viewport || input.velocityPxPerSecond <= 0) {
    return { phase: "static", offsetPx: 0, travelPx: 0, cycleMs: 0 };
  }
  const travel = Math.max(0, content - viewport);
  const travelMs = (travel / input.velocityPxPerSecond) * 1000;
  const cycleMs = initialHold + travelMs + endHold;
  if (cycleMs <= 0) {
    return { phase: "static", offsetPx: 0, travelPx: travel, cycleMs: 0 };
  }
  const elapsed = Math.max(0, input.elapsedMs) % cycleMs;
  if (elapsed < initialHold) {
    return { phase: "hold", offsetPx: 0, travelPx: travel, cycleMs };
  }
  if (elapsed < initialHold + travelMs) {
    const offset = -input.velocityPxPerSecond * ((elapsed - initialHold) / 1000);
    return {
      phase: "travel",
      offsetPx: Math.max(-travel, offset),
      travelPx: travel,
      cycleMs,
    };
  }
  return { phase: "end", offsetPx: -travel, travelPx: travel, cycleMs };
}

interface Entry {
  viewport: HTMLElement;
  content: HTMLElement;
  observer: ResizeObserver;
  measureRaf: number;
  epoch: number;
  paused: boolean;
  pausedElapsed: number;
  contentWidth: number;
  viewportWidth: number;
  lastTransform: string;
}

export interface TickerHandle {
  setPaused: (paused: boolean) => void;
  unregister: () => void;
}

export class MarqueeTicker {
  private entries = new Map<number, Entry>();
  private nextId = 1;
  private epoch = typeof performance !== "undefined" ? performance.now() : 0;
  private raf = 0;
  private speed: TickerSpeed = "normal";
  private enabled = true;
  private hiddenAt: number | null = null;
  private visibilityBound = false;
  private readonly reducedMotion =
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  private readonly onVisibility = (): void => {
    const now = performance.now();
    if (document.hidden) {
      if (this.hiddenAt === null) this.hiddenAt = now;
      this.cancelLoop();
      return;
    }
    if (this.hiddenAt !== null) {
      const delta = now - this.hiddenAt;
      this.epoch += delta;
      for (const entry of this.entries.values()) entry.epoch += delta;
      this.hiddenAt = null;
    }
    this.schedule();
  };

  register(viewport: HTMLElement, content: HTMLElement): TickerHandle {
    this.bindVisibility();
    const id = this.nextId++;
    const observer = new ResizeObserver(() => this.scheduleMeasure(id));
    observer.observe(content);
    observer.observe(viewport);
    const entry: Entry = {
      viewport,
      content,
      observer,
      measureRaf: 0,
      epoch: this.epoch,
      paused: false,
      pausedElapsed: 0,
      contentWidth: 0,
      viewportWidth: 0,
      lastTransform: "",
    };
    this.entries.set(id, entry);
    this.measure(id);
    this.schedule();
    return {
      setPaused: (paused: boolean) => {
        const current = this.entries.get(id);
        if (current === undefined || paused === current.paused) return;
        const now = performance.now();
        if (paused) {
          current.pausedElapsed = Math.max(0, now - current.epoch);
          current.paused = true;
        } else {
          current.epoch = now - current.pausedElapsed;
          current.paused = false;
        }
        this.schedule();
      },
      unregister: () => this.unregister(id),
    };
  }

  setSpeed(speed: TickerSpeed): void {
    this.speed = speed;
    this.schedule();
  }

  setEnabled(enabled: boolean): void {
    if (this.enabled === enabled) return;
    this.enabled = enabled;
    if (!enabled) {
      for (const entry of this.entries.values()) {
        this.writeTransform(entry, "");
        entry.viewport.dataset.ticker = "off";
      }
      this.cancelLoop();
      return;
    }
    for (const entry of this.entries.values()) entry.epoch = this.epoch;
    this.schedule();
  }

  destroy(): void {
    for (const id of [...this.entries.keys()]) this.unregister(id);
    this.cancelLoop();
    if (this.visibilityBound) {
      document.removeEventListener("visibilitychange", this.onVisibility);
      this.visibilityBound = false;
    }
  }

  private bindVisibility(): void {
    if (this.visibilityBound || typeof document === "undefined") return;
    document.addEventListener("visibilitychange", this.onVisibility);
    this.visibilityBound = true;
  }

  private unregister(id: number): void {
    const entry = this.entries.get(id);
    if (entry === undefined) return;
    if (entry.measureRaf !== 0) {
      cancelAnimationFrame(entry.measureRaf);
      entry.measureRaf = 0;
    }
    entry.observer.disconnect();
    entry.content.style.transform = "";
    this.entries.delete(id);
    if (this.entries.size === 0) this.cancelLoop();
  }

  private scheduleMeasure(id: number): void {
    const entry = this.entries.get(id);
    if (entry === undefined || entry.measureRaf !== 0) return;
    entry.measureRaf = requestAnimationFrame(() => {
      const current = this.entries.get(id);
      if (current === undefined) return;
      current.measureRaf = 0;
      this.measure(id);
    });
  }

  private measure(id: number): void {
    const entry = this.entries.get(id);
    if (entry === undefined) return;
    entry.contentWidth = entry.content.scrollWidth;
    entry.viewportWidth = entry.viewport.clientWidth;
    this.apply(entry, performance.now());
    this.schedule();
  }

  private schedule(): void {
    if (!this.enabled || this.raf !== 0 || (typeof document !== "undefined" && document.hidden)) return;
    this.raf = requestAnimationFrame((now) => this.tick(now));
  }

  private cancelLoop(): void {
    if (this.raf !== 0) {
      cancelAnimationFrame(this.raf);
      this.raf = 0;
    }
  }

  private tick(now: number): void {
    this.raf = 0;
    if (typeof document !== "undefined" && document.hidden) return;
    let moving = false;
    for (const entry of this.entries.values()) {
      moving = this.apply(entry, now) || moving;
    }
    if (moving) this.schedule();
  }

  private apply(entry: Entry, now: number): boolean {
    if (!this.enabled) {
      this.writeTransform(entry, "");
      entry.viewport.dataset.ticker = "off";
      return false;
    }
    if (entry.contentWidth <= entry.viewportWidth || entry.contentWidth === 0) {
      this.writeTransform(entry, "");
      entry.viewport.dataset.ticker = "static";
      return false;
    }
    if (this.reducedMotion) {
      this.writeTransform(entry, "");
      entry.viewport.dataset.ticker = "reduced";
      return false;
    }
    if (entry.paused) {
      entry.viewport.dataset.ticker = "paused";
      return false;
    }
    const elapsed = Math.max(0, now - entry.epoch);
    const phase = computeTickerPhase({
      elapsedMs: elapsed,
      contentWidth: entry.contentWidth,
      viewportWidth: entry.viewportWidth,
      velocityPxPerSecond: tickerVelocity(this.speed),
    });
    const transform =
      phase.offsetPx === 0 ? "" : `translate3d(${phase.offsetPx.toFixed(2)}px, 0, 0)`;
    this.writeTransform(entry, transform);
    entry.viewport.dataset.ticker = phase.phase;
    return true;
  }

  private writeTransform(entry: Entry, transform: string): void {
    if (entry.lastTransform === transform) return;
    entry.lastTransform = transform;
    entry.content.style.transform = transform;
  }
}

export const globalTicker = new MarqueeTicker();
