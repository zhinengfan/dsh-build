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
/** One usage sample that the cumulative `tokenUsage` totals replace or add. */
interface CountedUsageSample {
    readonly turn: number;
    readonly step: number;
    readonly cacheRead: boolean;
    readonly cacheWrite: boolean;
}
/**
 * Provenance fold state: counted-sample totals only, never numeric token
 * totals. `missing*` counts the currently counted samples that omitted the
 * optional field, so coverage is O(1) rather than an array scan.
 */
export interface UsageCacheProvenanceState {
    /** Number of usage samples included by the cumulative tokenUsage totals. */
    readonly samples: number;
    /** Counted samples that omitted `cacheReadTokens`. */
    readonly missingCacheRead: number;
    /** Counted samples that omitted `cacheWriteTokens`. */
    readonly missingCacheWrite: number;
    /** The sample the official fold may still replace, for same-attempt updates. */
    readonly last: CountedUsageSample | null;
}
/** Whether each cumulative cache total can be reported without inventing zeros. */
export interface UsageCacheCoverage {
    /** At least one usage sample was counted by the projection. */
    readonly sampled: boolean;
    /** Every counted sample reported `cacheReadTokens`; the total is reliable. */
    readonly cacheRead: boolean;
    /** Every counted sample reported `cacheWriteTokens`; the total is reliable. */
    readonly cacheWrite: boolean;
}
/** The fold's initial state: no sample counted, no replaceable slot. */
export declare const EMPTY_USAGE_CACHE_PROVENANCE: UsageCacheProvenanceState;
/** Coverage of the empty fold (nothing sampled → no cache figure is reliable). */
export declare const EMPTY_USAGE_CACHE_COVERAGE: UsageCacheCoverage;
/** The minimal durable event face this fold needs (Session Log events satisfy it). */
export interface UsageProvenanceEventLike {
    readonly type: string;
    readonly seq?: number;
    readonly data?: unknown;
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
export declare function foldUsageCacheProvenance(state: UsageCacheProvenanceState, event: UsageProvenanceEventLike): UsageCacheProvenanceState;
/** Derive reportability from the fold state (never a numeric total). */
export declare function usageCacheCoverageOf(state: UsageCacheProvenanceState): UsageCacheCoverage;
/** Replay one complete event array into a fresh provenance state. */
export declare function foldUsageCacheProvenanceEvents(events: readonly UsageProvenanceEventLike[]): UsageCacheProvenanceState;
/**
 * Per-session provenance driver for the snapshot lane.
 *
 * `seed` consumes the replay array the entry already holds (once per chat
 * entry / session switch); `applyEvent` consumes the already-subscribed live
 * event tail. Coverage is a constant-time read, never a log scan.
 */
export declare class UsageCacheProvenanceTracker {
    private session;
    private state;
    /** Next accepted sequence number, or null when the seed carried no seqs. */
    private expectedSeq;
    /** A seq gap makes the fold unverifiable until the next seed. */
    private stale;
    /** Replace the fold from a complete replay array (new session / re-entry / resync). */
    seed(session: unknown, events: readonly UsageProvenanceEventLike[]): void;
    /** Fold one live event; a different session or an unprovable gap marks unknown. */
    applyEvent(session: unknown, event: UsageProvenanceEventLike): void;
    /** Current coverage; unseeded/gapped/different-session folds are unknown. */
    coverage(): UsageCacheCoverage;
}
export {};
