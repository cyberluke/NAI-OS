import { app, path } from "@tauri-apps/api";

export const EnvConfig = {
  version: await app.getVersion(),
};

/**
 * NAI OS market / resources backend. All resource discovery, updates and
 * downloads are served from the www.nai-haus.com portal — the legacy Seelen
 * (`seelen.io` / `product.seelen.io`) endpoints are retired.
 */
export const NAI_RESOURCES_BASE = "https://www.nai-haus.com";
export const NAI_RESOURCES_DISCOVER = `${NAI_RESOURCES_BASE}/resources`;

export async function resolveDataPath(...sub: string[]) {
  return await path.join(await path.appDataDir(), ...sub);
}
