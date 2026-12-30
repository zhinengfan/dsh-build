import { t } from '../i18n.js';
import { SubmissionQueueProjection } from './submission-queue.js';
import { randomUUID } from 'node:crypto';
import { isAbsolute } from 'node:path';
import { ToolPresenter } from '../tools.js';
import { renameSession } from './team-session.js';
import { SessionId } from '@deepseek-ai/dsh-session';
import { currentProjection } from './projection-read.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { TaskOriginTracker, jobKey } from './task-origin.js';
import { JobOutput } from './job-output.js';
function running(job) {
    return job.status === 'running' || job.status === 'stopping';
}
/**
 * The highest durable seq represented by an observation cut. Prefer the
 * host's explicit `cursor`; fall back to the events' own seqs when an older
 * seam shape omits it (never invent a coordinate).
 */
function transcriptCursor(observation, events) {
    const cursor = Number(observation.cursor);
    if (Number.isFinite(cursor))
        return cursor;
    let max = -1;
    for (const event of events)
        max = Math.max(max, Number(event.seq));
    return max;
}
function memberDirectory(observation, cursor, buffered) {
    const projected = currentProjection(observation.projections, 'workingDirectory');
    let cwd = observation.header.cwd;
    let directorySeq = -1;
    if (typeof projected === 'string' && isAbsolute(projected) && observation.projections?.asOfSeq === cursor) {
        cwd = projected;
        directorySeq = cursor;
    }
    const advance = (event) => {
        const seq = Number(event.seq);
        const type = event.type;
        if (seq <= directorySeq || type !== 'working-directory/change')
            return;
        const data = event.data;
        if (typeof data === 'object' && data !== null && 'cwd' in data
            && typeof data.cwd === 'string' && isAbsolute(data.cwd)) {
            cwd = data.cwd;
            directorySeq = seq;
        }
    };
    if (directorySeq < cursor) {
        for (const event of observation.events) {
            if (event.seq <= cursor)
                advance(event);
        }
    }
    for (const event of buffered) {
        if (event.seq > cursor)
            advance(event);
    }
    return cwd;
}
function describeMemberFailure(error) {
    if (!(error instanceof Error))
        return String(error);
    if (error.cause instanceof Error && 'code' in error.cause) {
        switch (error.cause.code) {
            case 'ACTIVATION_LIMIT_REACHED':
            case 'INPUT_CLOSED':
                return error.cause.message;
        }
    }
    return error.message;
}
/** RC2 can throw after inserting the prompt (for example during wake).
 * Only an explicit admission refusal makes the original safe to retry. */
function memberRefused(error) {
    if (!(error instanceof Error))
        return false;
    if ('code' in error && [
        'gateway/bad-request', 'subagent/attachment-invalid', 'subagent/invalid-time-zone',
        'subagent/not-resumable', 'subagent/unauthorized', 'subagent/delivery-unavailable',
    ].includes(String(error.code)))
        return true;
    return error.cause instanceof Error && 'code' in error.cause
        && (error.cause.code === 'ACTIVATION_LIMIT_REACHED' || error.cause.code === 'INPUT_CLOSED');
}
function subagentToJson(entry) {
    const out = {
        kind: entry.kind,
        id: entry.id,
        parentId: entry.parentId,
        depth: entry.depth,
    };
    if (entry.kind === 'diagnostic') {
        out.reason = entry.reason;
    }
    else {
        out.activity = entry.activity;
        out.hasChildren = entry.hasChildren;
        out.mode = entry.mode;
        const label = entry.label ?? entry.name;
        if (label !== undefined)
            out.label = label;
    }
    return out;
}
// The root agent can keep running while its Team window is closed.
export class MemberRuns {
    runs = new Map();
    retired = new Set();
    get(id) {
        return this.runs.get(id);
    }
    record(id, kind, runId) {
        const current = this.runs.get(id);
        const key = JSON.stringify([id, runId]);
        if (this.retired.has(key))
            return false;
        if (kind === 'end') {
            this.retired.add(key);
            if (current && current.runId !== runId && current.residency === 'resident')
                return false;
        }
        else if (current && current.runId !== runId) {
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
    options;
    revision = 0;
    disposed = false;
    refreshing = false;
    memberQueue = new SubmissionQueueProjection();
    teamSaving = false;
    teamSaveError;
    refreshOwed = false;
    abort = new AbortController();
    disposers = [];
    jobs = new Map();
    runs;
    streams = new Map();
    subagents = new Map();
    origins = new TaskOriginTracker();
    output;
    stops;
    /** Known descendant ids (start edge or a recursive catalog). Only used to
     * route lifecycle refresh; never a task state authority. */
    descendants = new Set();
    /** Per-live-descendant disposers for its own edge/catalog watchers. */
    descendantWatchers = new Map();
    /** The currently open read-only child transcript, if any. */
    transcript;
    constructor(options) {
        this.options = options;
        this.runs = options.memberRuns ?? new MemberRuns();
        this.stops = options.jobStops ?? new Map();
        if (options.jobs) {
            this.output = new JobOutput(options.jobs, this.caller(), options.generation, id => this.isLive() ? this.visibleJob(id) : undefined, () => this.throttleWindowMs(), event => {
                if (this.isLive())
                    options.push(event);
            }, options.warn);
        }
    }
    /** This bridge's caller identity for the session-fenced jobs surface. */
    caller() {
        return SessionId(this.options.sessionId);
    }
    /** the notification throttle window in ms (0 = notifications disabled). */
    throttleWindowMs() {
        const getter = this.options.jobOutputThrottleMs;
        if (getter === undefined)
            return 0;
        const value = getter();
        return typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : 0;
    }
    async start() {
        const { jobs } = this.options;
        if (jobs) {
            this.disposers.push(jobs.attachController('dsh-build-tui'));
            this.disposers.push(jobs.events.subscribe({ owner: this.caller() }, event => {
                try {
                    this.onJobEvent(event);
                }
                catch (error) {
                    this.options.warn?.('job event failed: ' + String(error));
                }
            }));
        }
        // Origin inputs and the durable child-discovery trigger are owned here,
        // next to the snapshot they classify: the exact agent's `session/event`
        // stream carries every `job/registered`, `tool/*` and `subagent/catalog`
        // row. This is the same authoritative Session Log the projector consumes —
        // never a second task state.
        const scopedCtx = this.options.agent.ctx;
        if (scopedCtx?.on !== undefined) {
            this.disposers.push(scopedCtx.on('session/event', (session, event) => {
                if (session === this.options.agent.session)
                    this.ingestSessionEvent(event);
            }));
        }
        // a foreground one-shot subagent does not register a `kind: 'subagent'`
        // job, so the jobs event stream never announces it. Subscribe to DSH's
        // parent-scoped lifecycle edges and re-enumerate descendants so the child /
        // diagnostic row reaches the Tasks pane. The disposer is balanced on
        // dispose/swap alongside the job disposers.
        if (this.options.subscribeSubagents !== undefined) {
            this.disposers.push(this.options.subscribeSubagents((childSessionId, kind, runId) => {
                this.noteEdge(childSessionId, kind ?? 'start', runId);
            }));
        }
        // Seed origin from the authoritative durable replay only AFTER the live
        // listener above is attached: an event appended in the seed window is then
        // delivered live as well (idempotent), never lost between snapshot and
        // subscription.
        this.origins.seed(this.options.initialSessionEvents ?? [], this.options.historyEnd);
        await this.refresh(true);
    }
    ingestSessionEvent(event) {
        if (this.disposed)
            return;
        if (event.type === 'subagent/catalog' || event.type.startsWith('team/')) {
            void this.refresh(false);
            return;
        }
        if (!event.type.startsWith('job/') && !event.type.startsWith('tool/ptc-dispatch'))
            return;
        const before = [...this.jobs.values()].map(job => this.origins.origin(job.owner, job.id));
        if (!this.origins.feed(event))
            return;
        if ([...this.jobs.values()].some((job, i) => this.origins.origin(job.owner, job.id) !== before[i])) {
            this.publish(false);
        }
    }
    noteEdge(childSessionId, kind, runId) {
        if (this.disposed)
            return;
        const previous = this.runs.get(childSessionId);
        if (runId && !this.runs.record(childSessionId, kind, runId))
            return;
        if (!this.options.live())
            return;
        if (previous && previous.runId !== runId)
            this.unwatchDescendant(childSessionId);
        if (kind === 'start') {
            this.descendants.add(childSessionId);
            this.watchDescendant(childSessionId);
            if (this.transcript?.childSessionId === childSessionId)
                this.bindTranscriptTail(this.transcript);
        }
        else {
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
    watchDescendant(childSessionId) {
        if (this.disposed || this.descendantWatchers.has(childSessionId))
            return;
        const registry = this.options.agents;
        if (typeof registry?.get !== 'function')
            return;
        const agent = registry.get(SessionId(childSessionId));
        if (agent?.ctx?.on === undefined)
            return;
        const disposers = [];
        const ctx = agent.ctx;
        disposers.push(ctx.on('subagent/start', (info) => {
            this.noteEdge(String(info.id), 'start', info.runId);
        }), ctx.on('subagent/end', (info) => {
            this.noteEdge(String(info.id), 'end', info.runId);
        }), agent.ctx.on('agent/status', ({ agent: source }) => {
            if (source !== agent || registry.get(SessionId(childSessionId)) !== agent)
                return;
            if (agent.status === 'idle')
                this.streams.delete(childSessionId);
            void this.refresh(false);
        }), agent.ctx.on('agent/assistant-stream', ({ agent: source, frame }) => {
            if (source !== agent || registry.get(SessionId(childSessionId)) !== agent)
                return;
            const active = this.streams.get(childSessionId);
            if (frame.type === 'chunk' && frame.chunk.type === 'text-delta' && frame.chunk.text) {
                if (active === frame.attemptId)
                    return;
                this.streams.set(childSessionId, frame.attemptId);
            }
            else if (frame.type === 'end' && active === frame.attemptId) {
                this.streams.delete(childSessionId);
            }
            else
                return;
            void this.refresh(false);
        }), ctx.on('session/event', (session, event) => {
            if (session !== agent.session)
                return;
            if (event.type !== 'subagent/catalog')
                return;
            const childId = event.data?.childId;
            if (typeof childId !== 'string' || childId.length === 0)
                return;
            this.descendants.add(childId);
            this.watchDescendant(childId);
            void this.refresh(false);
        }));
        this.descendantWatchers.set(childSessionId, () => {
            for (const dispose of disposers)
                dispose();
            this.streams.delete(childSessionId);
            this.descendantWatchers.delete(childSessionId);
        });
    }
    unwatchDescendant(childSessionId) {
        this.descendantWatchers.get(childSessionId)?.();
    }
    /**
     * Rebuild origin inputs from the authoritative replay after a seq gap. The
     * event log must belong to THIS bridge's session: a background session's gap
     * reaches its entry listener after its own bridge was disposed, and must
     * never reseed the current window's tracker with another session's log.
     * Returns whether the seed was accepted.
     */
    reseed(sessionId, events) {
        if (this.disposed || sessionId !== this.options.sessionId)
            return false;
        this.origins.seed(events, this.options.historyEnd);
        void this.refresh(false);
        return true;
    }
    lastCapacity;
    refreshCapacity() {
        if (this.disposed || !this.options.live())
            return;
        const next = this.capacity();
        if (next?.running !== this.lastCapacity?.running || next?.limit !== this.lastCapacity?.limit) {
            void this.refresh();
        }
    }
    capacity() {
        const { agent, subagents } = this.options;
        try {
            if (!subagents || (subagents.rootOf && subagents.rootOf(agent) !== agent))
                return;
            const value = subagents.capacityOf?.(agent);
            if (value && [value.running, value.limit].every(n => Number.isSafeInteger(n) && n >= 0)) {
                return { running: value.running, limit: value.limit };
            }
        }
        catch {
            // The host can release the root while enumeration is in flight.
        }
    }
    member(entry) {
        const row = subagentToJson(entry);
        if (entry.kind !== 'child')
            return row;
        const run = this.runs.get(entry.id);
        if (run)
            row.residency = run.residency;
        const child = this.options.agents?.get?.(SessionId(entry.id));
        if (child && run?.residency !== 'exited') {
            try {
                if (this.options.subagents?.rootOf?.(child) === this.options.agent) {
                    row.residency = 'resident';
                    row.turn = child.status === 'running' && this.streams.has(entry.id) ? 'output' : child.status;
                }
            }
            catch {
                // A stopping agent may already have lost its runtime owner.
            }
        }
        return row;
    }
    async refresh(initial = false) {
        if (this.disposed || !this.options.live())
            return;
        // Commit the synchronous read before yielding. A later subscription event
        // always wins over this cut, even while descendant discovery is suspended.
        try {
            this.readRoster();
        }
        catch (error) {
            this.error('refresh', error);
            return;
        }
        if (this.refreshing) {
            this.refreshOwed = true;
            return;
        }
        this.refreshing = true;
        try {
            const subagents = this.options.subagents === undefined
                ? []
                : await this.options.subagents.listDescendants(SessionId(this.options.sessionId), this.abort.signal).catch(error => {
                    // A failed descendant lookup must not hide the independent jobs roster.
                    this.publish(initial);
                    throw error;
                });
            if (this.disposed || !this.options.live())
                return;
            this.subagents = new Map(subagents.map((entry) => [entry.id, entry]));
            // Seed the lifecycle-routing set from the recursive catalog: a child
            // that settles while this window was elsewhere must still trigger a
            // refresh on its root-level end edge (the start edge may predate us).
            for (const entry of subagents) {
                if (entry.kind !== 'child')
                    continue;
                this.descendants.add(entry.id);
                this.watchDescendant(entry.id);
            }
            // A child that is no longer resident needs no edge watcher; on resume
            // its parent's start edge re-attaches one.
            for (const id of [...this.descendantWatchers.keys()]) {
                const entry = this.subagents.get(id);
                if (entry?.kind === 'child' && this.options.agents?.get?.(SessionId(id)))
                    continue;
                this.unwatchDescendant(id);
            }
            this.publish(initial);
            // The open transcript's top bar follows the authoritative catalog (a
            // settled child must stop advertising "running" without requiring a
            // close/reopen). Rows are not a second task state: this reads the same
            // snapshot just pushed.
            this.syncTranscriptFromCatalog();
        }
        catch (error) {
            if (!this.abort.signal.aborted)
                this.error('refresh', error);
        }
        finally {
            this.refreshing = false;
            if (this.refreshOwed) {
                this.refreshOwed = false;
                void this.refresh(false);
            }
        }
    }
    publish(initial) {
        if (!this.isLive())
            return;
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
                jobs: this.jobRows(),
                subagents: [...this.subagents.values()].map(entry => this.member(entry)),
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
    }
    isLive() {
        return !this.disposed && this.options.live();
    }
    visibleJob(id) {
        return this.jobs.get(jobKey(this.caller(), id)) ?? this.jobs.get(jobKey(undefined, id));
    }
    /** The status lane consumes the same caller-owned rows as the panel. */
    ownedJobs() {
        return [...this.jobs.values()].filter(job => job.owner === this.caller());
    }
    readRoster() {
        const list = this.options.jobs?.list(this.caller()) ?? [];
        const rows = new Map();
        for (const job of list) {
            if (job.owner !== undefined && job.owner !== this.caller())
                continue;
            this.origins.inRegistry(job.owner, job.id);
            if (!job.attached)
                rows.set(jobKey(job.owner, job.id), job);
        }
        for (const [key, job] of this.jobs) {
            if (!rows.has(key))
                this.output?.remove(job.id);
        }
        // A job may have left the registry while another window was active.
        for (const key of this.stops.keys()) {
            if (!rows.has(key))
                this.stops.delete(key);
        }
        this.jobs = rows;
        this.output?.reconcile(rows.values());
    }
    onJobEvent(event) {
        if (!this.isLive())
            return;
        if (event.type === 'output') {
            const job = this.jobs.get(jobKey(event.owner, event.id));
            if (job && running(job))
                this.output?.output(job, event.total);
            return;
        }
        const { job } = event;
        if (job.owner !== undefined && job.owner !== this.caller())
            return;
        const key = jobKey(job.owner, job.id);
        const previous = this.jobs.get(key);
        this.origins.inRegistry(job.owner, job.id);
        if (event.type === 'removed' || job.attached) {
            if (event.type === 'removed')
                this.origins.forget(job.owner, job.id);
            if (!this.jobs.delete(key))
                return;
            this.stops.delete(key);
            this.output?.remove(job.id);
        }
        else {
            if (previous && !running(previous))
                return;
            this.jobs.set(key, job);
            if (!previous)
                this.output?.registered(job, event.type !== 'registered');
            if (event.type === 'settled')
                this.output?.settled(event);
        }
        this.publish(false);
    }
    jobRows() {
        const current = [], records = [], unowned = [], copied = [];
        for (const [rowKey, job] of this.jobs) {
            const scope = !job.owner ? 'unowned' : running(job) ? 'current' : 'record';
            const stopRequestedAt = this.stops.get(rowKey);
            const row = {
                id: job.id, rowKey, scope, origin: this.origins.origin(job.owner, job.id),
                kind: job.kind, label: job.label, status: job.status, startedAt: job.startedAt,
                output: { total: job.output.total, earliest: job.output.earliest },
            };
            if (job.owner)
                row.owner = job.owner;
            if (job.description?.trim())
                row.description = job.description.trim();
            if (job.outputLimitBytes !== undefined)
                row.outputLimitBytes = job.outputLimitBytes;
            if (job.progress !== undefined)
                row.progress = job.progress;
            if (job.detail !== undefined)
                row.detail = job.detail;
            if (job.finishedAt !== undefined)
                row.finishedAt = job.finishedAt;
            if (job.exitCode !== undefined)
                row.exitCode = job.exitCode;
            if (stopRequestedAt !== undefined)
                row.stopRequestedAt = stopRequestedAt;
            (scope === 'current' ? current : scope === 'record' ? records : unowned).push(row);
        }
        for (const fact of this.origins.history()) {
            const scope = fact.owner === this.caller() ? 'record' : 'copied';
            const row = {
                id: fact.jobId, rowKey: jobKey(fact.owner, fact.jobId), scope, owner: fact.owner,
                origin: this.origins.origin(fact.owner, fact.jobId),
                label: fact.label, kind: fact.kind, startedAt: fact.startedAt,
                status: 'status' in fact ? fact.status : 'unknown',
            };
            if ('finishedAt' in fact)
                row.finishedAt = fact.finishedAt;
            if ('detail' in fact && fact.detail !== undefined)
                row.detail = fact.detail;
            (scope === 'record' ? records : copied).push(row);
        }
        return [...current, ...records, ...unowned, ...copied];
    }
    follow(jobId, requestId) {
        if (!requestId || !this.isLive())
            return;
        if (jobId === undefined)
            return this.output?.close(requestId);
        const job = this.visibleJob(jobId);
        if (job)
            this.output?.follow(job, requestId);
    }
    kill(jobId) {
        const { jobs, agents, agent } = this.options;
        const caller = this.caller();
        const key = jobKey(caller, jobId);
        const selected = this.jobs.get(key);
        if (!this.isLive() || !jobs || !selected || agent.session.id !== caller) {
            return this.error('kill', t('ws.error.job_unavailable'), jobId);
        }
        if (this.stops.has(key) || selected.status === 'stopping')
            return;
        if (selected.status !== 'running')
            return this.error('kill', t('ws.error.job_finished'), jobId);
        try {
            const fresh = jobs.get(selected.id, caller);
            if (fresh.id !== jobId || fresh.owner !== caller || fresh.attached || fresh.startedAt !== selected.startedAt
                || !this.isLive() || (agents && agents.get(caller) !== agent)) {
                return this.error('kill', t('ws.error.job_unavailable'), jobId);
            }
            if (fresh.status !== 'running') {
                if (fresh.status !== 'stopping')
                    this.error('kill', t('ws.error.job_finished'), jobId);
                void this.refresh();
                return;
            }
            // RC2 emits stopping synchronously inside kill. Keep the request clock
            // through rebind and settlement, without inferring the final outcome.
            this.stops.set(key, Date.now());
            const result = jobs.kill(selected.id, caller, 'cancelled from dsh-build TUI');
            if (result === 'requested') {
                const current = this.jobs.get(key);
                if (current && running(current))
                    this.notice(t('team.job_stop_requested'), jobId);
                if (current === selected)
                    this.publish(false);
            }
            else {
                this.stops.delete(key);
                this.error('kill', t('ws.error.job_finished'), jobId);
                void this.refresh();
            }
        }
        catch (error) {
            this.stops.delete(key);
            this.error('kill', error, jobId);
        }
    }
    exactRoot() {
        const { agent, agents, live, subagents } = this.options;
        return live() && agents?.get(agent.session.id) === agent && subagents?.rootOf?.(agent) === agent;
    }
    async memberQuoteEvent(child, seq) {
        const selected = this.transcript;
        const { sessionQuery, agents, subagents, agent } = this.options;
        if (this.disposed || !selected?.interactive || !selected.ready || selected.childSessionId !== child
            || selected.mode !== 'continuable' || seq > selected.cursor || !this.exactRoot() || !sessionQuery)
            return;
        const resident = agents?.get(SessionId(child));
        if (resident) {
            if (subagents?.rootOf?.(resident) !== agent || resident.session.id !== child)
                return;
            return resident.session.snapshotEvents().find(event => event.seq === seq);
        }
        const cut = await sessionQuery.observeSession(SessionId(child), { signal: this.abort.signal, projectionMode: 'none' });
        try {
            if (cut.header.id !== child || selected.closed || selected !== this.transcript
                || selected.mode !== 'continuable' || !this.exactRoot())
                return;
            return cut.events.find(event => event.seq === seq);
        }
        finally {
            cut[Symbol.dispose]();
        }
    }
    async memberAction(action, settle) {
        const { agent, sessionId, generation, subagents, team } = this.options;
        if (action.sessionId !== sessionId || action.generation !== generation || this.disposed) {
            if (settle && (action.type === 'member-submit' || action.type === 'member-rename')) {
                this.memberReceipt(action, settle, t('submit.expired'));
            }
            return;
        }
        if (action.type === 'team-mode') {
            if (this.transcript?.interactive || team === undefined || this.teamSaving)
                return;
            this.teamSaving = true;
            this.teamSaveError = undefined;
            void this.refresh(false);
            try {
                if (!this.exactRoot())
                    throw new Error(t('ws.error.root_required'));
                await team.setEnabled(agent, action.scope === 'enable', this.abort.signal);
                this.notice(t(action.scope === 'enable' ? 'team.enabled' : 'team.disabled'));
            }
            catch (error) {
                this.teamSaveError = error instanceof Error ? error.message : String(error);
                this.error('team', error);
            }
            finally {
                this.teamSaving = false;
                void this.refresh(false);
            }
            return;
        }
        const child = SessionId(action.childSessionId);
        const selected = this.transcript;
        let invoked = false;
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
                if (subagents?.interruptByUser === undefined)
                    throw new Error(t('ws.error.interrupt_unavailable'));
                subagents.interruptByUser(child);
                this.notice(t('team.interrupt_requested'));
                return;
            }
            if (action.type === 'member-rename') {
                if (resident === undefined)
                    throw new Error(t('ws.error.member_active_required'));
                invoked = true;
                await renameSession(resident.ctx, resident.session, action.text);
            }
            else {
                if (subagents?.prompt === undefined)
                    throw new Error(t('ws.error.member_input_unavailable'));
                const content = action.text.trim() ? [{ type: 'text', text: action.text }] : [];
                for (const image of action.images ?? []) {
                    content.push({ type: 'image', mediaType: image.mediaType, data: image.data,
                        ...(image.name === undefined ? {} : { name: image.name }) });
                }
                invoked = true;
                const receipt = await subagents.prompt({
                    requestId: randomUUID(),
                    childSessionId: child,
                    delivery: action.scope === 'steer' ? 'steer' : 'queue',
                    content,
                }, this.abort.signal);
                this.memberReceipt(action, settle, undefined, receipt.messageId);
                if (this.transcript === selected)
                    this.bindTranscriptTail(selected);
                return;
            }
            this.memberReceipt(action, settle);
        }
        catch (error) {
            if (action.type === 'member-cancel')
                this.error('interrupt', error);
            else
                this.memberReceipt(action, settle, describeMemberFailure(error), undefined, invoked && !memberRefused(error));
        }
    }
    memberReceipt(action, settle, reason, messageId, unknown = false) {
        if (!settle && (this.disposed || !this.options.live()))
            return;
        (settle ?? this.options.push)({
            seq: RESYNC_CONTROL_SEQ,
            kind: 'member_receipt',
            payload: {
                sessionId: this.options.sessionId,
                generation: this.options.generation,
                childSessionId: action.childSessionId,
                submissionId: action.submissionId,
                ...(reason === undefined ? { accepted: true }
                    : unknown ? { acceptance: 'unknown', reason } : { accepted: false, reason }),
                ...(messageId === undefined ? {} : { messageId }),
            },
            control: true,
        });
    }
    isExternalReceipt(event, id) {
        if (event.type !== 'user/message')
            return false;
        const { source } = event.data;
        return source?.kind === 'subagent-settled' && source.senderSessionId === id;
    }
    pushMemberQueue(state) {
        if (!state.interactive || !state.ready || this.transcript !== state || !this.options.live())
            return;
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
    bindTranscriptTail(state) {
        const external = state.mode === 'external';
        const entry = this.subagents.get(state.childSessionId);
        const sourceId = external ? entry?.parentId : state.childSessionId;
        if (sourceId === undefined)
            return;
        const agent = this.options.agents?.get(SessionId(sourceId));
        if (agent === undefined || state.observedAgent === agent)
            return;
        state.disposeTail?.();
        state.observedAgent = agent;
        if (state.interactive)
            state.tools = new ToolPresenter(agent.ctx.get('tools'), agent);
        const feed = (event) => {
            if (!external || this.isExternalReceipt(event, state.childSessionId))
                this.ingestTranscriptEvent(state, event);
        };
        const disposeLog = agent.ctx.on('session/event', (session, event) => {
            if (session === agent.session)
                feed(event);
        });
        const disposeStream = agent.ctx.on('agent/assistant-stream', ({ agent: source, frame }) => {
            if (external || source !== agent || !state.ready || state.closed || !this.options.live())
                return;
            const event = state.projector.projectAssistantStreamFrame(frame, state.cursor);
            if (event !== null)
                this.pushTranscriptUpdate(state, [event]);
        });
        const disposeInbox = state.interactive ? [
            'agent/inbox/inserted', 'agent/inbox/claimed', 'agent/inbox/discarded',
        ].map(name => agent.ctx.on(name, (payload) => {
            if (payload.agent === agent)
                this.pushMemberQueue(state);
        })) : [];
        state.disposeTail = () => {
            disposeLog();
            disposeStream();
            for (const dispose of disposeInbox)
                dispose();
        };
        if (state.ready) {
            for (const event of agent.session.snapshotEvents())
                feed(event);
            this.pushMemberQueue(state);
        }
    }
    interrupt(childSessionId) {
        const current = this.subagents.get(childSessionId);
        if (current === undefined ||
            current.kind !== 'child' ||
            // Only a continuable local child exposes an interruptible activation;
            // one-shot and external rows are not controllable here.
            current.mode !== 'continuable' ||
            current.activity !== 'running' ||
            !this.options.live())
            return this.error('interrupt', t('ws.error.member_unavailable'));
        try {
            // Interrupt admission requires a SubagentInterruptAuthority (shape
            // unchanged 0.1.2-rc.1 → 0.1.5-rc.1): the
            // exact live parent Agent (`ancestor`) is the strongest identity the
            // bridge holds, and the runtime verifies the target sits in its lineage.
            if (this.options.subagents === undefined)
                return this.error('interrupt', t('ws.error.interrupt_unavailable'));
            this.options.subagents.interrupt(SessionId(childSessionId), {
                kind: 'ancestor',
                agent: this.options.agent,
            });
            this.notice(t('team.interrupt_requested'));
            void this.refresh(false);
        }
        catch (error) {
            this.error('interrupt', error);
        }
    }
    async openTranscript(childSessionId) {
        const current = this.subagents.get(childSessionId);
        if (current === undefined || current.kind !== 'child' || !this.options.live()) {
            return this.error('transcript', t('ws.error.transcript_unavailable'));
        }
        const query = this.options.sessionQuery;
        if (query === undefined)
            return this.error('transcript', t('ws.error.transcript_query_unavailable'));
        // One open transcript at a time: release the previous child's live
        // subscription before attaching the next (never two child event streams
        // into one surface).
        this.closeTranscript();
        const state = {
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
        let observation;
        try {
            const sourceSession = current.mode === 'external' ? current.parentId : childSessionId;
            observation = await query.observeSession(SessionId(sourceSession), { projectionMode: 'all', signal: this.abort.signal });
            if (this.disposed || state.closed || this.transcript !== state || !this.options.live())
                return;
            if (observation.header.id !== sourceSession)
                throw new Error(t('ws.error.session_mismatch'));
            state.cursor = transcriptCursor(observation, observation.events);
            if (state.interactive) {
                state.readTheme = this.options.observeMemberTheme?.(childSessionId, memberDirectory(observation, state.cursor, state.buffered));
            }
            const events = state.projector.fold(current.mode === 'external'
                ? observation.events.filter(event => this.isExternalReceipt(event, childSessionId))
                : observation.events, state.tools);
            this.pushTranscript(state, events, 'subagent_transcript');
            state.ready = true;
            this.pushMemberQueue(state);
            const pending = state.buffered.splice(0);
            pending.sort((left, right) => Number(left.seq) - Number(right.seq));
            for (const event of pending)
                this.ingestTranscriptEvent(state, event);
        }
        catch (error) {
            if (!this.abort.signal.aborted)
                this.error('transcript', error);
            // A failed initial cut must not leave a live child subscription behind.
            this.closeTranscript(childSessionId);
        }
        finally {
            observation?.[Symbol.dispose]();
        }
    }
    /**
     * Release the host-side live transcript subscription. Called when the
     * read-only surface closes (Esc), when another child is opened, and on
     * bridge dispose. Idempotent; a foreign child id never closes the current
     * transcript.
     */
    closeTranscript(childSessionId) {
        const state = this.transcript;
        if (state === undefined)
            return;
        if (childSessionId !== undefined && childSessionId !== state.childSessionId)
            return;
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
    ingestTranscriptEvent(state, event) {
        if (this.disposed || state.closed || this.transcript !== state)
            return;
        const seq = Number(event.seq);
        if (!Number.isFinite(seq))
            return;
        if (!state.ready) {
            state.buffered.push(event);
            return;
        }
        if (seq <= state.cursor)
            return;
        state.cursor = seq;
        const projected = state.projector.project(event, state.tools);
        const events = [projected, ...state.projector.drainDeferredUserUpdates()];
        this.pushTranscriptUpdate(state, events);
    }
    pushTranscript(state, events, kind) {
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
                events: events,
            },
            control: true,
        });
    }
    pushTranscriptUpdate(state, events) {
        this.pushTranscript(state, events, 'subagent_transcript_update');
    }
    /**
     * Keep the open transcript's top bar aligned with the authoritative
     * descendant catalog after each refresh: a child that settles becomes
     * "not resident" without the user closing and reopening the transcript. An
     * update is pushed only when a displayed fact actually changed.
     */
    syncTranscriptFromCatalog() {
        const state = this.transcript;
        if (!state?.ready)
            return;
        const entry = this.subagents.get(state.childSessionId);
        if (entry === undefined || entry.kind !== 'child')
            return;
        const changed = entry.activity !== state.activity
            || entry.mode !== state.mode
            || (entry.label !== undefined && entry.label !== state.label)
            || (state.readTheme?.() ?? state.theme) !== state.theme;
        if (!changed)
            return;
        state.activity = entry.activity;
        if (state.interactive)
            this.bindTranscriptTail(state);
        state.mode = entry.mode;
        if (entry.label !== undefined)
            state.label = entry.label;
        this.pushTranscriptUpdate(state, []);
    }
    dispose() {
        if (this.disposed)
            return;
        this.disposed = true;
        this.closeTranscript();
        this.abort.abort();
        this.output?.dispose();
        for (const dispose of this.disposers.splice(0).reverse()) {
            try {
                dispose();
            }
            catch { /* teardown remains best-effort */ }
        }
        this.jobs.clear();
        this.subagents.clear();
        this.descendants.clear();
        for (const dispose of [...this.descendantWatchers.values()])
            dispose();
        this.descendantWatchers.clear();
    }
    notice(message, jobId) {
        if (this.disposed || !this.options.live())
            return;
        this.options.push({
            seq: RESYNC_CONTROL_SEQ,
            kind: 'work_surface_notice',
            payload: { sessionId: this.options.sessionId, generation: this.options.generation, message, ...(jobId && { jobId }) },
            control: true,
        });
    }
    error(operation, value, jobId) {
        if (this.disposed || !this.options.live())
            return;
        const message = value instanceof Error ? value.message : String(value);
        this.options.warn?.(`${operation}: ${message}`);
        this.options.push({
            seq: RESYNC_CONTROL_SEQ,
            kind: 'work_surface_error',
            payload: { sessionId: this.options.sessionId, generation: this.options.generation, operation, message, ...(jobId && { jobId }) },
            control: true,
        });
    }
}
//# sourceMappingURL=work-surfaces.js.map