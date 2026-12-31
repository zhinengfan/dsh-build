import { setTimeout } from 'node:timers/promises';
import { gatherPickerSnapshot, type PickerGatherOptions } from '../../src/session-picker.js';
import { projectionRead } from './projections.js';
import type { PresentationEvent } from '../../src/types.js';

export async function waitForResumePicker(
  events: readonly PresentationEvent[],
  since: number,
): Promise<PresentationEvent | undefined> {
  const deadline = performance.now() + 2_000;
  while (true) {
    const picker = events.slice(since).filter(event => event.kind === 'resume_picker').at(-1);
    if (picker !== undefined || performance.now() >= deadline) return picker;
    await setTimeout(10);
  }
}

export const pickerProjections = {
  getProjections(data: { seq: number; blank?: boolean; nextStep?: unknown[]; nextTurn?: unknown[] }) {
    return projectionRead({
      sessionListMetadata: { blank: data.blank },
      inbox: { 'next-step': data.nextStep ?? [], 'next-turn': data.nextTurn ?? [] },
    }, data.seq - 1);
  },
};

export function pickerObservation(events: readonly unknown[], blank: boolean | undefined) {
  return { data: { blank, seq: events.length, inheritedEventCount: 0, readEvents: async () => events }, [Symbol.dispose]() {} };
}

export async function gatherRows(options: PickerGatherOptions) {
  return (await gatherPickerSnapshot(options)).sessions;
}
