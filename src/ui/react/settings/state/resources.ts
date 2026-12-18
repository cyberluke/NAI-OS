import { type LazySignal, lazySignal } from "libs/ui/react/utils/LazySignal";
import { invoke, SeelenCommand, SeelenEvent, subscribe } from "@seelen-ui/lib";
import type { Resource, ResourceKind, ResourceMetadata, ResourceText } from "@seelen-ui/lib/types";
import { ResourceKind as RK } from "@seelen-ui/lib/types";
import { computed, effect, signal } from "@preact/signals";
import { getResourceText } from "@shared";
import { NAI_RESOURCES_BASE } from "../modules/shared/config/infra";
import { language } from "./mod";

function SorterByDisplayName(
  a: { metadata: { displayName: ResourceText } },
  b: { metadata: { displayName: ResourceText } },
): number {
  const aDisplayName = getResourceText(a.metadata.displayName, language.value);
  const bDisplayName = getResourceText(b.metadata.displayName, language.value);

  return aDisplayName.localeCompare(bDisplayName, language.value);
}

/// Resource catalogs load lazily and independently; a single failing/pending
/// catalog must not crash the whole settings app. `LazySignal.value` THROWS
/// until the signal is marked initialized, so EVERY catalog is seeded
/// SYNCHRONOUSLY with an empty placeholder at load time — a module that reads
/// `_widgets.value`/`plugins.value` during boot (before any fetch resolves)
/// reads `[]` instead of throwing. Crucially `seedDefault()` (unlike assigning
/// `.value` directly) does NOT suppress `init()`'s fetch result: the real
/// payload overwrites the placeholder when it lands.
function guardInit<T>(sig: LazySignal<T[]>): void {
  sig.seedDefault([] as never);
  void sig.init().catch(() => {
    // keep the empty default on failure
  });
}

const _widgets = lazySignal(() => invoke(SeelenCommand.StateGetWidgets));
subscribe(SeelenEvent.StateWidgetsChanged, _widgets.setByPayload);
guardInit(_widgets);

const _plugins = lazySignal(() => invoke(SeelenCommand.StateGetPlugins));
subscribe(SeelenEvent.StatePluginsChanged, _plugins.setByPayload);
guardInit(_plugins);

const _themes = lazySignal(() => invoke(SeelenCommand.StateGetThemes));
subscribe(SeelenEvent.StateThemesChanged, _themes.setByPayload);
guardInit(_themes);

const _iconPacks = lazySignal(() => invoke(SeelenCommand.StateGetIconPacks));
subscribe(SeelenEvent.StateIconPacksChanged, _iconPacks.setByPayload);
guardInit(_iconPacks);

const _wallpapers = lazySignal(() => invoke(SeelenCommand.StateGetWallpapers));
subscribe(SeelenEvent.StateWallpapersChanged, _wallpapers.setByPayload);
guardInit(_wallpapers);

const emptySort = <T extends { metadata: { displayName: ResourceText } }>(arr: T[]): T[] =>
  arr.toSorted(SorterByDisplayName as (a: T, b: T) => number);

export const widgets = computed(() => emptySort(_widgets.value));
export const plugins = computed(() => emptySort(_plugins.value));
export const themes = computed(() => emptySort(_themes.value));
export const iconPacks = computed(() => emptySort(_iconPacks.value));
export const wallpapers = computed(() => emptySort(_wallpapers.value));

// check for updates
export type ResourceWithKind = { id: string; metadata: ResourceMetadata; kind: ResourceKind };
export const resourcesWithUpdate = signal<ResourceWithKind[]>([]);

let _checkController: AbortController | null = null;

effect(() => {
  const allResources: ResourceWithKind[] = [
    ...widgets.value.map((r) => ({ id: r.id, metadata: r.metadata, kind: RK.Widget })),
    ...themes.value.map((r) => ({ id: r.id, metadata: r.metadata, kind: RK.Theme })),
    ...plugins.value.map((r) => ({ id: r.id, metadata: r.metadata, kind: RK.Plugin })),
    ...iconPacks.value.map((r) => ({ id: r.id, metadata: r.metadata, kind: RK.IconPack })),
    ...wallpapers.value.map((r) => ({ id: r.id, metadata: r.metadata, kind: RK.Wallpaper })),
  ].filter((r) => !r.id.startsWith("@"));

  _checkController?.abort();
  _checkController = new AbortController();
  const abortSignal = _checkController.signal;

  Promise.allSettled(
    allResources.map(async (resource) => {
      const res = await fetch(`${NAI_RESOURCES_BASE}/resource/${resource.id}.json`, {
        signal: abortSignal,
      });
      if (!res.ok) return null;
      const remote: Resource = await res.json();
      if (new Date(remote.updatedAt) > new Date(resource.metadata.writtenAt)) {
        return resource;
      }
      return null;
    }),
  ).then((results) => {
    if (abortSignal.aborted) return;
    resourcesWithUpdate.value = results
      .filter(
        (r): r is PromiseFulfilledResult<ResourceWithKind> => r.status === "fulfilled" && r.value !== null,
      )
      .map((r) => r.value);
  });
});
