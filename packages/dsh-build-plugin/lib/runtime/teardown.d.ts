import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentCancelCause } from '@deepseek-ai/dsh-agent';
import type { TuiAction } from '../types.js';
import { type RuntimeState, type TeardownResult } from './state.js';
/** A fatal action arrives after Rust has returned the terminal. End ingress
 * synchronously before awaiting agent cancellation or persistence. */
export declare function handleTuiFatal(ctx: Context, state: RuntimeState, logger: Logger, action: Extract<TuiAction, {
    type: 'fatal';
}>): Promise<void>;
/**
 * Ordered teardown (idempotent). Runs on plugin unload (fiber disposal,
 * launcher SIGINT/SIGTERM) and on TUI quit. One shared run serves every
 * concurrent caller: the second quit cannot resolve early and report a clean
 * exit while the first teardown is still flushing.
 */
export declare function teardown(state: RuntimeState, cause: AgentCancelCause, logger: Logger): Promise<TeardownResult>;
