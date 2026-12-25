import type { Context } from '@deepseek-ai/cordis';
import { type TuiAction } from '../types.js';
import type { RuntimeState } from './state.js';
export declare class McpDiagnostics {
    private ctx;
    private state;
    private lifetime?;
    private manager?;
    private slots;
    private revision;
    private issue;
    private profile;
    constructor(ctx: Context, state: RuntimeState);
    close(): void;
    open(selected?: string): void;
    private watch;
    private readFailed;
    private configId;
    private refresh;
    private publish;
    action(action: Extract<TuiAction, {
        type: 'mcp';
    }>): void;
    private run;
}
