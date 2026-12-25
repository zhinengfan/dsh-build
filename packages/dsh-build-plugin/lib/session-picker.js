/** Shared candidate collection for startup and the in-process session picker. */
import { SESSION_QUERY_DEFAULT_PERSISTED_INSPECT_CONCURRENCY } from '@deepseek-ai/dsh-session-query';
import { isEligibleActivityEvent } from './types.js';
/**
 * Unwrap one persisted list entry into its header (flattened entries pass
 * through). Returns `undefined` for a record carrying no usable header — the
 * caller treats that exactly like an absent row, never as a phantom one.
 */
export function persistedHeaderOf(record) {
    if (record === null || typeof record !== 'object')
        return undefined;
    const nested = record.header;
    if (nested !== null && typeof nested === 'object') {
        return isPickerHeader(nested) ? nested : undefined;
    }
    return isPickerHeader(record) ? record : undefined;
}
/**
 * The one runtime guarantee the structural type needs: a non-empty string id is
 * exactly what the picker reads off an unwrapped header (`id` is the sole
 * required field of `PickerHeader`; `origin` is a closed literal set and the
 * rest are tolerated as `undefined` by every reader). The narrowing keeps the
 * unwrap assertion-free instead of casting an unvalidated shape up to the
 * structural type.
 */
function isPickerHeader(value) {
    const id = value.id;
    return typeof id === 'string' && id.length > 0;
}
/** Gather live and persisted rows by ID. The caller may reuse a validated
 * revision's fold for persisted rows. Live rows always use their current events. */
export async function gatherPickerSnapshot(options) {
    const byId = new Map();
    /** Ids the sources reported this sync, before any candidate filtering. */
    const sessionIds = new Set();
    const records = new Map();
    const add = (header) => {
        if (header === undefined)
            return;
        const id = header.id;
        if (typeof id !== 'string' || id.length === 0)
            return;
        sessionIds.add(id);
        // 一次性子代理不入候选集也不入树。判据 = 宿主自己的
        // subagent 边分类 `origin === 'subagent'`（装机 dsh-subagent archive
        // admission 就是这么走边的）；isSeeded 不参与（继承前缀标志，非代理分类）。
        // 官方可续跑子代理的 continuation 分类读面仍未取证——判据收敛在
        // 这一处，换官方读面时只改这里。
        if (header.origin === 'subagent' || header.origin === 'side')
            return;
        const existing = byId.get(id);
        const createdAt = header.createdAt;
        if (existing === undefined ||
            (existing.createdAt === undefined && createdAt !== undefined)) {
            byId.set(id, {
                sessionId: id,
                cwd: header.cwd,
                createdAt,
                parentSession: header.parentSession,
            });
        }
    };
    const applyFold = (item, fold) => {
        if (item === undefined)
            return;
        if (fold.title !== undefined)
            item.title = fold.title;
        if (fold.blank !== undefined)
            item.draft = fold.blank;
        if (fold.lastEventTime !== undefined)
            item.lastEventTime = fold.lastEventTime;
        if (fold.lastActivityTime !== undefined)
            item.lastActivityTime = fold.lastActivityTime;
    };
    let complete = false;
    // A configured persistence read that does not deliver a trustworthy list
    // degrades the frame's row set (see `PickerGatherResult.degraded`).
    let degraded = false;
    if (options.listPersisted !== undefined) {
        try {
            const listed = await options.listPersisted();
            let trustworthy = listed !== undefined;
            for (const record of listed ?? []) {
                const header = persistedHeaderOf(record);
                // A record we cannot unwrap is a session we cannot prove absent: the
                // whole sync stays untrustworthy for the cleanup (the picker itself
                // still degrades as before).
                if (header === undefined) {
                    trustworthy = false;
                    continue;
                }
                add(header);
                records.set(header.id, record);
            }
            complete = trustworthy;
            degraded = !trustworthy;
        }
        catch {
            degraded = true;
            // The persistence backend may be unavailable or slow to list; the
            // picker degrades to live sessions (never a crash). `complete` stays
            // false: the cleanup must not read this degradation as "sessions gone".
        }
    }
    const live = new Map((options.listLive?.() ?? []).map(session => {
        add(session.header);
        return [session.header.id, session];
    }));
    if (options.archivedSessionIds !== undefined) {
        for (const id of options.archivedSessionIds) {
            const item = byId.get(id);
            if (item !== undefined)
                item.archived = true;
        }
    }
    if (options.pinnedSessionIds !== undefined) {
        for (const id of options.pinnedSessionIds) {
            const item = byId.get(id);
            if (item !== undefined)
                item.pinned = true;
        }
    }
    // Resolve fallback edges before partitioning the forest.
    for (const item of byId.values()) {
        const forkSource = options.forkSources?.get(item.sessionId);
        if (item.parentSession === undefined && forkSource && forkSource !== item.sessionId) {
            item.parentSession = forkSource;
        }
    }
    const foldPersisted = options.foldPersisted;
    const readRows = async (ids, signal) => {
        const pending = ids.values();
        const foldNextRows = async () => {
            for (const id of pending) {
                signal?.throwIfAborted();
                const row = byId.get(id);
                const session = live.get(id);
                const record = records.get(id);
                if (options.shouldRead && !options.shouldRead(row, record))
                    continue;
                try {
                    if (session) {
                        applyFold(row, session.summarize());
                        if (signal)
                            await new Promise(resolve => setImmediate(resolve));
                    }
                    else if (record && foldPersisted) {
                        applyFold(row, await foldPersisted(id, record, signal));
                    }
                }
                catch {
                    signal?.throwIfAborted();
                    // Keep a failed read visible. Only a host verdict can mark a draft.
                }
            }
        };
        // Current JSONL opens decode the log and the following handle read reuses it.
        // Two in flight keep both decoded logs in the pinned backend's handoff cache.
        const concurrency = [...records.values()].every(row => row.location?.kind === 'jsonl' && row.formatStatus === 'current')
            ? 2
            : SESSION_QUERY_DEFAULT_PERSISTED_INSPECT_CONCURRENCY;
        await Promise.all(Array.from({ length: Math.min(ids.length, concurrency) }, foldNextRows));
    };
    const all = [...byId.values()];
    const foreground = await options.foreground?.(all);
    const first = foreground ? all.filter(row => foreground.has(row.sessionId)) : all;
    const result = (rows, isComplete) => {
        for (const row of rows) {
            const parentTitle = row.parentSession && byId.get(row.parentSession)?.title;
            if (parentTitle !== undefined)
                row.parentTitle = parentTitle;
        }
        return { sessions: rows, sessionIds, complete: isComplete, degraded };
    };
    await readRows(first.map(row => row.sessionId), options.signal);
    if (!foreground || first.length === all.length)
        return result(all, complete);
    return {
        ...result(first, false),
        async remaining(signal) {
            await readRows(all.filter(row => !foreground.has(row.sessionId)).map(row => row.sessionId), signal);
            signal.throwIfAborted();
            return result(all, complete);
        },
    };
}
/** Claim recency covers the entire log. Display activity uses the highest
 * eligible sequence owned by this branch, even when clocks moved backwards. */
export function foldPickerLog(events, { inheritedEventCount: prefix = 0, blank } = {}) {
    const inheritedEventCount = Number.isSafeInteger(prefix) && prefix >= 0 ? prefix : 0;
    const title = latestSessionTitle(events);
    let lastEventTime;
    let lastActivitySeq = -1;
    let lastActivityTime;
    for (const event of events) {
        const time = event?.time;
        if (typeof time === 'number' && Number.isFinite(time)) {
            if (lastEventTime === undefined || time > lastEventTime)
                lastEventTime = time;
        }
        if (!isEligibleActivityEvent(event))
            continue;
        const seq = event.seq;
        if (typeof seq !== 'number' || !Number.isSafeInteger(seq) || seq < inheritedEventCount)
            continue;
        if (typeof time !== 'number' || !Number.isFinite(time))
            continue;
        if (seq > lastActivitySeq) {
            lastActivitySeq = seq;
            lastActivityTime = time;
        }
    }
    return {
        ...(title === undefined ? {} : { title }),
        ...(blank === undefined ? {} : { blank }),
        ...(lastEventTime === undefined ? {} : { lastEventTime }),
        ...(lastActivityTime === undefined ? {} : { lastActivityTime }),
    };
}
/**
 * The LRU key: last event time, falling back to the immutable header creation
 * time. The official persistence snapshot exposes `header/revision/sizeBytes`
 * only — no update time and (jsonl backend) no `eventCount` — so the log read
 * is the only source for recency.
 */
export function claimRecency(row) {
    return row.lastEventTime ?? row.createdAt ?? 0;
}
/** Stable id tie-break (pure string order; ids are unique). */
function bySessionId(a, b) {
    if (a.sessionId === b.sessionId)
        return 0;
    return a.sessionId < b.sessionId ? -1 : 1;
}
/**
 * Claim order (LRU): least recently used first, `createdAt` fallback, then id.
 */
export function compareClaimOrder(a, b) {
    const diff = claimRecency(a) - claimRecency(b);
    return diff !== 0 ? diff : bySessionId(a, b);
}
/** Shortlist only. The lease owner must recheck eligibility before restoration. */
export function claimCandidates(rows, cwd) {
    if (cwd === undefined || cwd.length === 0)
        return [];
    return rows
        .filter((row) => row.draft === true && row.archived !== true && row.cwd === cwd)
        .sort(compareClaimOrder);
}
/** Validated user-layer open time: finite non-negative epoch ms, else absent. */
function openedAtOf(opened, id) {
    const value = opened?.[id];
    return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : undefined;
}
function createdAtOf(row) {
    return typeof row.createdAt === 'number' && Number.isFinite(row.createdAt) ? row.createdAt : 0;
}
/**
 * The message-activity ordering key: the row's own eligible-activity time,
 * falling back to the immutable creation time when the session holds no
 * eligible activity (a draft, or a fork that has only inherited history).
 * Same shape for drafts and normal sessions — there is no separate draft
 * priority. `lastEventTime` (any log event) is deliberately NOT used: it jumps
 * on `command/run`, title edits and other bookkeeping.
 */
function activityKeyOf(row) {
    return typeof row.lastActivityTime === 'number' && Number.isFinite(row.lastActivityTime)
        ? row.lastActivityTime
        : createdAtOf(row);
}
/** When the parent is outside the pool, keep its lineage but promote the child. */
function lineageAnchors(parent, id, pool) {
    return typeof parent === 'string' && parent.length > 0 && parent !== id && pool.has(parent);
}
/**
 * Freeze the sibling order of one open from the candidate set. THE only place
 * the activity comparator decides a position; every later re-push of this open
 * only replays these paths.
 */
export function freezeSessionListOrder(rows) {
    const path = new Map();
    if (rows.length === 0)
        return { path };
    const pool = new Set(rows.map((row) => row.sessionId));
    const childrenOf = new Map();
    const roots = [];
    for (const row of rows) {
        const parent = row.parentSession;
        if (lineageAnchors(parent, row.sessionId, pool)) {
            const siblings = childrenOf.get(parent);
            if (siblings === undefined)
                childrenOf.set(parent, [row]);
            else
                siblings.push(row);
        }
        else {
            roots.push(row);
        }
    }
    // Subtree activity is the group key: a parent never sinks below a child that
    // just received a message ('s subtree monotonicity).
    const activity = new Map();
    const computing = new Set();
    const activityOf = (row) => {
        const known = activity.get(row.sessionId);
        if (known !== undefined)
            return known;
        // The host forbids lineage cycles; the defensive guard must still terminate.
        if (computing.has(row.sessionId))
            return activityKeyOf(row);
        computing.add(row.sessionId);
        let key = activityKeyOf(row);
        for (const child of childrenOf.get(row.sessionId) ?? []) {
            const childKey = activityOf(child);
            if (childKey > key)
                key = childKey;
        }
        computing.delete(row.sessionId);
        activity.set(row.sessionId, key);
        return key;
    };
    for (const row of rows)
        activityOf(row);
    const orderGroup = (nodes) => [...nodes].sort((a, b) => {
        const diff = (activity.get(b.sessionId) ?? 0) - (activity.get(a.sessionId) ?? 0);
        return diff !== 0 ? diff : bySessionId(a, b);
    });
    const placed = new Set();
    const walk = (nodes, prefix, firstIndex) => {
        let index = firstIndex;
        for (const row of orderGroup(nodes)) {
            if (placed.has(row.sessionId))
                continue;
            placed.add(row.sessionId);
            const here = [...prefix, index];
            index += 1;
            path.set(row.sessionId, here);
            walk(childrenOf.get(row.sessionId) ?? [], here, 0);
        }
        return index;
    };
    const nextRoot = walk(roots, [], 0);
    // Leftover pass: only cycle members are unreachable from a root — give them a
    // deterministic slot at the end of the root group (unique paths, no hang).
    const leftover = rows.filter((row) => !placed.has(row.sessionId));
    if (leftover.length > 0)
        walk(leftover, [], nextRoot);
    return { path };
}
/** Lexicographic path comparison = the frozen forest's DFS pre-order. */
function comparePaths(a, b) {
    const left = a ?? [];
    const right = b ?? [];
    const shared = Math.min(left.length, right.length);
    for (let index = 0; index < shared; index += 1) {
        const diff = (left[index] ?? 0) - (right[index] ?? 0);
        if (diff !== 0)
            return diff;
    }
    return left.length - right.length;
}
/**
 * The sibling paths of one frame: the entries carried by `order` plus, for a
 * session seen for the FIRST time in this open, a slot appended at the END of its
 * parent's sibling group. The returned model is what the caller stores for the
 * accepted frame — that is what keeps a newcomer's place stable: a later re-push
 * orders from the model instead of re-deriving a slot from whatever order the
 * fresh gather happens to return.
 */
function resolvePaths(rows, order) {
    const paths = new Map(order.path);
    const keyOf = (path) => path.join('.');
    /** Next free child index per sibling group (key = the parent's path). */
    const next = new Map();
    for (const path of paths.values()) {
        if (path.length === 0)
            continue;
        const group = keyOf(path.slice(0, -1));
        const index = (path[path.length - 1] ?? 0) + 1;
        next.set(group, Math.max(next.get(group) ?? 0, index));
    }
    const pool = new Set(rows.map((row) => row.sessionId));
    let pending = rows.filter((row) => !paths.has(row.sessionId));
    while (pending.length > 0) {
        const deferred = [];
        for (const row of pending) {
            const parent = row.parentSession;
            const anchored = lineageAnchors(parent, row.sessionId, pool);
            const parentPath = anchored ? paths.get(parent) : undefined;
            if (anchored && parentPath === undefined) {
                // The parent is new to this frame as well: place it first, next round.
                deferred.push(row);
                continue;
            }
            const group = parentPath === undefined ? '' : keyOf(parentPath);
            const index = next.get(group) ?? 0;
            next.set(group, index + 1);
            paths.set(row.sessionId, parentPath === undefined ? [index] : [...parentPath, index]);
        }
        if (deferred.length === pending.length) {
            // Defensive: a cycle among newcomers cannot anchor — fall back to roots.
            for (const row of deferred) {
                const index = next.get('') ?? 0;
                next.set('', index + 1);
                paths.set(row.sessionId, [index]);
            }
            return { path: paths };
        }
        pending = deferred;
    }
    return { path: paths };
}
/**
 * Present one frame's rows: the pinned section (host pin order, flat) followed by
 * the normal forest rebuilt from the rows that are NOT pinned now, with every
 * sibling group ordered by the frozen paths of this open.
 *
 * `depth`/`treeParentId`/`childCount` are recomputed from the tree **as
 * presented**, so a group whose parent left the pool renders as roots instead of
 * a broken indent chain, while the raw `parentSession`/`parentTitle` fields stay
 * on every row for the `⎇ parent <id>` lineage tail.
 */
function presentOrderedRows(rows, paths, opened) {
    if (rows.length === 0)
        return [];
    const pool = new Set(rows.map((row) => row.sessionId));
    const childrenOf = new Map();
    const roots = [];
    for (const row of rows) {
        const parent = row.parentSession;
        if (lineageAnchors(parent, row.sessionId, pool)) {
            const siblings = childrenOf.get(parent);
            if (siblings === undefined)
                childrenOf.set(parent, [row]);
            else
                siblings.push(row);
        }
        else {
            roots.push(row);
        }
    }
    const compareSiblings = (a, b) => {
        const diff = comparePaths(paths.get(a.sessionId), paths.get(b.sessionId));
        return diff !== 0 ? diff : bySessionId(a, b);
    };
    const placed = new Set();
    const walk = (row, depth, parentId) => {
        const node = {
            row,
            depth,
            ...(parentId === undefined ? {} : { treeParentId: parentId }),
            children: [],
        };
        placed.add(row.sessionId);
        for (const child of [...(childrenOf.get(row.sessionId) ?? [])].sort(compareSiblings)) {
            if (placed.has(child.sessionId))
                continue;
            node.children.push(walk(child, depth + 1, row.sessionId));
        }
        return node;
    };
    const forest = [];
    for (const root of [...roots].sort(compareSiblings)) {
        if (!placed.has(root.sessionId))
            forest.push(walk(root, 0, undefined));
    }
    // Leftover pass: only cycle members are unreachable from a root (defensive —
    // the host forbids them but we must not hang) — present them as roots, in order.
    const leftover = rows.filter((row) => !placed.has(row.sessionId)).sort(compareSiblings);
    for (const row of leftover) {
        if (!placed.has(row.sessionId))
            forest.push(walk(row, 0, undefined));
    }
    // The independent `subtreeLastOpenedAt` cursor key (an opened preference,
    // never an ordering key) folds over the forest AS PRESENTED.
    const openedMax = new Map();
    const collectOpened = (node) => {
        let value = openedAtOf(opened, node.row.sessionId);
        for (const child of node.children) {
            const childValue = collectOpened(child);
            if (childValue !== undefined && (value === undefined || childValue > value)) {
                value = childValue;
            }
        }
        if (value !== undefined)
            openedMax.set(node.row.sessionId, value);
        return value;
    };
    for (const root of forest)
        collectOpened(root);
    const rows_ = [];
    const flatten = (nodes) => {
        for (const node of nodes) {
            const out = {
                ...node.row,
                depth: node.depth,
                childCount: node.children.length,
            };
            // A retained/cached input row must never leak a stale presented parent.
            if (node.treeParentId === undefined)
                delete out.treeParentId;
            else
                out.treeParentId = node.treeParentId;
            const own = openedAtOf(opened, node.row.sessionId);
            if (own !== undefined)
                out.lastOpenedAt = own;
            const subtree = openedMax.get(node.row.sessionId);
            if (subtree !== undefined)
                out.subtreeLastOpenedAt = subtree;
            rows_.push(out);
            flatten(node.children);
        }
    };
    flatten(forest);
    return rows_;
}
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
export function assembleSessionListRowsWithOrder(rows, options = {}) {
    const opened = options.lastOpenedAt;
    // Paths are resolved over EVERY candidate (pinned ones included) so a session
    // that first shows up already pinned still owns a normal place to come back to.
    const frameOrder = resolvePaths(rows, options.order ?? freezeSessionListOrder(rows));
    const pinnedPool = [];
    const pool = [];
    for (const row of rows) {
        if (row.pinned === true && row.archived !== true) {
            pinnedPool.push(row);
        }
        else {
            const { pinned: _pinned, ...unpinned } = row;
            pool.push(unpinned);
        }
    }
    // Flat-segment finishing: depth 0, no presented parent, own-opened metadata.
    const finishFlat = (row) => {
        const out = { ...row, depth: 0, childCount: 0 };
        delete out.treeParentId;
        const own = openedAtOf(opened, row.sessionId);
        if (own !== undefined) {
            out.lastOpenedAt = own;
            out.subtreeLastOpenedAt = own;
        }
        return out;
    };
    // 置顶段 —— host getter order verbatim; rows the order list does not mention
    // (defensive: mark without order entry) keep candidate order at the tail.
    // 宿主合同下 pin 集无重复，敌意/未来宿主的重复 id 以**首次
    // 出现**为准前置去重。
    const pinnedById = new Map(pinnedPool.map((row) => [row.sessionId, row]));
    const pinnedSection = [];
    const orderedSeen = new Set();
    for (const id of options.pinnedSessionIdOrder ?? []) {
        if (orderedSeen.has(id))
            continue;
        const picked = pinnedById.get(id);
        if (picked === undefined)
            continue;
        pinnedSection.push(finishFlat(picked));
        orderedSeen.add(id);
    }
    for (const picked of pinnedPool) {
        if (!orderedSeen.has(picked.sessionId))
            pinnedSection.push(finishFlat(picked));
    }
    return {
        rows: [...pinnedSection, ...presentOrderedRows(pool, frameOrder.path, opened)],
        order: frameOrder,
    };
}
/** Row-only face of {@link assembleSessionListRowsWithOrder} (one-shot assembly). */
export function assembleSessionListRows(rows, options = {}) {
    return assembleSessionListRowsWithOrder(rows, options).rows;
}
export function latestSessionTitle(events) {
    if (events === undefined)
        return undefined;
    for (let index = events.length - 1; index >= 0; index -= 1) {
        const event = events[index];
        if (event?.type !== 'session/title' || typeof event.data !== 'object' || event.data === null)
            continue;
        const title = event.data.title;
        if (typeof title === 'string' && title.trim().length > 0)
            return title.trim();
    }
    return undefined;
}
//# sourceMappingURL=session-picker.js.map