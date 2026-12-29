import { bindRequest, matchesRequest, requestControl } from './runtime/window-control.js';
/** The host never hands the approval/asked audit ID to this waterfall.
 * Even repeated calls without a callId have distinct callbacks and signals. */
export class ApprovalAnswerer {
    owner;
    push;
    pending = new Map();
    constructor(owner, push) {
        this.owner = owner;
        this.push = push;
    }
    install(agent) {
        return agent.ctx.on('approval/request', (request, next) => {
            if (request.agent !== agent || agent.session.id !== this.owner.sessionId)
                return next();
            const { toolName, callId, reason, displayReason, signal } = request;
            if (signal?.aborted)
                return Promise.resolve('cancelled');
            const binding = bindRequest(this.owner, 'approval', callId);
            const event = requestControl('approval_request', binding, {
                toolName, ...(reason === undefined ? {} : { reason }),
                ...(displayReason && { displayReason: {
                        en: displayReason.en, ...(displayReason.zh === undefined ? {} : { zh: displayReason.zh }),
                    } }),
            });
            return new Promise((resolve) => {
                const withdraw = () => finish('cancelled');
                const finish = (outcome) => {
                    if (!this.pending.delete(binding.requestId))
                        return;
                    signal?.removeEventListener('abort', withdraw);
                    resolve(outcome);
                    this.push(requestControl('approval_decided', binding, { outcome }));
                };
                this.pending.set(binding.requestId, { binding, event, finish });
                signal?.addEventListener('abort', withdraw, { once: true });
                try {
                    this.push(event);
                }
                catch {
                    finish('unavailable');
                }
            });
        });
    }
    decide(action) {
        const pending = this.pending.get(action.requestId);
        if (!pending || !matchesRequest(pending.binding, action))
            return false;
        pending.finish(action.type === 'approve' ? 'allowed-once' : 'rejected');
        return true;
    }
    repushPending() {
        for (const { event } of this.pending.values())
            this.push(event);
    }
    pendingCount() {
        return this.pending.size;
    }
    pendingKeys() {
        return [...this.pending.keys()];
    }
    clear() {
        for (const pending of this.pending.values())
            pending.finish('cancelled');
    }
}
//# sourceMappingURL=approval.js.map