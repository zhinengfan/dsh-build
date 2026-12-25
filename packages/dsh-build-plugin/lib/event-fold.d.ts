/**
 * dsh-build — SessionEvent → PresentationEvent fold.
 *
 * Fold-only mapping (the session log is the single source of
 * truth; the TUI keeps NO second authoritative message state). Every event in
 * the log is forwarded: known types map to a presentation kind, known-but-not
 * rendered meta types map to `session_meta`, and anything else keeps its
 * original event type — extension events are NEVER silently dropped (red
 * line 3; the DSH runtime forbids exhaustive assertNever on SessionEvent).
 *
 * The DSH envelope `surfaceOp` (present on the three surface kinds:
 * `user/message`, `assistant/message`, `tool/result`) is forwarded verbatim so
 * the Rust side can implement the `surfaceOp: replace` behavior
 * (marker + appended new version; never clear/reprint).
 */
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { type PresentationEvent, type SurfaceOp } from './types.js';
export declare const TERMINAL_SUBMIT_COMMAND = "!shell";
/**
 * Defensive extraction of the envelope `sourceEventSeqs` (only surface kinds
 * carry it in the DSH union, so the base type does not expose it). Returns
 * undefined when absent or not a non-empty array of finite numbers.
 */
export declare function envelopeSourceEventSeqs(event: SessionEvent): number[] | undefined;
/**
 * Defensive extraction of the envelope `surfaceOp` (only surface kinds carry
 * it in the DSH union, so the base type does not expose it). Returns undefined
 * when absent or not one of the two known shapes.
 *
 * 0.1.5-rc.1 renamed the replace keys `{ start, end }` → `{ startSeq, endSeq }`
 * (verified in the type at both tags); only the current names are read.
 */
export declare function envelopeSurfaceOp(event: SessionEvent): SurfaceOp | undefined;
/** Map every durable event; only dedicated role-message kinds derive text. */
export declare function toPresentationEvent(event: SessionEvent): PresentationEvent;
/**
 * Replay-fold `session.snapshotEvents()` (immutable snapshot) into
 * initialEvents. Events are already seq-ordered by the log contiguity
 * contract; the sort is a defensive re-check only (the fold must never
 * reorder durable history).
 */
export declare function foldSessionEvents(events: readonly SessionEvent[]): PresentationEvent[];
