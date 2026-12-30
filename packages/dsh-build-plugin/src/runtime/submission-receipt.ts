import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { Session, SessionEvent, UserMessage } from '@deepseek-ai/dsh-session';
import { messageId } from './submission-queue.js';
import { RESYNC_CONTROL_SEQ, type EntryAddress, type PresentationEvent, type TuiAction } from '../types.js';
import { currentLiveEntryOf, liveTableOf, type LiveSessionEntry, type RuntimeState } from './state.js';
import { pushControlNew } from './window-control.js';

export interface ReceiptSink {
  (event: PresentationEvent, phase?: 'progress'): void;
  preparing?(cancel?: () => boolean): void;
}

interface Settlement {
  acceptance: SubmissionAcceptance;
  messageId?: string;
  canSendText?: boolean;
  retainedImages?: boolean;
  restore?: false;
  restoreText?: false;
}

interface Cursor {
  pending?: number;
  settled: number;
  parent?: { attempt: number; finish: (result?: Settlement) => void };
  side?: { opening: string; entry?: EntryAddress };
  result?: Settlement;
  preparation?: { opening?: string; cancel: () => boolean };
}

/** One ledger per live handle. IDs are opaque (commands, images, shell, etc.),
 * so only attempts within one ID are ordered. Never retain the input. */
export class SubmissionLedger {
  private readonly attempts = new Map<string, Cursor>();
  readonly deferred: PresentationEvent[] = [];

  canBegin(id: string, attempt: number): boolean {
    const cursor = this.attempts.get(id);
    return !!id && Number.isSafeInteger(attempt) && attempt > 0
      && !cursor?.pending && cursor?.result?.acceptance !== 'unknown'
      && (!cursor || attempt > cursor.settled)
      && (!cursor?.parent || cursor.parent.attempt === attempt);
  }

  hasSettled(id: string, attempt: number): boolean {
    const cursor = this.attempts.get(id);
    return Number.isSafeInteger(attempt) && attempt > 0 && !!cursor && attempt <= cursor.settled;
  }

  lookup(id: string): Readonly<Cursor> | undefined {
    return this.attempts.get(id);
  }

  preparing(id: string, attempt: number, cancel?: () => boolean, opening?: string): void {
    const cursor = this.attempts.get(id);
    if (cursor?.pending === attempt) cursor.preparation = cancel && { cancel, opening };
  }

  /** A /btw retry must still refer to the same drawer and, once mounted,
   * the same receiving handle. The draft and watermark stay on the parent. */
  bindSide(id: string, attempt: number, opening: string, entry?: EntryAddress): boolean {
    const cursor = this.attempts.get(id);
    if (!cursor || cursor.pending !== attempt || (cursor.side && cursor.side.opening !== opening)) return false;
    const side = cursor.side ??= { opening };
    if (entry) {
      if (side.entry && (side.entry.sessionId !== entry.sessionId || side.entry.instance !== entry.instance)) return false;
      side.entry = { sessionId: entry.sessionId, instance: entry.instance };
    }
    return true;
  }

  /** Bind the parent's pending slot before dispatch. Only this attempt may
   * claim the child slot, and only its final receipt settles both entries. */
  linkParent(id: string, attempt: number, finish: (result?: Settlement) => void): boolean {
    const cursor = this.attempts.get(id) ?? { settled: 0 };
    if (cursor.parent || !this.canBegin(id, attempt)) return false;
    cursor.parent = { attempt, finish };
    this.attempts.set(id, cursor);
    return true;
  }

  begin(id: string, attempt: number): ((result?: Settlement) => boolean) | undefined {
    if (!this.canBegin(id, attempt)) return;
    const cursor = this.attempts.get(id) ?? { settled: 0 };
    cursor.pending = attempt;
    this.attempts.set(id, cursor);
    return result => {
      if (cursor.pending !== attempt) return false;
      cursor.settled = attempt;
      cursor.result = result;
      delete cursor.pending;
      delete cursor.preparation;
      const parent = cursor.parent;
      delete cursor.parent;
      parent?.finish(result);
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
  if (!finish) {
    const pending = entry.submissions.lookup(submissionId)?.pending;
    if (pending && attempt > pending && Number.isSafeInteger(attempt)) {
      status(state, entry, submissionId, attempt, { acceptance: 'pending', pendingAttempt: pending });
    }
    return;
  }
  let settled = false;
  const sink: ReceiptSink = (event, phase) => {
    const data = event.payload;
    if (!data || typeof data !== 'object' || Array.isArray(data) || data.submissionId !== submissionId) {
      throw new Error('Submission receipt identity mismatch');
    }
    if (settled) return;
    if (phase === 'progress') {
      if (currentLiveEntryOf(state) !== entry) return;
    } else {
      const acceptance = data.acceptance === 'unknown' ? 'unknown'
        : data.acceptance === 'accepted' || event.kind.endsWith('-accepted') ? 'accepted' : 'not-accepted';
      if (!finish({
        acceptance,
        ...(typeof data.messageId === 'string' ? { messageId: data.messageId } : {}),
        ...(data.canSendText === true ? { canSendText: true } : {}),
        ...(data.retainedImages === true ? { retainedImages: true } : {}),
        ...(data.restore === false ? { restore: false } : {}),
        ...(data.restoreText === false ? { restoreText: false } : {}),
      })) return;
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
  sink.preparing = cancel => entry.submissions.preparing(submissionId, attempt, cancel);
  return sink;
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

function status(
  state: RuntimeState, entry: LiveSessionEntry, submissionId: string, attempt: number,
  data: { acceptance: SubmissionAcceptance | 'pending'; pendingAttempt?: number; evidence?: string; recipient?: string },
) {
  entry.submissions.deferred.push({
    seq: RESYNC_CONTROL_SEQ, control: true, kind: 'submission-status', sessionId: entry.sessionId,
    payload: { ...data, submissionId, attempt, instance: entry.instance },
  });
  flushSubmissionReceipts(state, entry);
}

/** Look up the original message only. Never infer a refusal from an empty
 * Inbox: the host may already have claimed or withdrawn the message. */
function deliveryEvidence(agent: Agent, id: string) {
  const queues = { 'next-step': [] as boolean[], 'next-turn': [] as boolean[] };
  let evidence: 'queued' | 'withdrawn' | undefined;
  try {
    for (const event of agent.session.snapshotEvents()) {
      if (event.type === 'user/message' && messageId(event.data) === id) return 'user';
      if (event.type !== 'agent/inbox/spliced') continue;
      const { target, start, removedCount, inserted, outcome } = event.data;
      const added = inserted.map(item => messageId(item) === id);
      const removed = queues[target].splice(start, removedCount ?? 0, ...added);
      if (removed.includes(true) && outcome === 'canceled') evidence = 'withdrawn';
      if (added.includes(true)) evidence = 'queued';
    }
    if ([...agent.inbox.nextTurn, ...agent.inbox.nextStep].some(item => messageId(item) === id)) return 'queued';
  } catch { /* an unavailable record cannot prove non-delivery */ }
  return evidence;
}

export function checkSubmission(state: RuntimeState, action: Extract<TuiAction, { type: 'submission-check' | 'submission-cancel' }>) {
  const { submissionId, attempt, origin } = action;
  const owner = currentLiveEntryOf(state);
  if (!owner || !origin || origin.sessionId !== owner.sessionId || origin.instance !== owner.instance
      || !submissionId || !Number.isSafeInteger(attempt) || attempt < 1) return;
  const cursor = owner.submissions.lookup(submissionId);
  if (cursor?.pending === attempt) {
    if (action.type === 'submission-cancel' && !cursor.preparation?.opening && cursor.preparation?.cancel()) return;
    return status(state, owner, submissionId, attempt, { acceptance: 'pending', pendingAttempt: attempt });
  }
  const result = cursor?.settled === attempt ? cursor.result : undefined;
  const side = cursor?.side;
  const target = side ? state.sideChats?.recipient(owner.handle.agent, side.opening) : owner;
  const original = !side || (side.entry && target?.instance === side.entry.instance && target.sessionId === side.entry.sessionId);
  const evidence = original && target && result?.messageId && result.acceptance === 'unknown'
    ? deliveryEvidence(target.handle.agent, result.messageId) : undefined;
  status(state, owner, submissionId, attempt, {
    ...result, acceptance: evidence ? 'accepted' : result?.acceptance ?? 'unknown',
    ...(evidence ? { evidence } : {}),
    ...(side?.entry || !side ? { recipient: side?.entry?.sessionId ?? owner.sessionId } : {}),
  });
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
