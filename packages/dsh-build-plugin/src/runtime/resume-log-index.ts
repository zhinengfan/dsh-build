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
import type { Dirent } from 'node:fs';
import { dirname, join } from 'node:path';

/** The current Session format version (the generation newer logs append to). */
export const CURRENT_SESSION_FORMAT_VERSION = 4;

export type JsonlCompression = 'zstd' | 'none';

/**
 * Directory/stat reads in flight. The host's own listing limiter defaults to 3,
 * but this scan is pure metadata (`readdir` + `stat`) on one short-lived frame,
 * so a larger window keeps the scan off the frame path.
 */
const SCAN_CONCURRENCY = 32;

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
  | 'duplicate'
  /** The other configured physical encoding appears for this id. */
  | 'encoding'
  /** A retired flat-file artifact exists in a project directory. */
  | 'legacy-layout'
  /** The session directory or its generation cannot be read. */
  | 'unreadable'
  /** The id has no canonical generation at all. */
  | 'absent';

/** The identity verdict for one row. */
export type ResumeLogVerdict =
  | {
    readonly kind: 'current';
    /** Host revision of the selected generation. */
    readonly revision: string;
    readonly path: string;
  }
  | {
    readonly kind: 'historical';
    /** Host `fileRevision` of the selected generation. */
    readonly revision: string;
    readonly path: string;
  }
  | { readonly kind: 'unprovable'; readonly reason: UnprovableReason };

/** The host's `fileRevision` (every stat-derived comparison uses this token). */
export function fileRevision(identity: { dev: bigint; ino: bigint; size: bigint; mtimeNs: bigint; ctimeNs: bigint }): string {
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
export function physicalRevisionOf(revision: string): string | undefined {
  const parts = revision.split(':');
  if (parts.length === 5) return revision;
  if (parts.length === 6) return parts.slice(0, 5).join(':');
  return undefined;
}

/** Inverse of the host's `encodeSegment` (injective over JS strings). */
export function decodeSegment(segment: string): string | undefined {
  let out = '';
  for (let index = 0; index < segment.length; index += 1) {
    const ch = segment[index]!;
    if (ch !== '~') {
      out += ch;
      continue;
    }
    const hex = segment.slice(index + 1, index + 5);
    if (!/^[0-9A-F]{4}$/.test(hex)) return undefined;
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
export function parseGenerationName(name: string, compression: JsonlCompression): number | undefined {
  const suffix = compression === 'zstd' ? '.jsonl.zstd' : '.jsonl';
  if (!name.endsWith(suffix)) return undefined;
  const base = name.slice(0, name.length - (compression === 'zstd' ? '.zstd'.length : 0));
  if (!base.endsWith('.jsonl')) return undefined;
  if (base === 'session.jsonl') return 0;
  const match = /^session\.v([1-9][0-9]*)\.jsonl$/.exec(base);
  if (match === null) return undefined;
  const version = Number(match[1]);
  return Number.isSafeInteger(version) ? version : undefined;
}

/** One session directory's scan outcome. */
interface ScannedDir {
  id: string;
  best?: { path: string; version: number };
  revision?: string;
  reasons: UnprovableReason[];
  historical?: (readonly [string, string])[];
  /**
   * a failure that makes this directory's membership or selected
   * revision unknown. Such a failure propagates to the whole round: an
   * incomplete scan is never published as a complete snapshot.
   */
  incomplete?: boolean;
}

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
  readdir(path: string, options: { withFileTypes: true }): Promise<Dirent[]>;
  stat(path: string, options: { bigint: true }): Promise<{
    dev: bigint; ino: bigint; size: bigint; mtimeNs: bigint; ctimeNs: bigint;
  }>;
}

const defaultScanFs: ScanFs = {
  readdir: (path, options) => readdir(path, options) as Promise<Dirent[]>,
  stat: (path, options) => stat(path, options),
};

/**
 * Run `task` over `items` with at most `concurrency` in flight, preserving input
 * order. The host bounds its own listing reads the same way.
 */
async function mapLimited<T, R>(
  items: readonly T[],
  concurrency: number,
  task: (item: T) => Promise<R>,
): Promise<R[]> {
  const out = new Array<R>(items.length);
  let next = 0;
  const worker = async (): Promise<void> => {
    for (;;) {
      const index = next;
      next += 1;
      if (index >= items.length) return;
      out[index] = await task(items[index]!);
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
export async function scanResumeLogIndex(
  root: string,
  compression: JsonlCompression = 'zstd',
  fs: ScanFs = defaultScanFs,
): Promise<ResumeLogIndexData> {
  const started = performance.now();
  const selected = new Map<string, { path: string; version: number; revision: string }[]>();
  const damaged = new Map<string, UnprovableReason>();
  const paths: {
    rootRevision: string;
    projects: (readonly [string, string])[];
    sessionDirs: (readonly [string, string])[];
    files: (readonly [string, string])[];
  } = { rootRevision: '', projects: [], sessionDirs: [], files: [] };
  let incomplete = false;
  const revisionOf = async (path: string): Promise<string | undefined> => {
    try {
      return fileRevision(await fs.stat(path, { bigint: true }));
    } catch {
      return undefined;
    }
  };
  const unreadable = (): ResumeLogIndexData => ({
    verdicts: new Map(), historicalDigest: '',
    scanMs: performance.now() - started, paths, complete: false,
  });
  // The root must stay put across its own listing: a project created between
  // the `readdir` and the revision probe would otherwise pair an old project
  // set with a new revision.
  const rootBefore = await revisionOf(root);
  let entries: Dirent[];
  try {
    entries = await fs.readdir(root, { withFileTypes: true });
  } catch {
    return unreadable();
  }
  const rootAfter = await revisionOf(root);
  if (rootBefore === undefined || rootAfter === undefined || rootBefore !== rootAfter) {
    return unreadable();
  }
  paths.rootRevision = rootAfter;
  const projects = entries.filter((entry) => entry.isDirectory()).map((entry) => join(root, entry.name));
  const perProject = await mapLimited(projects, SCAN_CONCURRENCY, async (project) => {
    const out: Array<{
      id: string;
      best?: { path: string; version: number };
      revision?: string;
      reasons: UnprovableReason[];
    }> = [];
    const observed: {
      projects: (readonly [string, string])[];
      sessionDirs: (readonly [string, string])[];
      files: (readonly [string, string])[];
    } = { projects: [], sessionDirs: [], files: [] };
    const historicalFiles: (readonly [string, string])[] = [];
    const projectBefore = await revisionOf(project);
    if (projectBefore === undefined) return { rows: out, observed, historicalFiles, incomplete: true };
    let entriesInProject: Dirent[];
    try {
      entriesInProject = await fs.readdir(project, { withFileTypes: true });
    } catch {
      return { rows: out, observed, historicalFiles, incomplete: true };
    }
    const projectAfter = await revisionOf(project);
    if (projectAfter === undefined || projectAfter !== projectBefore) {
      return { rows: out, observed, historicalFiles, incomplete: true };
    }
    observed.projects.push([project, projectAfter]);
    const reasonsById = new Map<string, UnprovableReason>();
    // The host refuses a retired flat-file artifact in any project directory.
    const sessionDirs: string[] = [];
    for (const entry of entriesInProject) {
      if (entry.isDirectory()) {
        sessionDirs.push(join(project, entry.name));
        continue;
      }
      if (entry.name.endsWith('.jsonl') || entry.name.endsWith('.jsonl.zstd')) {
        const id = decodeSegment(entry.name.replace(/\.jsonl(\.zstd)?$/, ''));
        if (id !== undefined) reasonsById.set(id, 'legacy-layout');
      }
    }
    const scanned = await mapLimited(sessionDirs, SCAN_CONCURRENCY, async (dir): Promise<ScannedDir | undefined> => {
      const id = decodeSegment(dir.slice(dir.lastIndexOf('/') + 1));
      if (id === undefined) return undefined;
      const dirBefore = await revisionOf(dir);
      if (dirBefore !== undefined) observed.sessionDirs.push([dir, dirBefore]);
      let names: string[];
      try {
        names = (await fs.readdir(dir, { withFileTypes: true })).map((entry) => entry.name);
      } catch {
        // an unreadable session directory is a membership unknown — the
        // round is incomplete so no complete snapshot may be published.
        return { id, reasons: ['unreadable'] as UnprovableReason[], incomplete: true };
      }
      const dirAfter = await revisionOf(dir);
      if (dirAfter === undefined || dirAfter !== dirBefore) {
        // The directory moved under the listing: membership is unknown.
        return { id, reasons: ['unreadable'] as UnprovableReason[], incomplete: true };
      }
      let best: { path: string; version: number } | undefined;
      const reasons: UnprovableReason[] = [];
      for (const name of names) {
        const version = parseGenerationName(name, compression);
        if (version !== undefined) {
          if (best === undefined || version > best.version) best = { path: join(dir, name), version };
          continue;
        }
        // The other encoding anywhere is a backend-level refusal.
        if (parseGenerationName(name, compression === 'zstd' ? 'none' : 'zstd') !== undefined) {
          reasons.push('encoding');
        }
      }
      if (best === undefined) return reasons.length > 0 ? { id, reasons } : undefined;
      // Every historical generation file, selected or superseded, enters the
      // historical digest. A v3 child upgraded to v4 keeps its v3 bytes, so the
      // digest does not move; only the parent's child-closure key does.
      const historical: (readonly [string, string])[] = [];
      let revision: string | undefined;
      for (const name of names) {
        const version = parseGenerationName(name, compression);
        if (version === undefined || version >= CURRENT_SESSION_FORMAT_VERSION) continue;
        const path = join(dir, name);
        let observedRevision: string;
        try {
          observedRevision = fileRevision(await fs.stat(path, { bigint: true }));
        } catch {
          // the SELECTED generation failed to stat — its revision is
          // unknown, so the round is incomplete (a superseded file may simply
          // have been removed; the historical digest already records that).
          if (path === best.path) return { id, reasons: ['unreadable'] as UnprovableReason[], incomplete: true };
          observedRevision = 'missing';
        }
        historical.push([path, observedRevision]);
        if (path === best.path) revision = observedRevision;
      }
      if (revision === undefined) {
        // The selected generation is current (v4): its own revision is the key.
        try {
          revision = fileRevision(await fs.stat(best.path, { bigint: true }));
        } catch {
          // the selected current generation failed to stat — the revision
          // proof is unknown, so the round is incomplete.
          return { id, reasons: ['unreadable'] as UnprovableReason[], incomplete: true };
        }
      }
      // Every statable historical file joins the fast-path inventory too, so a
      // rewrite of a superseded v3 (not only the selected generation) forces a
      // rescan and therefore a new digest on the next open.
      for (const [path, observedRevision] of historical) {
        if (observedRevision !== 'missing') observed.files.push([path, observedRevision]);
      }
      if (best.version >= CURRENT_SESSION_FORMAT_VERSION) observed.files.push([best.path, revision]);
      return { id, best, revision, reasons, historical };
    });
    let scanIncomplete = false;
    for (const scannedDir of scanned) {
      if (scannedDir === undefined) continue;
      for (const reason of scannedDir.reasons) {
        if (!reasonsById.has(scannedDir.id)) reasonsById.set(scannedDir.id, reason);
      }
      // propagate every membership/revision unknown to the round.
      if (scannedDir.incomplete === true) scanIncomplete = true;
      if (scannedDir.historical !== undefined) historicalFiles.push(...scannedDir.historical);
      if (scannedDir.best !== undefined && scannedDir.revision !== undefined) {
        out.push({ id: scannedDir.id, best: scannedDir.best, revision: scannedDir.revision, reasons: [] });
      }
    }
    for (const [id, reason] of reasonsById) out.push({ id, reasons: [reason] });
    return { rows: out, observed, historicalFiles, incomplete: scanIncomplete };
  });
  const historicalGenerations: (readonly [string, string])[] = [];
  for (const { rows, observed, historicalFiles, incomplete: projectIncomplete } of perProject) {
    if (projectIncomplete) incomplete = true;
    paths.projects.push(...observed.projects);
    paths.sessionDirs.push(...observed.sessionDirs);
    paths.files.push(...observed.files);
    historicalGenerations.push(...historicalFiles);
    for (const row of rows) {
      for (const reason of row.reasons) {
        if (!damaged.has(row.id)) damaged.set(row.id, reason);
      }
      if (row.best === undefined || row.revision === undefined) continue;
      const list = selected.get(row.id);
      if (list === undefined) selected.set(row.id, [{ ...row.best, revision: row.revision }]);
      else list.push({ ...row.best, revision: row.revision });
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
  const folded = new Map<string, Set<string>>();
  const aliasCandidates = new Set<string>(selected.keys());
  for (const id of damaged.keys()) aliasCandidates.add(id);
  for (const id of aliasCandidates) {
    const key = id.toLowerCase();
    const set = folded.get(key);
    if (set === undefined) folded.set(key, new Set([id]));
    else set.add(id);
  }
  for (const ids of folded.values()) {
    if (ids.size < 2) continue;
    for (const id of ids) damaged.set(id, 'duplicate');
  }
  const verdicts = new Map<string, ResumeLogVerdict>();
  for (const [id, list] of selected) {
    if (list.length > 1) {
      damaged.set(id, 'duplicate');
      continue;
    }
    const generation = list[0]!;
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
    if (!verdicts.has(id)) verdicts.set(id, { kind: 'unprovable', reason });
  }
  return { verdicts, historicalDigest, scanMs: performance.now() - started, paths, complete: !incomplete };
}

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

export async function validatePhysicalPaths(
  previous: PhysicalPathTable,
  root: string,
  fs: ScanFs = defaultScanFs,
): Promise<PhysicalPathValidation> {
  const revision = async (path: string): Promise<string | undefined> => {
    try {
      return fileRevision(await fs.stat(path, { bigint: true }));
    } catch {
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
  if (rootRevision !== previous.rootRevision) return 'rescan';
  if (projects.some((entry) => !entry.ok)) return 'rescan';
  if (sessionDirs.some((entry) => !entry.ok)) return 'rescan';
  if (files.some((entry) => !entry.ok)) return 'rescan';
  return 'unchanged';
}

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
  location?: { kind?: string; path?: string };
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
export class ResumeCorpusCache {
  private static snapshot: ResumeCorpusSnapshot<ResumeListingRecord> | undefined;

  /** Test/diagnostics: forget the process-level snapshot. */
  static reset(): void {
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
  static provenKeyFor(sessionId: string): string | undefined {
    const snapshot = ResumeCorpusCache.snapshot;
    if (snapshot === undefined) return undefined;
    const verdict = snapshot.data.verdicts.get(sessionId);
    if (verdict === undefined) return undefined;
    if (verdict.kind !== 'current' && verdict.kind !== 'historical') return undefined;
    const record = snapshot.records.find((row) => row.header?.id === sessionId);
    // The listing must have named the SAME generation the scan selected.
    if (record === undefined || record.location?.path !== verdict.path) return undefined;
    const revision = record.revision;
    if (typeof revision !== 'string' || revision.length === 0) return undefined;
    const proven = verdict.kind === 'current'
      ? revision === verdict.revision
      // `historical`: the host appends its corpus digest to the stat revision.
      : revision.startsWith(`${verdict.revision}:`);
    if (!proven) return undefined;
    return JSON.stringify([sessionId, verdict.path, revision]);
  }

  /**
   * Open the corpus for one panel frame.
   *
   * @param root - the JSONL backend's configured root.
   * @param compression - its configured encoding.
   * @param list - the authoritative host listing (called only on a miss).
   */
  static async open<Record extends ResumeListingRecord>(
    root: string,
    compression: JsonlCompression,
    list: () => Promise<readonly Record[]>,
  ): Promise<{
    index: ResumeLogIndexView;
    records: readonly Record[];
    /** True when the host `list()` was skipped this frame (diagnostics). */
    reused: boolean;
  }> {
    const started = performance.now();
    const snapshot = ResumeCorpusCache.snapshot;
    if (snapshot !== undefined && snapshot.root === root && snapshot.compression === compression
      && await validatePhysicalPaths(snapshot.data.paths, root) === 'unchanged') {
      return {
        index: ResumeLogIndexView.adopt(
          { ...snapshot.data, scanMs: performance.now() - started }, root, compression,
        ).attachRecords(snapshot.records),
        records: snapshot.records as readonly Record[],
        reused: true,
      };
    }
    const index = await ResumeLogIndexView.open(root, compression);
    const records = await list();
    // Only a complete JSONL-only corpus is provable by this table. Any other
    // provider row (or one without a physical location) keeps the snapshot off.
    const data = index.snapshot();
    const provable = data.complete && records.every(
      (record) => record.location?.kind === 'jsonl' && record.location.path !== undefined,
    );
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
  /** Direct-child closure per historical parent, or `undefined` until records attach. */
  private childClosureByParent: Map<string, Array<{ id: string; path: string; revision: string } | null>> | undefined;

  private constructor(
    private data: ResumeLogIndexData,
    readonly root: string,
    readonly compression: JsonlCompression,
  ) {}

  static async open(
    root: string,
    compression: JsonlCompression = 'zstd',
    fs: ScanFs = defaultScanFs,
  ): Promise<ResumeLogIndexView> {
    return new ResumeLogIndexView(await scanResumeLogIndex(root, compression, fs), root, compression);
  }

  /** Adopt an already-proven scan result (the corpus cache's fast path). */
  static adopt(
    data: ResumeLogIndexData,
    root: string,
    compression: JsonlCompression,
  ): ResumeLogIndexView {
    return new ResumeLogIndexView(data, root, compression);
  }

  /**
   * Bind the host listing this scan produced. A historical row's migration reads
   * exactly these records' direct children (host `listArtifacts` filters
   * `origin === 'subagent' && parentSession === id`), so this is the dependency
   * closure a local key may name. Without it a historical row has no provable
   * closure and stays on the host's own `stat(id)`.
   */
  attachRecords(records: readonly ResumeListingRecord[]): this {
    const byParent = new Map<string, Array<{ id: string; path: string; revision: string } | null>>();
    for (const row of records) {
      const childId = row.header?.id;
      const parentId = row.header?.parentSession;
      if (typeof childId !== 'string' || childId.length === 0) continue;
      if (row.header?.origin !== 'subagent' || typeof parentId !== 'string' || parentId.length === 0) continue;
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
        if (left === null || right === null) return left === right ? 0 : left === null ? 1 : -1;
        return left.id < right.id ? -1 : left.id > right.id ? 1 : 0;
      });
    }
    this.childClosureByParent = byParent;
    return this;
  }

  /** Diagnostics: the time this frame's index work took (scan or validation). */
  get scanMs(): number {
    return this.data.scanMs;
  }

  /** The physical table this view proved (the corpus cache's identity proof). */
  get paths(): PhysicalPathTable {
    return this.data.paths;
  }

  /** This view's raw scan result (the corpus cache stores it verbatim). */
  snapshot(): ResumeLogIndexData {
    return this.data;
  }

  /** The identity verdict for one id. */
  verdictOf(id: string): ResumeLogVerdict {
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
  keyFor(record: ResumeListingRecord): string | undefined {
    const id = record.header?.id;
    const path = record.location?.path;
    if (typeof id !== 'string' || id.length === 0 || record.location?.kind !== 'jsonl' || path === undefined) {
      return undefined;
    }
    const verdict = this.verdictOf(id);
    if (verdict.kind === 'current') {
      if (verdict.path !== path) return undefined;
      // The enumeration discovered this row, so the host could read it; a
      // revision the scan no longer observes means the corpus moved underneath
      // the frame — treat it as unproven rather than reuse a stale summary.
      return record.revision === verdict.revision ? JSON.stringify([id, path, verdict.revision]) : undefined;
    }
    if (verdict.kind !== 'historical' || verdict.path !== path) return undefined;
    // Close the missing revision check: the enumeration row must carry the SAME
    // physical revision this scan selected before a reusable key may be issued.
    if (typeof record.revision !== 'string' || physicalRevisionOf(record.revision) !== verdict.revision) {
      return undefined;
    }
    const children = this.historicalChildClosure(id);
    if (children === undefined) return undefined;
    return JSON.stringify([id, path, verdict.revision, this.data.historicalDigest, children]);
  }

  /** The provable direct-child closure of one historical parent, if any. */
  private historicalChildClosure(
    id: string,
  ): ReadonlyArray<readonly [string, string, string]> | undefined {
    if (this.childClosureByParent === undefined) return undefined;
    const children = this.childClosureByParent.get(id);
    if (children === undefined) return [];
    const out: Array<readonly [string, string, string]> = [];
    for (const child of children) {
      if (child === null) return undefined;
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
  childClosureOf(id: string): ReadonlyArray<{ path: string; revision: string }> | undefined {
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
  sessionDirFor(path: string): { path: string; revision: string } | undefined {
    if (this.sessionDirByPath === undefined) {
      this.sessionDirByPath = new Map(this.data.paths.sessionDirs);
    }
    const dir = dirname(path);
    const revision = this.sessionDirByPath.get(dir);
    return revision === undefined ? undefined : { path: dir, revision };
  }

  private sessionDirByPath: Map<string, string> | undefined;

}
