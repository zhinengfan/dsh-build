import type { Agent } from '@deepseek-ai/dsh-agent';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { SHELL_EXIT_RECORD } from '../types.js';
declare module '@deepseek-ai/dsh-session/types' {
    interface PluginRecordMap {
        [SHELL_EXIT_RECORD]: string[];
    }
}
export declare function savePendingShellResults(agent: Agent): void;
export declare function pendingShellCheckpoint(events: readonly SessionEvent[], inheritedEventCount: number): import("@deepseek-ai/dsh-session").PluginRecord | undefined;
export declare function restorePendingShellResults(agent: Agent, events: readonly SessionEvent[]): void;
