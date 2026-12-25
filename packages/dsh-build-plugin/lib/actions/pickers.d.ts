import type { Agent } from '@deepseek-ai/dsh-agent';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { type TuiAction } from '../types.js';
import { type RuntimeState } from '../runtime/state.js';
export declare function handlePickerAction(ctx: Context, state: RuntimeState, logger: Logger, action: TuiAction): boolean;
export declare function handleAgentPresetAction(ctx: Context, state: RuntimeState, action: TuiAction, agent: Agent | null): boolean;
