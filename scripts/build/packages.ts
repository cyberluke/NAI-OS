import { createHash } from "node:crypto";
import { execFileSync, execSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { buildReact } from "./builders/react.ts";
import { buildSvelte } from "./builders/svelte.ts";
import { buildVanilla } from "./builders/vanilla.ts";
import { DIST_DIR } from "./config.ts";
import { discoverEntryPoints, groupEntryPointsByFramework } from "./steps/discover.ts";
import { extractIcons } from "./steps/icons.ts";
import type { BuildArgs } from "./types.ts";
import { buildChunkManifestFromFile } from "../lib/fastcdc.mjs";

export interface SplitPackageSpec {
  id: string;
  title: string;
  description: string;
  widgets: string[];
  catalogs: string[];
  /** Folders relative to `src/ui/` (e.g. `svelte/fancy-toolbar`, `react/settings`). */
  uiFolders: string[];
  /** Paths relative to `dist/` to include (for non-UI payloads like `icons`). */
  distGlobs: string[];
  /** Paths relative to `src/static/` to include into `static/...` inside the archive. */
  staticEntries: string[];
  /** Extra files outside `dist/` / `static/` mapped `{ src, archivePath }`. */
  extraFiles: Array<{ src: string; archivePath: string }>;
  requiresIcons?: boolean;
}

export const SPLIT_PACKAGES: SplitPackageSpec[] = [
  {
    id: "apps-launcher",
    title: "NAI Apps Launcher",
    description: "Apps Menu launcher shell, pinned apps grid, folders, and search.",
    widgets: ["@seelen/apps-menu"],
    catalogs: [],
    uiFolders: ["svelte/apps-menu"],
    distGlobs: [],
    staticEntries: ["widgets/apps-menu"],
    extraFiles: [],
  },
  {
    id: "fancy-toolbar",
    title: "Fancy Toolbar & Modules",
    description: "Top Fancy Toolbar shell, Lattice module host, system popups, and built-in toolbar plugins.",
    widgets: [
      "@seelen/fancy-toolbar",
      "@seelen/bluetooth-popup",
      "@seelen/network-popup",
      "@seelen/calendar-popup",
      "@seelen/media-popup",
      "@seelen/notifications",
      "@seelen/quick-settings",
      "@seelen/system-tray",
      "@seelen/user-menu",
      "@seelen/keyboard-selector",
      "@seelen/icon-editor",
    ],
    catalogs: [],
    uiFolders: [
      "svelte/fancy-toolbar",
      "svelte/bluetooth-popup",
      "svelte/network-popup",
      "svelte/calendar-popup",
      "svelte/media-popup",
      "svelte/notifications",
      "svelte/quick-settings",
      "svelte/system-tray",
      "svelte/user-menu",
      "svelte/keyboard-selector",
      "svelte/icon-editor",
    ],
    distGlobs: [],
    staticEntries: [
      "widgets/toolbar",
      "widgets/bluetooth-popup",
      "widgets/network-popup",
      "widgets/calendar-popup",
      "widgets/media-popup",
      "widgets/notifications",
      "widgets/quick-settings",
      "widgets/system-tray",
      "widgets/user",
      "widgets/keyboard-selector",
      "widgets/icon-editor",
      "plugins/tb_*",
    ],
    extraFiles: [],
  },
  {
    id: "dock",
    title: "Dock, Previews & Switcher",
    description: "Bottom Dock/Taskbar, live window previews, context menu, and task switcher.",
    widgets: [
      "@seelen/weg",
      "@seelen/weg-preview",
      "@seelen/context-menu",
      "@seelen/task-switcher",
    ],
    catalogs: [],
    uiFolders: [
      "svelte/weg",
      "svelte/weg-preview",
      "svelte/context-menu",
      "svelte/task-switcher",
    ],
    distGlobs: [],
    staticEntries: [
      "widgets/weg",
      "widgets/weg-preview",
      "widgets/context-menu",
      "widgets/task-switcher",
      "plugins/weg_*",
    ],
    extraFiles: [],
  },
  {
    id: "desktop-shell",
    title: "Desktop Shell Widgets",
    description:
      "Wallpaper Manager, Window Manager overlays, Flyouts, Workspaces Viewer, Power Menu, Tooltip, and LUSI Widgets.",
    widgets: [
      "@seelen/wallpaper-manager",
      "@seelen/window-manager",
      "@seelen/flyouts",
      "@seelen/workspaces-viewer",
      "@seelen/power-menu",
      "@seelen/tooltip",
      "@seelen/lusi-widgets",
    ],
    catalogs: [],
    uiFolders: [
      "svelte/wallpaper-manager",
      "svelte/window-manager",
      "svelte/flyouts",
      "svelte/workspaces-viewer",
      "svelte/power-menu",
      "svelte/tooltip",
    ],
    distGlobs: [],
    staticEntries: [
      "widgets/wallpaper-manager",
      "widgets/window-manager",
      "widgets/flyouts",
      "widgets/workspaces-viewer",
      "widgets/power-menu",
      "widgets/tooltip",
      "widgets/lusi-widgets",
      "plugins/wm_*",
    ],
    extraFiles: [],
  },
  {
    id: "settings-ui",
    title: "Settings UI",
    description: "NAI OS Settings experience and component management surfaces.",
    widgets: ["@seelen/settings"],
    catalogs: [],
    uiFolders: ["react/settings"],
    distGlobs: [],
    staticEntries: ["widgets/settings"],
    extraFiles: [],
  },
  {
    id: "shared-assets",
    title: "Shared Themes, Bootstrap & Icons",
    description: "Default themes, widget entry-point bootstrap, icon packs, fonts, and system dialogs.",
    widgets: [
      "@seelen/apps-menu",
      "@seelen/fancy-toolbar",
      "@seelen/weg",
      "@seelen/weg-preview",
      "@seelen/settings",
      "@seelen/wallpaper-manager",
      "@seelen/dialog",
    ],
    catalogs: [],
    uiFolders: [
      "vanilla/entry-point",
      "vanilla/integrity",
      "vanilla/third_party",
      "react/dialog",
    ],
    distGlobs: ["icons"],
    staticEntries: ["themes", "fonts", "sounds", "iconpacks", "widgets/dialog"],
    extraFiles: [],
    requiresIcons: true,
  },
];

export interface ZipInputEntry {
  name: string;
  data: Buffer;
}

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) {
      c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(buf: Buffer): number {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c = CRC_TABLE[(c ^ buf[i]!) & 0xff]! ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

/** Write a deterministic standard ZIP archive (Deflate level 6) in pure Node. */
export function buildZipBuffer(entries: ZipInputEntry[]): Buffer {
  const localChunks: Buffer[] = [];
  const centralChunks: Buffer[] = [];
  let offset = 0;

  for (const entry of entries) {
    const cleanName = entry.name.replace(/\\/g, "/");
    const nameBuf = Buffer.from(cleanName, "utf8");
    const compressed = zlib.deflateRawSync(entry.data, { level: 6 });
    const crc = crc32(entry.data);
    const uncompressedSize = entry.data.length >>> 0;
    const compressedSize = compressed.length >>> 0;

    const local = Buffer.alloc(30 + nameBuf.length);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6); // UTF-8 filename flag
    local.writeUInt16LE(8, 8); // deflate
    local.writeUInt16LE(0, 10);
    local.writeUInt16LE(0x5421, 12); // fixed DOS date for deterministic output
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(compressedSize, 18);
    local.writeUInt32LE(uncompressedSize, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    local.writeUInt16LE(0, 28);
    nameBuf.copy(local, 30);

    localChunks.push(local, compressed);

    const central = Buffer.alloc(46 + nameBuf.length);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(8, 10);
    central.writeUInt16LE(0, 12);
    central.writeUInt16LE(0x5421, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(compressedSize, 20);
    central.writeUInt32LE(uncompressedSize, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    central.writeUInt16LE(0, 30);
    central.writeUInt16LE(0, 32);
    central.writeUInt16LE(0, 34);
    central.writeUInt16LE(0, 36);
    central.writeUInt32LE(0, 38);
    central.writeUInt32LE(offset >>> 0, 42);
    nameBuf.copy(central, 46);

    centralChunks.push(central);
    offset += local.length + compressed.length;
  }

  const centralDir = Buffer.concat(centralChunks);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralDir.length >>> 0, 12);
  eocd.writeUInt32LE(offset >>> 0, 16);
  eocd.writeUInt16LE(0, 20);

  return Buffer.concat([...localChunks, centralDir, eocd]);
}

function walkFiles(dir: string): string[] {
  if (!fs.existsSync(dir)) return [];
  const results: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...walkFiles(full));
    } else if (entry.isFile()) {
      results.push(full);
    }
  }
  return results;
}

function expandStaticPattern(staticRoot: string, pattern: string): string[] {
  const norm = pattern.replace(/\\/g, "/");
  if (!norm.includes("*")) {
    const full = path.join(staticRoot, norm);
    return fs.existsSync(full) ? [full] : [];
  }
  const slashIdx = norm.lastIndexOf("/");
  const parentRel = slashIdx >= 0 ? norm.slice(0, slashIdx) : "";
  const prefix = (slashIdx >= 0 ? norm.slice(slashIdx + 1) : norm).replace("*", "");
  const parentDir = path.join(staticRoot, parentRel);
  if (!fs.existsSync(parentDir)) return [];
  return fs
    .readdirSync(parentDir)
    .filter((name) => name.startsWith(prefix))
    .map((name) => path.join(parentDir, name));
}

export interface BuildPackagesOptions {
  ids?: string[];
  outDir: string;
  version?: string;
  minCoreVersion?: string;
  skipBuild?: boolean;
  isProd?: boolean;
  indexBaseUrl?: string;
  channel?: string;
}

export async function buildSplitPackages(opts: BuildPackagesOptions): Promise<{
  indexPath: string;
  built: Array<{ id: string; version: string; archivePath: string; sha256: string; sizeBytes: number }>;
}> {
  const pkgJson = JSON.parse(fs.readFileSync("package.json", "utf8")) as { version: string };
  const pkgVersion = (opts.version ?? pkgJson.version).trim();
  const minCoreVersion = (opts.minCoreVersion ?? pkgJson.version).trim();
  const specs =
    opts.ids && opts.ids.length > 0
      ? SPLIT_PACKAGES.filter((s) => opts.ids!.includes(s.id))
      : SPLIT_PACKAGES;

  if (specs.length === 0) {
    throw new Error(`No matching split packages for ids=${JSON.stringify(opts.ids)}`);
  }

  if (!opts.skipBuild) {
    const neededUiFolders = new Set<string>();
    let needIcons = false;
    for (const s of specs) {
      for (const f of s.uiFolders) neededUiFolders.add(f.replace(/\\/g, "/"));
      if (s.requiresIcons) needIcons = true;
    }

    if (needIcons) {
      await extractIcons();
    }

    if (neededUiFolders.size > 0) {
      const discovered = discoverEntryPoints().filter((entry) =>
        neededUiFolders.has(entry.folder.replace(/\\/g, "/"))
      );
      const grouped = groupEntryPointsByFramework(discovered);
      const buildArgs: BuildArgs = {
        isProd: opts.isProd ?? true,
        serve: false,
      };
      const folders = discovered.map((e) => e.folder);
      await Promise.all([
        buildReact(grouped.react, folders, buildArgs),
        buildSvelte(grouped.svelte, folders, buildArgs),
        buildVanilla(grouped.vanilla, folders, buildArgs),
      ]);
    }
  }

  fs.mkdirSync(opts.outDir, { recursive: true });
  const indexPath = path.join(opts.outDir, "packages-index.json");
  let existingIndex: {
    schema: string;
    channel?: string;
    publishedAt?: string;
    packages: Array<Record<string, unknown>>;
  } = {
    schema: "nai.component.index.v1",
    channel: opts.channel ?? "release",
    packages: [],
  };
  if (fs.existsSync(indexPath)) {
    try {
      const parsed = JSON.parse(fs.readFileSync(indexPath, "utf8"));
      if (parsed && Array.isArray(parsed.packages)) {
        existingIndex = parsed;
      }
    } catch {
      // ignore corrupted index and regenerate cleanly
    }
  }

  const byId = new Map<string, Record<string, unknown>>();
  for (const item of existingIndex.packages) {
    if (typeof item.id === "string") {
      byId.set(item.id, item);
    }
  }

  const built: Array<{
    id: string;
    version: string;
    archivePath: string;
    sha256: string;
    sizeBytes: number;
  }> = [];

  for (const spec of specs) {
    const fileMap = new Map<string, Buffer>();

    for (const uiFolder of spec.uiFolders) {
      const norm = uiFolder.replace(/\\/g, "/");
      const dir = path.join(DIST_DIR, norm);
      if (!fs.existsSync(dir)) {
        throw new Error(`Missing built UI folder for ${spec.id}: ${dir}`);
      }
      for (const file of walkFiles(dir)) {
        const rel = path.relative(DIST_DIR, file).replace(/\\/g, "/");
        fileMap.set(`dist/${rel}`, fs.readFileSync(file));
      }
    }

    for (const distRel of spec.distGlobs) {
      const target = path.join(DIST_DIR, distRel);
      if (!fs.existsSync(target)) {
        throw new Error(`Missing dist payload for ${spec.id}: ${target}`);
      }
      if (fs.statSync(target).isFile()) {
        fileMap.set(`dist/${distRel.replace(/\\/g, "/")}`, fs.readFileSync(target));
      } else {
        for (const file of walkFiles(target)) {
          const rel = path.relative(DIST_DIR, file).replace(/\\/g, "/");
          fileMap.set(`dist/${rel}`, fs.readFileSync(file));
        }
      }
    }

    const staticRoot = path.resolve("src/static");
    for (const pattern of spec.staticEntries) {
      for (const matched of expandStaticPattern(staticRoot, pattern)) {
        if (fs.statSync(matched).isFile()) {
          const rel = path.relative(staticRoot, matched).replace(/\\/g, "/");
          fileMap.set(`static/${rel}`, fs.readFileSync(matched));
        } else {
          for (const file of walkFiles(matched)) {
            const rel = path.relative(staticRoot, file).replace(/\\/g, "/");
            fileMap.set(`static/${rel}`, fs.readFileSync(file));
          }
        }
      }
    }

    for (const extra of spec.extraFiles) {
      if (!fs.existsSync(extra.src)) {
        throw new Error(`Missing extra file for ${spec.id}: ${extra.src}`);
      }
      fileMap.set(extra.archivePath.replace(/\\/g, "/"), fs.readFileSync(extra.src));
    }

    const sortedPaths = Array.from(fileMap.keys()).sort();
    const manifestFiles: Record<string, { sha256: string; size: number }> = {};
    for (const relPath of sortedPaths) {
      const buf = fileMap.get(relPath)!;
      manifestFiles[relPath] = {
        sha256: createHash("sha256").update(buf).digest("hex"),
        size: buf.length,
      };
    }

    const builtAt = new Date().toISOString();
    const manifestObj = {
      schema: "nai.component.package.v1",
      id: spec.id,
      version: pkgVersion,
      minCoreVersion,
      title: spec.title,
      description: spec.description,
      widgets: spec.widgets,
      catalogs: spec.catalogs,
      builtAt,
      files: manifestFiles,
    };
    const manifestBuf = Buffer.from(`${JSON.stringify(manifestObj, null, 2)}\n`, "utf8");

    const zipEntries: ZipInputEntry[] = [
      { name: "manifest.json", data: manifestBuf },
      ...sortedPaths.map((p) => ({ name: p, data: fileMap.get(p)! })),
    ];

    const sigBuf = trySignManifest(manifestBuf);
    if (sigBuf) {
      zipEntries.splice(1, 0, { name: "manifest.json.sig", data: sigBuf });
    }

    const zipBuffer = buildZipBuffer(zipEntries);
    const archiveName = `${spec.id}-${pkgVersion}.nai-pkg`;
    const archivePath = path.join(opts.outDir, archiveName);
    fs.writeFileSync(archivePath, zipBuffer);

    if (zipBuffer.length >= 64 * 1024) {
      const chunkMap = buildChunkManifestFromFile(archivePath);
      fs.writeFileSync(`${archivePath}.chunks.json`, `${JSON.stringify(chunkMap)}\n`, "utf8");
    }

    const archiveSha256 = createHash("sha256").update(zipBuffer).digest("hex");
    const baseUrl = (opts.indexBaseUrl ?? "").trim().replace(/\/+$/, "");
    const url = baseUrl
      ? `${baseUrl}/${archiveName}`
      : path.resolve(archivePath);

    byId.set(spec.id, {
      id: spec.id,
      title: spec.title,
      description: spec.description,
      version: pkgVersion,
      minCoreVersion,
      url,
      sha256: archiveSha256,
      sizeBytes: zipBuffer.length,
      widgets: spec.widgets,
      catalogs: spec.catalogs,
      publishedAt: builtAt,
    });

    built.push({
      id: spec.id,
      version: pkgVersion,
      archivePath,
      sha256: archiveSha256,
      sizeBytes: zipBuffer.length,
    });
    console.info(
      `[pkg] ${spec.id}@${pkgVersion}: ${sortedPaths.length} files, ${(zipBuffer.length / 1024).toFixed(1)} KiB -> ${archivePath}`,
    );
  }

  const nextIndex = {
    schema: "nai.component.index.v1",
    channel: opts.channel ?? existingIndex.channel ?? "release",
    publishedAt: new Date().toISOString(),
    packages: SPLIT_PACKAGES.map((s) => byId.get(s.id)).filter(Boolean),
  };
  fs.writeFileSync(indexPath, `${JSON.stringify(nextIndex, null, 2)}\n`, "utf8");
  console.info(`[pkg] wrote index -> ${indexPath}`);

  return { indexPath, built };
}

function trySignManifest(manifestBuf: Buffer): Buffer | null {
  const keyPath = (process.env.NAI_MINISIGN_SECRET_KEY ?? "").trim();
  if (!keyPath || !fs.existsSync(keyPath)) {
    return null;
  }
  const tmpFile = path.join(fs.mkdtempSync(path.join("target", "pkg-sign-")), "manifest.json");
  try {
    fs.writeFileSync(tmpFile, manifestBuf);
    execFileSync("minisign", ["-S", "-s", keyPath, "-m", tmpFile, "-x", `${tmpFile}.sig`], {
      stdio: "ignore",
    });
    return fs.existsSync(`${tmpFile}.sig`) ? fs.readFileSync(`${tmpFile}.sig`) : null;
  } catch {
    return null;
  } finally {
    fs.rmSync(path.dirname(tmpFile), { recursive: true, force: true });
  }
}
