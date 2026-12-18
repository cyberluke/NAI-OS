import { invoke, SeelenCommand, SeelenEvent, Settings, subscribe, Widget } from "@seelen-ui/lib";
import {
  AdapterStatus,
  type Hotspot,
  type NetworkAdapter,
  RadioDeviceKind,
  type WlanBssEntry,
} from "@seelen-ui/lib/types";
import { locale } from "./i18n/index.ts";
import { lazyRune } from "libs/ui/svelte/utils/LazyRune.svelte.ts";

const CAPTIVE_PORTAL_PROBE_URL = "http://www.msftconnecttest.com/redirect";

let widget = Widget.getCurrent();

const settings = lazyRune(() => Settings.getAsync());
Settings.onChange((s) => (settings.value = s));
await settings.init();

const isDevtoolsEnabled = $derived(settings.value.devTools);

$effect.root(() => {
  $effect(() => {
    locale.set(settings.value.language);
  });
});

let wlanBssEntries = $state<WlanBssEntry[]>([]);
subscribe(SeelenEvent.NetworkWlanScanned, ({ payload }) => {
  wlanBssEntries = payload;
});

let radios = lazyRune(() => invoke(SeelenCommand.GetRadios));
subscribe(SeelenEvent.RadiosChanged, radios.setByPayload);

let hotspot = lazyRune(() => invoke(SeelenCommand.GetNetworkHotspot));
subscribe(SeelenEvent.NetworkHotspotChanged, hotspot.setByPayload);

let adapters = lazyRune(() => invoke(SeelenCommand.GetNetworkAdapters));
subscribe(SeelenEvent.NetworkAdapters, adapters.setByPayload);

let online = lazyRune(() => invoke(SeelenCommand.GetNetworkInternetConnection));
subscribe(SeelenEvent.NetworkInternetConnection, online.setByPayload);

await Promise.all([radios.init(), hotspot.init(), adapters.init(), online.init()]);

// Track actual widget visibility rather than window focus so hover-opened popups
// (which are WS_EX_NOACTIVATE) still trigger Wi-Fi scans and tear down cleanly on hide.
let isScanning = $state(await widget.window.isVisible().catch(() => false));
let selectedSsid = $state<string | null>(null);
let currentView = $state<"main" | "hotspot">("main");

widget.onTrigger(() => {
  isScanning = true;
});

widget.onHide(() => {
  isScanning = false;
  selectedSsid = null;
  currentView = "main";
});

widget.window.onFocusChanged((e) => {
  if (e.payload) {
    isScanning = true;
  }
});

$effect.root(() => {
  $effect(() => {
    const wifiEnabled = radios.value.some(
      (radio) => radio.kind === RadioDeviceKind.WiFi && radio.isEnabled,
    );

    if (isScanning && wifiEnabled) {
      invoke(SeelenCommand.WlanScan);
      const interval = setInterval(() => invoke(SeelenCommand.WlanScan), 2000);
      return () => clearInterval(interval);
    }
    return undefined;
  });
});

class State {
  get wifiRadio() {
    return radios.value.find((radio) => radio.kind === RadioDeviceKind.WiFi);
  }

  get wlanBssEntries() {
    return wlanBssEntries;
  }

  get hotspot(): Hotspot | null {
    return hotspot.value;
  }

  get ethernetAdapters(): NetworkAdapter[] {
    return adapters.value
      .filter((a) => {
        if (a.status !== AdapterStatus.up) return false;
        if (a.type === "IEEE80211" || a.type === "SOFTWARE_LOOPBACK" || a.type === "TUNNEL") {
          return false;
        }
        return a.isPhysical;
      })
      .toSorted((a, b) => Number(b.isDefault) - Number(a.isDefault));
  }

  get wifiCaptivePortal(): boolean {
    return adapters.value.some((a) => a.type === "IEEE80211" && a.captivePortal);
  }

  get online(): boolean {
    return online.value;
  }

  openCaptivePortal() {
    invoke(SeelenCommand.OpenFile, { path: CAPTIVE_PORTAL_PROBE_URL });
  }

  get view() {
    return currentView;
  }

  set view(value: "main" | "hotspot") {
    currentView = value;
  }

  get isScanning() {
    return isScanning;
  }

  set isScanning(value: boolean) {
    isScanning = value;
  }

  get selectedSsid() {
    return selectedSsid;
  }

  set selectedSsid(value: string | null) {
    selectedSsid = value;
  }

  get isDevtoolsEnabled() {
    return isDevtoolsEnabled;
  }
}

export const globalState = new State();
