import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";

// The shipped default desktop wallpaper (wallpaper 3, "Solaris Slate"). It must
// be embedded byte-exact in the binary and exported to the runtime data dir.
const wallpaper = readFileSync("src/static/installer/nai_os_wallpaper_3.png");
const binary = readFileSync("target/debug/NAI-OS.exe");
const offset = binary.indexOf(wallpaper);
assert.notEqual(offset, -1, "The complete PNG bytes must be embedded in NAI-OS.exe");
assert.deepEqual(readFileSync("target/debug/static/installer/nai_os_wallpaper_3.png"), wallpaper);
assert.ok(process.env.APPDATA, "APPDATA is required for runtime export verification");
assert.deepEqual(
  readFileSync(path.join(process.env.APPDATA, "com.naios.nai-os/defaults/nai_os_wallpaper_3.png")),
  wallpaper,
);
console.log(JSON.stringify({
  embeddedPngOffset: offset,
  bytes: wallpaper.length,
  sha256: createHash("sha256").update(wallpaper).digest("hex"),
  installerResourceMatches: true,
  runtimeExportMatches: true,
}));
