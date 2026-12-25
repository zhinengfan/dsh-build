/**
 * Task-panel origin classification (B plan).
 *
 * The host has no `background` field on `JobView`. The only observable proxy
 * this plugin may use is the exact `callId` correlation recorded in the
 * durable Session Log:
 *
 * - `job/registered` / `job/settled` carry the creating `toolCall`
 *   (`callId`, `rootCallId`), or nothing when the producer was created outside
 *   a model tool call.
 * - `tool/call` witnesses that the call exists and whether the arguments
 *   explicitly declare `run_in_background: true`.
 * - `tool/result` (and the PTC dispatch pair) witnesses that the call settled.
 *
 * The rules below are a pure set function: event order and replay direction do
 * not matter, duplicate events are idempotent, and missing information falls
 * to `unknown` instead of guessing foreground/background. `unknown` rows stay
 * visible and controllable in the manual pane but never auto-open the pane and
 * never count in the `◎` summary. The tracker stores classification inputs
 * only — it is never a second authority for job state; `ctx.jobs` remains the
 * only source of ids/status/output.
 */
export type TaskOrigin = 'background' | 'foreground' | 'unknown';
export interface JobCallRecord {
    readonly callId?: string;
    readonly rootCallId?: string;
}
/** The structural subset of a durable Session event this tracker consumes. */
export interface OriginEventLike {
    readonly type: string;
    readonly data?: unknown;
}
/**
 * The call identities a tool event can classify: the exact call plus, for a
 * nested PTC dispatch, the root invocation. Empty for job lifecycle events
 * (the registry event drives that snapshot, not the origin tracker).
 */
export declare function originEventCallIds(event: OriginEventLike): string[];
export declare class TaskOriginTracker {
    /** job id → durable creating call identity. */
    private readonly jobCall;
    /** call ids whose `tool/call` (or PTC dispatch-start) we have witnessed. */
    private readonly callSeen;
    /** call ids whose result/dispatch settled. */
    private readonly callSettled;
    /** call ids explicitly declaring `run_in_background: true`. */
    private readonly declared;
    reset(): void;
    /** Seed from a full authoritative replay (startup / resume / resync). */
    seed(events: readonly OriginEventLike[]): void;
    /** Ingest one durable event. Returns whether classification inputs changed
     * (the caller may then refresh a live snapshot). */
    feed(event: OriginEventLike): boolean;
    /** Classify one live job by the call that created it. */
    origin(jobId: string): TaskOrigin;
    private classifyCall;
    /** The durable creating-call witness for one job (read-only). */
    jobCalls(jobId: string): JobCallRecord | undefined;
    /**
     * Lifecycle cleanup: a removed job no longer needs its creating witness.
     * Reclaim the call sets that no remaining job references; a call still
     * awaited by a registration is intentionally left alone (we only remove the
     * forgotten job's own ids).
     */
    forgetJob(jobId: string): void;
    /** Test/diagnostic introspection: number of jobs with a creating witness. */
    knownJobs(): number;
}
