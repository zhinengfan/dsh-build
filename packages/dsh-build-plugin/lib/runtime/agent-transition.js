/** Session switches and branches retain the source handle. Only the
 * observation changes, after the source flush and target preparation. */
export const SWITCH_OBSERVE_PHASES = [
    'freeze-input',
    'flush-source',
    'register-source',
    'rebind-target',
    'commit-target',
    'restore-input',
];
/**
 * Render a transition outcome's original error for the
 * log. The coordinator carries the host's own failure (e.g. the
 * `SessionFormatUnsupportedError` that made a `/resume` target unusable) on
 * `outcome.error`; the user-facing command_result is deliberately neutral, so
 * WITHOUT logging this the rollback reason was invisible (the tmux
 * acceptance blocker diagnosis path). Errors keep their stack; non-Errors
 * fall back to String().
 */
const CLEANUP_CAUSE = Symbol.for('dsh-build.cleanup-cause');
const MAX_ERROR_DEPTH = 4;
const MAX_ERROR_NODES = 24;
const MAX_CAUSE_ENTRIES = 8;
function renderTransitionError(value, state, depth) {
    if (depth > MAX_ERROR_DEPTH)
        return '[depth limit]';
    if (value === null || value === undefined)
        return String(value);
    if (typeof value !== 'object')
        return String(value);
    if (state.seen.has(value))
        return '[circular cause]';
    if (state.nodes >= MAX_ERROR_NODES)
        return '[cause limit]';
    state.seen.add(value);
    state.nodes += 1;
    if (value instanceof Error) {
        let head;
        try {
            head = value.stack ?? `${value.name}: ${value.message}`;
        }
        catch {
            head = `${value.name}: ${value.message}`;
        }
        const sections = [head];
        const aggregate = value.errors;
        if (Array.isArray(aggregate) && aggregate.length > 0) {
            for (const inner of aggregate.slice(0, MAX_CAUSE_ENTRIES)) {
                sections.push(`[aggregate] ${renderTransitionError(inner, state, depth + 1)}`);
            }
        }
        let cause;
        try {
            cause = value.cause;
        }
        catch {
            cause = undefined;
        }
        if (cause !== undefined) {
            sections.push(`[cause] ${renderTransitionError(cause, state, depth + 1)}`);
        }
        let cleanup;
        try {
            cleanup = value[CLEANUP_CAUSE];
        }
        catch {
            cleanup = undefined;
        }
        if (cleanup !== undefined && cleanup !== cause) {
            sections.push(`[cleanup] ${renderTransitionError(cleanup, state, depth + 1)}`);
        }
        return sections.length === 1 ? head : sections.join('\n');
    }
    if (Array.isArray(value)) {
        return value.slice(0, MAX_CAUSE_ENTRIES)
            .map((inner) => renderTransitionError(inner, state, depth + 1))
            .join(', ');
    }
    let keys = [];
    try {
        keys = Object.keys(value).slice(0, MAX_CAUSE_ENTRIES);
    }
    catch {
        return '[unrenderable cause]';
    }
    return `{${keys
        .map((key) => {
        let inner;
        try {
            inner = value[key];
        }
        catch {
            inner = '[unreadable]';
        }
        return `${key}: ${renderTransitionError(inner, state, depth + 1)}`;
    })
        .join(', ')}}`;
}
/**
 * Render a transition failure for the operator log. A normal no-cause Error
 * keeps its exact stack (stable formatting); bounded, cycle-safe cause /
 * AggregateError.errors / cleanup-cause sections are appended only when
 * present.
 */
export function describeTransitionError(error) {
    return renderTransitionError(error, { seen: new Set(), nodes: 0 }, 0);
}
export class TransitionInProgressError extends Error {
    constructor() {
        super('an agent transition is already in progress');
        this.name = 'TransitionInProgressError';
    }
}
export class AgentTransitionCoordinator {
    generationValue = 0;
    running = false;
    idleResolvers = [];
    get generation() {
        return this.generationValue;
    }
    get inProgress() {
        return this.running;
    }
    /** Resolve once the current transition settles; immediate when idle. */
    whenIdle() {
        if (!this.running)
            return Promise.resolve();
        return new Promise((resolve) => { this.idleResolvers.push(resolve); });
    }
    markIdle() {
        this.running = false;
        for (const resolve of this.idleResolvers.splice(0))
            resolve();
    }
    capture(identity) {
        return { generation: this.generationValue, identity };
    }
    accepts(token, current) {
        return token.generation === this.generationValue
            && current !== null
            && token.identity.sessionId === current.sessionId
            && token.identity.agentRef === current.agentRef;
    }
    /** Until registerSource succeeds the original window remains installed.
     * Later failures rebind the same living source in a fresh generation. */
    async transitionObserve(deps) {
        if (this.running)
            throw new TransitionInProgressError();
        this.running = true;
        const generation = ++this.generationValue;
        let target;
        let targetCleaned = false;
        let sourceRegistered = false;
        const delivery = { stage: 'unbound' };
        const phase = async (name, operation) => {
            deps.onPhase?.(name, this.generationValue);
            return await operation();
        };
        const cleanupTarget = async () => {
            if (target === undefined || targetCleaned)
                return;
            targetCleaned = true;
            await deps.cleanupTarget(target);
        };
        try {
            await phase('freeze-input', () => deps.freezeInput());
            await phase('flush-source', () => deps.flushSource());
            await phase('register-source', () => deps.registerSource());
            sourceRegistered = true;
            target = await phase('rebind-target', () => deps.rebindTarget(generation, delivery));
            await phase('commit-target', () => deps.commitTarget(target, generation));
            await phase('restore-input', () => deps.restoreInput());
            return { status: 'committed', generation };
        }
        catch (error) {
            try {
                await cleanupTarget();
            }
            catch {
                // Preserve the transition failure. Cleanup is best-effort and idempotent.
            }
            if (!sourceRegistered) {
                // Nothing changed hands yet: the source is still the current window.
                await deps.restoreInput();
                return { status: 'rolled-back', generation, error };
            }
            // Post-register rollback: rebind the LIVING source handle under a fresh
            // generation (keep-alive semantics — the source was never disposed, so
            // there is nothing to re-resume from persistence).
            const recoveryGeneration = ++this.generationValue;
            try {
                const binding = await deps.rebindSource(recoveryGeneration, delivery);
                await deps.commitSource(binding, recoveryGeneration);
                await deps.restoreInput();
                return { status: 'rolled-back', generation: recoveryGeneration, error };
            }
            catch (recoveryError) {
                await deps.failClosed(recoveryError);
                return { status: 'fatal', generation: recoveryGeneration, error, recoveryError };
            }
        }
        finally {
            this.markIdle();
        }
    }
}
//# sourceMappingURL=agent-transition.js.map