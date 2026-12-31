import type { Context } from '@deepseek-ai/cordis';
import type { saveProfileSettings } from '../actions/config.js';
import { type TuiAction } from '../types.js';
import { deliveryToken } from './session-transition.js';
import type { RuntimeState } from './state.js';
type Action = Extract<TuiAction, {
    type: `auxiliary-${string}`;
}>;
export declare function openAuxiliaryPanel(ctx: Context, state: RuntimeState): void;
export declare function refreshAuxiliaryPanel(state: RuntimeState, provider?: string | null): void;
export declare function closeAuxiliaryPanel(state: RuntimeState, entry: ReturnType<typeof deliveryToken>['entry']): void;
export declare function handleAuxiliaryAction(state: RuntimeState, action: Action, save: typeof saveProfileSettings): void;
export {};
