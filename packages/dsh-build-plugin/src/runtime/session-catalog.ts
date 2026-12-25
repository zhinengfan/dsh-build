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

import { dirname, join } from 'node:path';
import { readFile, rm, stat } from 'node:fs/promises';
import { writeFileAtomic } from '@deepseek-ai/dsh-atomic-write';
import { dshCachePath } from '@deepseek-ai/dsh-home-paths';
import type { PersistedSessionRecord } from '../session-picker.js';
import { CURRENT_SESSION_FORMAT_VERSION, physicalRevisionOf, ResumeCorpusCache } from './resume-log-index.js';
import {
  isCachedUnreadable,
  isDeterministicUnreadable,
  isSummary,
  matchesPhysicalRevision,
  reanchorUnreadable,
  type CachedUnreadable,
  type PhysicalReadProof,
  type ResumeSummary,
} from './resume-summary.js';

/** The persistence surface the catalog reads (host JSONL backend satisfies it). */
export interface CatalogPersistenceLike {
  list?(): Promise<readonly PersistedSessionRecord[]>;
  stat?(id: string): Promise<PersistedSessionRecord | undefined>;
  config?: { root?: string; compression?: string };
}

/** The physical identity table the catalog proves rows against. */
export interface CatalogLogIndexLike {
  keyFor(record: PersistedSessionRecord): string | undefined;
  childClosureOf(id: string): ReadonlyArray<{ path: string; revision: string }> | undefined;
  /**
   * The enumerated session directory of one generation path with its physical
   * revision. A proved row's read proof re-stats it, so a newer generation
   * published mid-read (which bumps the directory revision) leaves the read
   * unbound instead of poisoning the enumerated key.
   */
  sessionDirFor?(path: string): { path: string; revision: string } | undefined;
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

async function readCache<Value>(
  file: string,
  valid: (value: unknown) => value is Value,
): Promise<Map<string, Value>> {
  const entries = new Map<string, Value>();
  try {
    const raw: unknown = JSON.parse(await readFile(file, 'utf8'));
    if (Array.isArray(raw)) {
      for (const entry of raw) {
        if (Array.isArray(entry) && typeof entry[0] === 'string' && valid(entry[1])) {
          entries.set(entry[0], entry[1]);
        }
      }
    }
  } catch { /* A missing or damaged disposable cache is rebuilt from the Session Log. */ }
  return entries;
}

export class SessionCatalog {
  private readonly file: string;
  private readonly unreadableFile: string;
  private readonly legacyCleaned = new Set<string>();
  /** The snapshot the latest {@link openSnapshot} produced (tests may rely on the constructor's). */
  private current: CatalogSnapshot;
  private loaded: Promise<void> | undefined;
  private readonly summaries = new Map<string, ResumeSummary>();
  private readonly unreadable = new Map<string, CachedUnreadable>();
  private dirty = false;
  /**
   * Monotonic mutation counter: every map change advances it, so a flush can
   * tell whether a concurrent read published something WHILE its async write
   * was in flight. Only a flush whose write succeeded and whose epoch did not
   * advance may mark the catalog clean.
   */
  private mutationEpoch = 0;

  constructor(options: SessionCatalogOptions = {}) {
    this.file = options.cacheFile ?? dshCachePath('dsh-build', 'resume-summary-v3.json');
    this.unreadableFile = this.file.replace(/\.json$/, '-unreadable.json');
    this.current = { logIndex: options.logIndex, persistence: options.persistence, records: undefined };
  }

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
  async openSnapshot(persistence: CatalogPersistenceLike | undefined): Promise<CatalogSnapshot> {
    if (typeof persistence?.list !== 'function') {
      return (this.current = { logIndex: undefined, persistence, records: undefined });
    }
    const { config } = persistence;
    let listing: Promise<readonly PersistedSessionRecord[]> | undefined;
    const list = () => listing ??= Promise.resolve().then(() => persistence.list!());
    if (config?.root) {
      try {
        const { index, records } = await ResumeCorpusCache.open(
          config.root, config.compression === 'none' ? 'none' : 'zstd', list,
        );
        return (this.current = { logIndex: index, persistence, records });
      } catch { /* Preserve the same listing if only its physical proof failed. */ }
    }
    const records = await list().catch(() => undefined);
    return (this.current = { logIndex: undefined, persistence, records });
  }

  /** The cache key this catalog publishes for one enumerated row. */
  keyOf(record: PersistedSessionRecord, snapshot: CatalogSnapshot = this.current): string | undefined {
    if (record.location?.kind !== 'jsonl' || !record.location.path || !record.revision) return undefined;
    const proven = snapshot.logIndex?.keyFor(record);
    const id = record.header?.id;
    return proven ?? JSON.stringify([id, record.location.path, record.revision]);
  }

  /**
   * Read one row through the cache. A locally proved row is verified with O(1)
   * physical stats around the cold read and published under its non-volatile
   * key immediately; an unprovable row keeps the host's own
   * `stat(id)` pre+post verification and is never blindly reused. The
   * snapshot is the SAME open the row was enumerated from (default: the latest).
   */
  async read(
    id: string,
    record: PersistedSessionRecord,
    compute: (proof: PhysicalReadProof | undefined) => Promise<ResumeSummary & { revision?: string }>,
    snapshot: CatalogSnapshot = this.current,
  ): Promise<ResumeSummary> {
    if (record.location?.kind !== 'jsonl' || !record.location.path || !record.revision) return compute(undefined);
    await this.ensureLoaded();
    const physical = physicalRevisionOf(record.revision);
    const proven = snapshot.logIndex?.keyFor(record);
    if (proven !== undefined && physical !== undefined) {
      return this.readProven(record, compute, proven, physical, snapshot);
    }
    return this.readUnproven(id, record, compute, snapshot);
  }

  private async readProven(
    record: PersistedSessionRecord,
    compute: (proof: PhysicalReadProof | undefined) => Promise<ResumeSummary & { revision?: string }>,
    proven: string,
    physical: string,
    snapshot: CatalogSnapshot,
  ): Promise<ResumeSummary> {
    const path = record.location!.path!;
    const hit = this.summaries.get(proven);
    if (hit !== undefined) return hit;
    const refusal = this.unreadable.get(proven);
    if (refusal !== undefined) throw reanchorUnreadable(refusal, path);
    const proof = this.proofFor(record, physical, snapshot);
    let result: ResumeSummary & { revision?: string };
    try {
      result = await compute(proof);
    } catch (error) {
      // A deterministic refusal may be persisted only when it is provably
      // about the enumerated bytes: the error must name the SAME physical
      // path, and one O(1) stat must still prove that path (and its session
      // directory) at the enumerated physical revisions. No host scan, no
      // whole-corpus digest.
      if (isDeterministicUnreadable(error)) {
        const location = (error as { location?: { kind?: unknown; path?: unknown } }).location;
        if (location?.kind === 'jsonl' && location.path === path
          && proof && await matchesPhysicalRevision(path, proof)) {
          this.rememberUnreadable(proven, error as { name: string; message: string });
        }
      }
      throw error;
    }
    return this.publish(proven, physical, result);
  }

  private async readUnproven(
    id: string,
    record: PersistedSessionRecord,
    compute: (proof: PhysicalReadProof | undefined) => Promise<ResumeSummary & { revision?: string }>,
    snapshot: CatalogSnapshot,
  ): Promise<ResumeSummary> {
    const path = record.location!.path!;
    // Unprovable from the physical table (or no index at all): the host is the
    // only authority, keyed by the enumeration revision exactly as before.
    // Negative caching stays exclusive to locally proved rows.
    const key = JSON.stringify([id, path, record.revision]);
    const hit = this.summaries.get(key);
    if (hit !== undefined && (await this.stillCurrent(id, record, snapshot))) return hit;
    return this.publish(key, record.revision, await compute(undefined));
  }

  private publish(key: string, expected: string | undefined, result: ResumeSummary & { revision?: string }) {
    const { revision, ...summary } = result;
    if (expected && revision === expected && isSummary(summary)) {
      this.summaries.set(key, summary);
      this.markDirty();
    }
    return summary;
  }

  /** A write open can repair interrupted turns and migrate old generations.
   * Check the exact candidate again before requesting that lease. */
  async stillCurrent(id: string, record: PersistedSessionRecord, snapshot: CatalogSnapshot): Promise<boolean> {
    if (!record.revision) return false;
    const physical = physicalRevisionOf(record.revision);
    if (physical && record.location?.path && snapshot.logIndex?.keyFor(record) !== undefined) {
      const proof = this.proofFor(record, physical, snapshot);
      return !!proof && matchesPhysicalRevision(record.location.path, proof);
    }
    const current = await snapshot.persistence?.stat?.(id).catch(() => undefined);
    return current?.header?.id === id && current.revision === record.revision
      && current.location?.kind === record.location?.kind && current.location?.path === record.location?.path;
  }

  private proofFor(
    record: PersistedSessionRecord,
    physical: string,
    snapshot: CatalogSnapshot,
  ): PhysicalReadProof | undefined {
    const id = record.header?.id;
    const path = record.location?.path;
    if (typeof id !== 'string' || path === undefined) return undefined;
    // A historical row is proved only with a defined closure; a current (v4)
    // row reads no children, so a missing attachment proof is an empty closure.
    const closure = snapshot.logIndex?.childClosureOf(id) ?? [];
    // The enumerated session directory rides along: a newer generation
    // published mid-read bumps its revision and leaves the read unbound.
    const dir = snapshot.logIndex?.sessionDirFor?.(path);
    return { revision: physical, closure, ...(dir === undefined ? {} : { dir }) };
  }

  private markDirty(): void {
    this.dirty = true;
    this.mutationEpoch += 1;
  }

  private rememberUnreadable(key: string, error: { name: string; message: string }): void {
    this.unreadable.set(key, {
      name: error.name,
      message: error.message,
      formatVersion: CURRENT_SESSION_FORMAT_VERSION,
    });
    this.markDirty();
  }

  private async ensureLoaded(): Promise<void> {
    this.loaded ??= this.loadDisk();
    await this.loaded;
  }

  /** Merge the on-disk state once; never drops entries already in memory. */
  private async loadDisk(): Promise<void> {
    for (const [key, value] of await readCache(this.file, isSummary)) {
      if (!this.summaries.has(key)) this.summaries.set(key, value);
    }
    for (const [key, value] of await readCache(this.unreadableFile, isCachedUnreadable)) {
      if (!this.unreadable.has(key)) this.unreadable.set(key, value);
    }
    // A warm v3 file means this catalog is already on the current cache: retire
    // the legacy v1/v2 files once here too, so the cleanup does not wait for a
    // write that a fully warm pass may never issue.
    try {
      await stat(this.file);
      await this.cleanupLegacy();
    } catch {}
  }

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
  async flush(options?: { pruneToKeys?: ReadonlySet<string> }): Promise<void> {
    const pruneToKeys = options?.pruneToKeys;
    // Nothing computed and nothing to prune: no disk round-trip at all (a
    // read-only or untouched pass must not add I/O to the open path).
    if (pruneToKeys === undefined && !this.dirty) return;
    await this.ensureLoaded();
    if (pruneToKeys !== undefined) {
      for (const key of this.summaries.keys()) {
        if (!pruneToKeys.has(key)) {
          this.summaries.delete(key);
          this.dirty = true;
        }
      }
      for (const key of this.unreadable.keys()) {
        if (!pruneToKeys.has(key)) {
          this.unreadable.delete(key);
          this.dirty = true;
        }
      }
    }
    if (!this.dirty) return;
    // Clean only after BOTH writes succeed AND nothing mutated the maps while
    // the async write was in flight: a failed write (read-only/full disk) or a
    // concurrent publication stays pending, so the next flush retries it.
    const epochAtStart = this.mutationEpoch;
    try {
      await writeFileAtomic(this.file, JSON.stringify([...this.summaries]), { mode: 0o600, dirMode: 0o700 });
      await writeFileAtomic(this.unreadableFile, JSON.stringify([...this.unreadable]), {
        mode: 0o600, dirMode: 0o700,
      });
      await this.cleanupLegacy();
      if (this.mutationEpoch === epochAtStart) this.dirty = false;
    } catch { /* Read-only or full disks still have a usable picker. */ }
  }

  private async cleanupLegacy(): Promise<void> {
    const directory = dirname(this.file);
    for (const name of ['resume-summary-v1.json', 'resume-summary-v1-unreadable.json',
      'resume-summary-v2.json', 'resume-summary-v2-unreadable.json']) {
      const path = join(directory, name);
      if (this.legacyCleaned.has(path)) continue;
      this.legacyCleaned.add(path);
      await rm(path, { force: true }).catch(() => {});
    }
  }
}

/** Attach (or reuse) the catalog of one runtime state. */
export function catalogOf(state: { sessionCatalog?: SessionCatalog }): SessionCatalog {
  return (state.sessionCatalog ??= new SessionCatalog());
}
