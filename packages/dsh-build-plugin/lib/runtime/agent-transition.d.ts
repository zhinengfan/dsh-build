import type { SessionData } from '@deepseek-ai/dsh-session-data';
export declare const AGENT_TRANSITION_PHASES: readonly ["freeze-input", "quiesce-source", "flush-source", "fork-child", "dispose-source-handle", "create-child", "rebind-child", "commit-child", "restore-input"];
export type AgentTransitionPhase = (typeof AGENT_TRANSITION_PHASES)[number];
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
export declare const SWITCH_OBSERVE_PHASES: readonly ["freeze-input", "flush-source", "register-source", "rebind-target", "commit-target", "restore-input"];
export type SwitchObservePhase = (typeof SWITCH_OBSERVE_PHASES)[number];
/**
 * Render a transition failure for the operator log. A normal no-cause Error
 * keeps its exact stack (stable formatting); bounded, cycle-safe cause /
 * AggregateError.errors / cleanup-cause sections are appended only when
 * present.
 */
export declare function describeTransitionError(error: unknown): string;
export interface DeliveryIdentity {
    readonly sessionId: string;
    readonly agentRef: object;
}
export interface DeliveryToken {
    readonly generation: number;
    readonly identity: DeliveryIdentity;
}
/** A durable child whose write handle has not yet been handed to the host. */
export interface PendingFork<Handle> extends Pick<SessionData, 'close'> {
    readonly id: string;
    create(): Promise<Handle>;
}
export interface AgentTransitionDependencies<Handle, Binding> {
    freezeInput(): void | Promise<void>;
    quiesceSource(): void | Promise<void>;
    flushSource(): void | Promise<void>;
    forkChild(): Promise<PendingFork<Handle>>;
    assertCurrent(sourceDisposed: boolean): void;
    disposeSourceHandle(): void | Promise<void>;
    rebindChild(child: Handle, generation: number): Binding | Promise<Binding>;
    commitChild(binding: Binding, generation: number): void | Promise<void>;
    cleanupChild(child: Handle): void | Promise<void>;
    resumeParent(generation: number): Handle | Promise<Handle>;
    rebindParent(parent: Handle, generation: number): Binding | Promise<Binding>;
    commitParent(binding: Binding, generation: number): void | Promise<void>;
    restoreInput(): void | Promise<void>;
    failClosed(error: unknown): void | Promise<void>;
    onPhase?(phase: AgentTransitionPhase, generation: number): void;
}
export type AgentTransitionOutcome = {
    readonly status: 'committed';
    readonly generation: number;
} | {
    readonly status: 'rolled-back';
    readonly generation: number;
    readonly error: unknown;
} | {
    readonly status: 'fatal';
    readonly generation: number;
    readonly error: unknown;
    readonly recoveryError: unknown;
};
/**
 * switch-observe 的接缝。与 resume-existing 序的差异即合
 * 同差——无 `quiesceSource`/`disposeSourceHandle`/`resumeSource`：切走零
 * cancel 零拆句柄；rollback（`rebindSource`）重绑的是**仍活着的** source
 * 句柄，不走 persistence。`registerSource` 把 source 卸下观察面并登记进活
 * 会话表（之后 source 恒活，任何失败都不再处于「句柄所有权不确定」态——
 * 旧序的 dispose 窗口 fatal 分层随之消失）。
 */
export interface SwitchObserveDependencies<Target, Binding> {
    freezeInput(): void | Promise<void>;
    flushSource(): void | Promise<void>;
    registerSource(): void | Promise<void>;
    rebindTarget(generation: number): Target | Promise<Target>;
    commitTarget(binding: Target, generation: number): void | Promise<void>;
    /** Best-effort undo of a partially bound target. Live-table targets are
     * intact by construction (nothing was disposed) and clean up to a no-op;
     * cold targets dispose their half-built surfaces + fresh handle. */
    cleanupTarget(target: Target): void | Promise<void>;
    /** Rebind the LIVING source (still in the live table — never disposed). The
     * implementation resolves the source entry itself; there is nothing to
     * re-resume from persistence. */
    rebindSource(generation: number): Binding | Promise<Binding>;
    commitSource(binding: Binding, generation: number): void | Promise<void>;
    restoreInput(): void | Promise<void>;
    failClosed(error: unknown): void | Promise<void>;
    onPhase?(phase: SwitchObservePhase, generation: number): void;
}
export declare class TransitionInProgressError extends Error {
    constructor();
}
/**
 * Coordinates the public DSH single-active-agent transition sequence.
 * Generation changes invalidate old async delivery before any durable handle is
 * replaced; post-dispose recovery receives a second fresh generation.
 */
export declare class AgentTransitionCoordinator<Handle, Binding> {
    private generationValue;
    private running;
    private idleResolvers;
    get generation(): number;
    get inProgress(): boolean;
    /** Resolve once the current transition settles; immediate when idle. */
    whenIdle(): Promise<void>;
    private markIdle;
    capture(identity: DeliveryIdentity): DeliveryToken;
    accepts(token: DeliveryToken, current: DeliveryIdentity | null): boolean;
    transition(deps: AgentTransitionDependencies<Handle, Binding>): Promise<AgentTransitionOutcome>;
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
    transitionObserve<SwitchTarget, SwitchBinding>(deps: SwitchObserveDependencies<SwitchTarget, SwitchBinding>): Promise<AgentTransitionOutcome>;
}
