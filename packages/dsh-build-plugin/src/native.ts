import { createRequire } from 'node:module';
import { lstatSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Logger } from '@deepseek-ai/cordis';
import type { NativeBinding } from './types.js';

const require = createRequire(import.meta.url);
const { version, files }: { version: string; files: unknown } = require('@dsh-build/tui/package.json');

type NativeArch = 'arm64' | 'x64';
type NativeTarget = `darwin-${NativeArch}` | `linux-${NativeArch}-gnu`;
type NativeErrorCode = 'E_NATIVE_UNSUPPORTED' | 'E_NATIVE_LIBC' | 'E_NATIVE_NOT_SHIPPED'
  | 'E_NATIVE_MISSING' | 'E_NATIVE_UNSAFE' | 'E_NATIVE_DLOPEN' | 'E_NATIVE_EXPORTS';

export class NativeLoadError extends Error {
  constructor(readonly code: NativeErrorCode, target: string, reason: string) {
    super(`${code} (${target}): ${reason}. Reinstall @dsh-build/tui@${version} on a supported system.`);
  }
}

export function resolveNativeTarget({ platform, arch, glibcVersionRuntime }: {
  platform: string; arch: string; glibcVersionRuntime?: unknown;
}): NativeTarget {
  if ((platform !== 'darwin' && platform !== 'linux') || (arch !== 'arm64' && arch !== 'x64')) {
    throw new NativeLoadError('E_NATIVE_UNSUPPORTED', `${platform}-${arch}`, 'Unsupported Node platform or architecture');
  }
  if (platform === 'darwin') return `darwin-${arch}`;

  const target: NativeTarget = `linux-${arch}-gnu`;
  const match = typeof glibcVersionRuntime === 'string' ? /^(\d+)\.(\d+)$/.exec(glibcVersionRuntime) : null;
  const major = Number(match?.[1]);
  const minor = Number(match?.[2]);
  if (!Number.isSafeInteger(major) || !Number.isSafeInteger(minor)) {
    throw new NativeLoadError('E_NATIVE_LIBC', target, 'Cannot verify runtime glibc 2.36 or newer');
  }
  if (major < 2 || (major === 2 && minor < 36)) {
    throw new NativeLoadError('E_NATIVE_LIBC', target, 'Runtime glibc 2.36 or newer is required');
  }
  return target;
}

function runtimeGlibc(): unknown {
  try {
    const report: { header?: { glibcVersionRuntime?: unknown } } = process.report?.getReport();
    return report?.header?.glibcVersionRuntime;
  } catch {
    return undefined;
  }
}

function currentTarget(): NativeTarget {
  const { platform, arch } = process;
  return resolveNativeTarget({ platform, arch, glibcVersionRuntime: platform === 'linux' ? runtimeGlibc() : undefined });
}

export function expectedArtifactName(target = currentTarget()): string {
  return `dsh_build_tui.${target}.node`;
}

export function findNativeArtifact(dir: string, target = currentTarget()): string {
  const file = join(dir, expectedArtifactName(target));
  let safe: boolean;
  try {
    safe = lstatSync(dir).isDirectory() && lstatSync(file).isFile();
  } catch {
    throw new NativeLoadError('E_NATIVE_MISSING', target, 'Native binding is missing or inaccessible');
  }
  if (!safe) throw new NativeLoadError('E_NATIVE_UNSAFE', target, 'Expected a regular file and directory without symlinks');
  return file;
}

function checkExports(binding: unknown, target: NativeTarget): asserts binding is NativeBinding {
  const missing = ['startTui', 'pushEvents', 'dispose'].filter(fn =>
    binding === null || typeof binding !== 'object' || typeof Reflect.get(binding, fn) !== 'function');
  if (missing.length) throw new NativeLoadError('E_NATIVE_EXPORTS', target, `Missing functions: ${missing.join(', ')}`);
}

export function loadNativeBinding(logger: Pick<Logger, 'info'>): NativeBinding {
  const target = currentTarget();
  const label = `native/${expectedArtifactName(target)}`;
  if (!Array.isArray(files) || !files.includes(label)) {
    throw new NativeLoadError('E_NATIVE_NOT_SHIPPED', target, 'This package does not ship the requested binding');
  }
  const artifact = findNativeArtifact(fileURLToPath(new URL('../native', import.meta.url)), target);
  let binding: unknown;
  try {
    binding = require(artifact);
  } catch {
    throw new NativeLoadError('E_NATIVE_DLOPEN', target, 'Cannot load native binding. Check architecture and signature');
  }
  checkExports(binding, target);
  logger.info(`[dsh-build-tui] Loaded ${label}`);
  return binding;
}
