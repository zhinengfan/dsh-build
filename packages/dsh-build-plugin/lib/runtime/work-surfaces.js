import { t } from '../i18n.js';
import { SubmissionQueueProjection } from './submission-queue.js';
import { randomUUID } from 'node:crypto';
import { isAbsolute } from 'node:path';
import { ToolPresenter } from '../tools.js';
import { memberDescriptor, MemberRuns, renameSession, teamRoster } from './team-session.js';
import { TeamMode } from './team-mode.js';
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
function memberRefusalCause(error) {
    if (error.cause instanceof Error && 'code' in error.cause) {
        switch (error.cause.code) {
            case 'ACTIVATION_LIMIT_REACHED':
            case 'NOT_RESUMABLE':
            case 'CONTINUATION_UNAVAILABLE':
                return error.cause;
        }
    }
}
function describeMemberFailure(error) {
    if (!(error instanceof Error))
        return String(error);
    return memberRefusalCause(error)?.message ?? error.message;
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
    return memberRefusalCause(error) !== undefined;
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
    mode;
    refreshOwed = false;
    abort = new AbortController();
    disposers = [];
    jobs = new Map();
    runs;
    streams = new Map();
    roster = teamRoster('', []);
    catalogReady = false;
    providers = new Map();
    readOnly = new Set();
    settlements = new Map();
    get subagents() { return this.roster.entries; }
    origins = new TaskOriginTracker();
    output;
    stops;
    /** Per-live-descendant disposers for its own edge/catalog watchers. */
    descendantWatchers = new Map();
    /** The currently open read-only child transcript, if any. */
    transcript;
    constructor(options) {
        this.options = options;
        if (options.team)
            this.mode = options.teamMode ?? new TeamMode(options.agent.ctx);
        this.runs = options.memberRuns ?? new MemberRuns();
        this.stops = options.jobStops ?? new Map();
        if (options.jobs) {
            this.output = new JobOutput(options.jobs, this.caller(), options.generation, key => this.isLive() ? this.jobs.get(key) : undefined, () => this.throttleWindowMs(), event => {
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
        if (this.mode)
            this.disposers.push(this.mode.bind(() => this.publish(false)));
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
        // Seed origin from the authoritative durable replay only AFTER the live
        // listener above is attached: an event appended in the seed window is then
        // delivered live as well (idempotent), never lost between snapshot and
        // subscription.
        this.origins.seed(this.options.initialSessionEvents ?? [], this.options.historyEnd);
        for (const event of this.options.initialSessionEvents ?? [])
            this.recordSettlement(event);
        await this.refresh(true);
    }
    recordSettlement(event) {
        if (event.type !== 'user/message' || (event.seq ?? -1) < (this.options.agent.session.inheritedEventCount ?? 0))
            return false;
        const { source } = (event.data ?? {});
        if (source?.kind !== 'subagent-settled' || !source.senderSessionId || typeof source.stopReason !== 'string')
            return false;
        this.settlements.set(source.senderSessionId, source.stopReason);
        return true;
    }
    ingestSessionEvent(event) {
        if (this.disposed)
            return;
        if (this.recordSettlement(event))
            return this.publish(false);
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
    noteEdge(edge) {
        if (this.disposed)
            return;
        const { id: childSessionId, runId } = edge;
        const previous = this.runs.get(childSessionId);
        if (!this.runs.record(edge))
            return;
        if (!this.options.live())
            return;
        if (previous && previous.runId !== runId)
            this.unwatchDescendant(childSessionId);
        if (!('stopReason' in edge)) {
            this.watchDescendant(childSessionId);
            if (this.transcript?.childSessionId === childSessionId)
                this.bindTranscriptTail(this.transcript);
        }
        else {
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
    ownedAgent(id) {
        const { agent, agents, subagents } = this.options;
        try {
            const resident = agents?.get(SessionId(id));
            if (resident?.session.id === id && subagents?.rootOf?.(resident) === agent)
                return resident;
        }
        catch {
            // A stopping agent may already have lost its runtime owner.
        }
    }
    /** Child catalogs can become durable after the root receives the start. */
    watchDescendant(childSessionId) {
        if (this.disposed || this.descendantWatchers.has(childSessionId))
            return;
        const registry = this.options.agents;
        if (typeof registry?.get !== 'function')
            return;
        const agent = this.ownedAgent(childSessionId);
        if (agent?.ctx?.on === undefined)
            return;
        const disposers = [];
        const ctx = agent.ctx;
        disposers.push(agent.ctx.on('agent/status', ({ agent: source }) => {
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
        this.settlements.clear();
        for (const event of events)
            this.recordSettlement(event);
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
    controls(entry) {
        if (!this.catalogReady || entry?.kind !== 'child' || entry.mode !== 'continuable'
            || this.readOnly.has(entry.id) || !this.exactRoot())
            return;
        const run = this.runs.get(entry.id);
        if (run && run.parentId !== entry.parentId)
            return;
        const { agent, agents, subagents, sessionQuery } = this.options;
        try {
            const child = agents?.get(SessionId(entry.id));
            if (child && (child.session.id !== entry.id || subagents?.rootOf?.(child) !== agent))
                return;
            return {
                child,
                send: !!sessionQuery && typeof subagents?.prompt === 'function',
                stop: child?.status === 'running' && run?.residency !== 'exited'
                    && typeof subagents?.interrupt === 'function',
            };
        }
        catch {
            return;
        }
    }
    member(entry) {
        const row = subagentToJson(entry);
        if (entry.kind !== 'child')
            return row;
        const run = this.runs.get(entry.id);
        if (run && run.parentId !== entry.parentId)
            return row;
        if (run?.residency)
            row.residency = run.residency;
        const provider = run?.provider ?? this.providers.get(entry.id);
        if (provider)
            row.provider = provider;
        const controls = this.controls(entry);
        if (controls?.send)
            row.canSend = true;
        if (controls?.stop)
            row.canStop = true;
        if (run?.result)
            row.result = run.result;
        else if (!run && entry.activity === 'inactive' && this.settlements.has(entry.id)) {
            row.result = { stopReason: this.settlements.get(entry.id) };
        }
        const child = this.ownedAgent(entry.id);
        if (child && run?.residency !== 'exited') {
            row.residency = 'resident';
            row.turn = child.status === 'running' && this.streams.has(entry.id) ? 'output' : child.status;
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
                    this.catalogReady = false;
                    this.publish(initial);
                    this.syncTranscriptFromCatalog();
                    throw error;
                });
            if (this.disposed || !this.options.live())
                return;
            this.roster = teamRoster(this.options.sessionId, subagents);
            this.catalogReady = true;
            // Root-scoped start/end events are already bound for this live entry.
            // Each resident descendant owns status, stream and nested catalog events.
            for (const entry of this.subagents.values()) {
                if (entry.kind !== 'child')
                    continue;
                this.watchDescendant(entry.id);
            }
            // A child that is no longer resident needs no edge watcher; on resume
            // its parent's start edge re-attaches one.
            for (const id of [...this.descendantWatchers.keys()]) {
                const entry = this.subagents.get(id);
                if (entry?.kind === 'child' && this.ownedAgent(id))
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
        const teamAvailable = this.mode !== undefined && teamProjection !== undefined && this.exactRoot();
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
                counts: this.roster.counts,
                team: {
                    ...(capacity && { capacity }),
                    enabled: teamAvailable && (teamProjection?.enabled ?? false),
                    available: teamAvailable,
                    saving: this.mode?.saving ?? false,
                    ...(this.mode && teamProjection && { mode: this.mode.snapshot(teamProjection.enabled) }),
                    ...(teamAvailable && teamProjection?.failure !== undefined ? { failure: teamProjection.failure } : {}),
                    tasks: (teamProjection?.tasks ?? []).map(task => ({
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
        for (const key of this.jobs.keys()) {
            if (!rows.has(key))
                this.output?.remove(key);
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
            this.output?.remove(key);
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
    follow(jobId, requestId, rowKey) {
        if (!requestId || !this.isLive())
            return;
        if (jobId === undefined && rowKey === undefined)
            return this.output?.close(requestId);
        const job = rowKey ? this.jobs.get(rowKey) : undefined;
        if (job && job.id === jobId)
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
        const { agent, agents, sessionId, subagents } = this.options;
        try {
            return this.isLive() && agent.session.id === sessionId && agents?.get(agent.session.id) === agent
                && subagents?.rootOf?.(agent) === agent;
        }
        catch {
            return false;
        }
    }
    async memberQuoteEvent(child, seq) {
        const selected = this.transcript;
        const { sessionQuery, agents, subagents, agent } = this.options;
        if (this.disposed || !selected?.interactive || !selected.ready || selected.childSessionId !== child
            || selected.mode !== 'continuable' || seq > selected.cursor
            || !this.controls(this.subagents.get(child))?.send || !sessionQuery)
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
                || selected.mode !== 'continuable' || !this.controls(this.subagents.get(child))?.send)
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
            if (this.transcript || !team || !this.mode || !this.exactRoot())
                return;
            return this.mode.apply(action, {
                read: () => this.exactRoot() ? this.options.teamProjection?.()?.enabled : undefined,
                set: enabled => team.setEnabled(agent, enabled, this.abort.signal),
            });
        }
        const child = SessionId(action.childSessionId);
        const selected = this.transcript;
        let invoked = false;
        try {
            if (selected?.childSessionId !== child || !selected.interactive || !selected.ready) {
                throw new Error(t('ws.error.member_not_open'));
            }
            if (action.type === 'member-cancel')
                return this.interrupt(child);
            const controls = this.controls(this.subagents.get(child));
            if (!controls?.send)
                throw new Error(t('ws.error.member_not_owned'));
            if (action.type === 'member-rename') {
                const resident = controls.child;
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
        const agent = this.ownedAgent(sourceId);
        if (state.observedAgent === agent)
            return;
        state.disposeTail?.();
        state.disposeTail = undefined;
        state.observedAgent = agent;
        if (!agent)
            return;
        if (state.interactive)
            state.tools = new ToolPresenter(agent.ctx.get('tools'), agent);
        const feed = (event) => {
            if (!external || (event.seq >= (agent.session.inheritedEventCount ?? 0)
                && this.isExternalReceipt(event, state.childSessionId)))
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
        if (!this.controls(current)?.stop)
            return this.error('interrupt', t('ws.error.member_unavailable'));
        try {
            // The host rechecks the exact live ancestor at admission.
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
            interactive: this.controls(current)?.send === true,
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
            const latest = this.subagents.get(childSessionId);
            if (latest?.kind !== 'child' || latest.parentId !== current.parentId || latest.mode !== current.mode) {
                throw new Error(t('ws.error.transcript_unavailable'));
            }
            if (current.mode !== 'external') {
                const descriptor = memberDescriptor(observation, current.parentId);
                if (descriptor)
                    this.providers.set(childSessionId, descriptor.provider);
                if (current.mode === 'continuable' && descriptor && descriptor.mode !== 'continuable') {
                    this.readOnly.add(childSessionId);
                }
                state.interactive &&= !!descriptor && this.controls(latest)?.send === true;
                if (descriptor || this.readOnly.has(childSessionId))
                    this.publish(false);
            }
            state.activity = latest.activity;
            state.cursor = transcriptCursor(observation, observation.events);
            if (state.interactive) {
                state.readTheme = this.options.observeMemberTheme?.(childSessionId, memberDirectory(observation, state.cursor, state.buffered));
            }
            const events = state.projector.fold(current.mode === 'external'
                ? observation.events.slice(observation.inheritedEventCount ?? 0).filter(event => this.isExternalReceipt(event, childSessionId))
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
        if (state.interactive && !this.controls(entry)?.send) {
            this.closeTranscript();
            return;
        }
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
            payload: { sessionId: this.options.sessionId, generation: this.options.generation, operation, message,
                ...(jobId && { jobId, rowKey: jobKey(this.caller(), jobId) }) },
            control: true,
        });
    }
}
//# sourceMappingURL=work-surfaces.js.map