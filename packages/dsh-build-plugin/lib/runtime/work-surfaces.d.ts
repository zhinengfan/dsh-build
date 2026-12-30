import type { ReceiptSink } from './submission-receipt.js';
import { MemberRuns, type MemberEdge, type SubagentSurfaceEntry, type TeamProjection, type TeamSurface } from './team-session.js';
import { TeamMode } from './team-mode.js';
import { SessionId, type SessionEvent } from '@deepseek-ai/dsh-session';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { JobRegistry, JobView } from '@deepseek-ai/dsh-jobs';
import type { SubagentInterruptAuthority } from '@deepseek-ai/dsh-subagent';
import { type ProjectionRead } from './projection-read.js';
import type { PresentationProjector } from '../projection.js';
import type { PresentationEvent, TuiAction } from '../types.js';
import type { OriginEventLike } from './task-origin.js';
import type { ThemeSetting } from '../config/theme.js';
/** The observer cannot consume the model's cursor or the producer's final result. */
export type JobsSurface = Pick<JobRegistry, 'list' | 'get' | 'readAt' | 'kill' | 'events' | 'attachController'>;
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
    listDescendants(rootSessionId: ReturnType<typeof SessionId>, signal?: AbortSignal): Promise<readonly SubagentSurfaceEntry[]>;
    interrupt(targetSessionId: ReturnType<typeof SessionId>, authority: SubagentInterruptAuthority): void;
}
export interface SessionObservationLike {
    readonly header: {
        id: string;
        origin?: string;
        cwd?: string;
        parentSession?: string;
    };
    readonly inheritedEventCount?: number;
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
    jobStops?: Map<string, number>;
    historyEnd?: number;
    sessionId: string;
    generation: number;
    agent: Agent;
    jobs?: JobsSurface;
    subagents?: SubagentSurface;
    team?: TeamSurface;
    teamMode?: TeamMode;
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
     * automatic reads, no `job_output` events; switching to it mid-flight drops
     * pending batches and re-anchors read cursors at the current totals, so
     * re-enabling never replays the off window's bytes. `>0` coalesces dense
     * `output` pulses into one event per window; settlements always flush
     * immediately.
     */
    jobOutputThrottleMs?: () => number;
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
    private readonly mode?;
    private refreshOwed;
    private readonly abort;
    private readonly disposers;
    private jobs;
    private readonly runs;
    private readonly streams;
    private roster;
    private catalogReady;
    private readonly providers;
    private readonly readOnly;
    private readonly settlements;
    private get subagents();
    private readonly origins;
    private readonly output?;
    private readonly stops;
    /** Per-live-descendant disposers for its own edge/catalog watchers. */
    private readonly descendantWatchers;
    /** The currently open read-only child transcript, if any. */
    private transcript;
    constructor(options: WorkSurfaceBridgeOptions);
    /** This bridge's caller identity for the session-fenced jobs surface. */
    private caller;
    /** the notification throttle window in ms (0 = notifications disabled). */
    private throttleWindowMs;
    start(): Promise<void>;
    private recordSettlement;
    ingestSessionEvent(event: OriginEventLike): void;
    noteEdge(edge: MemberEdge): void;
    private ownedAgent;
    /** Child catalogs can become durable after the root receives the start. */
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
    private controls;
    private member;
    refresh(initial?: boolean): Promise<void>;
    private publish;
    private isLive;
    private visibleJob;
    /** The status lane consumes the same caller-owned rows as the panel. */
    ownedJobs(): JobView[];
    private readRoster;
    private onJobEvent;
    private jobRows;
    follow(jobId: string | undefined, requestId: string): void;
    kill(jobId: string): void;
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
