import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { SessionId, type Session } from '@deepseek-ai/dsh-session';
import { foldSubagentDescriptor, type SubagentRunInfo, type SubagentRunEndInfo, type SubagentResult } from '@deepseek-ai/dsh-subagent';
import { currentProjection, type ProjectionRead } from './projection-read.js';
import type { SessionObservationLike, SessionQuerySurface } from './work-surfaces.js';

export type SubagentSurfaceEntry =
  | {
      readonly kind: 'child';
      readonly id: string;
      readonly activity: 'running' | 'inactive';
      readonly hasChildren: boolean;
      readonly mode: 'one-shot' | 'continuable' | 'external';
      readonly label?: string;
      readonly name?: string;
      readonly parentId: string;
      readonly depth: number;
    }
  | {
      readonly kind: 'diagnostic';
      readonly id: string;
      readonly reason: 'corrupt' | 'unsupported' | 'unavailable';
      readonly parentId: string;
      readonly depth: number;
    };

// Root membership comes only from its recursive catalog, never from a task
// owner, activation, job or the number of times a conversation was resumed.
export function teamRoster(root: string, rows: readonly SubagentSurfaceEntry[]) {
  const entries = new Map<string, SubagentSurfaceEntry>();
  let members = 0, oneShot = 0, external = 0;
  for (const row of rows) {
    if (!row.id || row.id === root || entries.has(row.id)) continue;
    entries.set(row.id, row);
    if (row.kind !== 'child') continue;
    if (row.mode === 'external') external++;
    else {
      members++;
      if (row.mode === 'one-shot') oneShot++;
    }
  }
  return { entries, counts: { members, oneShot, external } };
}

/** Never mistake a fork-inherited ancestor descriptor for the selected child. */
export function memberDescriptor(cut: SessionObservationLike, parentId: string) {
  const start = cut.inheritedEventCount;
  if (cut.header.parentSession !== parentId || start === undefined
      || !Number.isSafeInteger(start) || start < 0 || start >= cut.events.length) return;
  try {
    return foldSubagentDescriptor(cut.events.slice(start));
  } catch {
    return undefined;
  }
}

export type MemberEdge = SubagentRunInfo | SubagentRunEndInfo;

export function subscribeMemberRuns(ctx: Context, onEdge: (edge: MemberEdge) => void): () => void {
  const start = ctx.on('subagent/start', onEdge);
  const end = ctx.on('subagent/end', onEdge);
  return () => { start(); end(); };
}

type MemberRun = {
  runId: string;
  parentId: string;
  residency?: 'resident' | 'exited';
  provider: string;
  result?: ReturnType<typeof memberResult>;
};

function memberResult(result: Pick<SubagentResult, 'stopReason' | 'output'>) {
  const text = result.output.flatMap(block => block.type === 'text' ? [block.text] : []).join(' ');
  // Only a preview travels with every roster. The selected transcript owns the full text.
  return { stopReason: result.stopReason, hasOutput: result.output.length > 0,
    ...(text && { text: Array.from(text.slice(0, 400)).slice(0, 200).join('') }) };
}

// The root agent can keep running while its Team window is closed.
export class MemberRuns {
  private readonly runs = new Map<string, MemberRun>();
  private readonly retired = new Set<string>();

  get(id: string): MemberRun | undefined {
    return this.runs.get(id);
  }

  record(edge: MemberEdge): boolean {
    const { id, runId, provider, parentSessionId: parentId } = edge;
    const current = this.runs.get(id);
    const key = JSON.stringify([id, runId]);
    if (this.retired.has(key)) return false;
    if ('stopReason' in edge) {
      this.retired.add(key);
      if (current && current.runId !== runId) return false;
    } else if (current && current.runId !== runId) {
      this.retired.add(JSON.stringify([id, current.runId]));
    }
    this.runs.set(id, {
      runId, provider, parentId,
      residency: edge.local ? ('stopReason' in edge ? 'exited' : 'resident') : undefined,
      ...('stopReason' in edge && {
        result: memberResult({ stopReason: edge.stopReason, output: edge.lastAssistantMessage ?? [] }),
      }),
    });
    return true;
  }
}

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
