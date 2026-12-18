#!/usr/bin/env node
/**
 * NAI OS render-safety lint (deterministic, AST-based, runs BEFORE any build).
 *
 * Catches the class of runtime crash that broke the General settings tab:
 *
 *   "Something went wrong rendering settings"
 *   "TypeError: Cannot read properties of undefined (reading 'r')"
 *
 * Root cause (2026-11): `libs/core/src/system_state/ui_colors.ts`'s Color
 * constructor did `this.r = obj.r`, while `Colors.tsx` built
 * `new Color(uiColors.value.accent)` from `uiColors.value`, which boots as `{}`
 * in `state/system.ts` until the async `SystemGetColors` resolves.
 * `uiColors.value.accent` was `undefined`, so the constructor dereferenced `.r`
 * off it and the whole General tab hit the render error boundary on first open.
 *
 * This gate statically flags that pattern: a **non-optional property access
 * rooted in a reactive `.value` that can be empty/undefined during render**,
 * when the root is not guarded by optional chaining (`?.`) or a nullish guard
 * (`??`, `if (...)` / `&&`) in the same function.
 *
 * Deterministic by construction:
 *  - operates on the TypeScript AST of the exact committed source (no build,
 *    no dev server, no ordering/nondeterminism);
 *  - pulls `typescript` straight from node_modules (an always-present dep).
 *
 * Usage:
 *   node scripts/lint-render-safety.mjs                 # settings + dialog
 *   node scripts/lint-render-safety.mjs --all           # src/ui + libs/core TS
 *   node scripts/lint-render-safety.mjs --files a.ts,b.tsx
 *   node scripts/lint-render-safety.mjs --fix-hint
 *
 * Exit 0 = clean, 1 = findings, 2 = usage error.
 *
 * This is a lint / gate, not a proof. A clean run does NOT replace `npm run
 * type-check` or runtime verification; it is a cheap deterministic pre-check for
 * before CTO-authorized builds / `cargo check`.
 */

import { readFileSync } from "node:fs";
import { globSync } from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

const ROOT = path.resolve(import.meta.dirname, "..");
const require = createRequire(import.meta.url);
const ts = require(path.join(ROOT, "node_modules", "typescript", "lib", "typescript.js"));

// ── Reactive root detection ────────────────────────────────────────────────
// A binding is "possibly-empty reactive" when it is created by one of these
// factories (the value can be unset until an async source resolves) or its name
// matches an app-level reactive state known to boot empty.
//
// `computed(...)` / `derive(...)` / `useComputed(...)` are deliberately NOT
// included: they evaluate synchronously to whatever the inner function returns,
// so reading `.value` off them can never throw by itself. Only the async-backed
// / mutable reactives below are "possibly empty at read time".
const ASYNC_REACTIVE_FACTORY_PREFIXES = [
  "lazySignal(",
  "signal(",
  "signalFromMirror(",
];

// Well-known app-level reactive values that boot empty in the settings state
// boot (state/system.ts, state/session.ts). Listed explicitly because they are
// imported across files, so the consuming site ("Colors.tsx -> uiColors.value")
// is where the crash was — factory detection sees only the declaring file.
const KNOWN_EMPTY_REACTIVE_NAMES = ["uiColors", "session"];

function isAsyncReactiveFactoryCallText(text) {
  return ASYNC_REACTIVE_FACTORY_PREFIXES.some((p) => text.startsWith(p));
}

function looksReactiveByName(name) {
  return (
    /Signal$/i.test(name) ||
    /signal$/i.test(name) ||
    /Store$/i.test(name) ||
    /store$/i.test(name) ||
    KNOWN_EMPTY_REACTIVE_NAMES.includes(name)
  );
}

function main() {
  const args = process.argv.slice(2);
  const fixHint = args.includes("--fix-hint");
  let files;
  if (args.includes("--all")) {
    files = globSync("src/ui/**/*.{ts,tsx}", { cwd: ROOT, absolute: true }).concat(
      globSync("libs/core/src/**/*.ts", { cwd: ROOT, absolute: true }),
    );
  } else if (args.includes("--files")) {
    const i = args.indexOf("--files");
    const list = args[i + 1];
    if (!list) {
      console.error("--files requires a comma-separated list");
      process.exit(2);
    }
    files = list.split(",").map((f) => path.resolve(ROOT, f));
  } else {
    files = globSync("src/ui/react/{settings,dialog}/**/*.{ts,tsx}", {
      cwd: ROOT,
      absolute: true,
    });
  }
  files.sort();

  const problems = new Map(); // key -> {rel,line,text}

  function add(rel, line, text) {
    const key = `${rel}:${line}`;
    if (!problems.has(key)) problems.set(key, { rel, line, text });
  }

  for (const file of files) {
    const rel = path.relative(ROOT, file).replaceAll("\\", "/");
    let src;
    try {
      src = readFileSync(file, "utf8");
    } catch {
      continue;
    }
    let sf;
    try {
      sf = ts.createSourceFile(file, src, ts.ScriptTarget.ESNext, true, ts.ScriptKind.TSX);
    } catch {
      continue;
    }

    // Reactive bindings declared in THIS file (deterministic local view).
    // `awaitedInit` = bindings whose factory result is `await X.init()`-ed at
    // module top level, so `.value` is guaranteed populated before any render.
    const reactiveNames = new Set();
    const awaitedInit = new Set();
    const srcText = sf.text;
    sf.forEachChild(function collect(n) {
      n.forEachChild(collect);
      if (ts.isVariableDeclaration(n) && ts.isIdentifier(n.name) && n.initializer) {
        const nm = n.name.text;
        const initText = n.initializer.getText(sf);
        if (isAsyncReactiveFactoryCallText(initText) || looksReactiveByName(nm)) {
          reactiveNames.add(nm);
        }
        // Pattern: `X.value = ...` seed OR `await X.init()` — both guarantee a
        // value at read time. Scan the module text for `await X.init()`.
        if (new RegExp(`\\bawait\\s+${nm}\\.init\\(`).test(srcText)) {
          awaitedInit.add(nm);
        }
      }
    });

    // Guard-suppression: for a flagged root `X.value.field` at position P in a
    // given function body, suppress if the READ ITSELF (`X.value.field`) or the
    // root (`X.value`) is nullish-guarded earlier in the same body — as the left
    // operand of `??`, an `if (!...)/if (...)`, or the left operand of `&&`.
    // This keeps deterministic (textual order) and lets idiomatic
    // `settings.value.performanceMode ?? fallback` and `x.value?.field` pass.
    const isNullishGuarded = (body, rootValueText, readText, uptoPos) => {
      let guarded = false;
      function walk(n) {
        if (guarded || n.pos >= uptoPos) return;
        if (ts.isBinaryExpression(n)) {
          const op = n.operatorToken.kind;
          if (op === ts.SyntaxKind.QuestionQuestionToken || op === ts.SyntaxKind.AmpersandAmpersandToken) {
            const lft = n.left.getText(sf).trim();
            if (lft === rootValueText || lft === readText) {
              guarded = true;
              return;
            }
          }
        } else if (ts.isIfStatement(n)) {
          const cond = n.expression.getText(sf).trim();
          if (
            cond === `!${rootValueText}` || cond === rootValueText ||
            cond === `!${readText}` || cond === readText
          ) {
            guarded = true;
            return;
          }
        }
        n.forEachChild(walk);
      }
      walk(body);
      return guarded;
    };

    const checkBody = (body, rel) => {
      // collect flagged reads in this body
      const hit = [];
      function scan(n) {
        if (ts.isPropertyAccessExpression(n)) {
          const text = n.getText(sf);
          const m = /^([A-Za-z_$][\w$]*)\.value\.[A-Za-z_$]/.exec(text);
          if (
            m &&
            (reactiveNames.has(m[1]) || KNOWN_EMPTY_REACTIVE_NAMES.includes(m[1]))
          ) {
            hit.push({ pos: n.getStart(sf), text });
          }
        } else if (
          n.kind === ts.SyntaxKind.ConstructorType ||
          n.kind === ts.SyntaxKind.InterfaceDeclaration ||
          n.kind === ts.SyntaxKind.TypeDeclaration
        ) {
          return; // skip type positions
        }
        n.forEachChild(scan);
      }
      scan(body);

      for (const h of hit) {
        const rootMatch = /^([A-Za-z_$][\w$]*)\.value/.exec(h.text);
        const rootValue = rootMatch[1] + ".value";
        const rootName = rootMatch[1];
        // skip optional-chained reads: `X.value?.field` text is `X.value?.field`
        if (h.text.includes("?.")) continue;
        // Skipped: a lazySignal that is `await X.init()`-ed at module top level
        // is guaranteed populated before any render reads it.
        if (awaitedInit.has(rootName)) continue;
        if (isNullishGuarded(body, rootValue, h.text, h.pos)) continue;
        const line = sf.getLineAndCharacterOfPosition(h.pos).line + 1;
        add(rel, line, h.text);
      }
    };

    // Recurse all function-like bodies.
    const visit = (n) => {
      if (
        ts.isArrowFunction(n) ||
        ts.isFunctionDeclaration(n) ||
        ts.isFunctionExpression(n) ||
        ts.isMethodDeclaration(n) ||
        ts.isPropertyAssignment(n) // `key: () => ...` / object getter renderers
      ) {
        const body = n.body;
        if (body) {
          checkBody(body, rel);
        }
      }
      n.forEachChild(visit);
    };
    visit(sf);
  }

  const sorted = [...problems.values()].sort((a, b) => a.rel === b.rel ? a.line - b.line : a.rel.localeCompare(b.rel));

  if (sorted.length > 0) {
    console.error("NAI OS render-safety lint FAILED:");
    for (const p of sorted) {
      let msg =
        `  [reactive-deref] ${p.rel}:${p.line} — non-optional read of reactive \`${p.text}\` in a render body. `;
      msg +=
        "The value may be undefined until its async source resolves. Guard it (`?.` / early-return) or seed a complete default.";
      if (fixHint) msg += " Use `X.value?.field` or `const v = X.value; if (!v) return null;`.";
      console.error(msg);
    }
    console.error(
      "\nFix: guard the read with optional chaining or a nullish check BEFORE dereferencing," +
        "\nor seed the reactive with a complete default (see state/system.ts uiColors -> {}).",
    );
    process.exit(1);
  }
  console.log(`render-safety lint OK (${files.length} files)`);
}

main();
