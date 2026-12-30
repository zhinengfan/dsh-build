import type { Context, Logger } from '@deepseek-ai/cordis';
import { createUserMessage } from '@deepseek-ai/dsh-llm';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { type QueueItemKind, type QueueProjectionItem } from './submission-queue.js';
import { type JsonValue } from '../types.js';
import { type LiveSessionEntry, type RuntimeState } from './state.js';
import { type SubmissionSource, type ReceiptSink } from './submission-receipt.js';
export declare function startWorkSurfaces(state: RuntimeState, entry: LiveSessionEntry, agent: Agent, logger: Logger, rootCtx?: Context): void;
export { projectionFor } from './submission-queue.js';
export declare function currentQueueItems(state: RuntimeState): QueueProjectionItem[];
export declare function queuePayload(state: RuntimeState, entry: LiveSessionEntry, items: QueueProjectionItem[]): JsonValue;
export declare function pushQueueSnapshot(state: RuntimeState): void;
export declare function registerQueuedMessage(state: RuntimeState, message: ReturnType<typeof createUserMessage>, kind: QueueItemKind, summary: string): void;
export declare function cancelQueueItem(state: RuntimeState, itemId: string, revision?: number): boolean;
export declare function steerQueueItem(state: RuntimeState, itemId: string): boolean;
export declare function submitTextViaLane(state: RuntimeState, agent: Agent, logger: Logger, text: string, deliveryMode: 'queue' | 'steer', submissionId?: string, source?: SubmissionSource, admitted?: {
    stopEpoch: number;
    turn: number;
}, settle?: ReceiptSink): void;
export declare function queueItemEditText(state: RuntimeState, itemId: string, revision?: number): string | undefined;
export declare function queueItemViewText(state: RuntimeState, itemId: string, revision?: number): string | undefined;
export declare function viewQueueItem(state: RuntimeState, itemId: string, revision?: number): boolean;
export declare function editQueueItem(state: RuntimeState, itemId: string, revision?: number): boolean;
export type QueueEditSyncResult = 'updated' | 'unchanged' | 'empty' | 'gone' | 'taken' | 'failed' | 'unavailable' | 'invalid';
export declare function syncQueueItemEdit(state: RuntimeState, itemId: string, text: string, revision?: number): QueueEditSyncResult;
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
    /** A restored row does not itself wake an idle Agent. */
    idleRestored?: boolean;
};
/**
 * Promotion is two synchronous operations. Keep the original and neighbours
 * alive across both, and never let the intermediate removal close the pane.
 */
export declare function sendNowQueueItem(state: RuntimeState, itemId: string, revision?: number): QueueDispatchResult;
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
export type ClearUnclaimedResult = UnclaimedQueueTally;
type ClearOutcome = 'removed' | 'changed' | 'failed' | 'unknown';
/** Work only through the confirmed snapshot, never a fresh second list.
 * A synchronous listener may change ownership or eligibility between rows. */
export declare function clearUnclaimedQueue(state: RuntimeState, target?: {
    agent: Agent;
    rows?: QueueProjectionItem[];
    report?: (row: QueueProjectionItem, result: ClearOutcome) => void;
}): ClearUnclaimedResult;
export declare const SNAPSHOT_PUSH_INTERVAL_MS = 1000;
