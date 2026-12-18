export type DockEdge = "Bottom" | "Top" | "Left" | "Right";

export interface MagnificationConfig {
  /** Peak scale multiplier applied to square dock icons directly under the pointer. */
  maxScale: number;
  /** Peak orthogonal lift in CSS px away from the dock screen edge. */
  maxLiftPx: number;
  /** Peak outward main-axis spread in CSS px for adjacent neighbors. */
  maxSpreadPx: number;
  /** Gaussian standard deviation multiplier relative to base item size. */
  sigmaFactor: number;
  /** Minimum Gaussian weight below which items snap cleanly back to rest. */
  minWeight: number;
}

export interface ItemMetric {
  /** Center coordinate along the dock's primary axis in CSS px. */
  mainCenter: number;
  /** Layout extent along the dock's primary axis in CSS px. */
  mainSize: number;
  /** Layout extent along the orthogonal axis in CSS px. */
  crossSize: number;
}

export interface ItemWaveSample {
  weight: number;
  scale: number;
  tx: number;
  ty: number;
  z: number;
}

export const DEFAULT_MAGNIFICATION_CONFIG: MagnificationConfig = {
  maxScale: 1.18,
  maxLiftPx: 4,
  maxSpreadPx: 0,
  sigmaFactor: 1.12,
  minWeight: 0.004,
};

function roundTo(value: number, decimals: number): number {
  const factor = 10 ** decimals;
  const rounded = Math.round(value * factor) / factor;
  return Object.is(rounded, -0) ? 0 : rounded;
}

/**
 * Compute Gaussian falloff `exp(-0.5 * (d / sigma)^2)`, snapping tiny tails
 * below `minWeight` to `0` so distant dock items incur zero style mutations.
 */
export function computeGaussianWeight(
  distancePx: number,
  sigmaPx: number,
  minWeight: number = DEFAULT_MAGNIFICATION_CONFIG.minWeight,
): number {
  if (!Number.isFinite(distancePx) || !Number.isFinite(sigmaPx) || sigmaPx <= 0) {
    return 0;
  }
  const normalized = Math.abs(distancePx) / sigmaPx;
  if (normalized > 4) {
    return 0;
  }
  const weight = Math.exp(-0.5 * normalized * normalized);
  return weight < minWeight ? 0 : weight;
}

/**
 * Attenuate horizontal/vertical scale growth on wide tiles (e.g. window-title
 * buttons or wide plugin widgets) so they lift gently without overlapping neighbors.
 */
export function computeAspectScaleAttenuation(mainSize: number, baseItemSize: number): number {
  if (!Number.isFinite(mainSize) || !Number.isFinite(baseItemSize) || mainSize <= 0 || baseItemSize <= 0) {
    return 1;
  }
  const squareAllowance = baseItemSize * 1.15;
  if (mainSize <= squareAllowance) {
    return 1;
  }
  return Math.max(0.2, Math.min(1, squareAllowance / mainSize));
}

/**
 * Compute GPU-composited transform components (`scale3d` + `translate3d`) for
 * a single dock item under a Gaussian pointer wave.
 */
export function computeItemWaveTransform(params: {
  pointerMain: number;
  item: ItemMetric;
  baseItemSize: number;
  edge: DockEdge;
  config?: Partial<MagnificationConfig>;
  weightOverride?: number;
}): ItemWaveSample {
  const cfg = params.config
    ? { ...DEFAULT_MAGNIFICATION_CONFIG, ...params.config }
    : DEFAULT_MAGNIFICATION_CONFIG;

  const baseSize = Number.isFinite(params.baseItemSize) && params.baseItemSize > 0
    ? params.baseItemSize
    : 40;
  const sigma = Math.max(24, baseSize * cfg.sigmaFactor);
  const delta = params.item.mainCenter - params.pointerMain;

  const weight = params.weightOverride !== undefined
    ? (Number.isFinite(params.weightOverride) && params.weightOverride >= cfg.minWeight
      ? Math.min(1, Math.max(0, params.weightOverride))
      : 0)
    : computeGaussianWeight(Math.abs(delta), sigma, cfg.minWeight);

  if (weight <= 0) {
    return { weight: 0, scale: 1, tx: 0, ty: 0, z: 0 };
  }

  const attenuation = computeAspectScaleAttenuation(params.item.mainSize, baseSize);
  const scale = roundTo(1 + (cfg.maxScale - 1) * weight * attenuation, 4);

  // Keep the dock-edge side flush when lifting (`lift` tracks half-growth on square icons).
  const proportionalLift = Math.max(cfg.maxLiftPx, baseSize * ((cfg.maxScale - 1) * 0.5));
  const lift = proportionalLift * weight;

  // Smooth C^infinity neighbor spread: 0 directly under the cursor, gentle outward nudge on ±1 neighbors.
  const normalizedDelta = Number.isFinite(delta) ? Math.max(-2.5, Math.min(2.5, delta / sigma)) : 0;
  const spread = normalizedDelta * weight * cfg.maxSpreadPx;

  let tx = 0;
  let ty = 0;
  switch (params.edge) {
    case "Bottom":
      tx = spread;
      ty = -lift;
      break;
    case "Top":
      tx = spread;
      ty = lift;
      break;
    case "Left":
      tx = lift;
      ty = spread;
      break;
    case "Right":
      tx = -lift;
      ty = spread;
      break;
  }

  return {
    weight,
    scale,
    tx: roundTo(tx, 2),
    ty: roundTo(ty, 2),
    z: weight > 0.12 ? Math.round(weight * 10) : 0,
  };
}

/**
 * Return `true` when `pointerMain` falls inside the item's stationary layout
 * bounds along the dock's primary axis.
 */
export function isPointerInsideItem(pointerMain: number, item: ItemMetric): boolean {
  if (
    !Number.isFinite(pointerMain) ||
    !Number.isFinite(item.mainCenter) ||
    !Number.isFinite(item.mainSize) ||
    item.mainSize <= 0
  ) {
    return false;
  }
  const half = item.mainSize / 2;
  return pointerMain >= item.mainCenter - half && pointerMain <= item.mainCenter + half;
}

/** Orthogonal spring-hop vector away from the dock's screen edge. */
export function computeOrthogonalHopOffset(
  edge: DockEdge,
  distancePx: number = 12,
): { x: number; y: number } {
  const d = Number.isFinite(distancePx) ? distancePx : 12;
  switch (edge) {
    case "Bottom":
      return { x: 0, y: -d };
    case "Top":
      return { x: 0, y: d };
    case "Left":
      return { x: d, y: 0 };
    case "Right":
      return { x: -d, y: 0 };
  }
}
