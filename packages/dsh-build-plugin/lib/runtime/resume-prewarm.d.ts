/**
 * dsh-build — `/resume` cursor-hover read-only pre-warm (Unit 5A).
 *
 * A row that rests under the cursor for the picker's dwell triggers ONE
 * read-only open of that session's log. The host's
 * `sessionPersistence.open(id, 'read')` decodes and validates the log into its
 * `coldLogMemo` under the exact file revision; the following
 * `open(id, 'write')` for the same revision reuses that memo, so pressing
 * Enter after hovering skips the measured 159 ms cold decode of the 9.4 MB /
 * 15,700-event v4 log. This module never takes a write lease: ownership,
 * locking, migration and rollback stay on the real `agents.resume()` path,
 * which re-reads the same memoized log.
 *
 * The dwell itself lives in the Rust picker (`HOVER_DWELL`), which knows when
 * a selection actually settled; by the time `resume-hover` reaches the host
 * the row has already been held long enough, so the read starts immediately.
 *
 * Cursor movement, a picker close and a session switch cancel the pending
 * read. Failures are swallowed — a pre-warm is an optimization, never a second
 * authority and never user-visible.
 */
import type { PersistedSessionRecord } from '../session-picker.js';
import type { Context } from '@deepseek-ai/cordis';
/** A picker row a hover reads, with the record its frame enumerated. */
export interface PrewarmTarget {
    sessionId: string;
    record: PersistedSessionRecord;
}
/**
 * One `/resume` life's hover pre-warm: a single-flight read-only log open.
 *
 * the LATEST desired `(id, revision)` is the only thing that can start
 * a read. A rapid cursor bounce `A (in-flight) -> B -> A` therefore aborts A
 * for B, then aborts B for A, and finally starts A again; B can never run
 * after A. Only a SUCCESSFUL read is remembered, so a failure or an abort is
 * retried when the cursor returns.
 */
export declare class ResumePrewarm {
    private readonly ctx;
    private controller;
    private inFlight;
    /** Identity key (`id\0revision`) of the read currently in flight. */
    private current;
    /** The latest row the cursor rested on (the only candidate to start). */
    private desired;
    /** Identity keys whose hover read completed successfully in this life. */
    private readonly touched;
    constructor(ctx: Context);
    /**
     * The picker's dwell elapsed on `target`; `undefined` clears the pending
     * read (cursor left the list). A repeated hover on the row already read, or
     * already in flight, is a no-op.
     */
    hover(target: PrewarmTarget | undefined): void;
    /** Cursor moved, the picker closed, a switch began: drop every pending read. */
    cancel(): void;
    /** True while a hover read is in flight (diagnostics and tests). */
    get busy(): boolean;
    private start;
}
