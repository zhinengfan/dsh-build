/**
 * dsh-build — Fullscreen viewport checkpoints on the session-bind path.
 *
 * A cold open costs the host's log read plus the TS fold plus the Rust fold
 * before the first row is visible. The checkpoint removes that wait from the
 * visible path: when a verified tail of the already-projected history exists
 * for the exact physical revision being opened, the TUI paints it immediately
 * while the real `agents.resume()` and full hydration run behind it.
 *
 * Everything here is disposable and strictly optimistic:
 *
 * - a checkpoint is bound to `(sessionId, path, host revision)`, the presenter
 *   contract version and the tool-presenter fingerprint, so a rewritten log,
 *   a changed contract or a changed tool set is a clean miss;
 * - only the Fullscreen path ever reads one — Minimal's print-once contract
 *   must never be fed speculative rows;
 * - `lastSeenSeq` is not touched by a preview, queued submits wait for the real
 *   handle, and any failure falls through to the ordinary cold open.
 *
 * The writer refreshes a session's checkpoint whenever a full replay completes,
 * so the tail follows the log as the session is used.
 */

import type { Context } from '@deepseek-ai/cordis';
import { SessionId, type Session, type SessionStore } from '@deepseek-ai/dsh-session';
import type { ToolRegistryLike } from '../tools.js';
import type { PresentationEvent } from '../types.js';
import { ResumeCorpusCache } from './resume-log-index.js';
import {
  ViewportCheckpointStore,
  presenterFingerprint,
} from './resume-viewport.js';

let storePromise: Promise<ViewportCheckpointStore | null> | undefined;

/** Process-wide lazy store handle; `null` once the cache dir proves unusable. */
function store(): Promise<ViewportCheckpointStore | null> {
  storePromise ??= ViewportCheckpointStore.open().catch(() => null);
  return storePromise;
}

/** Diagnostic reset: lets a test prove a fresh process sees no stale entry. */
export function resetViewportStoreForTests(): void {
  storePromise = undefined;
}

/**
 * The tool-presenter fingerprint for this process, or `undefined` when the
 * registry could not be read.
 *
 * Tool cards are produced by per-tool definitions, and the registry's unscoped
 * view lists every registered tool, so the sorted name set plus the stable
 * presenter contract version is the cheap proxy for "this process would paint
 * the same cards". A registry READ FAILURE is not an empty registry: a failed
 * read must skip the checkpoint rather than record a fingerprint that matches
 * a genuinely empty tool set.
 */
export function presenterFingerprintFor(ctx: Context): string | undefined {
  const registry = ctx.get('tools') as ToolRegistryLike | undefined;
  if (registry === undefined) return presenterFingerprint([]);
  const getAll = (registry as unknown as { getAll?(): readonly { name?: string }[] })?.getAll;
  if (typeof getAll !== 'function') return presenterFingerprint([]);
  try {
    return presenterFingerprint(getAll.call(registry).map((tool) => tool.name ?? ''));
  } catch {
    return undefined;
  }
}

/** The physical identity this process proved for a session (no I/O). */
export function provenViewportKey(sessionId: string): string | undefined {
  return ResumeCorpusCache.provenKeyFor(sessionId);
}

/**
 * The physical identity the persistence layer observes for a session NOW.
 *
 * The live `stat` is the authority for what the FILE holds: a write open may
 * have PUBLISHED a migration (v0–v3 → v4), so the corpus snapshot's key names
 * the artifact the session no longer uses, and `stat` also follows an append
 * that happened before the observation. It does NOT prove that frames a bind
 * folded from the live snapshot reached the file — buffered events may not be
 * on disk yet (; see `refreshViewportCheckpoint`). Returns `undefined`
 * whenever the identity cannot be proven.
 */
export async function observeViewportIdentity(
  ctx: Context,
  sessionId: string,
): Promise<string | undefined> {
  const persistence = ctx.get('sessionPersistence') as
    | {
      stat?(id: ReturnType<typeof SessionId>, options?: { signal?: AbortSignal }): Promise<
        { revision?: string; location?: { kind?: string; path?: string } } | undefined
      >;
    }
    | undefined;
  if (persistence !== undefined && typeof persistence.stat === 'function') {
    try {
      const snapshot = await persistence.stat(SessionId(sessionId));
      const path = snapshot?.location?.path;
      const revision = snapshot?.revision;
      if (snapshot?.location?.kind === 'jsonl'
        && typeof path === 'string' && path.length > 0
        && typeof revision === 'string' && revision.length > 0) {
        return JSON.stringify([sessionId, path, revision]);
      }
    } catch {
      // A failed observation only loses the optimization.
    }
  }
  return undefined;
}

/**
 * Refresh one session's checkpoint from the frames a bind just produced.
 *
 * The frames are the LIVE session's snapshot and the host enqueues buffered
 * writes in the background, so two identical disk stats do NOT prove the
 * snapshot reached the file. The host's durability proof is consumed
 * first: the session's buffered events are flushed through every durability
 * listener, then the persistence layer. Only a proven flush plus a re-observed
 * identity equal to the caller's proof may write — anything the snapshot had
 * buffered drains into the file, the observation moves, and the frames are
 * refused. Without the proof the write is skipped: a checkpoint must never
 * stamp buffered-only rows with the disk identity. Never awaited by the bind.
 */
export async function refreshViewportCheckpoint(
  ctx: Context,
  sessionId: string,
  frames: readonly PresentationEvent[],
  observedKey?: string,
  session?: Session,
  current: () => boolean = () => true,
): Promise<void> {
  if (!current() || frames.length === 0) return;
  const presenter = presenterFingerprintFor(ctx);
  if (presenter === undefined) return;
  try {
    // the durability proof is mandatory — a caller without the live
    // session cannot prove its frames reached disk, so nothing is written.
    if (session === undefined) return;
    const sessions = ctx.get('sessions') as SessionStore | undefined;
    const flushed = await sessions?.flush(session).catch(() => false);
    // `true` means every durability listener settled — the buffered events
    // are in durable storage. Anything else is no proof: skip the write.
    if (flushed !== true || !current()) return;
    const persistence = ctx.get('sessionPersistence') as { flush?(): Promise<void> } | undefined;
    await persistence?.flush?.().catch(() => {});
    if (!current()) return;
    const key = await observeViewportIdentity(ctx, sessionId);
    if (key === undefined) return;
    // The identity must be the one the frames were read against. If the
    // caller could not prove it, or it changed, skip the write.
    if (observedKey !== key || !current()) return;
    const checkpoint = await store();
    if (current()) await checkpoint?.write(sessionId, key, presenter, frames);
  } catch {
    // A disposable cache never reports; the bind has already succeeded.
  }
}

/** Drop one session's checkpoint (a failed open invalidated its identity). */
export function dropViewportCheckpoint(sessionId: string): void {
  void store().then((checkpoint) => checkpoint?.drop(sessionId));
}

/** One verified preview: the tail frames plus the window they belong to. */
export interface ViewportPreview {
  sessionId: string;
  frames: PresentationEvent[];
  fromSeq: number;
  throughSeq: number;
}

/**
 * The verified preview for one target session, if this process can prove the
 * same physical revision the checkpoint was written against.
 *
 * The identity MUST come from the switch's own `stat` observation (`key`),
 * never the process-wide last-scan map. An unprovable identity, or a presenter
 * registry that could not be read, has no preview.
 *
 * @returns `undefined` for every unproven case: no observed identity, a changed
 *   contract or tool set, a corrupt/truncated file, or no entry.
 */
export async function readViewportPreview(
  ctx: Context,
  sessionId: string,
  key: string | undefined,
): Promise<ViewportPreview | undefined> {
  if (key === undefined) return undefined;
  const presenter = presenterFingerprintFor(ctx);
  if (presenter === undefined) return undefined;
  const checkpoint = await store();
  if (checkpoint === null) return undefined;
  const found = await checkpoint.read(sessionId, key, presenter);
  if (found === undefined) return undefined;
  return { sessionId, frames: found.frames, fromSeq: found.fromSeq, throughSeq: found.throughSeq };
}
