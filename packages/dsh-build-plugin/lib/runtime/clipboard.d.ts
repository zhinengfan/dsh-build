import { type NativeBinding, type TuiAction } from '../types.js';
export interface CopyHostOptions {
    platform?: NodeJS.Platform;
    run?: (command: string, args: string[], text: string, signal: AbortSignal) => Promise<boolean>;
    tempDir?: string;
}
type CopyResult = {
    kind: 'clipboard';
} | {
    kind: 'file';
    path: string;
} | {
    kind: 'sent';
} | {
    kind: 'failed';
    reason: string;
};
type Target = {
    native: NativeBinding;
    connected(): boolean;
};
type Request = {
    text: string;
    target?: Target;
    options?: CopyHostOptions;
} & ({
    kind: 'manual';
} | {
    kind: 'selection';
    target: Target;
});
type Receipt = Extract<TuiAction, {
    type: 'terminal-copy-result';
}>;
export declare class ClipboardLane {
    private readonly timeoutMs;
    private readonly queue;
    private active?;
    private pending?;
    constructor(timeoutMs?: number);
    enqueue(request: Request): Promise<CopyResult>;
    private start;
    private write;
    private terminal;
    receive(native: NativeBinding | null, action: Receipt): void;
}
export declare const clipboard: ClipboardLane;
export declare function copyTextForUser(text: string, options?: CopyHostOptions): Promise<CopyResult>;
export {};
