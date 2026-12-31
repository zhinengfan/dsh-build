import { createRequire } from 'node:module';
import { lstatSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Logger } from '@deepseek-ai/cordis';
import type { BoundWindow, NativeBinding, PresentationEvent } from './types.js';

const require = createRequire(import.meta.url);
const { version, files }: { version: string; files: unknown } = require('@dsh-build/tui/package.json');

type NativeArch = 'arm64' | 'x64';
type NativeTarget = `darwin-${NativeArch}` | `linux-${NativeArch}-gnu`;
type NativeErrorCode = 'E_NATIVE_UNSUPPORTED' | 'E_NATIVE_LIBC' | 'E_NATIVE_NOT_SHIPPED'
  | 'E_NATIVE_MISSING' | 'E_NATIVE_UNSAFE' | 'E_NATIVE_DLOPEN' | 'E_NATIVE_EXPORTS' | 'E_NATIVE_PROTOCOL';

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

export const BRIDGE_PROTOCOL_VERSION = 1;

export type NativeAddon = Omit<NativeBinding, 'startTui' | 'pushEvents'> & {
  bridgeProtocolVersion(): number;
  startTui(options: Parameters<NativeBinding['startTui']>[0] & { protocolVersion: number }): void;
  pushEvents(events: PresentationEvent[], frame: { protocolVersion: number; frameNo: number; target: BoundWindow }): void;
};

function checkExports(binding: unknown, target: string): asserts binding is NativeAddon {
  const missing = ['startTui', 'pushEvents', 'dispose'].filter(fn =>
    binding === null || typeof binding !== 'object' || typeof Reflect.get(binding, fn) !== 'function');
  if (missing.length) throw new NativeLoadError('E_NATIVE_EXPORTS', target, `Missing functions: ${missing.join(', ')}`);
  if (!binding || typeof binding !== 'object' || !('bridgeProtocolVersion' in binding)
    || typeof binding.bridgeProtocolVersion !== 'function' || binding.bridgeProtocolVersion() !== BRIDGE_PROTOCOL_VERSION) {
    throw new NativeLoadError('E_NATIVE_PROTOCOL', target, 'Bridge protocol mismatch');
  }
}

function announcedWindow(events: PresentationEvent[]): BoundWindow | undefined {
  const event = events[0];
  if (event?.kind !== 'session_reset' && event?.kind !== 'chat_start') return;
  const value = event.payload;
  if (!value || typeof value !== 'object' || Array.isArray(value)
    || typeof value.sessionId !== 'string' || !value.sessionId || event.sessionId !== value.sessionId
    || typeof value.instance !== 'string' || !value.instance
    || typeof value.generation !== 'number' || !Number.isSafeInteger(value.generation) || value.generation < 0) {
    throw new Error('Invalid bridge target');
  }
  return { sessionId: value.sessionId, instance: value.instance, generation: value.generation };
}

/** Validate the addon before boot opens any host session. Advance the local
 * cursor only after the native side has accepted the whole frame. */
export function connectNative(binding: unknown, target: string): NativeBinding {
  checkExports(binding, target);
  let current: BoundWindow | undefined;
  let frameNo = 0;
  return {
    ...binding,
    startTui(options) {
      const initial = announcedWindow(options.initialEvents);
      binding.startTui({ ...options, protocolVersion: BRIDGE_PROTOCOL_VERSION });
      current = initial;
      frameNo = 0;
    },
    pushEvents(events) {
      const next = announcedWindow(events) ?? current;
      if (!next) throw new Error('Missing bridge target');
      binding.pushEvents(events, { protocolVersion: BRIDGE_PROTOCOL_VERSION, frameNo: frameNo + 1, target: next });
      current = next;
      frameNo++;
    },
    dispose() {
      current = undefined;
      binding.dispose();
    },
  };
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
  const native = connectNative(binding, target);
  logger.info(`[dsh-build-tui] Loaded ${label}`);
  return native;
}
