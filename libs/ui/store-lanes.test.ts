/// <reference lib="deno.ns" />
import { assertEquals } from "@std/assert";
import {
  busyState,
  ctaLabelKey,
  hasPackageLifecycle,
  laneOf,
  primaryAction,
  resolveLane,
  showsStateChip,
} from "./store-lanes.ts";

Deno.test("distribution types map to their honest lane", () => {
  // No local package: only Open is meaningful.
  assertEquals(laneOf("web"), "Link");
  // NAI OS capabilities (MCP endpoint / model host): Open + Test.
  assertEquals(laneOf("mcp"), "Capability");
  assertEquals(laneOf("model"), "Capability");
  // Real package lifecycles.
  for (const type of ["winget", "msstore", "choco", "scoop", "vsix", "direct_signed", "nai", "pwa"]) {
    assertEquals(laneOf(type), "Installable", type);
  }
  // Unknown/absent discriminants stay conservative: the lifecycle path still
  // refuses unknown executors in the backend.
  assertEquals(laneOf(undefined), "Installable");
  assertEquals(laneOf(""), "Installable");
  assertEquals(laneOf("WEB"), "Link");
});

Deno.test("backend lane wins over the distribution fallback", () => {
  assertEquals(resolveLane("Capability", "winget"), "Capability");
  assertEquals(resolveLane("Link", "winget"), "Link");
  assertEquals(resolveLane("Installable", "mcp"), "Installable");
  assertEquals(resolveLane("garbage", "mcp"), "Capability");
  assertEquals(resolveLane(null, "web"), "Link");
  assertEquals(resolveLane(undefined, undefined), "Installable");
});

Deno.test("only the installable lane owns a package lifecycle", () => {
  assertEquals(hasPackageLifecycle("Installable"), true);
  assertEquals(hasPackageLifecycle("Link"), false);
  assertEquals(hasPackageLifecycle("Capability"), false);
  // A web link has no installed/not-installed state, so its chip is suppressed.
  assertEquals(showsStateChip("Link"), false);
  assertEquals(showsStateChip("Capability"), true);
  assertEquals(showsStateChip("Installable"), true);
});

Deno.test("primary CTA follows lane and lifecycle state", () => {
  assertEquals(primaryAction("Installable", "NotInstalled"), "install");
  assertEquals(primaryAction("Installable", "Unknown"), "install");
  assertEquals(primaryAction("Installable", "Failed"), "install");
  assertEquals(primaryAction("Installable", "Installed"), "launch");
  assertEquals(primaryAction("Installable", "UpdateAvailable"), "launch");
  // Non-installable lanes never offer Install.
  assertEquals(primaryAction("Link", "NotInstalled"), "open");
  assertEquals(primaryAction("Capability", "Unchecked"), "open");
  assertEquals(primaryAction("Capability", "Available"), "open");
});

Deno.test("busy labels are distinct and the probe action is gone", () => {
  assertEquals(busyState("install"), "Installing");
  assertEquals(busyState("update"), "Updating");
  assertEquals(busyState("uninstall"), "Uninstalling");
  assertEquals(busyState("open"), "Opening");
  assertEquals(busyState("launch"), "Launching");
});

Deno.test("CTA labels resolve to store i18n keys", () => {
  assertEquals(ctaLabelKey("install"), "store.install");
  assertEquals(ctaLabelKey("launch"), "store.launch");
  assertEquals(ctaLabelKey("open"), "store.open");
  assertEquals(ctaLabelKey("update"), "store.update");
  assertEquals(ctaLabelKey("uninstall"), "store.uninstall");
});
