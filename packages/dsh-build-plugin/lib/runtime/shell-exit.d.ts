import type { SessionEvent } from '@deepseek-ai/dsh-session';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { SHELL_EXIT_RECORD } from '../types.js';
declare module '@deepseek-ai/dsh-session/types' {
    interface PluginRecordMap {
        [SHELL_EXIT_RECORD]: string[];
    }
}
export declare function hasShellRecord(events: readonly {
    type: string;
    data: unknown;
}[]): boolean;
export declare function pendingShellCheckpoint(events: readonly SessionEvent[], inheritedEventCount: number): import("@deepseek-ai/dsh-session").PluginRecord | undefined;
/** A recorded execution is history. Only this session's carrier and Inbox
 * can prove delivery. A legacy checkpoint is never an instruction to send. */
export declare function shellDeliveries(events: readonly SessionEvent[], inherited: number, inbox: Pick<Agent['inbox'], 'nextStep' | 'nextTurn'>): Map<string, "queued" | "unknown" | "claimed" | "withdrawn">;
