// Cleanup utilities

import fs from "fs";
import path from "path";
import { DIST_DIR } from "../config.ts";

/**
 * Wipes the entire dist directory. Only runs on production builds — dev builds
 * skip this so incremental copies can reuse existing artifacts.
 *
 * The app-artwork bundle is PRESERVED across the wipe: it is the build-time
 * icons cache and multiple agents' builds must never destroy it. It is moved
 * aside, dist is cleaned, then moved back. (The artwork restore step in
 * build.ts additionally re-mirrors it from target/nai-artwork-cache, so even
 * a hard wipe of dist heals on the next build.)
 */
export function cleanDist(): void {
  console.info("Cleaning dist...");
  const artworkDir = path.join(DIST_DIR, "app-artwork");
  const artworkTmp = `${DIST_DIR}.app-artwork-tmp`;
  const hadArtwork = fs.existsSync(artworkDir);
  // A build interrupted between the two renames leaves this SIBLING directory
  // behind, so `rmSync(DIST_DIR)` never reaches it. On Windows a rename onto an
  // existing path fails with EPERM, which then aborted every later production
  // build ("rename dist/app-artwork -> dist.app-artwork-tmp"). The authoritative
  // cache is target/nai-artwork-cache (re-mirrored by the artwork restore step),
  // so a leftover tmp is always safe to discard.
  if (fs.existsSync(artworkTmp)) {
    console.warn("Discarding stale app-artwork temp from an interrupted build.");
    fs.rmSync(artworkTmp, { recursive: true, force: true });
  }
  let movedAside = false;
  if (hadArtwork) {
    try {
      fs.renameSync(artworkDir, artworkTmp);
      movedAside = true;
    } catch (error) {
      // Another agent's dev server or a scanner can hold a handle on the
      // directory. Losing the icon cache is survivable (it re-mirrors next
      // build); aborting the delivery is not.
      console.warn("app-artwork could not be moved aside; the cache will be re-mirrored.", error);
    }
  }
  if (fs.existsSync(DIST_DIR) && fs.lstatSync(DIST_DIR).isSymbolicLink()) {
    for (const entry of fs.readdirSync(DIST_DIR)) {
      fs.rmSync(path.join(DIST_DIR, entry), { recursive: true, force: true });
    }
  } else {
    fs.rmSync(DIST_DIR, { recursive: true, force: true });
    fs.mkdirSync(DIST_DIR, { recursive: true });
  }
  if (movedAside) {
    try {
      fs.renameSync(artworkTmp, artworkDir);
      console.info("Preserved app-artwork bundle across dist clean.");
    } catch (error) {
      console.warn("app-artwork could not be restored; it will be re-mirrored.", error);
    }
  }
}
