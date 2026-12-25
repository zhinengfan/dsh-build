import type { Context, Logger } from '@deepseek-ai/cordis';
import { createUserMessage } from '@deepseek-ai/dsh-llm';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { QueueItemKind, QueueProjectionItem } from '../runtime/submission-queue.js';
import { type LiveSessionEntry, type RuntimeState } from '../runtime/state.js';
import { type SubmissionSource } from './submission-receipt.js';
export declare function startWorkSurfaces(state: RuntimeState, entry: LiveSessionEntry, agent: Agent, logger: Logger, rootCtx?: Context): void;
export { projectionFor } from './submission-queue.js';
export declare function currentQueueItems(state: RuntimeState): QueueProjectionItem[];
export declare function pushQueueSnapshot(state: RuntimeState): void;
export declare function registerQueuedMessage(state: RuntimeState, message: ReturnType<typeof createUserMessage>, kind: QueueItemKind, summary: string): void;
export declare function cancelQueueItem(state: RuntimeState, itemId: string): boolean;
export declare function steerQueueItem(state: RuntimeState, itemId: string): boolean;
/**
 * text prompt 的统一提交通道（原 `submit` action 内联路径抽出，
 * 供编辑保存的 staged 重提交复用 —— 语义逐字一致：同一 FIFO lane、同一
 * generation delivery guard、同一投影注册；全文随 metadata 登记供编辑回装）。
 */
export declare function submitTextViaLane(state: RuntimeState, agent: Agent, logger: Logger, text: string, deliveryMode: 'queue' | 'steer', submissionId?: string, source?: SubmissionSource): void;
/**
 * （Grok queue_pane.rs:363-364 EditSelected / queue_edit.rs
 * enter_queue_edit 同语义）：解析待编辑队列条目的全文并回推
 * `queue_edit_load` 控制事件，Rust 据此把内容回装 composer 进入编辑态。
 *
 * 可编辑面与 Grok origin 路由对齐：
 * - staged prompt（本地提交通道，handoff 前）→ 投影元数据里的完整草稿文本；
 * - 持久 Inbox next-turn prompt → 消息 content 的文本块现算（不冗余存储）。
 * image/steer 行不可文本化编辑，返回 false（Rust 按钮对它们不渲染）。
 */
export declare function queueItemEditText(state: RuntimeState, itemId: string): string | undefined;
/**
 * Resolve the full text for the read-only viewer. Unlike queueItemEditText,
 * image blocks do not disqualify the row: the viewer shows their count plus
 * the text, because it never replaces the message.
 */
export declare function queueItemViewText(state: RuntimeState, itemId: string): string | undefined;
/**
 * `v` / compact-menu "view full text" for a row whose snapshot text was
 * intentionally omitted (large paste). The response is the same one-shot
 * `queue_view_load` control event; the Inbox remains the only message source.
 */
export declare function viewQueueItem(state: RuntimeState, itemId: string): boolean;
export declare function editQueueItem(state: RuntimeState, itemId: string): boolean;
/**
 * Queue-row live edit: write the current composer text back to the
 * SAME queue row as the user types. Inbox `next-turn` rows use the official
 * `Inbox.replace` with the SAME message id, so the row keeps its identity and
 * FIFO position; staged rows mutate the lane's draft in place (the staged task
 * reads that draft at handoff, so its position is also kept). Empty text is
 * never written: an empty composer leaves the last non-empty queue content in
 * place rather than creating an empty pending turn.
 *
 * The host has no hold seam (probe): a turn boundary may still claim
 * the row while the editor is open. The explicitly accepted that race
 * until the host provides a reliable hold; this function never fakes one.
 */
export type QueueEditSyncResult = 'updated' | 'unchanged' | 'empty'
/** The row truly left the queue/current Inbox (claimed, cancelled, gone). */
 | 'gone'
/** The host moved the row to next-step / already took it for this turn. */
 | 'taken'
/** The host seam threw or refused while the row is still present. */
 | 'failed'
/** The agent/handle is temporarily unavailable (transition/session switch). */
 | 'unavailable'
/** The row now holds a non-text block, so a text-only replace would drop data. */
 | 'invalid';
export declare function syncQueueItemEdit(state: RuntimeState, itemId: string, text: string): QueueEditSyncResult;
/** Outcome of one queue dispatch attempt, carrying enough detail for an honest receipt. */
export type QueueDispatchResult = {
    status: 'sent';
    mode: 'steer' | 'followup';
} | {
    status: 'gone';
} | {
    status: 'failed';
    /**
     * What the public seams can actually prove after the attempt:
     * - `restored`: the entry is durable in the Inbox again;
     * - `discarded`: a public discard notification proved it was canceled;
     * - `uncertain`: it is not pending, but delivery could not be ruled out;
     * - `lost`: an observed-clean window allowed a write-back, which failed.
     */
    outcome: 'restored' | 'discarded' | 'uncertain' | 'lost';
    cause: string;
    /**
     * The row is back in the queue while the agent is idle. The pinned host
     * exposes no wake-only seam, so a restored row waits for the next
     * submitted input instead of resuming by itself; receipts must say so.
     */
    idleRestored?: boolean;
};
/**
 * `[Send now]` —— 把选中队列条目立即派发。DSH 无
 * 「cancel-and-send」单 seam（Grok send-now 的取消语义在 dsh 归 TUI 之外的
 * 官方 cancel 动作），这里用官方可用操作组合：
 * - staged 条目：已在提交通道排队（下次 lane 轮到即发），Send now 无意义 →
 *   gone + 诚实回执；
 * - 持久 next-turn 条目 + agent 运行中：`inbox.remove` + `agent.steer`
 *   （官方 mid-turn 派发 seam，条目让位于当前 turn 的输出流）；
 * - 持久 next-turn 条目 + agent 空闲：`inbox.remove` + `agent.followup`
 *   （取消后的滞留行由此排到 next-turn 尾部；它是否成为下一回合取决于前面
 *   是否还有行，回执不承诺具体位置）。
 *
 * 安全边界：宿主没有原子 `sendNow`/move seam，且 `steer` 拒绝
 * 仍在 pending 的同一 id，所以 remove 与 steer/followup 是两步、非原子的。
 * 落地判定以 dispatch 后 Inbox 的实际内容为准：运行中但 abort 已置位时，
 * pinned host 会把 `steer` 静默改投 next-turn，此时回执与队列行必须改述为
 * 「已排入队列」，不能报「并入当前回合」，也不能承诺「下一回合」（next-turn
 * 是尾插 FIFO，前面可能已有行）。dispatch 抛错时只按公开证据收口：身份仍
 * pending（含改投）就不复制；公开 `agent/inbox/claimed` 通知证明已投递就不
 * 复活；公开 discard 证明已取消也不复活；只有两条通知通道都订阅成功、且都
 * 未触发时才用 `splice` 按原邻居位置写回。订阅不可用（受控 seam / 作用域
 * 已关）时“未观察到”不等于“未投递”，因此不写回，回执明确报「无法确认」。
 * `inbox.remove` 抛错时尚未建立证据订阅，只按 pending 收口：仍在就是恢复，
 * 不在就同样报「无法确认」，不盲目重插。空闲恢复没有公开 wake seam，恢复行
 * 不会自行开始，回执明确说明；写回本身失败才报「未能恢复」。真正的原子保证
 * 仍需宿主 move/rollback seam；上述 claim/discard 与 remove 抛错分支均为受控
 * 注入可复现，不是 pinned host 的自然故障路径。
 */
export declare function sendNowQueueItem(state: RuntimeState, itemId: string): QueueDispatchResult;
/**
 * keepInbox 续队的 settle 臂。
 * `cancel{keepInbox:true}` 之后宿主不会自行 re-kick driver，这里等回合真正
 * settle（`agent.whenIdle()`）后按官方 seam 组合重派队首：全部摘下 →
 * `followup(head)` 唤醒 driver → 余量按原序 `inbox.append` 回装（followup 是
 * 尾追加，只摘队首会把 [B,C] 倒成 [C,B]）。
 *
 * 教训（final-e2e GE-~07）：此前的守卫出口全部是裸
 * `return` —— 里「队列条目在取消前已被宿主自然续队领用进新回合、Esc
 * 取消的正是那个新回合」，settle 时队列为空走 `pending.length === 0` 早退，
 * diag 零痕迹，无法区分「队列空（合法零动作）」与「守卫哑火/断链」。
 * 现在每个出口都有稳定 diag 令牌；队列空是 **info** 级显式解释（这是
 * keepInbox 的预期结局之一：队首已被取消回合领用，或队列本就为空 —— 被取消
 * 回合自身的 prompt 按 grok 取消语义保持弃置，不复活、不重排，见）。
 * 守卫集合本身不变（disposed/inputStopped/transition/restartBusy/身份漂移/
 * 非 idle/队列空 → 零动作），派发动作与 seam 组合逐字保持 Q 波原样。
 */
export declare function settleCancelQueueContinuation(state: RuntimeState, agent: Agent, logger: Logger): Promise<void>;
/** Per-action accounting for the stage-4 paused-queue actions. */
export interface UnclaimedQueueTally {
    /** Locally staged rows this call really removed from the admission lane. */
    staged: number;
    /** Durable Inbox `next-turn` rows this call really removed. */
    host: number;
    /** Rows left alone because the host already claimed them (or they vanished). */
    claimed: number;
    /** Rows this call could not remove although they were still pending. */
    failed: number;
    /**
     * Rows kept because they are NOT user submissions (host context injections
     * such as the manual-shell carrier): never cleared, never re-dispatched and
     * never counted as unclaimed work.
     */
    injected: number;
}
/**
 * 「继续发送」：wake the paused queue by dispatching exactly ONE row the host
 * has not claimed — the TAIL of `Inbox.next-turn`.
 *
 * Why the tail and not the head: `followup` appends at the tail and wakes the
 * driver, which then drains `next-turn` in FIFO order. Dispatching the tail
 * therefore resumes the whole queue in order while touching a single identity:
 * no bulk remove, no re-insert dance, no chance to re-send a claimed row, and
 * the remaining rows keep their positions (and attachments) untouched.
 *
 * This is deliberately NOT `settleCancelQueueContinuation`: that helper belongs
 * to the existing cancel chain and unconditionally pulls the entire queue. Here
 * every identity is re-checked against the live Inbox before it is touched,
 * `next-step` (claimed/steering) rows are never read, and the dispatch itself
 * uses the SAME evidence + write-back routine as `[Send now]`
 * (`dispatchQueueIdentity`) instead of a second, blind rollback.
 *
 * A repeated press is safe: the dispatched identity leaves `next-turn` (or is
 * claimed), and the next press picks the then-current tail. If the row could
 * not be removed, nothing is dispatched and the honest status is reported; if
 * the dispatch throws after the host claimed it, nothing is re-inserted.
 */
export type ResumeUnclaimedResult = {
    status: 'resent';
    itemId: string;
    remaining: number;
}
/** Nothing unclaimed is left; `claimed` counts next-step rows still attached. */
 | {
    status: 'empty';
    claimed: number;
}
/**
 * The queue tail is a host context injection: the pinned host has no
 * wake-only seam, so dispatching an earlier user row through `followup`
 * would append it past that row and reorder delivery. Report it, touch
 * nothing.
 */
 | {
    status: 'blocked';
    remaining: number;
} | {
    status: 'unavailable';
} | {
    status: 'running';
} | {
    status: 'failed';
    outcome: 'restored' | 'discarded' | 'uncertain' | 'lost';
    cause?: string;
    remaining: number;
};
export declare function resumeUnclaimedQueue(state: RuntimeState, logger?: Logger, target?: {
    agent: Agent;
}): ResumeUnclaimedResult;
/**
 * 「清空未发项」：remove staged rows and unclaimed Inbox `next-turn` rows.
 * Claimed rows (Inbox `next-step`) and rows that leave `next-turn` during the
 * pass are kept and reported, never silently dropped.
 */
export type ClearUnclaimedResult = UnclaimedQueueTally;
export declare function clearUnclaimedQueue(state: RuntimeState, target?: {
    agent: Agent;
}): ClearUnclaimedResult;
export declare const SNAPSHOT_PUSH_INTERVAL_MS = 1000;
/** 进程级 git 信息缓存（cwd 键控；TTL 内不重复 spawn git）。 */
