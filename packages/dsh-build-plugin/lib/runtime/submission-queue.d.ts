/** live queue projection. DSH Inbox remains authoritative after handoff. */
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { RuntimeState } from './state.js';
import type { SubmitLane } from './submit-lane.js';
export declare function projectionFor(state: RuntimeState): SubmissionQueueProjection;
export type QueueItemKind = 'prompt' | 'image' | 'steer';
export type QueueItemState = 'preparing' | 'queued' | 'running';
/**
 * Queue authority phase (stage 4 ). The pinned host's `ReactLoopInbox.claim`
 * REMOVES an identity from both `next-turn` and `next-step` before it emits
 * `agent/inbox/claimed`, so the four user-visible states are projected as:
 * - `staged`: local admission lane only, the host has not accepted it yet;
 * - `host-queued`: durable Inbox `next-turn` row, not claimed by a turn;
 * - `host-stepped`: Inbox `next-step` row already attached to the current step
 *   (in production a steer; a non-steer here is presented defensively, never
 *   as proof that production creates one);
 * - `host-claimed`: the host's PUBLIC `agent/inbox/claimed` notification for
 *   this identity just arrived. The row is a short-lived receipt of a real
 *   delivery (the identity already left the Inbox), never actionable.
 * Clear can remove only staged and unclaimed next-turn rows. Continue wakes
 * the Agent with its Inbox intact, including pending next-step input.
 */
export type QueueItemPhase = 'staged' | 'host-queued' | 'host-stepped' | 'host-claimed';
/**
 * How long a claimed identity stays visible as a receipt. Short on purpose: the
 * user must see that the row really went to the model, and no ghost action row
 * may linger. 0 disables the receipt entirely (tests that pin snapshots).
 */
export declare const CLAIM_RECEIPT_MS = 1200;
/**
 * snapshots carry the full text only for ordinary
 * messages. A very large paste stays out of every queue snapshot and is
 * fetched once when the user opens the full-text viewer (`queue-view`), so a
 * queue change never re-sends a multi-megabyte control payload. The threshold
 * is in UTF-16 code units (JS string length).
 */
export declare const QUEUE_SNAPSHOT_TEXT_MAX: number;
export interface QueueProjectionItem {
    id: string;
    kind: QueueItemKind;
    state: QueueItemState;
    /** Owning authority plus claim state; absent on older snapshots. */
    phase: QueueItemPhase;
    summary: string;
    cancellable: boolean;
    steerable: boolean;
    /**
     * queue/steer interaction: full user-visible text for the
     * read-only full-text view. Absent for image-only rows whose content
     * cannot be presented as composer text. The text is not a second message
     * authority — it is the same Inbox/message content this snapshot projects.
     */
    text?: string;
    /** Editable through the existing edit-to-composer / splice seam. */
    editable: boolean;
    /** Has a full text that the queue pane may show in the shared viewer. */
    viewable: boolean;
}
export declare class SubmissionQueueProjection {
    private readonly metadata;
    /**
     * Real claim receipts: identity → what the host proved it delivered. Kept
     * separately from `metadata` because the host removes the identity before
     * announcing the claim; the receipt is dropped on the next snapshot after
     * `CLAIM_RECEIPT_MS` (and immediately on discard).
     */
    private readonly claimed;
    private claimsChanged?;
    /** The projection survives a session switch. Receipts and their next wake-up
     * belong only to the window that observed the claims. */
    watchClaims(refresh: () => void): () => void;
    register(id: string, kind: QueueItemKind, summary: string, text?: string): void;
    /** 编辑回装时解析 staged 条目的完整文本。 */
    textOf(id: string): string | undefined;
    /**
     * Capture a live row's presentation metadata before a host mutation. The
     * lifecycle's public `agent/inbox/discarded` listener forgets metadata
     * synchronously during `inbox.remove`, so a caller that re-labels the same
     * identity after a remove must carry the captured kind/summary itself.
     */
    rowMetadata(id: string): {
        kind: QueueItemKind;
        summary: string;
    } | undefined;
    /**
     * Relabel a live row after the host reports its actual pending target. The
     * registered summary/text stay (they describe the same message); only the
     * kind changes, e.g. a steer re-routed to next-turn during an abort must not
     * keep presenting as an in-turn steer. Without prior metadata the fallback
     * summary is registered so the row is still readable.
     */
    retype(id: string, kind: QueueItemKind, fallbackSummary: string): void;
    forget(id: string): void;
    discard(id: string): void;
    /**
     * Record a REAL `agent/inbox/claimed` notification for one identity. Called
     * from the lifecycle listener (and from our own dispatch when the claim
     * arrives while `followup`/`steer` throws). The row becomes a read-only
     * 认领中 / 已插话 receipt for `CLAIM_RECEIPT_MS`.
     */
    noteClaim(id: string, message: unknown, at?: number): void;
    /** Drop an expired receipt (or all of them). */
    pruneClaims(now?: number, ttlMs?: number): void;
    /** Test/diagnostic view of the live receipts. */
    claimReceipts(now?: number): {
        id: string;
        kind: QueueItemKind;
        summary: string;
    }[];
    pendingCount(agent: Agent | null, lane: SubmitLane): number;
    snapshot(agent: Agent | null, lane?: SubmitLane): QueueProjectionItem[];
}
export declare function messageId(message: unknown): string | undefined;
/**
 * Read a message's text/image content parts without interpreting them: the
 * queue snapshot and the edit loader both consume this same shape, so the
 * full-text view and edit text can never diverge from the projected message.
 */
export declare function messageTextParts(message: unknown): {
    texts: string[];
    images: number;
};
/**
 * A row is editable only when EVERY content part is a text block. The live
 * edit replacement is text-only (one `{type:'text'}` part), so a message that
 * also carries a `file` block or any future merge-extensible non-text part
 * would silently lose that part on write-back. Such rows keep `v` (view) but
 * must not advertise `e` (edit).
 */
export declare function isPlainTextMessage(message: unknown): boolean;
/** Producer-injected message (the manual-shell carrier, host context
 * injections): queued model-facing context, never a user submission for queue
 * presentation. 0.1.7-rc.2 replaced the shared `kind: 'plugin'` catch-all with
 * per-producer kinds in the merge-extensible `MessageSourceMap`, so the
 * predicate is the same one the presentation fold uses for human text: only
 * `kind: 'user'` is a user submission. */
/**
 * A real user submission: present non-user `source.kind` values are host
 * context injections (the manual-shell carrier, host context), and older human
 * messages without a `source` field are still user rows.
 */
export declare function isUserQueueRow(message: unknown): boolean;
export declare function isContextInjection(message: unknown): boolean;
export declare function messageSummary(message: unknown): string;
/** Content-based kind for a row whose local metadata is unavailable. */
export declare function inferKind(message: unknown): QueueItemKind;
