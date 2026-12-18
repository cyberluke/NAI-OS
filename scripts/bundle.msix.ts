import { execFileSync, execSync } from "child_process";
import fs from "fs";
import os from "os";
import path from "path";
import yargs from "yargs";
import { hideBin } from "yargs/helpers";

import packageJson from "../package.json";
import process from "node:process";
import { hashFile, isFilesBundled, verifyFilesInstaller, verifyFilesStage, verifyNativeBuild } from "./files-bundle.ts";

function envFlag(name: string): boolean {
  return /^(1|true|on|yes)$/i.test((process.env[name] ?? "").trim());
}

async function getArgs() {
  const argv = await yargs(hideBin(process.argv)).option("target", {
    type: "string",
    description: "target to get the files from",
    default: "release",
  }).option("sign", {
    type: "boolean",
    description: "Sign for local sideloading; use --no-sign before external release signing",
    default: true,
  }).argv;
  return {
    target: argv.target,
    sign: argv.sign,
  };
}

const [major, minor, patch, pre, _build_number] = packageJson.version.split(/[\.\+\-]/);
if (major === undefined || minor === undefined || patch === undefined) {
  throw new Error("Invalid package version");
}

const { target, sign } = await getArgs();

// Determine architecture for MSIX naming
const archMap: Record<string, string> = {
  "x86_64-pc-windows-msvc": "x64",
  "aarch64-pc-windows-msvc": "arm64",
};
const arch = archMap[target] || "x64";

const outDir = target === "release" ? "target/release" : `target/${target}/release`;

const requiredFiles = await verifyFilesStage();
await verifyNativeBuild(outDir, requiredFiles);
const provenance = JSON.parse(fs.readFileSync(path.join(outDir, "provenance.json"), "utf8"));
const filesBundled = requiredFiles !== null;
if (
  provenance.appVersion !== packageJson.version ||
  Boolean(provenance.filesBundled) !== filesBundled ||
  (filesBundled &&
    (provenance.filesVersion !== requiredFiles.version || provenance.filesPackageSha256 !== requiredFiles.packageSha256))
) {
  throw new Error("Native binaries predate the staged bundle/version. Run npm run build:local before packaging.");
}

console.info(`Building MSIX for ${arch}...`);
const buildFolder = `${outDir}/msix`;
const bundleFolder = `${outDir}/bundle/msix`;

fs.rmSync(buildFolder, { recursive: true, force: true }); // clean up
fs.mkdirSync(buildFolder, { recursive: true });
fs.mkdirSync(bundleFolder, { recursive: true });

// we skip revision here because greater numbers than 65535 are not supported on msix
const appxPackageVersion = `${major}.${minor}.${patch}.0`;
const fileVersion = pre ? packageJson.version : appxPackageVersion;
const { productName } = JSON.parse(fs.readFileSync("src/tauri.conf.json", "utf8"));
const installer_msix_path = path.resolve(
  `${bundleFolder}/${productName.replaceAll(" ", ".")}_${fileVersion}_${arch}.msix`,
);
const mapping: string[] = ["[Files]"];
function addFile(source: string, destination: string): void {
  if (!fs.statSync(source).isFile()) throw new Error(`Package input is not a file: ${source}`);
  mapping.push(`"${path.resolve(source)}" "${destination.replaceAll("/", "\\")}"`);
}

// Add manifest
const hasCliExe = fs.existsSync(`${outDir}/nai-os-cli.exe`);
let manifest = fs
  .readFileSync("src/templates/AppxManifest.xml", "utf-8")
  .replace("{{version}}", appxPackageVersion)
  .replace("{{architecture}}", arch);
if (!hasCliExe) {
  manifest = manifest.replace(/\r?\n\s*<Application\s+Id="CLI"[\s\S]*?<\/Application>\s*/m, "\n");
}
fs.writeFileSync(`${buildFolder}/AppxManifest.xml`, manifest);
addFile(`${buildFolder}/AppxManifest.xml`, "AppxManifest.xml");

// Add binaries
addFile(`${outDir}/NAI-OS.exe`, "NAI-OS.exe");
addFile(`${outDir}/nai-os-service.exe`, "nai-os-service.exe");
if (hasCliExe) {
  addFile(`${outDir}/nai-os-cli.exe`, "nai-os-cli.exe");
}

// add pdb files if debug
if (pre || target === "release") {
  addFile(`${outDir}/NAI_OS.pdb`, "NAI_OS.pdb");
}

// dlls
addFile(`${outDir}/sluhk.dll`, "sluhk.dll");

// integrity files
addFile(`${outDir}/SHA256SUMS`, "SHA256SUMS");
addFile(`${outDir}/SHA256SUMS.sig`, "SHA256SUMS.sig");
addFile(`${outDir}/provenance.json`, "provenance.json");
addFile(`${outDir}/native-inputs.json`, "native-inputs.json");

// Add resources (slim production MSIX omits heavy optional payloads unless opted in)
//
const bundleDemucs = envFlag("NAI_BUNDLE_DEMUCS");
const bundleFiles = isFilesBundled();
function addResources(directory: string): void {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const source = path.join(directory, entry.name);
    const relFromStatic = path.relative("src/static", source).replaceAll("\\", "/");
    if (!bundleDemucs && (relFromStatic === "demucs" || relFromStatic.startsWith("demucs/"))) {
      continue;
    }
    if (!bundleFiles && (relFromStatic === "files-app" || relFromStatic.startsWith("files-app/"))) {
      continue;
    }
    if (entry.isDirectory()) addResources(source);
    else addFile(source, path.relative("src", source));
  }
}
addResources("src/static");
// Optional companion runtime payload under dist-runtime/ when present.
const runtimeRoot = fs.existsSync("dist-runtime")
  ? "dist-runtime"
  : fs.existsSync("dist/runtime")
  ? "dist/runtime"
  : "";
if (runtimeRoot) {
  for (const entry of fs.readdirSync(runtimeRoot, { withFileTypes: true })) {
    const source = path.join(runtimeRoot, entry.name);
    if (entry.isDirectory()) addRuntimeDir(source, runtimeRoot);
    else addFile(source, "runtime/" + entry.name);
  }
}
function addRuntimeDir(directory: string, base: string): void {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const source = path.join(directory, entry.name);
    if (entry.isDirectory()) addRuntimeDir(source, base);
    else addFile(source, path.posix.join("runtime", path.relative(base, source)));
  }
}
const mappingPath = path.resolve(buildFolder, "package-mapping.txt");
fs.writeFileSync(mappingPath, mapping.join("\r\n") + "\r\n");

if (os.platform() !== "win32") {
  throw new Error("MSIX bundling is only supported on Windows");
}

const sdkBinRoot = "C:\\Program Files (x86)\\Windows Kits\\10\\bin";
const sdkVersion = fs
  .readdirSync(sdkBinRoot)
  .filter((d) => /^\d+\.\d+\.\d+\.\d+$/.test(d))
  .sort((a, b) => {
    const toNum = (v: string) =>
      v
        .split(".")
        .map(Number)
        .reduce((acc, n) => acc * 100000 + n, 0);
    return toNum(b) - toNum(a);
  })[0];

if (!sdkVersion) {
  throw new Error(
    "Windows SDK not found. Install it from https://developer.microsoft.com/windows/downloads/windows-sdk/",
  );
}

const sdkBin = path.join(sdkBinRoot, sdkVersion, "x64");
const makeappx = path.join(sdkBin, "makeappx.exe");
const signtool = path.join(sdkBin, "signtool.exe");
console.info(`Using Windows SDK ${sdkVersion} at ${sdkBin}`);

try {
  // create installer bundle
  let out = execSync(`"${makeappx}" pack /f "${mappingPath}" /p "${installer_msix_path}" /nv /o`, {
    maxBuffer: 100 * 1024 * 1024,
  });
  console.info(out.toString());

  if (sign) {
    const useAzure = /^(1|true|on|yes)$/i.test((process.env.NAI_AZURE_SIGN ?? "").trim());
    if (useAzure) {
      const azureSignScript = path.resolve("scripts", "sign-azure.ps1");
      execFileSync(
        "pwsh",
        [
          "-NoProfile",
          "-ExecutionPolicy",
          "Bypass",
          "-File",
          azureSignScript,
          "-Path",
          installer_msix_path,
        ],
        { stdio: "inherit", maxBuffer: 100 * 1024 * 1024 },
      );
    } else {
      const pfx = process.env.NAI_MSIX_SIGNING_PFX ?? ".cert/NAIOS.pfx";
      const passwordFile = process.env.NAI_MSIX_SIGNING_PASSWORD_FILE ?? ".cert/NAIOS.pfx.pwd";
      // Sign by thumbprint from the store. Passing the PFX password to signtool
      // would put the secret on a command line (and in crash dumps); the ensure
      // script imports the keyed cert once and prints only its public thumbprint.
      let thumbprint = process.env.NAI_MSIX_SIGNING_THUMBPRINT?.trim();
      if (!thumbprint) {
        const ensureScript = path.resolve("scripts", "ensure-msix-cert.ps1");
        if (!fs.existsSync(ensureScript)) {
          throw new Error(
            `MSIX signing helper missing: ${ensureScript}. Commit scripts/ensure-msix-cert.ps1 (and .cert/NAIOS.pfx.pwd) or set NAI_MSIX_SIGNING_THUMBPRINT.`,
          );
        }
        try {
          thumbprint = execFileSync(
            "pwsh",
            [
              "-NoProfile",
              "-ExecutionPolicy",
              "Bypass",
              "-File",
              ensureScript,
              "-Pfx",
              pfx,
              "-PwdFile",
              passwordFile,
            ],
            { encoding: "utf8", maxBuffer: 10 * 1024 * 1024 },
          ).trim();
        } catch {
          throw new Error(
            "Local MSIX signing requires a private PFX and password file (or NAI_MSIX_SIGNING_PASSWORD). Use --no-sign for external release signing.",
          );
        }
      }
      if (!/^[0-9A-Fa-f]{40}$/.test(thumbprint)) {
        throw new Error("MSIX signing certificate thumbprint is invalid");
      }
      try {
        const args = [
          "sign",
          "/fd",
          "SHA256",
          "/sha1",
          thumbprint,
          "/tr",
          "http://time.certum.pl",
          "/td",
          "sha256",
          installer_msix_path,
        ];
        console.info(execFileSync(signtool, args, { maxBuffer: 100 * 1024 * 1024 }).toString());
      } catch {
        // Native command errors include argv; there is no password in argv now.
        throw new Error("MSIX signing failed; check the local certificate and timestamp service.");
      }
    }
  }
  await verifyFilesInstaller(installer_msix_path, sign);

  // Emit production MSIX update feeds (latest-msix.json + NAI-OS.appinstaller)
  // alongside the signed MSIX so production clients and Windows App Installer
  // can verify SHA-256 and perform in-place MSIX upgrades without Remove-AppxPackage.
  const msixFileName = path.basename(installer_msix_path);
  const msixSha256 = await hashFile(installer_msix_path);
  const msixSizeBytes = fs.statSync(installer_msix_path).size;
  const releaseFeedBase = (
    process.env.NAI_MSIX_FEED_BASE_URL ??
    "https://updates.example.invalid/nai-os"
  ).replace(/\/+$/, "");
  const msixFeedUrl = `${releaseFeedBase}/${msixFileName}`;
  const appInstallerUrl = `${releaseFeedBase}/NAI-OS.appinstaller`;

  const latestMsixJson = {
    schema: "nai.os.msix.release.v1",
    version: packageJson.version,
    packageVersion: appxPackageVersion,
    packageFamilyName: "NAI.NAIOS_0kmxdvg8axcr2",
    fileName: msixFileName,
    url: msixFeedUrl,
    sha256: msixSha256,
    sizeBytes: msixSizeBytes,
    slim: !bundleFiles && !bundleDemucs,
    filesBundled: bundleFiles,
    demucsBundled: bundleDemucs,
    publishedAt: new Date().toISOString(),
  };
  fs.writeFileSync(
    path.join(bundleFolder, "latest-msix.json"),
    JSON.stringify(latestMsixJson, null, 2) + "\n",
  );

  const appInstallerXml = [
    '<?xml version="1.0" encoding="utf-8"?>',
    `<AppInstaller xmlns="http://schemas.microsoft.com/appx/appinstaller/2018" Version="${appxPackageVersion}" Uri="${appInstallerUrl}">`,
    `  <MainPackage Name="NAI.NAIOS" Publisher="CN=&quot;Borpas, s.r.o.&quot;, O=&quot;Borpas, s.r.o.&quot;, L=Ostrava, S=Moravia-Silesia, C=CZ" Version="${appxPackageVersion}" ProcessorArchitecture="${arch}" Uri="${msixFeedUrl}" />`,
    "  <UpdateSettings>",
    '    <OnLaunch HoursBetweenUpdateChecks="24" UpdateBlocksActivation="false" />',
    "    <AutomaticBackgroundTask />",
    "  </UpdateSettings>",
    "</AppInstaller>",
    "",
  ].join("\r\n");
  fs.writeFileSync(path.join(bundleFolder, "NAI-OS.appinstaller"), appInstallerXml);

  // Enforce the "preserve only one single latest build" policy: drop every
  // prior .msix (+ .files.json receipt) in the bundle dir, keeping only the
  // installer we just produced. Deletes the accumulated multi-GB installers so
  // `target/` cannot grow unbounded across version bumps. This NEVER touches
  // the `build/` / `incremental/` caches that make incremental builds fast.
  const pruneScript = path.resolve("scripts/prune-target.ps1");
  try {
    execFileSync(
      "pwsh",
      [
        "-NoProfile",
        "-File",
        pruneScript,
        "-TargetRoot",
        path.resolve("target"),
      ],
      { stdio: "inherit", maxBuffer: 10 * 1024 * 1024 },
    );
  } catch (pruneError) {
    console.error("warning: target prune failed (non-fatal):", pruneError?.toString());
  }
} catch (error) {
  console.error("\n\n", error?.toString());
  process.exit(1);
}
