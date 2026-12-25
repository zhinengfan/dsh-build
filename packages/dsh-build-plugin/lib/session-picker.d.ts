import { type PickerSession } from './types.js';
export type PickerHeader = {
    id: string;
    cwd?: string;
    createdAt?: number;
    parentSession?: string;
    /** Host subagent edge classification; drives the one-time-child exclusion. */
    origin?: import('@deepseek-ai/dsh-session/types').SessionOrigin;
};
/** The host lists nested headers. The gatherer also accepts plain headers. */
export type PersistedSessionRecord = {
    /** Present on the official snapshot record. */
    header?: PickerHeader;
    /** Opaque backend revision token. */
    revision?: string;
    /** Artifact size in bytes (unused by the picker). */
    sizeBytes?: number;
    location?: {
        kind: string;
        path?: string;
    };
    formatStatus?: 'current' | 'migration-required';
} & Partial<PickerHeader>;
/**
 * Unwrap one persisted list entry into its header (flattened entries pass
 * through). Returns `undefined` for a record carrying no usable header — the
 * caller treats that exactly like an absent row, never as a phantom one.
 */
export declare function persistedHeaderOf(record: PersistedSessionRecord): PickerHeader | undefined;
/** Every input the picker gather reads (see `gatherPickerSnapshot`). */
export interface PickerGatherOptions {
    signal?: AbortSignal;
    listPersisted?: () => Promise<readonly PersistedSessionRecord[] | undefined>;
    listLive?: () => readonly {
        header: PickerHeader;
        summarize(): PickerLogFold;
    }[];
    foldPersisted?: (id: string, record: PersistedSessionRecord, signal?: AbortSignal) => Promise<PickerLogFold>;
    foreground?: (rows: PickerSession[]) => Promise<ReadonlySet<string> | undefined>;
    /**
     * The registry-global archive set (`ctx.workspaceRegistry.archivedSessionIds`).
     * Absent = the archive surface is unavailable, so no row is marked archived
     * (fail-open: never hide a row on a failed registry read).
     */
    archivedSessionIds?: Iterable<string>;
    /**
     * The registry-global pin set (`ctx.workspaceRegistry.pinnedSessionIds`).
     * Same fail-open contract as `archivedSessionIds`: an unavailable pin
     * surface marks nothing (a badge-less list, never a broken one).
     */
    pinnedSessionIds?: Iterable<string>;
    /** Direct source ids recorded by dsh-build for /resume. Host header lineage wins. */
    forkSources?: ReadonlyMap<string, string>;
    /**
     * Read-filter for the detached fold: a row this returns `false` for is left
     * unfolded (`title`/`draft`/`lastEventTime` stay `undefined`).
     */
    shouldRead?: (row: PickerSession, record: PersistedSessionRecord | undefined) => boolean;
}
/** One gather, including the facts a metadata cleanup needs. */
export interface PickerGatherResult {
    /** Deduplicated candidates. Listing and startup apply their own order. */
    sessions: PickerSession[];
    /**
     * Every session id the sources reported this sync, BEFORE the candidate
     * filters (one-shot subagents included). These sessions still exist, so their
     * `sessionList` entries must never be pruned as "absent".
     */
    sessionIds: ReadonlySet<string>;
    /**
     * True only when the persistence seam was configured AND `list()` resolved
     * without throwing. A thrown list is swallowed to degrade to live rows, so
     * without this flag a failed sync would read as "every persisted session is
     * gone" — the exact input that must never trigger a delete.
     */
    complete: boolean;
    /**
     * The persistence seam WAS configured but this sync is not trustworthy (the
     * list threw, or a record could not be unwrapped). A row missing from a
     * degraded sync proves nothing: an open panel keeps the rows it last saw
     * instead of reading the failure as "they are all gone".
     */
    degraded: boolean;
}
/** Gather live and persisted rows by ID. The caller may reuse a validated
 * revision's fold for persisted rows. Live rows always use their current events. */
export declare function gatherPickerSnapshot(options: PickerGatherOptions): Promise<PickerGatherResult & {
    remaining?: (signal: AbortSignal) => Promise<PickerGatherResult>;
}>;
/** Host classification and presentation fields from the same read. */
export interface PickerLogFold {
    title?: string;
    /** DSH sessionListMetadata.blank. Unknown is never a draft. */
    blank?: boolean;
    /** `max(event.time)` (Unix epoch ms) over the log; absent when none carries one. */
    lastEventTime?: number;
    /**
     * The `time` of the highest-`seq` ELIGIBLE activity event in this session's
     * OWN tail (`seq >= inheritedEventCount`) — the picker row's "recent message
     * activity" and THE display-order key. Absent when the log carries no
     * eligible event or none carries a time; callers fall back to `createdAt`
     * for ordering.
     */
    lastActivityTime?: number;
}
/** Claim recency covers the entire log. Display activity uses the highest
 * eligible sequence owned by this branch, even when clocks moved backwards. */
export declare function foldPickerLog(events: readonly SessionEventLike[], { inheritedEventCount: prefix, blank }?: Pick<PickerLogFold, 'blank'> & {
    inheritedEventCount?: number;
}): PickerLogFold;
/**
 * The LRU key: last event time, falling back to the immutable header creation
 * time. The official persistence snapshot exposes `header/revision/sizeBytes`
 * only — no update time and (jsonl backend) no `eventCount` — so the log read
 * is the only source for recency.
 */
export declare function claimRecency(row: {
    lastEventTime?: number;
    createdAt?: number;
}): number;
/**
 * Claim order (LRU): least recently used first, `createdAt` fallback, then id.
 */
export declare function compareClaimOrder(a: PickerSession, b: PickerSession): number;
/** Shortlist only. The lease owner must recheck eligibility before restoration. */
export declare function claimCandidates<T extends PickerSession>(rows: readonly T[], cwd: string | undefined): T[];
/**
 * Inputs for the session-list payload assembly (`assembleSessionListRows`).
 *
 * All three are fail-open: an absent pin order builds the section in candidate
 * order (or drops it when nothing is marked), an absent/broken `lastOpenedAt`
 * map only costs the initial-cursor key, and an absent frozen `order` means
 * "this frame is the opening frame" — the order is then frozen from these rows.
 */
export interface SessionListAssemblyOptions {
    /**
     * Host pin getter order (`ctx.workspaceRegistry.pinnedSessionIds` array —
     * most recently pinned FIRST). The pinned section reproduces this order
     * verbatim: the host owns pin order, offers no reorder, and re-pinning must
     * not move a row, so nothing here may re-sort the section.
     */
    pinnedSessionIdOrder?: readonly string[];
    /** User-layer `lastOpenedAt` preferences (`readSessionList`), by session id. */
    lastOpenedAt?: Readonly<Record<string, number>>;
    /**
     * The frozen sibling order of the **current open** (see
     * {@link freezeSessionListOrder}). Every re-push of one open must pass it:
     * rows then keep the places they had when the panel opened, so unpinning
     * returns to the open-time position instead of a freshly computed
     * neighbourhood, and an activity change cannot move anything.
     */
    order?: SessionListOrder;
}
/**
 * The frozen view order of ONE `/resume` open — the single ordering authority
 * for the whole life of that open.
 *
 * The candidate set is ordered ONCE, when the panel opens, by message activity
 * at that moment (subtree `max(lastActivityTime ?? createdAt)` descending, id
 * tie-break). Every row gets a **sibling path** — its index in the root group,
 * then its index in its parent's group, and so on — i.e. the DFS pre-order of
 * that forest. Pinned rows are included: they leave the normal tree while
 * pinned but must still own a place to return to.
 *
 * A re-push never re-sorts. It rebuilds the pinned section from the current host
 * pin set and rebuilds the normal forest from the rows that are not pinned now,
 * ordering each sibling group by these frozen paths (lexicographic = DFS
 * pre-order). Two consequences are the point of the model:
 *
 * - `Ctrl+T` is reversible: unpin puts the row back at its OPEN-TIME place, not
 *   at a neighbourhood recomputed from the activity of the moment;
 * - the tree stays continuous and correct: a child whose parent is pinned no
 *   longer anchors to it (parent demoted out of the pool) and rises to a root
 *   instead of splitting the forest, and the remaining siblings stay adjacent.
 *
 * A session that appears while the panel is open joins the END of its parent's
 * sibling group ({@link resolvePaths}) **once**, and that placement is carried in
 * this model (§ `path`): a newcomer that is already on screen never moves again
 * while the panel lives, however many sessions arrive afterwards or however the
 * gather order happens to change. A row that temporarily disappears keeps its
 * slot. This is a view cache for that one open only — the caller stores only the
 * model of an ACCEPTED frame — never persisted, never a session/message
 * authority.
 */
export interface SessionListOrder {
    /**
     * Sibling path (root index, then each descendant index) by session id:
     * frozen at open for the sessions that existed then, appended once when a
     * session is first seen later in the same open.
     */
    readonly path: ReadonlyMap<string, readonly number[]>;
}
/**
 * Freeze the sibling order of one open from the candidate set. THE only place
 * the activity comparator decides a position; every later re-push of this open
 * only replays these paths.
 */
export declare function freezeSessionListOrder(rows: readonly PickerSession[]): SessionListOrder;
/**
 * `/resume` 载荷的展示序组装点 —— THE single ordering point for the session-list
 * payload（Rust parses the payload order verbatim）。总次序：**置顶段（平铺，
 * 宿主 pin getter 原序 —— 手动置顶优先）→ 其余全部行组成的一棵树（DFS 先序）**。
 * 草稿与普通会话同一时间规则，归档行不单独成段（归档是 Rust 的本地滤镜）；
 * 旧置顶草稿保留宿主标记，归档行不参与置顶排序。
 *
 * **一次打开 = 一份冻结兄弟序**（用户批准）：打开时
 * `options.order` 缺席，由当时的消息活动冻结一次（`freezeSessionListOrder`）；
 * 其后同一打开的每次重推都带同一份冻结序 —— 置顶段按**当前**宿主 pin 集重建，
 * 普通森林按冻结兄弟序重建。于是：后台活动不重排；取消置顶回到打开时那条
 * 会话的普通树位置（不是按取消时的活动重算的 fresh 邻域）；父行置顶时未置顶
 * 子行升根、其余兄弟仍连续；树始终连续正确（depth/parent/childCount 按实际
 * 呈现重算，不是把旧扁平序里的置顶项过滤掉）。
 *
 * 排序权属只有这一处（Rust 按载荷序展示，不持有第二套排序）；切换会话本身
 * 不参与排序（`lastOpenedAt` 只供初始光标）。
 *
 * Pure: input rows are never mutated (every emitted row is a fresh object);
 * classification markers (`draft`/`pinned`/`archived`) ride on the rows so the
 * Rust local filters stay stable filters.
 *
 * A session first seen after the open gets its sibling slot **here, once**, and
 * the returned `order` carries it: pass that model to the next re-push (the
 * caller stores it only for an accepted frame), otherwise a later arrival would
 * re-derive slots from the fresh gather order and shove the earlier newcomer
 * around.
 */
export declare function assembleSessionListRowsWithOrder(rows: readonly PickerSession[], options?: SessionListAssemblyOptions): {
    rows: PickerSession[];
    order: SessionListOrder;
};
/** Row-only face of {@link assembleSessionListRowsWithOrder} (one-shot assembly). */
export declare function assembleSessionListRows(rows: readonly PickerSession[], options?: SessionListAssemblyOptions): PickerSession[];
interface SessionEventLike {
    /** Per-session monotonic log offset (the ordering authority inside one log). */
    seq?: unknown;
    type?: unknown;
    data?: unknown;
    /** Envelope append time (Unix epoch ms). */
    time?: unknown;
}
export declare function latestSessionTitle(events: readonly SessionEventLike[] | undefined): string | undefined;
export {};
