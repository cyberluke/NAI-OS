import assert from "node:assert/strict";
import { test } from "node:test";
import {
  computeAspectScaleAttenuation,
  computeGaussianWeight,
  computeItemWaveTransform,
  computeOrthogonalHopOffset,
  DEFAULT_MAGNIFICATION_CONFIG,
  isPointerInsideItem,
  type DockEdge,
} from "./magnificationMath.ts";

test("computeGaussianWeight peaks at 1 on center and decays smoothly to 0 beyond tail", () => {
  const sigma = 44.8;
  assert.equal(computeGaussianWeight(0, sigma), 1);

  const neighbor1 = computeGaussianWeight(48, sigma);
  const neighbor2 = computeGaussianWeight(96, sigma);
  const distant = computeGaussianWeight(200, sigma);

  assert.ok(neighbor1 > 0.45 && neighbor1 < 0.7, `expected ~0.56, got ${neighbor1}`);
  assert.ok(neighbor2 > 0.05 && neighbor2 < 0.2, `expected ~0.10, got ${neighbor2}`);
  assert.equal(distant, 0);
});

test("computeGaussianWeight guards invalid and non-positive sigma", () => {
  assert.equal(computeGaussianWeight(10, 0), 0);
  assert.equal(computeGaussianWeight(10, -5), 0);
  assert.equal(computeGaussianWeight(Number.NaN, 40), 0);
});

test("computeItemWaveTransform lifts orthogonally away from each dock edge", () => {
  const edges: Array<{ edge: DockEdge; check: (tx: number, ty: number) => boolean }> = [
    { edge: "Bottom", check: (tx, ty) => tx === 0 && ty < 0 },
    { edge: "Top", check: (tx, ty) => tx === 0 && ty > 0 },
    { edge: "Left", check: (tx, ty) => tx > 0 && ty === 0 },
    { edge: "Right", check: (tx, ty) => tx < 0 && ty === 0 },
  ];

  for (const { edge, check } of edges) {
    const sample = computeItemWaveTransform({
      pointerMain: 200,
      item: { mainCenter: 200, mainSize: 40, crossSize: 40 },
      baseItemSize: 40,
      edge,
    });
    assert.equal(sample.weight, 1, `weight for ${edge}`);
    assert.equal(sample.scale, DEFAULT_MAGNIFICATION_CONFIG.maxScale, `scale for ${edge}`);
    assert.ok(check(sample.tx, sample.ty), `unexpected vector (${sample.tx}, ${sample.ty}) for ${edge}`);
    assert.ok(sample.z > 0, `z-index elevation for ${edge}`);
  }
});

test("computeItemWaveTransform applies zero neighbor spread by default and symmetric spread when configured", () => {
  const defaultLeft = computeItemWaveTransform({
    pointerMain: 200,
    item: { mainCenter: 152, mainSize: 40, crossSize: 40 },
    baseItemSize: 40,
    edge: "Bottom",
  });
  const defaultRight = computeItemWaveTransform({
    pointerMain: 200,
    item: { mainCenter: 248, mainSize: 40, crossSize: 40 },
    baseItemSize: 40,
    edge: "Bottom",
  });
  assert.equal(defaultLeft.tx, 0);
  assert.equal(defaultRight.tx, 0);

  const leftNeighbor = computeItemWaveTransform({
    pointerMain: 200,
    item: { mainCenter: 152, mainSize: 40, crossSize: 40 },
    baseItemSize: 40,
    edge: "Bottom",
    config: { maxSpreadPx: 3.5 },
  });
  const rightNeighbor = computeItemWaveTransform({
    pointerMain: 200,
    item: { mainCenter: 248, mainSize: 40, crossSize: 40 },
    baseItemSize: 40,
    edge: "Bottom",
    config: { maxSpreadPx: 3.5 },
  });

  assert.ok(leftNeighbor.tx < 0, "left neighbor nudges left");
  assert.ok(rightNeighbor.tx > 0, "right neighbor nudges right");
  assert.equal(leftNeighbor.tx, -rightNeighbor.tx);
  assert.equal(leftNeighbor.ty, rightNeighbor.ty);
  assert.equal(leftNeighbor.scale, rightNeighbor.scale);
});

test("computeItemWaveTransform attenuates scale on wide dock items while preserving lift", () => {
  const square = computeItemWaveTransform({
    pointerMain: 100,
    item: { mainCenter: 100, mainSize: 40, crossSize: 40 },
    baseItemSize: 40,
    edge: "Bottom",
  });
  const wide = computeItemWaveTransform({
    pointerMain: 100,
    item: { mainCenter: 100, mainSize: 160, crossSize: 40 },
    baseItemSize: 40,
    edge: "Bottom",
  });

  assert.ok(wide.scale > 1 && wide.scale < square.scale);
  assert.equal(wide.ty, square.ty);
  assert.ok(computeAspectScaleAttenuation(160, 40) < 0.35);
  assert.equal(computeAspectScaleAttenuation(40, 40), 1);
});

test("computeOrthogonalHopOffset returns inward-screen vectors for all 4 edges", () => {
  assert.deepEqual(computeOrthogonalHopOffset("Bottom", 12), { x: 0, y: -12 });
  assert.deepEqual(computeOrthogonalHopOffset("Top", 12), { x: 0, y: 12 });
  assert.deepEqual(computeOrthogonalHopOffset("Left", 12), { x: 12, y: 0 });
  assert.deepEqual(computeOrthogonalHopOffset("Right", 12), { x: -12, y: 0 });
});

test("isPointerInsideItem matches stationary item bounds along main axis", () => {
  const item = { mainCenter: 100, mainSize: 40, crossSize: 40 };
  assert.equal(isPointerInsideItem(80, item), true);
  assert.equal(isPointerInsideItem(100, item), true);
  assert.equal(isPointerInsideItem(120, item), true);
  assert.equal(isPointerInsideItem(79.9, item), false);
  assert.equal(isPointerInsideItem(120.1, item), false);
  assert.equal(isPointerInsideItem(Number.NaN, item), false);
  assert.equal(isPointerInsideItem(100, { mainCenter: 100, mainSize: 0, crossSize: 40 }), false);
});
