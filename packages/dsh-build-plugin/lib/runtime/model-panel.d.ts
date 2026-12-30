import type { Context } from '@deepseek-ai/cordis';
import { type ModelPickerScope, type PresentationEvent } from '../types.js';
import { type Capability, type Effort } from './model-catalog.js';
import { type RuntimeState } from './state.js';
export declare function closeModelPanel(state: RuntimeState, snapshotId?: number): void;
export declare function ownsModelPanel(state: RuntimeState, snapshotId: number): boolean;
export declare function beginModelPick(state: RuntimeState, snapshotId: number): AbortSignal | undefined;
export declare function buildModelPickerFlatEvent(ctx: Context, state: RuntimeState): Promise<PresentationEvent | undefined>;
export declare function showEfforts(ctx: Context, state: RuntimeState, route: {
    provider: string;
    model: string;
    efforts: Effort[];
    capability: Capability;
    scope: ModelPickerScope;
    requestId?: string;
    snapshotId?: number;
}): void;
type Result = {
    stage: 'failed';
    requestId: string;
    text?: string;
    outcome?: 'warning' | 'error';
} | {
    stage: 'resolved';
    requestId: string;
    provider: string;
    model: string;
    revision: number;
} | {
    stage: 'applied';
    requestId: string;
} | {
    stage: 'image';
    requestId?: string;
    provider: string;
    model: string;
    capability: Capability;
    drafts: readonly string[];
    queued: readonly string[];
};
export declare function pushModelPickerResult(state: RuntimeState, result: Result): void;
/** A selection-only update (null) reuses the open panel's provider reads. */
export declare function refreshModelPanel(ctx: Context, state: RuntimeState, provider?: string | null): void;
export declare function pushModelDetail(ctx: Context, state: RuntimeState, provider: string, model: string, known?: Capability): Promise<void>;
/** Only a user command can open a picker. Notifications refresh the exact bound view. */
export declare function watchModelCatalog(ctx: Context, state: RuntimeState): () => boolean;
export {};
