import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { pluginRecordOf } from '@deepseek-ai/dsh-session-store';
import { isSettledShellCarrierMessage } from '../shell.js';
import { SHELL_EXIT_RECORD } from '../types.js';

declare module '@deepseek-ai/dsh-session/types' {
  interface PluginRecordMap {
    [SHELL_EXIT_RECORD]: string[];
  }
}

export function hasShellRecord(events: readonly { type: string; data: unknown }[]): boolean {
  return events.some(({ type, data }) => type === 'agent/inbox/spliced'
    && data !== null && typeof data === 'object' && 'inserted' in data
    && Array.isArray(data.inserted) && data.inserted.some(isSettledShellCarrierMessage));
}

// Historical checkpoints identify drafts to protect. They do not authorize delivery.
export function pendingShellCheckpoint(events: readonly SessionEvent[], inheritedEventCount: number) {
  for (let i = events.length - 1; i >= inheritedEventCount; i--) {
    const record = pluginRecordOf(events[i]!);
    if (record?.type === SHELL_EXIT_RECORD) return record;
  }
}
