import { Context, type Logger } from '@deepseek-ai/cordis';
import type { AgentCancelCause } from '@deepseek-ai/dsh-agent';
import { type ExitDrafts, type TuiAction } from '../types.js';
import { type RuntimeState, type TeardownResult } from './state.js';
/** A fatal action arrives after Rust has returned the terminal. End ingress
 * synchronously before awaiting agent cancellation or persistence. */
export declare function handleTuiFatal(ctx: Context, state: RuntimeState, logger: Logger, action: Extract<TuiAction, {
    type: 'fatal';
}>): Promise<void>;
export declare function confirmQuit(ctx: Context, state: RuntimeState, drafts?: ExitDrafts): boolean;
export declare function requestHangup(state: RuntimeState, exit: ((code: number) => void) | undefined): boolean;
export declare function bindHostShutdown(ctx: Context, state: RuntimeState, logger: Logger, exit: ((code: number) => void) | undefined): () => Promise<TeardownResult>;
/**
 * Plugin unload, host shutdown and TUI quit share one run. A second quit
 * cannot report a clean exit while the first teardown is still flushing.
 */
export declare function teardown(state: RuntimeState, cause: AgentCancelCause, logger: Logger): Promise<TeardownResult>;
