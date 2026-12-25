import { type RuntimeState } from '../runtime/state.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { type TuiAction } from '../types.js';
export declare function handleWorkSurfaceAction(ctx: Context, state: RuntimeState, logger: Logger, action: TuiAction): boolean;
export declare function handleWindowNoticeAction(logger: Logger, action: TuiAction): boolean;
export declare function handleConfirmationAction(state: RuntimeState, logger: Logger, action: TuiAction): boolean;
export declare function handleResyncAction(state: RuntimeState, action: TuiAction): boolean;
export declare function handleTerminalAction(ctx: Context, state: RuntimeState, logger: Logger, action: TuiAction, agent: Agent | null): boolean;
