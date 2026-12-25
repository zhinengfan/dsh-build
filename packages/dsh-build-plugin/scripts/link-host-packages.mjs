#!/usr/bin/env node
/**
 * Relink the DSH host packages this bundle consumes.
 *
 * WHY THIS EXISTS
 * ---------------
 * This bundle runs IN-PROCESS inside the `dsh` host process. Every
 * `@deepseek-ai/*` package it imports must therefore be the SAME module
 * instance the host loaded — service classes, branded ids and the
 * `KNOWN_SESSION_EVENT_TYPES` registry all rely on instance identity — and the
 * compile-time contract must come from the same install the host runs.
 *
 * So the bundle deliberately does NOT install its own copies. Instead:
 *   - `package.json` declares them as OPTIONAL `peerDependencies` pinned to the
 *     exact host version (declaration === reality), and
 *   - `pnpm-workspace.yaml` sets `autoInstallPeers: false` so pnpm never
 *     replaces them with a second, divergent copy, and
 *   - `tsconfig.json` `paths` resolves the same packages for `tsc`, and
 *   - `node_modules/@deepseek-ai/*` entries are SYMLINKS into the project
 *     `dsh` install, which is what Node resolves at runtime (`pnpm test`).
 *
 * `node_modules` is gitignored and pnpm prunes foreign entries on a real
 * install, so a fresh checkout has no host links: run this script after
 * `pnpm install`. It is idempotent and safe to re-run. Before linking, every
 * declared peer's version is checked against the package.json at its resolved
 * location in the host install; any disagreement fails closed.
 *
 * Authority for the pin + this mechanism: docs/Reference/01-source-ledger.md
 * ("本机 host 绑定与运行基线").
 *
 * Usage: node scripts/link-host-packages.mjs   (or: pnpm link:host)
 */
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
} from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { resolveHostInstall } from '../../../scripts/lib/host-install.mjs';

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const manifestText = readFileSync(join(packageRoot, 'package.json'), 'utf8');
const manifest = JSON.parse(manifestText);
// A file: install copies the bundle into the profile. Node can then find a
// hoisted transitive dependency before the Host fallback, even at the same version.
const [mode, profilePlugin, ...extra] = process.argv.slice(2);
if (extra.length || (mode !== undefined && (!['--profile', '--check-profile'].includes(mode) || !profilePlugin))) {
  throw new Error('usage: link-host-packages.mjs [--profile|--check-profile <installed plugin>]');
}
const targetRoot = profilePlugin ? realpathSync(profilePlugin) : packageRoot;
if (profilePlugin) {
  const artifactDir = resolve(packageRoot, '../../.artifacts');
  if (targetRoot !== packageRoot && !targetRoot.startsWith(artifactDir + '/')) {
    throw new Error('installed plugin must belong to this checkout');
  }
  if (readFileSync(join(targetRoot, 'package.json'), 'utf8') !== manifestText) {
    throw new Error('profile dependencies differ from the plugin manifest');
  }
  for (const directory of ['node_modules', 'node_modules/@deepseek-ai']) {
    if (lstatSync(join(targetRoot, directory), { throwIfNoEntry: false })?.isSymbolicLink()) {
      throw new Error(`refusing to manage profile peer links through a linked ${directory}`);
    }
  }
}
const checkOnly = mode === '--check-profile';
const peers = Object.keys(manifest.peerDependencies ?? {});
if (peers.length === 0) {
  console.error('link-host-packages: package.json declares no peerDependencies — nothing to link.');
  process.exit(1);
}

/** The pinned host version every `@deepseek-ai/dsh-*` peer must agree on. */
const expectedHostVersion = manifest.peerDependencies['@deepseek-ai/dsh-session'];

const hostRoot = resolveHostInstall();
const hostRequire = createRequire(join(hostRoot, 'package.json'));
const hostVersion = JSON.parse(readFileSync(join(hostRoot, 'package.json'), 'utf8')).version;

const problems = [];
const linked = [];
const skipped = [];

for (const peer of peers) {
  const isDshHostPackage = peer.startsWith('@deepseek-ai/dsh-');
  if (isDshHostPackage && expectedHostVersion !== undefined && hostVersion !== expectedHostVersion) {
    problems.push(
      `${peer}: project dsh is ${hostVersion} but package.json peers pin ${expectedHostVersion} — ` +
        'align the declaration (package.json peerDependencies) or install the pinned host first.',
    );
    break;
  }
  let source;
  try {
    source = dirname(hostRequire.resolve(peer + '/package.json'));
  } catch {
    problems.push(`${peer}: cannot resolve this peer from ${hostRoot}`);
    continue;
  }
  // The fail-closed gate covers EVERY declared peer, not just the `dsh-*`
  // ones: compare the declared pin against the version actually present at
  // the peer's resolved location in the host install (read, never assumed) —
  // cordis and schemastery moved across repins too.
  const declared = manifest.peerDependencies[peer];
  const sourceManifestPath = join(source, 'package.json');
  let resolvedVersion;
  try {
    resolvedVersion = JSON.parse(readFileSync(sourceManifestPath, 'utf8')).version;
  } catch {
    problems.push(`${peer}: no readable package.json in the host install (${sourceManifestPath})`);
    continue;
  }
  if (resolvedVersion !== declared) {
    problems.push(
      `${peer}: host install provides ${resolvedVersion} but package.json pins ${declared} — ` +
        'align the declaration (package.json peerDependencies) or install the pinned host first.',
    );
    continue;
  }
  const target = join(targetRoot, 'node_modules', ...peer.split('/'));
  const existing = lstatSync(target, { throwIfNoEntry: false });
  if (existing?.isSymbolicLink() && existsSync(target) && realpathSync(target) === realpathSync(source)) {
    skipped.push(peer);
    continue;
  }
  if (checkOnly) {
    problems.push(`${peer}: profile binding differs; rerun link-host-packages.mjs --profile with the installed plugin path`);
    continue;
  }
  mkdirSync(dirname(target), { recursive: true });
  if (existing !== undefined) {
    // A pnpm-installed copy (or a link to a stale host) must go: a second copy
    // is exactly the divergence this mechanism exists to prevent.
    rmSync(target, { recursive: true, force: true });
  }
  symlinkSync(realpathSync(source), target, 'dir');
  linked.push(peer);
}

if (problems.length > 0) {
  console.error(`link-host-packages: refusing to continue — host install ${hostRoot} (dsh ${hostVersion})`);
  for (const problem of problems) console.error(`  - ${problem}`);
  process.exit(1);
}

if (checkOnly) process.exit(0);
console.log(`link-host-packages: host ${hostRoot} (dsh ${hostVersion})`);
console.log(`  linked ${linked.length}, already correct ${skipped.length}, total peers ${peers.length}`);
if (linked.length > 0) console.log(`  new: ${linked.join(', ')}`);
