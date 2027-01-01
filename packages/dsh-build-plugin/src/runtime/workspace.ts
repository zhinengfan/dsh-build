import { createHash } from 'node:crypto';
import { realpath, stat } from 'node:fs/promises';
import { isAbsolute, parse } from 'node:path';
import type { Context } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { SessionId } from '@deepseek-ai/dsh-session';
import type { EnvironmentId, WorkspaceId } from '@deepseek-ai/dsh-workspace';
import { t } from '../i18n.js';
import { currentProjection, type ProjectionRead } from './projection-read.js';
import type { RuntimeState } from './state.js';

/** An absent membership is meaningful only after a successful lookup. */
export function directWorkspace(ctx: Context, id: SessionId) {
  const registry = ctx.get('workspaceRegistry');
  if (!registry) throw new Error(t('fork.workspace_changed'));
  const workspace = registry.resolveBySession(id);
  if (workspace !== undefined && !workspace?.id) throw new Error(t('fork.workspace_changed'));
  return workspace;
}

// A failed write may already have materialized the session. A reservation
// or a failed lookup alone is not evidence of a saved child.
export async function sessionWasStored(ctx: Context, id: SessionId): Promise<boolean> {
  try {
    const row = await ctx.get('sessionPersistence')?.stat(id);
    return row?.header.id === id && (!!row.location || (row.sizeBytes ?? 0) > 0 || !!row.formatStatus);
  } catch {
    return false;
  }
}

/** A failed attach can still have committed. Report only what a fresh
 * lookup confirms and never undo a host write on the user's behalf. */
export class SessionCreationError extends Error {
  constructor(ctx: Context, id: SessionId, cause: unknown) {
    let binding = t('session.binding_unknown');
    try {
      const owner = directWorkspace(ctx, id);
      if (!owner) binding = t('session.unbound');
      else if (owner.sessionIds.includes(id)) binding = t('session.bound', { id: owner.id });
    } catch { /* Membership stays unknown. */ }
    const reason = cause instanceof Error ? cause.message : String(cause);
    super(t('session.created_failed', { id, binding, reason }), { cause });
  }
}

export interface SessionLocation {
  sessionId: string;
  binding: 'bound' | 'unbound' | 'unknown';
  workspaceId?: string;
  workspaceName?: string;
  mainDirectory?: string;
  startDirectory?: string;
  workingDirectory?: string;
}

export interface WorkspaceDirectory {
  path: string;
  physical?: string;
  state: 'available' | 'unavailable';
}

interface WorkspaceRecord {
  id: string;
  name: string;
  environmentId?: EnvironmentId;
  revision?: string;
  directories: WorkspaceDirectory[];
  affectedSessionIds: string[];
  unavailableReason?: 'registry' | 'empty' | 'environment' | 'readonly' | 'pending';
}

export interface WorkspaceSnapshot extends WorkspaceRecord {
  /** The session being inspected may belong to a different workspace. */
  session: SessionLocation;
  processes: string[];
  terminalsUnknown: boolean;
  readOnly: boolean;
}

export type WorkspaceReview = {
  choices: { id: string; name: string }[];
  actual: WorkspaceSnapshot;
};

type DirectoryIssue = 'emptyList' | 'absolute' | 'missing' | 'duplicate' | 'changed';
type SaveStatus = DirectoryIssue | 'conflict' | 'unavailable' | 'failed' | 'unknown' | 'saved' | 'verified';
type SaveResult = { status: SaveStatus; review: WorkspaceReview };

// A timeout does not cancel the host queue. Keep this environment out of
// further writes (including after a panel reopens) until the call settles.
const writing = new Set<EnvironmentId>();

function absolute(path: string): boolean {
  return isAbsolute(path) && (process.platform !== 'win32' || parse(path).root.length > 1);
}

async function inspect(path: string): Promise<WorkspaceDirectory> {
  if (absolute(path)) {
    try {
      const physical = await realpath(path);
      if ((await stat(physical)).isDirectory()) {
        return { path, state: 'available', ...(physical === path ? {} : { physical }) };
      }
    } catch {
      // The host retains old entries even when they cannot be inspected.
    }
  }
  return { path, state: 'unavailable' };
}

/** Only new paths are canonicalized for storage. An unavailable stored
 * directory may stay where it is but cannot be promoted to main. */
export async function checkDirectories(
  before: WorkspaceSnapshot, paths: readonly string[],
): Promise<{ directories: WorkspaceDirectory[]; issue?: DirectoryIssue }> {
  const stored = new Set(before.directories.map(dir => dir.path));
  const directories = await Promise.all(paths.map(inspect));
  const seen = new Set<string>();
  let issue: DirectoryIssue | undefined = paths.length ? undefined : 'emptyList';
  for (const dir of directories) {
    const physical = dir.physical ?? dir.path;
    if (!absolute(dir.path)) issue ??= 'absolute';
    if (dir.state === 'unavailable' && (!stored.has(dir.path)
      || (dir === directories[0] && before.directories[0]?.path !== dir.path))) issue ??= 'missing';
    if (seen.has(physical)) issue ??= 'duplicate';
    seen.add(physical);
    if (!stored.has(dir.path) && dir.physical) {
      dir.path = dir.physical;
      delete dir.physical;
    }
  }
  return { directories, issue };
}

function matches(actual: WorkspaceRecord, paths: readonly string[]): boolean {
  return actual.directories.length === paths.length
    && actual.directories.every((dir, i) => dir.path === paths[i]);
}

function readable({ unavailableReason }: WorkspaceRecord): boolean {
  return !unavailableReason || unavailableReason === 'readonly' || unavailableReason === 'pending';
}

function sameSnapshot(actual: WorkspaceRecord, before: WorkspaceRecord): boolean {
  return actual.id === before.id && actual.environmentId === before.environmentId
    && actual.revision === before.revision && matches(actual, before.directories.map(dir => dir.path));
}

function revision(id: string, updatedAt: string, paths: string[], sessions: string[]): string {
  return createHash('sha256').update(JSON.stringify([id, updatedAt, paths, sessions])).digest('hex');
}

export class WorkspaceHost {
  constructor(
    private readonly ctx: Context,
    private readonly state: RuntimeState,
    private readonly options: {
      create?: (cwd: string) => Promise<AgentHandle>;
      current?: () => boolean;
      timeoutMs?: number;
      sessionId?: string;
    } = {},
  ) {}

  /** Resolve only direct membership. Cold locations are read on demand,
   * without opening a writable session or scanning every picker row. */
  async describeSession(id: string, start?: string, signal?: AbortSignal): Promise<SessionLocation> {
    return (await this.inspectSession(id, start, signal)).session;
  }

  private async inspectSession(id: string, start?: string, signal?: AbortSignal) {
    const result: SessionLocation = { sessionId: id, binding: 'unknown' };
    // An unverified file policy must never imply write access. Registry edits
    // are governed independently by the workspace service.
    let mode: unknown;
    const snapshot = () => ({ session: result, readOnly: mode !== 'workspace-write' && mode !== 'danger-full-access' });
    if (start) result.startDirectory = start;
    if (!id) return snapshot();
    const sessionId = SessionId(id);
    try {
      const live = this.state.liveSessions?.get(id)?.session ?? this.ctx.get('sessions')?.get(sessionId);
      if (live?.id === sessionId) {
        result.startDirectory = live.header.cwd;
        result.workingDirectory = this.ctx.get('workingDirectory')?.get(live);
        mode = this.ctx.get('sandboxPolicy')?.resolve({ session: live }).mode;
      } else {
        const observed = await this.ctx.get('sessionQuery')?.observeSession(sessionId, { signal });
        if (observed) {
          try {
            if (observed.header.id === sessionId) {
              result.startDirectory = observed.header.cwd;
              const cut: ProjectionRead<{ workingDirectory?: unknown; sandboxMode?: unknown }> | undefined =
                observed.projections;
              const cwd = currentProjection(cut, 'workingDirectory');
              if (cut?.asOfSeq === observed.cursor) {
                if (typeof cwd === 'string') result.workingDirectory = cwd;
                const override = currentProjection(cut, 'sandboxMode');
                mode = override === null ? this.ctx.get('sandboxPolicy')?.defaultMode : override;
              }
            }
          } finally {
            observed[Symbol.dispose]();
          }
        }
      }
    } catch {
      // A location read failure says nothing about membership.
    }
    try {
      const registry = this.ctx.get('workspaceRegistry');
      if (!registry) return snapshot();
      const workspace = registry.resolveBySession(sessionId);
      if (workspace === undefined) {
        result.binding = 'unbound';
      } else if (workspace?.id) {
        result.binding = 'bound';
        result.workspaceId = workspace.id;
        result.workspaceName = workspace.title;
        const env = registry.environments.get(workspace.defaultEnvironmentId);
        if (env?.id === workspace.defaultEnvironmentId && env.resources[0]?.kind === 'dir') {
          result.mainDirectory = env.resources[0].path;
        }
      }
    } catch {
      // Preserve a verified binding if only its environment was unavailable.
    }
    return snapshot();
  }

  private read(id: string): WorkspaceRecord {
    const row: WorkspaceRecord = {
      id, name: '', directories: [], affectedSessionIds: [],
    };
    try {
      const registry = this.ctx.get('workspaceRegistry');
      if (!registry) return { ...row, unavailableReason: 'registry' };
      if (!id) return { ...row, unavailableReason: 'empty' };
      const workspace = registry.get(id as WorkspaceId);
      if (!workspace || workspace.id !== id) return { ...row, unavailableReason: 'environment' };
      row.name = workspace.title;
      row.environmentId = workspace.defaultEnvironmentId;
      row.affectedSessionIds = [...workspace.sessionIds];
      const env = registry.environments.get(row.environmentId);
      if (!env || env.id !== row.environmentId || !env.resources.length
        || env.resources.some(dir => dir.kind !== 'dir' || typeof dir.path !== 'string')) {
        return { ...row, unavailableReason: 'environment' };
      }
      const paths = env.resources.map(dir => dir.path);
      row.revision = revision(env.id, env.updatedAt, paths, row.affectedSessionIds);
      row.directories = paths.map(path => ({ path, state: 'available' }));
      if (typeof registry.environments.setResources !== 'function') row.unavailableReason = 'readonly';
      else if (writing.has(env.id)) row.unavailableReason = 'pending';
      return row;
    } catch {
      return { ...row, unavailableReason: 'environment' };
    }
  }

  /** Enumerate identities, but inspect the filesystem for the selected one only. */
  async listWorkspaces(selectedId?: string): Promise<WorkspaceReview> {
    const { session, readOnly } = await this.inspectSession(this.options.sessionId ?? this.state.activeSessionId ?? '');
    const choices: WorkspaceReview['choices'] = [];
    let failed = false;
    try {
      for (const item of this.ctx.get('workspaceRegistry')?.list() ?? []) {
        choices.push({ id: item.id, name: item.title });
      }
    } catch {
      failed = true;
    }
    const actual = this.read(selectedId ?? session.workspaceId ?? choices[0]?.id ?? '');
    if (failed) actual.unavailableReason = 'registry';
    actual.directories = await Promise.all(actual.directories.map(dir => inspect(dir.path)));
    const snapshot: WorkspaceSnapshot = { ...actual, session, processes: [], terminalsUnknown: false, readOnly };
    // Retained terminals include other clients' shells. Listing them does
    // not activate a cold session or grant control of a terminal.
    try {
      const controller = this.ctx.get('terminalController');
      for (const sessionId of actual.affectedSessionIds) {
        if (!controller) {
          snapshot.terminalsUnknown = true;
          break;
        }
        for (const terminal of controller.list(SessionId(sessionId))) {
          if (terminal.state === 'running') snapshot.processes.push([terminal.title, terminal.id].filter(Boolean).join(' · '));
        }
      }
    } catch {
      snapshot.terminalsUnknown = true;
    }
    return { choices, actual: snapshot };
  }

  /** A requested workspace chooses the startup directory. Never infer an ID from a path. */
  mainDirectory(id: string): string {
    const workspace = this.read(id);
    const main = workspace.directories[0]?.path;
    if (!main || !readable(workspace)) throw new Error(t('fork.workspace_changed'));
    return main;
  }

  /** Called before enterChat, with the composer still locked or not yet mounted. */
  async createIn(workspaceId: string): Promise<AgentHandle> {
    const registry = this.ctx.get('workspaceRegistry');
    const before = this.read(workspaceId);
    const main = before.directories[0]?.path;
    if (!registry || !this.options.create || !main || !readable(before)
      || (await inspect(main)).state !== 'available' || !sameSnapshot(this.read(workspaceId), before)
      || this.state.disposed || this.options.current?.() === false) {
      throw new Error('Workspace main directory unavailable or changed');
    }
    const handle = await this.options.create(main);
    const session = handle.agent.session;
    try {
      const target = registry.get(workspaceId as WorkspaceId);
      if (!target || target.id !== workspaceId || target.defaultEnvironmentId !== before.environmentId
        || session.header.cwd !== main || session.header.id !== session.id
        || session.id !== handle.agent.id || this.state.disposed
        || this.options.current?.() === false || !sameSnapshot(this.read(workspaceId), before)) {
        throw new Error('Workspace changed during session creation');
      }
      const initial = directWorkspace(this.ctx, session.id);
      if (initial && initial.id !== workspaceId) throw new Error(t('fork.workspace_changed'));
      if (!initial) await target.attachSession(session.id);
      const owner = directWorkspace(this.ctx, session.id);
      const after = this.read(workspaceId);
      if (owner?.id !== workspaceId || owner.defaultEnvironmentId !== before.environmentId
        || !after.affectedSessionIds.includes(session.id) || after.environmentId !== before.environmentId
        || !readable(after) || !matches(after, before.directories.map(dir => dir.path))
        || this.state.disposed || this.options.current?.() === false) {
        throw new Error('Workspace attachment unverified');
      }
      return handle;
    } catch (error) {
      try {
        await handle.dispose();
      } catch (cleanup) {
        throw new SessionCreationError(this.ctx, session.id, new AggregateError([error, cleanup], String(error)));
      }
      throw new SessionCreationError(this.ctx, session.id, error);
    }
  }

  async saveResources(workspaceId: string, before: WorkspaceSnapshot, next: readonly WorkspaceDirectory[]): Promise<SaveResult> {
    const finish = async (status: SaveStatus): Promise<SaveResult> => ({
      status, review: await this.listWorkspaces(workspaceId),
    });
    if (!sameSnapshot(this.read(workspaceId), before)) return finish('conflict');
    const paths = next.map(dir => dir.path);
    const checked = await checkDirectories(before, paths);
    if (checked.issue) return finish(checked.issue);
    if (checked.directories.some((dir, i) => dir.path !== next[i]?.path || dir.physical !== next[i]?.physical
      || dir.state !== next[i]?.state)) return finish('changed');
    const current = this.read(workspaceId);
    if (!sameSnapshot(current, before)) return finish('conflict');
    const store = this.ctx.get('workspaceRegistry')?.environments;
    const id = current.environmentId;
    if (!store || !id || current.unavailableReason || this.state.disposed || this.options.current?.() === false) {
      return finish('unavailable');
    }
    if (matches(current, paths)) return finish('verified');

    // No expected-version parameter exists. Do not yield between this last
    // comparison and the single whole-table write. Always read back, even on error.
    writing.add(id);
    let timer: NodeJS.Timeout | undefined;
    let outcome: 'accepted' | 'failed' | 'timeout';
    try {
      const write = store.setResources(id, paths.map(path => ({ kind: 'dir', path })))
        .then(() => 'accepted' as const, () => 'failed' as const)
        .finally(() => writing.delete(id));
      outcome = await Promise.race([write, new Promise<'timeout'>(resolve => {
        timer = setTimeout(() => resolve('timeout'), this.options.timeoutMs ?? 10_000);
      })]);
    } catch {
      writing.delete(id);
      outcome = 'failed';
    } finally {
      clearTimeout(timer);
    }
    const review = await this.listWorkspaces(workspaceId);
    const actual = review.actual;
    const equal = actual.environmentId === id && matches(actual, paths);
    const status = equal ? (outcome === 'accepted' ? 'saved' : 'verified')
      : !actual.revision || outcome === 'timeout' ? 'unknown'
      : actual.environmentId !== id || !sameSnapshot(actual, before) ? 'conflict' : 'failed';
    return { status, review };
  }
}
