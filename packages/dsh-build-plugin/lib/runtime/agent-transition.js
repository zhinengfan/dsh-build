export const AGENT_TRANSITION_PHASES = [
    'freeze-input',
    'quiesce-source',
    'flush-source',
    'fork-child',
    'dispose-source-handle',
    'create-child',
    'rebind-child',
    'commit-child',
    'restore-input',
];
/**
 * （保活切换状态机）：switch-observe 相位序。切走不再取消源回合、
 * 不再拆源句柄——句柄与会话绑定活进「活会话表」，切换从「拆了重来」变成
 * 「只换我在看哪一个」
 *
 *   freeze → flush source（落盘合同不变）→ register source（观察
 *   面卸下、句柄+绑定整组活进活会话表）→ 观察重绑 target（表内活会话 =
 *   重绑现有句柄，**不调 `agents.resume`**；冷目标 = 既有
 *   `createOrResumeAgent`）→ commit → restore input。
 *
 * 与 的 resume-existing 序（`quiesce-source` + `dispose-source-handle`
 * 两相位、post-dispose 从 persistence resume 回 source）的机制差：那两相位
 * **退役**（切走零 cancel、零 dispose、零 `clear()`）；`submitLane.whenIdle`
 * 不再出现在相位序里属相位序删步，不是改 lane 语义。失败分层随 dispose 相位
 * 消失而重定义（合同 6「回滚与失败语义不变」——三句逐字保留，机制改写）：
 * register 完成前失败 = 什么都没换，仅恢复输入；register 之后、commit 之前
 * 失败 = rollback = **重绑活的 source 句柄** + 重放批（不再从 persistence
 * `agents.resume` 回 source）；重绑 source 自身失败 = fatal fail closed →
 * 统一 teardown。recoveryGeneration 结构与 / 相同。
 *
 * `transitionToExisting`（resume-existing 八相位机）已
 * 随 被本方法取代并删除——仓库内零生产调用、冷目标臂折在 `rebindTarget`
 * 相位内，且现行合同（session-branching-transition「忙时切换与活会话表」）
 * 只认本相位序。
 */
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
/**
 * Coordinates the public DSH single-active-agent transition sequence.
 * Generation changes invalidate old async delivery before any durable handle is
 * replaced; post-dispose recovery receives a second fresh generation.
 */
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
    async transition(deps) {
        if (this.running)
            throw new TransitionInProgressError();
        this.running = true;
        const generation = ++this.generationValue;
        let fork;
        let child;
        let sourceDisposed = false;
        let sourceDisposeStarted = false;
        const phase = async (name, operation) => {
            deps.onPhase?.(name, this.generationValue);
            return await operation();
        };
        try {
            await phase('freeze-input', () => deps.freezeInput());
            await phase('quiesce-source', () => deps.quiesceSource());
            await phase('flush-source', () => deps.flushSource());
            fork = await phase('fork-child', () => deps.forkChild());
            await phase('dispose-source-handle', () => {
                deps.assertCurrent(false);
                sourceDisposeStarted = true;
                return deps.disposeSourceHandle();
            });
            sourceDisposed = true;
            child = await phase('create-child', () => {
                // Ownership transfers at the call, even when agent creation rejects.
                deps.assertCurrent(true);
                const pending = fork;
                fork = undefined;
                return pending.create();
            });
            const binding = await phase('rebind-child', () => deps.rebindChild(child, generation));
            await phase('commit-child', () => deps.commitChild(binding, generation));
            await phase('restore-input', () => deps.restoreInput());
            return { status: 'committed', generation };
        }
        catch (error) {
            try {
                if (fork !== undefined)
                    await fork.close();
                else if (child !== undefined)
                    await deps.cleanupChild(child);
            }
            catch (cleanupError) {
                error = new AggregateError([error, cleanupError], 'Branch transition and cleanup failed');
            }
            if (sourceDisposeStarted && !sourceDisposed) {
                // Binding teardown may already have happened, and handle ownership is
                // uncertain. Never restore input or publish a replacement agent.
                await deps.failClosed(error);
                return { status: 'fatal', generation, error, recoveryError: error };
            }
            if (!sourceDisposed) {
                await deps.restoreInput();
                return { status: 'rolled-back', generation, error };
            }
            const recoveryGeneration = ++this.generationValue;
            try {
                const parent = await deps.resumeParent(recoveryGeneration);
                const binding = await deps.rebindParent(parent, recoveryGeneration);
                await deps.commitParent(binding, recoveryGeneration);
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
    /**
     * 保活切换：switch-observe 相位序（SWITCH_OBSERVE_PHASES）。
     * 与 `transition`（fork/rewind）共用同一条 generation/rollback 机制；失败
     * 分层随 dispose 相位消失而重定义（合同 6 三句逐字保留、机制改写）：
     *
     * - `registerSource` 完成前失败：什么都没换（source 仍是当前窗口）——仅
     *   恢复输入，rolled-back（旧序 pre-dispose 分层的对应物）；
     * - register 之后、commit 之前失败：rollback = `rebindSource` 重绑**活的**
     *   source 句柄 + 重放批，新 recoveryGeneration（旧序 post-dispose 分层的
     *   对应物；不再有 persistence resume）；
     * - 重绑 source 自身失败：fatal → `failClosed` → 统一 teardown。
     */
    async transitionObserve(deps) {
        if (this.running)
            throw new TransitionInProgressError();
        this.running = true;
        const generation = ++this.generationValue;
        let target;
        let targetCleaned = false;
        let sourceRegistered = false;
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
            target = await phase('rebind-target', () => deps.rebindTarget(generation));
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
                const binding = await deps.rebindSource(recoveryGeneration);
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