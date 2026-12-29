import { t } from '../i18n.js';
import { SubmissionQueueProjection } from './submission-queue.js';
import type { ReceiptSink } from './submission-receipt.js';
import { randomUUID } from 'node:crypto';
import { isAbsolute } from 'node:path';
import { ToolPresenter } from '../tools.js';
import { renameSession, type TeamProjection, type TeamSurface } from './team-session.js';
import { SessionId, type SessionEvent } from '@deepseek-ai/dsh-session';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { JobId, type JobEvent, type JobEventFilter, type JobView } from '@deepseek-ai/dsh-jobs';
import type { SubagentInterruptAuthority } from '@deepseek-ai/dsh-subagent';
import { currentProjection, type ProjectionRead } from './projection-read.js';
import type { PresentationProjector } from '../projection.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import type { JsonValue, PresentationEvent, TuiAction } from '../types.js';
import { TaskOriginTracker, originEventCallIds } from './task-origin.js';
import type { OriginEventLike, TaskOrigin } from './task-origin.js';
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
export type SubagentSurfaceEntry =
  | {
      readonly kind: 'child';
      readonly id: string;
      readonly activity: 'running' | 'inactive';
      readonly hasChildren: boolean;
      readonly mode: 'one-shot' | 'continuable' | 'external';
      readonly label?: string;
      readonly name?: string;
      readonly parentId: string;
      readonly depth: number;
    }
  | {
      readonly kind: 'diagnostic';
      readonly id: string;
      readonly reason: 'corrupt' | 'unsupported' | 'unavailable';
      readonly parentId: string;
      readonly depth: number;
    };

type MemberAction = Extract<TuiAction, { type: 'member-submit' | 'member-cancel' | 'member-rename' | 'team-mode' }>;
type PromptPart =
  | { type: 'text'; text: string }
  | { type: 'image'; mediaType: string; data: string; name?: string };

export interface SubagentSurface {
  capacityOf?(agent: Agent): { running: number; limit: number };
  rootOf?(agent: Agent): Agent;
  prompt?(request: {
    requestId: string;
    childSessionId: ReturnType<typeof SessionId>;
    delivery: 'queue' | 'steer';
    content: readonly PromptPart[];
  }, signal: AbortSignal): Promise<{ messageId: string }>;
  interruptByUser?(childSessionId: ReturnType<typeof SessionId>): { accepted: true };
  listDescendants(rootSessionId: ReturnType<typeof SessionId>, signal?: AbortSignal): Promise<readonly SubagentSurfaceEntry[]>;
  interrupt(targetSessionId: ReturnType<typeof SessionId>, authority: SubagentInterruptAuthority): void;
}

export interface SessionObservationLike {
  readonly header: { id: string; origin?: string; cwd?: string };
  readonly events: readonly import('@deepseek-ai/dsh-session').SessionEvent[];
  /** Last observed durable seq, or -1 for an empty log (host `cursor`). */
  readonly cursor?: number;
  readonly projections?: ProjectionRead<{ workingDirectory?: unknown }>;
  [Symbol.dispose](): void;
}

export interface SessionQuerySurface {
  observeSession(
    sessionId: ReturnType<typeof SessionId>,
    options?: { signal?: AbortSignal; projectionMode?: 'all' | 'none' },
  ): Promise<SessionObservationLike>;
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
  subscribeSubagents?: (
    onChange: (childSessionId: string, kind?: 'start' | 'end', runId?: string) => void,
  ) => () => void;
  /**
   * Live registry for per-agent status and nested catalog changes.
   */
  agents?: { get(id: ReturnType<typeof SessionId>): Agent | undefined };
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

/**
 * The 0.1.7-rc.2 `JobView` → presentation JSON projection. The host's
 * `reported` flag (0.1.5) no longer exists and is not sent; `owner` (was
 * `ownerSession`), `progress` and the output ring coordinates (`total`/
 * `earliest`; the spill paths are host-internal and stay out of the
 * presentation DTO) are forwarded — the Rust DTO retains unknown fields, so
 * nothing is lost end-to-end.
 */
/**
 * Clip one `readAt(from, …)` chunk back to the requested cursor. The public
 * seam documents that an offset inside a retained chunk returns the whole
 * chunk (its `at` may precede `from`); already-notified bytes must not be
 * duplicated or leak back into a later batch. Only the real byte coordinates
 * (`at`, `from`) and UTF-8 boundaries are used — never formatted text length
 * or matching. A cursor that would split a multibyte code point advances to
 * the next boundary.
 */
function clipChunkToCursor(
  chunk: JobChunkLike,
  from: number,
): JobChunkLike | undefined {
  if (chunk.at >= from) return chunk;
  const bytes = Buffer.from(chunk.text, 'utf8');
  let skip = from - chunk.at;
  if (skip >= bytes.length) return undefined;
  while (skip < bytes.length && (bytes[skip]! & 0xc0) === 0x80) skip += 1;
  if (skip >= bytes.length) return undefined;
  return {
    ...chunk,
    at: chunk.at + skip,
    text: bytes.subarray(skip).toString('utf8'),
  };
}

function jobToJson(job: JobView, origin: TaskOrigin): Record<string, JsonValue> {
  const out: Record<string, JsonValue> = {
    id: job.id,
    origin,
    kind: job.kind,
    label: job.label,
    status: job.status,
    startedAt: job.startedAt,
    output: { total: job.output.total, earliest: job.output.earliest },
  };
  if (job.owner !== undefined) out.owner = job.owner;
  if (job.outputLimitBytes !== undefined) out.outputLimitBytes = job.outputLimitBytes;
  if (job.progress !== undefined) out.progress = job.progress;
  if (job.detail !== undefined) out.detail = job.detail;
  if (job.finishedAt !== undefined) out.finishedAt = job.finishedAt;
  return out;
}

/**
 * The highest durable seq represented by an observation cut. Prefer the
 * host's explicit `cursor`; fall back to the events' own seqs when an older
 * seam shape omits it (never invent a coordinate).
 */
function transcriptCursor(
  observation: SessionObservationLike,
  events: readonly { readonly seq: number }[],
): number {
  const cursor = Number(observation.cursor);
  if (Number.isFinite(cursor)) return cursor;
  let max = -1;
  for (const event of events) max = Math.max(max, Number(event.seq));
  return max;
}

function memberDirectory(observation: SessionObservationLike, cursor: number, buffered: readonly SessionEvent[]): string | undefined {
  const projected = currentProjection(observation.projections, 'workingDirectory');
  let cwd = observation.header.cwd;
  let directorySeq = -1;
  if (typeof projected === 'string' && isAbsolute(projected) && observation.projections?.asOfSeq === cursor) {
    cwd = projected;
    directorySeq = cursor;
  }
  const advance = (event: SessionEvent) => {
    const seq = Number(event.seq);
    const type: string = event.type;
    if (seq <= directorySeq || type !== 'working-directory/change') return;
    const data = event.data;
    if (typeof data === 'object' && data !== null && 'cwd' in data
      && typeof data.cwd === 'string' && isAbsolute(data.cwd)) {
      cwd = data.cwd;
      directorySeq = seq;
    }
  };
  if (directorySeq < cursor) {
    for (const event of observation.events) {
      if (event.seq <= cursor) advance(event);
    }
  }
  for (const event of buffered) {
    if (event.seq > cursor) advance(event);
  }
  return cwd;
}

function describeMemberFailure(error: unknown): string {
  if (!(error instanceof Error)) return String(error);
  if (error.cause instanceof Error && 'code' in error.cause) {
    switch (error.cause.code) {
      case 'ACTIVATION_LIMIT_REACHED':
      case 'INPUT_CLOSED':
        return error.cause.message;
    }
  }
  return error.message;
}

function subagentToJson(entry: SubagentSurfaceEntry): Record<string, JsonValue> {
  const out: Record<string, JsonValue> = {
    kind: entry.kind,
    id: entry.id,
    parentId: entry.parentId,
    depth: entry.depth,
  };
  if (entry.kind === 'diagnostic') {
    out.reason = entry.reason;
  } else {
    out.activity = entry.activity;
    out.hasChildren = entry.hasChildren;
    out.mode = entry.mode;
    const label = entry.label ?? entry.name;
    if (label !== undefined) out.label = label;
  }
  return out;
}

// background-job output notifications (只读通知档).
//
// The registry stays the sole authority over the output ring. The bridge keeps
// only a READ CURSOR per job id (`readOffsets` — the offset the next `readAt`
// resumes from; a read position, never a second job state) plus an in-flight
// presentation batch per job (`pending`). Every byte reaches the TUI through
// one non-consuming `readAt`; the model's consuming cursor (`read`) is never
// touched, and nothing here writes the Session Log.

/** One accumulated `job_output` batch awaiting its throttle flush. */
interface PendingOutputBatch {
  startedAt: number;
  chunks: JobChunkLike[];
  /** Read cursor at the batch's first pulse (`readAt` offset). */
  fromTotal: number;
  /** Ring total after the latest pulse's read (= last read's `next`). */
  toTotal: number;
  /** True when any pulse's read slid below the retained window head. */
  lossy: boolean;
  /** Distinct channels seen, canonical order applied at flush. */
  channels: Set<string>;
  /** Coalesced `output`-event count (absent from the payload when 1). */
  pulses: number;
  /** Presence-only spill hint from the settlement event's job view, if any. */
  spillPaths?: readonly string[];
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

/** Tail-keep render cap for one flushed batch body (presentation bound, not a
 * data bound — the registry ring owns retention). */
const JOB_OUTPUT_BATCH_MAX_CHARS = 64 * 1024;

/** Canonical channel order for the summary row. */
const JOB_OUTPUT_CHANNELS: ReadonlyArray<NonNullable<JobChunkLike['channel']>> = [
  'stdout',
  'stderr',
  'log',
];

/**
 * One open read-only child transcript. Holds only the projection of the
 * child's durable Session events (presentation domain) plus the live
 * subscription that appends newly durable events. The Session Log stays the
 * single source of truth: nothing here is persisted or fed back into the log.
 */
interface OpenTranscript {
  readonly childSessionId: string;
  readonly projector: PresentationProjector;
  /** Highest child durable seq already represented by a pushed cut. */
  cursor: number;
  /** Events that landed between subscribing and the initial snapshot. */
  buffered: SessionEvent[];
  /** True once the initial cut is pushed; later events go straight out. */
  ready: boolean;
  /** Set when the surface closes or the bridge disposes. */
  closed: boolean;
  disposeTail?: () => void;
  observedAgent?: Agent;
  readTheme?: () => ThemeSetting | undefined;
  theme?: ThemeSetting;
  tools?: ToolPresenter;
  readonly interactive: boolean;
  activity: string;
  mode: string;
  label?: string;
}

type MemberRun = { runId: string; residency: 'resident' | 'exited' };
// The root agent can keep running while its Team window is closed.
export class MemberRuns {
  private readonly runs = new Map<string, MemberRun>();
  private readonly retired = new Set<string>();

  get(id: string): MemberRun | undefined {
    return this.runs.get(id);
  }

  record(id: string, kind: 'start' | 'end', runId: string): boolean {
    const current = this.runs.get(id);
    const key = JSON.stringify([id, runId]);
    if (this.retired.has(key)) return false;
    if (kind === 'end') {
      this.retired.add(key);
      if (current && current.runId !== runId && current.residency === 'resident') return false;
    } else if (current && current.runId !== runId) {
      this.retired.add(JSON.stringify([id, current.runId]));
    }
    this.runs.set(id, { runId, residency: kind === 'start' ? 'resident' : 'exited' });
    return true;
  }
}

/**
 * Session-bound controller for process-live jobs/subagents and read-only child
 * transcripts. Its snapshots are presentation controls only; durable events
 * remain owned by PresentationProjector and the Session Log.
 */
export class WorkSurfaceBridge {
  private revision = 0;
  private disposed = false;
  private refreshing = false;
  private readonly memberQueue = new SubmissionQueueProjection();
  private teamSaving = false;
  private teamSaveError: string | undefined;
  private refreshOwed = false;
  private readonly abort = new AbortController();
  private readonly disposers: Array<() => void> = [];
  private jobs = new Map<string, JobView>();
  private readonly runs: MemberRuns;
  private readonly streams = new Map<string, string>();
  private subagents = new Map<string, SubagentSurfaceEntry>();
  /** read cursor per job id (job id → next `readAt` offset). Plugin memory
   * only — a read position, never a second job state. */
  private readonly readOffsets = new Map<string, number>();
  /** B plan: exact-callId three-state origin (classification inputs only). */
  private readonly origins = new TaskOriginTracker();
  /** Known descendant ids (start edge or a recursive catalog). Only used to
   * route lifecycle refresh; never a task state authority. */
  private readonly descendants = new Set<string>();
  /** Per-live-descendant disposers for its own edge/catalog watchers. */
  private readonly descendantWatchers = new Map<string, () => void>();
  /** The currently open read-only child transcript, if any. */
  private transcript: OpenTranscript | undefined;
  /** in-flight presentation batch per job id (throttle window). */
  private readonly pending = new Map<string, PendingOutputBatch>();
  /** flush timers per job id (cleared on dispose — zero post-dispose work). */
  private readonly pendingTimers = new Map<string, ReturnType<typeof setTimeout>>();
  /** last observed notification window (0 = off). The off→on transition is
   * the only boundary that seeds a live cursor; ordinary enabled refreshes must
   * never reset one. */
  private lastThrottleWindowMs = 0;

  constructor(private readonly options: WorkSurfaceBridgeOptions) {
    this.runs = options.memberRuns ?? new MemberRuns();
  }

  /** This bridge's caller identity for the session-fenced jobs surface. */
  private caller(): SessionId {
    return SessionId(this.options.sessionId);
  }

  /** the notification throttle window in ms (0 = notifications disabled). */
  private throttleWindowMs(): number {
    const getter = this.options.jobOutputThrottleMs;
    if (getter === undefined) return 0;
    const value = getter();
    return typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : 0;
  }

  async start(): Promise<void> {
    // The attach window is already effective before the first refresh; the
    // initial-refresh seed below handles a job that was live at attach. Later
    // off→on transitions are handled by `observeThrottleBoundary`.
    this.lastThrottleWindowMs = this.throttleWindowMs();
    const { jobs } = this.options;
    if (jobs !== undefined) {
      this.disposers.push(jobs.attachController('dsh-build-tui'));
      // 0.1.7-rc.2: `{ owner }` delivers this session's jobs plus every
      // unowned job — exactly the set the old owner-filtered listener
      // observed, now enforced by the registry's subscription filter.
      // dispatches by event type: registered/output/settled additionally feed
      // the read-only output-notification path; every event still refreshes
      // the Tasks snapshot (existing behaviour unchanged).
      this.disposers.push(jobs.events.subscribe({ owner: this.caller() }, (event) => {
        try {
          switch (event.type) {
            case 'registered':
              this.noteJobRegistered(event.job.id);
              break;
            case 'output':
              this.noteJobOutput(event);
              break;
            case 'settled':
              this.noteJobSettled(event);
              break;
            case 'removed':
              this.noteJobRemoved(event.job.id);
              break;
            default:
              break;
          }
        } catch {
          // Notification failures must never break the Tasks refresh path
          // (the registry dispatches listeners synchronously after commit).
        }
        // An `output` pulse only feeds the notification path; it does not
        // change job identity/status/order, so it must not pay for a full
        // jobs+descendants snapshot (the measured 10 pulses → 10
        // enumerations on a chatty background job).
        if (event.type !== 'output') void this.refresh(false);
      }));
    }
    // Origin inputs and the durable child-discovery trigger are owned here,
    // next to the snapshot they classify: the exact agent's `session/event`
    // stream carries every `job/registered`, `tool/*` and `subagent/catalog`
    // row. This is the same authoritative Session Log the projector consumes —
    // never a second task state.
    const scopedCtx = this.options.agent.ctx as
      | { on?: (name: 'session/event', listener: (session: unknown, event: OriginEventLike) => void) => () => void }
      | undefined;
    if (scopedCtx?.on !== undefined) {
      this.disposers.push(
        scopedCtx.on('session/event', (session, event) => {
          if (session === this.options.agent.session) this.ingestSessionEvent(event);
        }),
      );
    }
    // a foreground one-shot subagent does not register a `kind: 'subagent'`
    // job, so the jobs event stream never announces it. Subscribe to DSH's
    // parent-scoped lifecycle edges and re-enumerate descendants so the child /
    // diagnostic row reaches the Tasks pane. The disposer is balanced on
    // dispose/swap alongside the job disposers.
    if (this.options.subscribeSubagents !== undefined) {
      this.disposers.push(
        this.options.subscribeSubagents((childSessionId, kind, runId) => {
          this.noteEdge(childSessionId, kind ?? 'start', runId);
        }),
      );
    }
    // Seed origin from the authoritative durable replay only AFTER the live
    // listener above is attached: an event appended in the seed window is then
    // delivered live as well (idempotent), never lost between snapshot and
    // subscription.
    this.origins.seed(this.options.initialSessionEvents ?? []);
    await this.refresh(true);
  }

  /**
   * Feed one durable Session event. `subagent/catalog` is the authoritative
   * child-discovery append; it must refresh even though the host publishes
   * `subagent/start` BEFORE the catalog row is durable (the blind spot that
   * left a real, running child invisible for its whole lifetime). Job/tool
   * events refresh only when they change an origin and a live job exists:
   * the visible set or a foreground→background promotion may have moved.
   */
  ingestSessionEvent(event: OriginEventLike): void {
    if (this.disposed) return;
    // Only a call that some live job actually references can change that
    // job's origin. Unrelated tool calls/results must not trigger a full
    // jobs+descendants refresh (the measured one per tool call).
    const touched = this.liveJobsForCallIds(originEventCallIds(event));
    const before = touched.map((jobId) => this.origins.origin(jobId));
    const changed = this.origins.feed(event);
    if (event.type === 'subagent/catalog' || event.type.startsWith('team/')) {
      void this.refresh(false);
      return;
    }
    if (!changed || touched.length === 0) return;
    const after = touched.map((jobId) => this.origins.origin(jobId));
    if (after.some((origin, index) => origin !== before[index])) {
      void this.refresh(false);
    }
  }

  /** Live (running/stopping) job ids whose creating call appears in `callIds`. */
  private liveJobsForCallIds(callIds: readonly string[]): string[] {
    if (callIds.length === 0) return [];
    const wanted = new Set(callIds);
    const matched: string[] = [];
    for (const job of this.jobs.values()) {
      if (job.status !== 'running' && job.status !== 'stopping') continue;
      const record = this.origins.jobCalls(job.id);
      if (record === undefined) continue;
      if (
        (record.callId !== undefined && wanted.has(record.callId))
        || (record.rootCallId !== undefined && wanted.has(record.rootCallId))
      ) {
        matched.push(job.id);
      }
    }
    return matched;
  }

  noteEdge(childSessionId: string, kind: 'start' | 'end', runId?: string): void {
    if (this.disposed) return;
    const previous = this.runs.get(childSessionId);
    if (runId && !this.runs.record(childSessionId, kind, runId)) return;
    if (!this.options.live()) return;
    if (previous && previous.runId !== runId) this.unwatchDescendant(childSessionId);
    if (kind === 'start') {
      this.descendants.add(childSessionId);
      this.watchDescendant(childSessionId);
      if (this.transcript?.childSessionId === childSessionId) this.bindTranscriptTail(this.transcript);
    } else {
      this.descendants.delete(childSessionId);
      this.unwatchDescendant(childSessionId);
      if (this.transcript?.childSessionId === childSessionId && this.transcript.mode !== 'external') {
        this.transcript.disposeTail?.();
        this.transcript.disposeTail = undefined;
        this.transcript.observedAgent = undefined;
        this.pushMemberQueue(this.transcript);
      }
    }
    void this.refresh(false);
  }

  /**
   * Child catalogs can become durable after the root receives the start.
   */
  private watchDescendant(childSessionId: string): void {
    if (this.disposed || this.descendantWatchers.has(childSessionId)) return;
    const registry = this.options.agents;
    if (typeof registry?.get !== 'function') return;
    const agent = registry.get(SessionId(childSessionId));
    if (agent?.ctx?.on === undefined) return;
    const disposers: Array<() => void> = [];
    const ctx = agent.ctx as unknown as {
      on(name: string, listener: (...args: never[]) => void): () => void;
    };
    disposers.push(
      ctx.on('subagent/start', (info: { id: string; runId?: string }) => {
        this.noteEdge(String(info.id), 'start', info.runId);
      }),
      ctx.on('subagent/end', (info: { id: string; runId?: string }) => {
        this.noteEdge(String(info.id), 'end', info.runId);
      }),
      agent.ctx.on('agent/status', ({ agent: source }) => {
        if (source !== agent || registry.get(SessionId(childSessionId)) !== agent) return;
        if (agent.status === 'idle') this.streams.delete(childSessionId);
        void this.refresh(false);
      }),
      agent.ctx.on('agent/assistant-stream', ({ agent: source, frame }) => {
        if (source !== agent || registry.get(SessionId(childSessionId)) !== agent) return;
        const active = this.streams.get(childSessionId);
        if (frame.type === 'chunk' && frame.chunk.type === 'text-delta' && frame.chunk.text) {
          if (active === frame.attemptId) return;
          this.streams.set(childSessionId, frame.attemptId);
        } else if (frame.type === 'end' && active === frame.attemptId) {
          this.streams.delete(childSessionId);
        } else return;
        void this.refresh(false);
      }),
      ctx.on('session/event', (session: unknown, event: OriginEventLike) => {
        if (session !== agent.session) return;
        if (event.type !== 'subagent/catalog') return;
        const childId = (event.data as { childId?: unknown } | undefined)?.childId;
        if (typeof childId !== 'string' || childId.length === 0) return;
        this.descendants.add(childId);
        this.watchDescendant(childId);
        void this.refresh(false);
      }),
    );
    this.descendantWatchers.set(childSessionId, () => {
      for (const dispose of disposers) dispose();
      this.streams.delete(childSessionId);
      this.descendantWatchers.delete(childSessionId);
    });
  }

  private unwatchDescendant(childSessionId: string): void {
    this.descendantWatchers.get(childSessionId)?.();
  }

  /**
   * Rebuild origin inputs from the authoritative replay after a seq gap. The
   * event log must belong to THIS bridge's session: a background session's gap
   * reaches its entry listener after its own bridge was disposed, and must
   * never reseed the current window's tracker with another session's log.
   * Returns whether the seed was accepted.
   */
  reseed(sessionId: string, events: readonly OriginEventLike[]): boolean {
    if (this.disposed || sessionId !== this.options.sessionId) return false;
    this.origins.seed(events);
    void this.refresh(false);
    return true;
  }

  private lastCapacity?: { running: number; limit: number };

  refreshCapacity(): void {
    if (this.disposed || !this.options.live()) return;
    const next = this.capacity();
    if (next?.running !== this.lastCapacity?.running || next?.limit !== this.lastCapacity?.limit) {
      void this.refresh();
    }
  }

  private capacity() {
    const { agent, subagents } = this.options;
    try {
      if (!subagents || (subagents.rootOf && subagents.rootOf(agent) !== agent)) return;
      const value = subagents.capacityOf?.(agent);
      if (value && [value.running, value.limit].every(n => Number.isSafeInteger(n) && n >= 0)) {
        return { running: value.running, limit: value.limit };
      }
    } catch {
      // The host can release the root while enumeration is in flight.
    }
  }

  private member(entry: SubagentSurfaceEntry) {
    const row = subagentToJson(entry);
    if (entry.kind !== 'child') return row;
    const run = this.runs.get(entry.id);
    if (run) row.residency = run.residency;
    const child = this.options.agents?.get?.(SessionId(entry.id));
    if (child && run?.residency !== 'exited') {
      try {
        if (this.options.subagents?.rootOf?.(child) === this.options.agent) {
          row.residency = 'resident';
          row.turn = child.status === 'running' && this.streams.has(entry.id) ? 'output' : child.status;
        }
      } catch {
        // A stopping agent may already have lost its runtime owner.
      }
    }
    return row;
  }

  async refresh(initial = false): Promise<void> {
    if (this.disposed || !this.options.live()) return;
    // F-C: run the settings boundary synchronously BEFORE the in-flight guard.
    // `recomputeSettings` calls this at the effective off→on commit, so all
    // current owned live jobs are re-anchored at their CURRENT totals before
    // the next event can arrive; an ordinary enabled refresh never seeds.
    this.observeThrottleBoundary();
    if (this.refreshing) {
      this.refreshOwed = true;
      return;
    }
    this.refreshing = true;
    try {
      const jobs = this.options.jobs?.list(this.caller()) ?? [];
      // bounded attach cursor: the INITIAL refresh is the synchronous
      // owner-filtered snapshot taken before the first yield. Seed a cursor
      // for an already-live job at its current total so the first
      // post-subscription output pulse is read as a delta, not mistaken for
      // pre-subscription history. Never overwrite a cursor already started by
      // `registered`/a prior pulse; ordinary refreshes never seed/reset.
      if (initial && this.throttleWindowMs() > 0) {
        for (const job of jobs) {
          if (job.status !== 'running' && job.status !== 'stopping') continue;
          if (this.readOffsets.has(job.id)) continue;
          this.readOffsets.set(job.id, job.output.total);
        }
      }
      const subagents = this.options.subagents === undefined
        ? []
        : await this.options.subagents.listDescendants(
            SessionId(this.options.sessionId),
            this.abort.signal,
          );
      if (this.disposed || !this.options.live()) return;
      this.jobs = new Map(jobs.map((job) => [job.id, job]));
      this.subagents = new Map(subagents.map((entry) => [entry.id, entry]));
      // Seed the lifecycle-routing set from the recursive catalog: a child
      // that settles while this window was elsewhere must still trigger a
      // refresh on its root-level end edge (the start edge may predate us).
      for (const entry of subagents) {
        if (entry.kind !== 'child') continue;
        this.descendants.add(entry.id);
        this.watchDescendant(entry.id);
      }
      // A child that is no longer resident needs no edge watcher; on resume
      // its parent's start edge re-attaches one.
      for (const id of [...this.descendantWatchers.keys()]) {
        const entry = this.subagents.get(id);
        if (entry?.kind === 'child' && this.options.agents?.get?.(SessionId(id))) continue;
        this.unwatchDescendant(id);
      }
      const capacity = this.capacity();
      this.lastCapacity = capacity;
      const teamProjection = this.options.teamProjection?.();
      // Honor the host's actual capabilities on EVERY frame: a legal host may
      // provide jobs without the Team surface (`agentTeams`) or without the
      // subagent prompt seam. The `team` block is still published with
      // `available: false` so the TUI always has one workbench entry (its
      // Commands tab keeps hosting background jobs) instead of falling back to
      // the retired Tasks pane.
      const teamAvailable = this.options.team !== undefined && teamProjection !== undefined;
      this.options.push({
        seq: RESYNC_CONTROL_SEQ,
        kind: 'work_surface_snapshot',
        payload: {
          sessionId: this.options.sessionId,
          generation: this.options.generation,
          revision: ++this.revision,
          initial,
          jobs: jobs.map((job) => jobToJson(job, this.origins.origin(job.id))),
          subagents: subagents.map(entry => this.member(entry)),
          team: {
            ...(capacity && { capacity }),
            enabled: teamAvailable && (teamProjection?.enabled ?? false),
            available: teamAvailable,
            saving: teamAvailable && this.teamSaving,
            ...(teamAvailable && this.teamSaveError !== undefined ? { saveError: this.teamSaveError } : {}),
            ...(teamAvailable && teamProjection?.failure !== undefined ? { failure: teamProjection.failure } : {}),
            tasks: (teamAvailable ? (teamProjection?.tasks ?? []) : []).map(task => ({
              id: task.id,
              subject: task.subject,
              description: task.description,
              status: task.status,
              ready: task.ready,
              blockedBy: [...task.blockedBy],
              ...(task.ownerId === undefined ? {} : { ownerId: task.ownerId }),
              ...(task.ownerName === undefined ? {} : { ownerName: task.ownerName }),
              writeScopeWarnings: [...task.writeScopeWarnings],
            })),
          },
        },
        control: true,
      });
      // The open transcript's top bar follows the authoritative catalog (a
      // settled child must stop advertising "running" without requiring a
      // close/reopen). Rows are not a second task state: this reads the same
      // snapshot just pushed.
      this.syncTranscriptFromCatalog();
    } catch (error) {
      if (!this.abort.signal.aborted) this.error('refresh', error);
    } finally {
      this.refreshing = false;
      if (this.refreshOwed) {
        this.refreshOwed = false;
        void this.refresh(false);
      }
    }
  }

  kill(jobId: string): void {
    const current = this.jobs.get(jobId);
    if (current === undefined || !this.options.live()) return this.error('kill', t('ws.error.job_unavailable'));
    if (current.status !== 'running' && current.status !== 'stopping') return this.error('kill', t('ws.error.job_finished'));
    try {
      this.options.jobs?.get(current.id, this.caller());
      const result = this.options.jobs?.kill(current.id, this.caller(), 'cancelled from dsh-build TUI');
      if (result === 'requested') this.notice(t('team.job_stop_requested'));
      else if (result === 'already-finished') this.error('kill', t('ws.error.job_finished'));
      void this.refresh(false);
    } catch (error) {
      this.error('kill', error);
    }
  }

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
  private observeThrottleBoundary(): void {
    if (this.disposed || !this.options.live()) return;
    const window = this.throttleWindowMs();
    const previous = this.lastThrottleWindowMs;
    this.lastThrottleWindowMs = window;
    if (previous <= 0 && window > 0) {
      let jobs: readonly JobView[] = [];
      try {
        jobs = this.options.jobs?.list(this.caller()) ?? [];
      } catch (error) {
        this.options.warn?.(`job output boundary read failed: ${error instanceof Error ? error.message : String(error)}`);
        return;
      }
      for (const job of jobs) {
        if (job.status !== 'running' && job.status !== 'stopping') continue;
        // Re-anchor ALL live jobs, not only cursor-less ones: an existing
        // cursor can predate bytes appended while notifications were off.
        this.readOffsets.set(job.id, job.output.total);
      }
      return;
    }
    if (previous > 0 && window <= 0) {
      this.discardAllPendingForOff();
    } else if (previous > 0 && window > 0 && previous !== window) {
      for (const [id, batch] of this.pending) {
        if (this.pendingTimers.has(id)) this.scheduleOutputFlush(JobId(id), batch, window);
      }
    }
  }

  /** Drop every pending batch/timer and re-anchor existing cursors at the
   * registry's CURRENT totals. Off-window bytes never replay. */
  private discardAllPendingForOff(): void {
    for (const timer of this.pendingTimers.values()) clearTimeout(timer);
    this.pendingTimers.clear();
    this.pending.clear();
    const { jobs } = this.options;
    if (jobs === undefined) {
      this.readOffsets.clear();
      return;
    }
    for (const jobId of [...this.readOffsets.keys()]) {
      try {
        this.readOffsets.set(jobId, jobs.get(jobId as JobId, this.caller()).output.total);
      } catch {
        // The job left the visible set between the event and this read; a
        // later live registration/attach re-establishes the cursor.
        this.readOffsets.delete(jobId);
      }
    }
  }


  /** `registered`: a job whose registration we witnessed starts its stream at 0. */
  private noteJobRegistered(jobId: string): void {
    if (this.throttleWindowMs() <= 0) return;
    if (!this.readOffsets.has(jobId)) this.readOffsets.set(jobId, 0);
  }

  /**
   * the throttle is (now) off — drop the job's pending batch
   * and timer, and re-anchor its read cursor at the registry's CURRENT total,
   * so bytes appended during the off window are never replayed when the
   * notifications are re-enabled. A job we hold no bookkeeping for is left
   * untouched (first-seen anchoring covers it on re-enable).
   */
  private discardPendingOutputForOff(jobId: JobId): void {
    const timer = this.pendingTimers.get(jobId);
    if (timer !== undefined) {
      clearTimeout(timer);
      this.pendingTimers.delete(jobId);
    }
    this.pending.delete(jobId);
    if (!this.readOffsets.has(jobId)) return;
    const { jobs } = this.options;
    if (jobs === undefined) {
      this.readOffsets.delete(jobId);
      return;
    }
    try {
      this.readOffsets.set(jobId, jobs.get(jobId, this.caller()).output.total);
    } catch {
      // The job left the visible set between the event and this read: drop
      // the cursor — first-seen anchoring re-anchors on any later event.
      this.readOffsets.delete(jobId);
    }
  }

  /**
   * `removed`: the job left the visible set (settled already recycles the
   * bookkeeping; removed aligns with it). Recycle the read cursor plus the
   * pending batch/timer — a removed job can never be read again, and a stray
   * timer would push a notification for a bare id.
   */
  private noteJobRemoved(jobId: JobId): void {
    this.origins.forgetJob(jobId);
    const timer = this.pendingTimers.get(jobId);
    if (timer !== undefined) {
      clearTimeout(timer);
      this.pendingTimers.delete(jobId);
    }
    this.pending.delete(jobId);
    this.readOffsets.delete(jobId);
  }

  /**
   * `output`: the ring total advanced — take ONE non-consuming delta from the
   * read cursor and accumulate it into the job's pending batch. Offsets are
   * strictly the previous cursor → this read's `next` (no reread, no gap);
   * a job first seen mid-stream starts at the CURRENT total (the
   * pre-subscription prefix is not fabricated into notifications).
   */
  private noteJobOutput(event: Extract<JobEvent, { type: 'output' }>): void {
    const windowMs = this.throttleWindowMs();
    // Every trigger path re-reads the live setting: `off` drops
    // the in-flight batch and re-anchors the cursor at the current total —
    // the off window's bytes are never pushed and never replayed.
    if (windowMs <= 0 || this.disposed || !this.options.live()) {
      if (windowMs <= 0 && !this.disposed && this.readOffsets.has(event.id)) {
        this.discardPendingOutputForOff(event.id);
      }
      return;
    }
    const { jobs } = this.options;
    if (jobs === undefined) return;
    if (!this.readOffsets.has(event.id)) {
      this.readOffsets.set(event.id, event.total);
      return;
    }
    const from = this.readOffsets.get(event.id)!;
    if (event.total <= from) return;
    let read: JobOutputReadLike;
    try {
      read = jobs.readAt(event.id, from, this.caller());
    } catch (error) {
      this.options.warn?.(`job output read failed: ${error instanceof Error ? error.message : String(error)}`);
      // Distinguish the throw causes by probing the registry (the host's
      // readAt throws for an unknown or foreign job): a job that is genuinely
      // gone can never be read again, so its cursor is dropped — the `removed`
      // path recycles the same bookkeeping, and first-seen anchoring covers a
      // surprise re-registration. Any OTHER throw is an unexpected read
      // failure: KEEP the cursor so the next pulse — or the settlement's final
      // tail read — retries the same delta; bytes are never silently skipped.
      // No `lossy` is fabricated for a mere read error: genuine ring loss is
      // reported by the next successful read and rendered as the omission line.
      try {
        jobs.get(event.id, this.caller());
      } catch {
        this.readOffsets.delete(event.id);
      }
      return;
    }
    this.readOffsets.set(event.id, read.next);
    const chunks = read.chunks
      .map((chunk) => clipChunkToCursor(chunk, from))
      .filter((chunk): chunk is JobChunkLike => chunk !== undefined);
    if (chunks.length === 0 && !read.lossy) {
      // Nothing retained in [from, total) (already trimmed or empty append):
      // keep the cursor, emit nothing.
      return;
    }
    let batch = this.pending.get(event.id);
    if (batch === undefined) {
      batch = {
        startedAt: Date.now(),
        chunks: [],
        fromTotal: from,
        toTotal: read.next,
        lossy: false,
        channels: new Set(),
        pulses: 0,
      };
      this.pending.set(event.id, batch);
    }
    batch.chunks.push(...chunks);
    batch.toTotal = read.next;
    batch.lossy = batch.lossy || read.lossy;
    for (const chunk of chunks) {
      if (chunk.channel !== undefined) batch.channels.add(chunk.channel);
    }
    batch.pulses += 1;
    if (!this.pendingTimers.has(event.id)) this.scheduleOutputFlush(event.id, batch, windowMs);
  }

  private scheduleOutputFlush(jobId: JobId, batch: PendingOutputBatch, windowMs: number): void {
    clearTimeout(this.pendingTimers.get(jobId));
    const timer = setTimeout(() => {
      this.pendingTimers.delete(jobId);
      if (this.throttleWindowMs() <= 0) {
        this.discardPendingOutputForOff(jobId);
        return;
      }
      this.flushJobOutput(jobId);
    }, Math.max(0, batch.startedAt + windowMs - Date.now()));
    timer.unref?.();
    this.pendingTimers.set(jobId, timer);
  }

  /**
   * `settled`: the stream ended. Flush any pending batch plus one final
   * non-consuming tail delta immediately (bypassing the throttle) with the
   * terminal facts attached; a job with no subscribed stream still gets the
   * terminal summary row (chunks stay empty — no fabricated history).
   */
  private noteJobSettled(event: Extract<JobEvent, { type: 'settled' }>): void {
    if (this.disposed || !this.options.live()) return;
    const { jobs } = this.options;
    if (jobs === undefined) return;
    const jobId = event.job.id;
    // Off (or absent) throttles keep the notification path inert — but the
    // settlement still recycles the bookkeeping exactly like a flush would
    // (no cursor survives a terminal job).
    if (this.throttleWindowMs() <= 0) {
      const timer = this.pendingTimers.get(jobId);
      if (timer !== undefined) {
        clearTimeout(timer);
        this.pendingTimers.delete(jobId);
      }
      this.pending.delete(jobId);
      this.readOffsets.delete(jobId);
      return;
    }
    const settled: JobSettledInfo = {
      status: event.job.status,
      ...(event.job.detail === undefined ? {} : { detail: event.job.detail }),
      cause: event.cause,
      awaited: event.awaited,
      ...(Number.isFinite(event.job.startedAt) ? { startedAt: event.job.startedAt } : {}),
      ...(event.job.finishedAt !== undefined && Number.isFinite(event.job.finishedAt)
        ? { finishedAt: event.job.finishedAt }
        : {}),
    };
    let batch = this.pending.get(jobId);
    if (batch === undefined) {
      batch = {
        startedAt: Date.now(),
        chunks: [],
        fromTotal: this.readOffsets.get(jobId) ?? event.job.output.total,
        toTotal: event.job.output.total,
        lossy: false,
        channels: new Set(),
        pulses: 0,
      };
      this.pending.set(jobId, batch);
    }
    // Final tail read: the settlement event ends the stream, so anything
    // between the cursor and the closing total is the last delta.
    const from = this.readOffsets.get(jobId);
    if (from !== undefined && from < event.job.output.total) {
      try {
        const read = jobs.readAt(jobId, from, this.caller());
        this.readOffsets.set(jobId, read.next);
        const chunks = read.chunks
          .map((chunk) => clipChunkToCursor(chunk, from))
          .filter((chunk): chunk is JobChunkLike => chunk !== undefined);
        if (chunks.length > 0 || read.lossy) {
          batch.chunks.push(...chunks);
          batch.toTotal = read.next;
          batch.lossy = batch.lossy || read.lossy;
          for (const chunk of chunks) {
            if (chunk.channel !== undefined) batch.channels.add(chunk.channel);
          }
          batch.pulses += 1;
        }
      } catch (error) {
        this.options.warn?.(`job output final read failed: ${error instanceof Error ? error.message : String(error)}`);
      }
    }
    if (event.job.output.spillPaths !== undefined) batch.spillPaths = event.job.output.spillPaths;
    this.flushJobOutput(jobId, settled);
  }

  /**
   * Flush one job's batch as a `job_output` control event. Zero durable
   * writes: the event always carries the control sentinel seq and
   * `control: true`, and the Rust side keeps it out of the Session Log fold.
   */
  private flushJobOutput(jobId: JobId, settled?: JobSettledInfo): void {
    const pendingTimer = this.pendingTimers.get(jobId);
    if (pendingTimer !== undefined) {
      clearTimeout(pendingTimer);
      this.pendingTimers.delete(jobId);
    }
    const batch = this.pending.get(jobId);
    this.pending.delete(jobId);
    if (settled !== undefined) this.readOffsets.delete(jobId);
    if (this.disposed || !this.options.live() || batch === undefined) return;
    // Kind/label come from a fresh session-fenced projection (the refreshed
    // snapshot may lag; a removed job degrades to the bare id, never a guess).
    let view: JobView | undefined;
    try {
      view = this.options.jobs?.get(jobId, this.caller());
    } catch {
      view = undefined;
    }
    // Tail-keep render cap: drop whole OLDEST chunks from the
    // HEAD while the remainder still exceeds the cap — the newest bytes are
    // the ones the user is waiting on. A single chunk that alone exceeds the
    // cap keeps its own tail (slice at a code-point boundary); the sliced
    // chunk advances `at` by the dropped UTF-8 bytes and carries
    // `gapBefore: true`, so the Rust body renders the omission line before
    // the retained tail and `truncatedHead` names the real direction.
    let truncatedHead = false;
    let chunks = batch.chunks;
    let totalChars = chunks.reduce((sum, chunk) => sum + chunk.text.length, 0);
    if (totalChars > JOB_OUTPUT_BATCH_MAX_CHARS) {
      truncatedHead = true;
      let head = 0;
      // Drop whole oldest chunks while at least one chunk remains.
      while (head < chunks.length - 1 && totalChars > JOB_OUTPUT_BATCH_MAX_CHARS) {
        totalChars -= chunks[head]!.text.length;
        head += 1;
      }
      if (head > 0) {
        // Whole-chunk head drop: the first surviving chunk starts after
        // dropped bytes, so it owns an explicit gap. This is the UI render
        // cap, not ring loss: `lossy` stays untouched and `at` stays real.
        const kept = chunks.slice(head);
        const first = kept[0]!;
        chunks = [{ ...first, gapBefore: true }, ...kept.slice(1)];
      }
      if (totalChars > JOB_OUTPUT_BATCH_MAX_CHARS) {
        // The one remaining chunk alone exceeds the cap: keep its TAIL (the
        // newest bytes), slicing at a code-point boundary.
        const oversized = chunks[0]!;
        let cut = oversized.text.length - JOB_OUTPUT_BATCH_MAX_CHARS;
        const unit = oversized.text.charCodeAt(cut);
        if (unit >= 0xdc00 && unit <= 0xdfff) cut += 1;
        const text = oversized.text.slice(cut);
        chunks = [
          {
            ...oversized,
            at: oversized.at + Buffer.byteLength(oversized.text.slice(0, cut), 'utf8'),
            text,
            gapBefore: true,
          },
        ];
        totalChars = text.length;
      }
    }
    const channels = JOB_OUTPUT_CHANNELS.filter((channel) => batch.channels.has(channel));
    const payload: Record<string, JsonValue> = {
      sessionId: this.options.sessionId,
      generation: this.options.generation,
      jobId,
      jobKind: view?.kind ?? 'unknown',
      jobLabel: view?.label ?? jobId,
      chunks: chunks.map((chunk) => {
        const dto: Record<string, JsonValue> = { at: chunk.at, text: chunk.text };
        if (chunk.channel !== undefined) dto.channel = chunk.channel;
        if (chunk.gapBefore === true) dto.gapBefore = true;
        return dto as JsonValue;
      }),
      fromTotal: batch.fromTotal,
      toTotal: batch.toTotal,
      lossy: batch.lossy,
      channels,
    };
    // the job's ORIGINAL session id, verbatim when the registry
    // reports one. Rust marks inherited history with it and never treats a
    // parent-owned job as a local controllable execution.
    if (view?.owner !== undefined) payload.jobOwner = view.owner;
    if (batch.pulses > 1) payload.coalesced = batch.pulses;
    if (truncatedHead) payload.truncatedHead = true;
    if (batch.spillPaths !== undefined && batch.spillPaths.length > 0) {
      payload.spillPaths = [...batch.spillPaths] as JsonValue;
    }
    if (settled !== undefined) {
      payload.settled = {
        status: settled.status,
        ...(settled.detail === undefined ? {} : { detail: settled.detail }),
        cause: settled.cause,
        awaited: settled.awaited,
        ...(settled.startedAt === undefined ? {} : { startedAt: settled.startedAt }),
        ...(settled.finishedAt === undefined ? {} : { finishedAt: settled.finishedAt }),
      } as JsonValue;
    }
    this.options.push({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'job_output',
      payload,
      control: true,
    });
  }

  private exactRoot(): boolean {
    const { agent, agents, live, subagents } = this.options;
    return live() && agents?.get(agent.session.id) === agent && subagents?.rootOf?.(agent) === agent;
  }

  async memberQuoteEvent(child: string, seq: number): Promise<SessionEvent | undefined> {
    const selected = this.transcript;
    const { sessionQuery, agents, subagents, agent } = this.options;
    if (this.disposed || !selected?.interactive || !selected.ready || selected.childSessionId !== child
      || selected.mode !== 'continuable' || seq > selected.cursor || !this.exactRoot() || !sessionQuery) return;
    const resident = agents?.get(SessionId(child));
    if (resident) {
      if (subagents?.rootOf?.(resident) !== agent || resident.session.id !== child) return;
      return resident.session.snapshotEvents().find(event => event.seq === seq);
    }
    const cut = await sessionQuery.observeSession(SessionId(child), { signal: this.abort.signal, projectionMode: 'none' });
    try {
      if (cut.header.id !== child || selected.closed || selected !== this.transcript
        || selected.mode !== 'continuable' || !this.exactRoot()) return;
      return cut.events.find(event => event.seq === seq);
    } finally {
      cut[Symbol.dispose]();
    }
  }

  async memberAction(action: MemberAction, settle?: ReceiptSink): Promise<void> {
    const { agent, sessionId, generation, subagents, team } = this.options;
    if (action.sessionId !== sessionId || action.generation !== generation || this.disposed) {
      if (settle && (action.type === 'member-submit' || action.type === 'member-rename')) {
        this.memberReceipt(action, settle, t('submit.expired'));
      }
      return;
    }
    if (action.type === 'team-mode') {
      if (this.transcript?.interactive || team === undefined || this.teamSaving) return;
      this.teamSaving = true;
      this.teamSaveError = undefined;
      void this.refresh(false);
      try {
        if (!this.exactRoot()) throw new Error(t('ws.error.root_required'));
        await team.setEnabled(agent, action.scope === 'enable', this.abort.signal);
        this.notice(t(action.scope === 'enable' ? 'team.enabled' : 'team.disabled'));
      } catch (error) {
        this.teamSaveError = error instanceof Error ? error.message : String(error);
        this.error('team', error);
      } finally {
        this.teamSaving = false;
        void this.refresh(false);
      }
      return;
    }

    const child = SessionId(action.childSessionId);
    const selected = this.transcript;
    try {
      const catalog = this.subagents.get(child);
      if (!this.exactRoot() || selected?.childSessionId !== child || !selected.interactive || !selected.ready
        || catalog?.kind !== 'child' || catalog.mode !== 'continuable') {
        throw new Error(t('ws.error.member_not_open'));
      }
      const resident = this.options.agents?.get(child);
      if (resident !== undefined && subagents?.rootOf?.(resident) !== agent) {
        throw new Error(t('ws.error.member_not_owned'));
      }
      if (action.type === 'member-cancel') {
        if (subagents?.interruptByUser === undefined) throw new Error(t('ws.error.interrupt_unavailable'));
        subagents.interruptByUser(child);
        this.notice(t('team.interrupt_requested'));
        return;
      }
      if (action.type === 'member-rename') {
        if (resident === undefined) throw new Error(t('ws.error.member_active_required'));
        await renameSession(resident.ctx, resident.session, action.text);
      } else {
        if (subagents?.prompt === undefined) throw new Error(t('ws.error.member_input_unavailable'));
        const content: PromptPart[] = action.text.trim() ? [{ type: 'text', text: action.text }] : [];
        for (const image of action.images ?? []) {
          content.push({ type: 'image', mediaType: image.mediaType, data: image.data,
            ...(image.name === undefined ? {} : { name: image.name }) });
        }
        const receipt = await subagents.prompt({
          requestId: randomUUID(),
          childSessionId: child,
          delivery: action.scope === 'steer' ? 'steer' : 'queue',
          content,
        }, this.abort.signal);
        if (this.transcript === selected) this.bindTranscriptTail(selected);
        this.memberReceipt(action, settle, undefined, receipt.messageId);
        return;
      }
      this.memberReceipt(action, settle);
    } catch (error) {
      if (action.type === 'member-cancel') this.error('interrupt', error);
      else this.memberReceipt(action, settle, describeMemberFailure(error));
    }
  }

  private memberReceipt(
    action: Extract<MemberAction, { type: 'member-submit' | 'member-rename' }>,
    settle: ReceiptSink | undefined,
    reason?: string,
    messageId?: string,
  ): void {
    if (!settle && (this.disposed || !this.options.live())) return;
    (settle ?? this.options.push)({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'member_receipt',
      payload: {
        sessionId: this.options.sessionId,
        generation: this.options.generation,
        childSessionId: action.childSessionId,
        submissionId: action.submissionId,
        ...(reason === undefined ? { accepted: true } : { accepted: false, reason }),
        ...(messageId === undefined ? {} : { messageId }),
      },
      control: true,
    });
  }

  private isExternalReceipt(event: SessionEvent, id: string): boolean {
    if (event.type !== 'user/message') return false;
    const { source } = event.data;
    return source?.kind === 'subagent-settled' && source.senderSessionId === id;
  }

  private pushMemberQueue(state: OpenTranscript): void {
    if (!state.interactive || !state.ready || this.transcript !== state || !this.options.live()) return;
    const items = this.memberQueue.snapshot(state.observedAgent ?? null).map(item => ({
      ...item, cancellable: false, steerable: false, editable: false, viewable: false,
    }));
    this.options.push({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'member_queue',
      payload: {
        sessionId: this.options.sessionId,
        generation: this.options.generation,
        childSessionId: state.childSessionId,
        items: items.map(item => ({ ...item })),
      },
      control: true,
    });
  }

  private bindTranscriptTail(state: OpenTranscript): void {
    const external = state.mode === 'external';
    const entry = this.subagents.get(state.childSessionId);
    const sourceId = external ? entry?.parentId : state.childSessionId;
    if (sourceId === undefined) return;
    const agent = this.options.agents?.get(SessionId(sourceId));
    if (agent === undefined || state.observedAgent === agent) return;
    state.disposeTail?.();
    state.observedAgent = agent;
    if (state.interactive) state.tools = new ToolPresenter(agent.ctx.get('tools'), agent);
    const feed = (event: SessionEvent): void => {
      if (!external || this.isExternalReceipt(event, state.childSessionId)) this.ingestTranscriptEvent(state, event);
    };
    const disposeLog = agent.ctx.on('session/event', (session, event) => {
      if (session === agent.session) feed(event);
    });
    const disposeStream = agent.ctx.on('agent/assistant-stream', ({ agent: source, frame }) => {
      if (external || source !== agent || !state.ready || state.closed || !this.options.live()) return;
      const event = state.projector.projectAssistantStreamFrame(frame, state.cursor);
      if (event !== null) this.pushTranscriptUpdate(state, [event]);
    });
    const disposeInbox = state.interactive ? ([
      'agent/inbox/inserted', 'agent/inbox/claimed', 'agent/inbox/discarded',
    ] as const).map(name => agent.ctx.on(name, (payload: { agent: Agent }) => {
      if (payload.agent === agent) this.pushMemberQueue(state);
    })) : [];
    state.disposeTail = () => {
      disposeLog();
      disposeStream();
      for (const dispose of disposeInbox) dispose();
    };
    if (state.ready) {
      for (const event of agent.session.snapshotEvents()) feed(event);
      this.pushMemberQueue(state);
    }
  }

  interrupt(childSessionId: string): void {
    const current = this.subagents.get(childSessionId);
    if (
      current === undefined ||
      current.kind !== 'child' ||
      // Only a continuable local child exposes an interruptible activation;
      // one-shot and external rows are not controllable here.
      current.mode !== 'continuable' ||
      current.activity !== 'running' ||
      !this.options.live()
    ) return this.error('interrupt', t('ws.error.member_unavailable'));
    try {
      // Interrupt admission requires a SubagentInterruptAuthority (shape
      // unchanged 0.1.2-rc.1 → 0.1.5-rc.1): the
      // exact live parent Agent (`ancestor`) is the strongest identity the
      // bridge holds, and the runtime verifies the target sits in its lineage.
      if (this.options.subagents === undefined) return this.error('interrupt', t('ws.error.interrupt_unavailable'));
      this.options.subagents.interrupt(SessionId(childSessionId), {
        kind: 'ancestor',
        agent: this.options.agent,
      });
      this.notice(t('team.interrupt_requested'));
      void this.refresh(false);
    } catch (error) {
      this.error('interrupt', error);
    }
  }

  async openTranscript(childSessionId: string): Promise<void> {
    const current = this.subagents.get(childSessionId);
    if (current === undefined || current.kind !== 'child' || !this.options.live()) {
      return this.error('transcript', t('ws.error.transcript_unavailable'));
    }
    const query = this.options.sessionQuery;
    if (query === undefined) return this.error('transcript', t('ws.error.transcript_query_unavailable'));
    // One open transcript at a time: release the previous child's live
    // subscription before attaching the next (never two child event streams
    // into one surface).
    this.closeTranscript();
    const state: OpenTranscript = {
      childSessionId,
      // Product fold with NO Tool presenter: the bridge owns no child Agent,
      // and the parent's presenter must not be applied to a different
      // session's events (contract §5 — generic fallback only, never guess
      // tool cards; the child's callIds must never enter the parent's pairing
      // map).
      projector: this.options.projector(),
      cursor: -1,
      buffered: [],
      ready: false,
      closed: false,
      interactive: current.mode === 'continuable' && this.options.subagents?.prompt !== undefined,
      activity: current.activity,
      mode: current.mode,
      ...(current.label === undefined ? {} : { label: current.label }),
    };
    this.transcript = state;
    this.bindTranscriptTail(state);
    let observation: SessionObservationLike | undefined;
    try {
      const sourceSession = current.mode === 'external' ? current.parentId : childSessionId;
      observation = await query.observeSession(
        SessionId(sourceSession),
        { projectionMode: 'all', signal: this.abort.signal },
      );
      if (this.disposed || state.closed || this.transcript !== state || !this.options.live()) return;
      if (observation.header.id !== sourceSession) throw new Error(t('ws.error.session_mismatch'));
      state.cursor = transcriptCursor(observation, observation.events);
      if (state.interactive) {
        state.readTheme = this.options.observeMemberTheme?.(
          childSessionId,
          memberDirectory(observation, state.cursor, state.buffered),
        );
      }
      const events = state.projector.fold(
        current.mode === 'external'
          ? observation.events.filter(event => this.isExternalReceipt(event, childSessionId))
          : observation.events,
        state.tools,
      );
      this.pushTranscript(state, events, 'subagent_transcript');
      state.ready = true;
      this.pushMemberQueue(state);
      const pending = state.buffered.splice(0);
      pending.sort((left, right) => Number(left.seq) - Number(right.seq));
      for (const event of pending) this.ingestTranscriptEvent(state, event);
    } catch (error) {
      if (!this.abort.signal.aborted) this.error('transcript', error);
      // A failed initial cut must not leave a live child subscription behind.
      this.closeTranscript(childSessionId);
    } finally {
      observation?.[Symbol.dispose]();
    }
  }

  /**
   * Release the host-side live transcript subscription. Called when the
   * read-only surface closes (Esc), when another child is opened, and on
   * bridge dispose. Idempotent; a foreign child id never closes the current
   * transcript.
   */
  closeTranscript(childSessionId?: string): void {
    const state = this.transcript;
    if (state === undefined) return;
    if (childSessionId !== undefined && childSessionId !== state.childSessionId) return;
    state.closed = true;
    this.transcript = undefined;
    state.disposeTail?.();
  }

  /**
   * Append one newly durable child Session event to the open transcript. The
   * same product projector folds it (so tool results pair with their calls by
   * exact callId exactly like the initial cut); the Session Log stays the only
   * message authority.
   */
  private ingestTranscriptEvent(state: OpenTranscript, event: SessionEvent): void {
    if (this.disposed || state.closed || this.transcript !== state) return;
    const seq = Number(event.seq);
    if (!Number.isFinite(seq)) return;
    if (!state.ready) {
      state.buffered.push(event);
      return;
    }
    if (seq <= state.cursor) return;
    state.cursor = seq;
    const projected = state.projector.project(event, state.tools);
    const events = [projected, ...state.projector.drainDeferredUserUpdates()];
    this.pushTranscriptUpdate(state, events);
  }

  private pushTranscript(
    state: OpenTranscript,
    events: readonly PresentationEvent[],
    kind: 'subagent_transcript' | 'subagent_transcript_update',
  ): void {
    state.theme = state.readTheme?.() ?? state.theme;
    this.options.push({
      seq: RESYNC_CONTROL_SEQ,
      kind,
      payload: {
        parentSessionId: this.options.sessionId,
        childSessionId: state.childSessionId,
        generation: this.options.generation,
        revision: ++this.revision,
        mode: state.mode,
        interactive: state.interactive,
        ...(state.label === undefined ? {} : { label: state.label }),
        ...(state.theme === undefined ? {} : { theme: state.theme }),
        activity: state.activity,
        events: events as unknown as JsonValue,
      },
      control: true,
    });
  }

  private pushTranscriptUpdate(
    state: OpenTranscript,
    events: readonly PresentationEvent[],
  ): void {
    this.pushTranscript(state, events, 'subagent_transcript_update');
  }

  /**
   * Keep the open transcript's top bar aligned with the authoritative
   * descendant catalog after each refresh: a child that settles becomes
   * "not resident" without the user closing and reopening the transcript. An
   * update is pushed only when a displayed fact actually changed.
   */
  private syncTranscriptFromCatalog(): void {
    const state = this.transcript;
    if (!state?.ready) return;
    const entry = this.subagents.get(state.childSessionId);
    if (entry === undefined || entry.kind !== 'child') return;
    const changed =
      entry.activity !== state.activity
      || entry.mode !== state.mode
      || (entry.label !== undefined && entry.label !== state.label)
      || (state.readTheme?.() ?? state.theme) !== state.theme;
    if (!changed) return;
    state.activity = entry.activity;
    if (state.interactive) this.bindTranscriptTail(state);
    state.mode = entry.mode;
    if (entry.label !== undefined) state.label = entry.label;
    this.pushTranscriptUpdate(state, []);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.closeTranscript();
    this.abort.abort();
    // pending notification batches die with the bridge — timers cleared,
    // nothing flushed after dispose (zero post-dispose side effects), read
    // cursors dropped with the session they belonged to.
    for (const timer of this.pendingTimers.values()) clearTimeout(timer);
    this.pendingTimers.clear();
    this.pending.clear();
    this.readOffsets.clear();
    for (const dispose of this.disposers.splice(0).reverse()) {
      try { dispose(); } catch { /* teardown remains best-effort */ }
    }
    this.jobs.clear();
    this.subagents.clear();
    this.descendants.clear();
    for (const dispose of [...this.descendantWatchers.values()]) dispose();
    this.descendantWatchers.clear();
  }

  private notice(message: string): void {
    if (this.disposed || !this.options.live()) return;
    this.options.push({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'work_surface_notice',
      payload: { sessionId: this.options.sessionId, generation: this.options.generation, message },
      control: true,
    });
  }

  private error(operation: 'refresh' | 'kill' | 'interrupt' | 'transcript' | 'team', value: unknown): void {
    if (this.disposed || !this.options.live()) return;
    const message = value instanceof Error ? value.message : String(value);
    this.options.warn?.(`${operation}: ${message}`);
    this.options.push({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'work_surface_error',
      payload: { sessionId: this.options.sessionId, generation: this.options.generation, operation, message },
      control: true,
    });
  }
}
