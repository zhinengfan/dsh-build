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
import { createHash } from 'node:crypto';
import { readdir, stat } from 'node:fs/promises';
import { dirname, join } from 'node:path';
/** The current Session format version (the generation newer logs append to). */
export const CURRENT_SESSION_FORMAT_VERSION = 4;
/**
 * Directory/stat reads in flight. The host's own listing limiter defaults to 3,
 * but this scan is pure metadata (`readdir` + `stat`) on one short-lived frame,
 * so a larger window keeps the scan off the frame path.
 */
const SCAN_CONCURRENCY = 32;
/** The host's `fileRevision` (every stat-derived comparison uses this token). */
export function fileRevision(identity) {
    return [identity.dev, identity.ino, identity.size, identity.mtimeNs, identity.ctimeNs].join(':');
}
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
export function physicalRevisionOf(revision) {
    const parts = revision.split(':');
    if (parts.length === 5)
        return revision;
    if (parts.length === 6)
        return parts.slice(0, 5).join(':');
    return undefined;
}
/** Inverse of the host's `encodeSegment` (injective over JS strings). */
export function decodeSegment(segment) {
    let out = '';
    for (let index = 0; index < segment.length; index += 1) {
        const ch = segment[index];
        if (ch !== '~') {
            out += ch;
            continue;
        }
        const hex = segment.slice(index + 1, index + 5);
        if (!/^[0-9A-F]{4}$/.test(hex))
            return undefined;
        out += String.fromCharCode(Number.parseInt(hex, 16));
        index += 4;
    }
    return out.length === 0 ? undefined : out;
}
/**
 * Parse one canonical generation filename for the selected encoding.
 * @param name - one entry from a session directory.
 * @param compression - the backend's configured encoding.
 * @returns its format version, or `undefined` when the name is not canonical.
 */
export function parseGenerationName(name, compression) {
    const suffix = compression === 'zstd' ? '.jsonl.zstd' : '.jsonl';
    if (!name.endsWith(suffix))
        return undefined;
    const base = name.slice(0, name.length - (compression === 'zstd' ? '.zstd'.length : 0));
    if (!base.endsWith('.jsonl'))
        return undefined;
    if (base === 'session.jsonl')
        return 0;
    const match = /^session\.v([1-9][0-9]*)\.jsonl$/.exec(base);
    if (match === null)
        return undefined;
    const version = Number(match[1]);
    return Number.isSafeInteger(version) ? version : undefined;
}
const defaultScanFs = {
    readdir: (path, options) => readdir(path, options),
    stat: (path, options) => stat(path, options),
};
/**
 * Run `task` over `items` with at most `concurrency` in flight, preserving input
 * order. The host bounds its own listing reads the same way.
 */
async function mapLimited(items, concurrency, task) {
    const out = new Array(items.length);
    let next = 0;
    const worker = async () => {
        for (;;) {
            const index = next;
            next += 1;
            if (index >= items.length)
                return;
            out[index] = await task(items[index]);
        }
    };
    await Promise.all(Array.from({ length: Math.min(concurrency, items.length) }, worker));
    return out;
}
/**
 * Scan one Session Log root into the O(1) identity table.
 * @param root - the JSONL backend's configured root.
 * @param compression - the backend's configured physical encoding.
 * @param fs - metadata source (real filesystem by default).
 * @returns the index; per-directory failures are recorded, never thrown.
 */
export async function scanResumeLogIndex(root, compression = 'zstd', fs = defaultScanFs) {
    const started = performance.now();
    const selected = new Map();
    const damaged = new Map();
    const paths = { rootRevision: '', projects: [], sessionDirs: [], files: [] };
    let incomplete = false;
    const revisionOf = async (path) => {
        try {
            return fileRevision(await fs.stat(path, { bigint: true }));
        }
        catch {
            return undefined;
        }
    };
    const unreadable = () => ({
        verdicts: new Map(), historicalDigest: '',
        scanMs: performance.now() - started, paths, complete: false,
    });
    // The root must stay put across its own listing: a project created between
    // the `readdir` and the revision probe would otherwise pair an old project
    // set with a new revision.
    const rootBefore = await revisionOf(root);
    let entries;
    try {
        entries = await fs.readdir(root, { withFileTypes: true });
    }
    catch {
        return unreadable();
    }
    const rootAfter = await revisionOf(root);
    if (rootBefore === undefined || rootAfter === undefined || rootBefore !== rootAfter) {
        return unreadable();
    }
    paths.rootRevision = rootAfter;
    const projects = entries.filter((entry) => entry.isDirectory()).map((entry) => join(root, entry.name));
    const perProject = await mapLimited(projects, SCAN_CONCURRENCY, async (project) => {
        const out = [];
        const observed = { projects: [], sessionDirs: [], files: [] };
        const historicalFiles = [];
        const projectBefore = await revisionOf(project);
        if (projectBefore === undefined)
            return { rows: out, observed, historicalFiles, incomplete: true };
        let entriesInProject;
        try {
            entriesInProject = await fs.readdir(project, { withFileTypes: true });
        }
        catch {
            return { rows: out, observed, historicalFiles, incomplete: true };
        }
        const projectAfter = await revisionOf(project);
        if (projectAfter === undefined || projectAfter !== projectBefore) {
            return { rows: out, observed, historicalFiles, incomplete: true };
        }
        observed.projects.push([project, projectAfter]);
        const reasonsById = new Map();
        // The host refuses a retired flat-file artifact in any project directory.
        const sessionDirs = [];
        for (const entry of entriesInProject) {
            if (entry.isDirectory()) {
                sessionDirs.push(join(project, entry.name));
                continue;
            }
            if (entry.name.endsWith('.jsonl') || entry.name.endsWith('.jsonl.zstd')) {
                const id = decodeSegment(entry.name.replace(/\.jsonl(\.zstd)?$/, ''));
                if (id !== undefined)
                    reasonsById.set(id, 'legacy-layout');
            }
        }
        const scanned = await mapLimited(sessionDirs, SCAN_CONCURRENCY, async (dir) => {
            const id = decodeSegment(dir.slice(dir.lastIndexOf('/') + 1));
            if (id === undefined)
                return undefined;
            const dirBefore = await revisionOf(dir);
            if (dirBefore !== undefined)
                observed.sessionDirs.push([dir, dirBefore]);
            let names;
            try {
                names = (await fs.readdir(dir, { withFileTypes: true })).map((entry) => entry.name);
            }
            catch {
                // an unreadable session directory is a membership unknown — the
                // round is incomplete so no complete snapshot may be published.
                return { id, reasons: ['unreadable'], incomplete: true };
            }
            const dirAfter = await revisionOf(dir);
            if (dirAfter === undefined || dirAfter !== dirBefore) {
                // The directory moved under the listing: membership is unknown.
                return { id, reasons: ['unreadable'], incomplete: true };
            }
            let best;
            const reasons = [];
            for (const name of names) {
                const version = parseGenerationName(name, compression);
                if (version !== undefined) {
                    if (best === undefined || version > best.version)
                        best = { path: join(dir, name), version };
                    continue;
                }
                // The other encoding anywhere is a backend-level refusal.
                if (parseGenerationName(name, compression === 'zstd' ? 'none' : 'zstd') !== undefined) {
                    reasons.push('encoding');
                }
            }
            if (best === undefined)
                return reasons.length > 0 ? { id, reasons } : undefined;
            // Every historical generation file, selected or superseded, enters the
            // historical digest. A v3 child upgraded to v4 keeps its v3 bytes, so the
            // digest does not move; only the parent's child-closure key does.
            const historical = [];
            let revision;
            for (const name of names) {
                const version = parseGenerationName(name, compression);
                if (version === undefined || version >= CURRENT_SESSION_FORMAT_VERSION)
                    continue;
                const path = join(dir, name);
                let observedRevision;
                try {
                    observedRevision = fileRevision(await fs.stat(path, { bigint: true }));
                }
                catch {
                    // the SELECTED generation failed to stat — its revision is
                    // unknown, so the round is incomplete (a superseded file may simply
                    // have been removed; the historical digest already records that).
                    if (path === best.path)
                        return { id, reasons: ['unreadable'], incomplete: true };
                    observedRevision = 'missing';
                }
                historical.push([path, observedRevision]);
                if (path === best.path)
                    revision = observedRevision;
            }
            if (revision === undefined) {
                // The selected generation is current (v4): its own revision is the key.
                try {
                    revision = fileRevision(await fs.stat(best.path, { bigint: true }));
                }
                catch {
                    // the selected current generation failed to stat — the revision
                    // proof is unknown, so the round is incomplete.
                    return { id, reasons: ['unreadable'], incomplete: true };
                }
            }
            // Every statable historical file joins the fast-path inventory too, so a
            // rewrite of a superseded v3 (not only the selected generation) forces a
            // rescan and therefore a new digest on the next open.
            for (const [path, observedRevision] of historical) {
                if (observedRevision !== 'missing')
                    observed.files.push([path, observedRevision]);
            }
            if (best.version >= CURRENT_SESSION_FORMAT_VERSION)
                observed.files.push([best.path, revision]);
            return { id, best, revision, reasons, historical };
        });
        let scanIncomplete = false;
        for (const scannedDir of scanned) {
            if (scannedDir === undefined)
                continue;
            for (const reason of scannedDir.reasons) {
                if (!reasonsById.has(scannedDir.id))
                    reasonsById.set(scannedDir.id, reason);
            }
            // propagate every membership/revision unknown to the round.
            if (scannedDir.incomplete === true)
                scanIncomplete = true;
            if (scannedDir.historical !== undefined)
                historicalFiles.push(...scannedDir.historical);
            if (scannedDir.best !== undefined && scannedDir.revision !== undefined) {
                out.push({ id: scannedDir.id, best: scannedDir.best, revision: scannedDir.revision, reasons: [] });
            }
        }
        for (const [id, reason] of reasonsById)
            out.push({ id, reasons: [reason] });
        return { rows: out, observed, historicalFiles, incomplete: scanIncomplete };
    });
    const historicalGenerations = [];
    for (const { rows, observed, historicalFiles, incomplete: projectIncomplete } of perProject) {
        if (projectIncomplete)
            incomplete = true;
        paths.projects.push(...observed.projects);
        paths.sessionDirs.push(...observed.sessionDirs);
        paths.files.push(...observed.files);
        historicalGenerations.push(...historicalFiles);
        for (const row of rows) {
            for (const reason of row.reasons) {
                if (!damaged.has(row.id))
                    damaged.set(row.id, reason);
            }
            if (row.best === undefined || row.revision === undefined)
                continue;
            const list = selected.get(row.id);
            if (list === undefined)
                selected.set(row.id, [{ ...row.best, revision: row.revision }]);
            else
                list.push({ ...row.best, revision: row.revision });
        }
    }
    // The historical subset digest is bound into every historical cache key. A
    // sibling historical rewrite changes one revision (and therefore this digest)
    // on the very scan that observed it; a v4-only change leaves it byte-identical.
    historicalGenerations.sort((left, right) => (left[0] < right[0] ? -1 : left[0] > right[0] ? 1 : 0));
    const historicalDigest = createHash('sha256')
        .update(JSON.stringify(historicalGenerations))
        .digest('hex');
    // A case-insensitive volume resolves two spellings to one project entry, so
    // the host's per-id lookup can see a duplicate the scan's exact-id grouping
    // would not. Treat every case-fold collision conservatively.
    //
    // alias candidates include ids the scan OBSERVED but could not prove
    // (damaged/unreadable). When one project's alias session directory is
    // unreadable, the readable same-name sibling must not keep a reusable key.
    const folded = new Map();
    const aliasCandidates = new Set(selected.keys());
    for (const id of damaged.keys())
        aliasCandidates.add(id);
    for (const id of aliasCandidates) {
        const key = id.toLowerCase();
        const set = folded.get(key);
        if (set === undefined)
            folded.set(key, new Set([id]));
        else
            set.add(id);
    }
    for (const ids of folded.values()) {
        if (ids.size < 2)
            continue;
        for (const id of ids)
            damaged.set(id, 'duplicate');
    }
    const verdicts = new Map();
    for (const [id, list] of selected) {
        if (list.length > 1) {
            damaged.set(id, 'duplicate');
            continue;
        }
        const generation = list[0];
        const reason = damaged.get(id);
        if (reason !== undefined) {
            verdicts.set(id, { kind: 'unprovable', reason });
            continue;
        }
        if (incomplete) {
            verdicts.set(id, { kind: 'unprovable', reason: 'unreadable' });
            continue;
        }
        verdicts.set(id, generation.version < CURRENT_SESSION_FORMAT_VERSION
            ? { kind: 'historical', revision: generation.revision, path: generation.path }
            : { kind: 'current', revision: generation.revision, path: generation.path });
    }
    for (const [id, reason] of damaged) {
        if (!verdicts.has(id))
            verdicts.set(id, { kind: 'unprovable', reason });
    }
    return { verdicts, historicalDigest, scanMs: performance.now() - started, paths, complete: !incomplete };
}
export async function validatePhysicalPaths(previous, root, fs = defaultScanFs) {
    const revision = async (path) => {
        try {
            return fileRevision(await fs.stat(path, { bigint: true }));
        }
        catch {
            return undefined;
        }
    };
    // All three groups run concurrently: they are independent metadata reads and
    // the panel's frame budget is the sum, not the sequence.
    const [rootRevision, projects, sessionDirs, files] = await Promise.all([
        revision(root),
        mapLimited(previous.projects, SCAN_CONCURRENCY, async ([path, expected]) => ({
            ok: (await revision(path)) === expected,
        })),
        mapLimited(previous.sessionDirs, SCAN_CONCURRENCY, async ([path, expected]) => ({
            ok: (await revision(path)) === expected,
        })),
        mapLimited(previous.files, SCAN_CONCURRENCY, async ([path, expected]) => ({
            ok: (await revision(path)) === expected,
        })),
    ]);
    if (rootRevision !== previous.rootRevision)
        return 'rescan';
    if (projects.some((entry) => !entry.ok))
        return 'rescan';
    if (sessionDirs.some((entry) => !entry.ok))
        return 'rescan';
    if (files.some((entry) => !entry.ok))
        return 'rescan';
    return 'unchanged';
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
export class ResumeCorpusCache {
    static snapshot;
    /** Test/diagnostics: forget the process-level snapshot. */
    static reset() {
        ResumeCorpusCache.snapshot = undefined;
    }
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
    static provenKeyFor(sessionId) {
        const snapshot = ResumeCorpusCache.snapshot;
        if (snapshot === undefined)
            return undefined;
        const verdict = snapshot.data.verdicts.get(sessionId);
        if (verdict === undefined)
            return undefined;
        if (verdict.kind !== 'current' && verdict.kind !== 'historical')
            return undefined;
        const record = snapshot.records.find((row) => row.header?.id === sessionId);
        // The listing must have named the SAME generation the scan selected.
        if (record === undefined || record.location?.path !== verdict.path)
            return undefined;
        const revision = record.revision;
        if (typeof revision !== 'string' || revision.length === 0)
            return undefined;
        const proven = verdict.kind === 'current'
            ? revision === verdict.revision
            // `historical`: the host appends its corpus digest to the stat revision.
            : revision.startsWith(`${verdict.revision}:`);
        if (!proven)
            return undefined;
        return JSON.stringify([sessionId, verdict.path, revision]);
    }
    /**
     * Open the corpus for one panel frame.
     *
     * @param root - the JSONL backend's configured root.
     * @param compression - its configured encoding.
     * @param list - the authoritative host listing (called only on a miss).
     */
    static async open(root, compression, list) {
        const started = performance.now();
        const snapshot = ResumeCorpusCache.snapshot;
        if (snapshot !== undefined && snapshot.root === root && snapshot.compression === compression
            && await validatePhysicalPaths(snapshot.data.paths, root) === 'unchanged') {
            return {
                index: ResumeLogIndexView.adopt({ ...snapshot.data, scanMs: performance.now() - started }, root, compression).attachRecords(snapshot.records),
                records: snapshot.records,
                reused: true,
            };
        }
        const index = await ResumeLogIndexView.open(root, compression);
        const records = await list();
        // Only a complete JSONL-only corpus is provable by this table. Any other
        // provider row (or one without a physical location) keeps the snapshot off.
        const data = index.snapshot();
        const provable = data.complete && records.every((record) => record.location?.kind === 'jsonl' && record.location.path !== undefined);
        ResumeCorpusCache.snapshot = provable ? { root, compression, data, records } : undefined;
        return { index: index.attachRecords(records), records, reused: false };
    }
}
/**
 * A reusable view over the physical corpus for one panel open.
 *
 * Every question the summary cache asks is answered from the ONE scan.
 */
export class ResumeLogIndexView {
    data;
    root;
    compression;
    /** Direct-child closure per historical parent, or `undefined` until records attach. */
    childClosureByParent;
    constructor(data, root, compression) {
        this.data = data;
        this.root = root;
        this.compression = compression;
    }
    static async open(root, compression = 'zstd', fs = defaultScanFs) {
        return new ResumeLogIndexView(await scanResumeLogIndex(root, compression, fs), root, compression);
    }
    /** Adopt an already-proven scan result (the corpus cache's fast path). */
    static adopt(data, root, compression) {
        return new ResumeLogIndexView(data, root, compression);
    }
    /**
     * Bind the host listing this scan produced. A historical row's migration reads
     * exactly these records' direct children (host `listArtifacts` filters
     * `origin === 'subagent' && parentSession === id`), so this is the dependency
     * closure a local key may name. Without it a historical row has no provable
     * closure and stays on the host's own `stat(id)`.
     */
    attachRecords(records) {
        const byParent = new Map();
        for (const row of records) {
            const childId = row.header?.id;
            const parentId = row.header?.parentSession;
            if (typeof childId !== 'string' || childId.length === 0)
                continue;
            if (row.header?.origin !== 'subagent' || typeof parentId !== 'string' || parentId.length === 0)
                continue;
            const verdict = this.data.verdicts.get(childId);
            const path = row.location?.path;
            const physical = typeof row.revision === 'string' ? physicalRevisionOf(row.revision) : undefined;
            const entry = verdict !== undefined && verdict.kind !== 'unprovable'
                && row.location?.kind === 'jsonl' && path === verdict.path
                && physical !== undefined && physical === verdict.revision
                ? { id: childId, path: verdict.path, revision: verdict.revision }
                : null;
            const children = byParent.get(parentId) ?? [];
            children.push(entry);
            byParent.set(parentId, children);
        }
        for (const children of byParent.values()) {
            children.sort((left, right) => {
                if (left === null || right === null)
                    return left === right ? 0 : left === null ? 1 : -1;
                return left.id < right.id ? -1 : left.id > right.id ? 1 : 0;
            });
        }
        this.childClosureByParent = byParent;
        return this;
    }
    /** Diagnostics: the time this frame's index work took (scan or validation). */
    get scanMs() {
        return this.data.scanMs;
    }
    /** The physical table this view proved (the corpus cache's identity proof). */
    get paths() {
        return this.data.paths;
    }
    /** This view's raw scan result (the corpus cache stores it verbatim). */
    snapshot() {
        return this.data;
    }
    /** The identity verdict for one id. */
    verdictOf(id) {
        return this.data.verdicts.get(id) ?? { kind: 'unprovable', reason: 'absent' };
    }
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
    keyFor(record) {
        const id = record.header?.id;
        const path = record.location?.path;
        if (typeof id !== 'string' || id.length === 0 || record.location?.kind !== 'jsonl' || path === undefined) {
            return undefined;
        }
        const verdict = this.verdictOf(id);
        if (verdict.kind === 'current') {
            if (verdict.path !== path)
                return undefined;
            // The enumeration discovered this row, so the host could read it; a
            // revision the scan no longer observes means the corpus moved underneath
            // the frame — treat it as unproven rather than reuse a stale summary.
            return record.revision === verdict.revision ? JSON.stringify([id, path, verdict.revision]) : undefined;
        }
        if (verdict.kind !== 'historical' || verdict.path !== path)
            return undefined;
        // Close the missing revision check: the enumeration row must carry the SAME
        // physical revision this scan selected before a reusable key may be issued.
        if (typeof record.revision !== 'string' || physicalRevisionOf(record.revision) !== verdict.revision) {
            return undefined;
        }
        const children = this.historicalChildClosure(id);
        if (children === undefined)
            return undefined;
        return JSON.stringify([id, path, verdict.revision, this.data.historicalDigest, children]);
    }
    /** The provable direct-child closure of one historical parent, if any. */
    historicalChildClosure(id) {
        if (this.childClosureByParent === undefined)
            return undefined;
        const children = this.childClosureByParent.get(id);
        if (children === undefined)
            return [];
        const out = [];
        for (const child of children) {
            if (child === null)
                return undefined;
            out.push([child.id, child.path, child.revision]);
        }
        return out;
    }
    /**
     * The provable direct-child closure of one parent as physical proof entries
     * (path + expected `fileRevision`). `undefined` when the host listing was
     * never attached or a child is itself unprovable — a locally proved
     * historical row always has a defined closure (possibly empty); a current
     * (v4) row reads no children, so a caller may treat `undefined` there as
     * an empty closure.
     */
    childClosureOf(id) {
        const closure = this.historicalChildClosure(id);
        return closure?.map(([, path, revision]) => ({ path, revision }));
    }
    /**
     * The enumerated session directory of one generation path, with the physical
     * revision this scan observed. A new or removed generation entry bumps the
     * directory revision, so a read proof that re-stats it cannot be stamped
     * over a generation published mid-read. `undefined` when the directory was
     * never enumerated (an incomplete scan publishes nothing, so a proved row
     * always resolves here).
     */
    sessionDirFor(path) {
        if (this.sessionDirByPath === undefined) {
            this.sessionDirByPath = new Map(this.data.paths.sessionDirs);
        }
        const dir = dirname(path);
        const revision = this.sessionDirByPath.get(dir);
        return revision === undefined ? undefined : { path: dir, revision };
    }
    sessionDirByPath;
}
//# sourceMappingURL=resume-log-index.js.map