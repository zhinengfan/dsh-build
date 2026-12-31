/** Session switches and branches retain the source handle. Only the
 * observation changes, after the source flush and target preparation. */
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
/** Native accepts the window address before it accepts a large history. */
export interface WindowDelivery {
    stage: 'unbound' | 'bound' | 'sealed' | 'published';
}
export interface SwitchObserveDependencies<Target, Binding> {
    freezeInput(): void | Promise<void>;
    flushSource(): void | Promise<void>;
    registerSource(): void | Promise<void>;
    rebindTarget(generation: number, delivery: WindowDelivery): Target | Promise<Target>;
    commitTarget(binding: Target, generation: number): void | Promise<void>;
    /** Best-effort undo of a partially bound target. Live-table targets are
     * intact by construction (nothing was disposed) and clean up to a no-op;
     * cold targets dispose their half-built surfaces + fresh handle. */
    cleanupTarget(target: Target): void | Promise<void>;
    /** Rebind the LIVING source (still in the live table — never disposed). The
     * implementation resolves the source entry itself; there is nothing to
     * re-resume from persistence. */
    rebindSource(generation: number, delivery: Readonly<WindowDelivery>): Binding | Promise<Binding>;
    commitSource(binding: Binding, generation: number): void | Promise<void>;
    restoreInput(): void | Promise<void>;
    failClosed(error: unknown): void | Promise<void>;
    onPhase?(phase: SwitchObservePhase, generation: number): void;
}
export declare class TransitionInProgressError extends Error {
    constructor();
}
export declare class AgentTransitionCoordinator {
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
    /** Until registerSource succeeds the original window remains installed.
     * Later failures rebind the same living source in a fresh generation. */
    transitionObserve<SwitchTarget, SwitchBinding>(deps: SwitchObserveDependencies<SwitchTarget, SwitchBinding>): Promise<AgentTransitionOutcome>;
}
