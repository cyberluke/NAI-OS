import process from "node:process";
import yargs from "yargs";
import { hideBin } from "yargs/helpers";
import { buildSplitPackages, SPLIT_PACKAGES } from "./build/packages.ts";

async function main() {
  const argv = await yargs(hideBin(process.argv))
    .option("id", {
      type: "string",
      description: `Package ID to build (${SPLIT_PACKAGES.map((p) => p.id).join(", ")})`,
    })
    .option("out", {
      type: "string",
      default: "target/packages",
      description: "Output directory for .nai-pkg archives and packages-index.json",
    })
    .option("pkg-version", {
      type: "string",
      description: "Override component package version (defaults to package.json version)",
    })
    .option("min-core-version", {
      type: "string",
      description: "Minimum NAI OS core version required",
    })
    .option("skip-build", {
      type: "boolean",
      default: false,
      description: "Package existing dist/ files without rebuilding UI bundles",
    })
    .option("dev", {
      type: "boolean",
      default: false,
      description: "Build non-minified dev UI bundles instead of production",
    })
    .option("index-base-url", {
      type: "string",
      default: "",
      description: "Base download URL for packages-index.json entries (empty = local absolute paths)",
    })
    .option("channel", {
      type: "string",
      default: "release",
      description: "Index channel label",
    })
    .parse();

  const ids = argv.id
    ? argv.id
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean)
    : undefined;

  await buildSplitPackages({
    ids,
    outDir: argv.out,
    version: argv["pkg-version"],
    minCoreVersion: argv["min-core-version"],
    skipBuild: argv["skip-build"],
    isProd: !argv.dev,
    indexBaseUrl: argv["index-base-url"],
    channel: argv.channel,
  });
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
