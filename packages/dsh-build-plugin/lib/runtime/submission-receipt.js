import { messageId } from './submission-queue.js';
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