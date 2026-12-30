import type { Agent } from '@deepseek-ai/dsh-agent';
import type { UserMessage } from '@deepseek-ai/dsh-session';
import { type EntryAddress, type PresentationEvent, type TuiAction } from '../types.js';
import { type LiveSessionEntry, type RuntimeState } from './state.js';
export interface ReceiptSink {
    (event: PresentationEvent, phase?: 'progress'): void;
    preparing?(cancel?: () => boolean): void;
}
interface Settlement {
    acceptance: SubmissionAcceptance;
    messageId?: string;
    canSendText?: boolean;
    retainedImages?: boolean;
    restore?: false;
    restoreText?: false;
}
interface Cursor {
    pending?: number;
    settled: number;
    parent?: {
        attempt: number;
        finish: (result?: Settlement) => void;
    };
    side?: {
        opening: string;
        entry?: EntryAddress;
    };
    result?: Settlement;
    preparation?: {
        opening?: string;
        cancel: () => boolean;
    };
}
/** One ledger per live handle. IDs are opaque (commands, images, shell, etc.),
 * so only attempts within one ID are ordered. Never retain the input. */
export declare class SubmissionLedger {
    private readonly attempts;
    readonly deferred: PresentationEvent[];
    canBegin(id: string, attempt: number): boolean;
    hasSettled(id: string, attempt: number): boolean;
    lookup(id: string): Readonly<Cursor> | undefined;
    preparing(id: string, attempt: number, cancel?: () => boolean, opening?: string): void;
    /** A /btw retry must still refer to the same drawer and, once mounted,
     * the same receiving handle. The draft and watermark stay on the parent. */
    bindSide(id: string, attempt: number, opening: string, entry?: EntryAddress): boolean;
    /** Bind the parent's pending slot before dispatch. Only this attempt may
     * claim the child slot, and only its final receipt settles both entries. */
    linkParent(id: string, attempt: number, finish: (result?: Settlement) => void): boolean;
    begin(id: string, attempt: number): ((result?: Settlement) => boolean) | undefined;
}
/** The host outcome belongs to the source entry even if the recipient is
 * another pane. Visibility controls delivery of the receipt only. */
export declare function claimSubmission(state: RuntimeState, action: Pick<TuiAction, 'attempt' | 'origin'> & {
    submissionId?: string;
}): ReceiptSink | undefined;
export declare function flushSubmissionReceipts(state: RuntimeState, entry: LiveSessionEntry): void;
/** Look up the original message only. Never infer a refusal from an empty
 * Inbox: the host may already have claimed or withdrawn the message. */
export declare function deliveryEvidence(agent: Agent, id: string, from?: number): "user" | "queued" | "claimed" | "withdrawn" | "ended" | undefined;
export declare function checkSubmission(state: RuntimeState, action: Extract<TuiAction, {
    type: 'submission-check' | 'submission-cancel';
}>): void;
/** Composer that owns a draft submitted to another pane. */
export interface SubmissionSource {
    state: RuntimeState;
    agent: Agent;
    current(): boolean;
}
/** Return false before handing off an expired steer so the composer keeps its original draft. */
export declare function deliverSubmission(state: RuntimeState, agent: Agent, admitted: {
    stopEpoch: number;
    turn: number;
}, mode: 'queue' | 'steer', message: UserMessage): boolean;
export type SubmissionAcceptance = 'accepted' | 'not-accepted' | 'unknown';
/** A synchronous RC2 send appends its splice before waking the driver.
 * On a throw, refusal requires an unchanged, readable log length across that
 * exact call. A silent listener, timer or missing row is never enough. */
export declare function observeSubmissionAcceptance(agent: Agent, id: string): {
    before: number | undefined;
    readonly inserted: boolean;
    readonly claimed: boolean;
    readonly discarded: boolean;
    readonly location: "next-step" | "next-turn" | undefined;
    accepted: () => void;
    acceptance: (threw?: boolean) => SubmissionAcceptance;
    dispose: () => void;
};
export {};
