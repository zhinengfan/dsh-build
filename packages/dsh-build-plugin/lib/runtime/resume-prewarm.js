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
import { SessionId } from '@deepseek-ai/dsh-session';
import { readValidatedLog } from './resume-summary.js';
/**
 * One `/resume` life's hover pre-warm: a single-flight read-only log open.
 *
 * the LATEST desired `(id, revision)` is the only thing that can start
 * a read. A rapid cursor bounce `A (in-flight) -> B -> A` therefore aborts A
 * for B, then aborts B for A, and finally starts A again; B can never run
 * after A. Only a SUCCESSFUL read is remembered, so a failure or an abort is
 * retried when the cursor returns.
 */
export class ResumePrewarm {
    ctx;
    controller = null;
    inFlight = false;
    /** Identity key (`id\0revision`) of the read currently in flight. */
    current = null;
    /** The latest row the cursor rested on (the only candidate to start). */
    desired = null;
    /** Identity keys whose hover read completed successfully in this life. */
    touched = new Set();
    constructor(ctx) {
        this.ctx = ctx;
    }
    /**
     * The picker's dwell elapsed on `target`; `undefined` clears the pending
     * read (cursor left the list). A repeated hover on the row already read, or
     * already in flight, is a no-op.
     */
    hover(target) {
        if (target === undefined) {
            this.cancel();
            return;
        }
        this.desired = target;
        const key = identityOf(target);
        if (this.touched.has(key))
            return;
        if (this.inFlight) {
            // A different row supersedes the in-flight read: abort it; its `finally`
            // starts whatever `desired` names at that point (never an older row).
            if (this.current !== key)
                this.controller?.abort();
            return;
        }
        this.start(target);
    }
    /** Cursor moved, the picker closed, a switch began: drop every pending read. */
    cancel() {
        this.desired = null;
        this.controller?.abort();
        this.controller = null;
    }
    /** True while a hover read is in flight (diagnostics and tests). */
    get busy() {
        return this.inFlight;
    }
    start(target) {
        const key = identityOf(target);
        this.inFlight = true;
        this.current = key;
        const controller = new AbortController();
        this.controller = controller;
        let succeeded = false;
        void readValidatedLog(this.ctx, SessionId(target.sessionId), controller.signal)
            .then(() => {
            // Only a successful read proves the host memo is warm.
            if (!controller.signal.aborted) {
                succeeded = true;
                this.touched.add(key);
            }
        })
            .catch(() => {
            // Silent by contract: the real open reports the same refusal verbatim,
            // and a hover must never surface an error or disturb the picker.
        })
            .finally(() => {
            if (this.controller === controller)
                this.controller = null;
            this.inFlight = false;
            this.current = null;
            const next = this.desired;
            if (next === null)
                return;
            const nextKey = identityOf(next);
            if (nextKey === key) {
                // Same row: a success needs no repeat, a failure waits for the next
                // dwell, but an ABORT caused by a bounce (A -> B -> A) must restart.
                if (succeeded || !controller.signal.aborted)
                    return;
            }
            if (this.touched.has(nextKey))
                return;
            this.start(next);
        });
    }
}
function identityOf(target) {
    const revision = target.record.revision;
    return `${target.sessionId}\u0000${typeof revision === 'string' ? revision : ''}`;
}
//# sourceMappingURL=resume-prewarm.js.map