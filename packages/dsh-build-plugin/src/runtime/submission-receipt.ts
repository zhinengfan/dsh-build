import type { Agent } from '@deepseek-ai/dsh-agent';
import type { SessionEvent, UserMessage } from '@deepseek-ai/dsh-session';
import { t } from '../i18n.js';
import { messageId } from './submission-queue.js';
import { foldDelivery, type Delivery } from './delivery.js';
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
  recipient?: string;
  canSendText?: boolean;
  retainedImages?: boolean;
  restore?: false;
  restoreText?: false;
}

type Admission =
  | { finish: (result?: Settlement) => boolean; reason?: never }
  | { finish?: never; reason: 'full' | 'retired' | 'pending' | 'stale' };

interface Cursor {
  pending?: number;
  settled: number;
  parent?: { attempt: number; finish: (result?: Settlement) => void };
  side?: { opening: string; entry?: EntryAddress };
  result?: Settlement;
  check?: boolean;
  preparation?: { opening?: string; cancel: () => boolean };
}

// dto::next_submission_id uses one process-wide counter across composers.
// Only retired native IDs can be compressed. Opaque IDs must never be
// forgotten and then silently treated as new operations.
function sequence(id: string): number | undefined {
  const match = /^(?:cmd|text|img|shell|edit)-(\d+)-(\d+)$/.exec(id);
  if (!match || match[1] !== String(process.pid)) return;
  const value = Number(match[2]);
  if (Number.isSafeInteger(value) && value > 0) return value;
}

/** Bound both the recent receipts and the terminal events waiting for a
 * hidden window. If every slot is still needed, decline new work. */
export class SubmissionLedger {
  private readonly attempts = new Map<string, Cursor>();
  readonly deferred = new Map<string, PresentationEvent>();
  private retiredThrough = 0;

  private reserve(id: string): boolean {
    if (this.attempts.has(id)) return true;
    const n = sequence(id);
    if (n !== undefined && n <= this.retiredThrough) return false;
    if (this.attempts.size < 512) return true;
    // An opaque arrival establishes no safe retirement boundary for native IDs.
    if (n === undefined) return false;
    for (const [old, cursor] of this.attempts) {
      const at = sequence(old);
      const result = cursor.result;
      const retryable = result?.acceptance === 'not-accepted'
        && (cursor.side || (result.restore !== false && result.restoreText !== false));
      if (at === undefined || at >= n || cursor.pending || cursor.parent || cursor.check
        || result?.acceptance === 'unknown' || result?.retainedImages || result?.canSendText || retryable
        || this.deferred.has(old)) continue;
      this.retiredThrough = Math.max(this.retiredThrough, at);
      this.attempts.delete(old);
      return true;
    }
    return false;
  }

  *checks() {
    for (const [id, cursor] of this.attempts) {
      if (!cursor.pending && (cursor.check || cursor.result?.acceptance === 'unknown')) yield { id, cursor };
    }
  }

  requireCheck(id: string) {
    const cursor = this.attempts.get(id);
    if (cursor) cursor.check = true;
  }

  checked(id: string, attempt: number, evidence?: Delivery) {
    const cursor = this.attempts.get(id);
    if (!cursor || cursor.pending || cursor.settled !== attempt) return;
    delete cursor.check;
    if (cursor.result && evidence) cursor.result.acceptance = 'accepted';
  }

  canBegin(id: string, attempt: number): boolean {
    const cursor = this.attempts.get(id);
    return !!id && Number.isSafeInteger(attempt) && attempt > 0
      && !cursor?.pending && !cursor?.check && cursor?.result?.acceptance !== 'unknown'
      && !this.deferred.has(id)
      && (!cursor || attempt > cursor.settled)
      && (!cursor?.parent || cursor.parent.attempt === attempt)
      && (cursor !== undefined || (sequence(id) ?? Infinity) > this.retiredThrough);
  }

  hasSettled(id: string, attempt: number): boolean {
    const cursor = this.attempts.get(id);
    return Number.isSafeInteger(attempt) && attempt > 0 && !!cursor && attempt <= cursor.settled;
  }

  lookup(id: string): Readonly<Cursor> | undefined {
    return this.attempts.get(id);
  }

  /** The command that asked to leave is never itself an outstanding loss. */
  unresolved(except?: string) {
    const pending: string[] = [];
    const unknown: string[] = [];
    for (const [id, cursor] of this.attempts) {
      if (id === except) continue;
      if (cursor.pending || cursor.parent) pending.push(`${id}/${cursor.pending ?? cursor.parent?.attempt}`);
      else if (cursor.check || cursor.result?.acceptance === 'unknown') unknown.push(`${id}/${cursor.settled}`);
    }
    return { pending, unknown };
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
  linkParent(id: string, attempt: number, finish: (result?: Settlement) => void) {
    const cursor = this.attempts.get(id) ?? { settled: 0 };
    if (cursor.parent || !this.canBegin(id, attempt) || !this.reserve(id)) return;
    const link = cursor.parent = { attempt, finish };
    this.attempts.set(id, cursor);
    return () => {
      if (cursor.parent !== link || cursor.pending) return false;
      delete cursor.parent;
      if (!cursor.settled) this.attempts.delete(id);
      return true;
    };
  }

  begin(id: string, attempt: number): Admission {
    if (!this.canBegin(id, attempt)) {
      const cursor = this.attempts.get(id);
      if (cursor?.pending) return { reason: 'pending' };
      if (!cursor && (sequence(id) ?? Infinity) <= this.retiredThrough) return { reason: 'retired' };
      return { reason: 'stale' };
    }
    if (!this.reserve(id)) return { reason: 'full' };
    const cursor = this.attempts.get(id) ?? { settled: 0 };
    cursor.pending = attempt;
    this.attempts.set(id, cursor);
    const finish = (result?: Settlement) => {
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
    return { finish };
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
  const { finish, reason } = entry.submissions.begin(submissionId, attempt);
  if (!finish) {
    const cursor = entry.submissions.lookup(submissionId);
    const pending = cursor?.pending;
    if (pending && attempt > pending && Number.isSafeInteger(attempt)) {
      status(state, entry, submissionId, attempt, { acceptance: 'pending', pendingAttempt: pending });
    } else if ((reason === 'full' || reason === 'retired') && Number.isSafeInteger(attempt) && attempt > 0) {
      status(state, entry, submissionId, attempt, { acceptance: 'not-accepted', reason: t('submit.' + reason) });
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
      // Live-only progress is reconstructed from the driver on a rebind.
      if (!canPublish(state, entry)) return;
    } else {
      const acceptance = data.acceptance === 'unknown' ? 'unknown'
        : data.acceptance === 'accepted' || data.accepted === true || event.kind === 'dsh-build/shell'
          || event.kind.endsWith('-accepted') ? 'accepted' : 'not-accepted';
      const recipient = event.kind === 'member_receipt' ? data.childSessionId : data.recipient;
      if (!finish({
        acceptance,
        ...(typeof data.messageId === 'string' ? { messageId: data.messageId } : {}),
        ...(typeof recipient === 'string' ? { recipient } : {}),
        ...(data.canSendText === true ? { canSendText: true } : {}),
        ...(data.retainedImages === true ? { retainedImages: true } : {}),
        ...(data.restore === false ? { restore: false } : {}),
        ...(data.restoreText === false ? { restoreText: false } : {}),
      })) return;
      settled = true;
    }
    if (state.disposed || liveTableOf(state).get(entry.sessionId) !== entry) return;
    const outgoing = {
      ...event,
      sessionId: entry.sessionId,
      payload: { ...data, instance: entry.instance, attempt },
    };
    if (phase === 'progress') {
      // A missed rendering update must not orphan the running operation.
      // Its final result and the live driver survive a view failure.
      try { pushControlNew(state, outgoing); } catch { entry.submissions.requireCheck(submissionId); }
      return;
    }
    entry.submissions.deferred.set(submissionId, outgoing);
    flushSubmissionReceipts(state, entry);
  };
  sink.preparing = cancel => entry.submissions.preparing(submissionId, attempt, cancel);
  return sink;
}

function canPublish(state: RuntimeState, entry: LiveSessionEntry) {
  return !state.disposed && state.tuiReady && state.native && !entry.rebindActive
    && currentLiveEntryOf(state) === entry && (!state.deliveredWindow || state.deliveredWindow.instance === entry.instance);
}

export function flushSubmissionReceipts(state: RuntimeState, entry: LiveSessionEntry): void {
  const { deferred } = entry.submissions;
  for (const [id, event] of deferred) {
    if (!canPublish(state, entry)) break;
    // A throwing bridge may already have accepted this receipt. Never replay
    // it or run the submission again in response to the transport error.
    deferred.delete(id);
    try {
      pushControlNew(state, event);
    } catch (error) {
      entry.submissions.requireCheck(id);
      throw error;
    }
  }
}

function status(
  state: RuntimeState, entry: LiveSessionEntry, submissionId: string, attempt: number,
  data: { acceptance: SubmissionAcceptance | 'pending'; reason?: string; pendingAttempt?: number; evidence?: string; recipient?: string },
) {
  if (!canPublish(state, entry)) return;
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ, control: true, kind: 'submission-status', sessionId: entry.sessionId,
    payload: { ...data, submissionId, attempt, instance: entry.instance },
  });
  return true;
}

/** Look up the original message only. Never infer a refusal from an empty
 * Inbox: the host may already have claimed or withdrawn the message. */
function readDeliveries(
  agent: Agent, select: (item: UserMessage, event: SessionEvent) => boolean, log?: readonly SessionEvent[],
) {
  let results = new Map<string, Delivery>();
  try {
    results = foldDelivery(log ?? agent.session.snapshotEvents(), select).results;
  } catch { /* An incomplete log cannot prove a refusal. */ }
  try {
    for (const item of [...agent.inbox.nextTurn, ...agent.inbox.nextStep]) results.set(item.id, 'queued');
  } catch { /* Preserve a positive log result. */ }
  return results;
}

export function deliveryEvidence(agent: Agent, id: string, from = 0) {
  return readDeliveries(agent, (item, event) => event.seq >= from && messageId(item) === id).get(id);
}

/** Queue steering reuses an ID. Only the later dispatch's suffix can
 * settle it. A missing handoff boundary cannot be reconstructed. */
export function reconcileDispatches(state: RuntimeState, agent: Agent, log: readonly SessionEvent[]) {
  const entry = currentLiveEntryOf(state);
  if (entry?.handle.agent !== agent) return;
  const projection = entry.queueProjection;
  const ids = projection?.uncertainIds(agent);
  if (!ids?.length) return;
  const found = readDeliveries(agent, (item, event) => {
    const from = projection.uncertainDispatch(agent, item.id)?.from;
    return from !== undefined && event.seq >= from;
  }, log);
  for (const id of ids) {
    if (projection.uncertainDispatch(agent, id)?.from !== undefined && found.has(id)) projection.settledDispatch(agent, id);
  }
}

export function checkSubmission(
  state: RuntimeState, action: Extract<TuiAction, { type: 'submission-check' | 'submission-cancel' }>,
  lookup: (agent: Agent, id: string) => Delivery | undefined = deliveryEvidence,
) {
  const { submissionId, attempt, origin } = action;
  const owner = currentLiveEntryOf(state);
  if (!owner || !origin || origin.sessionId !== owner.sessionId || origin.instance !== owner.instance
      || !submissionId || !Number.isSafeInteger(attempt) || attempt < 1) return;
  const cursor = owner.submissions.lookup(submissionId);
  if (!cursor && action.type === 'submission-check') {
    // Rust retained a draft but this entry lost the association. Reserve
    // its ID so a late duplicate cannot turn the lookup into a second write.
    owner.submissions.begin(submissionId, attempt).finish?.({ acceptance: 'unknown' });
  }
  if (cursor?.pending === attempt) {
    if (action.type === 'submission-cancel' && !cursor.preparation?.opening && cursor.preparation?.cancel()) return;
    return status(state, owner, submissionId, attempt, { acceptance: 'pending', pendingAttempt: attempt });
  }
  const result = cursor?.settled === attempt ? cursor.result : undefined;
  const side = cursor?.side;
  const target = side ? state.sideChats?.recipient(owner.handle.agent, side.opening) : owner;
  const original = !side || (side.entry && target?.instance === side.entry.instance && target.sessionId === side.entry.sessionId);
  const evidence = original && target && result?.messageId && result.acceptance !== 'not-accepted'
    && (!result.recipient || result.recipient === target.sessionId)
    ? lookup(target.handle.agent, result.messageId) : undefined;
  const published = status(state, owner, submissionId, attempt, {
    ...result, acceptance: evidence ? 'accepted' : result?.acceptance ?? 'unknown',
    ...(evidence ? { evidence } : {}),
    ...(side?.entry || (!side && result) ? { recipient: result?.recipient ?? side?.entry?.sessionId ?? owner.sessionId } : {}),
  });
  if (published) owner.submissions.checked(submissionId, attempt, evidence);
}

/** On rebind the host log, pending requests and Inbox are already visible.
 * A lost receipt triggers a read for the original owner, never a retry. */
export function reconcileSubmissions(state: RuntimeState, entry: LiveSessionEntry, log?: readonly SessionEvent[]) {
  if (!canPublish(state, entry)) return;
  flushSubmissionReceipts(state, entry);
  const window = state.deliveredWindow;
  if (!window) return;
  // Fold at most once per recipient, even after a long disconnect.
  const read = new Map<Agent, Map<string, Delivery>>();
  const lookup = (agent: Agent, id: string) => {
    if (!read.has(agent)) read.set(agent, readDeliveries(agent, () => true, agent === entry.handle.agent ? log : undefined));
    return read.get(agent)!.get(id);
  };
  for (const { id, cursor } of entry.submissions.checks()) {
    checkSubmission(state, {
      type: 'submission-check', submissionId: id, attempt: cursor.settled,
      origin: { ...window, pane: state.sideParent ? 'side' : 'main' },
    }, lookup);
  }
}

/** Composer that owns a draft submitted to another pane. */
export interface SubmissionSource {
  state: RuntimeState;
  agent: Agent;
  current(): boolean;
}

/** An already-admitted prompt belongs to the retained driver. A window
 * switch freezes new input only. A destructive transition, disposal or
 * replacement of that exact owner still invalidates the handoff. */
export function ownsSubmission(
  state: RuntimeState, entry: LiveSessionEntry, agent: Agent, origin: RuntimeState['deliveredWindow'],
): boolean {
  const root = state.sideParent ?? state;
  if (state.disposed || root.disposed || root.releases?.has(entry.handle)
      || entry.handle.agent !== agent || liveTableOf(state).get(entry.sessionId) !== entry) return false;
  if (currentLiveEntryOf(state) !== entry || state.restartBusy) return true;
  if (state.inputStopped) return false;
  const window = state.deliveredWindow;
  return window === origin || (window?.instance === entry.instance && window.sessionId === entry.sessionId
    && window.generation === state.transitionCoordinator.generation);
}

/** Return false before handing off an expired steer so the composer keeps its original draft. */
export function deliverSubmission(
  entry: LiveSessionEntry, agent: Agent, admitted: { stopEpoch: number; turn: number },
  mode: 'queue' | 'steer', message: UserMessage,
): boolean {
  const current = entry.submitLane.admission(agent);
  const stopped = current.stopEpoch !== admitted.stopEpoch;
  if (mode === 'steer') {
    if (stopped || current.turn !== admitted.turn || !entry.submitLane.canSteer(agent)) return false;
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
