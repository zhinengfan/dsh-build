/**
 * dsh-build — disposable Fullscreen viewport checkpoints (Unit 5B).
 *
 * An un-prewarmed cold open pays the host's log read before anything can be
 * painted: 159 ms to decode and validate the 9.4 MB / 15,700-event v4 log on
 * the local corpus. A checkpoint removes that wait from the visible path by
 * storing the TAIL of the already-projected replay, so the TUI can paint the
 * settled rows immediately while the real `agents.resume()` and full hydration
 * run behind them.
 *
 * What is stored is projection output, not raw JSONL: settled presentation
 * frames (tool cards already paired, compaction markers already placed) that
 * replay through the ordinary presentation path.
 *
 * A checkpoint is valid ONLY for the exact physical identity it was written
 * against — `(sessionId, path, host revision)` — plus the projection contract
 * version and the tool-presenter fingerprint that produced the cards.
 * Anything else is a miss, and a miss costs exactly the old cold path. Every
 * entry is disposable: missing, corrupt, truncated or stale files are
 * ignored, and the store is bounded by entry count and total bytes.
 *
 * a checkpoint may only carry the durable display vocabulary the fold
 * renders as content ({@link PREVIEW_KINDS}), in strictly increasing seq
 * order, with the business fields each kind needs to paint. Window-control
 * and lifecycle kinds never ride a checkpoint — even with `control` unset or
 * false — so a corrupted preview cannot rewrite the mounted window's
 * identity. Any violation is a whole-checkpoint miss.
 */

import { mkdir, readFile, readdir, rm, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { dshCachePath } from '@deepseek-ai/dsh-home-paths';
import { writeFileAtomic } from '@deepseek-ai/dsh-atomic-write';
import type { PresentationEvent } from '../types.js';

/** Cache directory under the DSH cache root. */
const STORE_DIR = 'resume-viewport-v1';

/**
 * Bump when the projection contract changes shape. A mismatch discards every
 * checkpoint: the frames would paint rows the current fold cannot reproduce.
 *
 * Version 2 tightened the frame admission gate — durable-vocabulary
 * allowlist, strict seq order, business fields — so checkpoints written by an
 * older build can never match, even when their identity and presenter hold.
 */
const CHECKPOINT_VERSION = 2;

/**
 * Stable presenter contract version. Bump when a presenter view's meaning
 * changes shape for the same log, so checkpoints written under the old
 * contract cannot paint the new build's cards.
 */
const PRESENTER_CONTRACT_VERSION = 2;

/** Bounded store: at most this many sessions, and at most this many bytes. */
const MAX_ENTRIES = 24;
const MAX_TOTAL_BYTES = 32 * 1024 * 1024;

/**
 * Serialized size budget for one checkpoint (the plan's 5-15 KB). The viewport
 * paints the end of the conversation first, so a bounded tail is what keeps the
 * read at a few milliseconds instead of a second cold decode.
 */
export const CHECKPOINT_BYTE_CAP = 16 * 1024;

/** Frames kept even when they exceed the byte cap (never an empty checkpoint). */
const CHECKPOINT_MIN_FRAMES = 8;

/**
 * Hard read cap. A file larger than this cannot be a checkpoint this build
 * wrote (the write path refuses anything above {@link CHECKPOINT_BYTE_CAP}), so
 * it is treated as corrupt and dropped without loading its bytes.
 */
const CHECKPOINT_MAX_READ_BYTES = CHECKPOINT_BYTE_CAP * 4;

/** Injectable filesystem seam (the real store uses `node:fs/promises`). */
export interface CheckpointFs {
  mkdir(path: string, options: { recursive: boolean; mode: number }): Promise<void>;
  readFile(path: string, encoding: 'utf8'): Promise<string>;
  writeFileAtomic(path: string, data: string, options: { mode: number; dirMode: number }): Promise<void>;
  readdir(path: string): Promise<string[]>;
  stat(path: string): Promise<{ size: number; mtimeMs: number }>;
  rm(path: string, options: { force: boolean }): Promise<void>;
}

const defaultFs: CheckpointFs = {
  mkdir: async (path, options) => { await mkdir(path, options); },
  readFile: (path, encoding) => readFile(path, encoding) as Promise<string>,
  writeFileAtomic: async (path, data, options) => { await writeFileAtomic(path, data, options); },
  readdir: (path) => readdir(path),
  stat: (path) => stat(path),
  rm: (path, options) => rm(path, options),
};

/** One checkpoint file's contents. */
interface CheckpointFile {
  version: number;
  sessionId: string;
  /** Physical identity: the `[id, path, revision]` key the writer proved. */
  key: string;
  /** Tool-presenter fingerprint the cards were projected with. */
  presenter: string;
  /** Highest durable seq the stored frames cover. */
  throughSeq: number;
  /** First durable seq of the stored tail. */
  fromSeq: number;
  frames: PresentationEvent[];
}

/**
 * A fingerprint of the presenter inputs that shape tool cards: the registered
 * tool names. The views come from per-tool definitions, so a different tool set
 * can render a different card for the same log. Names only, sorted.
 */
export function presenterFingerprint(names: readonly string[]): string {
  const hash = createHash('sha256');
  hash.update(`contract:${PRESENTER_CONTRACT_VERSION}\u0000`);
  for (const name of [...new Set(names)].sort()) hash.update(name).update('\u0000');
  return hash.digest('hex').slice(0, 16);
}

/**
 * the durable presentation vocabulary a checkpoint may carry, mirroring
 * the Rust `is_preview_kind` allowlist
 * (`crates/dsh-build-tui/src/tui/timeline/session.rs`). A preview paints an
 * already-projected log tail, so only kinds the fold renders as display
 * content are admissible. Window-control and lifecycle kinds (`chat_start`,
 * `session_reset`, pickers, input locks, `job_output`, `user_message_update`,
 * …) never ride a checkpoint — even with the `control` flag unset or false —
 * so a corrupted preview cannot rewrite the mounted window's identity or
 * dispatch through the control reducers. Anything outside this list
 * (including extension vocabulary) is a whole-checkpoint clean miss.
 */
const PREVIEW_KINDS: ReadonlySet<string> = new Set([
  'user_message',
  'assistant_attempt',
  'assistant_message',
  'tool_call',
  'tool_result',
  'step',
  'turn',
  'approval_request',
  'approval_decided',
  'shell_prompt',
  'session_meta',
  'unknown',
  'compaction_start',
  'compaction_summary',
  'compaction_end',
  'compaction_prune',
  'request_header',
  'request_context',
  'session_end_seed',
  'image_offload',
  'todo_write',
  'job_registered',
  'job_settled',
  'llm_retry',
  'llm_retry_started',
  // Kinds the host projection emits for durable role messages and shell
  // records that have no dedicated constant; the fold renders them through
  // the generic/shell paths (same literals as the Rust allowlist).
  'system_message',
  'developer_message',
  'workspace_changes',
  'dsh-build/shell',
]);

/** Shape check of one parsed checkpoint (identity is checked by the caller). */
function isCheckpoint(value: unknown): value is CheckpointFile {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  const record = value as Partial<CheckpointFile>;
  if (record.version !== CHECKPOINT_VERSION
    || typeof record.sessionId !== 'string' || record.sessionId.length === 0
    || typeof record.key !== 'string' || record.key.length === 0
    || typeof record.presenter !== 'string' || record.presenter.length === 0
    || typeof record.throughSeq !== 'number' || !Number.isSafeInteger(record.throughSeq)
    || typeof record.fromSeq !== 'number' || !Number.isSafeInteger(record.fromSeq)
    || record.fromSeq < 0 || record.throughSeq < record.fromSeq
    || !Array.isArray(record.frames) || record.frames.length === 0) return false;
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  let prev = Number.NEGATIVE_INFINITY;
  for (const frame of record.frames) {
    if (!isFrame(frame)) return false;
    if (frame.sessionId !== undefined && frame.sessionId !== record.sessionId) return false;
    // the tail is strictly seq-ordered. A reversed or duplicated
    // delivery cannot claim the declared window — min/max alone accepted a
    // reversed [2, 1] tail.
    if (frame.seq <= prev) return false;
    prev = frame.seq;
    if (frame.seq < min) min = frame.seq;
    if (frame.seq > max) max = frame.seq;
  }
  // The declared window must name exactly the frames it carries: a truncated
  // or reordered tail cannot claim a wider interval than it contains.
  return record.fromSeq === min && record.throughSeq === max;
}

/**
 * One frame must carry the durable fields the presentation path reads AND the
 * preview contract: an admissible display kind with the business fields
 * that kind paints, and no control/transient semantics.
 */
function isFrame(value: unknown): value is PresentationEvent {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  const frame = value as Partial<PresentationEvent>;
  if (typeof frame.seq !== 'number' || !Number.isSafeInteger(frame.seq) || frame.seq < 0) return false;
  if (typeof frame.kind !== 'string' || !PREVIEW_KINDS.has(frame.kind)) return false;
  if (frame.payload === undefined || frame.payload === null) return false;
  if (frame.control === true || frame.transient === true) return false;
  // Business fields: `user_message` renders its `content`; a frame
  // without it paints nothing and must not claim a window (the 's
  // counterexample paired a content-less user_message with a reversed tail).
  if (frame.kind === 'user_message') {
    const content = (frame.payload as { content?: unknown }).content;
    if (typeof content !== 'string' || content.length === 0) return false;
  }
  return true;
}

/**
 * A disposable, byte- and count-bounded store of Fullscreen viewport
 * checkpoints, keyed by the physical identity they were written for.
 */
export class ViewportCheckpointStore {
  private constructor(
    private readonly dir: string,
    private readonly fs: CheckpointFs = defaultFs,
  ) {}

  /** Open the store under the DSH cache root, creating it. */
  static async open(
    dir = dshCachePath('dsh-build', STORE_DIR),
    fs: CheckpointFs = defaultFs,
  ): Promise<ViewportCheckpointStore> {
    await fs.mkdir(dir, { recursive: true, mode: 0o700 });
    return new ViewportCheckpointStore(dir, fs);
  }

  private pathFor(sessionId: string): string {
    const hash = createHash('sha256').update(sessionId).digest('hex').slice(0, 32);
    return join(this.dir, `${hash}.json`);
  }

  /**
   * The verified frames for one session under one identity.
   *
   * @returns the frames when the file parses, matches the identity and the
   *   presenter fingerprint; `undefined` for every other case.
   */
  async read(
    sessionId: string,
    key: string,
    presenter: string,
  ): Promise<{ frames: PresentationEvent[]; fromSeq: number; throughSeq: number } | undefined> {
    let raw: unknown;
    try {
      const info = await this.fs.stat(this.pathFor(sessionId));
      if (info.size > CHECKPOINT_MAX_READ_BYTES) {
        await this.drop(sessionId);
        return undefined;
      }
      raw = JSON.parse(await this.fs.readFile(this.pathFor(sessionId), 'utf8'));
    } catch {
      return undefined;
    }
    if (!isCheckpoint(raw)) return undefined;
    if (raw.sessionId !== sessionId || raw.key !== key || raw.presenter !== presenter) {
      // A different physical revision or tool set: the frames cannot be proven
      // to be what this process would paint. Drop the file now so a rewritten
      // log does not keep paying for a dead entry.
      await this.drop(sessionId);
      return undefined;
    }
    // The stored key is the writer's `[id, path, revision]` proof when this
    // build wrote it. A parsed triple that disagrees with the outer sessionId
    // is corrupt; opaque keys (older stores, tests) carry no contradiction.
    try {
      const keyed: unknown = JSON.parse(raw.key);
      if (Array.isArray(keyed) && (keyed[0] !== sessionId
        || typeof keyed[1] !== 'string' || typeof keyed[2] !== 'string')) {
        await this.drop(sessionId);
        return undefined;
      }
    } catch { /* An opaque key is valid: only the identity mismatch above matters. */ }
    return { frames: raw.frames, fromSeq: raw.fromSeq, throughSeq: raw.throughSeq };
  }

  /**
   * Write (or replace) one session's checkpoint from a full replay fold.
   *
   * Only the tail is kept, walking back from the newest frame until the
   * serialized size reaches {@link CHECKPOINT_BYTE_CAP}.
   */
  async write(
    sessionId: string,
    key: string,
    presenter: string,
    frames: readonly PresentationEvent[],
  ): Promise<void> {
    // write only frames the read gate admits, so every checkpoint this
    // build writes reads back. Control/transient and non-display vocabulary
    // frames are dropped rather than stored unreadable.
    const durable = frames.filter(isFrame);
    if (durable.length === 0) return;
    // Byte accounting uses the SERIALIZED UTF-8 length, not UTF-16 string
    // length. Walk back from the newest frame, but never let the
    // min-frames floor blow past the hard per-entry byte cap.
    let budget = CHECKPOINT_BYTE_CAP;
    let start = durable.length;
    while (start > 0) {
      const cost = Buffer.byteLength(JSON.stringify(durable[start - 1]), 'utf8');
      if (budget - cost < 0 && durable.length - start >= CHECKPOINT_MIN_FRAMES) break;
      if (budget - cost < 0 && durable.length - start < CHECKPOINT_MIN_FRAMES) {
        // A single frame is already over the hard budget: refuse the whole
        // checkpoint rather than write an oversized entry.
        return;
      }
      budget -= cost;
      start -= 1;
    }
    let tail = durable.slice(start);
    const throughSeq = tail.reduce((max, frame) => (frame.seq > max ? frame.seq : max), -1);
    if (throughSeq < 0) return;
    const encode = (frames: PresentationEvent[]): string => JSON.stringify({
      version: CHECKPOINT_VERSION,
      sessionId,
      key,
      presenter,
      throughSeq: frames.reduce((max, frame) => (frame.seq > max ? frame.seq : max), -1),
      fromSeq: frames[0]!.seq,
      frames,
    } satisfies CheckpointFile);
    let serialized = encode(tail);
    // The frame walk above budgets raw frames; metadata and JSON framing add
    // overhead. Trim the oldest frames until the WHOLE entry fits, and refuse
    // entirely when even the min-frames floor cannot fit (hard cap).
    while (Buffer.byteLength(serialized, 'utf8') > CHECKPOINT_BYTE_CAP) {
      if (tail.length <= CHECKPOINT_MIN_FRAMES) return;
      tail = tail.slice(1);
      serialized = encode(tail);
    }
    try {
      await this.fs.writeFileAtomic(this.pathFor(sessionId), serialized, {
        mode: 0o600,
        dirMode: 0o700,
      });
    } catch {
      // A read-only or full cache directory only costs the old cold path.
      return;
    }
    await this.enforceBounds();
  }

  /** Remove one session's checkpoint (identity changed, or a clean rollback). */
  async drop(sessionId: string): Promise<void> {
    await this.fs.rm(this.pathFor(sessionId), { force: true }).catch(() => {});
  }

  /**
   * Evict the oldest entries until BOTH the entry count and the total byte
   * budget hold. Ordering is by mtime: the least recently touched
   * entries are the least likely to be opened next. A 25-file store therefore
   * drops exactly the one oldest file, and an oversized newest entry is
   * evicted rather than retained.
   */
  async enforceBounds(): Promise<void> {
    let names: string[];
    try {
      names = (await this.fs.readdir(this.dir)).filter((name) => name.endsWith('.json'));
    } catch {
      return;
    }
    const entries: { path: string; size: number; at: number }[] = [];
    for (const name of names) {
      const path = join(this.dir, name);
      try {
        const info = await this.fs.stat(path);
        entries.push({ path, size: info.size, at: info.mtimeMs });
      } catch {
        // A concurrently removed file needs no accounting.
      }
    }
    let total = entries.reduce((sum, entry) => sum + entry.size, 0);
    entries.sort((a, b) => a.at - b.at); // oldest first
    while (entries.length > MAX_ENTRIES || total > MAX_TOTAL_BYTES) {
      const oldest = entries.shift();
      if (oldest === undefined) break;
      total -= oldest.size;
      await this.fs.rm(oldest.path, { force: true }).catch(() => {});
    }
  }
}
