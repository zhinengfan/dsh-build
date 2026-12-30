import type { Context, Logger } from '@deepseek-ai/cordis';
import type { SurfaceDeliveryReceipt, PickerSession } from '../types.js';
import { type RuntimeState } from './state.js';
/** A missing archive set leaves rows visible and prevents automatic claim. */
export declare function archivedSessionIdsOf(ctx: Context): ReadonlySet<string> | undefined;
/**
 * The registry-global DSH pin set (`ctx.workspaceRegistry.pinnedSessionIds`),
 * or `undefined` when the service is absent / not initialized / failing.
 *
 * Same fail-open contract as `archivedSessionIds`: an unavailable pin surface
 * marks nothing — the picker renders an unbadged list, never a broken one.
 */
export declare function pinnedSessionIdsOf(ctx: Context): ReadonlySet<string> | undefined;
/**
 * The registry-global DSH pin ORDER (`ctx.workspaceRegistry.pinnedSessionIds`
 * as an array — most recently pinned first), or `undefined` when the service
 * is absent / not initialized / failing.
 *
 * 置顶段内序 = 宿主 getter 原序，绝不重排 —— 宿主无 reorder 能力、
 * re-pin 不重序（–），所以排序面必须拿到数组序；成员判定继续用
 * 上方 `pinnedSessionIdsOf` 的 Set 形状。fail-open 同契约：读不到 → 无置顶段。
 */
export declare function pinnedSessionIdOrderOf(ctx: Context): readonly string[] | undefined;
/** Persist only an actual committed target; preference failure never holds input. */
export declare function recordSessionOpened(state: RuntimeState, logger: Logger, receipt: import('./state.js').OpenCommittedReceipt): void;
/**
 * 已读水位：以投递回执为**唯一**推进依据 —— 只有
 * `delivered` 且带 `maxActivitySeq` 的回执才写 `lastSeenSeq`；`skipped`
 * （native 缺失/未 ready）与无合格活动的批一律不动。过期代际的回执丢弃
 * （不得按后来的绑定给旧批次归属）；归档行不推进（归档行不参与未读）。
 * 写走 的串行 mutate 尾（幂等单调：迟到/重试写不会把游标拨回去；
 * SETTINGS_CONFLICT 重读重试一次；失败 fail-open，不伪造成功持久化）。
 */
export declare function recordSessionSeen(ctx: Context, state: RuntimeState, logger: Logger, receipt: SurfaceDeliveryReceipt): void;
/**
 * 未读徽标投影（纯函数； / 徽标列）。给每行补：
 * - `unread`：`activitySeq > lastSeenSeq`（activitySeq 来自完整读卷的合格
 *   活动最大 seq，-1 = 无合格活动哨兵）。lastSeenSeq **缺失 = 缺游标初次
 *   视为已读**（不亮）；activitySeq 条目缺席 = 读失败（不猜，不亮）；
 *   归档行恒不亮。
 * `unreadDescendantCount`：折叠子会话的新活动必须一眼可见（硬要求）
 *   —— 未读后代沿 **parentSession 原谱系**向上聚合，每个候选集内可见的
 *   非归档祖先行 +1（计数 = 未读后代会话数，不含自己，不是事件数）。中间
 *   祖先缺席/归档不截断游走（那一行只是不收计数）；防环守卫兜住病态血缘。
 *
 * 当前会话（`currentSessionId`）自身不点未读：你正在看的会话不是「未看的新
 * 活动」，投递水位在流式期间慢半拍不该在自己行上闪 `●`。它的后代未读仍照
 * 常聚合（子会话的新活动对你同样是新的）。
 */
export declare function applySessionListBadges(rows: readonly PickerSession[], options?: {
    activitySeq?: ReadonlyMap<string, number>;
    lastSeenSeq?: Readonly<Record<string, number>>;
    currentSessionId?: string;
    archivedIds?: ReadonlySet<string>;
}): PickerSession[];
/**
 * 运行徽标 `◆` 的数据源是宿主第一方
 * `workspace/session-activity` 瀑布 —— providers 各自前插、消费方一次询问取
 * 合并结果；`turn`/`job`/`subagent`/`schedule` 是四个 kind（不是四个事件名）。
 * 合并结果对某会话**非空** = 该会话在跑。按需查询、无推送，故在
 * 面板组装点逐行现问；并发扇出。seam 缺失（旧宿主/服务未组合）或单行查询
 * 抛错 → 该会话不进结果集（fail-open：徽标宁缺不假亮，绝不伪造 false）。
 */
export declare function sessionRunningSessionIds(ctx: Context, sessionIds: readonly string[]): Promise<ReadonlySet<string>>;
/** Derive the same pending marker for both pickers and status. Side
 * conversations are reached from their parent, so mark that row. */
export declare function sessionWaitingSessionIds(state: RuntimeState): ReadonlySet<string>;
/**
 * （状态行提示 + waiting 半）：每会话实时状态的**唯一计算**
 * —— N 交付边界「一个计算、两个消费者」。输入两份已取数事实：
 * - `runningIds`：宿主第一方 `workspace/session-activity` 瀑布逐行查询的
 *   合并结果非空集（只消费该瀑布，**不自拼**
 *   `Agent.status`/jobs 枚举；取数走 `sessionRunningSessionIds`）；
 * `waitingIds`：会话或侧聊有待处理的请求、交付或待领取的 Shell 结果。
 *
 * 输出每会话 `{running, waiting}`。消费者① resume picker 载荷行（会话列表
 * 设计的同一字段，`running`/`waiting` 键）；消费者② 状态行提示段
 * （status_snapshot.values.otherSessions，经 lifecycle 接线）。任何一侧
 * 分叉另算即违反单一合同约束——本函数是唯一的折算点。
 */
export declare function perSessionLiveStatus(sessionIds: readonly string[], runningIds: ReadonlySet<string>, waitingIds: ReadonlySet<string>): Map<string, {
    running: boolean;
    waiting: boolean;
}>;
export declare function liveSessionsStatusOf(ctx: Context, state: RuntimeState, sessionIds: readonly string[]): Promise<Array<{
    sessionId: string;
    running?: boolean;
    waiting?: boolean;
}>>;
