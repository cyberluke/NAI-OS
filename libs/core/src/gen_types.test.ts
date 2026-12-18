// Regression gate for the runtime enum contract of `@seelen-ui/lib/types`.
//
// The widgets consume these enums as *values* (e.g. `HideMode.Never`). A
// type-only declaration is not enough: if the generated `gen/types` barrel is
// empty or the enums are missing, every dock/toolbar/apps-menu widget throws
// `Cannot read properties of undefined (reading 'Never'|'Start'|'Desktop')`.
// This test fails the build before such a package can ship.
import { FancyToolbarSide, HideMode, SeelenWegSide, WegAttentionReveal } from "../gen/types/mod.ts";

Deno.test("runtime settings enums are exported as runtime values", () => {
  const checks: Array<[string, unknown, unknown]> = [
    ["HideMode.Never", HideMode.Never, "Never"],
    ["HideMode.Always", HideMode.Always, "Always"],
    ["HideMode.OnOverlap", HideMode.OnOverlap, "OnOverlap"],
    ["FancyToolbarSide.Top", FancyToolbarSide.Top, "Top"],
    ["FancyToolbarSide.Bottom", FancyToolbarSide.Bottom, "Bottom"],
    ["SeelenWegSide.Bottom", SeelenWegSide.Bottom, "Bottom"],
    ["WegAttentionReveal.Never", WegAttentionReveal.Never, "Never"],
  ];
  for (const [name, actual, expected] of checks) {
    if (actual !== expected) {
      throw new Error(
        `runtime enum contract broken: ${name} = ${String(actual)} (expected ${String(expected)})`,
      );
    }
  }
});
