/**
 * Aeronaut Highlight-Pulse extraction & Dual-Filter Mip Bloom for NAI Golden Silk.
 *
 * Implements:
 *  1. Linear-space KinoBloom quadratic soft-knee luminance thresholding.
 *  2. Warm chromaticity / hue affinity gating + 2-pass separable low-frequency
 *     broad-structure envelope so thin neutral-white/cool logos (like the
 *     NAI OS wordmark) never bleed yellow/gold, while broad curved ribbon
 *     highlights pulse cleanly.
 *  3. Progressive mip-pyramid downsample/upsample bloom at high resolution
 *     (up to 1440px) for silky 4K gradients with zero pixel stair-stepping.
 */

const MAX_EXTRACT_DIM = 1440;
const MAX_CACHE_ENTRIES = 16;

const highlightUrlCache = new Map<string, string>();

function smoothstep(edge0: number, edge1: number, x: number): number {
  const t = Math.min(1, Math.max(0, (x - edge0) / (edge1 - edge0)));
  return t * t * (3 - 2 * t);
}

/**
 * Fast O(W*H) separable box blur on a Float32Array; two passes approximate a smooth
 * tent/Gaussian broad-luminance field without mip-grid block facets.
 */
function boxBlurSeparable(
  src: Float32Array,
  dst: Float32Array,
  tmp: Float32Array,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.max(1, radius);
  // Horizontal pass: src -> tmp
  for (let y = 0; y < height; y++) {
    const row = y * width;
    let sum = 0;
    const win = 2 * r + 1;
    for (let k = -r; k <= r; k++) {
      sum += src[row + Math.min(width - 1, Math.max(0, k))]!;
    }
    for (let x = 0; x < width; x++) {
      tmp[row + x] = sum / win;
      const addIdx = Math.min(width - 1, x + r + 1);
      const subIdx = Math.max(0, x - r);
      sum += src[row + addIdx]! - src[row + subIdx]!;
    }
  }
  // Vertical pass: tmp -> dst
  for (let x = 0; x < width; x++) {
    let sum = 0;
    const win = 2 * r + 1;
    for (let k = -r; k <= r; k++) {
      sum += tmp[Math.min(height - 1, Math.max(0, k)) * width + x]!;
    }
    for (let y = 0; y < height; y++) {
      dst[y * width + x] = sum / win;
      const addY = Math.min(height - 1, y + r + 1);
      const subY = Math.max(0, y - r);
      sum += tmp[addY * width + x]! - tmp[subY * width + x]!;
    }
  }
}

/**
 * Pure pixel-level highlight extraction using linear-space KinoBloom
 * quadratic soft-knee thresholding, warm chroma gating, and a broad-structure
 * envelope that rejects thin text/logo strokes while preserving broad curves.
 */
export function extractHighlightMapData(
  src: Uint8ClampedArray,
  width: number,
  height: number,
  warm: boolean,
): Uint8ClampedArray {
  const count = width * height;
  const linR = new Float32Array(count);
  const linG = new Float32Array(count);
  const linB = new Float32Array(count);
  const luma = new Float32Array(count);
  const warmRatio = new Float32Array(count);

  let warmPixelCount = 0;

  for (let i = 0; i < count; i++) {
    const o = i * 4;
    const sr = src[o]! / 255;
    const sg = src[o + 1]! / 255;
    const sb = src[o + 2]! / 255;
    const r = Math.pow(sr, 2.2);
    const g = Math.pow(sg, 2.2);
    const b = Math.pow(sb, 2.2);
    linR[i] = r;
    linG[i] = g;
    linB[i] = b;
    const l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    luma[i] = l;

    const maxCh = Math.max(sr, sg, sb, 1e-4);
    const wr = (sr - sb) / maxCh;
    warmRatio[i] = wr;
    if (wr > 0.08 && sr > 0.22) {
      warmPixelCount++;
    }
  }

  const hasWarmCurves = warm && warmPixelCount >= Math.max(8, count * 0.002);

  // Smooth broad-luminance field (2-pass separable tent blur, ~1.8% of image size)
  // suppresses thin letter strokes (NAI OS wordmark) while passing broad ribbons.
  const broadLuma = new Float32Array(count);
  const tmpA = new Float32Array(count);
  const tmpB = new Float32Array(count);
  const blurRadius = Math.max(2, Math.round(Math.min(width, height) * 0.018));
  boxBlurSeparable(luma, tmpA, tmpB, width, height, blurRadius);
  boxBlurSeparable(tmpA, broadLuma, tmpB, width, height, blurRadius);

  // KinoBloom quadratic soft-knee parameters in linear brightness space
  const threshold = 0.20;
  const knee = 0.18;
  const curveX = threshold - knee;
  const curveY = 2 * knee;
  const curveZ = 0.25 / Math.max(knee, 1e-5);

  const out = new Uint8ClampedArray(count * 4);
  for (let y = 0; y < height; y++) {
    const yUp = y > 0 ? y - 1 : 0;
    const yDn = y < height - 1 ? y + 1 : height - 1;
    for (let x = 0; x < width; x++) {
      const xLt = x > 0 ? x - 1 : 0;
      const xRt = x < width - 1 ? x + 1 : width - 1;
      const idx = y * width + x;

      // 5-tap spatial prefilter
      const c0 = luma[idx]!;
      const c1 = luma[y * width + xLt]!;
      const c2 = luma[y * width + xRt]!;
      const c3 = luma[yUp * width + x]!;
      const c4 = luma[yDn * width + x]!;
      const br = c0 * 0.4 + (c1 + c2 + c3 + c4) * 0.15;

      const rq = Math.min(curveY, Math.max(0, br - curveX));
      const soft = curveZ * rq * rq;
      const kneeWeight = Math.max(soft, br - threshold) / Math.max(br, 1e-4);
      if (kneeWeight <= 0.003) continue;

      const w0 = warmRatio[idx]!;
      const wAvg =
        w0 * 0.4 +
        (warmRatio[y * width + xLt]! +
          warmRatio[y * width + xRt]! +
          warmRatio[yUp * width + x]! +
          warmRatio[yDn * width + x]!) *
          0.15;

      // Broad envelope suppresses narrow logos/text; warm gate preserves gold ribbons
      const broadGate = smoothstep(0.22, 0.35, broadLuma[idx]!);
      let gate = broadGate;
      if (hasWarmCurves) {
        gate *= smoothstep(0.12, 0.30, wAvg);
      } else if (!warm) {
        const localContrast = Math.abs(c0 - (c1 + c2 + c3 + c4) * 0.25);
        gate *= 1.0 - smoothstep(0.18, 0.45, localContrast) * 0.7;
      }

      if (gate <= 0.005) continue;

      const intensity = (kneeWeight * gate) / (1 + kneeWeight * 0.45);
      const alpha = Math.min(1, Math.pow(intensity, 0.92));

      const origR = Math.pow(linR[idx]!, 1 / 2.2) * 255;
      const origG = Math.pow(linG[idx]!, 1 / 2.2) * 255;
      const origB = Math.pow(linB[idx]!, 1 / 2.2) * 255;

      const o = idx * 4;
      if (warm) {
        const peak = smoothstep(0.55, 0.95, intensity);
        const targetR = origR * 0.45 + 255 * 0.55;
        const targetG = origG * 0.45 + 218 * 0.55;
        const targetB = origB * 0.45 + 142 * 0.55;
        out[o] = Math.round(targetR * (1 - peak * 0.25) + 255 * (peak * 0.25));
        out[o + 1] = Math.round(targetG * (1 - peak * 0.25) + 240 * (peak * 0.25));
        out[o + 2] = Math.round(targetB * (1 - peak * 0.25) + 202 * (peak * 0.25));
      } else {
        out[o] = Math.round(origR * 0.4 + 232 * 0.6);
        out[o + 1] = Math.round(origG * 0.4 + 240 * 0.6);
        out[o + 2] = Math.round(origB * 0.4 + 255 * 0.6);
      }
      out[o + 3] = Math.min(255, Math.round(alpha * 255));
    }
  }

  return out;
}

function buildFallbackSheenUrl(warm: boolean): string {
  const c = document.createElement("canvas");
  c.width = 512;
  c.height = 512;
  const ctx = c.getContext("2d");
  if (!ctx) return "";
  const g = ctx.createLinearGradient(0, 512, 512, 0);
  const rgb = warm ? "255, 220, 146" : "232, 240, 255";
  g.addColorStop(0, `rgba(${rgb}, 0)`);
  g.addColorStop(0.45, `rgba(${rgb}, 0.12)`);
  g.addColorStop(0.68, `rgba(${rgb}, 0.44)`);
  g.addColorStop(0.84, `rgba(${rgb}, 0.18)`);
  g.addColorStop(1, `rgba(${rgb}, 0)`);
  ctx.fillStyle = g;
  ctx.fillRect(0, 0, 512, 512);
  return c.toDataURL("image/png");
}

function setCachedUrl(key: string, url: string): void {
  if (highlightUrlCache.size >= MAX_CACHE_ENTRIES) {
    const oldest = highlightUrlCache.keys().next().value;
    if (oldest !== undefined) highlightUrlCache.delete(oldest);
  }
  highlightUrlCache.set(key, url);
}

function makeCanvas(w: number, h: number): HTMLCanvasElement {
  const c = document.createElement("canvas");
  c.width = Math.max(2, Math.round(w));
  c.height = Math.max(2, Math.round(h));
  return c;
}

/**
 * Dual-filter progressive mip bloom: downsamples progressively through 1/2 -> 1/4 -> 1/8
 * bilinear stages and tent-upsamples smoothly back to full resolution, yielding creamy
 * optical glow with zero 4K pixel stair-stepping.
 */
function buildProgressiveMipBloom(baseCanvas: HTMLCanvasElement): HTMLCanvasElement {
  const w = baseCanvas.width;
  const h = baseCanvas.height;

  const m1 = makeCanvas(w * 0.5, h * 0.5);
  const m2 = makeCanvas(w * 0.25, h * 0.25);
  const m3 = makeCanvas(w * 0.125, h * 0.125);

  const drawSmooth = (src: HTMLCanvasElement, dst: HTMLCanvasElement) => {
    const ctx = dst.getContext("2d");
    if (!ctx) return;
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(src, 0, 0, dst.width, dst.height);
  };

  drawSmooth(baseCanvas, m1);
  drawSmooth(m1, m2);
  drawSmooth(m2, m3);

  const out = makeCanvas(w, h);
  const outCtx = out.getContext("2d");
  if (!outCtx) return baseCanvas;

  outCtx.imageSmoothingEnabled = true;
  outCtx.imageSmoothingQuality = "high";

  outCtx.globalCompositeOperation = "screen";
  outCtx.globalAlpha = 0.32;
  outCtx.drawImage(m3, 0, 0, w, h);

  outCtx.globalAlpha = 0.40;
  outCtx.drawImage(m2, 0, 0, w, h);

  outCtx.globalAlpha = 0.48;
  outCtx.drawImage(m1, 0, 0, w, h);

  outCtx.globalAlpha = 0.78;
  outCtx.drawImage(baseCanvas, 0, 0, w, h);

  return out;
}

/**
 * Build (and cache) a high-resolution, soft-knee, chroma- and broad-structure-gated
 * optical highlight map matching `imageSrc`'s exact aspect ratio.
 */
export async function buildHighlightMapUrl(
  imageSrc: string | null | undefined,
  warm: boolean,
): Promise<string> {
  const srcKey = imageSrc?.trim() ?? "";
  const cacheKey = `v3|${srcKey}|${warm ? "w" : "c"}`;
  const cached = highlightUrlCache.get(cacheKey);
  if (cached) return cached;

  if (!srcKey || typeof document === "undefined") {
    const fallback = typeof document !== "undefined" ? buildFallbackSheenUrl(warm) : "";
    if (fallback) setCachedUrl(cacheKey, fallback);
    return fallback;
  }

  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      el.crossOrigin = "anonymous";
      el.decoding = "async";
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error("highlight image load failed"));
      el.src = srcKey;
    });

    const natW = img.naturalWidth || 1280;
    const natH = img.naturalHeight || 720;
    const scale = Math.min(1, MAX_EXTRACT_DIM / Math.max(natW, natH));
    const w = Math.max(32, Math.round(natW * scale));
    const h = Math.max(32, Math.round(natH * scale));

    const readCanvas = makeCanvas(w, h);
    const readCtx = readCanvas.getContext("2d", { willReadFrequently: true });
    if (!readCtx) return buildFallbackSheenUrl(warm);

    readCtx.imageSmoothingEnabled = true;
    readCtx.imageSmoothingQuality = "high";
    readCtx.drawImage(img, 0, 0, w, h);
    const imgData = readCtx.getImageData(0, 0, w, h);
    const extracted = extractHighlightMapData(imgData.data, w, h, warm);

    const sharpCanvas = makeCanvas(w, h);
    const sharpCtx = sharpCanvas.getContext("2d");
    if (!sharpCtx) return buildFallbackSheenUrl(warm);
    sharpCtx.putImageData(new ImageData(new Uint8ClampedArray(extracted), w, h), 0, 0);

    const bloomed = buildProgressiveMipBloom(sharpCanvas);
    const dataUrl = bloomed.toDataURL("image/png");
    setCachedUrl(cacheKey, dataUrl);
    return dataUrl;
  } catch {
    const fallback = buildFallbackSheenUrl(warm);
    if (fallback) setCachedUrl(cacheKey, fallback);
    return fallback;
  }
}

/**
 * Compute restrained visual strength multiplier from config intensity [0.02..0.18].
 */
export function computeHighlightStrength(intensity: number | undefined): number {
  const clamped = Math.min(0.18, Math.max(0.02, Number.isFinite(intensity) ? (intensity as number) : 0.08));
  return ((clamped - 0.02) / 0.16) * 0.65 + 0.35;
}
