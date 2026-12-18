#!/usr/bin/env node
/**
 * Syntax-check one .ts file with the project's TypeScript compiler.
 *
 * `transpileModule` parses the file without resolving imports, so it is a
 * fast syntax gate (no `tsc` project build, no emitted output). Type errors
 * are still covered by the delivery's normal `type-check` lane.
 *
 * Usage: node scripts/diagnostics/check-ts-syntax.mjs <file.ts>...
 */
import { readFileSync } from "node:fs";
import ts from "typescript";

const files = process.argv.slice(2);
if (files.length === 0) {
  console.error("usage: node scripts/diagnostics/check-ts-syntax.mjs <file.ts>...");
  process.exit(2);
}

let failed = false;
for (const file of files) {
  const result = ts.transpileModule(readFileSync(file, "utf8"), {
    fileName: file,
    reportDiagnostics: true,
    compilerOptions: {
      module: ts.ModuleKind.ESNext,
      target: ts.ScriptTarget.ES2022,
    },
  });
  const errors = (result.diagnostics ?? []).filter(
    (diagnostic) => diagnostic.category === ts.DiagnosticCategory.Error,
  );
  if (errors.length === 0) {
    console.log(`OK   ${file}`);
    continue;
  }
  failed = true;
  console.error(`FAIL ${file}`);
  for (const error of errors) {
    const message = ts.flattenDiagnosticMessageText(error.messageText, "\n");
    console.error(`  TS${error.code}: ${message}`);
  }
}
process.exit(failed ? 1 : 0);
