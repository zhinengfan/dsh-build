import type { Context, Logger } from '@deepseek-ai/cordis';
import { type TuiAction } from '../types.js';
import type { RuntimeState } from './state.js';
type Action = Extract<TuiAction, {
    type: 'resume-delete';
}>;
export declare function noteSessionDeletion(state: RuntimeState, ids: readonly string[]): void;
export declare function runSessionDelete(ctx: Context, state: RuntimeState, logger: Logger, action: Action): Promise<void>;
export {};
