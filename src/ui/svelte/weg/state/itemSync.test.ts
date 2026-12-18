import assert from "node:assert/strict";
import { test } from "node:test";
import type { UserAppWindow } from "@seelen-ui/lib/types";
import type { AppOrFileWegItem } from "../types.ts";
import { isSameAppOrFile, syncItemWithWindows } from "./itemSync.ts";

function makeItem(overrides: Partial<AppOrFileWegItem> = {}): AppOrFileWegItem {
  return {
    id: "item-1",
    type: "AppOrFile",
    displayName: "Chrome App",
    umid: "Chrome._crx_abc",
    path: "C:\\Program Files\\Google\\Chrome\\Application\\chrome_proxy.exe",
    pinned: false,
    preventPinning: false,
    relaunch: null,
    appKey: null,
    ...overrides,
  };
}

function makeWindow(overrides: Partial<UserAppWindow> = {}): UserAppWindow {
  return {
    hwnd: 101,
    title: "My App",
    appName: "My Web App",
    umid: "Chrome._crx_abc",
    preventPinning: false,
    relaunch: {
      command: "C:\\Program Files\\Google\\Chrome\\Application\\chrome_proxy.exe",
      args: "--app-id=abc",
      workingDir: null,
      icon: null,
    },
    process: {
      pid: 1234,
      name: "chrome.exe",
      path: "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
    },
    monitor: "MON-1",
    isIconic: false,
    isZoomed: false,
    lastForegroundAt: 100,
    ...overrides,
  } as unknown as UserAppWindow;
}

test("isSameAppOrFile matches by umid when both have one, and by case-insensitive path otherwise", () => {
  assert.equal(
    isSameAppOrFile(
      { umid: "App.One", path: "C:\\a.exe", appKey: null },
      { umid: "App.One", path: "C:\\b.exe", appKey: null },
    ),
    true,
  );
  assert.equal(
    isSameAppOrFile(
      { umid: "App.One", path: "C:\\a.exe", appKey: null },
      { umid: "App.Two", path: "C:\\a.exe", appKey: null },
    ),
    false,
  );
  assert.equal(
    isSameAppOrFile(
      { umid: null, path: "C:\\Apps\\TotalCmd.exe", appKey: null },
      { umid: "Lister", path: "c:\\apps\\totalcmd.exe", appKey: null },
    ),
    true,
  );
  assert.equal(
    isSameAppOrFile(
      { umid: null, path: "", appKey: null },
      { umid: null, path: "", appKey: null },
    ),
    false,
  );
});

test("isSameAppOrFile never conflates PWAs with their hosting browser or different PWAs", () => {
  assert.equal(
    isSameAppOrFile(
      { umid: null, path: "C:\\Browser\\msedge.exe", appKey: "nai.app.chatgpt" },
      { umid: null, path: "C:\\Browser\\msedge.exe", appKey: null },
    ),
    false,
  );
  assert.equal(
    isSameAppOrFile(
      { umid: null, path: "C:\\Browser\\msedge.exe", appKey: "nai.app.chatgpt" },
      { umid: null, path: "C:\\Browser\\msedge.exe", appKey: "nai.app.claude" },
    ),
    false,
  );
  assert.equal(
    isSameAppOrFile(
      { umid: null, path: "C:\\Browser\\msedge.exe", appKey: "nai.app.chatgpt" },
      { umid: null, path: "C:\\Browser\\msedge.exe", appKey: "nai.app.chatgpt" },
    ),
    true,
  );
});

test("syncItemWithWindows refreshes stale relaunch/displayName/preventPinning on unpinned non-NAI items", () => {
  const item = makeItem({ displayName: "chrome_proxy", relaunch: null });
  const win = makeWindow();
  const updated = syncItemWithWindows(item, [win], () => false);
  assert.equal(updated?.displayName, "My Web App");
  assert.deepEqual(updated?.relaunch, win.relaunch);
});

test("syncItemWithWindows fills missing relaunch on pinned items without overwriting displayName", () => {
  const item = makeItem({ pinned: true, displayName: "Custom Shortcut", relaunch: null });
  const win = makeWindow();
  const updated = syncItemWithWindows(item, [win], () => false);
  assert.equal(updated?.displayName, "Custom Shortcut");
  assert.deepEqual(updated?.relaunch, win.relaunch);
});

test("syncItemWithWindows never touches appKey/PWA or NAI registry managed items", () => {
  const pwa = makeItem({ appKey: "nai.app.chatgpt", displayName: "ChatGPT" });
  assert.equal(syncItemWithWindows(pwa, [makeWindow()], () => false), null);

  const office = makeItem({ displayName: "NAI Office", umid: "NAI.Office" });
  assert.equal(
    syncItemWithWindows(office, [makeWindow({ umid: "NAI.Office", appName: "soffice.bin" })], () => true),
    null,
  );
});
