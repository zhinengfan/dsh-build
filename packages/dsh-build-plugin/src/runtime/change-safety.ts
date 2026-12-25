import { execFile } from 'node:child_process';
import { lstat, realpath } from 'node:fs/promises';
import { dirname, relative, resolve } from 'node:path';
import { promisify } from 'node:util';
import { sanitizedGitEnv } from './repo-identity.js';

export const maxDiffBytes = 2 * 1024 * 1024;
const exec = promisify(execFile);
export async function gitChanges(cwd: string, args: string[], signal?: AbortSignal) {
  const { stdout } = await exec('git', ['--no-optional-locks', '--literal-pathspecs', ...args], {
    cwd, signal, timeout: 5000, maxBuffer: maxDiffBytes, env: sanitizedGitEnv(process.env),
  });
  return stdout;
}

export function missing(error: unknown) {
  return error instanceof Error && 'code' in error && error.code === 'ENOENT';
}

// A deleted diff may have lost its parent directories. Never treat a dangling link as deleted.
export async function canonicalDiff(
  path: string,
  fs: { lstat(path: string): Promise<unknown>; realpath(path: string): Promise<string> } = { lstat, realpath },
): Promise<string> {
  let ancestor = path;
  while (true) {
    try {
      await fs.lstat(ancestor);
      break;
    } catch (error) {
      if (!missing(error) || dirname(ancestor) === ancestor) throw error;
      ancestor = dirname(ancestor);
    }
  }
  return resolve(await fs.realpath(ancestor), relative(ancestor, path));
}

export function cleanDisplayText(value: string) {
  return value.replace(/[\p{Cc}\p{Bidi_Control}\u2028\u2029]/gu, '�');
}

export function canPreviewPath(file: { path: string; binary?: boolean; oversized?: boolean }) {
  return !file.binary && !file.oversized
    && !/(^|\/)(\.env.*|\.npmrc|\.netrc|id_(rsa|ed25519|ecdsa|dsa)|credentials(?:\.json)?|.*\.(pem|key|p12|pfx))$/iu.test(file.path);
}

export function isSensitivePreviewLine(line: string) {
  return /-----BEGIN .*PRIVATE KEY-----|(?:password|secret|token|api[_-]?key)["']?\s*[:=]|authorization:\s*bearer/iu.test(line);
}
