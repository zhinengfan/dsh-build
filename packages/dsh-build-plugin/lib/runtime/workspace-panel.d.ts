import type { Context, Logger } from '@deepseek-ai/cordis';
import { type PluginConfig, type TuiAction } from '../types.js';
import { type RuntimeState } from './state.js';
type PanelAction = Extract<TuiAction, {
    type: 'workspace';
}>;
type DetailAction = Extract<TuiAction, {
    type: 'resume-workspace';
}>;
export declare function releaseWorkspace(state: RuntimeState): void;
export declare function openWorkspace(ctx: Context, state: RuntimeState, from?: DetailAction): Promise<void>;
export declare function runWorkspaceAction(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, action: PanelAction | DetailAction): Promise<void>;
export {};
