import { type ReceiptSink, type SubmissionSource } from '../runtime/submission-receipt.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { type SelectedFile } from '../runtime/command-attachments.js';
import { type SubmitImagePayload, type TuiAction } from '../types.js';
import { type RuntimeState } from '../runtime/state.js';
/**
 * One ordinary user-message submission funnel (text or images). The `submit`
 * action and the host-resolved native head-skill branch share this exact
 * path so the serialized SubmitLane, image admission,
 * capability gating, queue projection and accepted/rejected receipts cannot
 * diverge.
 */
export declare function submitOrdinaryUserMessage(ctx: Context, state: RuntimeState, logger: Logger, agent: Agent | null, text: string, images: SubmitImagePayload[], actionSubmissionId: string | undefined, scope: 'queue' | 'steer' | 'text-only' | undefined, files?: readonly SelectedFile[], source?: SubmissionSource, admitted?: {
    stopEpoch: number;
    turn: number;
} | undefined, receipt?: ReceiptSink): void;
export declare function handleSubmitAction(ctx: Context, state: RuntimeState, logger: Logger, action: TuiAction, agent: Agent | null): boolean;
type Quote = Extract<TuiAction, {
    type: 'message-quote';
}>;
export declare function handleSelectionQuote(root: RuntimeState, agent: Agent | null, action: Quote): Promise<void>;
export declare function handleComposerUtilityAction(ctx: Context, state: RuntimeState, logger: Logger, action: TuiAction, agent: Agent | null): boolean;
export declare function handleCommandSubmissionAction(ctx: Context, state: RuntimeState, logger: Logger, action: TuiAction): boolean;
export {};
