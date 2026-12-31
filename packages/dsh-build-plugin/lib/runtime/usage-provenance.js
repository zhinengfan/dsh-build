/**
 * Cache-field provenance for the official cumulative `tokenUsage` projection.
 *
 * WHY THIS EXISTS
 * ---------------
 * Provider usage makes `cacheReadTokens` / `cacheWriteTokens` optional, but the
 * token-meter fold publishes them as required numbers and substitutes `0` for
 * an omitted field (`bucketsFrom` in `@deepseek-ai/dsh-token-meter`). The wire
 * `tokenUsage` value therefore cannot tell "provider reported zero" apart from
 * "provider did not report cache fields". `status_snapshot` treats a missing
 * value as unknown, so reporting the coerced zero would be a false reading.
 *
 * This module replays exactly the usage samples the projection counts (same
 * replacement scope, same retry boundary) and records only whether each sample
 * carried each optional field. Numeric totals stay the projection's; nothing
 * here is a second token statistic.
 *
 * INPUT IS THE EXISTING EVENT PATH, NOT A NEW LOG READ
 * ----------------------------------------------------
 * The snapshot lane already receives every live `session/event` and already
 * holds the full replay array used to seed the Rust initial fold. The tracker
 * consumes that same array once per re-entry (seed) and then folds live events
 * incrementally, so a 1s refresh never copies or scans `snapshotEvents()`.
 * State is O(1): two omission counters plus the replaceable sample slot. A
 * sequence gap cannot be proven against the authoritative fold, so it marks
 * the provenance unknown until the next replay seed re-establishes it.
 *
 * The Session Log remains the only source of truth: this fold reads the same
 * durable events the projection fold reads.
 */
import { lastAssistantStreamChunk } from '@deepseek-ai/dsh-llm';
/** The fold's initial state: no sample counted, no replaceable slot. */
export const EMPTY_USAGE_CACHE_PROVENANCE = {
    samples: 0,
    missingCacheRead: 0,
    missingCacheWrite: 0,
    last: null,
};
/** Coverage of the empty fold (nothing sampled → no cache figure is reliable). */
export const EMPTY_USAGE_CACHE_COVERAGE = {
    sampled: false,
    cacheRead: false,
    cacheWrite: false,
};
function isRecord(value) {
    return value !== null && typeof value === 'object' && !Array.isArray(value);
}
/** A provider-reported non-negative integer bucket (omitted / malformed = unknown). */
function isReportedCount(value) {
    return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}
/** Turn/step identity of one usage sample; malformed samples are not counted. */
function sampleIdentity(data) {
    const turn = data.turn;
    const step = data.step;
    if (!isReportedCount(turn) || !isReportedCount(step))
        return null;
    return { turn, step };
}
/** The host checks for a sampled finish even when its buckets are unchanged. */
function reportedSample(event) {
    if (event.type !== 'assistant/message' && event.type !== 'assistant/attempt')
        return;
    if (!isRecord(event.data))
        return;
    const identity = sampleIdentity(event.data);
    if (!identity)
        return;
    const { stream, usage: direct } = event.data;
    const records = Array.isArray(stream) ? stream : [];
    try {
        const usage = event.type === 'assistant/message' && direct !== undefined
            ? direct : lastAssistantStreamChunk(records, 'usage')?.usage;
        if (!isRecord(usage))
            return;
        const closed = event.type === 'assistant/attempt' && lastAssistantStreamChunk(records, 'finish') !== undefined;
        return { identity, usage, closed };
    }
    catch {
        // A malformed archived record is not a reported sample.
        return;
    }
}
/**
 * Feed one durable event into the provenance fold.
 *
 * Replacement semantics mirror the official fold: one last-wins sample per
 * attempt. A sampled attempt with a finish or `llm/retry-started` closes the
 * slot so the retried attempt's
 * sample adds instead of replacing. A replacement rewrites the previous
 * sample's omission counts even when the official numeric buckets are equal
 * (for example, an omitted cache field and an explicit zero both wire as 0):
 * the latest settlement in the attempt decides whether the total is known.
 * Uninteresting or malformed events return the same state reference.
 */
export function foldUsageCacheProvenance(state, event) {
    if (event.type === 'llm/retry-started') {
        if (state.last === null || !isRecord(event.data))
            return state;
        const identity = sampleIdentity(event.data);
        if (identity === null || state.last.turn !== identity.turn || state.last.step !== identity.step) {
            return state;
        }
        return { ...state, last: null };
    }
    const sample = reportedSample(event);
    if (!sample)
        return state;
    const { identity, usage, closed } = sample;
    const flags = {
        turn: identity.turn,
        step: identity.step,
        cacheRead: isReportedCount(usage.cacheReadTokens),
        cacheWrite: isReportedCount(usage.cacheWriteTokens),
    };
    const last = closed ? null : flags;
    const previous = state.last;
    if (previous !== null && previous.turn === identity.turn && previous.step === identity.step) {
        if (previous.cacheRead === flags.cacheRead && previous.cacheWrite === flags.cacheWrite) {
            return closed ? { ...state, last } : state;
        }
        return {
            samples: state.samples,
            missingCacheRead: Math.max(0, state.missingCacheRead - (previous.cacheRead ? 0 : 1) + (flags.cacheRead ? 0 : 1)),
            missingCacheWrite: Math.max(0, state.missingCacheWrite - (previous.cacheWrite ? 0 : 1) + (flags.cacheWrite ? 0 : 1)),
            last,
        };
    }
    return {
        samples: state.samples + 1,
        missingCacheRead: state.missingCacheRead + (flags.cacheRead ? 0 : 1),
        missingCacheWrite: state.missingCacheWrite + (flags.cacheWrite ? 0 : 1),
        last,
    };
}
/** Derive reportability from the fold state (never a numeric total). */
export function usageCacheCoverageOf(state) {
    if (state.samples === 0)
        return EMPTY_USAGE_CACHE_COVERAGE;
    return {
        sampled: true,
        cacheRead: state.missingCacheRead === 0,
        cacheWrite: state.missingCacheWrite === 0,
    };
}
/** Replay one complete event array into a fresh provenance state. */
export function foldUsageCacheProvenanceEvents(events) {
    let state = EMPTY_USAGE_CACHE_PROVENANCE;
    for (const event of events)
        state = foldUsageCacheProvenance(state, event);
    return state;
}
/**
 * Per-session provenance driver for the snapshot lane.
 *
 * `seed` consumes the replay array the entry already holds (once per chat
 * entry / session switch); `applyEvent` consumes the already-subscribed live
 * event tail. Coverage is a constant-time read, never a log scan.
 */
export class UsageCacheProvenanceTracker {
    session = null;
    state = EMPTY_USAGE_CACHE_PROVENANCE;
    /** Next accepted sequence number, or null when the seed carried no seqs. */
    expectedSeq = null;
    /** A seq gap makes the fold unverifiable until the next seed. */
    stale = false;
    /** Replace the fold from a complete replay array (new session / re-entry / resync). */
    seed(session, events) {
        this.session = session;
        // Only complete replay proves field coverage. A paged suffix can omit
        // an earlier unreported bucket even when the latest samples are exact.
        this.stale = events.some((event, index) => event.seq !== undefined && event.seq !== index);
        this.state = this.stale ? EMPTY_USAGE_CACHE_PROVENANCE : foldUsageCacheProvenanceEvents(events);
        this.expectedSeq = events.length && events[0]?.seq === undefined ? null : events.length;
    }
    /** Fold one live event; a different session or an unprovable gap marks unknown. */
    applyEvent(session, event) {
        if (event === null || typeof event !== 'object')
            return; // malformed live frame
        if (session !== this.session) {
            this.session = session;
            this.state = EMPTY_USAGE_CACHE_PROVENANCE;
            this.expectedSeq = null;
            this.stale = true;
            return;
        }
        if (this.stale)
            return;
        const seq = typeof event.seq === 'number' && Number.isFinite(event.seq) ? event.seq : null;
        if (seq !== null && this.expectedSeq !== null) {
            if (seq < this.expectedSeq)
                return; // already folded (duplicate delivery)
            if (seq > this.expectedSeq) {
                this.stale = true;
                return;
            }
        }
        this.state = foldUsageCacheProvenance(this.state, event);
        if (seq !== null)
            this.expectedSeq = seq + 1;
    }
    /** Current coverage; unseeded/gapped/different-session folds are unknown. */
    coverage() {
        if (this.session === null || this.stale)
            return EMPTY_USAGE_CACHE_COVERAGE;
        return usageCacheCoverageOf(this.state);
    }
}
//# sourceMappingURL=usage-provenance.js.map