// Fail-closed validation of one release artifact, never a warning-only check of an old installer.
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { recordNativeBuild, verifyFilesInstaller, verifyFilesStage } from "./files-bundle.ts";

function readJson(file: string): Record<string, unknown> {
  return JSON.parse(fs.readFileSync(file, "utf8")) as Record<string, unknown>;
}

const argument = process.argv.indexOf("--installer");
const packageInfo = readJson("package.json");
const config = readJson("src/tauri.conf.json");
const targetRoot = path.resolve(process.env.CARGO_TARGET_DIR ?? "target");
const targetDirectories = [
  path.join(targetRoot, "release"),
  path.join(targetRoot, "x86_64-pc-windows-msvc/release"),
  path.join(targetRoot, "aarch64-pc-windows-msvc/release"),
];

try {
  let installer = argument >= 0 ? process.argv[argument + 1] : undefined;
  if (!installer) {
    const candidates: string[] = [];
    for (const directory of targetDirectories) {
      const nsis = path.join(directory, "bundle/nsis", `${config.productName}_${packageInfo.version}_x64-setup.exe`);
      if (fs.existsSync(nsis)) candidates.push(nsis);
    }
    if (candidates.length !== 1) {
      throw new Error(
        "Pass --installer <exact artifact path>; no unique installer for the current NAI OS version exists.",
      );
    }
    installer = candidates[0];
  }
  // `candidates[0]` is exactly one installer at runtime (guarded above), but
  // TS cannot narrow `installer` past the `!installer` block with an indexing
  // assignment, so make the non-null explicit here.
  if (!installer) {
    throw new Error("Pass --installer <exact artifact path>; no installer resolved.");
  }
  const artifact = path.resolve(installer);
  const directory = path.resolve(path.dirname(artifact), "../..");
  if (process.argv.includes("--record-native")) await recordNativeBuild(directory);
  const provenance = readJson(path.join(directory, "provenance.json"));
  const frontend = readJson("dist/_build-id.json");
  const resources = readJson("src/static/_build-id.json");
  const files = await verifyFilesStage();
  if (provenance.profile !== "release" || provenance.tauriMode !== "custom-protocol") {
    throw new Error("Installer native build is not a custom-protocol release");
  }
  if (!provenance.buildId || provenance.buildId !== frontend.buildId || frontend.buildId !== resources.buildId) {
    throw new Error("Native, frontend and resource build identities differ");
  }
  if (
    provenance.appVersion !== packageInfo.version ||
    Boolean(provenance.filesBundled) !== Boolean(files) ||
    (files && (provenance.filesVersion !== files.version || provenance.filesPackageSha256 !== files.packageSha256))
  ) {
    throw new Error("Native build predates the required NAI OS/Files package versions");
  }
  await verifyFilesInstaller(artifact);
  console.info(
    `Provenance gate: verified NAI OS ${packageInfo.version} (${files ? `Files ${files.version}` : "slim MSIX"})`,
  );
} catch (error) {
  console.error(`FATAL: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
}
