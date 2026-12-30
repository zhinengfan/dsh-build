import { inputIsClear, liveBlank, pickerReaders } from './resume-summary.js';
import { hasShellRecord } from './shell-exit.js';
import { SessionAlreadyOwnedError } from '@deepseek-ai/dsh-session-persistence';
import { catalogOf } from './session-catalog.js';
import { composePreset } from './agent-preset.js';
import { pushCommandResult } from '../lifecycle.js';
import { switchIntoSession } from './session-transition.js';
import type { PendingFork } from './agent-transition.js';
import { randomUUID } from 'node:crypto';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { SessionId, type Session, type SessionSeq } from '@deepseek-ai/dsh-session';
import type {} from '@deepseek-ai/dsh-workspace';
import { installModelSelection, type AgentHandle, type AgentRegistry, type ModelSelection } from '@deepseek-ai/dsh-agent';
import { ReasoningEffortId } from '@deepseek-ai/dsh-llm';
import { liveSettingsOf } from '../config/user-settings.js';
import type { ImageLimitsPayload } from '../attachments.js';
import { RESYNC_CONTROL_SEQ, type JsonValue, type PluginConfig, type PresentationEvent } from '../types.js';
import { resolveSessionStartupEffective } from '../config/scopes.js';
import { t } from '../i18n.js';
import { loadWorkspaceSettings } from '../config/workspace.js';
import { normalizeSessionStartupSection, type SessionStartupLayer, type SessionStartupSetting } from '../config/schema.js';
import { claimCandidates, gatherPickerSnapshot, latestSessionTitle, persistedHeaderOf, type PersistedSessionRecord } from '../session-picker.js';
import { GitInfoCache } from './git-info.js';
import { claimDraft } from './draft-claim.js';
import type { SessionQuerySurface } from './work-surfaces.js';
import { activeHandleOf, type RuntimeState } from './state.js';
import { archivedSessionIdsOf } from './session-badges.js';

export const gitInfoCache = new GitInfoCache();

/** Resolve startup before the first agent exists. The user layer can be
 * the resolved plugin settings object or a bare startup value. */
export function resolveStartupSessionSetting(options: {
  base?: unknown;
  user?: unknown;
  project?: unknown;
}): SessionStartupSetting {
  return resolveSessionStartupEffective([
    sessionStartupLayerOf(options.base),
    sessionStartupLayerOf(options.user),
    sessionStartupLayerOf(options.project),
  ]);
}

function sessionStartupLayerOf(value: unknown): SessionStartupLayer {
  if (value !== null && typeof value === 'object' && !Array.isArray(value)) {
    return normalizeSessionStartupSection((value as { sessionStartup?: unknown }).sessionStartup);
  }
  return normalizeSessionStartupSection(value);
}

export function resolveStartupSessionAtBoot(
  config: PluginConfig,
  cwd: string,
  logger: Logger,
): SessionStartupSetting {
  let user: unknown;
  try {
    user = liveSettingsOf(config);
  } catch (error) {
    logger.warn(
      `[dsh-build-tui] user settings read failed (${error instanceof Error ? error.message : String(error)}) — startup behaviour falls back to project layer`,
    );
  }
  let project: unknown;
  try {
    project = loadWorkspaceSettings(cwd)?.sessionStartup;
  } catch {
    // Unreadable/malformed workspace overlay: the layer is empty.
  }
  return resolveStartupSessionSetting({ user, project });
}

/** Explicit --resume or resumeSessionId takes precedence over automatic startup. */
export function planStartupSession(options: {
  resumeSessionId?: string;
  sessionStartup: SessionStartupSetting;
}):
  | { kind: 'resume'; sessionId: string }
  | { kind: 'claim' }
  | { kind: 'create' } {
  if (typeof options.resumeSessionId === 'string' && options.resumeSessionId.length > 0) {
    return { kind: 'resume', sessionId: options.resumeSessionId };
  }
  return options.sessionStartup === 'claim' ? { kind: 'claim' } : { kind: 'create' };
}

class DraftChanged extends Error {}

/** The registry owns the write lease and unwinds an unpublished Agent on failure. */
async function restoreCleanDraft(
  ctx: Context, config: PluginConfig, cwd: string, id: string, signal: AbortSignal,
): Promise<AgentHandle | undefined> {
  const sessionId = SessionId(id);
  const agents = ctx.get('agents');
  const sessions = ctx.get('sessions');
  const registry = ctx.get('workspaceRegistry');
  if (!agents || !sessions || !registry || sessions.get(sessionId)
    || archivedSessionIdsOf(ctx)?.has(id) !== false) return;
  const workspace = registry.resolveBySession(sessionId)?.id;
  const preset = agentSetup(ctx, 'resume');
  try {
    return await agents.resume({
      resumeSessionId: sessionId,
      agentOptions: bootstrapSeedSelection(ctx.get('agentDefaultModel'), config),
      signal,
      async setup(agentCtx, agent) {
        const prepared = await preset.setup(agentCtx, agent);
        const { session } = agent;
        const events = await session.readEvents();
        signal.throwIfAborted();
        if (events.some((event, index) => event.seq !== index)
          || hasShellRecord(events) || !inputIsClear(ctx, session.readonlyView(), events)) throw new DraftChanged();
        return {
          commit() {
            signal.throwIfAborted();
            const { header } = session;
            const boundary = agents.turnBoundaryOf(session);
            if (agent.id !== sessionId || session.id !== sessionId || header.id !== sessionId
              || sessions.get(sessionId) !== session || session.seq !== events.length
              || header.cwd !== cwd || header.origin !== undefined
              || archivedSessionIdsOf(ctx)?.has(id) !== false
              || registry.resolveBySession(sessionId)?.id !== workspace
              || liveBlank(ctx, session) !== true || boundary.openTurnStartSeq !== null
              || boundary.lastTurn !== 0 || boundary.lastStepBoundary !== null
              || agent.inbox.nextStep.length || agent.inbox.nextTurn.length) throw new DraftChanged();
            prepared?.commit();
          },
        };
      },
    });
  } catch (error) {
    signal.throwIfAborted();
    if (error instanceof DraftChanged || error instanceof SessionAlreadyOwnedError) return;
    throw error;
  }
}

/** Explicit resume bypasses this path. Automatic startup tries each eligible
 * draft in LRU order and creates only after all candidates settled. */
export async function claimOrCreateAgent(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  cwd: string,
  mode: SessionStartupSetting,
): Promise<AgentHandle> {
  if (mode === 'claim') {
    const controller = state.claimController = new AbortController();
    const { signal } = controller;
    try {
      const candidates = await gatherClaimCandidates(ctx, state, cwd, signal);
      signal.throwIfAborted();
      const outcome = await claimDraft(candidates, async ({ sessionId, stillCurrent }) => {
        if (await stillCurrent()) return restoreCleanDraft(ctx, config, cwd, sessionId, signal);
      }, signal);
      if (outcome.status === 'claimed') {
        logger.info(`[dsh-build-tui] claimed draft ${outcome.sessionId}`);
        return outcome.value;
      }
      signal.throwIfAborted();
      for (const { sessionId, error } of outcome.failures) {
        logger.warn(`[dsh-build-tui] draft claim failed for ${sessionId}: ${error instanceof Error ? error.message : String(error)}`);
      }
    } finally {
      delete state.claimController;
    }
  }
  logger.info(`[dsh-build-tui] sessionStartup=${mode} — creating a fresh session`);
  return createOrResumeAgent(ctx, config, logger, undefined);
}

export async function gatherClaimCandidates(
  ctx: Context,
  state: RuntimeState,
  cwd: string,
  signal?: AbortSignal,
) {
  const archivedSessionIds = archivedSessionIdsOf(ctx);
  try {
    const eligible = new Map<string, PersistedSessionRecord>();
    const catalog = catalogOf(state);
    const opened = await catalog.openSnapshot(ctx.get('sessionPersistence'));
    signal?.throwIfAborted();
    const gathered = await gatherPickerSnapshot({
      signal,
      ...pickerReaders(ctx, catalog, opened, (id, summary, record) => {
        if (record && summary.inputClear && !summary.hasShell) eligible.set(id, record);
      }),
      ...(archivedSessionIds === undefined ? {} : { archivedSessionIds }),
      shouldRead: (row, record) =>
        row.cwd === cwd && !row.archived && record !== undefined
        && persistedHeaderOf(record)?.origin === undefined && record.formatStatus !== 'migration-required',
    });
    await catalog.flush();
    return claimCandidates(gathered.sessions, cwd).flatMap(row => {
      const record = eligible.get(row.sessionId);
      return record ? [{ ...row, stillCurrent: () => catalog.stillCurrent(row.sessionId, record, opened) }] : [];
    });
  } catch {
    signal?.throwIfAborted();
    // Candidate gathering is best-effort: a broken reader means "no drafts
    // known", and the caller then creates a session (never blocks startup).
    return [];
  }
}

/** /new and /clear keep a clean current draft. Pending model context,
 * including a Shell result waiting for the next prompt, belongs to its source. */
export async function newSessionFromCommand(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
): Promise<void> {
  if (state.disposed || state.restartBusy) return;
  const agent = activeHandleOf(state)?.agent;
  if (agent && liveBlank(ctx, agent.session) === true && agent.status !== 'running'
    && !agent.inbox.nextStep.length && !agent.inbox.nextTurn.length && !agent.session.surface.nodes.length
    && ![...state.inlineShells?.values() ?? []].some(run => run.sessionId === agent.session.id)) {
    pushCommandResult(state, t('new.already_empty'), 'warning');
    return;
  }
  await switchIntoSession(ctx, config, state, logger, undefined);
}

export function resolveStartupScreenModePayload(
  state: RuntimeState,
): 'fullscreen' | 'minimal' | undefined {
  const effective = state.startupModeEffective ?? 'fullscreen';
  if (effective === 'remember') return state.lastScreenMode ?? undefined;
  return effective;
}

/**
 * Resolve the current session's fork lineage for the `chat_start` payload.
 * `parentSession` comes from the immutable SessionHeader; the parent's title is
 * a display-only hint folded from its authoritative Session Log.
 *
 * Every stage is best effort: a live-snapshot or title-read failure returns the
 * bare parent id and never blocks binding the child. Title sources, cheapest
 * first:
 * 1. the parent is LIVE in this process — fold its in-memory events (no I/O);
 * 2. the host's lightweight `sessionQuery.readTitle` — folds only the title
 *    event instead of decompressing and cloning the complete parent log. A
 *    successful read with no title ends the search;
 * 3. `readSession` — only when the host has no `readTitle` capability.
 */
export async function resolveSessionLineage(
  ctx: Context,
  parentSession: string | undefined,
): Promise<{ parentSession: string; parentTitle?: string } | undefined> {
  if (parentSession === undefined || parentSession.length === 0) return undefined;
  const lineage = (title: string | undefined): { parentSession: string; parentTitle?: string } =>
    title === undefined ? { parentSession } : { parentSession, parentTitle: title };
  try {
    const branded = parentSession as ReturnType<typeof SessionId>;
    const live = ctx.get('sessions')?.get(branded);
    if (live !== undefined) {
      try {
        return lineage(latestSessionTitle(live.snapshotEvents()));
      } catch {
        return lineage(undefined);
      }
    }
    const query = ctx.get('sessionQuery') as
      | (SessionQuerySurface & {
        readTitle?(sessionId: ReturnType<typeof SessionId>, signal?: AbortSignal): Promise<{ title?: string } | undefined>;
      })
      | undefined;
    if (query !== undefined && typeof query.readTitle === 'function') {
      try {
        const snapshot = await query.readTitle(branded);
        const title = typeof snapshot?.title === 'string' && snapshot.title.trim().length > 0
          ? snapshot.title
          : undefined;
        return lineage(title);
      } catch {
        return lineage(undefined);
      }
    }
    if (query === undefined || typeof query.readSession !== 'function') return lineage(undefined);
    try {
      const { events } = await query.readSession(branded);
      return lineage(latestSessionTitle(events));
    } catch {
      return lineage(undefined);
    }
  } catch {
    return lineage(undefined);
  }
}

/**
 * the `session_reset` control event. Emitted BEFORE the child's initial
 * events when `tuiAlreadyStarted=true` (in-process fork/rewind rebind). Rust
 * clears ALL session-derived state (presentation nodes, live viewport, tools,
 * approval/question, shell handshake, pickers, status snapshot, watermark)
 * while preserving process/UI preferences (screen mode, display/status config,
 * visibility, command registry, multiline, image limits). Replay rebuilds
 * the input history from the target session's log.
 *
 * The new session's initial events ride the SAME `pushEvents` batch after this
 * control (ingress drains control tier first), so the presentation model is
 * rebuilt from the child's prefix in one drain cycle.
 *
 * Payload: `{ sessionId: string, generation?: number, sessionSwitch?: true,
 * draftPrefill?: string }` — presentation identity only.
 * `sessionSwitch: true` marks the resume-existing switch: Rust swaps
 * the composer draft with its per-session stash (auto-stash at resume-apply,
 * restored on switch-back). Fork/rewind rebinds omit the flag — the draft
 * deliberately survives them. `draftPrefill` rides the fork
 * rebind: Rust writes it into the composer as a real, editable, UNSENT draft
 * from `/fork <directive>` only if the draft is empty.
 */

export function bootstrapSeedSelection(
  defaultModel: { currentSelection(): { provider: string; model: string; reasoningEffort?: string } } | undefined,
  config: { provider?: string; model?: string },
): ModelSelection {
  const base = defaultModel?.currentSelection() ?? { provider: 'deepseek-official', model: 'deepseek-v4-flash' };
  const provider = config.provider ?? base.provider;
  const model = config.model ?? base.model;
  return {
    provider,
    model,
    ...(provider === base.provider && model === base.model && base.reasoningEffort
      ? { reasoningEffort: ReasoningEffortId(base.reasoningEffort) }
      : {}),
  };
}

function agentSetup(ctx: Context, mode: 'new' | 'resume') {
  const preset = composePreset(ctx, mode);
  return {
    id: preset.id,
    setup: async (...args: Parameters<typeof preset.setup>) => {
      installModelSelection(args[0]);
      return preset.setup(...args);
    },
  };
}

/** The data service writes the seed once. The caller owns it until createFromData,
 * which closes it on failure or when the returned handle is disposed. */
export async function prepareAgentFork(
  ctx: Context, config: PluginConfig, source: Session, at: SessionSeq, origin?: 'side',
): Promise<PendingFork<AgentHandle>> {
  const agents = ctx.get('agents');
  if (!agents) throw new Error('agents service unavailable');
  const agentPreset = ctx.get('agentPresets')?.presetForSession(source) ?? source.header.agentPreset;
  const options = {
    agentOptions: bootstrapSeedSelection(ctx.get('agentDefaultModel'), config),
    setup: agentSetup(ctx, 'resume').setup,
  };
  const id = SessionId(`session-${randomUUID()}`);
  const data = await source.readonlyView().fork(id, {
    at,
    meta: {
      ...(origin === 'side' ? { origin, parentSession: source.id } : {}),
      ...(agentPreset === undefined ? {} : { agentPreset }),
    },
  });
  return { id, close: () => data.close(), create: () => agents.createFromData(data, options) };
}

export async function attachForkWorkspace(ctx: Context, source: Session, child: Session): Promise<void> {
  const registry = ctx.get('workspaceRegistry');
  if (!registry) {
    if (child.header.origin === 'side') throw new Error(t('side.unavailable'));
    return;
  }
  let workspace = registry.resolveBySession(source.id);
  if (!workspace && source.header.parentSession) {
    const query = ctx.get('sessionQuery');
    if (!query) {
      if (child.header.origin === 'side') throw new Error(t('side.unavailable'));
      return;
    }
    const lineage = await query.traceSession(source.id);
    for (const ancestor of lineage.ancestors) {
      workspace = registry.resolveBySession(ancestor.header.id);
      if (workspace) break;
    }
  }
  if (workspace && !workspace.sessionIds.includes(child.id)) await workspace.attachSession(child.id);
}

export async function createOrResumeAgent(
  ctx: Context,
  config: PluginConfig,
  logger: Logger,
  resumeSessionId: string | undefined,
  cwd?: string,
): Promise<AgentHandle> {
  const agents = ctx.get('agents') as AgentRegistry | undefined;
  if (agents === undefined) {
    throw new Error('agents service unavailable');
  }
  const agentOptions = bootstrapSeedSelection(ctx.get('agentDefaultModel'), config);
  if (resumeSessionId !== undefined) {
    const handle = await agents.resume({
      resumeSessionId: SessionId(resumeSessionId),
      agentOptions,
      setup: agentSetup(ctx, 'resume').setup,
    });
    logger.info(`[dsh-build-tui] resumed session ${resumeSessionId}`);
    return handle;
  }
  const preset = agentSetup(ctx, 'new');
  return agents.create({
    sessionId: SessionId(`session-${randomUUID()}`),
    meta: { cwd: cwd ?? process.cwd(), ...(preset.id === undefined ? {} : { agentPreset: preset.id }) },
    agentOptions,
    setup: preset.setup,
  });
}

/**
 * the `chat_start` control payload carries the session cwd as an
 * optional presentation string (never a Cordis Context or DSH
 * service object) and, when the attachment store is composed, its runtime
 * image limits (`imageLimits` — presentation numbers only; the official DSH
 * admission at submit time stays the authoritative gate). The Rust side uses
 * the cwd as the base for local `!` path completion and the limits as the
 * composer image preflight; absent values degrade to the Rust process cwd /
 * the store defaults. Both chat entry paths (picker `pick` → enterChat and
 * direct resume) emit it.
 *
 * the payload also carries the fork lineage —
 * `parentSession` (immutable header id) and `parentTitle` (folded from the
 * parent's Session Log when resolvable) — so the TUI can show a dim
 * 「从 <title> 分支」 header marker. A root session carries neither.
 */

export function chatStartEvent(
  agentId: string,
  cwd: string | undefined,
  imageLimits?: ImageLimitsPayload,
  lineage?: { parentSession: string; parentTitle?: string },
  startupScreenMode?: 'fullscreen' | 'minimal',
  title?: string,
  branchSource?: { id: string; title?: string },
  replayThroughSeq?: number,
  generation?: number,
  instance?: string,
): PresentationEvent & { payload: Record<string, JsonValue> } {
  const payload: Record<string, JsonValue> = { sessionId: agentId };
  if (generation !== undefined) payload.generation = generation;
  if (instance !== undefined) payload.instance = instance;
  if (cwd) payload.cwd = cwd;
  // 会话标题（退出摘要面；TS 折自 Session Log 的
  // `session/title`，仅呈现，缺失缺省）。
  if (title !== undefined && title.length > 0) payload.title = title;
  // 启动模式（Rust 只在本进程首个 chat_start 应用一次；
  // 缺省 = fullscreen 默认）。
  if (startupScreenMode !== undefined) payload.startupScreenMode = startupScreenMode;
  // host timezone offset for the TUI's timestamp rendering — raw JS
  // `getTimezoneOffset()` semantics (minutes BEHIND UTC; UTC+8 → -480).
  // Presentation plumbing only: the durable log stays epoch-ms verbatim and
  // the fold stays a pure function of the event sequence.
  payload.tzOffsetMinutes = new Date().getTimezoneOffset();
  if (imageLimits !== undefined) {
    // Fresh literal (not the interface value) so the index-signature check
    // passes for the JSON payload.
    payload.imageLimits = {
      maxImageBytes: imageLimits.maxImageBytes,
      maxImagesPerMessage: imageLimits.maxImagesPerMessage,
    };
  }
  if (lineage !== undefined) {
    payload.parentSession = lineage.parentSession;
    if (lineage.parentTitle !== undefined) payload.parentTitle = lineage.parentTitle;
  }
  // request the one-time branch-source row. Only the in-process
  // fork/rewind rebind sets this; a later `/resume`/restart of the same child
  // does not, so the row scrolls away with the conversation and never repeats.
  if (branchSource !== undefined) {
    payload.branchSource = { ...branchSource };
  }
  // Rust waits for the replay to finish before placing history-dependent chrome.
  if (replayThroughSeq !== undefined) {
    payload.replayThroughSeq = Math.max(0, replayThroughSeq);
  }
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'chat_start',
    // envelope 会话址与 payload.sessionId 同值 —— 单一事实，
    // 不出现两个地址来源。
    sessionId: agentId,
    payload,
    control: true,
  };
}

/**
 * 启动模式 → `chat_start.startupScreenMode` 折算。
 * `fullscreen`/`minimal` 原样携带；`remember` 取本进程最后一次显式切换，
 * 无记录 = 省略字段（Rust 保持 fullscreen 出厂默认）。
 */

export function sessionResetEvent(
  sessionId: string,
  generation?: number,
  options?: { sessionSwitch?: boolean; draftPrefill?: string; awaitResumeCommit?: boolean; instance?: string; liveInstances?: string[] },
): PresentationEvent {
  const payload: Record<string, JsonValue> = { sessionId };
  if (generation !== undefined) payload.generation = generation;
  if (options?.instance !== undefined) payload.instance = options.instance;
  if (options?.liveInstances) payload.liveInstances = options.liveInstances;
  if (options?.sessionSwitch === true) payload.sessionSwitch = true;
  if (options?.awaitResumeCommit === true) payload.awaitResumeCommit = true;
  if (options?.draftPrefill !== undefined && options.draftPrefill.length > 0) {
    payload.draftPrefill = options.draftPrefill;
  }
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'session_reset',
    // envelope 会话址与 payload.sessionId 同值；
    // Rust Ingress 的会话屏障据此切换按会话账。
    sessionId,
    payload,
    control: true,
  };
}

export {
  archivedSessionIdsOf,
  pinnedSessionIdsOf,
  pinnedSessionIdOrderOf,
  recordSessionOpened,
  recordSessionSeen,
  applySessionListBadges,
  perSessionLiveStatus,
  liveSessionsStatusOf,
} from './session-badges.js';
export {
  liveResumeSnapshot,
  releaseResumeSnapshot,
  buildResumePickerControlEvent,
  ensureResumePickerWatch,
  stopResumePickerWatch,
  buildResumePickerRefreshEvent,
  noteResumePickerActivity,
  buildResumePickerLightEvent,
  requestResumePickerLoadAll,
  resumeGuardHint,
} from './resume-picker-runtime.js';
export type {
  ResumeNotice,
  ResumePickerSnapshot,
} from './resume-picker-runtime.js';
export { currentSessionCwdOf } from './state.js';
export { pushControlNew, inputLockSeq } from './window-control.js';
