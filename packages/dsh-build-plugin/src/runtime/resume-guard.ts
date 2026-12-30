import { t } from '../i18n.js';

export type LeaveReason = 'switch' | 'archive' | 'restore' | 'delete' | 'replace' | 'preset' | 'close-side' | 'quit';
export type LeaveLoss = {
  id: string;
  kind: 'turn' | 'queue' | 'claimed' | 'draft' | 'form' | 'shell' | 'shell_result' | 'terminal'
    | 'request' | 'pending' | 'unknown' | 'job' | 'unreadable';
  version?: string;
};
export type LeaveDecision =
  | { kind: 'keep' }
  | { kind: 'block'; hint: string }
  | { kind: 'confirm'; items: string; key: string };

/** Switches keep the live handle and its editors. Archive and replacement
 * must not discard work. Only an explicit discard can end a pane or process. */
export function decideLeave(reason: LeaveReason, {
  transitionInProgress, losses = [],
}: { transitionInProgress?: boolean; losses?: readonly LeaveLoss[] }): LeaveDecision {
  if (transitionInProgress) return { kind: 'block', hint: t('resume.guard.transition') };
  if (reason === 'restore') return { kind: 'keep' };
  const affected = losses.filter(({ kind }) => {
    if (reason === 'switch') return kind === 'form' || kind === 'unreadable';
    // RC2 replaces the preset context in-place, keeping the same editor.
    if (reason === 'preset') return kind !== 'draft';
    return true;
  });
  if (!affected.length) return { kind: 'keep' };
  // The delete prompt already names the single selected session. Keep its
  // warning short, but retain every owner and version in the confirmation.
  const items = [...new Set(affected.map(({ id, kind }) => {
    const label = t('cmd.exit.' + kind);
    return reason === 'delete' || !id ? label : id + ' · ' + label;
  }))].join(' · ');
  if (reason === 'quit' || reason === 'close-side' || reason === 'delete') {
    return { kind: 'confirm', items, key: JSON.stringify(affected) };
  }
  return { kind: 'block', hint: t('resume.guard.protected', { items }) };
}

/** The last turn boundary wins. Only an open turn since this handle
 * loaded is at risk. A broken sequence number cannot prove a cold tail. */
export function openDurableTurnStartSeq(
  events: ArrayLike<{ type?: unknown; seq?: unknown }>, loadWatermark = 0,
): number | null {
  const watermark = Number.isFinite(loadWatermark) ? loadWatermark : 0;
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i];
    if (event?.type === 'turn/end') return null;
    if (event?.type === 'turn/start') {
      const { seq } = event;
      if (typeof seq !== 'number' || !Number.isFinite(seq)) return Number.POSITIVE_INFINITY;
      return seq >= watermark ? seq : null;
    }
  }
  return null;
}
