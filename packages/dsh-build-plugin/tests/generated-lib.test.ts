import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { test } from 'node:test';

function inventory(dir: string): string[] {
  const files: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true, recursive: true })) {
    if (entry.isDirectory()) continue;
    assert.ok(entry.isFile(), `unexpected entry: ${entry.name}`);
    files.push(join(entry.parentPath, entry.name).slice(dir.length + 1));
  }
  return files.sort();
}

test('tracked lib matches a clean plugin build, including maps, declarations and notices', () => {
  const artifacts = resolve('../../.artifacts');
  mkdirSync(artifacts, { recursive: true });
  const root = mkdtempSync(join(artifacts, 'check-lib-'));
  try {
    const plugin = join(root, 'packages/dsh-build-plugin');
    mkdirSync(plugin, { recursive: true });
    for (const name of ['package.json', 'tsconfig.json', 'src', 'scripts']) {
      cpSync(name, join(plugin, name), { recursive: true });
    }
    for (const name of ['.nvmrc', 'NOTICE', 'LICENSE', 'crates/dsh-build-tui/licenses']) {
      cpSync(resolve('../..', name), join(root, name), { recursive: true });
    }
    mkdirSync(join(root, 'scripts'));
    symlinkSync(resolve('../../scripts/host'), join(root, 'scripts/host'));
    symlinkSync(resolve('node_modules'), join(plugin, 'node_modules'));
    const { scripts } = JSON.parse(readFileSync('package.json', 'utf8'));
    execFileSync('/bin/sh', ['-ec', scripts.build], {
      cwd: plugin,
      env: { HOME: process.env.HOME, TMPDIR: process.env.TMPDIR, PATH: `${resolve('node_modules/.bin')}:${process.env.PATH}` },
    });
    const expected = join(plugin, 'lib');
    const actual = resolve('lib');
    const paths = inventory(expected);
    assert.deepEqual(inventory(actual), paths, 'lib file list differs from clean build');
    for (const path of paths) {
      assert.ok(readFileSync(join(actual, path)).equals(readFileSync(join(expected, path))),
        `lib/${path} differs from clean build; run pnpm build`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
