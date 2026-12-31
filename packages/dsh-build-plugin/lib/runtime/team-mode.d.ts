import type { Context } from '@deepseek-ai/cordis';
import type { JsonValue, TuiAction } from '../types.js';
type Action = Extract<TuiAction, {
    type: 'team-mode';
}>;
interface Root {
    /** Undefined once the root, its window or its projection can no longer be verified. */
    read(): boolean | undefined;
    set(enabled: boolean): Promise<void>;
}
/** One root instance owns the receipt and the outstanding write across window rebinds. */
export declare class TeamMode {
    private readonly ctx;
    private entry;
    private revision;
    private stage;
    private target?;
    private detail?;
    private refused?;
    private publish?;
    constructor(ctx: Context);
    get saving(): boolean;
    private read;
    bind(publish: () => void): () => void;
    snapshot(enabled: boolean): JsonValue;
    private report;
    apply(action: Action, root: Root): Promise<void>;
}
export {};
