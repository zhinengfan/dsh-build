import type { Agent } from '@deepseek-ai/dsh-agent';
import type { UserMessage } from '@deepseek-ai/dsh-session';
import type { PresentationEvent, TuiAction } from '../types.js';
import { type LiveSessionEntry, type RuntimeState } from './state.js';
export type ReceiptSink = (event: PresentationEvent, phase?: 'progress') => void;
/** One ledger per live handle. IDs are opaque (commands, images, shell, etc.),
 * so only attempts within one ID are ordered. Never retain the input. */
export declare class SubmissionLedger {
    private readonly attempts;
    readonly deferred: PresentationEvent[];
    canBegin(id: string, attempt: number): boolean;
    hasSettled(id: string, attempt: number): boolean;
    /** Bind the parent's pending slot before dispatch. Only this attempt may
     * claim the child slot, and only its final receipt settles both entries. */
    linkParent(id: string, attempt: number, finish: () => void): boolean;
    begin(id: string, attempt: number): (() => boolean) | undefined;
}
/** The host outcome belongs to the source entry even if the recipient is
 * another pane. Visibility controls delivery of the receipt only. */
export declare function claimSubmission(state: RuntimeState, action: Pick<TuiAction, 'attempt' | 'origin'> & {
    submissionId?: string;
}): ReceiptSink | undefined;
export declare function flushSubmissionReceipts(state: RuntimeState, entry: LiveSessionEntry): void;
/** Composer that owns a draft submitted to another pane. */
export interface SubmissionSource {
    state: RuntimeState;
    agent: Agent;
    current(): boolean;
}
/** Return false before handing off an expired steer so the composer keeps its original draft. */
export declare function deliverSubmission(state: RuntimeState, agent: Agent, admitted: number, mode: 'queue' | 'steer', message: UserMessage): boolean;
export type SubmissionAcceptance = 'accepted' | 'not-accepted' | 'unknown';
/** Observe the official post-commit append boundary for one synchronous
 * handoff. A receipt fact only; no message copy, log rewrite, or retry.
 * Session.append invokes these observers synchronously after its log push.
 * The observer remains decisive even if the Inbox has already been claimed.
 */
export declare function observeSubmissionAcceptance(agent: Agent, id: string): {
    accepted: () => void;
    acceptance: () => SubmissionAcceptance;
    dispose: () => void | undefined;
};
