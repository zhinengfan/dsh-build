import type { Agent } from '@deepseek-ai/dsh-agent';
import type { EntryAddress, PresentationEvent, TuiAction } from './types.js';
/** The host never hands the approval/asked audit ID to this waterfall.
 * Even repeated calls without a callId have distinct callbacks and signals. */
export declare class ApprovalAnswerer {
    private readonly owner;
    private readonly push;
    private readonly pending;
    constructor(owner: EntryAddress, push: (event: PresentationEvent) => void);
    install(agent: Agent): () => void;
    decide(action: Extract<TuiAction, {
        type: 'approve' | 'deny';
    }>): boolean;
    repushPending(): void;
    pendingCount(): number;
    pendingKeys(): string[];
    clear(): void;
}
