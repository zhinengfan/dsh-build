import { stat } from 'node:fs/promises';
import type { Context } from '@deepseek-ai/cordis';
import { foldSurface } from '@deepseek-ai/dsh-session-store';
import { checkSessionLog, SessionId, type Session, type SessionEvent } from '@deepseek-ai/dsh-session';
import { currentSessionMessageProjections } from '@deepseek-ai/dsh-session-format-catalog/message-projections';
import { readColdSessionLog, type SessionObservation } from '@deepseek-ai/dsh-session-query';
import { ReadonlyArraySessionData, type ReadonlySessionData } from '@deepseek-ai/dsh-session-data';
import { foldPickerLog, type PersistedSessionRecord, type PickerGatherOptions, type PickerLogFold } from '../session-picker.js';
import { maxActivitySeqOf } from '../types.js';
import { pendingShellCheckpoint } from './shell-exit.js';
import { currentProjection } from './projection-read.js';
import { shellSearchFactsOf, type ShellSearchFact } from './resume-search.js';
import type { CatalogSnapshot, SessionCatalog } from './session-catalog.js';
import { fileRevision, CURRENT_SESSION_FORMAT_VERSION } from './resume-log-index.js';

export interface ResumeSummary extends PickerLogFold {
  activitySeq: number;
  hasShell: boolean;
  inputClear?: boolean;
}

export function isSummary(value: unknown): value is ResumeSummary {
  if (!value || typeof value !== 'object') return false;
  return 'blank' in value && typeof value.blank === 'boolean'
    && (value.blank ? 'inputClear' in value && typeof value.inputClear === 'boolean' : !('inputClear' in value))
    && 'hasShell' in value && typeof value.hasShell === 'boolean'
    && 'activitySeq' in value && typeof value.activitySeq === 'number'
    && Number.isSafeInteger(value.activitySeq) && value.activitySeq >= -1
    && (!('title' in value) || typeof value.title === 'string')
    && (!('lastEventTime' in value) || Number.isFinite(value.lastEventTime))
    && (!('lastActivityTime' in value) || Number.isFinite(value.lastActivityTime));
}

/**
 * The only refusal a negative cache may serve. A stable error name is not the
 * same as an error class: nothing here re-raises the host's original instance,
 * it rebuilds the name and message so every failure path behaves identically.
 */
const DETERMINISTIC_REFUSAL_NAMES = new Set(['SessionFormatUnsupportedError']);

export function isDeterministicUnreadable(error: unknown): boolean {
  if (error === null || typeof error !== 'object') return false;
  const name = (error as { name?: unknown }).name;
  return typeof name === 'string' && DETERMINISTIC_REFUSAL_NAMES.has(name);
}

/** The cached negative verdict's user-invisible payload. */
export interface CachedUnreadable {
  /** Host error name, so a repeat read re-raises the same class. */
  name: string;
  /** Host error message, preserved verbatim for diagnostics. */
  message: string;
  /** Session format generation the refusal was observed under. */
  formatVersion: number;
}

export function isCachedUnreadable(value: unknown): value is CachedUnreadable {
  if (value === null || typeof value !== 'object') return false;
  const cached = value as Partial<CachedUnreadable>;
  return typeof cached.name === 'string' && DETERMINISTIC_REFUSAL_NAMES.has(cached.name)
    && typeof cached.message === 'string'
    && cached.formatVersion === CURRENT_SESSION_FORMAT_VERSION;
}

/**
 * Re-raise a cached deterministic refusal with the SAME error name and message
 * the host produced, so every existing failure path (picker row stays visible
 * and unopenable; the real error is logged) behaves identically.
 */
export function reanchorUnreadable(cached: CachedUnreadable, path: string): Error {
  const error = new Error(cached.message);
  error.name = cached.name;
  Object.assign(error, { path, cached: true });
  return error;
}

export function liveBlank(ctx: Context, session: Session): boolean | undefined {
  try {
    const blank = ctx.get('sessionQuery')?.getListMetadata(session).blank;
    return typeof blank === 'boolean' ? blank : undefined;
  } catch { return undefined; }
}

export function storedBlank(ctx: Context, data: ReadonlySessionData): boolean | undefined {
  try {
    const cut = ctx.get('sessionProjections')?.getProjections(data, ['sessionListMetadata']);
    const blank = currentProjection(cut, 'sessionListMetadata')?.blank;
    return typeof blank === 'boolean' ? blank : undefined;
  } catch { return undefined; }
}

/**
 * The O(1) identity proof for a row the physical table already proved.
 *
 * A locally proved row never needs the host's full-corpus `stat(id)` (which
 * walks EVERY project directory): one `fs.stat` on the enumerated generation
 * names exactly the bytes the migration reads, one `fs.stat` on its enumerated
 * session directory proves no newer generation was published mid-read (a new
 * or removed generation entry bumps the directory revision), plus the
 * direct-child closure the migration depends on. The host's volatile
 * whole-corpus digest is deliberately absent — an unrelated v4 append anywhere
 * in the corpus cannot unbind this proof.
 */
export interface PhysicalReadProof {
  /** The physical `fileRevision` the generation must carry before AND after the read. */
  readonly revision: string;
  /** Direct-child generations that must keep their enumerated physical revisions. */
  readonly closure: ReadonlyArray<{ path: string; revision: string }>;
  /**
   * The enumerated session directory and its physical revision: a
   * `session.vN.jsonl(.zstd)` published for this id between enumeration and
   * the read bumps the directory revision, which leaves the read unbound
   * instead of stamping the newer bytes under the older key.
   */
  readonly dir?: { path: string; revision: string };
}

export async function matchesPhysicalRevision(path: string, proof: PhysicalReadProof): Promise<boolean> {
  try {
    if (fileRevision(await stat(path, { bigint: true })) !== proof.revision) return false;
    if (proof.dir && fileRevision(await stat(proof.dir.path, { bigint: true })) !== proof.dir.revision) return false;
    for (const child of proof.closure) {
      if (fileRevision(await stat(child.path, { bigint: true })) !== child.revision) return false;
    }
    return true;
  } catch { return false; }
}

export function inputIsClear(
  ctx: Context, data: ReadonlySessionData, events: readonly SessionEvent[], hasSurface?: boolean,
): boolean | undefined {
  try {
    const projections = ctx.get('sessions')?.messageProjections ?? currentSessionMessageProjections;
    if (hasSurface ?? (foldSurface(events, projections).nodes.length > 0)) return false;
    if (pendingShellCheckpoint(events, data.inheritedEventCount)) return false;
    const cut = ctx.get('sessionProjections')?.getProjections(data, ['inbox']);
    const inbox = currentProjection(cut, 'inbox');
    return inbox && inbox['next-step'].length === 0 && inbox['next-turn'].length === 0;
  } catch { return undefined; }
}

type PickerLog = Pick<ResumeSummary, 'blank' | 'inputClear'> & {
  events: readonly SessionEvent[];
  inheritedEventCount?: number;
  revision?: string;
};

function storedLog(
  ctx: Context, data: ReadonlySessionData, events: readonly SessionEvent[], hasSurface?: boolean,
): PickerLog {
  const blank = storedBlank(ctx, data);
  return {
    events, inheritedEventCount: data.inheritedEventCount, blank,
    ...(blank ? { inputClear: inputIsClear(ctx, data, events, hasSurface) } : {}),
  };
}

export async function readValidatedLog(ctx: Context, sessionId: SessionId, signal?: AbortSignal) {
  const stored = await readColdSessionLog(ctx.get('sessionPersistence')!, sessionId, signal);
  signal?.throwIfAborted();
  const log = checkSessionLog(sessionId, stored.header, stored.events, stored.inheritedEventCount, stored.eventState);
  const surface = foldSurface(log.events, currentSessionMessageProjections);
  return { log, hasSurface: surface.nodes.length > 0 };
}

export async function observePickerSession<T>(
  ctx: Context, id: SessionId, signal: AbortSignal | undefined, read: (observation: SessionObservation) => T | Promise<T>,
): Promise<T> {
  const observation = await ctx.get('sessionQuery')!.observeSession(id, { projectionMode: 'none', signal });
  try {
    return await read(observation);
  } finally {
    observation[Symbol.dispose]();
  }
}

export async function readPickerLog(
  ctx: Context,
  id: string,
  record: PersistedSessionRecord,
  signal?: AbortSignal,
  proof?: PhysicalReadProof,
): Promise<PickerLog> {
  const sessionId = SessionId(id);
  if (record.location?.kind !== 'jsonl') {
    return observePickerSession(ctx, sessionId, signal, async ({ revision, data }) =>
      ({ ...storedLog(ctx, data, await data.readEvents()), revision }));
  }

  // Bind both sides of this one read to the enumerated generation. A failed
  // proof loses the cache publication, never the row.
  const persistence = ctx.get('sessionPersistence')!;
  const path = record.location.path;
  async function revisionOfSource(): Promise<string | undefined> {
    if (!path) return;
    try {
      if (proof) return await matchesPhysicalRevision(path, proof) ? proof.revision : undefined;
      const snapshot = await persistence.stat(sessionId, signal && { signal });
      if (snapshot?.header?.id === id && snapshot.location?.kind === 'jsonl'
        && snapshot.location.path === path && typeof snapshot.revision === 'string' && snapshot.revision) {
        return snapshot.revision;
      }
    } catch { signal?.throwIfAborted(); }
  }
  const before = await revisionOfSource();
  const { log, hasSurface } = await readValidatedLog(ctx, sessionId, signal);
  const revision = before && await revisionOfSource() === before ? before : undefined;
  signal?.throwIfAborted();
  const service = ctx.get('sessionData');
  if (!service) return { events: log.events, inheritedEventCount: log.inheritedEventCount, revision };
  const data = new ReadonlyArraySessionData(log, service);
  return { ...storedLog(ctx, data, log.events, hasSurface), revision };
}

/** Startup and the picker share one fold and one cache. Search text stays
 * in the open panel only. A warm summary can defer that text until search. */
export function pickerReaders(
  ctx: Context,
  catalog: SessionCatalog,
  opened: CatalogSnapshot,
  note: (id: string, summary: ResumeSummary, facts?: readonly ShellSearchFact[], record?: PersistedSessionRecord) => void,
): Pick<PickerGatherOptions, 'listPersisted' | 'listLive' | 'foldPersisted'> {
  const sessions = ctx.get('sessions');
  function summarize(log: PickerLog, facts: readonly ShellSearchFact[]): ResumeSummary {
    return {
      ...foldPickerLog(log.events, log),
      activitySeq: maxActivitySeqOf(log.events) ?? -1,
      hasShell: facts.length > 0,
      ...(log.inputClear !== undefined ? { inputClear: log.inputClear } : {}),
    };
  }
  function liveSummary(session: Session): ResumeSummary {
    const events = session.snapshotEvents();
    const facts = shellSearchFactsOf(events);
    const summary = summarize({ events, inheritedEventCount: session.inheritedEventCount, blank: liveBlank(ctx, session) }, facts);
    note(session.header.id, summary, facts);
    return summary;
  }
  return {
    listPersisted: opened.persistence?.list ? async () => opened.records : undefined,
    listLive: sessions && (() => sessions.list().map(session => ({
      header: session.header, summarize: () => liveSummary(session),
    }))),
    async foldPersisted(id, record, signal) {
      let facts: readonly ShellSearchFact[] | undefined;
      const summary = await catalog.read(id, record, async proof => {
        const log = await readPickerLog(ctx, id, record, signal, proof);
        facts = shellSearchFactsOf(log.events);
        return { ...summarize(log, facts), revision: log.revision };
      }, opened);
      // An owner may have attached during the read, including on a cache hit.
      const live = sessions?.get?.(SessionId(id));
      if (live) return liveSummary(live);
      note(id, summary, facts, record);
      return summary;
    },
  };
}
