import { createHash, X509Certificate } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";

interface Dependency {
  file: string;
  name: string;
  version: string;
  sha256: string;
}
export interface FilesBundleManifest {
  schema: number;
  packageName: string;
  packageFamilyName: string;
  publisher: string;
  applicationId: string;
  aumid: string;
  version: string;
  architecture: string;
  package: string;
  packageSha256: string;
  certificate: string;
  certThumbprint: string;
  dependencies: Dependency[];
}
interface NativeReceipt {
  schema: number;
  appVersion: string;
  buildId: string;
  filesBundled: boolean;
  filesVersion: string | null;
  filesPackageSha256: string | null;
  binaries: Record<string, string>;
}

export function isFilesBundled(): boolean {
  return /^(1|true|on|yes)$/i.test((process.env.NAI_BUNDLE_FILES ?? "").trim());
}

const root = fileURLToPath(new URL("../", import.meta.url));
const stage = path.join(root, "src/static/files-app");
const requiredBinaries = ["NAI-OS.exe", "nai-os-service.exe", "sluhk.dll"];
const optionalBinaries = ["nai-os-cli.exe"];
function resolveNativeBinaries(directory: string): string[] {
  return [
    ...requiredBinaries,
    ...optionalBinaries.filter((file) => fs.existsSync(path.join(directory, file))),
  ];
}
let archiveTool: string | undefined;

function basename(value: string): string {
  if (!value || path.basename(value) !== value || /[\\/]/.test(value)) {
    throw new Error(`Invalid Files filename: ${value}`);
  }
  return value;
}
function requiredHash(value: string, label: string): string {
  if (!/^[a-f\d]{64}$/i.test(value ?? "")) throw new Error(`Invalid SHA-256 for ${label}`);
  return value.toLowerCase();
}
export async function hashFile(file: string): Promise<string> {
  const hash = createHash("sha256");
  for await (const chunk of fs.createReadStream(file)) hash.update(chunk);
  return hash.digest("hex");
}
function psJson(script: string, environment: Record<string, string>): unknown {
  const result = spawnSync("pwsh", ["-NoProfile", "-NonInteractive", "-Command", script], {
    windowsHide: true,
    encoding: "utf8",
    env: { ...process.env, ...environment },
    // The installer MSIX is ~5.4 GB; `Get-AuthenticodeSignature` + hashing it
    // under pwsh routinely exceeds the old 2-minute cap on slower NVMe/SMB and
    // falsely aborted otherwise-good deliveries with `spawnSync pwsh ETIMEDOUT`.
    // 10 minutes is a safe bound for large-installer verification.
    timeout: 600000,
  });
  if (result.status !== 0 || result.error) throw new Error(result.error?.message ?? result.stderr);
  return JSON.parse(result.stdout.trim().replace(/^\uFEFF/, ""));
}
function verifySignature(file: string, thumbprint?: string): string {
  const result = psJson(
    "$ErrorActionPreference='Stop'; $s=Get-AuthenticodeSignature -LiteralPath $env:NAI_VERIFY_FILE; @{Status=[string]$s.Status;Thumbprint=$s.SignerCertificate.Thumbprint;Message=$s.StatusMessage} | ConvertTo-Json -Compress",
    { NAI_VERIFY_FILE: file },
  ) as { Status: string; Thumbprint: string; Message: string };
  if (result.Status !== "Valid" || !result.Thumbprint) {
    throw new Error(`Invalid package signature (${result.Status}): ${file}: ${result.Message}`);
  }
  if (thumbprint && result.Thumbprint.toLowerCase() !== thumbprint.toLowerCase()) {
    throw new Error(`Unexpected package signer: ${file}`);
  }
  return result.Thumbprint;
}
function attributes(tag: string): Record<string, string> {
  const result: Record<string, string> = {};
  for (const match of tag.matchAll(/([\w:]+)\s*=\s*(["'])(.*?)\2/gs)) {
    result[match[1]!] = match[3]!.replace(/&quot;/g, '"').replace(/&apos;/g, "'").replace(/&lt;/g, "<").replace(
      /&gt;/g,
      ">",
    ).replace(/&amp;/g, "&");
  }
  return result;
}
function identity(xml: string): Record<string, string> {
  return attributes(/<Identity\b[^>]*>/i.exec(xml)?.[0] ?? "");
}
function versionAtLeast(actual: string, minimum: string): boolean {
  if (!/^\d+\.\d+\.\d+\.\d+$/.test(actual) || !/^\d+\.\d+\.\d+\.\d+$/.test(minimum)) return false;
  const a = actual.split(".").map(Number), b = minimum.split(".").map(Number);
  for (let i = 0; i < 4; ++i) if (a[i] !== b[i]) return a[i]! > b[i]!;
  return true;
}
function sevenZip(): string {
  if (archiveTool) return archiveTool;
  for (
    const candidate of [process.env.NAI_7ZIP, "7z", "C:\\Program Files\\7-Zip\\7z.exe"].filter(Boolean) as string[]
  ) {
    const result = spawnSync(candidate, ["i"], { windowsHide: true, stdio: "ignore", timeout: 10000 });
    if (result.status === 0) return archiveTool = candidate;
  }
  throw new Error("7-Zip is required for installer payload verification");
}
async function archiveEntry(archive: string, entry: string, text: boolean): Promise<string> {
  const child = spawn(sevenZip(), ["x", "-so", "-y", archive, entry], {
    windowsHide: true,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const completion = new Promise<{ code: number | null; error?: Error }>((resolve) => {
    child.once("error", (error) => resolve({ code: null, error }));
    child.once("close", (code) => resolve({ code }));
  });
  let stderr = "", size = 0;
  child.stderr.on("data", (chunk: Buffer) => {
    stderr = (stderr + chunk.toString("utf8")).slice(-8192);
  });
  const hash = createHash("sha256"), chunks: Buffer[] = [];
  const timer = setTimeout(() => child.kill(), 20 * 60 * 1000);
  try {
    for await (const chunk of child.stdout) {
      size += chunk.length;
      if (text) {
        if (size > 1024 * 1024) {
          child.kill();
          throw new Error(`Oversized installer metadata: ${entry}`);
        }
        chunks.push(chunk);
      } else hash.update(chunk);
    }
    const result = await completion;
    if (result.error || result.code !== 0 || size === 0) {
      throw new Error(`Cannot verify ${entry} in ${archive}: ${result.error?.message ?? stderr}`);
    }
    return text ? Buffer.concat(chunks).toString("utf8").replace(/^\uFEFF/, "") : hash.digest("hex");
  } finally {
    clearTimeout(timer);
  }
}

export async function verifyFilesStage(): Promise<FilesBundleManifest | null> {
  if (!isFilesBundled()) {
    return null;
  }
  const manifest = JSON.parse(fs.readFileSync(path.join(stage, "manifest.json"), "utf8")) as FilesBundleManifest;
  if (manifest.schema !== 1 || !/^\d+\.\d+\.\d+\.\d+$/.test(manifest.version)) {
    throw new Error("Invalid Files manifest");
  }
  const files = [{ file: manifest.package, sha256: manifest.packageSha256 }, ...manifest.dependencies];
  if (files.length < 2) throw new Error("Files has no bundled Windows App Runtime dependency");
  for (const item of files) {
    if (await hashFile(path.join(stage, basename(item.file))) !== requiredHash(item.sha256, item.file)) {
      throw new Error(`Files hash mismatch: ${item.file}`);
    }
  }
  const xml = await archiveEntry(path.join(stage, manifest.package), "AppxManifest.xml", true);
  const packageIdentity = identity(xml);
  if (
    packageIdentity.Version !== manifest.version || packageIdentity.Name !== manifest.packageName ||
    packageIdentity.Publisher !== manifest.publisher || packageIdentity.ProcessorArchitecture !== manifest.architecture
  ) {
    throw new Error("Files MSIX identity differs from its staged manifest");
  }
  for (const match of xml.matchAll(/<PackageDependency\b[^>]*>/g)) {
    const required = attributes(match[0]);
    const dependency = manifest.dependencies.find((item) => item.name === required.Name);
    if (!dependency) throw new Error(`Missing declared Files dependency: ${required.Name}`);
    const framework = identity(await archiveEntry(path.join(stage, dependency.file), "AppxManifest.xml", true));
    if (
      framework.Name !== required.Name || framework.Publisher !== required.Publisher ||
      framework.Version !== dependency.version ||
      !versionAtLeast(framework.Version, required.MinVersion!) ||
      ![manifest.architecture, "neutral"].includes(framework.ProcessorArchitecture!)
    ) {
      throw new Error(`Files dependency contract mismatch: ${dependency.file}`);
    }
  }
  const certificate = new X509Certificate(fs.readFileSync(path.join(stage, basename(manifest.certificate))));
  if (certificate.fingerprint.replaceAll(":", "").toLowerCase() !== manifest.certThumbprint.toLowerCase()) {
    throw new Error("Files certificate pin mismatch");
  }
  const catalog = JSON.parse(fs.readFileSync(path.join(root, "src/background/modules/nai/catalog.json"), "utf8"));
  if (catalog.entries?.find((entry: { id: string }) => entry.id === "nai-files")?.version !== manifest.version) {
    throw new Error("Files catalog and staging versions differ");
  }
  verifySignature(path.join(stage, manifest.package), manifest.certThumbprint);
  return manifest;
}

export async function recordNativeBuild(directory: string): Promise<void> {
  directory = path.resolve(directory);
  const files = await verifyFilesStage();
  const filesBundled = files !== null;
  const version = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8")).version as string;
  const provenance = JSON.parse(fs.readFileSync(path.join(directory, "provenance.json"), "utf8"));
  if (
    provenance.profile !== "release" || provenance.tauriMode !== "custom-protocol" ||
    provenance.appVersion !== version ||
    Boolean(provenance.filesBundled) !== filesBundled ||
    (filesBundled &&
      (provenance.filesVersion !== files.version || provenance.filesPackageSha256 !== files.packageSha256))
  ) throw new Error("Native build provenance differs from delivery inputs");
  const mainVersion = psJson(
    "$ErrorActionPreference='Stop'; [Diagnostics.FileVersionInfo]::GetVersionInfo($env:NAI_VERIFY_FILE).ProductVersion | ConvertTo-Json -Compress",
    { NAI_VERIFY_FILE: path.join(directory, "NAI-OS.exe") },
  ) as string;
  if (!mainVersion || mainVersion.split(/[+.-]/).slice(0, 3).join(".") !== version) {
    throw new Error(`Native application version differs: ${mainVersion}`);
  }
  const hashes: Record<string, string> = {};
  for (const file of resolveNativeBinaries(directory)) hashes[file] = await hashFile(path.join(directory, file));
  const receipt: NativeReceipt = {
    schema: 1,
    appVersion: version,
    buildId: provenance.buildId,
    filesBundled,
    filesVersion: files?.version ?? null,
    filesPackageSha256: files?.packageSha256 ?? null,
    binaries: hashes,
  };
  fs.writeFileSync(path.join(directory, "native-inputs.json"), JSON.stringify(receipt, null, 2) + "\n");
  console.info(`[native] recorded successful binary build for NAI OS ${version}`);
}

export async function verifyNativeBuild(directory: string, files: FilesBundleManifest | null): Promise<NativeReceipt> {
  const receipt = JSON.parse(fs.readFileSync(path.join(directory, "native-inputs.json"), "utf8")) as NativeReceipt;
  const version = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8")).version;
  const filesBundled = files !== null;
  if (
    receipt.schema !== 1 || receipt.appVersion !== version || Boolean(receipt.filesBundled) !== filesBundled ||
    (filesBundled && (receipt.filesVersion !== files.version || receipt.filesPackageSha256 !== files.packageSha256))
  ) throw new Error("Missing successful native-build receipt for this delivery");
  for (const file of requiredBinaries) {
    if (!receipt.binaries[file]) {
      throw new Error(`Missing required native binary receipt entry: ${file}`);
    }
  }
  for (const file of Object.keys(receipt.binaries)) {
    if (await hashFile(path.join(directory, file)) !== requiredHash(receipt.binaries[file]!, file)) {
      throw new Error(`Native binary changed after successful build: ${file}`);
    }
  }
  return receipt;
}

export async function verifyFilesInstaller(installer: string, signed = true): Promise<void> {
  installer = path.resolve(installer);
  if (!fs.statSync(installer).isFile()) throw new Error(`Installer missing: ${installer}`);
  const required = await verifyFilesStage();
  if (required) {
    const prefix = "static/files-app/";
    const embedded = JSON.parse(await archiveEntry(installer, prefix + "manifest.json", true)) as FilesBundleManifest;
    for (
      const key of [
        "schema",
        "packageName",
        "packageFamilyName",
        "publisher",
        "applicationId",
        "aumid",
        "version",
        "architecture",
        "package",
        "packageSha256",
        "certificate",
        "certThumbprint",
      ] as const
    ) {
      if (embedded[key] !== required[key]) {
        throw new Error(`Installer Files ${key} mismatch: ${embedded[key]} (required ${required[key]})`);
      }
    }
    if (JSON.stringify(embedded.dependencies) !== JSON.stringify(required.dependencies)) {
      throw new Error("Installer Files dependency manifest differs");
    }
    for (const item of [{ file: required.package, sha256: required.packageSha256 }, ...required.dependencies]) {
      if (await archiveEntry(installer, prefix + basename(item.file), false) !== requiredHash(item.sha256, item.file)) {
        throw new Error(`Installer contains different Files payload bytes: ${item.file}`);
      }
    }
    if (
      await archiveEntry(installer, prefix + required.certificate, false) !==
        await hashFile(path.join(stage, required.certificate))
    ) throw new Error("Installer Files certificate differs");
  }
  const native = await verifyNativeBuild(path.resolve(path.dirname(installer), "../.."), required);
  for (const file of Object.keys(native.binaries)) {
    if (await archiveEntry(installer, file, false) !== native.binaries[file]) {
      throw new Error(`Installer contains stale native binary bytes: ${file}`);
    }
  }
  if (/\.(msix|appx)$/i.test(installer)) {
    const nativeRecord = JSON.parse(await archiveEntry(installer, "native-inputs.json", true));
    const provenance = JSON.parse(await archiveEntry(installer, "provenance.json", true));
    const build = JSON.parse(await archiveEntry(installer, "static/_build-id.json", true));
    const packageIdentity = identity(await archiveEntry(installer, "AppxManifest.xml", true));
    if (
      JSON.stringify(nativeRecord) !== JSON.stringify(native) || provenance.buildId !== native.buildId ||
      build.buildId !== native.buildId || packageIdentity.Version !== `${native.appVersion}.0`
    ) throw new Error("Installer build identities/version are inconsistent");
  }
  const receipt = {
    schema: 1,
    status: signed ? "verified-signed-delivery" : "unsigned-preparation",
    installer,
    installerSha256: await hashFile(installer),
    installerSigner: signed ? verifySignature(installer) : null,
    appVersion: native.appVersion,
    filesBundled: Boolean(required),
    filesVersion: required?.version ?? null,
    filesPackageSha256: required?.packageSha256 ?? null,
    verifiedAt: new Date().toISOString(),
  };
  fs.writeFileSync(
    installer + (signed ? ".files.json" : ".unsigned-payload.json"),
    JSON.stringify(receipt, null, 2) + "\n",
  );
  console.info(
    `[installer] verified ${required ? `Files ${required.version}` : "slim MSIX (Files provisioned separately)"} (${receipt.status}): ${installer}`,
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  try {
    const command = process.argv[2];
    if (command === "--record-native") {
      if (!process.argv[3]) {
        throw new Error("--record-native requires an output directory after successful compilation");
      }
      await recordNativeBuild(process.argv[3]);
    } else if (command === "--stage-only") {
      const manifest = await verifyFilesStage();
      console.info(
        manifest
          ? `[files-app] verified staged Files ${manifest.version}`
          : "[files-app] slim MSIX mode (Files not bundled)",
      );
    } else if (command) await verifyFilesInstaller(command);
    else throw new Error("Pass an installer path, --stage-only, or --record-native <directory>");
  } catch (error) {
    console.error(`FATAL: ${error instanceof Error ? error.message : String(error)}`);
    process.exitCode = 1;
  }
}
