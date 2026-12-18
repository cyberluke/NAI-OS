import assert from "node:assert/strict";
import { test } from "node:test";
import { pickNextWindowToFocus, shouldCycleWindowsOnClick } from "./windowCycle.ts";

test("shouldCycleWindowsOnClick preserves preview on bare click when preview is enabled", () => {
  assert.equal(shouldCycleWindowsOnClick(false, true, "OpenPreview"), false);
});

test("shouldCycleWindowsOnClick cycles on Ctrl+click regardless of preview or groupedClickAction", () => {
  assert.equal(shouldCycleWindowsOnClick(true, true, "OpenPreview"), true);
  assert.equal(shouldCycleWindowsOnClick(true, true, "ActivateLastUsed"), true);
  assert.equal(shouldCycleWindowsOnClick(true, false, "MinimizeRestoreGroup"), true);
});

test("shouldCycleWindowsOnClick cycles on bare click when preview is disabled and action is OpenPreview", () => {
  assert.equal(shouldCycleWindowsOnClick(false, false, "OpenPreview"), true);
  assert.equal(shouldCycleWindowsOnClick(false, false), true);
});

test("shouldCycleWindowsOnClick honors explicit non-preview groupedClickAction even when preview is disabled", () => {
  assert.equal(shouldCycleWindowsOnClick(false, false, "ActivateLastUsed"), false);
  assert.equal(shouldCycleWindowsOnClick(false, false, "MinimizeRestoreGroup"), false);
});

test("pickNextWindowToFocus returns null for empty arrays and the sole window for single-window arrays", () => {
  assert.equal(pickNextWindowToFocus([], null), null);
  assert.equal(pickNextWindowToFocus([], 1, 1), null);

  const single = [{ hwnd: 1, lastForegroundAt: 100 }];
  assert.equal(pickNextWindowToFocus(single, null), single[0]);
  assert.equal(pickNextWindowToFocus(single, 1), single[0]);
  assert.equal(pickNextWindowToFocus(single, 999, 1), single[0]);
});

test("pickNextWindowToFocus picks most recently foregrounded when app is unfocused", () => {
  const windows = [
    { hwnd: 1, lastForegroundAt: 100 },
    { hwnd: 2, lastForegroundAt: 500 },
    { hwnd: 3, lastForegroundAt: 300 },
  ];
  assert.equal(pickNextWindowToFocus(windows, 999)?.hwnd, 2);
  assert.equal(pickNextWindowToFocus(windows, null)?.hwnd, 2);
  assert.equal(pickNextWindowToFocus(windows, undefined)?.hwnd, 2);
});

test("pickNextWindowToFocus breaks equal lastForegroundAt ties in dock order", () => {
  const windows = [
    { hwnd: 1, lastForegroundAt: 0 },
    { hwnd: 2, lastForegroundAt: 0 },
    { hwnd: 3, lastForegroundAt: 0 },
  ];
  assert.equal(pickNextWindowToFocus(windows, null)?.hwnd, 1);
});

test("pickNextWindowToFocus cycles forward with wrap-around when focused", () => {
  const windows = [
    { hwnd: 1, lastForegroundAt: 100 },
    { hwnd: 2, lastForegroundAt: 500 },
    { hwnd: 3, lastForegroundAt: 300 },
  ];
  assert.equal(pickNextWindowToFocus(windows, 1)?.hwnd, 2);
  assert.equal(pickNextWindowToFocus(windows, 2)?.hwnd, 3);
  assert.equal(pickNextWindowToFocus(windows, 3)?.hwnd, 1);
});

test("pickNextWindowToFocus uses rapidLastCycledHwnd when OS focus lags, wraps around, and ignores stale windows", () => {
  const windows = [
    { hwnd: 1, lastForegroundAt: 100 },
    { hwnd: 2, lastForegroundAt: 500 },
    { hwnd: 3, lastForegroundAt: 300 },
  ];
  assert.equal(pickNextWindowToFocus(windows, 999, 1)?.hwnd, 2);
  assert.equal(pickNextWindowToFocus(windows, null, 3)?.hwnd, 1);
  assert.equal(pickNextWindowToFocus(windows, 999, 404)?.hwnd, 2);
});

test("pickNextWindowToFocus prefers rapidLastCycledHwnd over a lagging activeHwnd", () => {
  const windows = [
    { hwnd: 1, lastForegroundAt: 100 },
    { hwnd: 2, lastForegroundAt: 500 },
    { hwnd: 3, lastForegroundAt: 300 },
  ];
  assert.equal(pickNextWindowToFocus(windows, 1, 2)?.hwnd, 3);
  assert.equal(pickNextWindowToFocus(windows, 2, 3)?.hwnd, 1);
});

test("pickNextWindowToFocus falls back to activeHwnd when rapidLastCycledHwnd is stale", () => {
  const windows = [
    { hwnd: 1, lastForegroundAt: 100 },
    { hwnd: 2, lastForegroundAt: 500 },
    { hwnd: 3, lastForegroundAt: 300 },
  ];
  assert.equal(pickNextWindowToFocus(windows, 1, 404)?.hwnd, 2);
  assert.equal(pickNextWindowToFocus(windows, 3, 404)?.hwnd, 1);
});
