/**
 * dsh-build — the single-owner session catalog for `/resume` and the startup
 * session claim.
 *
 * One catalog owns every read the picker and the startup claim make of the
 * Session Log corpus:
 *
 * - the physical corpus snapshot (`openSnapshot`), so startup AND `/resume`
 *   share the exact same `ResumeCorpusCache` snapshot and `ResumeLogIndexView`;
 * - the unified read identity proof. A row the physical table proves
 *   (`logIndex.keyFor`) is verified with O(1) `fs.stat` on the enumerated
 *   generation, its enumerated session directory and its provable
 *   direct-child closure — never the host's full-corpus `stat(id)`, and never
 *   sensitive to the volatile whole-corpus digest an unrelated v4 append moves.
 *   A generation published mid-read bumps the session directory revision and
 *   leaves the read unbound, so newer bytes are never cached under the older
 *   key. An unprovable row (damaged duplicate, non-JSONL, incomplete scan)
 *   keeps the conservative host `stat(id)` verification exactly as before;
 * - the process-level summary/unreadable maps, merged from the disposable v3
 *   cache files so a partial pass NEVER wipes untouched entries of projects
 *   it did not visit, with safe incremental `flush()` and one-shot legacy v1/v2
 *   cleanup beside the v3 files.
 */
import type { PersistedSessionRecord } from '../session-picker.js';
import { type PhysicalReadProof, type ResumeSummary } from './resume-summary.js';
/** The persistence surface the catalog reads (host JSONL backend satisfies it). */
export interface CatalogPersistenceLike {
    list?(): Promise<readonly PersistedSessionRecord[]>;
    stat?(id: string): Promise<PersistedSessionRecord | undefined>;
    config?: {
        root?: string;
        compression?: string;
    };
}
/** The physical identity table the catalog proves rows against. */
export interface CatalogLogIndexLike {
    keyFor(record: PersistedSessionRecord): string | undefined;
    childClosureOf(id: string): ReadonlyArray<{
        path: string;
        revision: string;
    }> | undefined;
    /**
     * The enumerated session directory of one generation path with its physical
     * revision. A proved row's read proof re-stats it, so a newer generation
     * published mid-read (which bumps the directory revision) leaves the read
     * unbound instead of poisoning the enumerated key.
     */
    sessionDirFor?(path: string): {
        path: string;
        revision: string;
    } | undefined;
}
/**
 * ONE physical corpus view: the index, the persistence it was listed from and
 * the records it enumerated. Immutable — a read and its keys are always taken
 * from the SAME snapshot, so an overlapping startup + `/resume` open can never
 * pair one scan's key with another scan's closure.
 */
export interface CatalogSnapshot {
    readonly logIndex: CatalogLogIndexLike | undefined;
    readonly persistence: CatalogPersistenceLike | undefined;
    readonly records: readonly PersistedSessionRecord[] | undefined;
}
export interface SessionCatalogOptions {
    /**
     * The disposable v3 summary cache file. Defaults to the shared
     * `dsh-build` cache; tests MUST pass an isolated temp path so they never
     * touch the real `resume-summary-v3.json`.
     */
    cacheFile?: string;
    /** Adopt a physical index view (the corpus snapshot provides it). */
    logIndex?: CatalogLogIndexLike;
    /** Host persistence for the unprovable-row fallback (tests inject it). */
    persistence?: CatalogPersistenceLike;
}
export declare class SessionCatalog {
    private readonly file;
    private readonly unreadableFile;
    private readonly legacyCleaned;
    /** The snapshot the latest {@link openSnapshot} produced (tests may rely on the constructor's). */
    private current;
    private loaded;
    private readonly summaries;
    private readonly unreadable;
    private dirty;
    /**
     * Monotonic mutation counter: every map change advances it, so a flush can
     * tell whether a concurrent read published something WHILE its async write
     * was in flight. Only a flush whose write succeeded and whose epoch did not
     * advance may mark the catalog clean.
     */
    private mutationEpoch;
    constructor(options?: SessionCatalogOptions);
    /**
     * Open the ONE physical corpus snapshot this process shares. Startup and
     * `/resume` call the same `ResumeCorpusCache.open`, so both see the exact
     * same records and index. When the backend exposes no listable root (or the
     * listing fails), fall back cleanly to a direct `persistence.list()` with
     * no local proof — every row then defers to the host verdict.
     *
     * The returned snapshot is immutable and becomes this catalog's current
     * view; {@link read} and {@link keyOf} accept it explicitly so overlapping
     * opens never mix two scans.
     */
    openSnapshot(persistence: CatalogPersistenceLike | undefined): Promise<CatalogSnapshot>;
    /** The cache key this catalog publishes for one enumerated row. */
    keyOf(record: PersistedSessionRecord, snapshot?: CatalogSnapshot): string | undefined;
    /**
     * Read one row through the cache. A locally proved row is verified with O(1)
     * physical stats around the cold read and published under its non-volatile
     * key immediately; an unprovable row keeps the host's own
     * `stat(id)` pre+post verification and is never blindly reused. The
     * snapshot is the SAME open the row was enumerated from (default: the latest).
     */
    read(id: string, record: PersistedSessionRecord, compute: (proof: PhysicalReadProof | undefined) => Promise<ResumeSummary & {
        revision?: string;
    }>, snapshot?: CatalogSnapshot): Promise<ResumeSummary>;
    private readProven;
    private readUnproven;
    private publish;
    /** A write open can repair interrupted turns and migrate old generations.
     * Check the exact candidate again before requesting that lease. */
    stillCurrent(id: string, record: PersistedSessionRecord, snapshot: CatalogSnapshot): Promise<boolean>;
    private proofFor;
    private markDirty;
    private rememberUnreadable;
    private ensureLoaded;
    /** Merge the on-disk state once; never drops entries already in memory. */
    private loadDisk;
    /**
     * Persist the full in-memory maps atomically.
     *
     * A partial flush (startup claim, Frame 1 foreground rows, an abort after
     * some rows were computed) merges newly computed entries onto the whole
     * existing map — entries of projects not visited in this pass are NEVER
     * dropped. Only a complete full-corpus pass may pass `pruneToKeys`: then
     * stale keys no live row names are pruned before the write. A no-op when
     * nothing new was computed and nothing was pruned.
     */
    flush(options?: {
        pruneToKeys?: ReadonlySet<string>;
    }): Promise<void>;
    private cleanupLegacy;
}
/** Attach (or reuse) the catalog of one runtime state. */
export declare function catalogOf(state: {
    sessionCatalog?: SessionCatalog;
}): SessionCatalog;
