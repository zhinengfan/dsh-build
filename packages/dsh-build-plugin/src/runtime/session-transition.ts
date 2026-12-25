import { stopInlineShells } from './inline-shell.js';
import { enterChat, pushCommandResult } from '../lifecycle.js';
//! Moved out of `index.ts` (runtime/session-transition.ts).

import { inputLockSeq, pushControlNew } from './window-control.js';
import { recordSessionOpened } from './session-badges.js';
import { disposeChatBindings, disposeChatWindowForSwitch, ensureLiveEntry, unbindChatWindow } from './live-entry.js';
import { teardown } from './teardown.js';
import { activeSessionOf, clearSessionWatermark, currentLiveEntryOf, liveTableOf, type LiveSessionEntry, type OpenCommittedReceipt } from './state.js';
import { attachForkWorkspace, createOrResumeAgent, prepareAgentFork, resolveStartupScreenModePayload } from './session-startup.js';
import { resumeGuardHint } from './resume-picker-runtime.js';
import { randomUUID } from 'node:crypto';
import { appendFileSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import z from '@deepseek-ai/schemastery';
import { createUserMessage, ToolCallId } from '@deepseek-ai/dsh-llm';
import { admitEncodedImages } from '@deepseek-ai/dsh-attachment';
import { SessionId, SessionSeq } from '@deepseek-ai/dsh-session';
import type { Session, SessionEvent, SessionHeader, SessionStore } from '@deepseek-ai/dsh-session';
import type { Agent, AgentCancelCause, AgentHandle, AgentRegistry } from '@deepseek-ai/dsh-agent';
import type { AgentDefaultModelConfig } from '@deepseek-ai/dsh-agent-default-model';
import { EventBatcher } from '../batcher.js';
import { foldTurnCopyText, PresentationProjector } from '../projection.js';
import { attachmentImageLimits, submitWithImages } from '../attachments.js';
import type { AdmitEncodedImages, AttachmentStoreLike, ImageLimitsPayload } from '../attachments.js';
import { SubmitLane } from '../runtime/submit-lane.js';
import { AgentTransitionCoordinator, describeTransitionError } from '../runtime/agent-transition.js';
import { SubmissionQueueProjection, messageId } from '../runtime/submission-queue.js';
import type { QueueItemKind } from '../runtime/submission-queue.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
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
import { latestSessionTitle, persistedHeaderOf, type PersistedSessionRecord } from '../session-picker.js';
import { buildForkPickerPayload } from '../fork.js';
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
  dropViewportCheckpoint,
  readViewportPreview,
} from '../runtime/resume-viewport-runtime.js';
import type { ViewportPreview } from '../runtime/resume-viewport-runtime.js';
import {
  isCurrentResumeSearch,
  toResumeSearchItems,
} from '../runtime/resume-search.js';
import type { ResumeSearchItem } from '../runtime/resume-search.js';
import { WorkSurfaceBridge } from '../runtime/work-surfaces.js';
import type { JobsSurface, SessionQuerySurface, SubagentSurface } from '../runtime/work-surfaces.js';
import type { RuntimeState } from '../runtime/state.js';

/** 一次日志读取确定的分支截点与可选回合。 */
export interface ForkAdmission {
  /** 所选回合的 `turn/end` 序号，复制时包含该事件。 */
  boundary: number;
  /** 本次准入时已结束的回合。 */
  turns: ForkTurnPayload[];
  /** The authoritative Session Log seq represented by this admission fold. */
  projectionRevision: number;
}

/** 时间线和回退选择器确认时的会话、窗口代次与日志位置。 */
export interface ForkActionIdentity {
  sessionId?: string;
  generation?: number;
  /** Durable Session Log seq represented by the Rust branch projection. */
  projectionRevision?: number;
}

/**
 * 按已送达的窗口核对来源。日志在选择后可以继续增长，选择时的序号
 * 必须落在当前日志里，并覆盖所选回合。身份不匹配时先提示再返回 null。
 */
function admitBranchIdentity(
  state: RuntimeState,
  identity: ForkActionIdentity,
): ReturnType<typeof buildForkPickerPayload> | null {
  const source = activeSessionOf(state);
  const stampedSession = identity.sessionId;
  if (
    source === null ||
    typeof stampedSession !== 'string' ||
    stampedSession.length === 0 ||
    stampedSession !== String(source.id)
  ) {
    pushCommandResult(state, t('fork.stale_identity'), 'error');
    return null;
  }
  const delivered = state.deliveredWindow;
  const stampedGeneration = identity.generation;
  if (stampedGeneration === undefined) {
    if (delivered !== null || state.transitionCoordinator.generation !== 0) {
      pushCommandResult(state, t('fork.stale_identity'), 'error');
      return null;
    }
  } else if ((delivered !== null && delivered.sessionId !== stampedSession) ||
      stampedGeneration !== (delivered?.generation ?? 0)) {
    pushCommandResult(state, t('fork.stale_identity'), 'error');
    return null;
  }
  // 折取一次：revision 比对与调用方（admitForkBoundary）的 turns 需求共用。
  const payload = buildForkPickerPayload(source as ForkSourceSessionLike);
  if (
    typeof identity.projectionRevision !== 'number' ||
    !Number.isSafeInteger(identity.projectionRevision) ||
    identity.projectionRevision < 0 ||
    identity.projectionRevision > payload.projectionRevision
  ) {
    pushCommandResult(state, t('fork.stale_revision'), 'error');
    return null;
  }
  return payload;
}

/**
 * 在冻结输入前同步校验截点。命令默认取最近的 turn/end，显式选择必须
 * 仍是当前日志中的 turn/end。没有可用截点时不启动切换。
 */
export function admitForkBoundary(
  state: RuntimeState,
  requestedBoundary: number | undefined,
  identity?: ForkActionIdentity,
): ForkAdmission | null {
  const source = activeSessionOf(state);
  if (currentLiveEntryOf(state) === null || source === null || state.sessions === null) return null;
  // identity 校验内的折取结果直接复用，同一日志不折两次。
  const payload =
    identity === undefined
      ? buildForkPickerPayload(source as ForkSourceSessionLike)
      : admitBranchIdentity(state, identity);
  if (payload === null) return null;
  const turns = payload.turns;
  const boundary = requestedBoundary ?? turns.at(-1)?.boundary;
  if (boundary === undefined) {
    pushCommandResult(state, t('fork.no_boundary'), 'error');
    return null;
  }
  if (!turns.some((turn) => turn.boundary === boundary)) {
    pushCommandResult(state, t('fork.stale_boundary'), 'error');
    return null;
  }
  if (
    identity !== undefined &&
    typeof identity.projectionRevision === 'number' &&
    identity.projectionRevision < boundary
  ) {
    pushCommandResult(state, t('fork.stale_revision'), 'error');
    return null;
  }
  return { boundary, turns, projectionRevision: payload.projectionRevision };
}

/** 普通分支与回退共用切换流程。`/fork` 复用同一次命令处理中的准入结果。 */
export async function transitionToFork(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  requestedBoundary: number | undefined,
  opts?: { directive?: string; identity?: ForkActionIdentity; admission?: ForkAdmission; entry?: 'fork' | 'rewind' },
): Promise<OpenCommittedReceipt | undefined> {
  const sourceEntry = currentLiveEntryOf(state);
  const sourceHandle = sourceEntry?.handle ?? null;
  const source = sourceEntry?.session ?? null;
  const sessions = state.sessions;
  if (state.disposed) return;
  if (sourceEntry === null || sourceHandle === null || source === null || sessions === null) return;
  // 没有可用的 turn/end 时同步拒绝，保留当前输入和窗口。
  const admission = opts?.admission ?? admitForkBoundary(state, requestedBoundary, opts?.identity);
  if (admission === null) return;
  const { boundary } = admission;
  const draftPrefill = opts?.directive?.trim() || undefined;
  const parentId = source.id;
  const sourceSettings = sourceEntry.configStore;
  const window = state.deliveredWindow;
  const assertCurrent = (released: boolean) => {
    if (state.disposed || state.deliveredWindow !== window ||
        currentLiveEntryOf(state) !== (released ? null : sourceEntry)) throw new Error(t('submit.expired'));
  };
  const title = latestSessionTitle(source.snapshotEvents());
  const branchSource = { id: String(parentId), ...(title === undefined ? {} : { title }) };
  const coordinator = state.transitionCoordinator;
  let openedTargetId: string | undefined;
  const outcome = await coordinator.transition({
    freezeInput: () => {
      state.inputStopped = true;
      // the blocking control the freeze contract mandates —
      // Rust locks input (draft kept on Enter) from this moment, covering the
      // whole visible transition window.
      acquireInputLock(state, 'fork');
      pushCommandResult(state, t('fork.switching'));
    },
    quiesceSource: async () => {
      state.userTerminal?.hideFor(sourceHandle.agent);
      sourceHandle.agent.cancel({ kind: 'user' }, { keepInbox: true });
      await stopInlineShells(state, sourceEntry.sessionId);
      await sourceHandle.agent.whenIdle();
      await state.submitLane.whenIdle();
    },
    flushSource: () => sessions.flush(source).then(() => undefined),
    forkChild: async () => {
      assertCurrent(false);
      const fork = await prepareAgentFork(ctx, config, source, SessionSeq(boundary));
      // The child is already durable even if publication or binding fails.
      const childId = fork.id;
      void Promise.resolve()
        .then(() => sourceSettings?.writeSessionForkSource({ childId, sourceId: String(parentId) }))
        .then((recorded) => {
          if (!recorded) logger.warn(`[dsh-build-tui] Fork source preference unavailable for ${childId}`);
        })
        .catch((error: unknown) => {
          logger.warn(`[dsh-build-tui] Fork source preference failed for ${childId}: ${String(error)}`);
        });
      return fork;
    },
    assertCurrent,
    disposeSourceHandle: async () => {
      const cleanupFailures = disposeChatBindings(state);
      logSwitchCleanupFailures(logger, 'branch source cleanup failed', cleanupFailures);
      await sourceHandle.dispose();
    },
    rebindChild: async (childHandle) => {
      assertCurrent(true);
      await attachForkWorkspace(ctx, source, childHandle.agent.session);
      assertCurrent(true);
      // 预填只随 child rebind 走 —— rollback 回父会话的 rebindParent
      // 不带，父 composer 绝不残留子会话的草稿。
      if (!await enterChat(ctx, config, state, logger, childHandle, true, { draftPrefill, branchSource })) {
        throw new Error('fork target did not enter the TUI');
      }
      openedTargetId = String(childHandle.agent.session.id);
      return childHandle;
    },
    commitChild: () => undefined,
    cleanupChild: async (child) => {
      if (currentLiveEntryOf(state)?.handle === child) {
        logSwitchCleanupFailures(logger, 'branch child cleanup failed', disposeChatBindings(state));
      }
      await child.dispose();
    },
    resumeParent: () => {
      if (state.disposed) throw new Error(t('submit.expired'));
      return createOrResumeAgent(ctx, config, logger, parentId, true);
    },
    rebindParent: async (parent: AgentHandle) => {
      if (!await enterChat(ctx, config, state, logger, parent, true, { restoreSettings: sourceSettings ?? undefined })) {
        throw new Error('fork rollback did not restore the source window');
      }
      return parent;
    },
    commitParent: () => undefined,
    restoreInput: () => {
      state.inputStopped = false;
      // close THIS transition's lock (commit and rollback both
      // pass here; the rebind's session_reset/chat_start already self-healed
      // the Rust side, making this unlock a harmless idempotent no-op there).
      releaseInputLock(state);
    },
    failClosed: async (error) => {
      logger.error(`[dsh-build-tui] fatal branch transition failure: ${describeTransitionError(error)}`);
      // Teardown waits for this transition to settle (whenIdle), so awaiting
      // it here would deadlock. Hand off and let the transition reach finally.
      if (state.disposed) return;
      void teardown(state, { kind: 'disposed' }, logger);
    },
    onPhase: (phase, generation) => logger.info(`[dsh-build-tui] transition g${generation}: ${phase}`),
  });
  if (outcome.status === 'committed') {
    pushCommandResult(state, t('fork.entered', { id: activeSessionOf(state)?.id ?? '' }), 'success', true);
    if (openedTargetId !== undefined) {
      const receipt: OpenCommittedReceipt = {
        status: 'committed', targetSessionId: openedTargetId,
        generation: outcome.generation, entry: opts?.entry ?? 'fork',
      };
      recordSessionOpened(state, logger, receipt);
      return receipt;
    }
  } else if (outcome.status === 'rolled-back') {
    logTransitionRollback(logger, outcome, 'fork');
    pushCommandResult(state, t('fork.rolled_back'), 'error', true);
  }
}

/**
 * The rolled-back transition outcome carries the ORIGINAL
 * host error in `outcome.error` (the reason was hidden in tmux — `switchIntoSession` dropped it behind a neutral
 * command_result while the coordinator had the full
 * `SessionFormatUnsupportedError`). Log it loudly; exported for the unit test
 * that pins the logger.error contract.
 */

export function logTransitionRollback(
  logger: Logger,
  outcome: { status: string; error?: unknown },
  label: string,
): void {
  if (outcome.status !== 'rolled-back') return;
  logger.error(`[dsh-build-tui] ${label} rolled back: ${describeTransitionError(outcome.error)}`);
}

/**
 * failed-live-target observation unload diagnostics. The transition's
 * original error is rethrown (or remains `outcome.error` on the fatal path);
 * these lines name the individual cleanup faces that could not unwind, so a
 * genuine host limitation is visible instead of being reported as a clean
 * rollback. Mirrors the existing cold-target cleanup diagnostic.
 */
function logSwitchCleanupFailures(logger: Logger, label: string, failures: readonly string[]): void {
  for (const failure of failures) {
    logger.error(`[dsh-build-tui] ${label}: ${failure}`);
  }
}

/**
 * `/resume` 确认后的唯一执行路径，「退出重启」已被本函数的**进程内
 * 切换** 取代。切换时保留会话，只改变当前观察目标。详见
 * docs/architecture.md#会话交接与恢复。
 *
 *   1) admission（resume-apply 分支已复核 resumeGuardHint 同集守卫；此处复核
 *      target 有效性——非当前会话、live 但**不在活会话表内** fail-closed、
 *      存在于 persistence 候选）；
 *   2) coordinator `transitionObserve`（switch-observe 相位序）——
 *      freeze input → sessions.flush source（落盘后旧会话才可被 resume，
 *      不变）→ register source（unbind 观察面，句柄+绑定整组活进
 *      活会话表；**零 cancel、零 dispose、零 clear**）→ 观察重绑 target
 *      （表内活会话 = 重绑现有句柄，不调 `createOrResumeAgent`/
 *      `agents.resume`；冷目标 = 既有 strict create/resume）→ enterChat
 *      全量重放（session_reset + initialEvents + chat_start 同批；
 *      sessionSwitch 标记让 Rust 用 per-session stash 换装 composer 草稿）→
 *      commit generation → restore input；
 *   3) 失败恢复（合同 6 三句逐字保留、机制改写）：register 前失败 = 仅恢复
 *      输入；register 后失败 = rollback = **重绑活的 source 句柄** + 重放批
 *      （不再从 persistence resume 回 source）；重绑 source 自身失败 →
 *      fatal → 既有 teardown（终端恢复）。
 *
 * 观察上限不变：任一时刻至多一个会话被投影（active_view 语义）；generation
 * delivery guard 沿用 ——旧 generation 的异步交付在窗口内全部被拒。
 */

export async function switchIntoSession(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  targetSessionId: string | undefined,
): Promise<OpenCommittedReceipt | undefined> {
  const sourceEntry = currentLiveEntryOf(state);
  const sourceHandle = sourceEntry?.handle ?? null;
  const source = sourceEntry?.session ?? null;
  const sessions = state.sessions;
  if (state.disposed || state.inputStopped || state.restartBusy === true) return;
  if (sourceEntry === null || sourceHandle === null || source === null || sessions === null) return;
  const sourceId = source.id;

  const guard = resumeGuardHint(ctx, state);
  if (guard !== null) {
    pushCommandResult(state, guard, 'warning');
    return;
  }
  state.restartBusy = true;
  state.inputStopped = true;
  // lock Rust input from the earliest freeze — BEFORE the
  // async persistence admission awaits. Every rejection return below passes
  // through the `finally`, which releases the lock, so no guard arm can
  // leave Rust locked without a transition.
  acquireInputLock(state, 'switch');
  try {
    // Admission: target validity (r2-f12). The guard set (idle + no
    // background job + empty queue + no pending approval/question) is the SAME
    // evaluateResumeGuard set and runs in the resume-apply arm; the
    // draft arm is now auto-stash (Rust per-session draft swap), not a blocker.
    // the physical identity the switch itself observed for the cold
    // target. The preview read is bound to THIS observation, never to the
    // process-wide last-scan map.
    let targetCheckpointKey: string | undefined;
    if (targetSessionId !== undefined) {
      if (targetSessionId === sourceId) {
        pushCommandResult(state, t('resume.already_current'), 'warning');
        return;
      }
      // Live collision fail-closed：live 但**不在活会话表内**的目标（外部
      // live，如他方注册会话）没有可重绑的句柄 → 仍拒（fail-closed，无
      // agents.resume 可走——live collision 会被宿主拒绝）。表内活目标放行，
      // 走重绑观察（合同 6a）。
      if (
        sessions.get(SessionId(targetSessionId)) !== undefined &&
        !liveTableOf(state).has(String(targetSessionId))
      ) {
        pushCommandResult(state, t('resume.target_live'), 'error');
        return;
      }
      // A target already held in the live table needs NO persistence read at
      // all: its handle is the authority, and the live-collision arm above has
      // already rejected the only live case that cannot be rebound. This used
      // to run a full `persistence.list()` (one corpus enumeration) on every
      // switch-back.
      const isLiveTarget = liveTableOf(state).get(String(targetSessionId))?.handle != null;
      if (!isLiveTarget) {
        // Cold target: prove it EXISTS without enumerating the whole corpus.
        // `list()` was the expensive pre-check (the same full directory scan the
        // picker already ran); `stat(id)` answers the same membership question
        // for one id. A backend without `stat` keeps the listing check.
        const persistence = ctx.get('sessionPersistence') as
          | {
            stat?(id: ReturnType<typeof SessionId>): Promise<
              { header?: { id?: string }; location?: { kind?: string; path?: string } } | undefined
            >;
            list?(signal?: AbortSignal): Promise<readonly PersistedSessionRecord[]>;
          }
          | undefined;
        if (persistence !== undefined && typeof persistence.stat === 'function') {
          let missing = false;
          try {
            const row = await persistence.stat(SessionId(targetSessionId));
            // Same unwrap rule as the candidate list: the backend resolves
            // SNAPSHOTS (`{ header, revision, sizeBytes }`), so membership is
            // tested against the unwrapped header id.
            missing = row === undefined || String(row.header?.id ?? '') !== String(targetSessionId);
            const path = row?.location?.path;
            const revision = (row as { revision?: string } | undefined)?.revision;
            if (!missing
              && row?.location?.kind === 'jsonl'
              && typeof path === 'string' && path.length > 0
              && typeof revision === 'string' && revision.length > 0) {
              targetCheckpointKey = JSON.stringify([String(targetSessionId), path, revision]);
            }
          } catch {
            // A stat failure is not proof of absence (a duplicate id, an I/O
            // fault): defer to the strict resume + rollback path below.
            missing = false;
          }
          if (missing) {
            pushCommandResult(state, t('resume.target_missing', { id: targetSessionId }), 'error');
            return;
          }
        } else if (persistence !== undefined && typeof persistence.list === 'function') {
          try {
            // Same shape rule as the candidate list: the backend resolves
            // SNAPSHOTS (`{ header, revision, sizeBytes }`), so membership must
            // be tested against the unwrapped header. Reading `.id` off the
            // snapshot made this check reject EVERY real session — the picker
            // listed a session and the switch then refused it
            // (「not in the persistence store」, user-reported).
            const records = await persistence.list();
            // `SessionHeader.id` is the branded `SessionId`; compare plain
            // strings so the branded/plain mismatch can never mask a real row.
            const listed = records
              .map((record) => persistedHeaderOf(record)?.id)
              .filter((id): id is NonNullable<typeof id> => typeof id === 'string' && id.length > 0)
              .map((id) => String(id));
            if (!listed.includes(String(targetSessionId))) {
              pushCommandResult(state, t('resume.target_missing', { id: targetSessionId }), 'error');
              return;
            }
          } catch {
            // Persistence listing unavailable: proceed; strict resume + rollback
            // remain the honest failure path.
          }
        }
      }
    }
    // A persistence read yields: external work or teardown can change the
    // source even though new TUI submissions are frozen. Revalidate before
    // any cancellation/disposal, with no await between this check and freeze.
    if (state.disposed || currentLiveEntryOf(state) !== sourceEntry) return;
    const currentGuard = resumeGuardHint(ctx, state);
    if (currentGuard !== null) {
      pushCommandResult(state, currentGuard, 'warning');
      return;
    }
    logger.info(
      `[dsh-build-tui] in-process switch into session: ${targetSessionId ?? 'new session'} (from ${sourceId})`,
    );
    state.inputStopped = true;
    pushCommandResult(state, t('resume.switching'));
    let openedTargetId: string | undefined;
    // 目标分臂在 rebindTarget 相位内折算 —— 表内活会话走重绑
    // （零 createOrResumeAgent/agents.resume），否则冷目标走既有 strict
    // resume/create。cleanupTarget 需要区分两臂（活条目构造上完好无损，清
    // 理必须是 no-op；冷目标的半建表面 + 新句柄才需要拆）。
    let liveTargetEntry: LiveSessionEntry | undefined;
    let coldTargetHandle: AgentHandle | undefined;
    let sourceCleanupFailures: string[] = [];
    // Unit 5B: the optimistic Fullscreen viewport for the target, if a verified
    // checkpoint exists for its exact physical revision. Read BEFORE the
    // transition starts; it is painted in `registerSource` — after the source
    // flush succeeded, NOT in the freeze phase — so a flush failure
    // can never strand the screen on the target while the source model still
    // belongs to the old session. The visible first paint lands while the host
    // is still decoding the log. The read is one bounded file read and a miss
    // costs nothing.
    let preview: ViewportPreview | undefined;
    let previewWindow: { sessionId: string; generation: number } | undefined;
    if (targetSessionId !== undefined
      && resolveStartupScreenModePayload(state) !== 'minimal'
      && liveTableOf(state).get(targetSessionId)?.handle == null) {
      // bind the read to the identity THIS switch observed.
      preview = await readViewportPreview(ctx, targetSessionId, targetCheckpointKey).catch(() => undefined);
    }
    let previewShown = false;
    const clearPreview = (): void => {
      if (!previewShown) return;
      previewShown = false;
      // Clear the preview that is actually mounted, addressed by its exact
      // window; never a newer one a later transition may have painted.
      if (previewWindow !== undefined) clearResumeViewport(state, logger, previewWindow);
      previewWindow = undefined;
    };
    const showPreview = (): void => {
      if (targetSessionId !== undefined
        && preview !== undefined
        && liveTableOf(state).get(targetSessionId)?.handle == null) {
        const window = {
          sessionId: targetSessionId,
          generation: state.transitionCoordinator.generation,
        };
        if (previewResumeViewport(state, logger, targetSessionId, preview, window.generation)) {
          previewShown = true;
          previewWindow = window;
        }
      }
    };
    const outcome = await state.transitionCoordinator.transitionObserve<
      AgentHandle,
      AgentHandle
    >({
      freezeInput: () => {
        state.inputStopped = true;
        // the optimistic preview is NOT painted here. It waits until the
        // source flush succeeds (see `registerSource`), so a flush failure can
        // never leave the screen on the target while the input/source model
        // still belong to the source session.
      },
      // 落盘合同不变：flush 在登记之前 —— source 落盘后旧会话
      // 才可被 resume（回滚兜底也依赖已 flush 的日志）。
      flushSource: () => sessions.flush(source).then(() => undefined),
      // 登记 = unbind 观察面 + 条目已在表（切走零 cancel、零 dispose、
      // 零 clear——源句柄与绑定整组留驻）。表内无登记（旧夹具/降级组合）时
      // 从当前窗口补登记，语义同形。
      registerSource: () => {
        // source flush succeeded (this phase only runs after it), so the
        // optimistic target paint can no longer strand a source that was never
        // flushed. Rust stashes the source prefix before replacing the window.
        showPreview();
        const entry = sourceEntry ?? ensureLiveEntry(state, sourceHandle);
        // never drop this array. A source-side cleanup failure must be an
        // explicit source recovery/fatal decision BEFORE any target work;
        // otherwise the switch would continue into a duplicate-registration
        // fatal with the cleanup cause nowhere recorded. We complete the
        // registration phase (sourceRegistered=true) and let rebindTarget
        // abort before target create/bind so the coordinator can rebind the
        // existing living source through the normal rollback path.
        try {
          sourceCleanupFailures = unbindChatWindow(state, entry);
        } catch (cleanupError) {
          sourceCleanupFailures = [describeTransitionError(cleanupError)];
        }
        logSwitchCleanupFailures(logger, 'source cleanup failed during switch', sourceCleanupFailures);
      },
      rebindTarget: async () => {
        if (sourceCleanupFailures.length > 0) {
          // Throwing here (before target create/bind) lets the coordinator
          // take its post-register rollback: rebind the living source. If
          // that rebind also fails, failClosed keeps this cleanup error as
          // the primary `outcome.error` and reports the recovery separately.
          throw new Error(`source observation cleanup failed: ${sourceCleanupFailures.join('; ')}`);
        }
        const existing =
          targetSessionId !== undefined ? liveTableOf(state).get(String(targetSessionId)) : undefined;
        if (existing !== undefined && existing.handle !== null) {
          // 合同 6a：切回活会话 = 重绑现有句柄（不调 createOrResumeAgent/
          // agents.resume —— live collision 会被宿主拒绝）。
          liveTargetEntry = existing;
        } else {
          try {
            coldTargetHandle = await createOrResumeAgent(ctx, config, logger, targetSessionId, true);
          } catch (error) {
            // The host refused the open (`agents.resume`/migration/write
            // lease): the checkpoint's identity is now suspect, so drop both
            // the paint and the file. The rollback rebind starts from the
            // source, never from a speculative tombstone.
            clearPreview();
            if (targetSessionId !== undefined) dropViewportCheckpoint(targetSessionId);
            throw error;
          }
        }
        const targetHandle = liveTargetEntry?.handle ?? coldTargetHandle!;
        // Full rebind via the shared enterChat leg; `sessionSwitch` marks the
        // session_reset so Rust swaps the composer draft from its per-session
        // stash (auto-stash at resume-apply, restored on switch-back).
        try {
          if (!await enterChat(ctx, config, state, logger, targetHandle, true, { sessionSwitch: true, awaitResumeCommit: targetSessionId !== undefined })) {
            throw new Error('resume target did not enter the TUI');
          }
        } catch (error) {
          // `cleanupTarget` never runs for a phase-local throw, so the
          // speculative paint is cleared here. The checkpoint itself stays:
          // the log and its revision are untouched by a bind failure.
          clearPreview();
          // 冷目标的半建表面 + 新句柄就地清理：create 与 enterChat 同在本相位
          // 内，enterChat 抛出时 coordinator 看不到已返回的 target，
          // cleanupTarget 不会跑 —— 相位内失败必须自助拆（句柄不泄漏）。
          // 活目标不是「构造上完好」：失败前 enterChat 已把本条目的观察面
          // （visibility/queue/adapters/catalog/commands）装回
          // 进程级单例；不卸会让 rollback 的 source enterChat 撞重名注册而
          // fatal。这里只卸观察面，源句柄/存活面/按会话水位原样留驻。
          if (liveTargetEntry !== undefined) {
            // unbind attempts every observation face even if a host
            // disposer throws. Its failures are diagnostics only — the
            // original enterChat error below stays the transition's primary
            // cause (and the source rollback below decides recoverability).
            let cleanupFailures: string[] = [];
            try {
              cleanupFailures = unbindChatWindow(state, liveTargetEntry);
            } catch (cleanupError) {
              cleanupFailures = [describeTransitionError(cleanupError)];
            }
            liveTargetEntry = undefined;
            logSwitchCleanupFailures(logger, 'live target cleanup failed during switch', cleanupFailures);
          } else if (coldTargetHandle !== undefined) {
            // surface cleanup is exception-isolated and its failures are
            // diagnostics only; the cold handle disposal and watermark are
            // still attempted, and the original enterChat error stays primary.
            let surfaceFailures: string[] = [];
            try {
              surfaceFailures = disposeChatWindowForSwitch(state);
            } catch (cleanupError) {
              surfaceFailures = [describeTransitionError(cleanupError)];
            }
            logSwitchCleanupFailures(
              logger,
              'cold target surface cleanup failed during switch',
              surfaceFailures,
            );
            try {
              await coldTargetHandle.dispose();
              // Watermark is cleared only after the handle disposal actually
              // succeeded; a failed handle keeps its accounting truthful.
              clearSessionWatermark(state, String(coldTargetHandle.agent.session.id));
              coldTargetHandle = undefined;
            } catch (cleanupError) {
              // 清理失败**不得抢走**原 `enterChat` 异常。
              // 传播给 coordinator 的 transition error 恒为 （rollback 判据
              // 与 `logTransitionRollback` 都读它）； 以自身身份（含 stack）
              // 记在日志里 —— 不吞、不顶替，句柄按未清记账（与旧行为一致）。
              logger.error(
                `[dsh-build-tui] cold target cleanup failed during switch: ${describeTransitionError(cleanupError)}`,
              );
            }
          }
          throw error;
        }
        openedTargetId = String(targetHandle.agent.session.id);
        return targetHandle;
      },
      commitTarget: () => undefined,
      cleanupTarget: async (targetHandle) => {
        // Unit 5B: the optimistic viewport is not a message authority; a failed
        // target must leave no speculative rows behind. The rollback rebind
        // below repaints the source from its own real replay.
        clearPreview();
        if (liveTargetEntry !== undefined) {
          // 活条目：只卸本次失败 bind 装上的观察面；存活面（listener/stream/
          // 审批/提问/快照/batcher/按会话水位）与条目身份原样留驻 —— 之后
          // rollback 的 rebindSource 会重装 source 的观察面。unbind 自身幂等
          // （disposer 先取后调），重复清理不会二次释放；单个 disposer 抛错
          // 不阻断其余面，清理失败按诊断单独记录，不替换转场原错误。
          let cleanupFailures: string[] = [];
          try {
            cleanupFailures = unbindChatWindow(state, liveTargetEntry);
          } catch (cleanupError) {
            cleanupFailures = [describeTransitionError(cleanupError)];
          }
          liveTargetEntry = undefined;
          logSwitchCleanupFailures(logger, 'live target cleanup failed during switch', cleanupFailures);
          return;
        }
        // 冷目标：拆半建表面（零 clear——刚建的桥无挂起可解析）+ 弃新句柄
        // 清记账。 surface and handle cleanup
        // are attempted independently; failures are logged and the caller's
        // original transition error remains the outcome cause.
        let surfaceFailures: string[] = [];
        try {
          surfaceFailures = disposeChatWindowForSwitch(state);
        } catch (cleanupError) {
          surfaceFailures = [describeTransitionError(cleanupError)];
        }
        logSwitchCleanupFailures(
          logger,
          'cold target surface cleanup failed during switch',
          surfaceFailures,
        );
        try {
          await targetHandle.dispose();
          coldTargetHandle = undefined;
          clearSessionWatermark(state, String(targetHandle.agent.session.id));
        } catch (cleanupError) {
          logger.error(
            `[dsh-build-tui] cold target handle cleanup failed during switch: ${describeTransitionError(cleanupError)}`,
          );
        }
      },
      // 合同 6（机制改写）：rollback = 重绑**活的** source 句柄 + 重放批
      // （sessionSwitch 换装语义沿用；source 恒活，无 persistence resume）。
      // 重绑 source 自身失败 → fatal fail closed → 统一 teardown。
      rebindSource: async () => {
        const entry = sourceEntry ?? liveTableOf(state).get(String(sourceId));
        if (entry === undefined) throw new Error('live source entry missing for rollback rebind');
        await enterChat(ctx, config, state, logger, entry.handle, true, { sessionSwitch: true, restoreSettings: entry.configStore ?? undefined });
        return entry.handle;
      },
      commitSource: () => undefined,
      restoreInput: () => {
        state.inputStopped = false;
        // close this switch's lock (see transitionToFork).
        releaseInputLock(state);
      },
      failClosed: async (error) => {
        logger.error(`[dsh-build-tui] fatal switch failure: ${describeTransitionError(error)}`);
        // Teardown waits for this transition to settle (whenIdle), so awaiting
        // it here would deadlock. Hand off and let the transition reach finally.
        if (state.disposed) return;
        void teardown(state, { kind: 'disposed' }, logger);
      },
      onPhase: (phase, generation) => logger.info(`[dsh-build-tui] switch g${generation}: ${phase}`),
    });
    logger.info(`[dsh-build-tui] in-process switch outcome: ${outcome.status}`);
    if (outcome.status === 'committed' && openedTargetId !== undefined) {
      const receipt: OpenCommittedReceipt = {
        status: 'committed', targetSessionId: openedTargetId,
        generation: outcome.generation, entry: targetSessionId === undefined ? 'new' : 'resume',
      };
      recordSessionOpened(state, logger, receipt);
      try {
        pushCommandResult(
          state,
          targetSessionId !== undefined
            ? t('resume.switched', { id: targetSessionId })
            : t('resume.switched_new'),
          'success',
          true,
        );
      } catch (error) {
        logger.warn(`[dsh-build-tui] committed switch notice failed: ${describeTransitionError(error)}`);
      }
      return receipt;
    } else if (outcome.status === 'rolled-back') {
      logTransitionRollback(logger, outcome, 'in-process switch');
      pushCommandResult(state, t('resume.rolled_back'), 'error', true);
    } else if (outcome.status === 'fatal') {
      // keep the original transition failure visible as the primary cause
      // on the fatal path; `failClosed` already reports the recovery failure
      // that made rollback impossible. Cleanup-face failures were logged
      // separately at their `unbindChatWindow` call site.
      logger.error(
        `[dsh-build-tui] in-process switch fatal: original=${describeTransitionError(outcome.error)} recovery=${describeTransitionError(outcome.recoveryError)}`,
      );
    }
  } catch (error) {
    logger.error(
      `[dsh-build-tui] switch into session crashed: ${describeTransitionError(error)}`,
    );
    pushCommandResult(state, t('resume.crashed'), 'error', true);
  } finally {
    state.restartBusy = false;
    // every guard-rejection return (already_current /
    // target_live / target_missing / guard hints) releases the lock acquired
    // before the admission awaits — no path leaves Rust locked without a
    // transition. Redundant on the settled paths (restoreInput already
    // released) — the release is idempotent.
    if (!state.disposed) {
      state.inputStopped = false;
      releaseInputLock(state);
    }
  }
}


/**
 * Paint the verified checkpoint tail for `targetSessionId`.
 *
 * The frames come from a disposable cache written by a previous full replay of
 * the SAME physical revision, and are replayed through the ordinary
 * presentation path as one control frame. Guardrails, enforced by the
 * consumers: the frame carries `RESYNC_CONTROL_SEQ` so the durable watermark
 * never moves; Minimal never previews and Rust drops the frame in that mode
 * regardless; the real `session_reset` for the same window replaces the
 * preview wholesale, and a rollback sends {@link clearResumeViewport}.
 *
 * @returns true when the frame was handed to the ingress.
 */
function previewResumeViewport(
  state: RuntimeState,
  logger: Logger,
  targetSessionId: string,
  preview: ViewportPreview,
  generation: number,
): boolean {
  if (state.native === null || !state.tuiReady) return false;
  try {
    state.native.pushEvents([{
      seq: RESYNC_CONTROL_SEQ,
      kind: 'session_preview',
      sessionId: targetSessionId,
      payload: {
        sessionId: targetSessionId,
        generation,
        fromSeq: preview.fromSeq,
        throughSeq: preview.throughSeq,
        events: preview.frames as unknown as JsonValue,
      },
      control: true,
    }]);
    return true;
  } catch (error) {
    logger.warn(`[dsh-build-tui] viewport preview push failed: ${describeTransitionError(error)}`);
    return false;
  }
}

/**
 * Clear a preview a failed transition left on screen.
 *
 * The clear is ADDRESSED to the exact `(sessionId, generation)` that was
 * painted. Rust ignores a clear that does not name the mounted preview, so a
 * late rollback can never wipe a newer window's rows.
 */
function clearResumeViewport(
  state: RuntimeState,
  logger: Logger,
  window: { sessionId: string; generation: number },
): void {
  if (state.native === null || !state.tuiReady) return;
  try {
    state.native.pushEvents([{
      seq: RESYNC_CONTROL_SEQ,
      kind: 'session_preview_clear',
      sessionId: window.sessionId,
      payload: { sessionId: window.sessionId, generation: window.generation },
      control: true,
    }]);
  } catch (error) {
    logger.warn(`[dsh-build-tui] viewport preview rollback failed: ${describeTransitionError(error)}`);
  }
}

// Reject stale generations before delivery.
// The coordinator's `capture`/`accepts` are the contract's delivery guard:
// capture AT ADMISSION time (identity as of the action), `accepts` AT the
// final delivery boundary (identity now). The queue/admission `live()` gate
// alone is NOT enough — a real transition can commit in the async window
// between admission and delivery, so every final delivery re-checks.
//
// generation 语义保持「全局 generation +
// per-session 身份+水位」—— `capture`/`accepts` 已比较 `(sessionId,
// agentRef)` 身份（agent-transition.ts），本片不改 agent-transition.ts；按
// 会话的另一半记账在投递水位表（state.sessionWatermarks，经 runtime/state 的
// helper 读写），本节只需维持消费语义等价：同 generation + 同
// `(sessionId, agentRef)` 才投递。
/** A no-op coordinator identity used before a handle exists (the capture
 * identity is meaningless there — the guard is only meaningful once a handle
 * is bound). */

const NOOP_IDENTITY: { sessionId: string; agentRef: object } = { sessionId: '', agentRef: {} };

/** Capture the generation + session/agent identity at admission time. */

export function deliveryToken(state: RuntimeState) {
  const entry = currentLiveEntryOf(state);
  const ownerWindow = state.sideParent?.deliveredWindow;
  if (entry === null) {
    return {
      ownerWindow,
      generation: state.transitionCoordinator.generation,
      identity: NOOP_IDENTITY,
      entry: null as LiveSessionEntry | null,
    };
  }
  return {
    ownerWindow,
    ...state.transitionCoordinator.capture({
      sessionId: entry.sessionId,
      agentRef: entry.handle.agent,
    }),
    entry,
  };
}
/** Final-delivery check: same generation, live state, identity unchanged.
 *
 * When neither handle nor session is bound, no transition could have
 * committed (the coordinator requires both to exist), so the guard passes
 * and the delivery proceeds under the `live()` gate alone. */

export function deliveryAllowed(state: RuntimeState, token: ReturnType<typeof deliveryToken>): boolean {
  const entry = currentLiveEntryOf(state);
  if (state.sideParent && (state.sideParent.inputStopped || state.sideParent.deliveredWindow !== token.ownerWindow)) return false;
  if (token.entry === null) {
    // No bound window means no transition ever committed; allow delivery.
    return !state.disposed && !state.inputStopped;
  }
  return (
    entry === token.entry
    && state.transitionCoordinator.accepts(token, {
      sessionId: entry.sessionId,
      agentRef: entry.handle.agent,
    })
    && !state.disposed && !state.inputStopped
  );
}

function acquireInputLock(state: RuntimeState, reason: 'fork' | 'switch'): string {
  // input_lock/
  // input_unlock 全局单例在多会话下的归属 = **锁只覆盖切换窗口、随切换走；
  // 后台会话不持锁**。锁的生命周期完全落在一次 transition 的
  // freeze→restore（acquire 在切换准入、release 在 restoreInput/finally），
  // 不属于任何会话绑定 —— 保活并存的后台会话既不获取也不继承锁；切换
  // 落定后锁必已释放（或随 teardown 进程终局）。本片不改锁机制，只登记
  // 该归属；/ 的多会话实现不得把锁改为按会话持有。
  const requestId = `input-lock-${++inputLockSeq.value}`;
  state.inputLockRequestId = requestId;
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'input_lock',
    payload: { requestId, reason } as JsonValue,
    control: true,
  });
  return requestId;
}

/**
 * Push the matching `input_unlock` (idempotent: no held lock → no-op). The
 * Rust side additionally self-heals on `session_reset` / `chat_start` /
 * `resume_complete` — those only ever arrive from the transition's own
 * rebind batch or a fresh boot, so a lock can never outlive every release
 * path even when TS dies mid-transition (an in-process host crash takes the
 * whole process down; a rebooted TUI starts unlocked).
 */

function releaseInputLock(state: RuntimeState): void {
  const requestId = state.inputLockRequestId;
  if (requestId === null) return;
  state.inputLockRequestId = null;
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'input_unlock',
    payload: { requestId } as JsonValue,
    control: true,
  });
}

/**
 * fail-closed recovery for an action that reached the host
 * while `inputStopped`. The silent `return` dropped the draft AFTER Rust had
 * already cleared the composer. A plain submit has no Rust-side identity, so
 * it uses `draft_restore`; image submits have an identity and
 * must use their existing reject handshakes so Rust can restore the complete
 * pending copy with image chips.
 *
 * This is deliberately a reject, not an automatic resend. Retrying here
 * would retarget input into whichever session wins the transition and would
 * make the TUI own delivery policy. Rust keeps the pending copy and
 * restores it at the frame-top restore boundary, where newer user input is
 * never overwritten.
 */

export function retainInputDuringSwitch(
  state: RuntimeState,
  input:
    | { kind: 'text'; text: string; submissionId?: string }
    | { kind: 'image'; text: string; submissionId?: string },
): void {
  if (state.disposed) return;
  if (input.kind === 'text' && input.submissionId !== undefined) {
    pushControlNew(state, {
      seq: RESYNC_CONTROL_SEQ, kind: 'submission-receipt',
      payload: { submissionId: input.submissionId, acceptance: 'not-accepted', reason: 'session switch in progress' },
      control: true,
    });
    return; // Rust determines whether this ID still owns the empty composer.
  }
  if (input.kind === 'image' && input.submissionId !== undefined && input.submissionId.trim().length > 0) {
    // The Rust composer owns the pending image copy. Pair the residual action
    // with its ID so `image-submit-rejected` restores both text and chips.
    pushControlNew(state, {
      seq: RESYNC_CONTROL_SEQ,
      kind: 'image-submit-rejected',
      payload: {
        submissionId: input.submissionId,
        reason: 'rejected: session switch in progress',
      } as JsonValue,
      control: true,
    });
  } else if (input.kind === 'text' && input.text.trim().length > 0) {
    // Text-only (and malformed/legacy image actions without an ID — same
    // draft_restore fallback, merged per the) has no Rust
    // handshake slot. Keep the old generic restore family as the
    // compatibility fallback; current Rust image submits always carry an ID.
    pushControlNew(state, {
      seq: RESYNC_CONTROL_SEQ,
      kind: 'draft_restore',
      payload: { text: input.text } as JsonValue,
      control: true,
    });
  }
  // 只在确有内容被保留/可恢复时才发「原文已保留」
  // ——唯一不承诺的形态是 image-only 且无 id 且无文本（无任何东西被 restore）。
  // 2026-11 history：文案不再声称原文已经回到输入框；接收端按来源
  // 会话保存副本，切回原会话时恢复（见 Rust `draft_restore` 的会话寻址）。
  const restored =
    (input.kind === 'image' && input.submissionId !== undefined && input.submissionId.trim().length > 0) ||
    input.text.trim().length > 0;
  if (restored) {
    pushCommandResult(state, t('input.retained'), 'warning');
  }
}
