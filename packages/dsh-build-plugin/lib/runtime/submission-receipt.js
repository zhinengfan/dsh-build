import { messageId } from './submission-queue.js';
import { currentLiveEntryOf, liveTableOf } from './state.js';
import { pushControlNew } from './window-control.js';
/** One ledger per live handle. IDs are opaque (commands, images, shell, etc.),
 * so only attempts within one ID are ordered. Never retain the input. */
export class SubmissionLedger {
    attempts = new Map();
    deferred = [];
    canBegin(id, attempt) {
        const cursor = this.attempts.get(id);
        return !!id && Number.isSafeInteger(attempt) && attempt > 0
            && !cursor?.pending && (!cursor || attempt > cursor.settled)
            && (!cursor?.parent || cursor.parent.attempt === attempt);
    }
    hasSettled(id, attempt) {
        const cursor = this.attempts.get(id);
        return !!cursor && attempt <= cursor.settled;
    }
    /** Bind the parent's pending slot before dispatch. Only this attempt may
     * claim the child slot, and only its final receipt settles both entries. */
    linkParent(id, attempt, finish) {
        const cursor = this.attempts.get(id) ?? { settled: 0 };
        if (cursor.parent || !this.canBegin(id, attempt))
            return false;
        cursor.parent = { attempt, finish };
        this.attempts.set(id, cursor);
        return true;
    }
    begin(id, attempt) {
        if (!this.canBegin(id, attempt))
            return;
        const cursor = this.attempts.get(id) ?? { settled: 0 };
        cursor.pending = attempt;
        this.attempts.set(id, cursor);
        return () => {
            if (cursor.pending !== attempt)
                return false;
            cursor.settled = attempt;
            delete cursor.pending;
            const parent = cursor.parent;
            delete cursor.parent;
            parent?.finish();
            return true;
        };
    }
}
/** The host outcome belongs to the source entry even if the recipient is
 * another pane. Visibility controls delivery of the receipt only. */
export function claimSubmission(state, action) {
    const { submissionId, attempt } = action;
    // Local actions without a composer draft have no pending copy to settle.
    if (submissionId === undefined && !action.origin)
        return event => pushControlNew(state, event);
    const entry = currentLiveEntryOf(state);
    if (!entry || submissionId === undefined || attempt === undefined)
        return;
    if (action.origin && (action.origin.sessionId !== entry.sessionId
        || action.origin.instance !== entry.instance))
        return;
    const finish = entry.submissions.begin(submissionId, attempt);
    if (!finish)
        return;
    let settled = false;
    return (event, phase) => {
        const data = event.payload;
        if (!data || typeof data !== 'object' || Array.isArray(data) || data.submissionId !== submissionId) {
            throw new Error('Submission receipt identity mismatch');
        }
        if (settled)
            return;
        if (phase === 'progress') {
            if (currentLiveEntryOf(state) !== entry)
                return;
        }
        else {
            if (!finish())
                return;
            settled = true;
        }
        if (state.disposed || liveTableOf(state).get(entry.sessionId) !== entry)
            return;
        entry.submissions.deferred.push({
            ...event,
            sessionId: entry.sessionId,
            payload: { ...data, instance: entry.instance, attempt },
        });
        flushSubmissionReceipts(state, entry);
    };
}
export function flushSubmissionReceipts(state, entry) {
    const { deferred } = entry.submissions;
    while (deferred.length && !state.disposed && state.tuiReady && state.native
        && currentLiveEntryOf(state) === entry && (!state.deliveredWindow || state.deliveredWindow.instance === entry.instance)) {
        // A throwing bridge may already have accepted this receipt. Never replay
        // it or run the submission again in response to the transport error.
        pushControlNew(state, deferred.shift());
    }
}
/** Return false before handing off an expired steer so the composer keeps its original draft. */
export function deliverSubmission(state, agent, admitted, mode, message) {
    const stopped = state.submitLane.stopEpoch(agent) !== admitted;
    if (mode === 'steer') {
        if (stopped || agent.status !== 'running')
            return false;
        agent.steer(message);
    }
    else if (stopped) {
        agent.send(message, 'next-turn', false);
    }
    else {
        agent.followup(message);
    }
    return true;
}
/** Observe the official post-commit append boundary for one synchronous
 * handoff. A receipt fact only; no message copy, log rewrite, or retry.
 * Session.append invokes these observers synchronously after its log push.
 * The observer remains decisive even if the Inbox has already been claimed.
 */
export function observeSubmissionAcceptance(agent, id) {
    let committed = false;
    let observing = false;
    let dispose;
    const ctx = agent.ctx;
    if (ctx?.on !== undefined) {
        dispose = ctx.on('session/event', (session, event) => {
            if (session === agent.session && event.type === 'agent/inbox/spliced'
                && event.data.inserted.some((message) => messageId(message) === id))
                committed = true;
        });
        observing = true;
    }
    return {
        accepted: () => { committed = true; },
        acceptance: () => {
            if (committed)
                return 'accepted';
            // The public Inbox is a second authoritative positive signal, useful
            // when an observer surface is unavailable. Absence alone proves nothing.
            try {
                if ([...agent.inbox.nextTurn, ...agent.inbox.nextStep].some((message) => messageId(message) === id)) {
                    return 'accepted';
                }
            }
            catch { /* unavailable seam: report unknown below */ }
            return observing ? 'not-accepted' : 'unknown';
        },
        dispose: () => dispose?.(),
    };
}
//# sourceMappingURL=submission-receipt.js.map