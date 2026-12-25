import { liveBlank, observePickerSession, pickerReaders, readValidatedLog, storedBlank } from './resume-summary.js';
import { catalogOf, type CatalogSnapshot } from './session-catalog.js';
import { ResumePrewarm, type PrewarmTarget } from './resume-prewarm.js';
import { projectionFor } from './submission-queue.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { SessionId } from '@deepseek-ai/dsh-session';
import {
  RESYNC_CONTROL_SEQ,
  type JsonValue,
  type PresentationEvent,
  type PickerSession,
  type TuiAction,
} from '../types.js';
import { t } from '../i18n.js';
import {
  assembleSessionListRowsWithOrder,
  freezeSessionListOrder,
  gatherPickerSnapshot,
  type PersistedSessionRecord,
  type SessionListOrder,
} from '../session-picker.js';
import { RepoIdentityResolver } from './repo-identity.js';
import { applyResumeLocation, projectTreeIds, resolveResumeScopes, resumeGitFacts, type ResumeScopeSummary } from './resume-scope.js';
import { RUNNING_JOB_STATUSES, type JobsLike } from './snapshot.js';
import { durableTurnBlocksSwitch, evaluateResumeGuard } from './resume-guard.js';
import {
  isCurrentResumeSearch,
  mergeShellSearchHits,
  toResumeSearchItems,
  type ShellSearchFacts,
  type ResumeSearchItem,
  shellSearchFactsOf,
  type ShellSearchFact,
} from './resume-search.js';
import {
  currentLiveEntryOf,
  currentSessionCwdOf,
  currentSessionIdOf,
  type ResumePickerWatch,
  type RuntimeState,
} from './state.js';
import {
  applySessionListBadges,
  archivedSessionIdsOf,
  perSessionLiveStatus,
  pinnedSessionIdsOf,
  pinnedSessionIdOrderOf,
  sessionRunningSessionIds,
  sessionWaitingSessionIds,
} from './session-badges.js';
import { pushControlNew } from './window-control.js';

const RESUME_SEARCH_LIMIT = 50;

/**
 * 自动翻页的总量上限：官方搜索按页返回（`nextCursor`），宿主替 Rust 把页翻完
 * —— 结果帧因此始终是**一帧完整结果**（stale 丢弃逻辑只有 (query, revision)
 * 一对坐标），上限只用来兜住「匹配上千条」的病态语料（250 条足够填满选择器，
 * 再多也无法一屏消费完）。
 */

const RESUME_SEARCH_MAX_ITEMS = 250;

/** Caller-supplied feedback shown inside the Resume picker. */
export type ResumeNotice = string | undefined;

/** 进程内仓库身份缓存（TTL 60s；按 cwd 去重、8 路并发、2s soft deadline）。 */
const resumeRepoResolver = new RepoIdentityResolver();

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

const resumeSnapshots = new WeakMap<RuntimeState, ResumePickerSnapshot>();

/** The live (non-destroyed) snapshot for this state, if one is registered. */
export function liveResumeSnapshot(state: RuntimeState): ResumePickerSnapshot | undefined {
  const snapshot = resumeSnapshots.get(state);
  return snapshot !== undefined && !snapshot.destroyed ? snapshot : undefined;
}

/**
 * Whether this state ever registered a `/resume` life, including one already
 * closed/applied (destroyed). Callers that only have a revision token (e.g.
 * `resume-search`) use it to reject requests after close while keeping the
 * legacy "no registered life" path for old generators/tests.
 */
export function resumePickerLifeRegistered(state: RuntimeState): boolean {
  return resumeSnapshots.has(state);
}

/**
 * End one open life (close / apply / reset all destroy it): the
 * presentation snapshot is released, the in-flight search is aborted and its
 * receipt slot cleared (late `resume_search_results` then fail the
 * `(query, revision)` currency check), and every later re-push/late mutation
 * is refused by {@link pushResumePicker} / {@link mutateSessionFromPicker}.
 * Idempotent; no session, preference or host-entity state is touched.
 */
export function releaseResumeSnapshot(state: RuntimeState): void {
  const snapshot = resumeSnapshots.get(state);
  if (snapshot === undefined || snapshot.destroyed) return;
  snapshot.destroyed = true;
  snapshot.actionReads.abort();
  snapshot.prewarm.cancel();
  snapshot.remaining?.abort();
  state.resumeSearch?.controller.abort();
  state.resumeSearch = null;
  stopResumePickerWatch(state);
}

/** Build the initial Resume picker control event. */

export async function buildResumePickerControlEvent(
  ctx: Context,
  state: RuntimeState,
  notice?: ResumeNotice,
  logger?: Logger,
): Promise<PresentationEvent> {
  const event = await buildResumePickerFrame(ctx, state, notice, undefined, logger);
  if (event === undefined) {
    throw new Error('resume picker open returned no frame');
  }
  return event;
}

/**
 * The record map a frame carries. A background/prepared rebuild that reused
 * the corpus listing has no fresh enumeration, so it must INHERIT the previous
 * frame's records instead of replacing them with an empty map.
 * Exported for the regression test.
 */
export function recordsForFrame(
  prepared: { records?: ReadonlyMap<string, PersistedSessionRecord> } | undefined,
  enumerated: readonly PersistedSessionRecord[] | undefined,
): Map<string, PersistedSessionRecord> {
  const records = new Map<string, PersistedSessionRecord>(prepared?.records ?? []);
  for (const record of enumerated ?? []) {
    const id = record.header?.id;
    if (typeof id === 'string' && id.length > 0) records.set(id, record);
  }
  return records;
}

interface PreparedResumeRows {  gather: Awaited<ReturnType<typeof gatherPickerSnapshot>>;
  scope: ResumeScopeSummary;
  activity: Map<string, number>;
  shellFacts: ResumePickerSnapshot['shellSearchFacts'];
  shellReads: ResumePickerSnapshot['pendingShellReads'];
  /**
   * The one physical corpus snapshot this open enumerated its rows from. The
   * continuation passes the SAME snapshot back, so its reads and keys never
   * mix with a newer open's scan.
   */
  snapshot: CatalogSnapshot | undefined;
  /**
   * The record map the previous frame proved. The background continuation
   * reuses this so its second build never overwrites `snapshot.records` with
   * an empty map.
   */
  records?: ReadonlyMap<string, PersistedSessionRecord>;
}

async function buildResumePickerFrame(
  ctx: Context,
  state: RuntimeState,
  notice?: ResumeNotice,
  refresh?: { life: ResumePickerSnapshot | undefined },
  logger?: Logger,
  prepared?: PreparedResumeRows,
): Promise<PresentationEvent | undefined> {
  // Snapshot of the open life at build start: the frame is dropped later if the
  // life ended or another push superseded it (token check in `pushResumePicker`),
  // so this read is the order we are allowed to carry forward.
  const previous = resumeSnapshots.get(state);
  // 令牌在**构建开始**预留（A：完成顺序不再决定谁新）：
  // - `myRevision`：打开/动作重推预留更高的动作/搜索令牌；后台刷新沿用当前值。
  // - `myFrame`：每次构建预留单调帧号；一个开始更早、完成更晚的旧帧会因
  //   frame 序号更低而被丢弃（TS 先拒、Rust 的 frameRevision 守卫兜底）。
  // - `isAction`：动作重推优先；后台构建在动作在飞/已开始时一律丢弃。
  const isAction = notice !== undefined;
  const fresh = refresh === undefined || previous === undefined || previous.destroyed;
  const actionEpochAtStart = previous?.actionEpoch ?? 0;
  // 后台帧沿用**最后一个已落地帧**的动作/搜索令牌（而不是 state 里的预留值）：
  // 一个动作构建失败/被丢弃时它的预留号不会经由后台帧突然生效，搜索结果的
  // (query, revision) 不会无故作废。
  const myRevision = fresh || isAction
    ? Math.max(state.resumePickerRevision ?? 0, previous?.revision ?? 0) + 1
    : (previous?.revision ?? state.resumePickerRevision ?? 0);
  if (fresh || isAction) state.resumePickerRevision = myRevision;
  if (refresh && !prepared) previous?.remaining?.abort();
  let myFrame = (state.resumePickerFrameRevision ?? 0) + 1;
  state.resumePickerFrameRevision = myFrame;
  const archivedSessionIds = archivedSessionIdsOf(ctx);
  const pinnedSessionIds = pinnedSessionIdsOf(ctx);
  const pinnedOrderRead = pinnedSessionIdOrderOf(ctx);
  // 数据可用性（N: 部分/失败读取）：getter 读不到**不是**「空集」——沿用本次
  // 打开最近一次可信的读面（上一帧实际使用的 pin 序/归档集）；只有连那份都
  // 没有（本次打开第一帧）才算「不知道」。getter 恢复后立即采用新值，过期
  // 缓存不会变成新的权威。
  const pinnedOrder = pinnedOrderRead ?? (fresh ? [] : previous?.pinOrder ?? []);
  const trustedPinnedIds = pinnedSessionIds
    ?? (pinnedOrderRead === undefined && !fresh && previous !== undefined
      ? new Set(previous.pinOrder)
      : undefined);
  const trustedArchivedIds = archivedSessionIds
    ?? (fresh || previous === undefined ? undefined : new Set(previous.archivedIds));
  const archivedNow = trustedArchivedIds === undefined ? [] : [...trustedArchivedIds].sort();
  const activitySeqBySession = prepared?.activity ?? new Map<string, number>();
  const shellSearchFacts = prepared?.shellFacts ?? new Map<string, readonly ShellSearchFact[]>();
  const pendingShellReads: ResumePickerSnapshot['pendingShellReads'] = prepared?.shellReads ?? new Set();
  const catalog = catalogOf(state);
  const opened = prepared?.snapshot ?? await catalog.openSnapshot(ctx.get('sessionPersistence'));
  const enumerated = opened.records;
  const sessionList = currentLiveEntryOf(state)?.configStore?.readSessionList() ?? {};
  const forkSources = new Map<string, string>();
  for (const [id, entry] of Object.entries(sessionList)) {
    if (entry.forkSourceId !== undefined) forkSources.set(id, entry.forkSourceId);
  }
  // One record per row this frame enumerated: the hover pre-warm needs the
  // exact physical generation the frame proved.
  const recordById = recordsForFrame(prepared, enumerated);
  const prewarm = previous?.destroyed !== true && previous !== undefined
    ? previous.prewarm
    : new ResumePrewarm(ctx);
  let scope = prepared?.scope;
  let gather = prepared?.gather ?? await gatherPickerSnapshot({
    foreground: async rows => {
      // Every distinct directory must be classified before claiming the project
      // is complete. Individual Git probes retain their timeout.
      const resolved = await resolveResumeScopes({
        rows, currentCwd: currentSessionCwdOf(state), resolver: resumeRepoResolver, deadlineMs: null, phase: 'roots',
      });
      scope = resolved;
      rows.forEach((row, i) => applyResumeLocation(row, resolved.locations[i]!));
      // A caller requesting a single frame without a publisher gets all rows.
      return fresh && logger && scope.projectScopeAvailable ? projectTreeIds(rows) : undefined;
    },
    forkSources,
    ...pickerReaders(ctx, catalog, opened, (id, summary, facts, record) => {
      activitySeqBySession.set(id, summary.activitySeq);
      if (facts?.length) shellSearchFacts.set(id, facts);
      else if (summary.hasShell && record) pendingShellReads.add(id);
    }),
    ...(trustedArchivedIds === undefined ? {} : { archivedSessionIds: trustedArchivedIds }),
    ...(trustedPinnedIds === undefined ? {} : { pinnedSessionIds: trustedPinnedIds }),
  });
  if (!scope) throw new Error('Missing resume scope');
  const hasDeferredDetails = fresh && logger && scope.projectScopeAvailable && gather.sessions.some(
    row => row.worktreePath && !row.inCurrentProject && !row.inCurrentWorktree,
  );
  if (hasDeferredDetails && !gather.remaining) {
    // Foreign relatives may already have been folded for their project's tree.
    // Their branch details still belong to the second frame.
    const inventory = gather;
    gather = { ...inventory, complete: false, remaining: async () => inventory };
  }
  const detailRows = gather.sessions.filter(row => row.worktreePath && row.cwd
    && (!gather.remaining || row.inCurrentProject || row.inCurrentWorktree));
  if (detailRows.length) {
    const details = await resumeRepoResolver.resolveMany(
      detailRows.map(row => row.cwd!.trim()), null, 'details', prepared ? previous?.remaining?.signal : undefined,
    );
    for (const row of detailRows) Object.assign(row, resumeGitFacts(details.get(row.cwd!.trim())));
  }
  // Frame 1 (and every non-prepared re-push) persists what this pass computed.
  // The flush merges onto the whole catalog: entries of projects not visited
  // here are never dropped; only a complete full-corpus pass may prune.
  if (!prepared) await catalog.flush();
  let candidates = gather.sessions;
  if (prepared) {
    candidates = candidates.map(row => {
      const { pinned: _pinned, archived: _archived, ...candidate } = row;
      return { ...candidate,
        ...(trustedPinnedIds?.has(row.sessionId) ? { pinned: true } : {}),
        ...(trustedArchivedIds?.has(row.sessionId) ? { archived: true } : {}),
      };
    });
  }
  // 部分/失败的持久化同步证明不了任何行消失：沿用上一帧看到的那些行，绝不让
  // 一次读失败把整表删空（那会把「读不到」变成「都删了」的权威）。完整同步
  // （`gather.complete`）或本次新打开照常收敛；新行按 gather 序接在尾部。
  if (!fresh && gather.degraded && previous !== undefined) {
    const present = new Set(candidates.map((row) => row.sessionId));
    const retained = previous.lastCandidates.filter((row) => !present.has(row.sessionId));
    if (retained.length > 0) candidates = [...candidates, ...retained.map((row) => ({ ...row }))];
  }
  // 近似清理（裁「时间戳近似」）：只在**完整**列表
  // 同步（persistence.list 成功）且宿主 pin/archive 两个读面都可用时触发 ——
  // 部分/失败同步会把仍然存在的条目读成「缺席」；pin 不可知就算不出 90 天窗口
  // （误按 30 天删置顶项）；archive 不可知就无法核对「缺席条目是否属于归档」，
  // 删除不可逆，本轮宁可不删。
  // 现行后端把归档行也列在 list() 里，但那是实现事实，不作为删除前提。
  // 清理走同一串行写尾，异步排队、fail-open，绝不阻塞面板打开或降级成不完整的列表。
  if (gather.complete && pinnedSessionIds !== undefined && archivedSessionIds !== undefined) {
    const store = currentLiveEntryOf(state)?.configStore ?? null;
    if (store != null && typeof store.pruneSessionList === 'function') {
      void store.pruneSessionList({
        presentSessionIds: gather.sessionIds,
        pinnedSessionIds,
        ...(archivedSessionIds === undefined ? {} : { archivedSessionIds }),
      }).catch(() => {});
    }
  }
  // 用户改定（取代 「当前会话不参与可切换候选」的**呈现**
  // 要求）：当前会话就是原列表里的一行，层级/状态/搜索/滚动都与别的行同权。
  // 它在 Rust 侧渲染 `[当前]` 徽标与运行中的 `▶`；回车只在本地提示「已是当前
  // 会话」、不发起切换。**行进列表不等于它变成可切换/可归档目标**：切换守卫
  // （`switchIntoSession` 的 target === source）与归档守卫（当前行不能归档，
  // 见 archiveSessionFromPicker）原样保留。
  const currentId = currentSessionIdOf(state);
  // `/resume` 面板重设计：展示序在这一处算一次（打开快照）—— 手动置顶段 →
  // 其余全部行的一棵树（DFS 先序，兄弟按子树内最新消息活动时间降序，无消息
  // 回退 createdAt）。载荷序 = 展示序；Rust 原样采用，打开期间由快照序保持
  // 行序、只更新行内容。行上同时带 depth/childCount/treeParentId（树呈现）与
  // lastOpenedAt/subtreeLastOpenedAt（初始光标选取键，**不参与排序**）。
  // lastOpenedAt 读 用户层偏好，fail-open：读不到 → 行不带打开元数据。
  const lastOpenedAt: Record<string, number> = {};
  const lastSeenSeq: Record<string, number> = {};
  for (const [id, entry] of Object.entries(sessionList)) {
    const at = entry.lastOpenedAt;
    if (typeof at === 'number' && Number.isSafeInteger(at) && at >= 0) lastOpenedAt[id] = at;
    const seen = entry.lastSeenSeq;
    if (typeof seen === 'number' && Number.isSafeInteger(seen)) lastSeenSeq[id] = seen;
  }
  // 徽标投影：unread + 未读后代沿原谱系聚合到祖先 ——
  // 归档行不参与未读（不亮、不收计数、不计入下游）；缺游标视为已读（不亮，
  // fail-open）。纯函数，不改入参。
  // 展示序：置顶段（当前宿主 pin 序）+ 普通森林（**本次打开的冻结兄弟序**）。
  // 打开时冻结一次；其后每帧只按当前 pin 集重建置顶段、按冻结序重建森林 ——
  // 后台活动不重排，取消置顶回到打开时的普通树位置。Rust 按载荷序展示。
  // 打开后才出现的会话在这一步**一次性**取得兄弟位置，位置随 `assembled.order`
  // 回到寿命缓存（只在帧被接受后写，见下），所以后来再来的新行不会把它挤开。
  let listOrder: SessionListOrder;
  if (fresh || !previous) {
    listOrder = freezeSessionListOrder(candidates);
  } else if (previous.lastPayload?.remainingState) {
    // Interleave newly discovered trees using their activity, keeping the opening
    // activity of every tree already shown even if a store refresh reread its log.
    const opened = new Map(previous.lastCandidates.map(row => [row.sessionId, row]));
    listOrder = freezeSessionListOrder(candidates.map(row => opened.get(row.sessionId) ?? row));
  } else {
    listOrder = previous.listOrder;
  }
  const assembled = assembleSessionListRowsWithOrder(candidates, {
    pinnedSessionIdOrder: pinnedOrder,
    lastOpenedAt,
    order: listOrder,
  });
  const nextListOrder = assembled.order;
  const statusIds = assembled.rows.map(row => row.sessionId);
  const statusFrame = previous?.frameRevision;
  const runningIds = await sessionRunningSessionIds(ctx, statusIds);
  const mergedActivity = new Map<string, number>(
    !fresh && previous !== undefined ? previous.activitySeq : [],
  );
  for (const [id, seq] of activitySeqBySession) {
    mergedActivity.set(id, Math.max(mergedActivity.get(id) ?? -1, seq));
  }
  const latest = new Map(!fresh && previous ? previous.lastRows.map(row => [row.sessionId, row]) : []);
  const lightOvertook = !fresh && previous?.frameRevision !== statusFrame;
  if (!fresh) {
    if (prepared || lightOvertook) {
      for (const row of assembled.rows) {
        const title = latest.get(row.sessionId)?.title;
        if (title !== undefined) row.title = title;
      }
    }
    updateLiveMetadata(ctx, assembled.rows);
  }
  const rows = applySessionListBadges(assembled.rows, {
    activitySeq: mergedActivity,
    lastSeenSeq: seenCursors(state),
    ...(currentId === undefined ? {} : { currentSessionId: currentId }),
    ...(trustedArchivedIds === undefined ? {} : { archivedIds: trustedArchivedIds }),
  });

  // 位置归属与会话详情（当前项目 / 当前工作树 / 该行自己的 worktree·分支·
  // 状态）：按 cwd 去重后一次批量解析（缓存 + 8 路并发 + 2s soft deadline）；
  // 无法判定的行省略布尔值（缺省 = 未知），不伪造归属。当前 cwd 取当前会话
  // header.cwd（不是进程启动目录）。
  // 首次游标：第一次被列进列表的会话（缺 lastSeenSeq）
  // 必须把游标落成**当时**的 activitySeq（无合格活动的完整读卷 = -1 哨兵）
  // —— 否则「缺失 = 已读」会让它在新活动后永远不亮。读失败的行（无条目）
  // 不建立猜测水位；归档行不参与未读 → 不落。写走 的串行 mutate 尾，
  // 异步排队不阻塞面板；失败由存储层告警并 fail-open（徽标宁暗不假亮）。
  const seenStore = currentLiveEntryOf(state)?.configStore ?? null;
  if (seenStore && typeof seenStore.writeSessionSeenBatch === 'function') {
    const initial = new Map<string, number>();
    for (const row of rows) {
      if (row.archived === true) continue;
      if (Object.hasOwn(lastSeenSeq, row.sessionId)) continue;
      const baseline = activitySeqBySession.get(row.sessionId);
      if (baseline === undefined) continue;
      initial.set(row.sessionId, baseline);
    }
    if (initial.size) void seenStore.writeSessionSeenBatch(initial).catch(() => {});
  }
  // 运行/待确认状态（`▶`/`!`；running 改定，waiting
  // 补齐）：唯一计算 `perSessionLiveStatus` 的消费者① —— running
  // 取宿主第一方 `workspace/session-activity` 家族（turn/job/subagent/
  // schedule 合并瀑布）逐行查询合并结果**非空**；waiting 取
  // 按会话待确认表（挂起审批/提问非空）。查询 seam 缺失/抛错 → 该行 running
  // 缺。是否已有对话回合和后台活动是独立状态。
  const liveStatus = perSessionLiveStatus(statusIds, runningIds, sessionWaitingSessionIds(state));
  for (const row of rows) {
    const status = liveStatus.get(row.sessionId);
    const running = lightOvertook && latest.has(row.sessionId)
      ? latest.get(row.sessionId)?.running
      : status?.running;
    if (running) row.running = true;
    if (status?.waiting) row.waiting = true;
  }
  // Gathering awaits host reads. A close/reset or a new command open can end
  // this refresh's life during that window: never register or push its frame.
  if (refresh !== undefined && (
    state.disposed || !state.tuiReady || resumeSnapshots.get(state) !== refresh.life || previous?.destroyed === true
  )) return undefined;
  // 帧接受判定（A）：
  // - 已有开始更晚的帧落地（`life.frameRevision >= myFrame`）→ 本帧是旧内容；
  // - 后台构建遇到动作重推在飞或已开始（`actionBuilds > 0` / epoch 变化）→
  //   丢弃，等动作帧携带宿主真值；动作构建之间由 frameRevision 决定新旧，
  //   不因「更新的动作已开始」而丢弃（它可能失败，保留本帧的可见结果）。
  // 快照字段只在通过判定后写，被丢弃的帧不得改写轻量刷新基座。
  // A light update may finish while the final row statuses are read. Publish
  // this first complete inventory over it only while it still owns this open.
  if (prepared && (!previous?.remaining || previous.remaining.signal.aborted)) return undefined;
  if (!fresh && previous?.lastPayload?.remainingState && !gather.remaining) {
    myFrame = (state.resumePickerFrameRevision ?? 0) + 1;
    state.resumePickerFrameRevision = myFrame;
  }
  let snapshot: ResumePickerSnapshot;
  if (fresh) {
    if (state.resumePickerRevision !== myRevision) return undefined;
    previous?.remaining?.abort();
    previous?.actionReads.abort();
    snapshot = {
      snapshotId: myRevision,
      revision: myRevision,
      actionReads: new AbortController(),
      listOrder: nextListOrder,
      pinOrder: pinnedOrder,
      archivedIds: archivedNow,
      lastCandidates: candidates,
      frameRevision: myFrame,
      actionEpoch: 0,
      actionBuilds: 0,
      lastRows: [],
      lastPayload: undefined,
      activitySeq: new Map<string, number>(),
      lightSignature: undefined,
      shellSearchFacts,
      pendingShellReads,
      prewarm,
      records: recordById,
      destroyed: false,
    };
  } else {
    const life = previous!;
    if (life.frameRevision >= myFrame) return undefined;
    if (!isAction && (life.actionBuilds > 0 || life.actionEpoch !== actionEpochAtStart)) {
      return undefined;
    }
    snapshot = life;
    snapshot.remaining?.abort();
    delete snapshot.remaining;
    delete snapshot.loadRemaining;
    snapshot.revision = myRevision;
    snapshot.frameRevision = myFrame;
    // 只在帧被接受后写：被丢弃的构建不得把它的新会话位置变成缓存。
    snapshot.listOrder = nextListOrder;
    snapshot.pinOrder = pinnedOrder;
    snapshot.archivedIds = archivedNow;
    snapshot.lastCandidates = candidates;
    snapshot.shellSearchFacts = shellSearchFacts;
    snapshot.pendingShellReads = pendingShellReads;
    snapshot.records = recordById;
  }
  // 打开寿命登记（snapshotId = 本次打开第一帧的 revision，重推
  // 不变）。`refresh === undefined` 只有一个来源：/resume 命令入口
  // （lifecycle 的 resumePickerEvent 回调）——即「新打开」；带 refresh 的调用
  // 全部来自动作往返/后台重推，沿用当前寿命。refresh 守卫拒绝已销毁寿命；
  // 新命令打开建立新 token。
  const snapshotId = fresh ? myRevision : previous!.snapshotId;
  resumeSnapshots.set(state, snapshot);
  const payload: Record<string, JsonValue> = {
    sessions: rows as unknown as JsonValue,
    prompt: t('resume.prompt'),
    // 搜索/动作令牌：结果回推与动作原样回传（构建开始预留）。
    revision: myRevision,
    // 帧新鲜度：构建开始预留，Rust 据此拒绝迟到的旧帧。
    frameRevision: myFrame,
    // 本次打开的寿命 id —— 动作端核对 snapshotId 的同源凭据，
    // Rust 原样回传（消费端归载荷合同切片；未识别字段被忽略）。
    snapshotId,
    // 同源：会话行的时间必须渲染宿主墙上时间。宿主时区只能由插件侧读
    // （`getTimezoneOffset()`，UTC 之后的分钟数；UTC+8 → -480）。
    tzOffsetMinutes: new Date().getTimezoneOffset(),
  };
  if (currentId !== undefined) {
    // 行已在 `rows` 里；这个字段给 Rust 画当前行的 `▶`、把当前行排除出
    // 「零键回车」的初始光标、给降根子行点名归属。
    payload.currentSessionId = currentId;
  }
  // 位置滤镜：两档滤镜（当前项目 / 当前工作树）的可用性与不可用原因
  // （Rust 据此说明「为什么少了这个选项」）。归属未知的行不伪造 `false`，
  // 只进「全部」。
  payload.projectScopeAvailable = scope.projectScopeAvailable;
  if (scope.projectScopeReason !== undefined) payload.projectScopeReason = scope.projectScopeReason;
  payload.worktreeScopeAvailable = scope.worktreeScopeAvailable;
  if (scope.worktreeScopeReason !== undefined) {
    payload.worktreeScopeReason = scope.worktreeScopeReason;
  }
  if (gather.remaining && logger) payload.remainingState = 'loading';
  if (previous?.lastPayload?.remainingState && gather.degraded) payload.remainingState = 'failed';
  if (notice !== undefined) payload.notice = notice;
  // 轻量刷新的一层呈现缓存：最后一次推送的行 + 静态载荷 + 活动 seq。只服务
  // 本次打开的 1s 轻量重推（标题/未读/运行），不写回、不构成第二份会话事实。
  snapshot.activitySeq = mergedActivity;
  snapshot.lastRows = rows;
  snapshot.lastPayload = { ...payload };
  delete snapshot.lastPayload.notice;
  snapshot.lightSignature = resumePickerLightSignature(rows);
  if (logger !== undefined) {
    // stamp 必须来自**本帧实际使用的** pin 序/归档集：gather 期间其他窗口的
    // 改动保持未观察，下一次 tick 会再触发一次全量刷新（不能像旧实现那样在
    // 帧末重读当前 store 把变化吞掉）。
    ensureResumePickerWatch(ctx, state, logger, resumePickerStampOf(pinnedOrderRead, archivedNow));
  }
  if (gather.remaining && logger) {
    const { remaining } = gather;
    const locations = scope;
    // On-demand: the deferred full-corpus load is NOT started here. Rust emits
    // `resume-load-all` once the picker first sits on an unfiltered location
    // while these rows are still loading; `requestResumePickerLoadAll` runs
    // this exactly once per attempt. The prune set is built from THIS open's
    // enumeration and its provable index — a scan-less open degrades every key
    // to the unproven triple, which would prune every closure-keyed entry.
    const enumeratedKeys = enumerated === undefined ? undefined : enumerated
      .map(record => catalog.keyOf(record, opened))
      .filter((key): key is string => key !== undefined);
    snapshot.loadRemaining = async (signal: AbortSignal): Promise<void> => {
      let prune: { pruneToKeys: ReadonlySet<string> } | undefined;
      try {
        const all = await remaining(signal);
        signal.throwIfAborted();
        if (all.complete && enumeratedKeys !== undefined && opened.logIndex !== undefined) {
          prune = { pruneToKeys: new Set(enumeratedKeys) };
        }
        await pushResumePickerNow(ctx, state, logger, undefined, { life: snapshot }, {
          gather: all,
          scope: locations,
          activity: activitySeqBySession,
          shellFacts: shellSearchFacts,
          shellReads: pendingShellReads,
          snapshot: opened,
          records: snapshot.records,
        });
      } finally {
        // A complete full-corpus pass may prune stale keys; an abort or a
        // failure still merges what this pass computed and never drops the
        // entries of projects it did not visit.
        await catalog.flush(prune);
      }
    };
  }
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'resume_picker',
    payload,
    control: true,
  };
}

/** Only the global tabs expose the error. A new open gets a fresh inventory.
 *  A failed load may be re-entered: the visible `failed` state is re-pushed
 *  only while this life still owns the global tabs. */
function failRemainingSessions(state: RuntimeState, snapshot: ResumePickerSnapshot): void {
  const current = snapshot.lastPayload?.remainingState;
  if (liveResumeSnapshot(state) !== snapshot || (current !== 'loading' && current !== 'failed')) return;
  snapshot.remaining?.abort();
  delete snapshot.remaining;
  snapshot.frameRevision = (state.resumePickerFrameRevision ?? 0) + 1;
  state.resumePickerFrameRevision = snapshot.frameRevision;
  snapshot.lastPayload = { ...snapshot.lastPayload, remainingState: 'failed', frameRevision: snapshot.frameRevision };
  pushControlNew(state, { seq: RESYNC_CONTROL_SEQ, kind: 'resume_picker', payload: snapshot.lastPayload, control: true });
}

/**
 * On-demand lazy `全部`/`已归档`: run this open's deferred full-corpus load.
 * Rust emits `resume-load-all` when the picker first sits on an unfiltered
 * location while rows are still loading, so a repeated request during a load
 * or after completion changes nothing. A FAILED load releases the request and
 * keeps the deferred load attached, so re-entering an unfiltered location
 * retries it: the visible state transitions `failed -> loading` first, and a
 * second failure ends with `failed` again.
 */
export async function requestResumePickerLoadAll(
  state: RuntimeState,
  logger: Logger,
  action: { snapshotId?: unknown; revision?: unknown },
): Promise<void> {
  const snapshot = liveResumeSnapshot(state);
  if (snapshot === undefined) {
    logger.info('[dsh-build-tui] resume-load-all dropped: no open life');
    return;
  }
  const snapshotId = typeof action.snapshotId === 'number' ? action.snapshotId : undefined;
  if (snapshotId !== undefined && snapshotId !== snapshot.snapshotId) {
    logger.info('[dsh-build-tui] resume-load-all dropped: foreign snapshot id');
    return;
  }
  // Loading or already loaded: a repeated request changes nothing.
  if (snapshot.loadRemaining === undefined || snapshot.remaining !== undefined) return;
  // A retry after a failed load: transition the visible state back to loading
  // (fresh frame token) so a second failure is visible and Rust leaves the
  // failed state.
  if (snapshot.lastPayload?.remainingState === 'failed') {
    snapshot.frameRevision = (state.resumePickerFrameRevision ?? 0) + 1;
    state.resumePickerFrameRevision = snapshot.frameRevision;
    snapshot.lastPayload = {
      ...snapshot.lastPayload, remainingState: 'loading', frameRevision: snapshot.frameRevision,
    };
    pushControlNew(state, {
      seq: RESYNC_CONTROL_SEQ, kind: 'resume_picker', payload: snapshot.lastPayload, control: true,
    });
  }
  const controller = new AbortController();
  snapshot.remaining = controller;
  try {
    await snapshot.loadRemaining(controller.signal);
  } catch (error) {
    if (controller.signal.aborted || liveResumeSnapshot(state) !== snapshot) return;
    logger.error(`[dsh-build-tui] resume background load failed: ${String(error)}`);
    failRemainingSessions(state, snapshot);
  }
}

/**
 * Re-push the `/resume` panel with in-panel feedback (archive round-trip).
 *
 * 迟到回推守卫：寿命已被 close/apply/reset 销毁后，任何在飞
 * 动作的结算都**不得**重开面板 —— 这里直接丢弃重推（原因进日志）。从未登记
 * 过寿命的组合（旧生成端/测试路径）保持既有行为：照常重推。
 */

function pushResumePicker(
  ctx: Context,
  state: RuntimeState,
  logger: Logger,
  notice?: ResumeNotice,
  refresh: { life: ResumePickerSnapshot | undefined; outcome?: 'success' | 'error' } = { life: resumeSnapshots.get(state) },
): void {
  void pushResumePickerNow(ctx, state, logger, notice, refresh).catch((error) =>
    logger.error(
      `[dsh-build-tui] resume picker refresh failed: ${error instanceof Error ? error.message : String(error)}`,
    ),
  );
}

async function pushResumePickerNow(
  ctx: Context,
  state: RuntimeState,
  logger: Logger,
  notice: ResumeNotice | undefined,
  refresh: { life: ResumePickerSnapshot | undefined; outcome?: 'success' | 'error' },
  prepared?: PreparedResumeRows,
): Promise<void> {
  if (state.disposed || !state.tuiReady) return;
  const snapshot = refresh.life;
  if (resumeSnapshots.get(state) !== snapshot || snapshot?.destroyed === true) {
    logger.info('[dsh-build-tui] resume picker re-push dropped: the open was already closed');
    return;
  }
  // 动作重推优先（A）：动作构建在飞时后台全量刷新让路；
  // 反过来说，动作开始后，已经开始的后台构建会在接受判定里丢弃自己。
  // `actionEpoch` 在构建前推进，构建开始时捕获到的是本动作的代号。
  const isAction = notice !== undefined;
  if (snapshot !== undefined) {
    if (isAction) {
      snapshot.actionEpoch += 1;
      snapshot.actionBuilds += 1;
    } else if (snapshot.actionBuilds > 0) {
      logger.info('[dsh-build-tui] resume picker background refresh skipped: action re-push in flight');
      return;
    }
  }
  try {
    const event = await buildResumePickerFrame(ctx, state, notice, refresh, logger, prepared);
    if (event === undefined) {
      logger.info('[dsh-build-tui] resume picker re-push dropped: the open ended mid-build');
      return;
    }
    const current = liveResumeSnapshot(state);
    const tokens = event.payload as { snapshotId?: number; frameRevision?: number; revision?: number };
    if (
      current?.snapshotId !== tokens.snapshotId
      || current?.revision !== tokens.revision
      || current?.frameRevision !== tokens.frameRevision
    ) {
      logger.info('[dsh-build-tui] resume picker re-push dropped: the open ended mid-build');
      return;
    }
    if (refresh.outcome && event.payload && typeof event.payload === 'object' && !Array.isArray(event.payload)) {
      event.payload.noticeOutcome = refresh.outcome;
    }
    pushControlNew(state, event);
  } catch (error) {
    // A full refresh takes over any pending background read. If it fails, the
    // global tabs must leave the loading state even though the project survives.
    if (snapshot?.remaining?.signal.aborted) failRemainingSessions(state, snapshot);
    throw error;
  } finally {
    if (isAction && snapshot !== undefined) {
      snapshot.actionBuilds = Math.max(0, snapshot.actionBuilds - 1);
    }
  }
}

//
// 面板打开期间后台会话仍在跑：运行/待确认、标题、未读都要及时反映，但普通
// 活动**不得**让行跳位。职责分成两条，一条便宜一条昂贵：
//   1. 轻量刷新（每次 watch tick，默认 1s）：只用内存/宿主 getter —— live
//      会话标题（`sessionTitle.get`）、已投递活动批的最大 seq、`lastSeenSeq`
//      与宿主 `workspace/session-activity` 状态，就地更新上次推送的行并重推；
//      不读任何 Session Log、不重算 scope/git、不跑 prune/首次游标。内容没变
//      （签名相同）就不推帧。
//   2. 全量刷新（只在 pin/归档 getter 变化时）：真正重新 gather 以发现行集/
//      分类变化，并按结构合并保持其余行的打开序。
// 宿主**没有** pin/归档变更事件：其他窗口的变化只能靠 1s 同步 getter 比对，
// 这是本设计明确的实际限制；非 live 会话在别处的新活动/新会话同样不可观察，
// 要等重新打开或一次 store 变化触发的全量 gather。关闭/提交/重置与 teardown
// 都会确定性停止定时器；定时器 unref，不拖住进程退出。
const RESUME_PICKER_WATCH_MS = 1000;

/** One host store stamp from the exact pin order/archive set a frame used. */
function resumePickerStampOf(
  pin: readonly string[] | undefined,
  archived: readonly string[] | undefined,
): string | undefined {
  if (pin === undefined || archived === undefined) return undefined;
  return `${pin.join('\u0000')}\u0001${archived.join('\u0000')}`;
}

/** Current host pin order + archive set stamp; `undefined` when unavailable. */
function resumePickerStoreStamp(ctx: Context): string | undefined {
  const archived = archivedSessionIdsOf(ctx);
  return resumePickerStampOf(
    pinnedSessionIdOrderOf(ctx),
    archived === undefined ? undefined : [...archived].sort(),
  );
}

/** Fields a light refresh may change; unchanged signature → no frame is pushed. */
function resumePickerLightSignature(rows: readonly PickerSession[]): string {
  return rows
    .map((row) =>
      [
        row.sessionId,
        row.title ?? '',
        row.draft,
        row.unread === true ? 1 : 0,
        row.unreadDescendantCount ?? 0,
        row.running === true ? 1 : 0,
        row.waiting === true ? 1 : 0,
      ].join('\u0000'),
    )
    .join('\u0001');
}

/**
 * Start (or refresh) the per-open watch. Idempotent; the timer is unref'd so it
 * never keeps the process alive. The watch belongs to one modal life: closing,
 * applying, a session reset and teardown all release it via
 * {@link releaseResumeSnapshot} / {@link stopResumePickerWatch}.
 */
export function ensureResumePickerWatch(
  ctx: Context,
  state: RuntimeState,
  logger: Logger,
  /** Store stamp **used by the accepted frame**; never a fresh re-read. */
  storeStamp?: string,
): void {
  if (state.resumePickerWatch != null) {
    // 只接受已落地帧的实际 stamp：帧末重读当前 store 会把 gather 期间发生
    // 的变化误记为「已观察」，之后再也不会补帧（A 第 4 点）。
    if (storeStamp !== undefined) state.resumePickerWatch.lastStoreStamp = storeStamp;
    return;
  }
  if (liveResumeSnapshot(state) === undefined) return;
  const watch: ResumePickerWatch = {
    ctx,
    logger,
    lastStoreStamp: storeStamp,
    timer: null,
    inFlight: false,
    queued: null,
  };
  watch.timer = setInterval(() => {
    if (state.disposed || liveResumeSnapshot(state) === undefined) {
      stopResumePickerWatch(state);
      return;
    }
    const stamp = resumePickerStoreStamp(watch.ctx);
    if (stamp !== undefined && stamp !== watch.lastStoreStamp) {
      // Host pin/archive changed (this or another window): the only path that
      // re-gathers. **Do not** mark it observed here — only an accepted frame
      // records the stamp it actually used (`ensureResumePickerWatch`); if the
      // gather is skipped/failed or another window changes the store mid-gather,
      // the next tick retries instead of silently dropping the change.
      requestResumePickerRefresh(state, 'full');
      return;
    }
    requestResumePickerRefresh(state, 'light');
  }, RESUME_PICKER_WATCH_MS);
  watch.timer.unref?.();
  state.resumePickerWatch = watch;
}

/** Stop the watch (close/apply/reset/teardown). Idempotent. */
export function stopResumePickerWatch(state: RuntimeState): void {
  const watch = state.resumePickerWatch;
  if (watch == null) return;
  state.resumePickerWatch = null;
  if (watch.timer !== null) clearInterval(watch.timer);
}

/**
 * Build one **full** refresh frame for the current open (no push). Exported for
 * tests; the watch uses it only on a host store change.
 */
export function buildResumePickerRefreshEvent(
  ctx: Context,
  state: RuntimeState,
): Promise<PresentationEvent | undefined> {
  const life = liveResumeSnapshot(state);
  if (life === undefined) return Promise.resolve(undefined);
  return buildResumePickerFrame(ctx, state, undefined, { life });
}

/**
 * Record the eligible-activity seq tags of one delivered projection batch for
 * the open picker. O(batch) and disk-free: the 1s light refresh turns these into
 * `!` badges. Background sessions count too (their unread must light up).
 */
export function noteResumePickerActivity(
  state: RuntimeState,
  sessionId: string,
  activitySeqs: readonly number[],
): void {
  const snapshot = liveResumeSnapshot(state);
  if (snapshot === undefined || state.disposed || activitySeqs.length === 0) return;
  let max = -1;
  for (const seq of activitySeqs) {
    if (Number.isSafeInteger(seq) && seq > max) max = seq;
  }
  if (max < 0) return;
  if (max > (snapshot.activitySeq.get(sessionId) ?? -1)) {
    snapshot.activitySeq.set(sessionId, max);
  }
}

/**
 * Unit 5A: the cursor settled on `sessionId` inside the open `/resume` life.
 * Debounces, then opens the log READ-ONLY so the following Enter finds it
 * decoded. Everything here is best-effort: an unknown/archived/draft row, a
 * closed life or a non-JSONL backend simply does nothing.
 */
export function noteResumePickerHover(state: RuntimeState, sessionId: string | undefined): void {
  const snapshot = liveResumeSnapshot(state);
  if (snapshot === undefined) return;
  if (typeof sessionId !== 'string' || sessionId.length === 0) {
    snapshot.prewarm.hover(undefined);
    return;
  }
  const row = snapshot.lastRows.find((candidate) => candidate.sessionId === sessionId);
  const record = snapshot.records.get(sessionId);
  if (row === undefined || row.archived === true || row.draft === true || record === undefined) {
    snapshot.prewarm.hover(undefined);
    return;
  }
  const target: PrewarmTarget = { sessionId, record };
  snapshot.prewarm.hover(target);
}

function updateLiveMetadata(ctx: Context, rows: PickerSession[]): void {
  const sessions = ctx.get('sessions');
  if (!sessions) return;
  const titles = ctx.get('sessionTitle');
  const byId = new Map(rows.map(row => [row.sessionId, row]));
  for (const session of sessions.list()) {
    const row = byId.get(session.header.id);
    if (!row) continue;
    const blank = liveBlank(ctx, session);
    if (blank === undefined) delete row.draft;
    else row.draft = blank;
    try {
      const title = titles?.get(session)?.title?.trim();
      if (title) row.title = title;
    } catch {}
  }
}

function seenCursors(state: RuntimeState): Record<string, number> {
  const lastSeenSeq: Record<string, number> = {};
  for (const [id, entry] of Object.entries(currentLiveEntryOf(state)?.configStore?.readSessionList() ?? {})) {
    const seen = entry.lastSeenSeq;
    if (typeof seen === 'number' && Number.isSafeInteger(seen)) lastSeenSeq[id] = seen;
  }
  return lastSeenSeq;
}

/**
 * Build one **light** refresh frame (no push, no Session Log reads): patch the
 * last pushed rows with live titles, activity-based unread and host running/
 * waiting status. Returns `undefined` when nothing a user can see changed.
 * Exported for tests.
 */
export async function buildResumePickerLightEvent(
  ctx: Context,
  state: RuntimeState,
): Promise<PresentationEvent | undefined> {
  const snapshot = liveResumeSnapshot(state);
  if (snapshot === undefined || snapshot.lastPayload === undefined) return undefined;
  if (state.disposed || !state.tuiReady) return undefined;
  const epochAtStart = snapshot.actionEpoch;
  // Reserve the frame number at start (same rule as the full build): a frame
  // that started earlier but finishes later can never supersede a newer one.
  const myFrame = (state.resumePickerFrameRevision ?? 0) + 1;
  state.resumePickerFrameRevision = myFrame;
  const base = snapshot.lastPayload;
  // Fresh copies so a dropped/unpushed frame can never mutate `lastRows`.
  const rows: PickerSession[] = snapshot.lastRows.map((row) => {
    const copy = { ...row };
    delete copy.unread;
    delete copy.unreadDescendantCount;
    delete copy.running;
    delete copy.waiting;
    return copy;
  });
  updateLiveMetadata(ctx, rows);
  const badged = applySessionListBadges(rows, {
    activitySeq: snapshot.activitySeq,
    lastSeenSeq: seenCursors(state),
    ...(typeof base.currentSessionId === 'string'
      ? { currentSessionId: base.currentSessionId }
      : {}),
    archivedIds: new Set(snapshot.archivedIds),
  });
  const statusIds = badged.map(row => row.sessionId);
  const runningIds = await sessionRunningSessionIds(ctx, statusIds);
  const liveStatus = perSessionLiveStatus(
    statusIds,
    runningIds,
    sessionWaitingSessionIds(state),
  );
  for (const row of badged) {
    const status = liveStatus.get(row.sessionId);
    if (status?.running === true) row.running = true;
    if (status?.waiting === true) row.waiting = true;
  }
  const signature = resumePickerLightSignature(badged);
  if (signature === snapshot.lightSignature) return undefined;
  if (resumeSnapshots.get(state) !== snapshot || snapshot.destroyed) return undefined;
  // An action re-push is in flight or started while we were patching: its
  // (host-truth) frame wins; drop this older projection.
  if (snapshot.actionBuilds > 0 || snapshot.actionEpoch !== epochAtStart) return undefined;
  if (snapshot.frameRevision >= myFrame) return undefined;
  const payload: Record<string, JsonValue> = {
    ...base,
    sessions: badged as unknown as JsonValue,
    revision: snapshot.revision,
    frameRevision: myFrame,
  };
  // No `notice` key: Rust keeps the last action feedback instead of clearing a
  // fresh "已置顶"/"已归档" after one second.
  delete payload.notice;
  snapshot.frameRevision = myFrame;
  snapshot.lastRows = badged;
  snapshot.lastPayload = { ...payload };
  snapshot.lightSignature = signature;
  return { seq: RESYNC_CONTROL_SEQ, kind: 'resume_picker', payload, control: true };
}

async function pushResumePickerLightNow(
  ctx: Context,
  state: RuntimeState,
  logger: Logger,
): Promise<void> {
  if (state.disposed || !state.tuiReady) return;
  const life = liveResumeSnapshot(state);
  if (life === undefined || life.actionBuilds > 0) return;
  const event = await buildResumePickerLightEvent(ctx, state);
  if (event === undefined) return;
  const current = liveResumeSnapshot(state);
  const tokens = event.payload as { snapshotId?: number; frameRevision?: number; revision?: number };
  if (
    current?.snapshotId !== tokens.snapshotId
    || current?.revision !== tokens.revision
    || current?.frameRevision !== tokens.frameRevision
  ) {
    logger.info('[dsh-build-tui] resume picker light refresh dropped: the open ended mid-build');
    return;
  }
  pushControlNew(state, event);
}

/** Coalesced refresh: one run in flight, a full request supersedes a light one. */
function requestResumePickerRefresh(state: RuntimeState, kind: 'full' | 'light'): void {
  const watch = state.resumePickerWatch;
  if (watch == null) return;
  if (watch.inFlight) {
    watch.queued = kind === 'full' || watch.queued === 'full' ? 'full' : 'light';
    return;
  }
  const snapshot = liveResumeSnapshot(state);
  if (snapshot === undefined) {
    stopResumePickerWatch(state);
    return;
  }
  watch.inFlight = true;
  const run =
    kind === 'full'
      ? pushResumePickerNow(watch.ctx, state, watch.logger, undefined, { life: snapshot })
      : pushResumePickerLightNow(watch.ctx, state, watch.logger);
  void run
    .catch((error) =>
      watch.logger.error(
        `[dsh-build-tui] resume picker ${kind} refresh failed: ${error instanceof Error ? error.message : String(error)}`,
      ),
    )
    .finally(() => {
      watch.inFlight = false;
      const queued = watch.queued;
      watch.queued = null;
      if (queued !== null) requestResumePickerRefresh(state, queued);
    });
}

/**
 * 回推一帧 `resume_search_results`（控制事件；只在 TUI 就绪且未销毁时发）。
 * `items` 只注解 Rust 已持有的行（未知 id 由 Rust 丢弃），`building`/`error`
 * 是两段状态位：前者渲染 loading，后者给一句中性说明并让本地标题过滤兜底。
 */

export function pushResumeSearchResults(
  state: RuntimeState,
  payload: {
    query: string;
    revision: number;
    sourceFrameRevision?: number;
    items: ResumeSearchItem[];
    building?: boolean;
    error?: string;
  },
): void {
  if (state.disposed || !state.tuiReady) return;
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'resume_search_results',
    payload: payload as unknown as JsonValue,
    control: true,
  });
}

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

export async function runResumeSearch(
  ctx: Context,
  state: RuntimeState,
  logger: Logger,
  query: string,
  revision: number,
  signal: AbortSignal,
  shellFacts: ShellSearchFacts | undefined = liveResumeSnapshot(state)?.shellSearchFacts,
): Promise<void> {
  const snapshot = liveResumeSnapshot(state);
  const sourceFrameRevision = snapshot?.frameRevision;
  const pending = snapshot?.pendingShellReads;
  const target = snapshot?.shellSearchFacts;
  const finish = (payload: {
    items: ResumeSearchItem[];
    building?: boolean;
    error?: string;
  }): void => {
    if (signal.aborted) return;
    if (!isCurrentResumeSearch(state.resumeSearch, { query, revision })) return;
    pushResumeSearchResults(state, { query, revision, sourceFrameRevision, ...payload });
  };
  const queryService = ctx.get('sessionQuery') as
    | {
        searchSessions?(
          request: { query: string; limit?: number; cursor?: string },
          exec?: { signal?: AbortSignal },
        ): Promise<{ items: readonly unknown[]; nextCursor?: string }>;
      }
    | undefined;
  if (queryService === undefined || typeof queryService.searchSessions !== 'function') {
    // 组合里没有搜索服务：本地标题过滤是唯一路径（明确说出来，不静默）。
    finish({ items: [], error: t('resume.search.unavailable') });
    return;
  }
  try {
    // 自动翻页：把 `nextCursor` 翻完（或到上限），结果始终是一帧完整结果。
    const items: ResumeSearchItem[] = [];
    let cursor: string | undefined;
    let pages = 0;
    do {
      const page = await queryService.searchSessions(
        { query, limit: RESUME_SEARCH_LIMIT, ...(cursor === undefined ? {} : { cursor }) },
        { signal },
      );
      items.push(...toResumeSearchItems(page?.items ?? []));
      cursor = typeof page?.nextCursor === 'string' && page.nextCursor.length > 0 ? page.nextCursor : undefined;
      pages += 1;
    } while (cursor !== undefined && items.length < RESUME_SEARCH_MAX_ITEMS);
    // Official pages are complete here. Only this successful path may merge
    // the local Shell supplement; an official failure/abort stays an empty
    // error frame and is never masked by local hits.
    if (target && pending && shellFacts === target) {
      for (const id of pending) {
        signal.throwIfAborted();
        try {
          const { log } = await readValidatedLog(ctx, SessionId(id), signal);
          signal.throwIfAborted();
          target.set(id, shellSearchFactsOf(log.events));
          pending.delete(id);
        } catch {
          signal.throwIfAborted();
          // A vanished or unreadable shell row cannot discard the official hits.
        }
      }
    }
    const merged = mergeShellSearchHits(items, shellFacts, query);
    finish({ items: merged });
    logger.info(
      `[dsh-build-tui] resume search "${query}" → ${merged.length} hit(s) in ${pages} page(s)${cursor !== undefined ? ' (capped)' : ''}`,
    );
  } catch (error) {
    if (signal.aborted) return;
    logger.warn(
      `[dsh-build-tui] resume search failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    finish({ items: [], error: t('resume.search.failed') });
  }
}

/** The host activity families a `WorkspaceActiveSessionError` carries. */

function activityKindsOf(error: unknown): string[] | undefined {
  if (error === null || typeof error !== 'object') return undefined;
  const kinds = (error as { activity?: unknown }).activity;
  if (!Array.isArray(kinds)) return undefined;
  const names = kinds
    .map((item) => (item !== null && typeof item === 'object' ? (item as { kind?: unknown }).kind : undefined))
    .filter((kind): kind is string => typeof kind === 'string' && kind.length > 0);
  return names.length > 0 ? names : undefined;
}

/** Classify a host registry error by its error name (class name fallback). */

function hostErrorName(error: unknown): string {
  if (error === null || typeof error !== 'object') return '';
  const direct = (error as { name?: unknown }).name;
  if (typeof direct === 'string' && direct.length > 0 && direct !== 'Error') return direct;
  // The constructor of a class-carrier host error is a FUNCTION (typeof
  // 'function'), not an object — both spellings are accepted here.
  const ctor = (error as { constructor?: unknown }).constructor;
  const ctorName =
    typeof ctor === 'function' || typeof ctor === 'object'
      ? (ctor as { name?: unknown }).name
      : undefined;
  return typeof ctorName === 'string' ? ctorName : '';
}

const asMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));

const mutationKinds = {
  'resume-archive': 'archive',
  'resume-unarchive': 'unarchive',
  'resume-pin': 'pin',
  'resume-unpin': 'unpin',
  'resume-toggle-pin': 'toggle',
} as const;
type ResumeMutation = Extract<TuiAction, { type: keyof typeof mutationKinds }>;

/** Check the published frame, then the current host verdict. */
export async function mutateSessionFromPicker(
  ctx: Context, state: RuntimeState, logger: Logger, action: ResumeMutation,
): Promise<void> {
  const { sessionId: id = '', snapshotId, revision } = action;
  if (state.disposed || typeof id !== 'string' || !id) return;
  const life = resumeSnapshots.get(state);
  if (life?.destroyed || (snapshotId !== undefined && snapshotId !== life?.snapshotId)) return;
  const openedRevision = life?.revision;
  const repush = (notice: string, outcome: 'success' | 'error' = 'error'): void =>
    pushResumePicker(ctx, state, logger, notice, { life, outcome });
  const archive = action.type === 'resume-archive';
  const restore = action.type === 'resume-unarchive';
  const unpin = action.type === 'resume-unpin';
  const refuseDraft = () => repush(t(archive ? 'resume.archive_refused_draft' : 'resume.stale_refused'));
  const unreadable = () => repush(t('resume.state_unreadable', { id }));

  function admitted(): boolean {
    if (state.disposed || life?.destroyed || resumeSnapshots.get(state) !== life) return false;
    const row = life?.lastRows.find(item => item.sessionId === id);
    if (life?.revision !== openedRevision || (revision !== undefined && revision !== openedRevision)
      || (life && !row) || (restore && row && !row.archived)) {
      repush(t('resume.stale_refused'));
    } else if (archive && currentSessionIdOf(state) === id) {
      repush(t('resume.archive_refused_current'));
    } else if (!restore && row?.archived) {
      repush(archive ? t('resume.stale_refused') : t('resume.pin_refused_archived', { id }));
    } else if (!restore && !unpin && row?.draft) {
      refuseDraft();
    } else if (!restore && row && row.draft === undefined) {
      unreadable();
    } else return true;
    return false;
  }

  if (!admitted()) return;
  const sessionId = SessionId(id);
  if (!restore) {
    const sessions = ctx.get('sessions');
    let live = sessions?.get(sessionId);
    let blank: boolean | undefined;
    if (!live) {
      try {
        blank = await observePickerSession(ctx, sessionId, life?.actionReads.signal, ({ data }) => storedBlank(ctx, data));
      } catch { /* Unreadable rows stay visible and cannot be modified. */ }
      if (!admitted()) return;
      live = sessions?.get(sessionId);
    }
    if (live) blank = liveBlank(ctx, live);
    if (blank === undefined) return unreadable();
    if (blank && !unpin) return refuseDraft();
  }

  let kind = mutationKinds[action.type];
  if (kind === 'toggle' || kind === 'unpin') {
    const pinned = pinnedSessionIdsOf(ctx);
    if (!pinned) return repush(t('resume.pin_unavailable'));
    const alreadyPinned = pinned.has(id);
    if (kind === 'toggle') kind = alreadyPinned ? 'unpin' : 'pin';
    else if (!alreadyPinned) return repush(t('resume.unpinned', { id }), 'success');
  }
  const method = `${kind}Session` as const;
  try {
    const registry = ctx.get('workspaceRegistry');
    if (typeof registry?.[method] !== 'function') return repush(t(`resume.${kind}_unavailable`));
    // No stopActivity. Archive drops a pin atomically and unarchive never restores it.
    await registry[method](sessionId);
  } catch (error) {
    logger.error(`[dsh-build-tui] ${kind} ${id} failed: ${asMessage(error)}`);
    const kinds = activityKindsOf(error);
    if (archive && kinds && hostErrorName(error) === 'WorkspaceActiveSessionError') {
      return repush(t('resume.archive_active', { kinds: kinds.join('/') }));
    }
    if (kind === 'pin' && hostErrorName(error) === 'WorkspaceArchivedSessionPinError') {
      return repush(t('resume.pin_refused_archived', { id }));
    }
    return repush(t(`resume.${kind}_failed`, { error: asMessage(error) }));
  }
  const success = { archive: 'archived', unarchive: 'unarchived', pin: 'pinned', unpin: 'unpinned' };
  logger.info(`[dsh-build-tui] ${success[kind]} session ${id}`);
  repush(t(`resume.${success[kind]}`, { id }), 'success');
}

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

export function resumeGuardHint(ctx: Context, state: RuntimeState): string | null {
  // 输入改由活会话表折算 —— 当前窗口条目在场时读条目（水位
  // 是**首次 bind** 的条目水位：保活期间无冷加载，开放 tail 恒按本进程
  // live 算）；表内无登记（旧夹具/降级组合）按平面字段折算，行为与既有
  // 完全等价。
  const entry = currentLiveEntryOf(state);
  const agent = entry?.handle.agent ?? null;
  let runningBackgroundJobs = 0;
  try {
    const jobs = ctx.get('jobs') as JobsLike | undefined;
    if (jobs !== undefined) {
      // 0.1.7-rc.2: `jobs.list` takes the caller's SESSION id (owned + unowned
      // jobs); with no live agent the caller is omitted (unowned jobs only).
      const callerId = agent === null ? undefined : agent.session.id;
      runningBackgroundJobs = jobs
        .list(callerId)
        .filter((job) => RUNNING_JOB_STATUSES.has(job.status ?? '')).length;
    }
  } catch {
    runningBackgroundJobs = 0;
  }
  return evaluateResumeGuard({
    agentRunning: agent !== null && agent.status === 'running',
    // status 的 live 读数在「step 已 end、回合关闭
    // 尚未落盘」窗口可观测为 idle，而 durable 回合边界仍开放。 勘注：
    // 当初据它拒绝的根因（切换 quiesce 会 cancel 源回合）已被 保活
    // 切换拆除（切走零 cancel），该臂退役； 冷恢复闭合规则（seq ≥ 加载
    // 水位 = 本进程开启/live 关闭窗口；低于水位 = 冷崩溃痕迹豁免）的判据
    // 函数 `durableTurnBlocksSwitch` 仍被切换/队列读面消费，输入照折。
    durableTurnOpen: durableTurnBlocksSwitch(
      entry?.session.snapshotEvents() ?? [],
      entry?.durableTurnLoadWatermark ?? 0,
    ),
    runningBackgroundJobs,
    // （修正）：queueSize 是切换守卫的
    // fail-safe 输入，不是显示字段——必须按快照全量计数。
    // held-only 口径只用于 Rust「队列 N」chip（显示面）。
    queueSize: projectionFor(state).snapshot(agent, state.submitLane).length,
    pendingApprovals: entry?.approvalAnswerer?.pendingCount() ?? 0,
    pendingQuestions: entry?.questionBridge?.pendingCount() ?? 0,
    transitionInProgress: state.transitionCoordinator.inProgress,
  });
}
