import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { SessionId, type Session } from '@deepseek-ai/dsh-session';
import { currentProjection, type ProjectionRead } from './projection-read.js';
import type { SessionQuerySurface } from './work-surfaces.js';

export interface TeamTask {
  readonly id: string;
  readonly subject: string;
  readonly description: string;
  readonly status: string;
  readonly ready: boolean;
  readonly blockedBy: readonly string[];
  readonly ownerId?: string;
  readonly ownerName?: string;
  readonly writeScopeWarnings: readonly string[];
}

/** The Team service provided by the standard composition. */
export interface TeamSurface {
  setEnabled(root: Agent, enabled: boolean, signal?: AbortSignal): Promise<void>;
}

export interface TeamProjection {
  readonly enabled: boolean;
  readonly tasks: readonly TeamTask[];
  readonly failure?: string;
}

/** The view query is valid even when Team mode is disabled. */
export function readTeamProjection(agent: Agent): TeamProjection | undefined {
  const projections = agent.ctx.get('sessionProjections') as {
    getProjections(session: Session, keys: readonly string[]): ProjectionRead<{ agentTeam?: TeamProjection }>;
  } | undefined;
  try {
    return currentProjection(projections?.getProjections(agent.session, ['agentTeam']), 'agentTeam');
  } catch {
    return undefined;
  }
}

export function explicitResume(args: readonly string[], profile?: string): string | undefined {
  if (args.length === 0) return undefined;
  const resumeArgs = args[0] === '--backend=dsh' ? args.slice(1) : args;
  const [flag, value] = resumeArgs;
  const sessionId = flag === '--resume' && resumeArgs.length === 2
    ? value
    : resumeArgs.length === 1 && flag?.startsWith('--resume=')
      ? flag.slice('--resume='.length)
      : undefined;
  if (sessionId === undefined || sessionId.trim() !== sessionId || !sessionId || sessionId.startsWith('-')) {
    throw new Error(`Usage: dsh --profile ${profile || '<profile>'} --resume <session-id>`);
  }
  return sessionId;
}

/** Verify the durable address before asking the ordinary Agent registry to resume it. */
export async function verifyExplicitResume(ctx: Context, target: string): Promise<void> {
  const query = ctx.get('sessionQuery') as SessionQuerySurface | undefined;
  if (query === undefined) throw new Error('Session Query unavailable');
  using observation = await query.observeSession(SessionId(target), { projectionMode: 'none' });
  if (observation.header.id !== target) throw new Error('Session Query returned a different session');
  if (observation.header.origin === 'subagent') {
    throw new Error('Open the root session and select this member from /team');
  }
}

export async function renameSession(ctx: Context, session: Session, title: string): Promise<string> {
  const service = ctx.get('sessionTitle');
  const sessions = ctx.get('sessions');
  if (service === undefined || sessions === undefined) throw new Error('Session title service unavailable');
  const renamed = service.rename(session, title);
  try {
    await sessions.flush(session);
  } catch (error) {
    throw new Error(`Title changed to “${renamed.title}”, but saving failed: ${error instanceof Error ? error.message : String(error)}`);
  }
  return renamed.title;
}
