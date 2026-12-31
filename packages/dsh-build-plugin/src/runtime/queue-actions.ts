import { MemberRuns, readTeamProjection, subscribeMemberRuns, type TeamSurface } from './team-session.js';
import { TeamMode } from './team-mode.js';
import { pushCommandResult } from '../lifecycle.js';
import { deliveryAllowed, deliveryToken } from './session-transition.js';
import { pushControlNew } from './window-control.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { createUserMessage } from '@deepseek-ai/dsh-llm';
import type { SessionId, UserMessage } from '@deepseek-ai/dsh-session';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { PresentationProjector } from '../projection.js';
import {
  clearableRows, inferKind, isOrdinaryRow, isPlainTextMessage, isUserQueueRow, messageId,
  messageSummary, messageTextParts, projectionFor, type QueueItemKind, type QueueProjectionItem,
} from './submission-queue.js';
import { RESYNC_CONTROL_SEQ, withSessionAddress, type JsonValue, type PresentationEvent } from '../types.js';
import { t } from '../i18n.js';
import { WorkSurfaceBridge, type JobsSurface, type SessionQuerySurface, type SubagentSurface } from './work-surfaces.js';
import { currentLiveEntryOf, liveTableOf, type LiveSessionEntry, type RuntimeState } from './state.js';
import {
  deliveryEvidence, deliverSubmission, observeSubmissionAcceptance, ownsSubmission, type SubmissionSource,
  type ReceiptSink, type SubmissionAcceptance,
} from './submission-receipt.js';

export function startWorkSurfaces(
  state: RuntimeState,
  entry: LiveSessionEntry,
  agent: Agent,
  logger: Logger,
  rootCtx?: Context,
): void {
  entry.workSurfaces?.dispose();
  const generation = state.transitionCoordinator.generation;
  const sessionId = agent.session.id;
  const scoped = agent.ctx;
  const memberRuns = entry.memberRuns ??= new MemberRuns();
  if (!entry.disposeMemberRuns) {
    entry.disposeMemberRuns = subscribeMemberRuns(scoped, edge => {
      if (entry.workSurfaces) entry.workSurfaces.noteEdge(edge);
      else memberRuns.record(edge);
    });
  }
  const bridge = new WorkSurfaceBridge({
    memberRuns,
    jobStops: entry.jobStops ??= new Map(),
    historyEnd: entry.durableTurnLoadWatermark,
    sessionId,
    generation,
    agent,
    jobs: scoped.get('jobs') as JobsSurface | undefined,
    subagents: scoped.get('subagents') as SubagentSurface | undefined,
    team: scoped.get('agentTeams') as TeamSurface | undefined,
    teamMode: entry.teamMode ??= new TeamMode(rootCtx ?? scoped),
    teamProjection: () => readTeamProjection(agent),
    sessionQuery: scoped.get('sessionQuery') as SessionQuerySurface | undefined,
    observeMemberTheme: (member, cwd) => {
      const current = () => liveTableOf(state).get(member)?.configStore?.current?.theme;
      try {
        return entry.configStore?.observeSessionTheme(cwd, current);
      } catch (error) {
        logger.warn(`[dsh-build-tui] member theme unavailable: ${String(error)}`);
        return current;
      }
    },
    initialSessionEvents: agent.session.snapshotEvents(),
    // live throttle window for output notifications — `off`/unset → 0 →
    // the notification path stays inert (no reads, no events).
    jobOutputThrottleMs: () => {
      switch (entry.configStore?.current?.jobOutputThrottle ?? state.jobOutputThrottleEffective) {
        case '1s': return 1000;
        case '3s': return 3000;
        case '10s': return 10000;
        default: return 0;
      }
    },
    agents: (rootCtx ?? scoped).get('agents') as
      | { get(id: ReturnType<typeof SessionId>): Agent | undefined }
      | undefined,
    projector: () => new PresentationProjector(),
    push: (event) => pushControlNew(state, event),
    live: () =>
      // Input freeze (a transition's freeze/bind window) is not projection
      // staleness: the bridge is created for the target binding while
      // `inputStopped` is still true during `enterChat`. Gating refresh on it
      // dropped the first process-live jobs/subagents snapshot, so a switch
      // back showed no running background job until the next registry event.
      // Delivery ownership is the identity/generation check below (and the
      // window gate in the sink); input freeze only owns user input.
      !state.disposed &&
      entry.handle.agent === agent &&
      currentLiveEntryOf(state) === entry &&
      state.transitionCoordinator.generation === generation,
    warn: (message) => logger.warn(`[dsh-build-tui] work surfaces: ${message}`),
  });
  entry.workSurfaces = bridge;
  void bridge.start().catch((error) => {
    logger.warn(`[dsh-build-tui] work surfaces unavailable: ${error instanceof Error ? error.message : String(error)}`);
  });
}

export { projectionFor } from './submission-queue.js';

export function currentQueueItems(state: RuntimeState): QueueProjectionItem[] {
  const entry = currentLiveEntryOf(state);
  return entry ? entry.queueProjection.snapshot(entry.handle.agent, entry.submitLane) : [];
}

export function queuePayload(entry: LiveSessionEntry, items: QueueProjectionItem[]): JsonValue {
  const agent = entry.handle.agent;
  const admission = entry.submitLane.admission(agent);
  if (admission.wake?.phase !== 'pending' && !items.some(isOrdinaryRow)) delete admission.wake;
  return {
    instance: entry.instance,
    items,
    activity: admission.stop ?? agent.status,
    ...(admission.wake ? { wake: admission.wake.phase } : {}),
  } as unknown as JsonValue;
}

export function pushQueueSnapshot(state: RuntimeState): void {
  if (state.disposed || state.sideParent?.disposed || state.native === null || !state.tuiReady) return;
  const entry = currentLiveEntryOf(state);
  if (!entry || projectionFor(state).changing(entry.handle.agent)
    || (state.deliveredWindow && entry.instance !== state.deliveredWindow.instance)) return;
  const items = currentQueueItems(state);
  const events: PresentationEvent[] = [];
  if (state.sideParent && entry?.commandBridge) {
    const registry = entry.handle.agent.ctx?.get('commands');
    const commands = registry && entry.commandBridge.commandsForQueue(registry, entry.handle.agent, items.length > 0);
    if (commands) events.push(withSessionAddress(commands, entry.sessionId));
  }
  events.push({
    seq: RESYNC_CONTROL_SEQ,
    kind: 'submission_queue',
    sessionId: entry.sessionId,
    payload: queuePayload(entry, items),
    control: true,
  });
  state.native.pushEvents(events);
}

function currentRow(state: RuntimeState, id: string, revision?: number) {
  return currentQueueItems(state).find(row => row.id === id && (revision === undefined || row.revision === revision));
}

function writable(state: RuntimeState, agent: Agent) {
  const entry = currentLiveEntryOf(state);
  return entry?.handle?.agent === agent && !state.disposed && !state.inputStopped && !state.restartBusy
    && !state.transitionCoordinator?.inProgress && !projectionFor(state).changing(agent)
    && (!state.deliveredWindow || state.deliveredWindow.instance === entry.instance)
    && (!state.sideParent || (!state.sideParent.disposed && !state.sideParent.inputStopped));
}

function withdraw(state: RuntimeState, agent: Agent, row: QueueProjectionItem): boolean {
  if (!row.cancellable || !isOrdinaryRow(row)) return false;
  if (row.phase === 'staged') return currentLiveEntryOf(state)?.submitLane.cancel(row.id) ?? false;
  const queue = row.phase === 'host-stepped' ? agent.inbox.nextStep : agent.inbox.nextTurn;
  const original = queue.find(item => messageId(item) === row.id);
  return !!original && isUserQueueRow(original) && projectionFor(state).matches(row, original)
    && agent.inbox.remove(original.id);
}

export function cancelQueueItem(state: RuntimeState, itemId: string, revision?: number): boolean {
  const entry = currentLiveEntryOf(state);
  const agent = entry?.handle?.agent;
  if (!entry || !agent || !writable(state, agent)) return false;
  try {
    const row = currentRow(state, itemId, revision);
    if (!row || !withdraw(state, agent, row)) return false;
    entry.queueProjection.forget(itemId);
    return true;
  } catch {
    return false;
  } finally {
    pushQueueSnapshot(state);
  }
}

export function steerQueueItem(state: RuntimeState, itemId: string): boolean {
  const result = sendNowQueueItem(state, itemId);
  return result.status === 'sent' && result.mode === 'steer';
}

export function submitTextViaLane(
  state: RuntimeState,
  agent: Agent,
  logger: Logger,
  text: string,
  deliveryMode: 'queue' | 'steer',
  submissionId?: string,
  source?: SubmissionSource,
  admitted = currentLiveEntryOf(state)?.submitLane.stamp(agent),
  settle?: ReceiptSink,
): void {
  const entry = currentLiveEntryOf(state);
  if (!entry || !admitted || entry.handle.agent !== agent) return;
  const { submitLane, queueProjection: projection } = entry;
  const token = deliveryToken(state);
  const visible = () => currentLiveEntryOf(state) === entry
    && entry.handle.agent === agent && !state.disposed && state.deliveredWindow === token.window
    && state.sideParent?.deliveredWindow === token.ownerWindow
    && state.transitionCoordinator.generation === token.generation;
  const showQueue = () => { if (currentLiveEntryOf(state) === entry) pushQueueSnapshot(state); };
  const live = () => (source?.current() ?? true) && ownsSubmission(state, entry, agent, token.window);
  const draft = { text };
  const message = createUserMessage({
    content: [{ type: 'text', text }],
    source: { kind: 'user' },
  });
  const queuedId = message.id;
  /**
   * Saving an edit mutates `draft.text` in place; the message handed
   * to DSH is rebuilt from the same identity at lane-turn time, so the staged
   * row and the delivered prompt cannot diverge and the FIFO slot never moves.
   */
  const currentMessage = (): typeof message => ({
    ...message,
    content: [{ type: 'text', text: draft.text }],
  });
  let acceptance: SubmissionAcceptance = 'not-accepted';
  const receipt = (reason?: string, restore = true): void => {
    // Composer operations always settle on their captured entry, even if the
    // host changed the visible window synchronously inside followup().
    if (!settle && !source && !visible()) return;
    if (submissionId === undefined) {
      // A queue edit has a host message ID but no composer operation.
      if (reason === undefined || !restore || !visible()) return;
      pushCommandResult(state, `${t(`submit.${acceptance}`)}: ${reason}`, acceptance === 'accepted' ? 'warning' : 'error');
      return;
    }
    const send = settle ?? ((event: PresentationEvent) => pushControlNew(source?.state ?? state, event));
    send({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'submission-receipt',
      payload: {
        submissionId,
        ...(entry ? { recipient: entry.sessionId } : {}),
        ...(acceptance !== 'not-accepted' ? { messageId: message.id } : {}),
        acceptance,
        ...(reason === undefined ? {} : { reason }),
        restore: restore && acceptance !== 'unknown',
        ...(acceptance === 'accepted' ? { submitted: true } : {}),
      },
      control: true,
    });
  };
  projection.register(
    queuedId,
    deliveryMode === 'steer' ? 'steer' : 'prompt',
    text,
    text,
  );
  submitLane.enqueue(
    live,
    () => {
      if (!live()) {
        projection.forget(queuedId);
        receipt(t('submit.expired'));
        return;
      }
      const probe = observeSubmissionAcceptance(agent, queuedId);
      try {
        if (!deliverSubmission(entry, agent, admitted, deliveryMode, currentMessage())) {
          projection.forget(queuedId);
          receipt(t('submit.steer_expired'));
          return;
        }
        probe.accepted();
        acceptance = probe.acceptance();
      } catch (error) {
        acceptance = probe.acceptance(true);
        throw error;
      } finally {
        probe.dispose();
      }
      receipt();
      showQueue();
    },
    (error: unknown) => {
      // A throwing handoff may already have committed its Inbox splice.
      // Preserve accepted metadata; otherwise remove the local ghost row.
      if (acceptance !== 'accepted') projection.forget(queuedId);
      receipt(error instanceof Error ? error.message : String(error));
      showQueue();
      logger.error('[dsh-build-tui] text handoff failed');
    },
    () => {
      projection.forget(queuedId);
      // An explicit queue cancellation discards the pending copy, while a
      // liveness drop restores it only on the still-bound source surface.
      const cancelled = live();
      receipt(t(cancelled ? 'queue.cancelled' : 'submit.expired'), !!source || !cancelled);
      showQueue();
    },
    {
      id: queuedId,
      text,
      onTextEdit: (next) => {
        draft.text = next;
        const meta = projection.rowMetadata(queuedId);
        projection.register(queuedId, meta?.kind ?? 'prompt', next, next);
        showQueue();
      },
      onChange: showQueue,
    },
  );
  settle?.preparing?.(() => submitLane.cancel(queuedId));
}

function rowText(state: RuntimeState, row: QueueProjectionItem): string | undefined {
  if (row.phase === 'staged') return currentLiveEntryOf(state)?.submitLane.textOf(row.id) ?? projectionFor(state).textOf(row.id);
  const agent = currentLiveEntryOf(state)?.handle?.agent;
  if (!agent) return;
  const message = [...agent.inbox.nextTurn, ...agent.inbox.nextStep].find(item => item.id === row.id);
  if (!message || !isUserQueueRow(message) || !projectionFor(state).matches(row, message)) return;
  const { texts, images } = messageTextParts(message);
  const text = texts.join('\n');
  if (!text) return;
  return images ? '[' + images + ' image]\n' + text : text;
}

export function queueItemEditText(state: RuntimeState, itemId: string, revision?: number): string | undefined {
  const row = currentRow(state, itemId, revision);
  if (row?.editable) return rowText(state, row);
}

export function queueItemViewText(state: RuntimeState, itemId: string, revision?: number): string | undefined {
  const row = currentRow(state, itemId, revision);
  if (!row?.viewable) return;
  if (row.phase !== 'dispatch-unknown') return rowText(state, row);
  const agent = currentLiveEntryOf(state)?.handle?.agent;
  if (!agent) return;
  const original = projectionFor(state).uncertainDispatch(agent, itemId);
  if (!original) return;
  // The boundary belongs to the last attempted operation (remove or steer).
  // The original insertion is older, even though the ID is the same.
  const result = original.from === undefined ? undefined : deliveryEvidence(agent, itemId, original.from);
  if (result) {
    projectionFor(state).settledDispatch(agent, itemId);
    pushCommandResult(state, t(result === 'withdrawn' ? 'queue.cancelled' : 'queue.accepted'), 'success');
    pushQueueSnapshot(state);
    return;
  }
  const parts = messageTextParts(original.message);
  return [...parts.texts, t(original.beforeSteer ? 'queue.steer_not_called' : 'queue.check_unknown'), itemId].join('\n');
}

export function viewQueueItem(state: RuntimeState, itemId: string, revision?: number): boolean {
  const row = currentRow(state, itemId, revision);
  const text = queueItemViewText(state, itemId, revision);
  if (text === undefined) {
    pushQueueSnapshot(state);
    return row?.phase === 'dispatch-unknown';
  }
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'queue_view_load',
    payload: { id: itemId, text, revision: row!.revision, instance: currentLiveEntryOf(state)!.instance },
    control: true,
  });
  return true;
}

export function editQueueItem(state: RuntimeState, itemId: string, revision?: number): boolean {
  const row = currentRow(state, itemId, revision);
  const text = row?.editable ? rowText(state, row) : undefined;
  if (!row || text === undefined) {
    pushQueueSnapshot(state);
    return false;
  }
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'queue_edit_load',
    payload: { id: itemId, text, revision: row.revision, instance: currentLiveEntryOf(state)!.instance },
    control: true,
  });
  return true;
}

export type QueueEditSyncResult =
  | 'updated' | 'unchanged' | 'empty' | 'gone' | 'taken' | 'failed' | 'unavailable' | 'invalid';

export function syncQueueItemEdit(
  state: RuntimeState, itemId: string, text: string, revision?: number,
): QueueEditSyncResult {
  if (text.trim().length === 0) return 'empty';
  const agent = currentLiveEntryOf(state)?.handle?.agent;
  if (!agent || !writable(state, agent)) return 'unavailable';
  const row = currentRow(state, itemId);
  if (!row) return 'gone';
  if (row.phase === 'host-stepped' || row.phase === 'host-claimed') return 'taken';
  if (!row.editable || (revision !== undefined && row.revision !== revision)) return 'invalid';
  if (rowText(state, row) === text) return 'unchanged';
  if (row.phase === 'staged') return currentLiveEntryOf(state)?.submitLane.editText(itemId, text) ? 'updated' : 'unavailable';

  const { inbox } = agent;
  const original = inbox.nextTurn.find(item => item.id === itemId);
  if (!original || !isUserQueueRow(original) || !isPlainTextMessage(original)
    || !projectionFor(state).matches(row, original)) return 'invalid';
  const replacement: UserMessage = { ...original, content: [{ type: 'text', text }] };
  const projection = projectionFor(state);
  const replaced = projection.mutate(agent, () => {
    try {
      return inbox.replace(original.id, replacement);
    } catch {
      // A later listener can throw after the same-ID replacement committed.
      const current = inbox.nextTurn.find(item => item.id === itemId);
      return !!current && isUserQueueRow(current) && isPlainTextMessage(current)
        && messageTextParts(current).texts.join('\n') === text;
    }
  });
  if (currentLiveEntryOf(state)?.handle.agent !== agent) return 'unavailable';
  pushQueueSnapshot(state);
  if (replaced) return 'updated';
  if (inbox.nextTurn.some(item => item.id === itemId)) return 'failed';
  return inbox.nextStep.some(item => item.id === itemId) ? 'taken' : 'gone';
}

/** Outcome of one queue dispatch attempt, carrying enough detail for an honest receipt. */
export type QueueDispatchResult =
  | { status: 'sent'; mode: 'steer' | 'followup' }
  | { status: 'gone' }
  | {
      status: 'failed';
      /**
       * What the public seams can actually prove after the attempt:
       * - `restored`: the entry is durable in the Inbox again;
       * - `discarded`: a public discard notification proved it was canceled;
       * - `uncertain`: it is not pending, but delivery could not be ruled out;
       * - `lost`: an observed-clean window allowed a write-back, which failed.
       */
      outcome: 'restored' | 'discarded' | 'uncertain' | 'lost';
      beforeSteer?: true;
      cause: string;
      /** A restored row does not itself wake an idle Agent. */
      idleRestored?: boolean;
    };

function pendingLocation(
  inbox: Agent['inbox'],
  id: string,
): 'next-turn' | 'next-step' | undefined {
  if (inbox.nextTurn.some((candidate) => messageId(candidate) === id)) return 'next-turn';
  if (inbox.nextStep.some((candidate) => messageId(candidate) === id)) return 'next-step';
  return undefined;
}

function describeDispatchError(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** A failed dispatch whose row is durable in the Inbox again. */
function failedRestored(cause: string, agent: Agent): QueueDispatchResult {
  return agent.status === 'idle'
    ? { status: 'failed', outcome: 'restored', cause, idleRestored: true }
    : { status: 'failed', outcome: 'restored', cause };
}

/**
 * Put a prompt removed by a failed dispatch back into its next-turn slot
 * through the public durable splice seam. A no-op when the host already holds
 * the identity again (for example steering during an abort re-routes the
 * message to next-turn): never copy an identity that is still pending.
 *
 * Placement follows the neighbours captured before the remove, so a
 * synchronous inbox listener that added or removed rows in the meantime cannot
 * strand the row in the wrong slot. Only when neither neighbour survives does
 * the captured index become a best-effort approximation.
 */
function restoreRemovedPrompt(
  inbox: Agent['inbox'],
  message: Agent['inbox']['nextTurn'][number],
  index: number,
  previousId: string | undefined,
  followingId: string | undefined,
): boolean {
  const id = messageId(message);
  if (id === undefined) return false;
  if (pendingLocation(inbox, id) !== undefined) return true;
  const locate = (candidate: string | undefined): number =>
    candidate === undefined
      ? -1
      : inbox.nextTurn.findIndex((row) => messageId(row) === candidate);
  let at = Math.min(Math.max(index, 0), inbox.nextTurn.length);
  const following = locate(followingId);
  if (following >= 0) at = following;
  else {
    const previous = locate(previousId);
    if (previous >= 0) at = previous + 1;
  }
  try {
    inbox.splice('next-turn', at, 0, [message]);
    return true;
  } catch {
    // The insert may have committed before a listener threw; the Inbox is the
    // authority for whether the row is durable again.
    return pendingLocation(inbox, id) !== undefined;
  }
}

/**
 * Re-label a row for the boundary it actually landed on. A next-step row is a
 * steer; a next-turn row keeps its own kind (image etc.) and only a stale
 * "steer" label is downgraded to the content-derived kind. `prior` is captured
 * before our canceled remove, because the lifecycle's own `discarded` listener
 * forgets the metadata during that remove in production wiring.
 */
function noteQueueLanding(
  projection: LiveSessionEntry['queueProjection'],
  itemId: string,
  location: 'next-step' | 'next-turn',
  message: unknown,
  prior: { kind: QueueItemKind; summary: string } | undefined,
): void {
  const summary = prior?.summary ?? messageSummary(message);
  if (location === 'next-step') {
    projection.retype(itemId, 'steer', summary);
    return;
  }
  const kind = prior?.kind === undefined || prior.kind === 'steer'
    ? inferKind(message)
    : prior.kind;
  projection.retype(itemId, kind, summary);
}

/**
 * Promotion is two synchronous operations. Keep the original and neighbours
 * alive across both, and never let the intermediate removal close the pane.
 */
export function sendNowQueueItem(state: RuntimeState, itemId: string, revision?: number): QueueDispatchResult {
  const entry = currentLiveEntryOf(state);
  const agent = entry?.handle?.agent;
  if (!entry || !agent || !writable(state, agent) || !entry.submitLane.canSteer(agent)) return { status: 'gone' };
  const token = deliveryToken(state);
  if (!deliveryAllowed(state, token)) return { status: 'gone' };
  const row = currentRow(state, itemId, revision);
  if (!row?.steerable) return { status: 'gone' };
  const projection = projectionFor(state);
  const admitted = entry.submitLane.stamp(agent);
  const { inbox } = agent;
  const queued = inbox.nextTurn;
  const index = queued.findIndex(candidate => messageId(candidate) === itemId);
  const message = queued[index];
  if (!message || !isUserQueueRow(message) || !projection.matches(row, message)) return { status: 'gone' };
  const prior = projection.rowMetadata(itemId);
  const previousId = messageId(queued[index - 1]);
  const followingId = messageId(queued[index + 1]);
  const alive = () => !state.disposed && !state.sideParent?.disposed
    && !state.releases?.has(entry.handle) && !state.sideParent?.releases?.has(entry.handle)
    && liveTableOf(state).get(entry.sessionId) === entry && entry.handle.agent === agent;
  const current = () => alive() && deliveryAllowed(state, token);

  const restore = (cause: string, from: number | undefined, beforeSteer = false): QueueDispatchResult => {
    if (alive() && restoreRemovedPrompt(inbox, message, index, previousId, followingId)) {
      const target = pendingLocation(inbox, itemId);
      if (target) noteQueueLanding(projection, itemId, target, message, prior);
      return failedRestored(cause, agent);
    }
    projection.retainDispatch(agent, message, from, beforeSteer);
    return { status: 'failed', outcome: 'lost', cause, ...(beforeSteer ? { beforeSteer } : {}) };
  };

  try {
    return projection.mutate<QueueDispatchResult>(agent, () => {
      const removal = observeSubmissionAcceptance(agent, itemId);
      try {
        if (!inbox.remove(message.id)) return { status: 'gone' };
      } catch (error) {
        const cause = describeDispatchError(error);
        if (pendingLocation(inbox, itemId)) return failedRestored(cause, agent);
        if (!removal.claimed) projection.retainDispatch(agent, message, removal.before);
        return { status: 'failed', outcome: 'uncertain', cause };
      } finally {
        removal.dispose();
      }
      // A removal listener may have disposed this handle, returned the row
      // or even claimed it before remove() unwinds.
      if (removal.inserted || pendingLocation(inbox, itemId)) return { status: 'gone' };
      if (!current() || !entry.submitLane.canSteer(agent)
        || entry.submitLane.stopEpoch(agent) !== admitted.stopEpoch
        || entry.submitLane.admission(agent).turn !== admitted.turn) {
        return restore(t('submit.steer_expired'), removal.before, true);
      }

      const probe = observeSubmissionAcceptance(agent, itemId);
      let cause: string | undefined;
      try {
        agent.steer(message);
        probe.accepted();
      } catch (error) {
        cause = describeDispatchError(error);
      } finally {
        probe.dispose();
      }
      const location = pendingLocation(inbox, itemId);
      if (location) {
        if (current()) noteQueueLanding(projection, itemId, location, message, prior);
        return { status: 'sent', mode: location === 'next-step' ? 'steer' : 'followup' };
      }
      if (probe.discarded) return { status: 'failed', outcome: 'discarded', cause: cause ?? '' };
      const acceptance = probe.acceptance(cause !== undefined);
      if (acceptance === 'accepted') {
        if (current()) {
          if (probe.claimed) projection.noteClaim(itemId, message);
          else projection.forget(itemId);
        }
        return { status: 'sent', mode: probe.location === 'next-turn' ? 'followup' : 'steer' };
      }
      if (acceptance === 'not-accepted') return restore(cause!, probe.before);
      projection.retainDispatch(agent, message, probe.before);
      return { status: 'failed', outcome: 'uncertain', cause: cause ?? '' };
    });
  } finally {
    if (current()) pushQueueSnapshot(state);
  }
}

/** Per-action accounting for the stage-4 paused-queue actions. */
export interface UnclaimedQueueTally {
  /** Locally staged rows this call really removed from the admission lane. */
  staged: number;
  /** Durable Inbox `next-turn` rows this call really removed. */
  host: number;
  /** Rows left alone because the host already claimed them (or they vanished). */
  claimed: number;
  /** Rows this call could not remove although they were still pending. */
  failed: number;
  /**
   * Rows kept because they are NOT user submissions (host context injections
   * such as the manual-shell carrier): never cleared, never re-dispatched and
   * never counted as unclaimed work.
   */
  injected: number;
}

const emptyTally = (): UnclaimedQueueTally => ({ staged: 0, host: 0, claimed: 0, failed: 0, injected: 0 });

export type ClearUnclaimedResult = UnclaimedQueueTally;
type ClearOutcome = 'removed' | 'changed' | 'failed' | 'unknown';

/** Work only through the confirmed snapshot, never a fresh second list.
 * A synchronous listener may change ownership or eligibility between rows. */
export function clearUnclaimedQueue(
  state: RuntimeState,
  target?: { agent: Agent; rows?: QueueProjectionItem[]; report?: (row: QueueProjectionItem, result: ClearOutcome) => void },
): ClearUnclaimedResult {
  const tally = emptyTally();
  const agent = target?.agent ?? currentLiveEntryOf(state)?.handle?.agent;
  if (!agent || !writable(state, agent)) return tally;
  const token = deliveryToken(state);
  const items = currentQueueItems(state);
  tally.injected = items.filter(row => row.kind === 'context' || row.kind === 'reply').length;
  const rows = target?.rows ?? clearableRows(items);
  const current = () => deliveryAllowed(state, token) && !state.restartBusy && !state.transitionCoordinator.inProgress;
  const projection = projectionFor(state);
  projection.mutate(agent, () => {
    for (const expected of rows) {
      let outcome: ClearOutcome = 'changed';
      try {
        const row = current() ? currentRow(state, expected.id, expected.revision) : undefined;
        if (row && row.phase === expected.phase && row.cancellable && isOrdinaryRow(row)) {
          if (withdraw(state, agent, row)) {
            projection.forget(row.id);
            outcome = 'removed';
          } else if (current() && currentRow(state, row.id, row.revision)) {
            outcome = 'failed';
          }
        }
      } catch {
        outcome = 'unknown';
      }
      if (outcome === 'removed') {
        if (expected.phase === 'staged') tally.staged++;
        else tally.host++;
      } else if (outcome === 'changed') tally.claimed++;
      else tally.failed++;
      target?.report?.(expected, outcome);
    }
  });
  if (current()) pushQueueSnapshot(state);
  return tally;
}

export const SNAPSHOT_PUSH_INTERVAL_MS = 1000;
