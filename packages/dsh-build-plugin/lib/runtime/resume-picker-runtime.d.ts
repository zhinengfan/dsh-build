import { ResumePrewarm } from './resume-prewarm.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { type JsonValue, type PresentationEvent, type PickerSession, type TuiAction } from '../types.js';
import { type PersistedSessionRecord, type SessionListOrder } from '../session-picker.js';
import { type ShellSearchFacts, type ResumeSearchItem, type ShellSearchFact } from './resume-search.js';
import { type RuntimeState } from './state.js';
/** Caller-supplied feedback shown inside the Resume picker. */
export type ResumeNotice = string | undefined;
/** One open picker. Mutations and light refreshes use its last published rows. */
export interface ResumePickerSnapshot {
    /** The first frame's revision of this open; re-pushes keep it. */
    snapshotId: number;
    /** Action/search token within this life: open + user action re-pushes advance
     *  it; background (light/full) refreshes deliberately do not. */
    revision: number;
    /** Read-only action checks are cancelled on close, reset or replacement. */
    actionReads: AbortController;
    /**
     * Frozen sibling order of this open: every re-push rebuilds
     * the pinned section from the current host pin set and the normal forest from
     * these open-time paths — background activity cannot reorder, and unpinning
     * returns a row to its open-time place instead of a fresh neighbourhood.
     * A presentation cache for this one open only; released with the life.
     */
    listOrder: SessionListOrder;
    /** Host pin order read for the latest frame (fail-open fallback + stamping). */
    pinOrder: readonly string[];
    /** Host archive set read for the latest frame (fail-open fallback). */
    archivedIds: readonly string[];
    /**
     * The candidate rows of the latest frame (gather output, before presentation
     * fields). A degraded sync keeps these rows instead of reading a failed read
     * as "every session vanished" (N: 数据可用性).
     */
    lastCandidates: PickerSession[];
    /** Frame-freshness token of the latest applied frame (late-frame rejection). */
    frameRevision: number;
    /**
     * Action re-push generation + in-flight count (A). Action
     * re-pushes get priority: a background (light/full) build that started before
     * an action, or while one is in flight, is dropped instead of overwriting the
     * action's host-truth frame. Counters live on the open life (no extra state).
     */
    actionEpoch: number;
    actionBuilds: number;
    /**
     * The exact rows of the latest pushed frame. One presentation projection
     * cache for the open life: the 1s light refresh patches these rows in place
     * (title/unread/running/waiting) instead of re-reading every Session Log.
     * Never a message authority and never written back.
     */
    lastRows: PickerSession[];
    /** Latest pushed payload minus `notice`; light frames reuse its static
     *  scope/timezone fields and replace only `sessions`/`frameRevision`. */
    lastPayload: Record<string, JsonValue> | undefined;
    /**
     * Last known per-session eligible-activity seq (gather result + the max seq
     * of every delivered activity batch while open). Unread is recomputed from
     * this and `lastSeenSeq` without touching disk.
     */
    activitySeq: Map<string, number>;
    /** Signature of the row fields a light refresh may change (skip no-op frames). */
    lightSignature: string | undefined;
    /** Shell search facts already available for this open. Snapshot hits with
     * shell history load the corresponding events on the first search. */
    shellSearchFacts: Map<string, readonly ShellSearchFact[]>;
    pendingShellReads: Set<string>;
    /**
     * Unit 5A: the read-only hover pre-warm for this open, plus the record each
     * frame enumerated so a hover knows the exact physical generation.
     */
    prewarm: ResumePrewarm;
    records: ReadonlyMap<string, PersistedSessionRecord>;
    remaining?: AbortController;
    /**
     * On-demand lazy load: the deferred full-corpus read of this open.
     * NOT started at frame time — `requestResumePickerLoadAll` runs it when Rust
     * first lands on `全部`/`已归档` (`resume-load-all`). Cleared with the load
     * state on every non-fresh rebuild (that rebuild reads every row anyway); a
     * FAILED load keeps it attached so a re-entry can retry.
     */
    loadRemaining?: (signal: AbortSignal) => Promise<void>;
    /** Set by close/apply/reset; a destroyed life accepts nothing further. */
    destroyed: boolean;
}
/** The live (non-destroyed) snapshot for this state, if one is registered. */
export declare function liveResumeSnapshot(state: RuntimeState): ResumePickerSnapshot | undefined;
/**
 * Whether this state ever registered a `/resume` life, including one already
 * closed/applied (destroyed). Callers that only have a revision token (e.g.
 * `resume-search`) use it to reject requests after close while keeping the
 * legacy "no registered life" path for old generators/tests.
 */
export declare function resumePickerLifeRegistered(state: RuntimeState): boolean;
/**
 * End one open life (close / apply / reset all destroy it): the
 * presentation snapshot is released, the in-flight search is aborted and its
 * receipt slot cleared (late `resume_search_results` then fail the
 * `(query, revision)` currency check), and every later re-push/late mutation
 * is refused by {@link pushResumePicker} / {@link mutateSessionFromPicker}.
 * Idempotent; no session, preference or host-entity state is touched.
 */
export declare function releaseResumeSnapshot(state: RuntimeState): void;
/** Build the initial Resume picker control event. */
export declare function buildResumePickerControlEvent(ctx: Context, state: RuntimeState, notice?: ResumeNotice, logger?: Logger): Promise<PresentationEvent>;
/**
 * The record map a frame carries. A background/prepared rebuild that reused
 * the corpus listing has no fresh enumeration, so it must INHERIT the previous
 * frame's records instead of replacing them with an empty map.
 * Exported for the regression test.
 */
export declare function recordsForFrame(prepared: {
    records?: ReadonlyMap<string, PersistedSessionRecord>;
} | undefined, enumerated: readonly PersistedSessionRecord[] | undefined): Map<string, PersistedSessionRecord>;
/**
 * On-demand lazy `全部`/`已归档`: run this open's deferred full-corpus load.
 * Rust emits `resume-load-all` when the picker first sits on an unfiltered
 * location while rows are still loading, so a repeated request during a load
 * or after completion changes nothing. A FAILED load releases the request and
 * keeps the deferred load attached, so re-entering an unfiltered location
 * retries it: the visible state transitions `failed -> loading` first, and a
 * second failure ends with `failed` again.
 */
export declare function requestResumePickerLoadAll(state: RuntimeState, logger: Logger, action: {
    snapshotId?: unknown;
    revision?: unknown;
}): Promise<void>;
/**
 * Start (or refresh) the per-open watch. Idempotent; the timer is unref'd so it
 * never keeps the process alive. The watch belongs to one modal life: closing,
 * applying, a session reset and teardown all release it via
 * {@link releaseResumeSnapshot} / {@link stopResumePickerWatch}.
 */
export declare function ensureResumePickerWatch(ctx: Context, state: RuntimeState, logger: Logger,
/** Store stamp **used by the accepted frame**; never a fresh re-read. */
storeStamp?: string): void;
/** Stop the watch (close/apply/reset/teardown). Idempotent. */
export declare function stopResumePickerWatch(state: RuntimeState): void;
/**
 * Build one **full** refresh frame for the current open (no push). Exported for
 * tests; the watch uses it only on a host store change.
 */
export declare function buildResumePickerRefreshEvent(ctx: Context, state: RuntimeState): Promise<PresentationEvent | undefined>;
/**
 * Record the eligible-activity seq tags of one delivered projection batch for
 * the open picker. O(batch) and disk-free: the 1s light refresh turns these into
 * `!` badges. Background sessions count too (their unread must light up).
 */
export declare function noteResumePickerActivity(state: RuntimeState, sessionId: string, activitySeqs: readonly number[]): void;
/**
 * Unit 5A: the cursor settled on `sessionId` inside the open `/resume` life.
 * Debounces, then opens the log READ-ONLY so the following Enter finds it
 * decoded. Everything here is best-effort: an unknown/archived/draft row, a
 * closed life or a non-JSONL backend simply does nothing.
 */
export declare function noteResumePickerHover(state: RuntimeState, sessionId: string | undefined): void;
/**
 * Build one **light** refresh frame (no push, no Session Log reads): patch the
 * last pushed rows with live titles, activity-based unread and host running/
 * waiting status. Returns `undefined` when nothing a user can see changed.
 * Exported for tests.
 */
export declare function buildResumePickerLightEvent(ctx: Context, state: RuntimeState): Promise<PresentationEvent | undefined>;
/**
 * 回推一帧 `resume_search_results`（控制事件；只在 TUI 就绪且未销毁时发）。
 * `items` 只注解 Rust 已持有的行（未知 id 由 Rust 丢弃），`building`/`error`
 * 是两段状态位：前者渲染 loading，后者给一句中性说明并让本地标题过滤兜底。
 */
export declare function pushResumeSearchResults(state: RuntimeState, payload: {
    query: string;
    revision: number;
    sourceFrameRevision?: number;
    items: ResumeSearchItem[];
    building?: boolean;
    error?: string;
}): void;
/**
 * 官方全文搜索一趟。语义与降级：
 *
 * - `ctx.sessionQuery.searchSessions({ query, limit }, { signal })` 是官方
 *   opt-in 面（我们的 bundle patch 把它从 `openAt: never` 打开成
 *   `first-search` + durable path）；命中压成 `{ sessionId, snippet }`；
 * - 结果必须与当前 (query, revision) 同源，否则丢弃（面板已重推/查询已换）；
 * - 任何失败（服务缺失、搜索被禁用、后端报错、abort）→ 回一帧带 `error` 的
 *   空结果：Rust 继续用本地标题过滤，绝不因为搜索坏了让列表消失。
 */
export declare function runResumeSearch(ctx: Context, state: RuntimeState, logger: Logger, query: string, revision: number, signal: AbortSignal, shellFacts?: ShellSearchFacts | undefined): Promise<void>;
declare const mutationKinds: {
    readonly 'resume-archive': "archive";
    readonly 'resume-unarchive': "unarchive";
    readonly 'resume-pin': "pin";
    readonly 'resume-unpin': "unpin";
    readonly 'resume-toggle-pin': "toggle";
};
type ResumeMutation = Extract<TuiAction, {
    type: keyof typeof mutationKinds;
}>;
/** Check the published frame, then the current host verdict. */
export declare function mutateSessionFromPicker(ctx: Context, state: RuntimeState, logger: Logger, action: ResumeMutation): Promise<void>;
/**
 * resume 守卫的 live 接线。把 RuntimeState/ctx 折成纯数据
 * 交给 `evaluateResumeGuard`（合同见 src/runtime/resume-guard.ts）；返回
 * null = 可恢复，否则为第一条未满足守卫的中性提示文案。jobs 读取失败按
 * fail-open 处理（与 status_snapshot 的 runningTasks 降级一致，不因读面
 * 缺失永久锁死 /resume）。
 *
 * 忙态臂（running/durable/jobs/approval/question）已退役 —— 下面
 * 的忙态输入仍照算（接口字段完整 + 冷恢复判据 `durableTurnBlocksSwitch`
 * 仍被切换/队列读面复用），但守卫不再据它们拒绝；拒绝臂只剩
 * transition/shell/queue。`/new`（`newSessionFromCommand` →
 * `switchIntoSession(undefined)`）走同一条守卫，同批放开（规格 §9 推定
 * 读法，只列不选）。
 */
export declare function resumeGuardHint(ctx: Context, state: RuntimeState): string | null;
export {};
