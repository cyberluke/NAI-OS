import { invoke, SeelenCommand, SeelenEvent, subscribe } from "@seelen-ui/lib";
import type { NaiAccountSnapshot, SeelenSession } from "@seelen-ui/lib/types";
import { terminalBus, TerminalCommand, type NaiLicenseDeviceStatus } from "@nai/terminal-bus";
import { signal } from "@preact/signals";

export const DEFAULT_NAI_ACCOUNT_SNAPSHOT: NaiAccountSnapshot = {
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

export const session = signal<SeelenSession | null>(
  await invoke(SeelenCommand.GetSeelenSession).catch(() => null),
);

export const naiAccount = signal<NaiAccountSnapshot>(
  await invoke(SeelenCommand.GetNaiAccountSnapshot).catch(() => DEFAULT_NAI_ACCOUNT_SNAPSHOT),
);

export const naiDeviceStatus = signal<NaiLicenseDeviceStatus | null>(null);

export async function refreshNaiDeviceStatus(): Promise<void> {
  try {
    const status = await terminalBus.invoke(TerminalCommand.NaiLicenseDeviceStatus);
    naiDeviceStatus.value = status;
  } catch {
    naiDeviceStatus.value = {
      installed: false,
      hardwareBackedTpm: false,
      status: "unavailable",
    };
  }
}

void refreshNaiDeviceStatus();

subscribe(SeelenEvent.SeelenSessionChanged, ({ payload }) => {
  session.value = payload;
});

subscribe(SeelenEvent.NaiAccountChanged, ({ payload }) => {
  naiAccount.value = payload;
});
