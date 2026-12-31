import type { SessionEvent } from '@deepseek-ai/dsh-session';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { pluginRecordOf } from '@deepseek-ai/dsh-session-store';
import { isSettledShellCarrierMessage } from '../shell.js';
import { SHELL_EXIT_RECORD } from '../types.js';
import { foldDelivery } from './delivery.js';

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

/** A recorded execution is history. Only this session's carrier and Inbox
 * can prove delivery. A legacy checkpoint is never an instruction to send. */
export function shellDeliveries(events: readonly SessionEvent[], inherited: number, inbox: Pick<Agent['inbox'], 'nextStep' | 'nextTurn'>) {
  const statuses = new Map<string, 'queued' | 'claimed' | 'withdrawn' | 'unknown'>();
  const checkpoint = pendingShellCheckpoint(events, inherited)?.data;
  if (Array.isArray(checkpoint)) {
    for (const id of checkpoint) if (typeof id === 'string' && id) statuses.set(id, 'unknown');
  }
  const { results } = foldDelivery(events, (item, _event, index) => index >= inherited && isSettledShellCarrierMessage(item));
  for (const [id, status] of results) {
    statuses.set(id, status === 'queued' ? 'unknown' : status === 'withdrawn' ? 'withdrawn' : 'claimed');
  }
  if (statuses.size) {
    for (const message of [...inbox.nextStep, ...inbox.nextTurn]) {
      if (isSettledShellCarrierMessage(message) && statuses.has(message.id) && statuses.get(message.id) !== 'withdrawn') {
        statuses.set(message.id, 'queued');
      }
    }
  }
  return statuses;
}
