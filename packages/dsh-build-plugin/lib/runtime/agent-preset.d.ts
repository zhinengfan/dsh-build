import type { Context } from '@deepseek-ai/cordis';
import type { Agent, AgentSetup } from '@deepseek-ai/dsh-agent';
import type { TuiAction } from '../types.js';
import { type RuntimeState } from './state.js';
export declare function composePreset(ctx: Context, mode: 'new' | 'resume'): {
    id?: string;
    setup: AgentSetup;
};
type PresetSurface = 'badge' | 'picker' | {
    settingsRequest: string;
};
export declare function pushAgentPreset(ctx: Context, state: RuntimeState, agent: Agent, surface?: PresetSurface): Promise<void>;
export declare function bindDefaultPresetSave(ctx: Context, state: RuntimeState): (id: string, baseline: {
    explicit: string | null;
}, live: () => boolean, timedOut: () => boolean) => Promise<void>;
export declare function applyAgentPreset(ctx: Context, state: RuntimeState, action: Extract<TuiAction, {
    type: 'agent-preset-apply';
}>): void;
export {};
