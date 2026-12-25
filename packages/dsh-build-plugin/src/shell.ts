/** Read and validate historical manual Shell records. */
import { SHELL_EVENT_VERSION } from './types.js';
import type { ShellLifecycleEvent, ShellState } from './types.js';

const VALID_STATES: ReadonlySet<string> = new Set([
  'queued',
  'running',
  'success',
  'error',
  'denied',
  'cancelled',
  'dropped',
]);

/**
 * Validate one raw lifecycle record against the versioned schema.
 * Returns the validated record on success, or `null` when the record is
 * malformed (caller falls back to generic presentation).
 *
 * Malformed means: wrong version, missing/wrong-type required fields,
 * unknown state, non-safe-integer seq, or malformed optional fields
 * (sandbox shape, stdoutTruncated, etc.).
 */
export function validateShellEvent(raw: unknown): ShellLifecycleEvent | null {
  if (raw === null || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const ev = raw as Record<string, unknown>;

  // Required fields
  if (ev.version !== SHELL_EVENT_VERSION) return null;
  if (typeof ev.executionId !== 'string' || ev.executionId.length === 0) return null;
  if (typeof ev.submissionId !== 'string' || ev.submissionId.length === 0) return null;
  if (typeof ev.command !== 'string') return null;
  if (typeof ev.cwd !== 'string') return null;
  if (typeof ev.state !== 'string' || !VALID_STATES.has(ev.state)) return null;
  if (typeof ev.seq !== 'number' || !Number.isSafeInteger(ev.seq) || ev.seq < 0) return null;

  if (ev.background !== undefined && ev.background !== true) return null;
  if (ev.jobId !== undefined && (typeof ev.jobId !== 'string' || ev.jobId.length === 0)) return null;

  // Optional fields — full type validation
  if (ev.sandbox !== undefined) {
    if (ev.sandbox === null || typeof ev.sandbox !== 'object' || Array.isArray(ev.sandbox)) return null;
    const sb = ev.sandbox as Record<string, unknown>;
    if (typeof sb.mode !== 'string') return null;
    if (typeof sb.denied !== 'boolean') return null;
    if (sb.enforcement !== undefined && typeof sb.enforcement !== 'string') return null;
  }

  if (ev.stdout !== undefined && typeof ev.stdout !== 'string') return null;
  if (ev.stderr !== undefined && typeof ev.stderr !== 'string') return null;
  if (ev.stdoutTruncated !== undefined && typeof ev.stdoutTruncated !== 'boolean') return null;
  if (ev.stderrTruncated !== undefined && typeof ev.stderrTruncated !== 'boolean') return null;

  if (ev.exitCode !== undefined) {
    if (ev.exitCode !== null && (typeof ev.exitCode !== 'number' || !Number.isSafeInteger(ev.exitCode))) return null;
  }

  if (ev.signal !== undefined) {
    if (ev.signal !== null && typeof ev.signal !== 'string') return null;
  }

  if (ev.timedOut !== undefined && typeof ev.timedOut !== 'boolean') return null;
  if (ev.aborted !== undefined && typeof ev.aborted !== 'boolean') return null;

  if (ev.errorMessage !== undefined && typeof ev.errorMessage !== 'string') return null;
  if (ev.errorCode !== undefined && typeof ev.errorCode !== 'string') return null;

  // Build the result explicitly to avoid a blind `as` cast over optional fields.
  const result: ShellLifecycleEvent = {
    version: ev.version as number,
    executionId: ev.executionId as string,
    submissionId: ev.submissionId as string,
    command: ev.command as string,
    cwd: ev.cwd as string,
    state: ev.state as ShellState,
    seq: ev.seq as number,
  };
  if (ev.background === true) result.background = true;
  if (ev.jobId !== undefined) result.jobId = ev.jobId as string;
  if (ev.sandbox !== undefined) result.sandbox = ev.sandbox as ShellLifecycleEvent['sandbox'];
  if (ev.stdout !== undefined) result.stdout = ev.stdout as string;
  if (ev.stderr !== undefined) result.stderr = ev.stderr as string;
  if (ev.stdoutTruncated !== undefined) result.stdoutTruncated = ev.stdoutTruncated as boolean;
  if (ev.stderrTruncated !== undefined) result.stderrTruncated = ev.stderrTruncated as boolean;
  if (ev.exitCode !== undefined) result.exitCode = ev.exitCode as number | null;
  if (ev.signal !== undefined) result.signal = ev.signal as string | null;
  if (ev.timedOut !== undefined) result.timedOut = ev.timedOut as boolean;
  if (ev.aborted !== undefined) result.aborted = ev.aborted as boolean;
  if (ev.errorMessage !== undefined) result.errorMessage = ev.errorMessage as string;
  if (ev.errorCode !== undefined) result.errorCode = ev.errorCode as string;
  return result;
}

/** Identity carried by one already-settled Manual Shell message. */
export interface ShellCarrierIdentity {
  /** Stable official message id (`user/message` data.id). */
  readonly messageId: string;
  /** Durable execution identity used by the Shell presenter. */
  readonly executionId: string;
}

/**
 * Read the identity of one settled shell carrier from a message-shaped value.
 *
 * The same message object is persisted first inside an official
 * `agent/inbox/spliced` insert and later as the official `user/message`; both
 * carry `source.kind='dsh-build'` and `meta['dsh-build/shell']`. This helper
 * validates the full historical record and returns the identities used to
 * deduplicate the same execution during replay and search.
 */
export function shellCarrierIdentity(message: unknown): ShellCarrierIdentity | null {
  if (message === null || typeof message !== 'object') return null;
  const record = message as {
    id?: unknown;
    role?: unknown;
    source?: { kind?: unknown };
    meta?: Record<string, unknown>;
  };
  if (typeof record.id !== 'string' || record.id.length === 0) return null;
  if (record.role !== 'user') return null;
  if (record.source?.kind !== 'dsh-build') return null;
  const metaRecord = record.meta?.['dsh-build/shell'];
  if (metaRecord === null || typeof metaRecord !== 'object' || Array.isArray(metaRecord)) return null;
  const validated = validateShellEvent({ ...(metaRecord as Record<string, unknown>), seq: 0 });
  if (validated === null) return null;
  // Historical carriers represent only settled executions.
  if (!['success', 'error', 'cancelled', 'denied', 'dropped'].includes(validated.state)) return null;
  return { messageId: record.id, executionId: validated.executionId };
}

/** Whether one value is a fully valid, already-settled Manual Shell message. */
export function isSettledShellCarrierMessage(message: unknown): boolean {
  return shellCarrierIdentity(message) !== null;
}
