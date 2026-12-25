import type { Context } from '@deepseek-ai/cordis';
import type { RuntimeState } from '../runtime/state.js';
import type { TuiAction } from '../types.js';
export declare function handleConfigSave(ctx: Context, state: RuntimeState, action: Extract<TuiAction, {
    type: 'config-save';
}>): void;
