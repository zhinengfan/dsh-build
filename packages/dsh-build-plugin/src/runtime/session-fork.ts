import { randomUUID } from 'node:crypto';
import type { Context } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { checkSessionLog, SessionForkError, SessionId, type Session, type SessionEvent, type SessionSeq } from '@deepseek-ai/dsh-session';
import { buildForkCreation, ReadonlyArraySessionData, type SessionForkOptions } from '@deepseek-ai/dsh-session-data';
import { principalOf, type Principal } from '@deepseek-ai/dsh-typert-protocol';
import type { WorkspaceId } from '@deepseek-ai/dsh-workspace';
import { t } from '../i18n.js';
import { finalAssistantText } from '../projection.js';
import type { PluginConfig } from '../types.js';
import { inboxIsEmpty } from './projection-read.js';
import { agentSetup, bootstrapSeedSelection } from './session-startup.js';
import { directWorkspace, SessionCreationError, sessionWasStored } from './workspace.js';

interface ForkAccess {
  decide(request: {
    principal: Principal;
    action: 'session/fork';
    resources: { kind: 'session'; id: SessionId }[];
    args?: { request: { sessionId: SessionId; atSeq: number } };
  }): { kind: 'allow' | 'deny' };
}

/** RC2 treats an in-process caller as the owner. A remote call retains its
 * actual principal. A hint has no arguments, a concrete fork names its cut. */
export function canFork(ctx: Context, sessionId: SessionId, atSeq?: number): boolean {
  try {
    const access = ctx.get('remoteAccess') as ForkAccess | undefined;
    return access?.decide({
      principal: principalOf(ctx.invocation) ?? { kind: 'owner' },
      action: 'session/fork', resources: [{ kind: 'session', id: sessionId }],
      ...(atSeq === undefined ? {} : { args: { request: { sessionId, atSeq } } }),
    }).kind === 'allow';
  } catch {
    return false;
  }
}

// The side drawer takes the last ending and any standalone events before
// the next admission. It fixes this point when the user presses Enter.
export function sideBoundary(events: readonly SessionEvent[], through = events.length - 1): SessionSeq | undefined {
  let tail = through;
  for (let i = through; i >= 0; --i) {
    const event = events[i];
    if (!event) return;
    if (event.type === 'turn/end') return events[tail]?.seq;
    if (event.type === 'turn/start' || event.type === 'step/start' || event.type === 'agent/inbox/spliced'
      || (event.type === 'user/message' && event.surfaceOp === 'append')) tail = i - 1;
  }
}

export type ForkKind = 'timeline' | 'fork' | 'rewind' | 'side';

export class ForkRefused extends Error {}

function checkBoundary(events: readonly SessionEvent[], at: SessionSeq, kind: ForkKind) {
  const event = events[at];
  if (kind === 'side') {
    if (sideBoundary(events, at) !== at) throw new ForkRefused(t('fork.stale_boundary'));
    return;
  }
  if (event?.type !== 'turn/end' || !Number.isSafeInteger(event.data?.turn)) {
    throw new ForkRefused(t('fork.stale_boundary'));
  }
  if (kind !== 'timeline') return;
  if (event.data.reason?.kind === 'interrupted') throw new ForkRefused(t('fork.interrupted'));
  const text = finalAssistantText(events, at);
  if (!text) throw new ForkRefused(t(text === false ? 'fork.no_text' : 'fork.stale_boundary'));
}

/** The parent may have consumed messages that were still queued at the
 * selected boundary. Project only this candidate, without storing a child. */
function storeFork(
  ctx: Context, source: Session, id: SessionId, options: SessionForkOptions, kind: ForkKind, current: () => boolean,
) {
  const sourceId = source.id;
  const version = source.seq;
  const view = source.readonlyView();
  const stored = view.persistedEventCount;
  const check = () => {
    if (!current() || source.id !== sourceId || view.header.id !== sourceId || source.header.id !== sourceId
      || ctx.get('sessions')?.get(sourceId) !== source) throw new ForkRefused(t('fork.stale_identity'));
    if (!Number.isSafeInteger(version) || source.seq !== version || view.seq !== version || view.persistedEventCount !== stored) {
      throw new ForkRefused(t('fork.stale_revision'));
    }
  };
  check();
  if (!Number.isSafeInteger(options.at) || options.at < 0 || options.at >= version
    || (stored !== undefined && (!Number.isSafeInteger(stored) || stored > version || options.at >= stored))) {
    throw new ForkRefused(t('fork.stale_boundary'));
  }
  if (!canFork(ctx, source.id, options.at)) throw new ForkRefused(t('fork.denied'));
  const creation = buildForkCreation(view, id, options);
  const { seed, inheritedEventCount } = creation.options;
  const log = checkSessionLog(id, creation.header, seed, inheritedEventCount, 'snapshot');
  checkBoundary(log.events, options.at, kind);
  const data = ctx.get('sessionData');
  let clear: boolean | undefined;
  try {
    if (data) clear = inboxIsEmpty(ctx, new ReadonlyArraySessionData(log, data));
  } catch (cause) {
    throw new ForkRefused(t('fork.pending'), { cause });
  }
  if (clear !== true) throw new ForkRefused(t('fork.pending'));
  // No await between the final checks and the host taking its own snapshot.
  if (!canFork(ctx, source.id, options.at)) throw new ForkRefused(t('fork.denied'));
  check();
  return view.fork(id, options).catch(async cause => {
    if (await sessionWasStored(ctx, id)) throw new SessionCreationError(ctx, id, cause);
    throw cause;
  });
}

export interface ForkTarget {
  id: SessionId;
  workspaceId?: WorkspaceId;
}

/** The caller flushes the source first. Ownership transfers exactly once,
 * at createFromData, including when the host rejects the handoff. */
export async function createAgentFork(
  ctx: Context, config: PluginConfig, source: Session, at: SessionSeq, kind: ForkKind,
  current: () => boolean, stored: (target: ForkTarget) => void,
): Promise<AgentHandle> {
  const agents = ctx.get('agents');
  if (!agents) throw new ForkRefused(t('cmd.fork.unavailable'));
  const agentPreset = ctx.get('agentPresets')?.presetForSession(source) ?? source.header.agentPreset;
  const options = {
    agentOptions: bootstrapSeedSelection(ctx.get('agentDefaultModel'), config),
    setup: agentSetup(ctx, 'resume').setup,
  };
  const id = SessionId(`session-${randomUUID()}`);
  const parentId = source.id;
  const workspace = () => {
    try {
      return directWorkspace(ctx, parentId)?.id;
    } catch (cause) {
      throw new ForkRefused(t('fork.workspace_changed'), { cause });
    }
  };
  const target = { id, workspaceId: workspace() };
  const sameSource = () => current() && source.id === parentId && workspace() === target.workspaceId;
  const matches = (header: Session['header']) => header.id === id
    && (kind !== 'side' || (header.origin === 'side' && header.parentSession === parentId));
  let data;
  try {
    data = await storeFork(ctx, source, id, {
      at,
      meta: {
        ...(kind === 'side' ? { origin: 'side', parentSession: source.id } : {}),
        ...(agentPreset === undefined ? {} : { agentPreset }),
      },
    }, kind, sameSource);
  } catch (cause) {
    if (cause instanceof SessionCreationError) stored(target);
    if (cause instanceof SessionForkError && cause.code === 'INVALID_BOUNDARY') {
      throw new ForkRefused(t('fork.stale_boundary'), { cause });
    }
    throw cause;
  }
  try {
    stored(target);
    if (!sameSource() || ctx.get('sessions')?.get(parentId) !== source || !matches(data.header)) throw new ForkRefused(t('fork.stale_identity'));
    if (!canFork(ctx, source.id, at)) throw new ForkRefused(t('fork.denied'));
  } catch (error) {
    await data.close();
    throw error;
  }
  const handle = await agents.createFromData(data, options);
  if (handle.agent.id !== id || handle.agent.session.id !== id || !matches(handle.agent.session.header)) {
    await handle.dispose();
    throw new SessionCreationError(ctx, id, new Error(t('fork.stale_identity')));
  }
  return handle;
}

export async function attachForkWorkspace(
  ctx: Context, parent: Session, target: ForkTarget, current: () => boolean,
): Promise<void> {
  const { id, workspaceId } = target;
  const verifySource = () => {
    if (!current()) throw new ForkRefused(t('submit.expired'));
    const workspace = directWorkspace(ctx, parent.id);
    if (workspace?.id !== workspaceId) throw new ForkRefused(t('fork.workspace_changed'));
    return workspace;
  };
  const workspace = verifySource();
  const owner = directWorkspace(ctx, id);
  if (workspace && !owner) await workspace.attachSession(id);
  const after = verifySource();
  if (directWorkspace(ctx, id)?.id !== workspaceId || (after && !after.sessionIds.includes(id))) {
    throw new ForkRefused(t('fork.workspace_changed'));
  }
}
