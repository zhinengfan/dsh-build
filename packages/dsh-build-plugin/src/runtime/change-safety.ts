import { execFile } from 'node:child_process';
import { constants } from 'node:fs';
import { access, lstat, realpath, stat } from 'node:fs/promises';
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path';
import { promisify } from 'node:util';
import { diagnosticLimit, sensitiveDiagnostic } from './model-diagnostics.js';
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

export function inside(root: string, path: string) {
  const rel = relative(root, path);
  return !!rel && !isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + sep);
}

export interface FileChecks {
  stat(path: string): Promise<{ isFile(): boolean; dev?: number; ino?: number; size?: number }>;
  lstat(path: string): Promise<unknown>;
  realpath(path: string): Promise<string>;
  access(path: string, mode: number): Promise<void>;
}

// A deleted diff may have lost its parent directories. Never treat a dangling link as deleted.
export async function canonicalDiff(
  path: string,
  fs: Pick<FileChecks, 'lstat' | 'realpath'> = { lstat, realpath },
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

/** Only a deleted Git entry may have no current file. Verify actual read access, not a mode guess. */
export async function inspectChangeFile(
  path: string, root: string, allowDeleted: boolean,
  fs: FileChecks = { lstat, realpath, stat, access },
) {
  if (!root || !isAbsolute(root) || !inside(root, path)) return { issue: 'outside' as const };
  const target = allowDeleted ? await canonicalDiff(path, fs) : await fs.realpath(path);
  if (!inside(root, target)) return { issue: 'outside' as const };
  const info = await fs.stat(target).catch(error => {
    if (!allowDeleted || !missing(error)) throw error;
  });
  if (info) {
    if (!info.isFile()) return { issue: 'notFile' as const };
    await fs.access(target, constants.R_OK);
  }
  return { target, info };
}

export type PreviewIssue = 'binary' | 'oversized' | 'restricted' | 'incomplete' | 'released' | 'no-git' | 'no-text';
export type ChangePreview = { lines: string[]; unavailable?: PreviewIssue };

export function unavailable(reason: PreviewIssue): ChangePreview {
  return { lines: [], unavailable: reason };
}

export function cleanDisplayText(value: string) {
  return value.replace(/[\p{Cc}\p{Cf}\p{Bidi_Control}\u2028\u2029]/gu, '�');
}

export function previewIssue(file: { path: string; binary?: boolean; oversized?: boolean }): PreviewIssue | undefined {
  if (file.binary) return 'binary';
  if (file.oversized || file.path.length > diagnosticLimit) return 'oversized';
  if (/(?:^|\/)(?:\.npmrc|\.netrc|id_(?:rsa|ed25519|ecdsa|dsa)|\.?credentials(?:\.(?:json|ya?ml))?)$/iu.test(file.path)
    || /\.(?:pem|key|p12|pfx)$/iu.test(file.path)
    || /(?:^|\/)(?:\.env|(?:\.git|\.ssh)(?:\/|$))/iu.test(file.path)) return 'restricted';
}

export const previewBudget = 64 * 1024;
export const isSensitivePreviewLine = sensitiveDiagnostic;

export function previewAllowed(hunks: readonly { lines: readonly string[] }[]): boolean {
  let remaining = previewBudget;
  for (const { lines } of hunks) {
    remaining -= lines.length + 1;
    if (remaining < 0) return false;
    for (const line of lines) {
      remaining -= line.length;
      if (remaining < 0 || line.length > diagnosticLimit) return false;
    }
  }
  return !hunks.some(hunk => hunk.lines.some(isSensitivePreviewLine));
}
