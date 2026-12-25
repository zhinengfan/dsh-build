import type { Agent } from '@deepseek-ai/dsh-agent';
import type { SessionEvent, UserMessage } from '@deepseek-ai/dsh-session';
import { appendPluginRecord, pluginRecordOf } from '@deepseek-ai/dsh-session-store';
import { isSettledShellCarrierMessage } from '../shell.js';
import { SHELL_EXIT_RECORD } from '../types.js';

declare module '@deepseek-ai/dsh-session/types' {
  interface PluginRecordMap {
    [SHELL_EXIT_RECORD]: string[];
  }
}

// The host clears the Inbox again when it disposes the Agent. Keep only references
// to the settled results that are still pending at the instant of normal quit.
export function savePendingShellResults(agent: Agent): void {
  const ids = agent.inbox.nextStep.filter(isSettledShellCarrierMessage).map((message) => message.id);
  if (ids.length > 0) appendPluginRecord(agent.session, SHELL_EXIT_RECORD, ids);
}

export function pendingShellCheckpoint(events: readonly SessionEvent[], inheritedEventCount: number) {
  for (let i = events.length - 1; i >= inheritedEventCount; i--) {
    const record = pluginRecordOf(events[i]!);
    if (record?.type === SHELL_EXIT_RECORD) return record;
  }
}

export function restorePendingShellResults(agent: Agent, events: readonly SessionEvent[]): void {
  const checkpoint = pendingShellCheckpoint(events, agent.session.inheritedEventCount);
  if (checkpoint === undefined) return;
  const ids: unknown = checkpoint.data;
  if (!Array.isArray(ids) || !ids.every((id): id is string => typeof id === 'string')) {
    throw new Error('Invalid pending Shell results in session log');
  }

  const pending = new Set<string>(ids);
  const originals = new Map<string, UserMessage>();
  for (const event of events) {
    if (event.type === 'user/message') {
      pending.delete(event.data.id);
    } else if (event.type === 'agent/inbox/spliced') {
      for (const message of event.data.inserted) {
        if (!pending.has(message.id)) continue;
        // A later insertion of the same identity is the durable receipt for
        // restoration, even if the host then claimed it without entering a step.
        if (event.seq > checkpoint.seq) pending.delete(message.id);
        else if (event.data.target === 'next-step' && isSettledShellCarrierMessage(message)) {
          originals.set(message.id, message);
        }
      }
    }
  }
  for (const message of agent.inbox.nextStep) pending.delete(message.id);
  for (const message of agent.inbox.nextTurn) pending.delete(message.id);
  for (const id of pending) {
    const original = originals.get(id);
    if (original === undefined) throw new Error('Missing pending Shell result in session log');
    agent.inject(original);
  }
}
