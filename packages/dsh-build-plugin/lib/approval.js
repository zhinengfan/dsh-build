/** One answerer per agent; keyed by callId (fallback: toolName). */
export class ApprovalAnswerer {
    pending = new Map();
    /** Key shared with the TUI approval node (callId ?? toolName). */
    static keyOf(callId, toolName) {
        return callId !== undefined && callId.length > 0 ? callId : toolName;
    }
    /**
     * Register the agent-scoped answerer. Returns the disposer (removed on
     * teardown / fiber unload via the agent-scoped ctx).
     */
    install(agent) {
        return agent.ctx.on('approval/request', (req, _next) => new Promise((resolve) => {
            const key = ApprovalAnswerer.keyOf(req.callId, req.toolName);
            this.pending.set(key, { resolve });
            req.signal?.addEventListener('abort', () => {
                if (this.pending.delete(key))
                    resolve('cancelled');
            }, { once: true });
        }));
    }
    /** The user answered: resolve the pending runtime request (if any). */
    decide(key, outcome) {
        const pending = this.pending.get(key);
        if (pending === undefined)
            return false;
        this.pending.delete(key);
        pending.resolve(outcome);
        return true;
    }
    /** Unresolved request count (resume guard data source). */
    pendingCount() {
        return this.pending.size;
    }
    /**
     * 未决审批 key 全量枚举 —— 「零永久搁置」的可核查面（
     * 审批半：切走后表项必须仍可枚举、可被 decide 命中）。只读；顺序 = 登记
     * 序（Map 插入序），不作合同。 */
    pendingKeys() {
        return [...this.pending.keys()];
    }
    /** Abort every pending request (teardown): resolves `'cancelled'`. */
    clear() {
        for (const { resolve } of this.pending.values())
            resolve('cancelled');
        this.pending.clear();
    }
}
//# sourceMappingURL=approval.js.map