/**
 * NAI OS build-time feature flags.
 *
 * These are compile-time constants injected by `scripts/build` through the
 * esbuild `define` of `__NAI_FEATURES__`. They mirror the backend's
 * `cargo:rustc-cfg` symbols emitted by `src/build.rs` from the same env vars,
 * so a feature is either present in the whole product (native + UI) or absent.
 *
 * Default configuration: every feature is OFF. Experimental Cast, V271 and the Infra
 * Observatory are not fully released yet, so by default they are never shown
 * anywhere — not in the launcher, not in Settings, not in the store/search.
 * Enable a feature only for a build by passing `NAI_FEATURE_<NAME>=1`.
 */
export type NaiBuildFeatures = {
  castExperimental: boolean;
  v271: boolean;
  infra: boolean;
  activities: boolean;
};

declare const __NAI_FEATURES__: NaiBuildFeatures | undefined;

/** Effective feature set for the current build bundle. */
export const NAI_BUILD: NaiBuildFeatures = __NAI_FEATURES__ ?? {
  castExperimental: false,
  v271: false,
  infra: false,
  activities: false,
};
