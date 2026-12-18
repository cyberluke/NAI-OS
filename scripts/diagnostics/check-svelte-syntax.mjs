#!/usr/bin/env node
/**
 * Compile one .svelte file with the project's Svelte compiler.
 *
 * A full `svelte-check`/vite build is intentionally NOT required: this catches
 * syntax errors in a component in milliseconds and never touches `dist/` or
 * `target/`.
 *
 * Usage: node scripts/diagnostics/check-svelte-syntax.mjs <file.svelte>...
 */
import { readFileSync } from "node:fs";
import { compile } from "svelte/compiler";

const files = process.argv.slice(2);
if (files.length === 0) {
  console.error("usage: node scripts/diagnostics/check-svelte-syntax.mjs <file.svelte>...");
  process.exit(2);
}

let failed = false;
for (const file of files) {
  try {
    compile(readFileSync(file, "utf8"), {
      generate: "client",
      dev: false,
      filename: file,
    });
    console.log(`OK   ${file}`);
  } catch (error) {
    failed = true;
    console.error(`FAIL ${file}`);
    console.error(error.message);
    if (error.frame) console.error(error.frame);
  }
}
process.exit(failed ? 1 : 0);
