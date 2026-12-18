import { invoke, SeelenCommand, SeelenEvent, Settings, subscribe, Widget } from "@seelen-ui/lib";
import type { AppNotification, NotificationsMode } from "@seelen-ui/lib/types";
import { locale } from "./i18n/index.ts";
import { lazyRune } from "libs/ui/svelte/utils/LazyRune.svelte.ts";

const settings = lazyRune(() => Settings.getAsync());
Settings.onChange((s) => (settings.value = s));
await settings.init();

$effect.root(() => {
  $effect(() => {
    locale.set(settings.value.language);
  });
});

let notifications = lazyRune(() => invoke(SeelenCommand.GetNotifications));
subscribe(SeelenEvent.Notifications, notifications.setByPayload);

let notificationsMode = lazyRune(() => invoke(SeelenCommand.GetNotificationsMode));
subscribe(SeelenEvent.NotificationsModeChanged, notificationsMode.setByPayload);

await Promise.all([notifications.init(), notificationsMode.init()]);

Widget.getCurrent().onTrigger(() => {
  void invoke(SeelenCommand.GetNotifications).then((n) => { notifications.value = n; }).catch(() => {});
  void invoke(SeelenCommand.GetNotificationsMode).then((m) => { notificationsMode.value = m; }).catch(() => {});
});

class State {
  get notifications(): AppNotification[] {
    return notifications.value;
  }

  get focusAssistMode(): NotificationsMode {
    return notificationsMode.value;
  }
}

export const globalState = new State();
