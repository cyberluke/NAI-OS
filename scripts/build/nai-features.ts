// NAI build feature flags — single source of truth shared with the Rust
// backend build (`src/build.rs` emits the matching `cargo:rustc-cfg`).
//
// Each feature defaults OFF. Enable a feature for a build by exporting the
// corresponding env var (e.g. `NAI_FEATURE_CAST_EXPERIMENTAL=1 npm run build:ui`).
//
// The resulting constants are injected through esbuild `define` as
// `__NAI_FEATURES__`, a compile-time literal object. Because the value is a
// constant, esbuild constant-folds every `NAI_BUILD.castExperimental` reference and
// tree-shakes dead branches/imports out of production bundles — so a disabled
// feature is not merely hidden, it is removed from the shipped JS.

export interface NaiFeatures {
  castExperimental: boolean;
  v271: boolean;
  infra: boolean;
}

function envOn(name: string): boolean {
  const v = process.env[name];
  if (v === undefined || v === "") return false;
  return ["1", "true", "TRUE", "on", "ON", "yes", "YES"].includes(v);
}

/** Effective NAI build feature set for this build. */
export function naiFeatures(): NaiFeatures {
  return {
    castExperimental: envOn("NAI_FEATURE_CAST_EXPERIMENTAL"),
    v271: envOn("NAI_FEATURE_V271"),
    infra: envOn("NAI_FEATURE_INFRA"),
  };
}

/** esbuild `define` entry replacing `__NAI_FEATURES__` with a literal object. */
export function naiFeaturesDefine(): Record<string, string> {
  return {
    __NAI_FEATURES__: JSON.stringify(naiFeatures()),
  };
}
