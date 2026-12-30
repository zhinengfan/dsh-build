import type { Agent } from '@deepseek-ai/dsh-agent';
import type { UserMessage } from '@deepseek-ai/dsh-session';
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
export function deliveryEvidence(agent: Agent, id: string, from = 0) {
  const queues = { 'next-step': [] as boolean[], 'next-turn': [] as boolean[] };
  let evidence: 'queued' | 'claimed' | 'withdrawn' | 'user' | 'ended' | undefined;
  let turn: number | undefined;
  let recordedTurn: number | undefined;
  try {
    for (const event of agent.session.snapshotEvents()) {
      if (event.type === 'turn/start') turn = event.data.turn;
      if (event.type === 'turn/end' && turn === event.data.turn) {
        if (recordedTurn !== undefined && recordedTurn === turn) evidence = 'ended';
        turn = undefined;
      }
      if (event.type === 'user/message' && messageId(event.data) === id && event.seq >= from) {
        evidence = 'user';
        recordedTurn = turn;
      }
      if (event.type !== 'agent/inbox/spliced') continue;
      const { target, start, removedCount, inserted, outcome } = event.data;
      const added = inserted.map(item => messageId(item) === id && event.seq >= from);
      const removed = queues[target].splice(start, removedCount ?? 0, ...added);
      if (removed.includes(true)) evidence = outcome === 'canceled' ? 'withdrawn' : 'claimed';
      if (added.includes(true)) evidence = 'queued';
    }
  } catch { /* An incomplete log cannot prove a refusal. */ }
  try {
    if ([...agent.inbox.nextTurn, ...agent.inbox.nextStep].some(item => messageId(item) === id)) return 'queued';
  } catch { /* Preserve a positive log result. */ }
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
  state: RuntimeState, agent: Agent, admitted: { stopEpoch: number; turn: number },
  mode: 'queue' | 'steer', message: UserMessage,
): boolean {
  const current = state.submitLane.admission(agent);
  const stopped = current.stopEpoch !== admitted.stopEpoch;
  if (mode === 'steer') {
    if (stopped || current.turn !== admitted.turn || !state.submitLane.canSteer(agent)) return false;
    agent.steer(message);
  } else if (stopped) {
    agent.send(message, 'next-turn', false);
  } else {
    agent.followup(message);
    // followup itself carries a wake, even when maintenance still looks idle.
    if (current.wake?.phase === 'pending') current.wake = { phase: 'requested' };
  }
  return true;
}

export type SubmissionAcceptance = 'accepted' | 'not-accepted' | 'unknown';

/** A synchronous RC2 send appends its splice before waking the driver.
 * On a throw, refusal requires an unchanged, readable log length across that
 * exact call. A silent listener, timer or missing row is never enough. */
export function observeSubmissionAcceptance(agent: Agent, id: string) {
  const { ctx, session } = agent;
  const disposers: Array<() => void> = [];
  let observing = false;
  let before: number | undefined;
  let committed = false;
  let inserted = false;
  let claimed = false;
  let discarded = false;
  let location: 'next-turn' | 'next-step' | undefined;
  try {
    before = session?.seq;
    if (ctx?.on) {
      disposers.push(ctx.on('session/event', (source, event) => {
        if (!session || source !== session) return;
        if (event.type === 'agent/inbox/spliced' && event.data.inserted.some(row => messageId(row) === id)) {
          location = event.data.target;
          committed = inserted = true;
          claimed = discarded = false;
        }
        if (event.type === 'user/message' && messageId(event.data) === id) inserted = committed = claimed = true;
      }));
      for (const name of ['agent/inbox/inserted', 'agent/inbox/claimed', 'agent/inbox/discarded'] as const) {
        disposers.push(ctx.on(name, ({ agent: source, message }: { agent: Agent; message: UserMessage }) => {
          if (source !== agent || messageId(message) !== id) return;
          if (name !== 'agent/inbox/discarded') inserted = committed = true;
          claimed = name === 'agent/inbox/claimed';
          discarded = name === 'agent/inbox/discarded';
        }));
      }
      observing = true;
    }
  } catch { /* A closed event scope has no reliable negative signal. */ }
  return {
    before,
    get inserted() { return inserted; },
    get claimed() { return claimed; },
    get discarded() { return discarded; },
    get location() { return location; },
    accepted: () => { committed = true; },
    acceptance: (threw = false): SubmissionAcceptance => {
      if (committed) return 'accepted';
      try {
        if ([...agent.inbox.nextTurn, ...agent.inbox.nextStep].some(row => messageId(row) === id)) {
          return 'accepted';
        }
        if (threw && session && session === agent.session && Number.isSafeInteger(before)) {
          if (observing && session.seq === before) return 'not-accepted';
          // A listener may have thrown between a durable write and its
          // notification. Earlier insertions of this ID are not evidence.
          if (deliveryEvidence(agent, id, before)) return 'accepted';
        }
      } catch { /* Unknown is safer than an automatic second submission. */ }
      return 'unknown';
    },
    dispose: () => {
      for (const off of disposers) {
        try { off(); } catch { /* The agent scope may already have closed. */ }
      }
    },
  };
}
