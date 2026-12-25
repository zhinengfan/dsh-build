/**
 * dsh-build — physical Session Log index for `/resume`.
 *
 * The panel verifies every cached summary against the host before trusting it:
 * a blind reuse would show rows the host can no longer open (the
 * damaged-duplicate contract, `tests/resume-summary.test.ts`). The host's own
 * verifier is `sessionPersistence.stat(id)`, but it resolves ONE id by walking
 * EVERY project directory (`findLog` → `listProjectDirs` + one `readdir` + one
 * `stat` per candidate). This index runs the SAME corpus scan once (root
 * `readdir`, one `readdir` per project, one per session directory, one `stat`
 * per generation file) and answers the host's identity questions in O(1):
 *
 * - `keyFor(id, record)` — the non-volatile cache key for one current row, or
 *   `undefined` when the physical table cannot prove the id's authority.
 *
 * Host rules replicated verbatim (see `dsh-session-persistence-jsonl`):
 * canonical generation names are `session.jsonl` (v0) and `session.vN.jsonl`
 * (N ≥ 1, no leading zeros) plus the configured compression suffix; the
 * selected generation is the highest version; a legacy flat-file artifact or
 * the other encoding anywhere makes the corpus unprovable (the host throws);
 * two project directories holding the same id is a duplicate (the host throws).
 * A case-insensitive filesystem alias (`abc` vs `ABC`) is treated the same way:
 * the host resolves either spelling to both directories, so the ids are never
 * proved from filenames alone.
 *
 * Any observed change makes the caller re-enumerate. The scan checks each
 * directory revision before AND after its `readdir`: an unstable directory,
 * or an unreadable project, disables the cross-project uniqueness proof and
 * leaves the whole index incomplete. Nothing here writes: a stale index only
 * costs a cache miss.
 */
import type { Dirent } from 'node:fs';
/** The current Session format version (the generation newer logs append to). */
export declare const CURRENT_SESSION_FORMAT_VERSION = 4;
export type JsonlCompression = 'zstd' | 'none';
/**
 * The physical table's path inventory. Every known path is re-stated on a
 * repeat open: a file rewrite, a new/removed generation, a new/removed session
 * directory or a new project directory all change one of these revisions
 * (APFS updates a directory's mtime on entry creation/removal), so a matching
 * inventory is the host's own identity proof that the corpus did not move.
 */
export interface PhysicalPathTable {
    readonly rootRevision: string;
    readonly projects: ReadonlyArray<readonly [string, string]>;
    readonly sessionDirs: ReadonlyArray<readonly [string, string]>;
    readonly files: ReadonlyArray<readonly [string, string]>;
}
/** Why the id's authority cannot be proven from the physical table alone. */
export type UnprovableReason =
/** Two project directories carry the same id (host: duplicate), or a
 * case-insensitive alias makes the host resolve one id to both. */
'duplicate'
/** The other configured physical encoding appears for this id. */
 | 'encoding'
/** A retired flat-file artifact exists in a project directory. */
 | 'legacy-layout'
/** The session directory or its generation cannot be read. */
 | 'unreadable'
/** The id has no canonical generation at all. */
 | 'absent';
/** The identity verdict for one row. */
export type ResumeLogVerdict = {
    readonly kind: 'current';
    /** Host revision of the selected generation. */
    readonly revision: string;
    readonly path: string;
} | {
    readonly kind: 'historical';
    /** Host `fileRevision` of the selected generation. */
    readonly revision: string;
    readonly path: string;
} | {
    readonly kind: 'unprovable';
    readonly reason: UnprovableReason;
};
/** The host's `fileRevision` (every stat-derived comparison uses this token). */
export declare function fileRevision(identity: {
    dev: bigint;
    ino: bigint;
    size: bigint;
    mtimeNs: bigint;
    ctimeNs: bigint;
}): string;
/**
 * The physical half of an enumerated revision.
 *
 * A current row carries the bare `fileRevision`; a historical row's host
 * revision appends its whole-corpus digest (`fileRevision:corpusDigest`). Only
 * the physical part names the generation file this row's own migration reads.
 *
 * @param revision - a host enumeration revision.
 * @returns the physical `fileRevision`, or `undefined` when the token is not one.
 */
export declare function physicalRevisionOf(revision: string): string | undefined;
/** Inverse of the host's `encodeSegment` (injective over JS strings). */
export declare function decodeSegment(segment: string): string | undefined;
/**
 * Parse one canonical generation filename for the selected encoding.
 * @param name - one entry from a session directory.
 * @param compression - the backend's configured encoding.
 * @returns its format version, or `undefined` when the name is not canonical.
 */
export declare function parseGenerationName(name: string, compression: JsonlCompression): number | undefined;
/** The scan result: every verdict plus the physical inventory it observed. */
export interface ResumeLogIndexData {
    /** Per-id verdict; absent ids are reported as `absent` by `verdictOf`. */
    readonly verdicts: ReadonlyMap<string, ResumeLogVerdict>;
    /**
     * SHA-256 over the sorted `[path, revision]` of every historical (v0–v3)
     * generation file, selected or superseded. Recomputed from the same scan that
     * re-enumerated, so a sibling historical rewrite moves it, while an unrelated
     * v4 append (or a v3 child upgraded in place by a new v4 generation) cannot.
     */
    readonly historicalDigest: string;
    /** Wall time this scan took (diagnostics only). */
    readonly scanMs: number;
    /** The physical path inventory this scan observed (repeat-open fast path). */
    readonly paths: PhysicalPathTable;
    /**
     * False when a directory moved, a project or session directory could not be
     * read, or a selected generation failed to stat (every membership or
     * revision unknown makes the round incomplete).
     */
    readonly complete: boolean;
}
/** The metadata reads one scan needs; injectable for simulated-store tests. */
export interface ScanFs {
    readdir(path: string, options: {
        withFileTypes: true;
    }): Promise<Dirent[]>;
    stat(path: string, options: {
        bigint: true;
    }): Promise<{
        dev: bigint;
        ino: bigint;
        size: bigint;
        mtimeNs: bigint;
        ctimeNs: bigint;
    }>;
}
/**
 * Scan one Session Log root into the O(1) identity table.
 * @param root - the JSONL backend's configured root.
 * @param compression - the backend's configured physical encoding.
 * @param fs - metadata source (real filesystem by default).
 * @returns the index; per-directory failures are recorded, never thrown.
 */
export declare function scanResumeLogIndex(root: string, compression?: JsonlCompression, fs?: ScanFs): Promise<ResumeLogIndexData>;
/**
 * Re-stat the inventory of one previous scan.
 *
 * A matching table is the host's own identity proof that no physical
 * generation was added, removed or rewritten in between: APFS bumps a
 * directory's mtime for entry creation and removal, and a file rewrite changes
 * the inode/size/mtime/ctime tuple.
 *
 * @returns `'unchanged'` when every known path still names the same identity;
 *   `'rescan'` for anything else, because membership or content may have moved.
 */
export type PhysicalPathValidation = 'unchanged' | 'rescan';
export declare function validatePhysicalPaths(previous: PhysicalPathTable, root: string, fs?: ScanFs): Promise<PhysicalPathValidation>;
/**
 * The minimum shape of one enumerated host record the corpus snapshot checks.
 * The real `PersistedSessionRecord` satisfies it structurally.
 */
export interface ResumeListingRecord {
    header?: {
        id?: string;
        /** Host lineage classification; `subagent` marks a direct child session. */
        origin?: string;
        /** The session this subagent was spawned from. */
        parentSession?: string;
    };
    location?: {
        kind?: string;
        path?: string;
    };
    revision?: string;
}
/** One validated corpus snapshot: the physical index + the host listing it produced. */
export interface ResumeCorpusSnapshot<Record extends ResumeListingRecord> {
    readonly root: string;
    readonly compression: JsonlCompression;
    readonly data: ResumeLogIndexData;
    readonly records: readonly Record[];
}
/**
 * Process-level corpus snapshot for `/resume`.
 *
 * `persistence.list()` is a pure function of the physical corpus (it reads each
 * generation's header and stats it). A repeat open re-validates the SAME
 * physical inventory the listing was produced from and reuses the records when
 * nothing moved — the host's own identity proof, so a reused row is exactly the
 * row `list()` would return. Any moved path re-enumerates and re-lists, so a
 * repaired bad header reappears and a rewritten generation is re-read.
 *
 * The snapshot is never authoritative on its own: an incomplete scan (an
 * unreadable or unstable project or session directory, or a selected
 * generation that failed to stat) is not stored at all — the next open
 * re-enumerates and the fast path returns once the corpus proves stable.
 */
export declare class ResumeCorpusCache {
    private static snapshot;
    /** Test/diagnostics: forget the process-level snapshot. */
    static reset(): void;
    /**
     * The physical identity of one session as the last verified snapshot proved
     * it, with NO I/O. Used by writers of disposable per-session caches (the
     * Fullscreen viewport checkpoint) that must bind to the exact file bytes.
     *
     * Both a current and a historical (v0–v3) generation are provable: the key
     * names the exact physical artifact, so a migrated copy or a rewritten log
     * is a different key and therefore a miss. A historical key keeps the host's
     * composite `fileRevision:corpusDigest` revision — the digest is the host's
     * all-artifact fingerprint, so any sibling rewrite (including an upgraded v4
     * child subagent) invalidates it.
     *
     * @returns `[id, path, revision]`, or `undefined` when this process never
     *   proved the row (no `/resume` open yet) or the table cannot prove it.
     */
    static provenKeyFor(sessionId: string): string | undefined;
    /**
     * Open the corpus for one panel frame.
     *
     * @param root - the JSONL backend's configured root.
     * @param compression - its configured encoding.
     * @param list - the authoritative host listing (called only on a miss).
     */
    static open<Record extends ResumeListingRecord>(root: string, compression: JsonlCompression, list: () => Promise<readonly Record[]>): Promise<{
        index: ResumeLogIndexView;
        records: readonly Record[];
        /** True when the host `list()` was skipped this frame (diagnostics). */
        reused: boolean;
    }>;
}
/**
 * A reusable view over the physical corpus for one panel open.
 *
 * Every question the summary cache asks is answered from the ONE scan.
 */
export declare class ResumeLogIndexView {
    private data;
    readonly root: string;
    readonly compression: JsonlCompression;
    /** Direct-child closure per historical parent, or `undefined` until records attach. */
    private childClosureByParent;
    private constructor();
    static open(root: string, compression?: JsonlCompression, fs?: ScanFs): Promise<ResumeLogIndexView>;
    /** Adopt an already-proven scan result (the corpus cache's fast path). */
    static adopt(data: ResumeLogIndexData, root: string, compression: JsonlCompression): ResumeLogIndexView;
    /**
     * Bind the host listing this scan produced. A historical row's migration reads
     * exactly these records' direct children (host `listArtifacts` filters
     * `origin === 'subagent' && parentSession === id`), so this is the dependency
     * closure a local key may name. Without it a historical row has no provable
     * closure and stays on the host's own `stat(id)`.
     */
    attachRecords(records: readonly ResumeListingRecord[]): this;
    /** Diagnostics: the time this frame's index work took (scan or validation). */
    get scanMs(): number;
    /** The physical table this view proved (the corpus cache's identity proof). */
    get paths(): PhysicalPathTable;
    /** This view's raw scan result (the corpus cache stores it verbatim). */
    snapshot(): ResumeLogIndexData;
    /** The identity verdict for one id. */
    verdictOf(id: string): ResumeLogVerdict;
    /**
     * The non-volatile cache key for one enumerated row.
     *
     * A current (v4) row keys on its own host revision: an append changes it.
     *
     * A historical (v0–v3) row keys on its provable migration dependency closure:
     * its own physical generation revision, the digest of every historical
     * generation file (a sibling rewrite moves it), and each direct child
     * subagent's current physical generation revision. The host migration reads
     * exactly its own source plus those children, so an unrelated v4 session
     * created or appended changes none of these tokens and keeps every historical
     * key stable. The whole-corpus digest the host appends to a historical
     * `revision` is deliberately NOT used: it moves on every v4 append and was
     * unnecessarily invalidating the cache.
     *
     * A row defers to the host (`undefined`) when the scan cannot prove it, when
     * the enumeration row's own physical revision is not the scanned one, when
     * the host listing was never attached (no provable child closure), or when a
     * direct child is itself unprovable.
     *
     * @param record - the enumerated row (membership + record revision).
     * @returns the key, or `undefined` when the row must be read and verified
     *   through the host instead of reused.
     */
    keyFor(record: ResumeListingRecord): string | undefined;
    /** The provable direct-child closure of one historical parent, if any. */
    private historicalChildClosure;
    /**
     * The provable direct-child closure of one parent as physical proof entries
     * (path + expected `fileRevision`). `undefined` when the host listing was
     * never attached or a child is itself unprovable — a locally proved
     * historical row always has a defined closure (possibly empty); a current
     * (v4) row reads no children, so a caller may treat `undefined` there as
     * an empty closure.
     */
    childClosureOf(id: string): ReadonlyArray<{
        path: string;
        revision: string;
    }> | undefined;
    /**
     * The enumerated session directory of one generation path, with the physical
     * revision this scan observed. A new or removed generation entry bumps the
     * directory revision, so a read proof that re-stats it cannot be stamped
     * over a generation published mid-read. `undefined` when the directory was
     * never enumerated (an incomplete scan publishes nothing, so a proved row
     * always resolves here).
     */
    sessionDirFor(path: string): {
        path: string;
        revision: string;
    } | undefined;
    private sessionDirByPath;
}
