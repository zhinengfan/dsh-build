import type { ReceiptSink } from './submission-receipt.js';
import { type TeamProjection, type TeamSurface } from './team-session.js';
import { SessionId, type SessionEvent } from '@deepseek-ai/dsh-session';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { JobId, type JobEvent, type JobEventFilter, type JobView } from '@deepseek-ai/dsh-jobs';
import type { SubagentInterruptAuthority } from '@deepseek-ai/dsh-subagent';
import { type ProjectionRead } from './projection-read.js';
import type { PresentationProjector } from '../projection.js';
import type { PresentationEvent, TuiAction } from '../types.js';
import type { OriginEventLike } from './task-origin.js';
import type { ThemeSetting } from '../config/theme.js';
/**
 * The consumed face of `ctx.jobs` (0.1.7-rc.2 `JobRegistry`). Access is
 * session-fenced: `list`/`get`/`kill` take the caller's `SessionId` (owned +
 * unowned jobs are visible; omission sees only unowned jobs) — the pre-0.1.7
 * `Agent`-typed caller is gone. Lifecycle/output changes arrive through the
 * registry's `events.subscribe(filter, listener)` (the old `onJobsChanged`
 * listener seam no longer exists). adds the observer-side non-consuming
 * `readAt(id, from, caller?)` — the host's `JobOutputRead`; it never moves the
 * model's consuming cursor (that stays with `read`, which this surface
 * deliberately does NOT expose: consuming it would steal the model's bytes).
 */
export interface JobChunkLike {
    /** Absolute offset of the chunk's first byte (verbatim host `JobChunk.at`). */
    readonly at: number;
    /** Chunk text exactly as appended. */
    readonly text: string;
    /** Stream label, when the producer supplied one. */
    readonly channel?: 'stdout' | 'stderr' | 'log';
    /** Bytes immediately before this chunk were lost (producer or retention). */
    readonly gapBefore?: true;
}
/** Host `JobOutputRead`: retained chunks overlapping `[from, total)` plus the resume offset. */
export interface JobOutputReadLike {
    readonly chunks: readonly JobChunkLike[];
    readonly next: number;
    readonly lossy: boolean;
}
export interface JobsSurface {
    list(caller?: SessionId): JobView[];
    get(id: JobId, caller?: SessionId): JobView;
    kill(id: JobId, caller?: SessionId, reason?: string): 'requested' | 'already-finished';
    /** Non-consuming observer read: chunks overlapping `[from, ring total)`. */
    readAt(id: JobId, from: number, caller?: SessionId): JobOutputReadLike;
    readonly events: {
        subscribe(filter: JobEventFilter, listener: (event: JobEvent) => void): () => void;
    };
    attachController(name: string): () => void;
}
/**
 * One `listDescendants` row, mirroring the 0.2.1-rc.5 host shape
 * (`SubagentDescendantListEntry`). The host catalog vocabulary has three
 * reachable child modes: local `'one-shot'`/`'continuable'` entries and
 * `'external'` executions. An external entry is a leaf with no local child
 * Session (`packages/subagent/subagent/src/list-children.ts` skips
 * `readChildren` for it), so it is shown as a child row but cannot offer a
 * local transcript and is not interruptible. The `{ mode: 'unknown' }` catalog
 * arm never reaches this seam: `listDescendants` resolves it into a
 * `{ kind: 'diagnostic', reason: 'unsupported' }` row before the plugin sees
 * it, so the diagnostic union still carries `'unsupported'` (pinned in
 * tests/r6-work-surfaces.test.ts).
 */
export type SubagentSurfaceEntry = {
    readonly kind: 'child';
    readonly id: string;
    readonly activity: 'running' | 'inactive';
    readonly hasChildren: boolean;
    readonly mode: 'one-shot' | 'continuable' | 'external';
    readonly label?: string;
    readonly name?: string;
    readonly parentId: string;
    readonly depth: number;
} | {
    readonly kind: 'diagnostic';
    readonly id: string;
    readonly reason: 'corrupt' | 'unsupported' | 'unavailable';
    readonly parentId: string;
    readonly depth: number;
};
type MemberAction = Extract<TuiAction, {
    type: 'member-submit' | 'member-cancel' | 'member-rename' | 'team-mode';
}>;
type PromptPart = {
    type: 'text';
    text: string;
} | {
    type: 'image';
    mediaType: string;
    data: string;
    name?: string;
};
export interface SubagentSurface {
    capacityOf?(agent: Agent): {
        running: number;
        limit: number;
    };
    rootOf?(agent: Agent): Agent;
    prompt?(request: {
        requestId: string;
        childSessionId: ReturnType<typeof SessionId>;
        delivery: 'queue' | 'steer';
        content: readonly PromptPart[];
    }, signal: AbortSignal): Promise<{
        messageId: string;
    }>;
    interruptByUser?(childSessionId: ReturnType<typeof SessionId>): {
        accepted: true;
    };
    listDescendants(rootSessionId: ReturnType<typeof SessionId>, signal?: AbortSignal): Promise<readonly SubagentSurfaceEntry[]>;
    interrupt(targetSessionId: ReturnType<typeof SessionId>, authority: SubagentInterruptAuthority): void;
}
export interface SessionObservationLike {
    readonly header: {
        id: string;
        origin?: string;
        cwd?: string;
    };
    readonly events: readonly import('@deepseek-ai/dsh-session').SessionEvent[];
    /** Last observed durable seq, or -1 for an empty log (host `cursor`). */
    readonly cursor?: number;
    readonly projections?: ProjectionRead<{
        workingDirectory?: unknown;
    }>;
    [Symbol.dispose](): void;
}
export interface SessionQuerySurface {
    observeSession(sessionId: ReturnType<typeof SessionId>, options?: {
        signal?: AbortSignal;
        projectionMode?: 'all' | 'none';
    }): Promise<SessionObservationLike>;
    readSession(sessionId: ReturnType<typeof SessionId>): Promise<{
        events: readonly import('@deepseek-ai/dsh-session').SessionEvent[];
        inheritedEventCount?: unknown;
    }>;
}
export interface WorkSurfaceBridgeOptions {
    memberRuns?: MemberRuns;
    sessionId: string;
    generation: number;
    agent: Agent;
    jobs?: JobsSurface;
    subagents?: SubagentSurface;
    team?: TeamSurface;
    teamProjection?: () => TeamProjection | undefined;
    sessionQuery?: SessionQuerySurface;
    observeMemberTheme?: (childSessionId: string, cwd?: string) => (() => ThemeSetting | undefined) | undefined;
    projector: () => PresentationProjector;
    push: (event: PresentationEvent) => void;
    live: () => boolean;
    warn?: (message: string) => void;
    /**
     * Authoritative durable Session events (the current log snapshot) used to
     * seed the task-origin tracker before the first snapshot. Origin is a
     * classification derived from exact callId correlation, never a second job
     * state; live events keep the tracker current through
     * `ingestSessionEvent`/`reseed`.
     */
    initialSessionEvents?: readonly OriginEventLike[];
    /**
     * Optional subscription to process-live subagent changes (DSH emits
     * `subagent/start` and `subagent/end` as parent-scoped lifecycle edges). The
     * bridge re-enumerates descendants on each change so a foreground one-shot
     * child (which does not register a `kind: 'subagent'` job and therefore
     * never fires a jobs event) still appears in the Tasks pane. Returns a
     * disposer that the bridge calls on dispose/swap to keep the host listener
     * balanced.
     *
     * RC4 dispatches all runs in this tree to the root context.
     */
    subscribeSubagents?: (onChange: (childSessionId: string, kind?: 'start' | 'end', runId?: string) => void) => () => void;
    /**
     * Live registry for per-agent status and nested catalog changes.
     */
    agents?: {
        get(id: ReturnType<typeof SessionId>): Agent | undefined;
    };
    /**
     * the live throttle window in milliseconds for background-job output
     * notifications, read on every notification decision (a volatile-settings
     * read, so `/settings` edits apply immediately). `off` resolves to 0 and —
     * like an absent getter — disables the notification path entirely: no
     * `readAt` calls, no `job_output` events; switching to it mid-flight drops
     * pending batches and re-anchors read cursors at the current totals, so
     * re-enabling never replays the off window's bytes. `>0` coalesces dense
     * `output` pulses into one event per window; settlements always flush
     * immediately.
     */
    jobOutputThrottleMs?: () => number;
}
/** Terminal facts riding the settlement flush (`payload.settled`). */
export interface JobSettledInfo {
    status: string;
    detail?: string;
    cause: 'producer' | 'kill' | 'teardown';
    awaited: boolean;
    startedAt?: number;
    finishedAt?: number;
}
type MemberRun = {
    runId: string;
    residency: 'resident' | 'exited';
};
export declare class MemberRuns {
    private readonly runs;
    private readonly retired;
    get(id: string): MemberRun | undefined;
    record(id: string, kind: 'start' | 'end', runId: string): boolean;
}
/**
 * Session-bound controller for process-live jobs/subagents and read-only child
 * transcripts. Its snapshots are presentation controls only; durable events
 * remain owned by PresentationProjector and the Session Log.
 */
export declare class WorkSurfaceBridge {
    private readonly options;
    private revision;
    private disposed;
    private refreshing;
    private readonly memberQueue;
    private teamSaving;
    private teamSaveError;
    private refreshOwed;
    private readonly abort;
    private readonly disposers;
    private jobs;
    private readonly runs;
    private readonly streams;
    private subagents;
    /** read cursor per job id (job id → next `readAt` offset). Plugin memory
     * only — a read position, never a second job state. */
    private readonly readOffsets;
    /** B plan: exact-callId three-state origin (classification inputs only). */
    private readonly origins;
    /** Known descendant ids (start edge or a recursive catalog). Only used to
     * route lifecycle refresh; never a task state authority. */
    private readonly descendants;
    /** Per-live-descendant disposers for its own edge/catalog watchers. */
    private readonly descendantWatchers;
    /** The currently open read-only child transcript, if any. */
    private transcript;
    /** in-flight presentation batch per job id (throttle window). */
    private readonly pending;
    /** flush timers per job id (cleared on dispose — zero post-dispose work). */
    private readonly pendingTimers;
    /** last observed notification window (0 = off). The off→on transition is
     * the only boundary that seeds a live cursor; ordinary enabled refreshes must
     * never reset one. */
    private lastThrottleWindowMs;
    constructor(options: WorkSurfaceBridgeOptions);
    /** This bridge's caller identity for the session-fenced jobs surface. */
    private caller;
    /** the notification throttle window in ms (0 = notifications disabled). */
    private throttleWindowMs;
    start(): Promise<void>;
    /**
     * Feed one durable Session event. `subagent/catalog` is the authoritative
     * child-discovery append; it must refresh even though the host publishes
     * `subagent/start` BEFORE the catalog row is durable (the blind spot that
     * left a real, running child invisible for its whole lifetime). Job/tool
     * events refresh only when they change an origin and a live job exists:
     * the visible set or a foreground→background promotion may have moved.
     */
    ingestSessionEvent(event: OriginEventLike): void;
    /** Live (running/stopping) job ids whose creating call appears in `callIds`. */
    private liveJobsForCallIds;
    noteEdge(childSessionId: string, kind: 'start' | 'end', runId?: string): void;
    /**
     * Child catalogs can become durable after the root receives the start.
     */
    private watchDescendant;
    private unwatchDescendant;
    /**
     * Rebuild origin inputs from the authoritative replay after a seq gap. The
     * event log must belong to THIS bridge's session: a background session's gap
     * reaches its entry listener after its own bridge was disposed, and must
     * never reseed the current window's tracker with another session's log.
     * Returns whether the seed was accepted.
     */
    reseed(sessionId: string, events: readonly OriginEventLike[]): boolean;
    private lastCapacity?;
    refreshCapacity(): void;
    private capacity;
    private member;
    refresh(initial?: boolean): Promise<void>;
    kill(jobId: string): void;
    /**
     * F-C: observe the effective notification-window transition. Off→on
     * re-anchors EVERY current owned live job at its CURRENT ring total — an old
     * cursor can predate the off window, and a job created while off may have no
     * cursor at all. This is one known settings transition, not a polling loop
     * and not an ordinary refresh: bytes already present at the boundary stay
     * off-window and are never replayed; bytes appended afterwards are delivered
     * from the seeded cursor. On→off drops every pending batch/timer and
     * re-anchors existing cursors at the current totals immediately.
     */
    private observeThrottleBoundary;
    /** Drop every pending batch/timer and re-anchor existing cursors at the
     * registry's CURRENT totals. Off-window bytes never replay. */
    private discardAllPendingForOff;
    /** `registered`: a job whose registration we witnessed starts its stream at 0. */
    private noteJobRegistered;
    /**
     * the throttle is (now) off — drop the job's pending batch
     * and timer, and re-anchor its read cursor at the registry's CURRENT total,
     * so bytes appended during the off window are never replayed when the
     * notifications are re-enabled. A job we hold no bookkeeping for is left
     * untouched (first-seen anchoring covers it on re-enable).
     */
    private discardPendingOutputForOff;
    /**
     * `removed`: the job left the visible set (settled already recycles the
     * bookkeeping; removed aligns with it). Recycle the read cursor plus the
     * pending batch/timer — a removed job can never be read again, and a stray
     * timer would push a notification for a bare id.
     */
    private noteJobRemoved;
    /**
     * `output`: the ring total advanced — take ONE non-consuming delta from the
     * read cursor and accumulate it into the job's pending batch. Offsets are
     * strictly the previous cursor → this read's `next` (no reread, no gap);
     * a job first seen mid-stream starts at the CURRENT total (the
     * pre-subscription prefix is not fabricated into notifications).
     */
    private noteJobOutput;
    private scheduleOutputFlush;
    /**
     * `settled`: the stream ended. Flush any pending batch plus one final
     * non-consuming tail delta immediately (bypassing the throttle) with the
     * terminal facts attached; a job with no subscribed stream still gets the
     * terminal summary row (chunks stay empty — no fabricated history).
     */
    private noteJobSettled;
    /**
     * Flush one job's batch as a `job_output` control event. Zero durable
     * writes: the event always carries the control sentinel seq and
     * `control: true`, and the Rust side keeps it out of the Session Log fold.
     */
    private flushJobOutput;
    private exactRoot;
    memberQuoteEvent(child: string, seq: number): Promise<SessionEvent | undefined>;
    memberAction(action: MemberAction, settle?: ReceiptSink): Promise<void>;
    private memberReceipt;
    private isExternalReceipt;
    private pushMemberQueue;
    private bindTranscriptTail;
    interrupt(childSessionId: string): void;
    openTranscript(childSessionId: string): Promise<void>;
    /**
     * Release the host-side live transcript subscription. Called when the
     * read-only surface closes (Esc), when another child is opened, and on
     * bridge dispose. Idempotent; a foreign child id never closes the current
     * transcript.
     */
    closeTranscript(childSessionId?: string): void;
    /**
     * Append one newly durable child Session event to the open transcript. The
     * same product projector folds it (so tool results pair with their calls by
     * exact callId exactly like the initial cut); the Session Log stays the only
     * message authority.
     */
    private ingestTranscriptEvent;
    private pushTranscript;
    private pushTranscriptUpdate;
    /**
     * Keep the open transcript's top bar aligned with the authoritative
     * descendant catalog after each refresh: a child that settles becomes
     * "not resident" without the user closing and reopening the transcript. An
     * update is pushed only when a displayed fact actually changed.
     */
    private syncTranscriptFromCatalog;
    dispose(): void;
    private notice;
    private error;
}
export {};
