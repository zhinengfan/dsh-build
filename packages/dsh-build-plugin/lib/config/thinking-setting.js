import { readThinkingUser, resolveThinkingDefaultFromRead } from './scopes.js';
const WRITE_TIMEOUT_MS = 2_000;
export class ThinkingSetting {
    user;
    logger;
    timeoutMs;
    committed = 'auto';
    revision = 0;
    pending = null;
    lastResolved = null;
    nextToken = 1;
    disposed = false;
    onChange = () => { };
    constructor(user, logger, timeoutMs = WRITE_TIMEOUT_MS) {
        this.user = user;
        this.logger = logger;
        this.timeoutMs = timeoutMs;
    }
    /** Called by the composition root with a closure that projects the current window. */
    setOnChange(onChange) {
        this.onChange = onChange;
    }
    get current() {
        return this.committed;
    }
    get currentRevision() {
        return this.revision;
    }
    get hasPendingWrite() {
        return this.pending !== null;
    }
    /** True until the host write promise actually settles (not a timeout). */
    get writeUnsettled() {
        return this.pending !== null && !this.pending.settled;
    }
    /**
     * Read + project the effective Thinking default. While a write is pending,
     * return the last committed value without reading the unverified user lane.
     */
    project() {
        if (this.pending !== null)
            return this.committed;
        const read = readThinkingUser(this.user);
        if (read.status === 'unreadable') {
            this.logger.warn('[dsh-build-tui] thinking user setting unreadable; keeping the last known default');
            return this.committed;
        }
        this.committed = resolveThinkingDefaultFromRead(read, this.committed);
        return this.committed;
    }
    /**
     * Start one `/thinking` write. A settled-but-unconfirmed pending write is
     * superseded by the new token; an unsettled host write (including one that
     * already timed out) refuses the new command.
     */
    async request(desiredCollapsed) {
        if (this.disposed)
            return { kind: 'disposed' };
        const before = readThinkingUser(this.user);
        if (before.status === 'unreadable')
            return { kind: 'read-failed' };
        if (this.pending !== null && !this.pending.settled) {
            return this.pending.timedOut ? { kind: 'timed-out' } : { kind: 'busy' };
        }
        // A settled-but-unconfirmed write may be superseded: the host write itself
        // has already completed, so there is no overlap.
        this.clearPending();
        const token = this.nextToken;
        this.nextToken += 1;
        const expected = desiredCollapsed ? 'collapsed' : 'expanded';
        const pending = {
            token,
            desiredCollapsed,
            expected,
            settled: false,
            timedOut: false,
        };
        this.pending = pending;
        let timeoutTimer = null;
        const timeout = new Promise((resolve) => {
            timeoutTimer = setTimeout(() => resolve('timeout'), this.timeoutMs);
            timeoutTimer.unref?.();
        });
        let host;
        try {
            host = Promise.resolve(this.user.update({ thinkingCollapsed: desiredCollapsed }));
        }
        catch (error) {
            host = Promise.reject(error);
        }
        // Handle the host outcome even if the caller already got a timeout notice:
        // the write cannot be cancelled, so its late settlement must still finish
        // the commit/reject (or be ignored as stale after dispose/supersede).
        const settled = host.then(() => this.finalize(token, { error: false, conflict: false }), (error) => {
            const conflict = error?.code === 'SETTINGS_CONFLICT';
            this.logger.warn(`[dsh-build-tui] /thinking user save failed: ${error instanceof Error ? error.message : String(error)}`);
            return this.finalize(token, { error: true, conflict });
        });
        const winner = await Promise.race([settled, timeout]);
        if (timeoutTimer !== null)
            clearTimeout(timeoutTimer);
        if (winner === 'timeout') {
            const current = this.pending;
            if (current !== null && current.token === token)
                current.timedOut = true;
            return { kind: 'timed-out' };
        }
        return winner;
    }
    /**
     * Event-driven recovery for a settled-but-unconfirmed write. Called by the
     * lifecycle on every own-entry `settings/document-updated`; it never pushes
     * the Thinking field itself, only commits/rejects the pending write and
     * notifies the current-window projector.
     */
    reconcile() {
        const pending = this.pending;
        if (pending === null || !pending.settled || this.disposed)
            return;
        const read = readThinkingUser(this.user);
        if (read.status === 'unreadable')
            return;
        if (read.status === 'set' && read.collapsed === pending.desiredCollapsed) {
            this.commit(pending.token);
        }
        else {
            this.reject(pending.token);
        }
    }
    /** Clear pending on plugin teardown; never touches the user file. */
    dispose() {
        this.disposed = true;
        this.clearPending();
    }
    finalize(token, options) {
        const pending = this.pending;
        if (pending === null || pending.token !== token) {
            return this.resolvedOutcome(token, options);
        }
        pending.settled = true;
        if (options.error) {
            // The host conflict guard runs before applying the edit (definitive
            // not-written); other errors may be partial/unattributable. In neither
            // case does readback equality prove *this* attempt wrote, so never
            // commit/advance revision here. Reject + notify projects the actual
            // external/latest value without claiming success.
            this.reject(token);
            return {
                kind: 'write-error',
                attribution: options.conflict ? 'not-written' : 'unknown',
                conflict: options.conflict,
            };
        }
        const read = readThinkingUser(this.user);
        // `readThinkingUser` can synchronously emit `settings/document-updated`
        // (host describe/revision bookkeeping). The lifecycle listener then calls
        // `reconcile()`, which may commit/reject **inside** this read. Re-check
        // ownership after the read: the operation result belongs to whichever path
        // actually settled the token, including its projection result.
        if (this.pending === null || this.pending.token !== token) {
            return this.resolvedOutcome(token, options);
        }
        if (read.status === 'unreadable') {
            return { kind: 'unconfirmed' };
        }
        if (read.status === 'set' && read.collapsed === pending.desiredCollapsed) {
            this.commit(token);
            return this.resolvedOutcome(token, options);
        }
        this.reject(token);
        return this.resolvedOutcome(token, options);
    }
    /** The one authoritative outcome for a token that is no longer pending. */
    resolvedOutcome(token, options) {
        const resolved = this.lastResolved;
        if (resolved === null || resolved.token !== token)
            return { kind: 'stale' };
        if (resolved.outcome === 'committed') {
            return options.error
                ? {
                    kind: 'write-error',
                    attribution: options.conflict ? 'not-written' : 'unknown',
                    conflict: options.conflict,
                }
                : { kind: 'confirmed', refreshFailed: resolved.refreshFailed };
        }
        return options.error
            ? {
                kind: 'write-error',
                attribution: options.conflict ? 'not-written' : 'unknown',
                conflict: options.conflict,
            }
            : { kind: 'dropped' };
    }
    commit(token) {
        const pending = this.pending;
        if (pending === null || pending.token !== token)
            return;
        this.pending = null;
        this.committed = pending.expected;
        this.revision += 1;
        const refreshFailed = !this.notifyChange();
        this.lastResolved = { token, outcome: 'committed', refreshFailed };
    }
    reject(token) {
        const pending = this.pending;
        if (pending === null || pending.token !== token)
            return;
        this.pending = null;
        this.lastResolved = { token, outcome: 'rejected', refreshFailed: false };
        // The projector re-reads the actual user lane (no longer pending), so a
        // host drop/failed write never leaves a stale UI mirror.
        this.notifyChange();
    }
    /** Projection errors are surfaced as refreshFailed, never thrown to callers. */
    notifyChange() {
        try {
            this.onChange();
            return true;
        }
        catch (error) {
            this.logger.warn(`[dsh-build-tui] thinking projection failed after commit: ${error instanceof Error ? error.message : String(error)}`);
            return false;
        }
    }
    clearPending() {
        this.pending = null;
        this.lastResolved = null;
    }
}
//# sourceMappingURL=thinking-setting.js.map