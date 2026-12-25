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
function asRecord(value) {
    return typeof value === 'object' && value !== null && !Array.isArray(value)
        ? value
        : undefined;
}
function asString(value) {
    return typeof value === 'string' && value !== '' ? value : undefined;
}
/** Parse one tool-call argument payload: durable calls store a JSON string,
 * PTC dispatch-start stores the JSON-normalized value/object. */
function declaredBackground(argumentsValue) {
    let parsed = argumentsValue;
    if (typeof argumentsValue === 'string') {
        try {
            parsed = JSON.parse(argumentsValue);
        }
        catch {
            return false;
        }
    }
    const record = asRecord(parsed);
    return record?.run_in_background === true;
}
/** The call identity on a `tool/result` event: the message source is the
 * authoritative host shape, `data.callId` is the tolerated fallback. */
function resultCallId(data) {
    if (data === undefined)
        return undefined;
    const message = asRecord(data.message);
    const source = asRecord(message?.source);
    return asString(source?.callId) ?? asString(data.callId) ?? asString(message?.toolCallId);
}
/**
 * The call identities a tool event can classify: the exact call plus, for a
 * nested PTC dispatch, the root invocation. Empty for job lifecycle events
 * (the registry event drives that snapshot, not the origin tracker).
 */
export function originEventCallIds(event) {
    switch (event.type) {
        case 'tool/call': {
            const callId = asString(asRecord(event.data)?.callId);
            return callId === undefined ? [] : [callId];
        }
        case 'tool/result': {
            const callId = resultCallId(asRecord(event.data));
            return callId === undefined ? [] : [callId];
        }
        case 'tool/ptc-dispatch-start':
        case 'tool/ptc-dispatch': {
            const data = asRecord(event.data);
            return [asString(data?.subCallId), asString(data?.rootCallId)]
                .filter((id) => id !== undefined);
        }
        default:
            return [];
    }
}
function registrationCall(data) {
    const toolCall = asRecord(data?.toolCall);
    if (toolCall === undefined)
        return undefined;
    return {
        callId: asString(toolCall.callId),
        rootCallId: asString(toolCall.rootCallId),
    };
}
export class TaskOriginTracker {
    /** job id → durable creating call identity. */
    jobCall = new Map();
    /** call ids whose `tool/call` (or PTC dispatch-start) we have witnessed. */
    callSeen = new Set();
    /** call ids whose result/dispatch settled. */
    callSettled = new Set();
    /** call ids explicitly declaring `run_in_background: true`. */
    declared = new Set();
    reset() {
        this.jobCall.clear();
        this.callSeen.clear();
        this.callSettled.clear();
        this.declared.clear();
    }
    /** Seed from a full authoritative replay (startup / resume / resync). */
    seed(events) {
        this.reset();
        for (const event of events)
            this.feed(event);
    }
    /** Ingest one durable event. Returns whether classification inputs changed
     * (the caller may then refresh a live snapshot). */
    feed(event) {
        switch (event.type) {
            case 'job/registered':
            case 'job/settled': {
                const data = asRecord(event.data);
                const jobId = asString(data?.jobId);
                if (jobId === undefined)
                    return false;
                const record = registrationCall(data);
                if (record === undefined)
                    return false;
                // `job/settled` repeats the registration facts; it may fill fields a
                // damaged / older registration omitted, but never erases a callId.
                const previous = this.jobCall.get(jobId);
                const merged = {
                    callId: previous?.callId ?? record.callId,
                    rootCallId: previous?.rootCallId ?? record.rootCallId,
                };
                if (previous !== undefined && previous.callId === merged.callId
                    && previous.rootCallId === merged.rootCallId)
                    return false;
                this.jobCall.set(jobId, merged);
                return true;
            }
            case 'tool/call': {
                const data = asRecord(event.data);
                const callId = asString(data?.callId);
                if (callId === undefined)
                    return false;
                this.callSeen.add(callId);
                if (declaredBackground(data?.arguments))
                    this.declared.add(callId);
                return true;
            }
            case 'tool/result': {
                const callId = resultCallId(asRecord(event.data));
                if (callId === undefined)
                    return false;
                const changed = !this.callSettled.has(callId);
                this.callSeen.add(callId);
                this.callSettled.add(callId);
                return changed;
            }
            case 'tool/ptc-dispatch-start': {
                const data = asRecord(event.data);
                const subCallId = asString(data?.subCallId);
                if (subCallId === undefined)
                    return false;
                this.callSeen.add(subCallId);
                if (declaredBackground(data?.arguments))
                    this.declared.add(subCallId);
                return true;
            }
            case 'tool/ptc-dispatch': {
                const data = asRecord(event.data);
                const subCallId = asString(data?.subCallId);
                if (subCallId === undefined)
                    return false;
                this.callSettled.add(subCallId);
                return true;
            }
            default:
                return false;
        }
    }
    /** Classify one live job by the call that created it. */
    origin(jobId) {
        const record = this.jobCall.get(jobId);
        if (record === undefined || record.callId === undefined)
            return 'unknown';
        const direct = this.classifyCall(record.callId);
        if (direct !== 'unknown')
            return direct;
        // Nested execution (PTC): a root call that already settled/declared makes
        // the job background even when the sub-call's own start was not witnessed.
        if (record.rootCallId !== undefined && record.rootCallId !== record.callId) {
            return this.classifyCall(record.rootCallId);
        }
        return 'unknown';
    }
    classifyCall(callId) {
        if (this.callSettled.has(callId))
            return 'background';
        if (this.declared.has(callId))
            return 'background';
        if (this.callSeen.has(callId))
            return 'foreground';
        return 'unknown';
    }
    /** The durable creating-call witness for one job (read-only). */
    jobCalls(jobId) {
        return this.jobCall.get(jobId);
    }
    /**
     * Lifecycle cleanup: a removed job no longer needs its creating witness.
     * Reclaim the call sets that no remaining job references; a call still
     * awaited by a registration is intentionally left alone (we only remove the
     * forgotten job's own ids).
     */
    forgetJob(jobId) {
        const record = this.jobCall.get(jobId);
        if (record === undefined)
            return;
        this.jobCall.delete(jobId);
        const referenced = new Set();
        for (const candidate of this.jobCall.values()) {
            if (candidate.callId !== undefined)
                referenced.add(candidate.callId);
            if (candidate.rootCallId !== undefined)
                referenced.add(candidate.rootCallId);
        }
        for (const callId of [record.callId, record.rootCallId]) {
            if (callId === undefined || referenced.has(callId))
                continue;
            this.callSeen.delete(callId);
            this.callSettled.delete(callId);
            this.declared.delete(callId);
        }
    }
    /** Test/diagnostic introspection: number of jobs with a creating witness. */
    knownJobs() {
        return this.jobCall.size;
    }
}
//# sourceMappingURL=task-origin.js.map