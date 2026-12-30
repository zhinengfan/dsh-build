import type { Agent } from '@deepseek-ai/dsh-agent';
import type { SessionEvent, UserMessage } from '@deepseek-ai/dsh-session';
import { type Delivery } from './delivery.js';
import { type EntryAddress, type PresentationEvent, type TuiAction } from '../types.js';
import { type LiveSessionEntry, type RuntimeState } from './state.js';
export interface ReceiptSink {
    (event: PresentationEvent, phase?: 'progress'): void;
    preparing?(cancel?: () => boolean): void;
}
interface Settlement {
    acceptance: SubmissionAcceptance;
    messageId?: string;
    recipient?: string;
    canSendText?: boolean;
    retainedImages?: boolean;
    restore?: false;
    restoreText?: false;
}
type Admission = {
    finish: (result?: Settlement) => boolean;
    reason?: never;
} | {
    finish?: never;
    reason: 'full' | 'retired' | 'pending' | 'stale';
};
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
    check?: boolean;
    preparation?: {
        opening?: string;
        cancel: () => boolean;
    };
}
/** Bound both the recent receipts and the terminal events waiting for a
 * hidden window. If every slot is still needed, decline new work. */
export declare class SubmissionLedger {
    private readonly attempts;
    readonly deferred: Map<string, PresentationEvent>;
    private retiredThrough;
    private reserve;
    checks(): Generator<{
        id: string;
        cursor: Cursor;
    }, void, unknown>;
    requireCheck(id: string): void;
    checked(id: string, attempt: number, evidence?: Delivery): void;
    canBegin(id: string, attempt: number): boolean;
    hasSettled(id: string, attempt: number): boolean;
    lookup(id: string): Readonly<Cursor> | undefined;
    /** The command that asked to leave is never itself an outstanding loss. */
    unresolved(except?: string): {
        pending: string[];
        unknown: string[];
    };
    preparing(id: string, attempt: number, cancel?: () => boolean, opening?: string): void;
    /** A /btw retry must still refer to the same drawer and, once mounted,
     * the same receiving handle. The draft and watermark stay on the parent. */
    bindSide(id: string, attempt: number, opening: string, entry?: EntryAddress): boolean;
    /** Bind the parent's pending slot before dispatch. Only this attempt may
     * claim the child slot, and only its final receipt settles both entries. */
    linkParent(id: string, attempt: number, finish: (result?: Settlement) => void): (() => boolean) | undefined;
    begin(id: string, attempt: number): Admission;
}
/** The host outcome belongs to the source entry even if the recipient is
 * another pane. Visibility controls delivery of the receipt only. */
export declare function claimSubmission(state: RuntimeState, action: Pick<TuiAction, 'attempt' | 'origin'> & {
    submissionId?: string;
}): ReceiptSink | undefined;
export declare function flushSubmissionReceipts(state: RuntimeState, entry: LiveSessionEntry): void;
export declare function deliveryEvidence(agent: Agent, id: string, from?: number): Delivery | undefined;
/** Queue steering reuses an ID. Only the later dispatch's suffix can
 * settle it. A missing handoff boundary cannot be reconstructed. */
export declare function reconcileDispatches(state: RuntimeState, agent: Agent, log: readonly SessionEvent[]): void;
export declare function checkSubmission(state: RuntimeState, action: Extract<TuiAction, {
    type: 'submission-check' | 'submission-cancel';
}>, lookup?: (agent: Agent, id: string) => Delivery | undefined): true | undefined;
/** On rebind the host log, pending requests and Inbox are already visible.
 * A lost receipt triggers a read for the original owner, never a retry. */
export declare function reconcileSubmissions(state: RuntimeState, entry: LiveSessionEntry, log?: readonly SessionEvent[]): void;
/** Composer that owns a draft submitted to another pane. */
export interface SubmissionSource {
    state: RuntimeState;
    agent: Agent;
    current(): boolean;
}
/** An already-admitted prompt belongs to the retained driver. A window
 * switch freezes new input only. A destructive transition, disposal or
 * replacement of that exact owner still invalidates the handoff. */
export declare function ownsSubmission(state: RuntimeState, entry: LiveSessionEntry, agent: Agent, origin: RuntimeState['deliveredWindow']): boolean;
/** Return false before handing off an expired steer so the composer keeps its original draft. */
export declare function deliverSubmission(entry: LiveSessionEntry, agent: Agent, admitted: {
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
