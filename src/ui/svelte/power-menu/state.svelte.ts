import { invoke, SeelenCommand, SeelenEvent, Settings, subscribe, Widget } from "@seelen-ui/lib";
import { locale } from "./i18n/index.ts";
import { lazyRune } from "libs/ui/svelte/utils/LazyRune.svelte.ts";
import { rootEffectAsync } from "libs/ui/svelte/utils/RootEffect.svelte.ts";

const settings = lazyRune(() => Settings.getAsync());
Settings.onChange((s) => (settings.value = s));
await settings.init();

$effect.root(() => {
  $effect(() => {
    locale.set(settings.value.language);
  });
});

let monitors = lazyRune(() => invoke(SeelenCommand.SystemGetMonitors));
subscribe(SeelenEvent.SystemMonitorsChanged, monitors.setByPayload);

let user = lazyRune(() => invoke(SeelenCommand.GetUser));
subscribe(SeelenEvent.UserChanged, user.setByPayload);

let hasPendingOsUpdates = $state(false);
const refreshPendingOsUpdates = async () => {
  hasPendingOsUpdates = await invoke(SeelenCommand.HasPendingOsUpdates).catch(() => false);
};

await Promise.all([user.init(), monitors.init(), refreshPendingOsUpdates()]);

// Monitor the power menu is laid out on. It is always the PRIMARY monitor, as
// before — the panel is centered inside it.
let targetMonitor = $derived.by(() => {
  return monitors.value.find((monitor) => monitor.isPrimary) ?? monitors.value[0] ?? null;
});

// The overlay window covers the target monitor EXACTLY, in PHYSICAL pixels.
//
// `SystemGetMonitors` reports physical rects (it is a `PhysicalMonitor`) and
// `SetSelfPosition` applies physical size/position. The old code positioned a
// union-of-all-monitors window; with monitors at different DPIs (here 200% and
// 225%) that rect cannot be expressed as one Tauri window, and it overflowed
// the desktop (requested 7680x2160 became 8640x2430), which also pushed the
// centered panel off its monitor.
const posSet = rootEffectAsync(() => {
  const monitor = targetMonitor;
  return monitor ? Widget.self.setPosition(monitor.rect) : Promise.resolve();
});

let isOpen = $state(false);
let openSeq = 0;

Widget.self.onHide(() => {
  openSeq++;
  isOpen = false;
});

Widget.self.onTrigger(async () => {
  const seq = ++openSeq;
  isOpen = false;
  void invoke(SeelenCommand.GetUser).then((u) => { user.value = u; }).catch(() => {});
  void refreshPendingOsUpdates();
  await posSet; // wait for the initial position to be set
  if (seq !== openSeq) return;
  await Widget.self.show();
  if (seq !== openSeq) return;
  isOpen = true;
  await Widget.self.focus();
});

export type State = typeof state;
export const state = {
  get primaryMonitor() {
    return targetMonitor;
  },
  get user() {
    return user.value;
  },
  get hasPendingOsUpdates() {
    return hasPendingOsUpdates;
  },
  get isOpen() {
    return isOpen;
  },
};
