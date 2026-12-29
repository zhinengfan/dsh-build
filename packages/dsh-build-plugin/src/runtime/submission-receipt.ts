import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { Session, SessionEvent, UserMessage } from '@deepseek-ai/dsh-session';
import { messageId } from './submission-queue.js';
import type { PresentationEvent, TuiAction } from '../types.js';
import { currentLiveEntryOf, liveTableOf, type LiveSessionEntry, type RuntimeState } from './state.js';
import { pushControlNew } from './window-control.js';

export type ReceiptSink = (event: PresentationEvent, phase?: 'progress') => void;

/** One ledger per live handle. IDs are opaque (commands, images, shell, etc.),
 * so only attempts within one ID are ordered. Never retain the input. */
export class SubmissionLedger {
  private readonly attempts = new Map<string, {
    pending?: number;
    settled: number;
    parent?: { attempt: number; finish: () => void };
  }>();
  readonly deferred: PresentationEvent[] = [];

  canBegin(id: string, attempt: number): boolean {
    const cursor = this.attempts.get(id);
    return !!id && Number.isSafeInteger(attempt) && attempt > 0
      && !cursor?.pending && (!cursor || attempt > cursor.settled)
      && (!cursor?.parent || cursor.parent.attempt === attempt);
  }

  hasSettled(id: string, attempt: number): boolean {
    const cursor = this.attempts.get(id);
    return !!cursor && attempt <= cursor.settled;
  }

  /** Bind the parent's pending slot before dispatch. Only this attempt may
   * claim the child slot, and only its final receipt settles both entries. */
  linkParent(id: string, attempt: number, finish: () => void): boolean {
    const cursor = this.attempts.get(id) ?? { settled: 0 };
    if (cursor.parent || !this.canBegin(id, attempt)) return false;
    cursor.parent = { attempt, finish };
    this.attempts.set(id, cursor);
    return true;
  }

  begin(id: string, attempt: number): (() => boolean) | undefined {
    if (!this.canBegin(id, attempt)) return;
    const cursor = this.attempts.get(id) ?? { settled: 0 };
    cursor.pending = attempt;
    this.attempts.set(id, cursor);
    return () => {
      if (cursor.pending !== attempt) return false;
      cursor.settled = attempt;
      delete cursor.pending;
      const parent = cursor.parent;
      delete cursor.parent;
      parent?.finish();
      return true;
    };
  }
}

/** The host outcome belongs to the source entry even if the recipient is
 * another pane. Visibility controls delivery of the receipt only. */
export function claimSubmission(
  state: RuntimeState,
  action: Pick<TuiAction, 'attempt' | 'origin'> & { submissionId?: string },
): ReceiptSink | undefined {
  const { submissionId, attempt } = action;
  // Local actions without a composer draft have no pending copy to settle.
  if (submissionId === undefined && !action.origin) return event => pushControlNew(state, event);
  const entry = currentLiveEntryOf(state);
  if (!entry || submissionId === undefined || attempt === undefined) return;
  if (action.origin && (action.origin.sessionId !== entry.sessionId
    || action.origin.instance !== entry.instance)) return;
  const finish = entry.submissions.begin(submissionId, attempt);
  if (!finish) return;
  let settled = false;
  return (event, phase) => {
    const data = event.payload;
    if (!data || typeof data !== 'object' || Array.isArray(data) || data.submissionId !== submissionId) {
      throw new Error('Submission receipt identity mismatch');
    }
    if (settled) return;
    if (phase === 'progress') {
      if (currentLiveEntryOf(state) !== entry) return;
    } else {
      if (!finish()) return;
      settled = true;
    }
    if (state.disposed || liveTableOf(state).get(entry.sessionId) !== entry) return;
    entry.submissions.deferred.push({
      ...event,
      sessionId: entry.sessionId,
      payload: { ...data, instance: entry.instance, attempt },
    });
    flushSubmissionReceipts(state, entry);
  };
}

export function flushSubmissionReceipts(state: RuntimeState, entry: LiveSessionEntry): void {
  const { deferred } = entry.submissions;
  while (deferred.length && !state.disposed && state.tuiReady && state.native
    && currentLiveEntryOf(state) === entry && (!state.deliveredWindow || state.deliveredWindow.instance === entry.instance)) {
    // A throwing bridge may already have accepted this receipt. Never replay
    // it or run the submission again in response to the transport error.
    pushControlNew(state, deferred.shift()!);
  }
}

/** Composer that owns a draft submitted to another pane. */
export interface SubmissionSource {
  state: RuntimeState;
  agent: Agent;
  current(): boolean;
}

/** Return false before handing off an expired steer so the composer keeps its original draft. */
export function deliverSubmission(
  state: RuntimeState, agent: Agent, admitted: number, mode: 'queue' | 'steer', message: UserMessage,
): boolean {
  const stopped = state.submitLane.stopEpoch(agent) !== admitted;
  if (mode === 'steer') {
    if (stopped || agent.status !== 'running') return false;
    agent.steer(message);
  } else if (stopped) {
    agent.send(message, 'next-turn', false);
  } else {
    agent.followup(message);
  }
  return true;
}

export type SubmissionAcceptance = 'accepted' | 'not-accepted' | 'unknown';

/** Observe the official post-commit append boundary for one synchronous
 * handoff. A receipt fact only; no message copy, log rewrite, or retry.
 * Session.append invokes these observers synchronously after its log push.
 * The observer remains decisive even if the Inbox has already been claimed.
 */
export function observeSubmissionAcceptance(agent: Agent, id: string) {
  let committed = false;
  let observing = false;
  let dispose: (() => void) | undefined;
  const ctx = agent.ctx as Context | undefined;
  if (ctx?.on !== undefined) {
    dispose = ctx.on('session/event', (session: Session, event: SessionEvent) => {
      if (session === agent.session && event.type === 'agent/inbox/spliced'
        && event.data.inserted.some((message) => messageId(message) === id)) committed = true;
    });
    observing = true;
  }
  return {
    accepted: () => { committed = true; },
    acceptance: (): SubmissionAcceptance => {
      if (committed) return 'accepted';
      // The public Inbox is a second authoritative positive signal, useful
      // when an observer surface is unavailable. Absence alone proves nothing.
      try {
        if ([...agent.inbox.nextTurn, ...agent.inbox.nextStep].some((message) => messageId(message) === id)) {
          return 'accepted';
        }
      } catch { /* unavailable seam: report unknown below */ }
      return observing ? 'not-accepted' : 'unknown';
    },
    dispose: () => dispose?.(),
  };
}
