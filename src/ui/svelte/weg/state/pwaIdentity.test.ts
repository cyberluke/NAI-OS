import { assertEquals } from "@std/assert";
import type { UserAppWindow } from "@seelen-ui/lib/types";
import type { AppOrFileWegItem } from "../types.ts";
import {
  appIdFromUmid,
  aumidTokenMatchesAppId,
  pwaAppForUmid,
  pwaKeyOfItem,
  pwaKeyOfWindow,
  type PwaRegistryApp,
} from "./pwaIdentity.ts";

// Live BrowserOS evidence: the installed app id is 32 chars, while the window
// AUMID (2 components, no profile id) shortens the app-name component to 31
// chars, leaving a 26-char token.
const DISC_APP_ID = "amhbndggdfmijhoidhgojjkjpkocaeki";
const DISC_TOKEN = "amhbndggdfdhgojjkjpkocaeki";
const DISC = { id: "v271", name: "DiscogsApp", pwaAppId: DISC_APP_ID } satisfies PwaRegistryApp;
const APPS = [DISC];
const PWA_UMID = `NAI_Browser._crx_${DISC_TOKEN}`;

function win(partial: Partial<UserAppWindow> & { hwnd: number; title: string }): UserAppWindow {
  return {
    hwnd: partial.hwnd,
    monitor: "x" as any,
    title: partial.title,
    appName: partial.appName ?? "NAI Browser",
    isZoomed: false,
    isIconic: false,
    isFullscreen: false,
    umid: partial.umid ?? null,
    process: { id: 0, path: partial.process?.path ?? null },
    preventPinning: false,
    relaunch: null,
    rect: null,
    lastForegroundAt: 0,
    attention: "None" as any,
    isPip: false,
    tabName: "",
    logicalId: "",
    appKey: partial.appKey ?? "",
  };
}

function item(partial: Partial<AppOrFileWegItem>): AppOrFileWegItem {
  return {
    type: "AppOrFile",
    id: "item-1",
    displayName: "NAI Browser",
    umid: null,
    path: "C:\\Users\\lukes.COREI9\\AppData\\Local\\NAI Browser\\Application\\NAI_BROWSER.exe",
    pinned: false,
    preventPinning: false,
    relaunch: null,
    appKey: null,
    ...partial,
  };
}

Deno.test("appIdFromUmid: Chromium _crx_ token", () => {
  assertEquals(appIdFromUmid(PWA_UMID), DISC_TOKEN);
  assertEquals(appIdFromUmid("browseros._crx_abc.default"), "abc");
});

Deno.test("appIdFromUmid: legacy _<id> token and browser AUMIDs", () => {
  assertEquals(appIdFromUmid("browseros._abc.default"), "abc");
  assertEquals(appIdFromUmid("NAI_Browser.ZVO4LR6TVZXV2U5H3SU.profile.Default"), null);
  assertEquals(appIdFromUmid("BrowserOS"), null);
});

Deno.test("aumidTokenMatchesAppId: Windows 64-char shortened component", () => {
  assertEquals(aumidTokenMatchesAppId(DISC_TOKEN, DISC_APP_ID), true);
  assertEquals(aumidTokenMatchesAppId(DISC_TOKEN, "zzzzzzzzzzmijhoidhgojjkjpkocaeki"), false);
  assertEquals(aumidTokenMatchesAppId(DISC_APP_ID, DISC_APP_ID), true);
});

Deno.test("pwaAppForUmid: matches the registry through the shortened token", () => {
  assertEquals(pwaAppForUmid(APPS, PWA_UMID)?.id, "v271");
  assertEquals(pwaAppForUmid(APPS, "NAI_Browser.ZVO4LR6TVZXV2U5H3SU.profile.Default"), null);
});

Deno.test("pwaKeyOfWindow: backend app key wins over AUMID", () => {
  assertEquals(
    pwaKeyOfWindow(APPS, win({ hwnd: 1, title: "DiscogsApp", umid: PWA_UMID, appKey: "pwa-v271" })),
    "v271",
  );
});

Deno.test("pwaKeyOfWindow: resolves an installed PWA from the hosted window", () => {
  assertEquals(
    pwaKeyOfWindow(
      APPS,
      win({
        hwnd: 1,
        title: "DiscogsApp - AI DJ by CyberLuke",
        umid: PWA_UMID,
        process: { path: "C:\\Users\\lukes.COREI9\\AppData\\Local\\NAI Browser\\Application\\NAI_BROWSER.exe" },
      }),
    ),
    "v271",
  );
});

Deno.test("pwaKeyOfWindow: keeps its own slot when the provider registry is empty", () => {
  assertEquals(
    pwaKeyOfWindow(
      [],
      win({
        hwnd: 1,
        title: "DiscogsApp - AI DJ by CyberLuke",
        umid: PWA_UMID,
        process: { path: "C:\\Users\\lukes.COREI9\\AppData\\Local\\NAI Browser\\Application\\NAI_BROWSER.exe" },
      }),
    ),
    PWA_UMID.toLowerCase(),
  );
});

Deno.test("pwaKeyOfWindow: a normal browser tab titled like a PWA stays a browser window", () => {
  assertEquals(
    pwaKeyOfWindow(
      APPS,
      win({
        hwnd: 2,
        title: "DiscogsApp — a music database",
        umid: "NAI_Browser.ZVO4LR6TVZXV2U5H3SU.profile.Default",
        process: { path: "C:\\Users\\lukes.COREI9\\AppData\\Local\\NAI Browser\\Application\\NAI_BROWSER.exe" },
      }),
    ),
    null,
  );
});

Deno.test("pwaKeyOfWindow: title fallback only when the browser window has no AUMID", () => {
  assertEquals(
    pwaKeyOfWindow(
      APPS,
      win({
        hwnd: 3,
        title: "DiscogsApp — a music database",
        process: { path: "C:\\Users\\lukes.COREI9\\AppData\\Local\\NAI Browser\\Application\\NAI_BROWSER.exe" },
      }),
    ),
    "v271",
  );
});

Deno.test("pwaKeyOfItem: persisted app key and AUMID resolution", () => {
  assertEquals(pwaKeyOfItem(APPS, item({ appKey: DISC.id })), "v271");
  assertEquals(pwaKeyOfItem(APPS, item({ umid: PWA_UMID })), "v271");
});

Deno.test("pwaKeyOfItem: a pinned PWA shortcut keeps its own slot without the registry", () => {
  assertEquals(pwaKeyOfItem([], item({ umid: PWA_UMID, path: "DiscogsApp.lnk" })), PWA_UMID.toLowerCase());
});

Deno.test("pwaKeyOfItem: the browser shortcut is not a PWA item", () => {
  assertEquals(
    pwaKeyOfItem(APPS, item({ displayName: "NAI Navigator", umid: "NAI_Navigator.ZVOG6655264LR6TVZXV2U5H3SU", path: "C:\\Users\\lukes.COREI9\\AppData\\Local\\NAI Navigator\\Application\\NAI_NAVIGATOR.exe" })),
    null,
  );
  assertEquals(
    pwaKeyOfItem(APPS, item({ displayName: "NAI Browser", umid: "NAI_Browser.ZVOG6655264LR6TVZXV2U5H3SU" })),
    null,
  );
});
