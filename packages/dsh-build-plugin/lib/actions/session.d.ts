import type { Context, Logger } from '@deepseek-ai/cordis';
import { type PluginConfig, type TuiAction } from '../types.js';
import { type RuntimeState } from '../runtime/state.js';
export declare function handleForkAction(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, action: TuiAction): boolean;
export declare function handleResumeOrRewindAction(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, action: TuiAction): boolean;
