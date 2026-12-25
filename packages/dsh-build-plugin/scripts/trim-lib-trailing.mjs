/**
 * Post-build hygiene: tsc emits trailing whitespace in a few generated
 * union-declaration lines (e.g. `export type TuiAction = ` and comment-suffixed
 * `}), ` lines). The repo contract requires `git diff --check` to stay clean,
 * so strip trailing whitespace from every generated file under lib/ — only
 * rewriting files whose content actually changes.
 */
import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const libDir = join(fileURLToPath(new URL('.', import.meta.url)), '..', 'lib');

let trimmed = 0;
let checked = 0;

function walk(dir) {
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) {
      walk(path);
      continue;
    }
    if (!/\.(js|d\.ts|js\.map|d\.ts\.map)$/.test(entry)) continue;
    checked += 1;
    const before = readFileSync(path, 'utf8');
    const after = before.replace(/[ \t]+$/gm, '');
    if (after !== before) {
      writeFileSync(path, after, 'utf8');
      trimmed += 1;
    }
  }
}

walk(libDir);
console.log(`trim-lib-trailing: checked ${checked} files, trimmed ${trimmed}`);
