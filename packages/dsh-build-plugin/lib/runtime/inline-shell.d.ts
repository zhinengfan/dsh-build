import type { Context, Logger } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { ReceiptSink } from './submission-receipt.js';
import { type RuntimeState } from './state.js';
import { type ShellLifecycleEvent, type TuiAction } from '../types.js';
type Submit = Extract<TuiAction, {
    type: 'shell-execute';
}>;
export interface ActiveInlineShell {
    sessionId: string;
    receipt: ReceiptSink;
    controller: AbortController;
    running: ShellLifecycleEvent;
    done: Promise<void>;
}
export declare function repushInlineShells(state: RuntimeState, sessionId: string): void;
export declare function abortInlineShellForSession(state: RuntimeState, sessionId: string): void;
/** Close admission in the caller before draining, while the sessions can still accept results. */
export declare function stopInlineShells(state: RuntimeState, sessionId?: string): Promise<void>;
export declare function runInlineShell(ctx: Context, state: RuntimeState, logger: Logger, agent: Agent, action: Submit, receipt?: ReceiptSink): Promise<void>;
export {};
