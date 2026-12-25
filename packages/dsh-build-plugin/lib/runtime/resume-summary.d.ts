import type { Context } from '@deepseek-ai/cordis';
import { SessionId, type Session, type SessionEvent } from '@deepseek-ai/dsh-session';
import { type SessionObservation } from '@deepseek-ai/dsh-session-query';
import { type ReadonlySessionData } from '@deepseek-ai/dsh-session-data';
import { type PersistedSessionRecord, type PickerGatherOptions, type PickerLogFold } from '../session-picker.js';
import { type ShellSearchFact } from './resume-search.js';
import type { CatalogSnapshot, SessionCatalog } from './session-catalog.js';
export interface ResumeSummary extends PickerLogFold {
    activitySeq: number;
    hasShell: boolean;
    inputClear?: boolean;
}
export declare function isSummary(value: unknown): value is ResumeSummary;
export declare function isDeterministicUnreadable(error: unknown): boolean;
/** The cached negative verdict's user-invisible payload. */
export interface CachedUnreadable {
    /** Host error name, so a repeat read re-raises the same class. */
    name: string;
    /** Host error message, preserved verbatim for diagnostics. */
    message: string;
    /** Session format generation the refusal was observed under. */
    formatVersion: number;
}
export declare function isCachedUnreadable(value: unknown): value is CachedUnreadable;
/**
 * Re-raise a cached deterministic refusal with the SAME error name and message
 * the host produced, so every existing failure path (picker row stays visible
 * and unopenable; the real error is logged) behaves identically.
 */
export declare function reanchorUnreadable(cached: CachedUnreadable, path: string): Error;
export declare function liveBlank(ctx: Context, session: Session): boolean | undefined;
export declare function storedBlank(ctx: Context, data: ReadonlySessionData): boolean | undefined;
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
    readonly closure: ReadonlyArray<{
        path: string;
        revision: string;
    }>;
    /**
     * The enumerated session directory and its physical revision: a
     * `session.vN.jsonl(.zstd)` published for this id between enumeration and
     * the read bumps the directory revision, which leaves the read unbound
     * instead of stamping the newer bytes under the older key.
     */
    readonly dir?: {
        path: string;
        revision: string;
    };
}
export declare function matchesPhysicalRevision(path: string, proof: PhysicalReadProof): Promise<boolean>;
export declare function inputIsClear(ctx: Context, data: ReadonlySessionData, events: readonly SessionEvent[], hasSurface?: boolean): boolean | undefined;
type PickerLog = Pick<ResumeSummary, 'blank' | 'inputClear'> & {
    events: readonly SessionEvent[];
    inheritedEventCount?: number;
    revision?: string;
};
export declare function readValidatedLog(ctx: Context, sessionId: SessionId, signal?: AbortSignal): Promise<{
    log: import("@deepseek-ai/dsh-session").CheckSessionLogResult;
    hasSurface: boolean;
}>;
export declare function observePickerSession<T>(ctx: Context, id: SessionId, signal: AbortSignal | undefined, read: (observation: SessionObservation) => T | Promise<T>): Promise<T>;
export declare function readPickerLog(ctx: Context, id: string, record: PersistedSessionRecord, signal?: AbortSignal, proof?: PhysicalReadProof): Promise<PickerLog>;
/** Startup and the picker share one fold and one cache. Search text stays
 * in the open panel only. A warm summary can defer that text until search. */
export declare function pickerReaders(ctx: Context, catalog: SessionCatalog, opened: CatalogSnapshot, note: (id: string, summary: ResumeSummary, facts?: readonly ShellSearchFact[], record?: PersistedSessionRecord) => void): Pick<PickerGatherOptions, 'listPersisted' | 'listLive' | 'foldPersisted'>;
export {};
