import { readTeamProjection, type TeamSurface } from './team-session.js';
import { pushCommandResult } from '../lifecycle.js';
import { deliveryAllowed, deliveryToken } from './session-transition.js';
//! Moved out of `index.ts` (runtime/queue-actions.ts).

import { pushControlNew } from './window-control.js';
import { randomUUID } from 'node:crypto';
import { appendFileSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import z from '@deepseek-ai/schemastery';
import { createUserMessage, ToolCallId } from '@deepseek-ai/dsh-llm';
import { admitEncodedImages } from '@deepseek-ai/dsh-attachment';
import type { SessionId } from '@deepseek-ai/dsh-session';
import type { Session, SessionEvent, SessionHeader, SessionStore } from '@deepseek-ai/dsh-session';
import { installModelSelection } from '@deepseek-ai/dsh-agent';
import type { Agent, AgentCancelCause, AgentHandle, AgentRegistry } from '@deepseek-ai/dsh-agent';
import type { AgentDefaultModelConfig } from '@deepseek-ai/dsh-agent-default-model';
import { EventBatcher } from '../batcher.js';
import { foldTurnCopyText, PresentationProjector } from '../projection.js';
import { attachmentImageLimits, submitWithImages } from '../attachments.js';
import type { AdmitEncodedImages, AttachmentStoreLike, ImageLimitsPayload } from '../attachments.js';
import { SubmitLane } from '../runtime/submit-lane.js';
import { AgentTransitionCoordinator, describeTransitionError } from '../runtime/agent-transition.js';
import { projectionFor, inferKind, isPlainTextMessage, isUserQueueRow, messageId, messageSummary, messageTextParts } from '../runtime/submission-queue.js';
import type { QueueItemKind, QueueProjectionItem } from '../runtime/submission-queue.js';
import { RESYNC_CONTROL_SEQ, withSessionAddress } from '../types.js';
import type { JsonValue, NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../types.js';
import {
  SettingsNamespaceSchema,
  normalizeLanguageSection,
  normalizeSettingsScope,
  normalizeStartupModeSection,
  buildDisplayConfigPayload,
  buildStatusConfigPayload,
  normalizeVisibilityPatch,
  resolveVisibilitySettings,
  legacyVisibilityToDisplayItems,
} from '../config/schema.js';
import type { StartupModeSetting } from '../config/schema.js';
import {
  displayPresetItems,
  resolveDisplayEffective,
} from '../config/display-catalog.js';
import type { DisplayEffective } from '../config/display-catalog.js';
import {
  resolveLanguageEffective,
  languageSettingLabel,
  resolveSessionStartupEffective,
  resolveStartupModeEffective,
} from '../config/scopes.js';
import { resolveStatusEffective } from '../config/status-catalog.js';
import { localeForSetting } from '../config/language.js';
import type { LanguageSetting } from '../config/language.js';
import { setUiLocale, uiLocale, t } from '../i18n.js';
import type { StatusItemId } from '../config/status-catalog.js';
import {
  ConfigStore,
  SCOPE_IDS,
  SCOPE_LABELS,
  buildDisplayPickerPayload,
  buildSettingsPickerPayload,
  buildStatusPickerPayload,
} from '../config/scopes.js';
import type { DisplayLayer, ScopeId } from '../config/scopes.js';
import { loadWorkspaceSettings } from '../config/workspace.js';
import { normalizeSessionStartupSection } from '../config/schema.js';
import type { SessionStartupLayer, SessionStartupSetting } from '../config/schema.js';
import type { ForkSourceSessionLike, ForkTurnPayload } from '../fork.js';
import { ToolPresenter } from '../tools.js';
import type { ToolRegistryLike } from '../tools.js';
import { ApprovalAnswerer } from '../approval.js';
import { QuestionBridge } from '../questions.js';
import { CommandBridge } from '../commands.js';
import type { CommandOutcome, CommandRuntimeLike } from '../commands.js';
import { GitInfoCache } from '../runtime/git-info.js';
import { RuntimeSnapshotBuilder, RUNNING_JOB_STATUSES } from '../runtime/snapshot.js';
import type { JobsLike, ProjectionsLike, SessionLike } from '../runtime/snapshot.js';
import { durableTurnBlocksSwitch, evaluateResumeGuard } from '../runtime/resume-guard.js';
import {
  isCurrentResumeSearch,
  toResumeSearchItems,
} from '../runtime/resume-search.js';
import type { ResumeSearchItem } from '../runtime/resume-search.js';
import { MemberRuns, WorkSurfaceBridge } from '../runtime/work-surfaces.js';
import type { JobsSurface, SessionQuerySurface, SubagentSurface } from '../runtime/work-surfaces.js';
import { currentLiveEntryOf, liveTableOf, type LiveSessionEntry, type RuntimeState } from '../runtime/state.js';
import { observeSubmissionAcceptance, type SubmissionSource } from './submission-receipt.js';
import type { SubmissionAcceptance } from './submission-receipt.js';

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
  const rootSessionId = String(sessionId);
  const scoped = agent.ctx;
  const memberRuns = entry.memberRuns ??= new MemberRuns();
  if (!entry.disposeMemberRuns && scoped.on) {
    const disposers = (['subagent/start', 'subagent/end'] as const).map(name =>
      scoped.on(name, (info: { id: string; runId: string }) => {
        const kind = name === 'subagent/start' ? 'start' : 'end';
        if (entry.workSurfaces) entry.workSurfaces.noteEdge(info.id, kind, info.runId);
        else memberRuns.record(info.id, kind, info.runId);
      }),
    );
    entry.disposeMemberRuns = () => { for (const dispose of disposers) dispose(); };
  }
  const bridge = new WorkSurfaceBridge({
    memberRuns,
    sessionId,
    generation,
    agent,
    jobs: scoped.get('jobs') as JobsSurface | undefined,
    subagents: scoped.get('subagents') as SubagentSurface | undefined,
    team: scoped.get('agentTeams') as TeamSurface | undefined,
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
    // B plan: seed three-state origin from the authoritative durable replay so
    // the first process-live snapshot already classifies a live job.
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
  return projectionFor(state).snapshot(
    currentLiveEntryOf(state)?.handle?.agent ?? null,
    state.submitLane,
  );
}

export function pushQueueSnapshot(state: RuntimeState): void {
  if (state.disposed || state.sideParent?.disposed || state.native === null || !state.tuiReady) return;
  const items = currentQueueItems(state);
  const entry = currentLiveEntryOf(state);
  const events: PresentationEvent[] = [];
  if (state.sideParent && entry?.commandBridge) {
    const registry = entry.handle.agent.ctx?.get('commands');
    const commands = registry && entry.commandBridge.commandsForQueue(registry, entry.handle.agent, items.length > 0);
    if (commands) events.push(withSessionAddress(commands, entry.sessionId));
  }
  events.push({
    seq: RESYNC_CONTROL_SEQ,
    kind: 'submission_queue',
    payload: { items } as unknown as JsonValue,
    control: true,
  });
  state.native.pushEvents(events);
}

export function registerQueuedMessage(
  state: RuntimeState,
  message: ReturnType<typeof createUserMessage>,
  kind: QueueItemKind,
  summary: string,
): void {
  const id = messageId(message);
  if (id !== undefined) projectionFor(state).register(id, kind, summary);
}

export function cancelQueueItem(state: RuntimeState, itemId: string): boolean {
  if (state.submitLane.cancel(itemId)) {
    projectionFor(state).forget(itemId);
    pushQueueSnapshot(state);
    return true;
  }
  const agent = currentLiveEntryOf(state)?.handle?.agent;
  if (agent === undefined) return false;
  const removed = agent.inbox.remove(itemId as never);
  if (removed) projectionFor(state).forget(itemId);
  pushQueueSnapshot(state);
  return removed;
}

export function steerQueueItem(state: RuntimeState, itemId: string): boolean {
  const agent = currentLiveEntryOf(state)?.handle?.agent;
  if (agent === undefined || agent.status !== 'running') return false;
  const message = agent.inbox.nextTurn.find((candidate) => messageId(candidate) === itemId);
  if (message === undefined || !agent.inbox.remove(itemId as never)) {
    pushQueueSnapshot(state);
    return false;
  }
  projectionFor(state).register(itemId, 'steer', '转向当前 turn');
  agent.steer(message);
  pushQueueSnapshot(state);
  return true;
}

/**
 * text prompt 的统一提交通道（原 `submit` action 内联路径抽出，
 * 供编辑保存的 staged 重提交复用 —— 语义逐字一致：同一 FIFO lane、同一
 * generation delivery guard、同一投影注册；全文随 metadata 登记供编辑回装）。
 */

export function submitTextViaLane(
  state: RuntimeState,
  agent: Agent,
  logger: Logger,
  text: string,
  deliveryMode: 'queue' | 'steer',
  submissionId?: string,
  source?: SubmissionSource,
): void {
  const live = (): boolean =>
    (source?.current() ?? true) && !state.disposed && !state.inputStopped && currentLiveEntryOf(state)?.handle?.agent === agent;
  const token = deliveryToken(state);
  const laneError = (error: unknown): void =>
    logger.error(
      `[dsh-build-tui] submit lane task failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`,
    );
  const draft = { text };
  const message = createUserMessage({
    content: [{ type: 'text', text }],
    source: { kind: 'user' },
  });
  const queuedId = messageId(message) ?? `prompt-${randomUUID()}`;
  const receiptId = submissionId ?? queuedId;
  /**
   * Queue-row live editing mutates `draft.text` in place; the message handed
   * to DSH is rebuilt from the same identity at lane-turn time, so the staged
   * row and the delivered prompt cannot diverge and the FIFO slot never moves.
   */
  const currentMessage = (): typeof message => ({
    ...message,
    content: [{ type: 'text', text: draft.text }],
  });
  let acceptance: SubmissionAcceptance = 'not-accepted';
  const receipt = (reason?: string, restore = true): void => {
    // Late results belong to their source surface, never to the newly bound
    // session. Rust also resolves only the matching pending submission ID.
    if (!source && (state.disposed || currentLiveEntryOf(state)?.handle?.agent !== agent
      || state.transitionCoordinator.generation !== token.generation)) return;
    if (submissionId === undefined && reason !== undefined && restore) {
      // Queue-edit callers have no composer-owned pending copy. Their failure
      // still needs a visible status, without claiming a draft was restored.
      pushCommandResult(state, `${t(`submit.${acceptance}`)}: ${reason}`, acceptance === 'accepted' ? 'warning' : 'error');
      return;
    }
    pushControlNew(source?.state ?? state, {
      seq: RESYNC_CONTROL_SEQ,
      kind: 'submission-receipt',
      payload: {
        submissionId: receiptId,
        acceptance,
        ...(reason === undefined ? {} : { reason }),
        restore: restore && (!source || acceptance !== 'unknown'),
        ...(source ? { deferUntilEmpty: true } : {}),
        ...(acceptance === 'accepted' ? { submitted: true } : {}),
      },
      control: true,
    });
  };
  projectionFor(state).register(
    queuedId,
    deliveryMode === 'steer' ? 'steer' : 'prompt',
    text,
    text,
  );
  state.submitLane.enqueue(
    live,
    () => {
      // generation delivery guard (final delivery boundary) — the lane's
      // live() above is only the admission gate.
      if (!deliveryAllowed(state, token)) {
        receipt(t('submit.expired'));
        return;
      }
      const probe = observeSubmissionAcceptance(agent, queuedId);
      try {
        if (deliveryMode === 'steer') agent.steer(currentMessage());
        else agent.followup(currentMessage());
        probe.accepted();
      } finally {
        acceptance = probe.acceptance();
        probe.dispose();
      }
      receipt();
      pushQueueSnapshot(state);
    },
    (error: unknown) => {
      // A throwing handoff may already have committed its Inbox splice.
      // Preserve accepted metadata; otherwise remove the local ghost row.
      if (acceptance !== 'accepted') projectionFor(state).forget(queuedId);
      receipt(error instanceof Error ? error.message : String(error));
      pushQueueSnapshot(state);
      laneError(error);
    },
    () => {
      projectionFor(state).forget(queuedId);
      // An explicit queue cancellation discards the pending copy, while a
      // liveness drop restores it only on the still-bound source surface.
      const cancelled = live();
      receipt(t(source && cancelled ? 'queue.cancelled' : 'submit.expired'), !!source || !cancelled);
      pushQueueSnapshot(state);
    },
    {
      id: queuedId,
      text,
      onTextEdit: (next) => {
        draft.text = next;
        const meta = projectionFor(state).rowMetadata(queuedId);
        projectionFor(state).register(queuedId, meta?.kind ?? 'prompt', next, next);
        pushQueueSnapshot(state);
      },
      onChange: () => pushQueueSnapshot(state),
    },
  );
}

/**
 * （Grok queue_pane.rs:363-364 EditSelected / queue_edit.rs
 * enter_queue_edit 同语义）：解析待编辑队列条目的全文并回推
 * `queue_edit_load` 控制事件，Rust 据此把内容回装 composer 进入编辑态。
 *
 * 可编辑面与 Grok origin 路由对齐：
 * - staged prompt（本地提交通道，handoff 前）→ 投影元数据里的完整草稿文本；
 * - 持久 Inbox next-turn prompt → 消息 content 的文本块现算（不冗余存储）。
 * image/steer 行不可文本化编辑，返回 false（Rust 按钮对它们不渲染）。
 */

export function queueItemEditText(state: RuntimeState, itemId: string): string | undefined {
  const staged = state.submitLane.snapshot().find((item) => item.id === itemId);
  if (staged !== undefined) {
    // A staged row is only editable while its lane turn has not started; after
    // that its handoff already read the draft and `editText` refuses.
    if (staged.state !== 'queued') return undefined;
    if (projectionFor(state).rowMetadata(itemId)?.kind !== 'prompt') return undefined;
    const text = state.submitLane.textOf(itemId);
    return text !== undefined && text.trim().length > 0 ? text : undefined;
  }
  const agent = currentLiveEntryOf(state)?.handle?.agent;
  const inbox = agent?.inbox;
  if (inbox === undefined) return undefined;
  // Only `next-turn` PURE-TEXT rows are editable: steer rows are already
  // attached to the current turn, image rows cannot be losslessly textified,
  // and any other non-text block would be dropped by the text-only replacement.
  const message = inbox.nextTurn.find((candidate) => messageId(candidate) === itemId);
  if (message === undefined) return undefined;
  const { texts, images } = messageTextParts(message);
  if (images > 0 || !isPlainTextMessage(message)) return undefined;
  const text = texts.join('\n');
  return text.trim().length > 0 ? text : undefined;
}

/**
 * Resolve the full text for the read-only viewer. Unlike queueItemEditText,
 * image blocks do not disqualify the row: the viewer shows their count plus
 * the text, because it never replaces the message.
 */
export function queueItemViewText(state: RuntimeState, itemId: string): string | undefined {
  const staged = state.submitLane.snapshot().find((item) => item.id === itemId);
  if (staged !== undefined) {
    const text = state.submitLane.textOf(itemId) ?? projectionFor(state).textOf(itemId);
    return text !== undefined && text.length > 0 ? text : undefined;
  }
  const inbox = currentLiveEntryOf(state)?.handle?.agent.inbox;
  if (inbox === undefined) return undefined;
  const message = [...inbox.nextTurn, ...inbox.nextStep].find(
    (candidate) => messageId(candidate) === itemId,
  );
  if (message === undefined) return undefined;
  const { texts, images } = messageTextParts(message);
  const text = texts.join('\n');
  if (text.length === 0) return undefined;
  return images > 0 ? `[${images} image]\n${text}` : text;
}

/**
 * `v` / compact-menu "view full text" for a row whose snapshot text was
 * intentionally omitted (large paste). The response is the same one-shot
 * `queue_view_load` control event; the Inbox remains the only message source.
 */
export function viewQueueItem(state: RuntimeState, itemId: string): boolean {
  const text = queueItemViewText(state, itemId);
  if (text === undefined) {
    pushQueueSnapshot(state);
    return false;
  }
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'queue_view_load',
    payload: { id: itemId, text } as unknown as JsonValue,
    control: true,
  });
  return true;
}

export function editQueueItem(state: RuntimeState, itemId: string): boolean {
  const text = queueItemEditText(state, itemId);
  if (text === undefined) {
    pushQueueSnapshot(state);
    return false;
  }
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'queue_edit_load',
    payload: { id: itemId, text } as unknown as JsonValue,
    control: true,
  });
  return true;
}

/**
 * Queue-row live edit: write the current composer text back to the
 * SAME queue row as the user types. Inbox `next-turn` rows use the official
 * `Inbox.replace` with the SAME message id, so the row keeps its identity and
 * FIFO position; staged rows mutate the lane's draft in place (the staged task
 * reads that draft at handoff, so its position is also kept). Empty text is
 * never written: an empty composer leaves the last non-empty queue content in
 * place rather than creating an empty pending turn.
 *
 * The host has no hold seam (probe): a turn boundary may still claim
 * the row while the editor is open. The explicitly accepted that race
 * until the host provides a reliable hold; this function never fakes one.
 */
export type QueueEditSyncResult =
  | 'updated'
  | 'unchanged'
  | 'empty'
  /** The row truly left the queue/current Inbox (claimed, cancelled, gone). */
  | 'gone'
  /** The host moved the row to next-step / already took it for this turn. */
  | 'taken'
  /** The host seam threw or refused while the row is still present. */
  | 'failed'
  /** The agent/handle is temporarily unavailable (transition/session switch). */
  | 'unavailable'
  /** The row now holds a non-text block, so a text-only replace would drop data. */
  | 'invalid';

export function syncQueueItemEdit(
  state: RuntimeState,
  itemId: string,
  text: string,
): QueueEditSyncResult {
  if (text.trim().length === 0) return 'empty';
  const staged = state.submitLane.snapshot().find((item) => item.id === itemId);
  if (staged !== undefined) {
    // Host-side dedupe: a final write that repeats the already-written text
    // must not append another durable splice; report `unchanged` so the UI
    // does not claim an update that never happened.
    if (state.submitLane.textOf(itemId) === text) return 'unchanged';
    // `editText` refreshes the projection through the lane's `onTextEdit` hook
    // (one snapshot per change) and updates the task's draft in place.
    if (state.submitLane.editText(itemId, text)) return 'updated';
    // The lane started (staged → running) but a same-id Inbox next-turn row
    // may already exist after handoff; fall through and edit THAT row instead
    // of calling a live handoff "gone".
  }
  const inbox = currentLiveEntryOf(state)?.handle?.agent.inbox;
  if (inbox === undefined) return 'unavailable';
  const index = inbox.nextTurn.findIndex((candidate) => messageId(candidate) === itemId);
  if (index < 0) {
    pushQueueSnapshot(state);
    // A row moved to next-step has been taken for the current turn; that is
    // not a write failure, but delivery is still unconfirmed from this seam.
    if (inbox.nextStep.some((candidate) => messageId(candidate) === itemId)) return 'taken';
    // A staged row that is still tracked but no longer editable is mid-handoff,
    // not confirmed gone; the next keystroke/result can retry after Inbox
    // lands. Only a row absent from both authorities is genuinely gone.
    return staged === undefined ? 'gone' : 'unavailable';
  }
  const current = inbox.nextTurn[index];
  if (!isPlainTextMessage(current)) {
    // The row changed or was never safely editable: refuse the text-only
    // replacement rather than silently dropping a non-text block.
    pushQueueSnapshot(state);
    return 'invalid';
  }
  if (messageTextParts(current).texts.join('\n') === text) return 'unchanged';
  const replacement = {
    ...createUserMessage({
      content: [{ type: 'text', text }],
      source: { kind: 'user' },
    }),
    // Same identity keeps the row, metadata and receipt keyed to one message;
    // the durable splice is still the official Inbox record of the edit.
    id: itemId,
  };
  let replaced = false;
  try {
    replaced = inbox.replace(itemId as never, replacement as never);
  } catch {
    replaced = false;
  }
  if (!replaced) {
    pushQueueSnapshot(state);
    // Distinguish a host failure from a genuinely vanished row: a present id
    // means the user can still retry / recover.
    if (inbox.nextTurn.some((candidate) => messageId(candidate) === itemId)) return 'failed';
    if (inbox.nextStep.some((candidate) => messageId(candidate) === itemId)) return 'taken';
    return 'gone';
  }
  projectionFor(state).register(itemId, 'prompt', text, text);
  pushQueueSnapshot(state);
  return 'updated';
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
      cause: string;
      /**
       * The row is back in the queue while the agent is idle. The pinned host
       * exposes no wake-only seam, so a restored row waits for the next
       * submitted input instead of resuming by itself; receipts must say so.
       */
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

/** Public per-agent notifications observed during one delivery attempt. */
interface DispatchEvidence {
  /**
   * Both channels were actually subscribed. Without this, "nothing observed"
   * does not prove the identity was not delivered, so a write-back is unsafe.
   */
  observing: boolean;
  /** The host claimed this identity for a step: it has been delivered. */
  claimed: boolean;
  /** The identity was explicitly discarded: it must not be resurrected. */
  discarded: boolean;
}

/**
 * Watch the public inbox notifications for one identity and return a disposer
 * plus what it observed. Subscribed after our own canceled remove, so only
 * later delivery/discard events count. If the agent scope cannot provide both
 * subscriptions, the result is `observing: false`: absence of evidence is then
 * reported as uncertainty, never as either delivery or loss.
 */
function observeDispatchEvidence(agent: Agent, id: string): () => DispatchEvidence {
  let claimed = false;
  let discarded = false;
  let observedClaim = false;
  let observedDiscard = false;
  const offs: Array<() => void> = [];
  const ctx = (agent as { ctx?: Context }).ctx;
  const on = typeof ctx?.on === 'function'
    ? (ctx.on.bind(ctx) as (
      name: string,
      listener: (payload: { agent?: unknown; message?: unknown }) => void,
    ) => () => void)
    : undefined;
  if (on !== undefined) {
    const observe = (name: string, found: () => void): boolean => {
      try {
        offs.push(on(name, (payload) => {
          if (payload.agent !== agent) return;
          if (messageId(payload.message) === id) found();
        }));
        return true;
      } catch {
        // Agent scope already closed: this channel cannot prove anything.
        return false;
      }
    };
    observedClaim = observe('agent/inbox/claimed', () => { claimed = true; });
    observedDiscard = observe('agent/inbox/discarded', () => { discarded = true; });
  }
  return () => {
    for (const off of offs) {
      try { off(); } catch { /* the scope may already be unwound */ }
    }
    return { observing: observedClaim && observedDiscard, claimed, discarded };
  };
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
  state: RuntimeState,
  itemId: string,
  location: 'next-step' | 'next-turn',
  message: unknown,
  prior: { kind: QueueItemKind; summary: string } | undefined,
): void {
  const projection = projectionFor(state);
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
 * `[Send now]` —— 把选中队列条目立即派发。DSH 无
 * 「cancel-and-send」单 seam（Grok send-now 的取消语义在 dsh 归 TUI 之外的
 * 官方 cancel 动作），这里用官方可用操作组合：
 * - staged 条目：已在提交通道排队（下次 lane 轮到即发），Send now 无意义 →
 *   gone + 诚实回执；
 * - 持久 next-turn 条目 + agent 运行中：`inbox.remove` + `agent.steer`
 *   （官方 mid-turn 派发 seam，条目让位于当前 turn 的输出流）；
 * - 持久 next-turn 条目 + agent 空闲：`inbox.remove` + `agent.followup`
 *   （取消后的滞留行由此排到 next-turn 尾部；它是否成为下一回合取决于前面
 *   是否还有行，回执不承诺具体位置）。
 *
 * 安全边界：宿主没有原子 `sendNow`/move seam，且 `steer` 拒绝
 * 仍在 pending 的同一 id，所以 remove 与 steer/followup 是两步、非原子的。
 * 落地判定以 dispatch 后 Inbox 的实际内容为准：运行中但 abort 已置位时，
 * pinned host 会把 `steer` 静默改投 next-turn，此时回执与队列行必须改述为
 * 「已排入队列」，不能报「并入当前回合」，也不能承诺「下一回合」（next-turn
 * 是尾插 FIFO，前面可能已有行）。dispatch 抛错时只按公开证据收口：身份仍
 * pending（含改投）就不复制；公开 `agent/inbox/claimed` 通知证明已投递就不
 * 复活；公开 discard 证明已取消也不复活；只有两条通知通道都订阅成功、且都
 * 未触发时才用 `splice` 按原邻居位置写回。订阅不可用（受控 seam / 作用域
 * 已关）时“未观察到”不等于“未投递”，因此不写回，回执明确报「无法确认」。
 * `inbox.remove` 抛错时尚未建立证据订阅，只按 pending 收口：仍在就是恢复，
 * 不在就同样报「无法确认」，不盲目重插。空闲恢复没有公开 wake seam，恢复行
 * 不会自行开始，回执明确说明；写回本身失败才报「未能恢复」。真正的原子保证
 * 仍需宿主 move/rollback seam；上述 claim/discard 与 remove 抛错分支均为受控
 * 注入可复现，不是 pinned host 的自然故障路径。
 */
export function sendNowQueueItem(state: RuntimeState, itemId: string): QueueDispatchResult {
  const agent = currentLiveEntryOf(state)?.handle?.agent;
  const inbox = agent?.inbox;
  if (agent === undefined || inbox === undefined) return { status: 'gone' };
  if (state.submitLane.snapshot().some((item) => item.id === itemId)) return { status: 'gone' };
  const mode = agent.status === 'running' ? 'steer' : 'followup';
  return dispatchQueueIdentity(state, agent, itemId, mode);
}

/**
 * The ONE remove + dispatch + evidence routine shared by `[Send now]` and the
 * paused-queue resume. Both seams are two-step (`inbox.remove` then
 * `steer`/`followup`) with no atomic host move, so the honest landing answer
 * must come from the public evidence channels instead of a blind rollback:
 *
 * - the identity is still pending afterwards → the host accepted the insert, so
 *   nothing is written back;
 * - `agent/inbox/claimed` says the host took it for a step → delivered, never
 *   re-inserted (that would deliver the same message twice);
 * - `agent/inbox/discarded` says it was canceled → never resurrected;
 * - neither channel could be subscribed → "nothing observed" cannot rule out a
 *   delivery, so it is reported as uncertain and NOT re-inserted;
 * - both channels were live and silent → the removable row is put back at its
 *   captured neighbours (order preserved).
 */
function dispatchQueueIdentity(
  state: RuntimeState,
  agent: Agent,
  itemId: string,
  mode: 'steer' | 'followup',
): QueueDispatchResult {
  const inbox = agent.inbox;
  const queued = inbox.nextTurn;
  const index = queued.findIndex((candidate) => messageId(candidate) === itemId);
  const message = index < 0 ? undefined : queued[index];
  if (message === undefined) {
    pushQueueSnapshot(state);
    return { status: 'gone' };
  }
  // The lifecycle's `agent/inbox/discarded` listener forgets this during our
  // own remove, so capture it first: a failed/retargeted dispatch must still
  // present the original image kind and summary.
  const prior = projectionFor(state).rowMetadata(itemId);
  const previousId = index > 0 ? messageId(queued[index - 1]) : undefined;
  const followingId = index + 1 < queued.length ? messageId(queued[index + 1]) : undefined;
  try {
    if (!inbox.remove(itemId as never)) {
      pushQueueSnapshot(state);
      return { status: 'gone' };
    }
  } catch (error) {
    // No evidence subscription exists yet, and the remove may have committed
    // its durable splice. Only the Inbox can prove the row is still there;
    // anything else is reported as uncertain rather than re-inserted.
    const cause = describeDispatchError(error);
    const pending = pendingLocation(inbox, itemId) !== undefined;
    pushQueueSnapshot(state);
    return pending
      ? failedRestored(cause, agent)
      : { status: 'failed', outcome: 'uncertain', cause };
  }
  // Observe only events after our own canceled remove: a synchronous claim
  // inside `steer`/`followup` (the driver claims its first step before the
  // send call returns) is delivery evidence, not a lost row.
  const stopWatching = observeDispatchEvidence(agent, itemId);
  let failure: unknown;
  let failed = false;
  try {
    if (mode === 'steer') agent.steer(message);
    else agent.followup(message);
  } catch (error) {
    failed = true;
    failure = error;
  }
  const observed = stopWatching();
  const location = pendingLocation(inbox, itemId);
  if (!failed) {
    // Success means the host committed its insert. Report where it actually
    // landed instead of assuming the requested boundary.
    if (location !== undefined) {
      noteQueueLanding(state, itemId, location, message, prior);
      pushQueueSnapshot(state);
      return { status: 'sent', mode: location === 'next-step' ? 'steer' : 'followup' };
    }
    // Already claimed/handed off by the wake: no pending row to project.
    projectionFor(state).forget(itemId);
    pushQueueSnapshot(state);
    return { status: 'sent', mode };
  }
  const cause = describeDispatchError(failure);
  if (location !== undefined) {
    // The host accepted the insert before throwing; the identity is still
    // pending, so write nothing back.
    noteQueueLanding(state, itemId, location, message, prior);
    pushQueueSnapshot(state);
    return failedRestored(cause, agent);
  }
  if (observed.claimed) {
    // The throw arrived after the host claimed this identity for a step: it is
    // delivered, so re-inserting it would deliver it a second time. Project the
    // real claim receipt (认领中/已插话) instead of dropping it silently —
    // never for a host context injection, which is not a user row.
    projectionFor(state).noteClaim(itemId, message);
    pushQueueSnapshot(state);
    return { status: 'sent', mode };
  }
  if (observed.discarded) {
    // A public discard notification proves the identity was canceled while we
    // were dispatching; re-inserting it would resurrect canceled input.
    projectionFor(state).forget(itemId);
    pushQueueSnapshot(state);
    return { status: 'failed', outcome: 'discarded', cause };
  }
  if (!observed.observing) {
    // Without both notification channels, "nothing observed" cannot rule out
    // a delivery that happened before the throw. Never blind-insert.
    projectionFor(state).forget(itemId);
    pushQueueSnapshot(state);
    return { status: 'failed', outcome: 'uncertain', cause };
  }
  const restored = restoreRemovedPrompt(inbox, message, index, previousId, followingId);
  if (restored) {
    // The row now lives in next-turn again (or a listener already moved it);
    // re-register the captured metadata under the boundary it actually holds.
    const landed = pendingLocation(inbox, itemId);
    if (landed !== undefined) noteQueueLanding(state, itemId, landed, message, prior);
    pushQueueSnapshot(state);
    return failedRestored(cause, agent);
  }
  pushQueueSnapshot(state);
  return { status: 'failed', outcome: 'lost', cause };
}

/**
 * keepInbox 续队的 settle 臂。
 * `cancel{keepInbox:true}` 之后宿主不会自行 re-kick driver，这里等回合真正
 * settle（`agent.whenIdle()`）后按官方 seam 组合重派队首：全部摘下 →
 * `followup(head)` 唤醒 driver → 余量按原序 `inbox.append` 回装（followup 是
 * 尾追加，只摘队首会把 [B,C] 倒成 [C,B]）。
 *
 * 教训（final-e2e GE-~07）：此前的守卫出口全部是裸
 * `return` —— 里「队列条目在取消前已被宿主自然续队领用进新回合、Esc
 * 取消的正是那个新回合」，settle 时队列为空走 `pending.length === 0` 早退，
 * diag 零痕迹，无法区分「队列空（合法零动作）」与「守卫哑火/断链」。
 * 现在每个出口都有稳定 diag 令牌；队列空是 **info** 级显式解释（这是
 * keepInbox 的预期结局之一：队首已被取消回合领用，或队列本就为空 —— 被取消
 * 回合自身的 prompt 按 grok 取消语义保持弃置，不复活、不重排，见）。
 * 守卫集合本身不变（disposed/inputStopped/transition/restartBusy/身份漂移/
 * 非 idle/队列空 → 零动作），派发动作与 seam 组合逐字保持 Q 波原样。
 */

export async function settleCancelQueueContinuation(
  state: RuntimeState,
  agent: Agent,
  logger: Logger,
): Promise<void> {
  await agent.whenIdle();
  if (state.disposed || state.inputStopped) {
    logger.debug('[dsh-build-tui] cancel continuation: skipped (disposed or input frozen)');
    return;
  }
  if (state.transitionCoordinator.inProgress || state.restartBusy) {
    logger.debug('[dsh-build-tui] cancel continuation: skipped (session transition owns the settle)');
    return;
  }
  if (currentLiveEntryOf(state)?.handle?.agent !== agent) {
    logger.debug('[dsh-build-tui] cancel continuation: skipped (session switched — entries belong to the old session)');
    return;
  }
  if (agent.status !== 'idle') {
    logger.debug('[dsh-build-tui] cancel continuation: skipped (new work started — natural queue continuation)');
    return;
  }
  const inbox = agent.inbox;
  const pending = [...inbox.nextTurn];
  if (pending.length === 0) {
    logger.info(
      '[dsh-build-tui] cancel continuation: queue empty at settle (head already claimed by the cancelled turn, or nothing was queued) — nothing to re-dispatch',
    );
    return;
  }
  for (const message of pending) {
    const id = messageId(message);
    if (id !== undefined) inbox.remove(id as never);
  }
  agent.followup(pending[0]!);
  for (const message of pending.slice(1)) {
    inbox.append('next-turn', message as never);
  }
  pushQueueSnapshot(state);
  logger.info('[dsh-build-tui] cancel: queue head re-dispatched (keepInbox continuation)');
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

/**
 * Agents whose paused-queue resume is currently running, so a synchronous
 * Inbox listener (or a re-entrant caller) cannot start a second pass in the
 * middle of one. This is an in-call guard, not a delivery ledger: once the
 * pass returns, the host's Inbox is the only authority, and a row that is
 * still pending is unclaimed by definition.
 */
const resumingAgents = new WeakSet<Agent>();

function stillPending(inbox: Agent['inbox'], id: string): boolean {
  return inbox.nextTurn.some((candidate) => messageId(candidate) === id);
}

/**
 * 「继续发送」：wake the paused queue by dispatching exactly ONE row the host
 * has not claimed — the TAIL of `Inbox.next-turn`.
 *
 * Why the tail and not the head: `followup` appends at the tail and wakes the
 * driver, which then drains `next-turn` in FIFO order. Dispatching the tail
 * therefore resumes the whole queue in order while touching a single identity:
 * no bulk remove, no re-insert dance, no chance to re-send a claimed row, and
 * the remaining rows keep their positions (and attachments) untouched.
 *
 * This is deliberately NOT `settleCancelQueueContinuation`: that helper belongs
 * to the existing cancel chain and unconditionally pulls the entire queue. Here
 * every identity is re-checked against the live Inbox before it is touched,
 * `next-step` (claimed/steering) rows are never read, and the dispatch itself
 * uses the SAME evidence + write-back routine as `[Send now]`
 * (`dispatchQueueIdentity`) instead of a second, blind rollback.
 *
 * A repeated press is safe: the dispatched identity leaves `next-turn` (or is
 * claimed), and the next press picks the then-current tail. If the row could
 * not be removed, nothing is dispatched and the honest status is reported; if
 * the dispatch throws after the host claimed it, nothing is re-inserted.
 */
export type ResumeUnclaimedResult =
  | { status: 'resent'; itemId: string; remaining: number }
  /** Nothing unclaimed is left; `claimed` counts next-step rows still attached. */
  | { status: 'empty'; claimed: number }
  /**
   * The queue tail is a host context injection: the pinned host has no
   * wake-only seam, so dispatching an earlier user row through `followup`
   * would append it past that row and reorder delivery. Report it, touch
   * nothing.
   */
  | { status: 'blocked'; remaining: number }
  | { status: 'unavailable' }
  | { status: 'running' }
  | {
      status: 'failed';
      outcome: 'restored' | 'discarded' | 'uncertain' | 'lost';
      cause?: string;
      remaining: number;
    };

export function resumeUnclaimedQueue(
  state: RuntimeState,
  logger?: Logger,
  target?: { agent: Agent },
): ResumeUnclaimedResult {
  // The caller may resolve the producing window explicitly (a stamped action);
  // never fall back to whatever agent happens to be live when the stamp is
  // stale — that would re-target an old window's action at the new session.
  const agent = target?.agent ?? currentLiveEntryOf(state)?.handle?.agent;
  const inbox = agent?.inbox;
  if (agent === undefined || inbox === undefined) return { status: 'unavailable' };
  if (state.disposed || state.inputStopped) return { status: 'unavailable' };
  // A session transition owns the settle boundary; a controlled harness may
  // omit the coordinator entirely, which is the same "no transition" answer.
  if (state.transitionCoordinator?.inProgress === true || state.restartBusy === true) {
    return { status: 'unavailable' };
  }
  // The resolved agent must still own the live window: a switch that landed
  // between the stamp check and this call aborts instead of mutating the wrong
  // session (staged lane included).
  if (currentLiveEntryOf(state)?.handle?.agent !== agent) return { status: 'unavailable' };
  // A running turn continues the queue by itself; a bulk resume would race the
  // driver and is not what the pause notice offers.
  if (agent.status !== 'idle') return { status: 'running' };
  if (resumingAgents.has(agent)) return { status: 'running' };
  resumingAgents.add(agent);
  try {
    const tail = inbox.nextTurn[inbox.nextTurn.length - 1];
    if (tail === undefined) {
      pushQueueSnapshot(state);
      return { status: 'empty', claimed: inbox.nextStep.length };
    }
    const tailId = messageId(tail);
    if (tailId === undefined) {
      pushQueueSnapshot(state);
      return { status: 'empty', claimed: inbox.nextStep.length };
    }
    // Host context injections are not user submissions: never count them as
    // unclaimed work, and never hop a user row PAST a non-user tail (followup
    // appends at the tail, which would reorder the driver's FIFO).
    if (!isUserQueueRow(tail)) {
      const remaining = inbox.nextTurn.filter(isUserQueueRow).length;
      pushQueueSnapshot(state);
      logger?.info(
        '[dsh-build-tui] queue resume: tail is a host context injection — no safe wake seam, nothing dispatched',
      );
      return { status: 'blocked', remaining };
    }
    const dispatched = dispatchQueueIdentity(state, agent, tailId, 'followup');
    const remaining = inbox.nextTurn.filter(isUserQueueRow).length;
    logger?.info(
      `[dsh-build-tui] queue resume: tail=${tailId} result=${dispatched.status}`
        + `${dispatched.status === 'failed' ? `/${dispatched.outcome}` : ''} remaining=${remaining}`,
    );
    if (dispatched.status === 'sent') {
      return { status: 'resent', itemId: tailId, remaining };
    }
    if (dispatched.status === 'gone') {
      // The identity left the Inbox between the pick and the remove: that is a
      // claim/consume, not a failure to report as "still queued".
      return { status: 'empty', claimed: inbox.nextStep.length };
    }
    return {
      status: 'failed',
      outcome: dispatched.outcome,
      ...(dispatched.cause === undefined ? {} : { cause: dispatched.cause }),
      remaining,
    };
  } finally {
    resumingAgents.delete(agent);
  }
}

/**
 * 「清空未发项」：remove staged rows and unclaimed Inbox `next-turn` rows.
 * Claimed rows (Inbox `next-step`) and rows that leave `next-turn` during the
 * pass are kept and reported, never silently dropped.
 */
export type ClearUnclaimedResult = UnclaimedQueueTally;

export function clearUnclaimedQueue(
  state: RuntimeState,
  target?: { agent: Agent },
): ClearUnclaimedResult {
  const tally = emptyTally();
  const agent = target?.agent ?? currentLiveEntryOf(state)?.handle?.agent;
  // Fail closed: the cleared staged lane and Inbox must belong to the window
  // the action came from, and that window must still be the delivered one.
  if (agent === undefined) return tally;
  if (state.disposed || state.inputStopped) return tally;
  if (state.transitionCoordinator?.inProgress === true || state.restartBusy === true) {
    return tally;
  }
  if (currentLiveEntryOf(state)?.handle?.agent !== agent) return tally;
  for (const staged of state.submitLane.snapshot()) {
    if (staged.state !== 'queued') {
      // The lane turn already started: the handoff read its draft and it is no
      // longer cancellable here (it counts as started work, not a clear).
      tally.claimed += 1;
      continue;
    }
    if (state.submitLane.cancel(staged.id)) {
      projectionFor(state).forget(staged.id);
      tally.staged += 1;
    } else if (state.submitLane.snapshot().some((item) => item.id === staged.id)) {
      tally.failed += 1;
    } else {
      tally.claimed += 1;
    }
  }
  const inbox = agent.inbox;
  for (const message of [...inbox.nextTurn]) {
    const id = messageId(message);
    if (id === undefined) continue;
    // Host context injections are not the user's queued messages: keep them
    // (and their position) and say so, instead of silently clearing them.
    if (!isUserQueueRow(message)) {
      tally.injected += 1;
      continue;
    }
    if (!stillPending(inbox, id)) {
      tally.claimed += 1;
      continue;
    }
    try {
      if (inbox.remove(id as never)) {
        projectionFor(state).forget(id);
        tally.host += 1;
      } else if (stillPending(inbox, id)) {
        tally.failed += 1;
      } else {
        tally.claimed += 1;
      }
    } catch {
      if (stillPending(inbox, id)) tally.failed += 1;
      else tally.claimed += 1;
    }
  }
  pushQueueSnapshot(state);
  return tally;
}

export const SNAPSHOT_PUSH_INTERVAL_MS = 1000;

/** 进程级 git 信息缓存（cwd 键控；TTL 内不重复 spawn git）。 */
