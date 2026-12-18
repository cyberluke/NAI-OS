import { invoke, SeelenCommand, SeelenEvent, Settings, subscribe, Widget } from "@seelen-ui/lib";
import type { FolderType, NaiAccountSnapshot, User } from "@seelen-ui/lib/types";
import { locale } from "../i18n/index.ts";
import { lazyRune } from "libs/ui/svelte/utils/LazyRune.svelte.ts";

const DEFAULT_ACCOUNT_SNAPSHOT: NaiAccountSnapshot = {
  authState: "anonymous",
  user: null,
  wallet: null,
  supporter: null,
  activeComputeCount: 0,
  allocations: [],
  lastSyncedAt: null,
  lastError: null,
  baseUrl: "http://127.0.0.1:8790",
  merchant: null,
  commercialConfig: null,
};

const widget = Widget.getCurrent();

const settings = lazyRune(() => Settings.getAsync());
Settings.onChange((s) => (settings.value = s));
await settings.init();

$effect.root(() => {
  $effect(() => {
    locale.set(settings.value.language);
  });
});

const user = lazyRune(() => invoke(SeelenCommand.GetUser));
subscribe(SeelenEvent.UserChanged, user.setByPayload);
await user.init();

const naiAccount = lazyRune<NaiAccountSnapshot>(() =>
  invoke(SeelenCommand.GetNaiAccountSnapshot).catch(() => DEFAULT_ACCOUNT_SNAPSHOT)
);
subscribe(SeelenEvent.NaiAccountChanged, naiAccount.setByPayload);
await naiAccount.init();

let openCategory = $state<FolderType | null>(null);
widget.window.onFocusChanged((e) => {
  if (!e.payload) {
    openCategory = null;
  }
});

class State {
  get user(): User {
    return user.value;
  }

  get naiAccount(): NaiAccountSnapshot {
    return naiAccount.value ?? DEFAULT_ACCOUNT_SNAPSHOT;
  }

  get openCategory(): FolderType | null {
    return openCategory;
  }
  set openCategory(value: FolderType | null) {
    openCategory = value;
  }
}

export const globalState = new State();
